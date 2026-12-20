//! Duplicate as draft (phase P, P9e; `docs/phase-p9-manuscripts.md` §4).
//!
//! The root row's menu offers **Draft 2 from this manuscript** (numbered as the
//! suggested title is, `binder_model::draft_label`). Its sheet suggests "*Title* — draft
//! 2", editable, and then asks the server for the copy
//! (`POST /api/books/{id}/manuscripts/{root}/duplicate`): only the server is sure to hold
//! every body, and it copies what it holds, so this device's unsent work in that
//! manuscript (its project and the bodies the manuscript names) is sent first and waited
//! for ("Sending this device's last changes first…"): what this tab holds unsent and what
//! the device's store marks unsent (another tab's work too), re-sent every
//! [`RESEND_MS`] so a backoff does not outlast the wait. Offline it is refused at once,
//! as it is when some of that work will not be sent this session (given up, or a sign-in
//! wanted; the chapters named), and a wait that does not end is given up after
//! `binder_model::DUP_WAIT_LIMIT_MS`, naming what is still unsent. The new manuscript's
//! id is minted when the sheet opens and sent with the request, so asking again after
//! an answer was lost gets the copy already made (the server answers 200), never a
//! second one. The new manuscript reaches the device with its project
//! (`local_book::pull_soon`) and opens by the pending-open rule
//! (`manuscripts::open_when_live`).

use rinch::prelude::*;
// The server's answers that leave the sheet's id spent: an id already used for something
// else, or the copy made under it now in the trash.
use plotweb_crdt::project::duplicate::{COPY_IN_THE_TRASH, ID_IN_USE};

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
/// A request that got no answer: it may have reached the server.
pub(super) const NO_ANSWER: &str = "The server did not answer, so the copy may have been made: check the binder. \
     Making the copy again is safe; it will not make a second one.";
/// What the sheet says after a new id was minted for those.
pub(super) const PRESS_AGAIN: &str = "The copy was not made. Press Make the copy again to make it.";
const UNCHECKED: &str = "This device's unsent changes could not be checked, so the copy was not made. Try again.";
const SENDING: &str = "Sending this device's last changes first\u{2026}";
const COPYING: &str = "Copying\u{2026}";
/// How often the wait looks again.
const TICK_MS: u32 = 250;
/// How often the wait sends what is still unsent again (cutting a backoff short).
const RESEND_MS: u32 = 2_000;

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
    let source = store
        .binder
        .with(|b| b.as_ref().and_then(|v| v.manuscript_title(root)))
        .unwrap_or_default();
    state.binder_menu.set(None);
    state.dup_title.set(title);
    state.dup_source.set(source);
    state.dup_id.set(uuid::Uuid::new_v4().to_string());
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
    // A copy of the whole manuscript: every pane is written out first (§7.4).
    super::flush::flush_all(state, store);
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
    let wanted = move |label: &str| label == project || docs.contains(label);
    crate::local_store::spawn(async move {
        // The device's store first: another tab's unsent work, and markers this tab has
        // not loaded yet, are taken into this tab's unsent set (and so sent below).
        let stored = crate::sync::stored_unsent_among(&book, &wanted).await;
        if !still_asked(state, &root) {
            return;
        }
        if let Err(e) = stored {
            log::warn!("duplicate: could not read this device's unsent set: {e}");
            refuse(state, UNCHECKED);
            return;
        }
        let unsent = crate::sync::unsent_among(&book, &wanted);
        let stuck: Vec<(String, crate::sync::Stuck)> =
            unsent.iter().filter_map(|l| crate::sync::stuck(l).map(|why| (l.clone(), why))).collect();
        let names = |labels: &[String]| {
            crate::local_book::with_open_project(&book, |p| binder_model::unsent_names(&p.tree(), &root, labels))
                .unwrap_or_default()
        };
        let step = binder_model::dup_wait(
            crate::platform::is_offline(),
            crate::sync::book_is_held(&book),
            unsent.len(),
            stuck.len(),
            waited_ms,
        );
        match step {
            DupWait::Offline => refuse(state, OFFLINE),
            DupWait::Held => refuse(state, crate::api::HELD_MESSAGE),
            DupWait::Stuck => {
                let sign_in = stuck.iter().any(|(_, why)| *why == crate::sync::Stuck::SignIn);
                let labels: Vec<String> = stuck.into_iter().map(|(label, _)| label).collect();
                refuse(state, &binder_model::dup_stuck_message(&names(&labels), sign_in));
            }
            DupWait::TooLong => refuse(state, &binder_model::dup_too_long_message(&names(&unsent))),
            DupWait::Ready => ask(state, store, root, book),
            DupWait::Waiting(_) => {
                if waited_ms % RESEND_MS == 0 {
                    crate::sync::send_now(&book, &unsent);
                }
                rinch_core::reactive::unowned(|| {
                    rinch_core::set_timeout(TICK_MS, move || wait(state, store, root, waited_ms + TICK_MS))
                });
            }
        }
    });
}

fn ask(state: BookState, store: AppStore, root: String, book: String) {
    state.dup_phase.set(DupPhase::Copying);
    let title = state.dup_title.get().trim().to_string();
    // The same id every time this sheet asks: a retry gets the copy already made.
    let body = serde_json::json!({ "title": title, "id": state.dup_id.get() });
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
            // No answer: the request may have reached the server (the binder shows it
            // once the project arrives; asking again answers with it).
            Err(e) if e.status == 0 && !e.is_held() => refuse(state, NO_ANSWER),
            // This id is spent: a new one, so pressing again makes a new copy (a retry of
            // the same request is still safe, the 200 above covers it).
            Err(e) if e.status == 409 && e.message == ID_IN_USE => {
                state.dup_id.set(uuid::Uuid::new_v4().to_string());
                refuse(state, PRESS_AGAIN);
            }
            Err(e) if e.status == 409 && e.message == COPY_IN_THE_TRASH => {
                state.dup_id.set(uuid::Uuid::new_v4().to_string());
                refuse(state, "That copy was made and is now in the trash. Press Make the copy again for a new one.");
            }
            Err(e) => refuse(state, &e.message),
        }
    });
}

/// The Duplicate as draft sheet.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let BookState { dup_ms, dup_title, dup_phase, dup_error, dup_source, .. } = state;
    // The title the sheet opened with: it still reads so while the sheet closes.
    let source_title = move || Some(dup_source.get()).filter(|t| !t.trim().is_empty());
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
