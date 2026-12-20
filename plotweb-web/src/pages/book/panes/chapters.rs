//! Opening a section in the chapter editor, and the word counts and the inline title
//! field the binder, the manuscript view and the editor share.

use rinch::prelude::*;
// `JsCast` is only used inside `web_only!` blocks now (the inline title input
// went cross-backend), so the import is wasm-only too.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
use plotweb_common::Chapter;

use crate::api;
use crate::pages::editor_utils;
use crate::store::AppStore;

use super::super::state::{BookState, PaneState};
use super::super::{stage, surface};
use super::super::BookPane;
#[cfg(target_arch = "wasm32")]
use super::editor::scroll_to_text_in_editor;

/// Record the open chapter's live word count in the chapter list.
///
/// `Chapter::word_count` only ever arrives from REST (the book load), so without this
/// an edited chapter keeps the count it was loaded with (0 for a new chapter) in the
/// binder and the project's total until the book is reloaded. Both
/// copies are written: `store.chapters`, and the REST snapshot `local_book`'s
/// projection re-paints it from (or the next projection would put the old count back).
/// Writes nothing when the count already matches, so a quiet edit does not re-render
/// every list row.
pub(in crate::pages::book) fn record_chapter_word_count(
    store: AppStore,
    bid: &str,
    chapter_id: &str,
    count: u64,
) {
    let stale = store
        .chapters
        .with(|cs| cs.iter().any(|c| c.id == chapter_id && c.word_count != count));
    if stale {
        store.chapters.update(|cs| {
            if let Some(c) = cs.iter_mut().find(|c| c.id == chapter_id) {
                c.word_count = count;
            }
        });
    }
    // A binder book's per-body counts (P7c): the open body's live count wins.
    if store.binder.with(|b| b.is_some()) {
        let doc = crate::local_project::body_name(bid, chapter_id, crate::local_store::BodyKind::Chapter);
        if store.word_counts.with(|w| w.get(&doc) != Some(&count)) {
            store.word_counts.update(|w| {
                w.insert(doc, count);
            });
        }
    }
    // The projection's snapshot too. For a project-backed book that includes a chapter
    // REST never listed (made here or learned from the project), which the project-mode
    // chapter list would otherwise paint back to 0.
    if let Some(row) = store.chapters.with(|cs| cs.iter().find(|c| c.id == chapter_id).cloned()) {
        crate::local_book::record_word_count(bid, &row, count);
    }
}

/// "3,140" — full comma-grouped count, where there's room
/// for the exact number (the project's total). The binder rows' abbreviated "3.1k" is a different
/// helper ([`abbreviate_word_count`]) because the two surfaces have different
/// space budgets, not because the underlying count differs.
pub(in crate::pages::book) fn format_word_count_full(count: u64) -> String {
    let s = count.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

/// "3.1k" — abbreviated count for a binder row, which has one line and no
/// room for "3,140". Mirrors `pages/dashboard.rs`'s private `format_word_count`
/// (same rounding rule) rather than sharing it, since that one isn't public.
pub(in crate::pages::book) fn abbreviate_word_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Open a section in `pane`'s editor, in scene mode (§3.2's click). Saves what the pane
/// showed if it was edited, clears its timers, loads the new one.
///
/// Nothing is shown twice (§8): a section another pane shows is focused there, and one
/// this pane already holds is left as it is (no reload, no flush).
pub(in crate::pages::book) fn do_switch_chapter(state: BookState, store: AppStore, pane: PaneState, new_chapter_id: &str) {
    do_switch_chapter_inner(state, store, pane, new_chapter_id, None);
}

pub(in crate::pages::book) fn do_switch_chapter_inner(
    state: BookState,
    store: AppStore,
    pane: PaneState,
    new_chapter_id: &str,
    pending_scroll: Option<Signal<Option<(String, String)>>>,
) {
    let state = state.at(pane);
    let view = crate::panes_model::View::Node(new_chapter_id.to_string());
    if let Some(other) = surface::shown_elsewhere(state, pane, &view) {
        stage::shown_there(state, other);
        store.sidebar_open.set(false);
        if let Some(other) = state.pane(other) {
            scroll_when_held(other, new_chapter_id, pending_scroll);
        }
        return;
    }
    if surface::holds(pane, new_chapter_id, surface::Mode::Scene) {
        // Still the author's latest open in this pane: a note on its way to it is late.
        pane.begin_request();
        surface::focus(state, pane.id);
        scroll_when_held(pane, new_chapter_id, pending_scroll);
        store.sidebar_open.set(false);
        return;
    }
    // A scene opened from anywhere makes its manuscript the open one (P9c, §5.1).
    // Write out what the pane shows (`set_view` does, before the view moves: the scene or
    // note being left, if edited, and a title still waiting), then show this one.
    let in_manuscript = pane.manuscript.get();
    let opened = stage::together(state, || {
        super::super::open_ms::follow(state, store, new_chapter_id);
        let opened = surface::set_view(state, store, pane, BookPane::Editor(new_chapter_id.to_string()));
        if state.split && opened == crate::panes_model::Opened::Refused {
            pane.manuscript.set(in_manuscript);
        }
        opened
    });
    if state.split && opened == crate::panes_model::Opened::Refused {
        return;
    }
    load_chapter(state, store, pane, new_chapter_id, pending_scroll);
}

/// A feedback item's quote, scrolled to in `pane`, which already holds `chapter_id`.
fn scroll_when_held(pane: PaneState, chapter_id: &str, pending_scroll: Option<Signal<Option<(String, String)>>>) {
    if pane.loaded.get().as_deref() != Some(chapter_id) {
        return;
    }
    if let Some(scroll_signal) = pending_scroll
        && let Some((selected_text, context_block)) = scroll_signal.get()
    {
        scroll_signal.set(None);
        let _ = (&selected_text, &context_block);
        crate::web_only! {
            scroll_to_text_in_editor(pane.id, &selected_text, &context_block);
        }
    }
}

/// Load section `new_cid` into `pane`'s editor, which shows it already
/// ([`surface::set_view`] ran, or it is opened again: [`surface::reopen`]).
pub(in crate::pages::book) fn load_chapter(
    state: BookState,
    store: AppStore,
    pane: PaneState,
    new_chapter_id: &str,
    pending_scroll: Option<Signal<Option<(String, String)>>>,
) {
    // As the page: on the desktop an answer is dropped with the scope that asked, and the
    // row clicked is drawn again before it comes. The pane would never open.
    state.owner.run(|| fetch_chapter(state, store, pane, new_chapter_id, pending_scroll));
}

fn fetch_chapter(
    state: BookState,
    store: AppStore,
    pane: PaneState,
    new_chapter_id: &str,
    pending_scroll: Option<Signal<Option<(String, String)>>>,
) {
    let bid = state.bid_signal.get();
    // Clear any pending auto-save timer (the leave wrote it).
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
        pane.timer.set(None);
    }
    let request = pane.begin_request();

    // The title field follows at once: until the fetch below lands it would hold the
    // title of the chapter being left, and typing in it would save that.
    let new_cid = new_chapter_id.to_string();
    let device_title = {
        let (bid, cid) = (bid.clone(), new_cid.clone());
        move || {
            crate::local_project::node_title(&bid, &cid)
                .or_else(|| store.chapters.with(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.title.clone())))
        }
    };
    pane.title.set(device_title().unwrap_or_default());
    pane.save_status.set("saved");
    store.sidebar_open.set(false);

    // Mark the editor as not-yet-loaded for the new chapter so a save can't fire
    // against `new_cid` while the model still holds the previous chapter (or note: the
    // pane has one editor for both).
    pane.loaded.set(None);
    // Nor may anything be typed: it would go to the node still in the editor, or (the
    // page's first) to none, and be replaced by what is fetched.
    crate::local_store::hold_for_text(pane.id, &pane.handle.get());
    api::get::<Chapter>(
        &format!("/api/books/{}/chapters/{}", bid, new_cid),
        move |result| {
        if !state.live() {
            return;
        }
        // A project-backed book's chapter can exist only on this device so far (made
        // here, its project not yet pushed: 404), or the server be out of reach: open
        // it from what this device has — the chapter row, and the body's local copy,
        // which `attach_chapter` adopts (phase P, P3: structure edits are offline-first).
        let result = match result {
            Err(_) if crate::local_book::is_project(&bid) => store
                .chapters
                .get()
                .into_iter()
                .find(|c| c.id == new_cid)
                // A node outside the section list (cut to the notes, excluded) made
                // here: from the project (P7c).
                .or_else(|| crate::local_book::node_as_chapter(&bid, &new_cid))
                .ok_or(()),
            other => other.map_err(|_| ()),
        };
        if result.is_err() {
            crate::local_book::notice(COULD_NOT_OPEN);
            if pane.is_request(request) {
                crate::local_store::text_did_not_come(pane.id);
            }
        }
        if let Ok(chapter) = result {
            // Bail if the user switched away while this fetch was in flight, so a
            // slow stale response can't clobber the now-current chapter's editor. The
            // pane must still show it, and this must still be the pane's latest open
            // (§7.3 rule 2).
            if !surface::still_shows(pane, &new_cid, surface::Mode::Scene) || !pane.is_request(request) {
                return;
            }
            // This device's copy of the book is the truth for titles: the server may not
            // have heard of a rename made here yet. And if the author is already typing
            // a new one, that stays.
            if pane.title_timer.get().is_none() {
                pane.title.set(device_title().unwrap_or_else(|| chapter.title.clone()));
            }
            pane.word_count.set(chapter.word_count);

            // Load into the editor model (synchronous). Legacy-tolerant: DocNode JSON
            // if it parses, else the legacy Markdown → HTML path.
            let handle = pane.handle.get();
            editor_utils::load_chapter_content(&handle, &chapter.content);
            handle.set_dark_mode(store.dark_mode.get());

            // The model now reflects the current chapter — save-on-leave / autosave
            // may safely persist it.
            pane.loaded.set(Some(new_cid.clone()));
            pane.scene_loaded.set(Some(new_cid.clone()));
            // What a rescued copy is compared against (see `store.open_body`).
            surface::note_open_body(
                store,
                crate::local_project::body_name(&bid, &new_cid, crate::local_store::BodyKind::Chapter),
                chapter.content.clone(),
            );
            // Freshly loaded: nothing to save until the author changes something.
            pane.dirty.set(false);
            pane.text_edited.set(false);

            // Local-first (Phase 2 · Slice 1 · deliverable 1): back this chapter body
            // with a durable document in rinch-storage.
            // If a local doc exists it is adopted (guest + delta replay); otherwise
            // the just-loaded REST content seeds a fresh host doc. Every subsequent
            // keystroke's change delta is persisted locally.
            crate::local_store::attach_chapter(
                pane.id,
                handle.clone(),
                bid.clone(),
                new_cid.clone(),
                chapter.content.clone(),
            );

            // Execute pending feedback scroll if any (walks the editor's rendered
            // text nodes in this pane's editor). Delay a tick to let the view settle.
            if let Some(scroll_signal) = pending_scroll {
                if let Some((selected_text, context_block)) = scroll_signal.get() {
                    // Clearing the pending scroll is target-independent.
                    scroll_signal.set(None);
                    // Web-only: `scroll_to_text_in_editor` walks the DOM editor's
                    // rendered text nodes, so the scroll itself can't run natively.
                    let _ = (&selected_text, &context_block);
                    crate::web_only! {
                        let surface_id = pane.id;
                        let closure2 = wasm_bindgen::closure::Closure::once(move || {
                            scroll_to_text_in_editor(surface_id, &selected_text, &context_block);
                        });
                        if let Some(w) = crate::platform::window() {
                            w.set_timeout_with_callback_and_timeout_and_arguments_0(
                                closure2.as_ref().unchecked_ref(),
                                50,
                            ).ok();
                        }
                        closure2.forget();
                    }
                }
            }
        }
        },
    );
}

/// What opening something says when neither the server nor this device has it.
pub(in crate::pages::book) const COULD_NOT_OPEN: &str =
    "That could not be opened: the server could not be reached. Check your connection and try again.";

/// The inline title field of a binder row being named or renamed (only one is ever in
/// edit mode at a time).
///
/// Enter commits, Escape cancels, and losing focus commits, on **both**
/// backends: the handlers are rinch's own `onkeydown` / `onblur` element
/// props, and focus goes through `NodeHandle::focus`. This used to be wired
/// with browser-only DOM listeners, which left the desktop app with no way to
/// commit a rename at all — the field took typing and then
/// went nowhere.
///
/// The field focuses itself once mounted, which covers every entry point. `set_timeout(0)` because the
/// node is not in the document until the `if` branch that holds it has been
/// inserted, which happens after this returns.
pub(in crate::pages::book) fn inline_title_input(
    __scope: &mut RenderScope,
    placeholder: &'static str,
    title: Signal<String>,
    on_commit: impl Fn() + 'static + Copy,
    on_cancel: impl Fn() + 'static + Copy,
) -> NodeHandle {
    // Enter and Escape resolve the field, and the row then unmounts, taking
    // focus with it — which is a blur. Without this, Enter would commit and
    // then commit again (empty, post-clear) from that blur, and Escape would
    // cancel and then re-commit the discarded text.
    let resolved = std::rc::Rc::new(std::cell::Cell::new(false));
    let resolved_for_blur = resolved.clone();

    let input = rsx! {
        input {
            id: "chapter-inline-title",
            class: "t crow-edit-input",
            placeholder: placeholder,
            value: {move || title.get()},
            oninput: move |v: String| title.set(v),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                let enter = e.key == "Enter" && !e.shift;
                let escape = e.key == "Escape";
                if !enter && !escape {
                    return false;
                }
                if !resolved.replace(true) {
                    if enter { on_commit() } else { on_cancel() }
                }
                true
            },
            onblur: move || {
                if !resolved_for_blur.replace(true) {
                    on_commit();
                }
            },
        }
    };
    let target = input.clone();
    rinch_core::set_timeout(0, move || target.focus());
    input
}
