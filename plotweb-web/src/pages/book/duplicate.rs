//! Duplicate as draft (phase P, P9e; `docs/phase-p9-manuscripts.md` §4).
//!
//! The root row's menu offers **Draft 2 from this manuscript** (numbered as the
//! suggested title is, `binder_model::draft_label`). Its sheet suggests "*Title* — draft
//! 2", editable, and then asks the server for the copy
//! (`POST /api/books/{id}/manuscripts/{root}/duplicate`): only the server is sure to hold
//! every body, and it copies what it holds, so this device's unsent work in that
//! manuscript (its project and the bodies the manuscript names) is sent first and waited
//! for ("Sending this device's last changes first…"). Offline it is refused at once, and
//! a wait that does not end is given up after `binder_model::DUP_WAIT_LIMIT_MS`. The new
//! manuscript reaches the device with its project (`local_book::pull_soon`) and opens by
//! the pending-open rule (`manuscripts::open_when_live`).

use rinch::prelude::*;

use crate::binder_model::{self, DupWait};
use crate::components::sheet::Sheet;
use crate::store::AppStore;

use super::state::BookState;

/// What the sheet is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DupPhase {
    /// Waiting for the author.
    Asking,
    /// Sending this device's unsent work first.
    Sending,
    /// Asked the server; waiting for its answer.
    Copying,
}

pub(super) const OFFLINE: &str = "Duplicating needs a connection. Try again when you are back online.";
pub(super) const STILL_UNSENT: &str =
    "This device's last changes have not reached the server yet, so the copy was not made. Try again in a moment.";
const SENDING: &str = "Sending this device's last changes first\u{2026}";
const COPYING: &str = "Copying\u{2026}";
/// How often the wait looks again.
const TICK_MS: u32 = 250;

#[derive(serde::Deserialize)]
struct Made {
    manuscript: MadeManuscript,
}

#[derive(serde::Deserialize)]
struct MadeManuscript {
    id: String,
}

/// The menu entry's label for manuscript `root`.
pub(super) fn label(state: BookState, root: &str) -> String {
    crate::local_book::with_open_project(&state.bid_signal.get(), |p| binder_model::draft_label(&p.tree(), root))
        .unwrap_or_else(|| "Duplicate as draft".to_string())
}

/// Open the sheet for copying manuscript `root`.
pub(super) fn open(state: BookState, store: AppStore, root: &str) {
    let title = crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
        plotweb_common::tree::draft_title(&p.tree(), root)
    })
    .unwrap_or_default();
    state.binder_menu.set(None);
    state.dup_title.set(title);
    state.dup_phase.set(DupPhase::Asking);
    state.dup_error.set(None);
    // On a phone the binder is a sheet of its own: this one takes its place.
    store.sidebar_open.set(false);
    state.dup_ms.set(Some(root.to_string()));
}

fn close(state: BookState) {
    // A copy already asked for still lands, and opens if the author is still here.
    state.dup_ms.set(None);
    state.dup_error.set(None);
    state.dup_phase.set(DupPhase::Asking);
}

fn refuse(state: BookState, why: &str) {
    state.dup_phase.set(DupPhase::Asking);
    state.dup_error.set(Some(why.to_string()));
}

/// The sheet's button: write what is open, then wait for this device's work to reach
/// the server before asking for the copy.
fn start(state: BookState, store: AppStore) {
    let Some(root) = state.dup_ms.get() else { return };
    if state.dup_phase.get() != DupPhase::Asking {
        return;
    }
    super::flush::flush_pending_edits(state, store);
    state.dup_error.set(None);
    state.dup_phase.set(DupPhase::Sending);
    wait(state, store, root, 0);
}

/// Whether the sheet still asks for this copy of `root` (closed, another opened, or the
/// page left: the wait ends quietly).
fn still_asked(state: BookState, root: &str) -> bool {
    state.live() && state.dup_ms.get().as_deref() == Some(root) && state.dup_phase.get() == DupPhase::Sending
}

fn wait(state: BookState, store: AppStore, root: String, waited_ms: u32) {
    if !still_asked(state, &root) {
        return;
    }
    let book = state.bid_signal.get();
    let docs = crate::local_book::with_open_project(&book, |p| binder_model::manuscript_docs(&p.tree(), &root))
        .unwrap_or_default();
    let project = format!("project:{book}");
    let unsent = crate::sync::unsent_among(&book, |label| label == project || docs.contains(label));
    let step = binder_model::dup_wait(
        crate::platform::is_offline(),
        crate::sync::book_is_held(&book),
        unsent.len(),
        waited_ms,
    );
    match step {
        DupWait::Offline => refuse(state, OFFLINE),
        DupWait::Held => refuse(state, crate::api::HELD_MESSAGE),
        DupWait::TooLong => refuse(state, STILL_UNSENT),
        DupWait::Ready => ask(state, store, root, book),
        DupWait::Waiting(_) => {
            if waited_ms == 0 {
                crate::sync::send_now(&book, &unsent);
            }
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(TICK_MS, move || wait(state, store, root, waited_ms + TICK_MS))
            });
        }
    }
}

fn ask(state: BookState, store: AppStore, root: String, book: String) {
    state.dup_phase.set(DupPhase::Copying);
    let title = state.dup_title.get().trim().to_string();
    let body = serde_json::json!({ "title": title });
    let url = format!("/api/books/{book}/manuscripts/{root}/duplicate");
    crate::api::post::<_, Made>(&url, &body, move |reply| {
        // The new manuscript arrives with the project, whether or not this page is
        // still open to show it.
        crate::local_book::pull_soon(&book);
        if !state.live() {
            return;
        }
        match reply {
            Ok(made) => {
                crate::local_book::refresh_word_counts(&book, store);
                let asked_here = state.dup_ms.get().as_deref() == Some(root.as_str());
                close(state);
                if asked_here {
                    super::manuscripts::open_when_live(state, store, made.manuscript.id);
                }
            }
            Err(e) if e.status == 0 && !e.is_held() => refuse(state, OFFLINE),
            Err(e) => refuse(state, &e.message),
        }
    });
}

/// The Duplicate as draft sheet.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let BookState { dup_ms, dup_title, dup_phase, dup_error, .. } = state;
    let source_title = move || {
        dup_ms.get().and_then(|root| store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))))
    };
    rsx! {
        Sheet {
            opened_fn: move || dup_ms.get().is_some(),
            onclose: move || close(state),
            title: "Duplicate as draft",
            div { id: "duplicate-manuscript",
                TextInput {
                    label: "Title",
                    placeholder: "A title",
                    value_fn: move || dup_title.get(),
                    oninput: move |v: String| dup_title.set(v),
                    onsubmit: move || start(state, store),
                }
                Space { h: "sm" }
                Text { size: "sm", color: "dimmed",
                    {move || format!(
                        "A new manuscript with the text of {} as it stands now: every chapter, scene and note in it, its settings and scene cards. Feedback, beta links and history stay with {}.",
                        source_title().unwrap_or_else(|| "this manuscript".to_string()),
                        source_title().map(|_| "the original").unwrap_or("it"),
                    )}
                }
                if dup_phase.get() != DupPhase::Asking {
                    Space { h: "xs" }
                    div { id: "duplicate-progress",
                        Text { size: "sm", color: "dimmed",
                            {move || if dup_phase.get() == DupPhase::Copying { COPYING } else { SENDING }}
                        }
                    }
                }
                if dup_error.get().is_some() {
                    Space { h: "xs" }
                    div { id: "duplicate-error",
                        Text { size: "sm", color: "red", {move || dup_error.get().unwrap_or_default()} }
                    }
                }
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button { variant: "subtle", onclick: move || close(state), "Cancel" }
                    // A second press while it works is ignored (`start`).
                    Button { onclick: move || start(state, store), "Make the copy" }
                }
            }
        }
    }
}
