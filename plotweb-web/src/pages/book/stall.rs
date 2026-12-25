//! One question, asked in one place: **is this body actually going anywhere?**
//!
//! ## The invisible-write bug class
//!
//! In a cut-over book the canonical document is the source of truth and the sync
//! engine is the *only* writer of the body — the REST save deliberately withholds
//! `content` (see `book_page`'s `sends_body_content`), because two writers on one
//! body is how deleted text comes back. That makes the CRDT the single seam every
//! keystroke must pass through, and it makes any refusal at that seam total.
//!
//! rinch's collab projection is staged: some content (a task list)
//! cannot be projected onto the CRDT. When it can't, outbound **stalls** — that edit
//! and every edit after it stays in this tab until the offending content is removed.
//! Nothing errors: the REST PUT still goes out, still carries no body, still comes
//! back durable, and the footer still says "Saved". The author writes for an hour
//! into a document that only exists in one browser tab, watching an indicator that
//! agrees with them the whole time.
//!
//! rinch PR #838 shrank the reachable set — inline atoms (`hard_break` from
//! Shift+Enter, `image`) now project, and later blockquote and tables did — but a task
//! list (which a paste can bring) remains out of scope, so the failure mode is still
//! reachable. It cannot be made impossible here;
//! it can be made **honest**. That is all this module does.
//!
//! ## Two ways a body stops syncing
//!
//! 1. **Mid-session**: an edit could not be projected. `EditorHandle` reports it as
//!    a *state* — [`EditorHandle::collab_outbound_stall`] stays `Some` for as long as
//!    the content is in the document and clears itself the moment an edit projects
//!    again (rinch then broadcasts the whole backlog at once). Consulted after every
//!    edit; it is a `try_borrow` and a clone, cheap enough for a per-keystroke path.
//! 2. **At seed time**: the document could not start a collaboration session at all,
//!    so `local_store::seed_and_host_kind` fell back to REST-only. Recorded per
//!    surface — see [`crate::local_store::seed_stall`].
//!
//! Either way the answer is the same and the footer says the same thing:
//! **"Unsaved — unsupported content"**.
//!
//! ## And one way it never started
//!
//! 3. **The document stored here could not be opened** (this device's storage failed, P10c):
//!    nothing is wrong with the text, and nothing typed is kept anywhere but on screen. It
//!    says that: **"Unsaved — couldn't be opened for saving"**, and to copy it and open
//!    it again. Said whether or not the book syncs here: it is this device's copy that
//!    is missing.
//!
//! 4. **A change to it cannot be shown here** (a newer build made it, on another device or
//!    in another tab): the editor takes no typing from then on, since none would be stored,
//!    and says so (`local_store::check_editable`).

use rinch_core::Signal;

use crate::local_store::{NotAttached, SurfaceId};
use crate::rinch_backend::EditorHandle;

use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The stall text most recently logged for each surface (pane, P10b), so a stall is
    /// logged once rather than once per keystroke — the condition can persist for the
    /// whole time the author keeps typing into the unsupported block.
    static LAST_LOGGED: RefCell<HashMap<SurfaceId, String>> = RefCell::new(HashMap::new());
}

/// Why this surface's body is not reaching the server, if it isn't — mid-session
/// stall first, then the seed-time refusal.
///
/// `None` for a book where sync does not carry the body: there the REST PUT sends
/// `content` and a collab refusal costs nothing but the local-first cache.
fn reason(surface: SurfaceId, handle: &EditorHandle, book_id: &str) -> Option<NotAttached> {
    let seed = crate::local_store::seed_stall(surface);
    if matches!(seed, Some(NotAttached::NotOpened(_) | NotAttached::Unreadable | NotAttached::NotEditable)) {
        return seed;
    }
    if !crate::sync::enabled_for_book(book_id) {
        return None;
    }
    handle.collab_outbound_stall().map(|e| NotAttached::Unsupported(e.to_string())).or(seed)
}

/// The save line of a body whose document could not be opened on this device.
pub(in crate::pages::book) const NOT_OPENED: &str =
    "Unsaved \u{2014} couldn\u{2019}t be opened for saving. Copy your changes and open it again.";

/// Consult the surface, and if the body is stalled put the save indicator in the one
/// state that is true — `"unsupported"`, rendered as "Unsaved — unsupported content", or
/// `"not-opened"` ([`NOT_OPENED`]).
///
/// Returns `true` when stalled, which every save path takes as a veto: letting the
/// REST round-trip complete would flip the indicator to `"saved"`, and for a cut-over
/// book that write carried no body at all. A refused save deliberately leaves the
/// surface *dirty*, so the text is still pending for whichever flush runs after the
/// author removes the unsupported content.
pub(in crate::pages::book) fn veto_if_stalled(
    surface: SurfaceId,
    handle: &EditorHandle,
    book_id: &str,
    save_status: Signal<&'static str>,
) -> bool {
    match reason(surface, handle, book_id) {
        Some(why) => {
            let (status, text) = match why {
                NotAttached::Unsupported(text) => ("unsupported", text),
                NotAttached::NotOpened(text) => ("not-opened", text),
                NotAttached::NotEditable => ("not-editable", "a change to this text does not read here".to_string()),
                NotAttached::Unreadable => ("unreadable", "there is no text of it here to go with".to_string()),
            };
            // The error names the node type, which is the only actionable part of
            // this for whoever reads the console.
            let fresh = LAST_LOGGED.with(|l| {
                let mut l = l.borrow_mut();
                if l.get(&surface).map(String::as_str) == Some(text.as_str()) {
                    false
                } else {
                    l.insert(surface, text.clone());
                    true
                }
            });
            if fresh {
                log::warn!(
                    "body {status}: this edit is not stored or sent, and will not be until \
                     that is put right: {text}"
                );
            }
            save_status.set(status);
            true
        }
        None => {
            // Cleared, so a later recurrence logs again rather than being swallowed
            // as a duplicate of a stall the author already resolved.
            LAST_LOGGED.with(|l| l.borrow_mut().remove(&surface));
            false
        }
    }
}
