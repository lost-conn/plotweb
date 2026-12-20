//! Making and deleting manuscripts (phase P, P9d; `docs/phase-p9-manuscripts.md` §3.1,
//! §3.2, Q9).
//!
//! **New manuscript** opens a sheet (a bottom sheet on a phone) asking for a title and
//! showing the level stack it will get, editable there; every other setting is copied
//! from the manuscript the author is in (`binder_model::new_manuscript_meta`). It is
//! made on this device (`local_project::binder_create_manuscript`, one change, synced as
//! `project:`) and becomes the open manuscript, its view in front.
//!
//! **Delete manuscript** (the root row's menu) asks first, naming its words, its parts
//! and its beta links (`binder_model::delete_manuscript_text`), then moves it to the
//! trash whole, with an Undo, like any delete. Its trash row has **Restore** and
//! **History** (read-only while it is in the trash).

use rinch::prelude::*;

use crate::binder_model;
use crate::components::dialog::Dialog;
use crate::components::sheet::Sheet;
use crate::store::AppStore;

use super::stage::{self, How};
use super::BookPane;
use super::state::BookState;

/// What the sheet says when the title is empty.
pub(super) const NEEDS_TITLE: &str = "Give the manuscript a title.";
/// ...and when the stack names no level.
pub(super) const NEEDS_LEVEL: &str = "Give it at least one level, such as Chapter.";
/// What deleting a manuscript says when it is no longer there to delete (another device
/// trashed it while the confirm was open).
pub(super) const ALREADY_GONE: &str = "That manuscript is already in the trash.";
/// ...and when the write was not made (the reason, if any, is in the notice banner).
pub(super) const NOT_MADE: &str = "The manuscript was not made.";

/// Open the New manuscript sheet, its stack that of the manuscript the author is in.
pub(super) fn open_new(state: BookState, store: AppStore) {
    let from = super::open_ms::current(state, store);
    let meta = from
        .as_deref()
        .and_then(|root| store.binder.with(|b| b.as_ref().and_then(|v| v.meta_of(root).cloned())));
    state.binder_menu.set(None);
    state.new_ms_from.set(from);
    state.new_ms_title.set(String::new());
    state.new_ms_levels.set(binder_model::new_manuscript_levels(meta.as_ref()).join(" \u{203a} "));
    state.new_ms_error.set(None);
    // On a phone the binder is a sheet of its own: the dialog takes its place.
    store.sidebar_open.set(false);
    state.new_ms_open.set(true);
}

fn close_new(state: BookState) {
    state.new_ms_open.set(false);
    state.new_ms_error.set(None);
}

/// Make the manuscript the sheet describes, and open it.
fn create(state: BookState, store: AppStore) {
    let title = state.new_ms_title.get().trim().to_string();
    if title.is_empty() {
        state.new_ms_error.set(Some(NEEDS_TITLE.to_string()));
        return;
    }
    let levels = super::panes::manuscript::parse_stack(&state.new_ms_levels.get());
    if levels.is_empty() {
        state.new_ms_error.set(Some(NEEDS_LEVEL.to_string()));
        return;
    }
    let from = state.new_ms_from.get();
    let from_meta = from
        .as_deref()
        .and_then(|root| store.binder.with(|b| b.as_ref().and_then(|v| v.meta_of(root).cloned())));
    let meta = binder_model::new_manuscript_meta(from_meta.as_ref(), levels);
    // Acts on the book as a whole: every pane is written out (§7.4).
    super::flush::flush_all(state, store);
    match crate::local_project::binder_create_manuscript(&state.bid_signal.get(), &title, &meta) {
        Some(root) => {
            close_new(state);
            open_when_live(state, store, root);
        }
        None => state.new_ms_error.set(Some(NOT_MADE.to_string())),
    }
}

/// A manuscript waiting to be opened ([`open_when_live`]), with where the author was
/// when it was asked for: the page, what its main pane showed, and the manuscript they
/// had chosen (`BookState.manuscript`).
#[derive(Clone, PartialEq)]
pub(super) struct PendingOpen {
    root: String,
    page: u64,
    pane: BookPane,
    open: Option<String>,
}

/// Where the author is now, as [`PendingOpen`] records it.
struct Here<'a> {
    page: Option<u64>,
    pane: &'a BookPane,
    open: &'a Option<String>,
}

/// What to do with a pending open now.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The binder does not show it yet.
    Wait,
    /// The author has gone elsewhere since (another page, another pane on this one, or
    /// another manuscript): it is never opened late, over what they are doing.
    Drop,
    Open,
}

fn step(pending: &PendingOpen, now: Here<'_>, shown: bool) -> Step {
    if now.page != Some(pending.page) || *now.pane != pending.pane || *now.open != pending.open {
        Step::Drop
    } else if shown {
        Step::Open
    } else {
        Step::Wait
    }
}

/// Make `root` the open manuscript, its view in front, as soon as the binder shows it
/// (the device's copy is rebuilt into the binder a moment after a write, and an import
/// as a new manuscript learns it from the server, which offline can take until the next
/// sync), unless the author has moved on meanwhile.
pub(super) fn open_when_live(state: BookState, store: AppStore, root: String) {
    if !state.live() {
        return;
    }
    state.new_ms_pending.set(Some(PendingOpen {
        root,
        page: state.page,
        pane: state.focused().view.get(),
        open: state.manuscript.get(),
    }));
    open_pending(state, store);
}

fn open_pending(state: BookState, store: AppStore) {
    let Some(pending) = state.new_ms_pending.get() else { return };
    let page_now = state.live().then_some(state.page);
    let shown = store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(&pending.root)));
    let focused = state.focused();
    let (pane, open) = (focused.view.get(), state.manuscript.get());
    match step(&pending, Here { page: page_now, pane: &pane, open: &open }, shown) {
        Step::Wait => {}
        Step::Drop => state.new_ms_pending.set(None),
        Step::Open => {
            state.new_ms_pending.set(None);
            if state.split {
                let view = crate::panes_model::View::Manuscript(Some(pending.root));
                if let Some(pane) = stage::place(state, store, &view, How::Click) {
                    stage::show_view(state, store, pane, &view, super::surface::Move::Open);
                }
                return;
            }
            // Leaving whatever is open: its pending text and title are written first
            // (before the open manuscript changes under it), and again by `set_view`.
            super::flush::flush_surface(state, store, focused);
            super::open_ms::open(state, store, &pending.root);
            super::surface::set_view(state, store, focused, BookPane::Chapters);
        }
    }
}

/// The page's effect for [`open_when_live`]: it runs when the binder changes, and when
/// the author moves to another pane or manuscript (which drops the pending open).
pub(super) fn install(__scope: &mut RenderScope, state: BookState, store: AppStore) {
    __scope.create_effect(move || {
        store.binder.with(|_| ());
        state.focused().view.with(|_| ());
        state.manuscript.with(|_| ());
        if state.new_ms_pending.with(|p| p.is_some()) {
            rinch_core::untracked(|| open_pending(state, store));
        }
    });
}

/// Ask before deleting manuscript `root` (Q9).
pub(super) fn ask_delete(state: BookState, root: &str) {
    state.binder_menu.set(None);
    state.delete_ms.set(Some(root.to_string()));
}

/// The confirm's text for manuscript `root`, as the device holds it now.
fn delete_text(state: BookState, store: AppStore, root: &str) -> String {
    let Some((title, words, stored_primary, meta)) = store.binder.with(|b| {
        b.as_ref().map(|v| {
            (
                v.manuscript_title(root).unwrap_or_default(),
                binder_model::words_of(v.included_bodies(root), &store.word_counts.get()),
                v.stored_primary.clone(),
                v.meta_of(root).cloned(),
            )
        })
    }) else {
        return String::new();
    };
    let counts = meta
        .and_then(|meta| {
            crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
                plotweb_crdt::project::binder::role_counts(&p.tree(), root, &meta)
            })
        })
        .unwrap_or_default();
    // A link naming no manuscript reads the stored primary, else (none recorded) the
    // book's own root, as the server resolves it.
    let book = state.bid_signal.get();
    let default_root = stored_primary.unwrap_or(book);
    let (live, pinned) = binder_model::links_of_manuscript(&state.beta_links.get(), root, &default_root);
    binder_model::delete_manuscript_text(&title, words, &counts, live, pinned)
}

/// Open manuscript `root`'s versions, in the trash or not: read-only while it is there.
pub(super) fn open_history(state: BookState, store: AppStore, root: &str) {
    if state.split {
        stage::open_tool_view(state, store, crate::panes_model::View::History(Some(root.to_string())), How::pressed());
        return;
    }
    // `set_view` writes the pane out first; these versions shown already are focused (§8).
    let previous = state.history_of.get();
    state.history_of.set(Some(root.to_string()));
    store.sidebar_open.set(false);
    match super::surface::set_view(state, store, state.focused(), BookPane::History) {
        crate::panes_model::Opened::Placed(_) => state.history.reload(&state.bid_signal.get(), Some(root.to_string())),
        _ => {
            if previous.as_deref() != Some(root) {
                state.history_of.set(previous);
            }
        }
    }
}

/// The New manuscript sheet and the Delete manuscript confirm.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let BookState { new_ms_open, new_ms_title, new_ms_levels, new_ms_error, delete_ms, .. } = state;
    let from_title = move || {
        state
            .new_ms_from
            .get()
            .and_then(|root| store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))))
    };
    rsx! {
        Fragment {
            Sheet {
                opened_fn: move || new_ms_open.get(),
                onclose: move || close_new(state),
                title: "New manuscript",
                div { id: "new-manuscript",
                    TextInput {
                        label: "Title",
                        placeholder: "A title",
                        value_fn: move || new_ms_title.get(),
                        oninput: move |v: String| new_ms_title.set(v),
                        onsubmit: move || create(state, store),
                    }
                    Space { h: "sm" }
                    TextInput {
                        label: "Level stack",
                        placeholder: "Chapter \u{203a} Scene",
                        value_fn: move || new_ms_levels.get(),
                        oninput: move |v: String| new_ms_levels.set(v),
                        onsubmit: move || create(state, store),
                    }
                    Text { size: "xs", color: "dimmed",
                        "What each depth is called, outermost first: \u{201c}Part \u{203a} Chapter \u{203a} Scene\u{201d}, or one level for a story."
                    }
                    Space { h: "sm" }
                    Text { size: "sm", color: "dimmed",
                        {move || match from_title() {
                            Some(t) => format!("Numbering, reader pages and typography are copied from {t}. It starts empty, with no front matter or cover of its own."),
                            None => "It starts empty, with no front matter or cover of its own.".to_string(),
                        }}
                    }
                    if new_ms_error.get().is_some() {
                        Space { h: "xs" }
                        div { id: "new-manuscript-error",
                            Text { size: "sm", color: "red", {move || new_ms_error.get().unwrap_or_default()} }
                        }
                    }
                    Space { h: "lg" }
                    Group {
                        justify: "flex-end",
                        Button { variant: "subtle", onclick: move || close_new(state), "Cancel" }
                        Button { onclick: move || create(state, store), "Make manuscript" }
                    }
                }
            }

            Dialog {
                opened_fn: move || delete_ms.get().is_some(),
                onclose: move || delete_ms.set(None),
                title: "Delete this manuscript?",
                danger: true,
                confirm_label: "Delete manuscript",
                onconfirm: move || {
                    if let Some(root) = delete_ms.get() {
                        delete_ms.set(None);
                        // Trashed on another device while the confirm was open.
                        if store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(&root))) {
                            super::binder::delete_and_tell(state, store, &root);
                        } else {
                            crate::local_book::notice(ALREADY_GONE);
                        }
                    }
                },
                div { id: "delete-manuscript",
                    Text { size: "sm",
                        {move || delete_ms.get().map(|root| delete_text(state, store, &root)).unwrap_or_default()}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(pane: BookPane) -> PendingOpen {
        PendingOpen { root: "ms2".into(), page: 7, pane, open: Some("b".into()) }
    }

    /// `step` with the author on `page`, `pane`, the manuscript they asked from ("b").
    fn at(p: &PendingOpen, page: Option<u64>, pane: BookPane, shown: bool) -> Step {
        step(p, Here { page, pane: &pane, open: &Some("b".into()) }, shown)
    }

    /// Review round 1: a manuscript made (or imported) waits for the binder, and is never
    /// opened late over what the author has turned to meanwhile.
    #[test]
    fn a_pending_open_waits_for_the_binder_and_never_jumps_late() {
        let p = pending(BookPane::Chapters);
        assert_eq!(at(&p, Some(7), BookPane::Chapters, false), Step::Wait);
        assert_eq!(at(&p, Some(7), BookPane::Chapters, true), Step::Open);
        // A note opened meanwhile (its title being typed): dropped, not opened over it.
        assert_eq!(at(&p, Some(7), BookPane::NoteEditor("n1".into()), false), Step::Drop);
        assert_eq!(at(&p, Some(7), BookPane::NoteEditor("n1".into()), true), Step::Drop);
        // Another scene, or another page (the book left, or opened again).
        assert_eq!(at(&p, Some(7), BookPane::Editor("c1".into()), true), Step::Drop);
        assert_eq!(at(&p, Some(8), BookPane::Chapters, true), Step::Drop);
        assert_eq!(at(&p, None, BookPane::Chapters, true), Step::Drop);
        // Asked for from a scene: opened while that scene is still what is shown.
        let from_scene = pending(BookPane::Editor("c1".into()));
        assert_eq!(at(&from_scene, Some(7), BookPane::Editor("c1".into()), true), Step::Open);
        assert_eq!(at(&from_scene, Some(7), BookPane::Editor("c2".into()), true), Step::Drop);
        // Another manuscript chosen meanwhile (its row clicked: the pane stays on
        // Chapters), or the choice cleared: dropped, never a jump from it.
        let elsewhere = |open: Option<&str>| {
            step(&p, Here { page: Some(7), pane: &BookPane::Chapters, open: &open.map(str::to_string) }, true)
        };
        assert_eq!(elsewhere(Some("ms3")), Step::Drop);
        assert_eq!(elsewhere(None), Step::Drop);
        assert_eq!(elsewhere(Some("b")), Step::Open);
    }
}
