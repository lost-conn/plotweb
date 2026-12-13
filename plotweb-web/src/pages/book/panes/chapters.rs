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

use super::super::state::BookState;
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

/// Switch to editing a chapter. Saves the current one if it was edited, clears timers,
/// loads the new one.
pub(in crate::pages::book) fn do_switch_chapter(state: BookState, store: AppStore, new_chapter_id: &str) {
    do_switch_chapter_inner(state, store, new_chapter_id, None);
}

pub(in crate::pages::book) fn do_switch_chapter_inner(
    state: BookState,
    store: AppStore,
    new_chapter_id: &str,
    pending_scroll: Option<Signal<Option<(String, String)>>>,
) {
    let BookState {
        active_pane,
        auto_save_timer_id,
        chapter_title_save_timer_id,
        save_status,
        editor_word_count,
        loaded_chapter_id,
        chapter_dirty,
        chapter_handle,
        chapter_title,
        ..
    } = state;
    let bid = state.bid_signal.get();
    // Clear any pending auto-save timer
    if let Some(h) = auto_save_timer_id.get() {
        rinch_core::clear_timeout(h);
        auto_save_timer_id.set(None);
    }

    // Make, then clear, any pending chapter-title save: its debounce has not fired yet,
    // and cancelling the timer alone would drop a title edited just before switching.
    if let Some(h) = chapter_title_save_timer_id.get() {
        rinch_core::clear_timeout(h);
        chapter_title_save_timer_id.set(None);
        if let BookPane::Editor(leaving_cid) = active_pane.get() {
            crate::local_project::rename_chapter(&bid, &leaving_cid, &chapter_title.get());
        }
    }

    // Save the chapter we're leaving — but ONLY if its content is the one currently
    // loaded in the editor model. While a switch is still loading (loaded_chapter_id
    // != the pane's chapter), the model holds the *previous* chapter's content;
    // reading it here and writing it to `current_id` would overwrite that chapter
    // with another chapter's content (the chapter-overwrite bug when switching
    // quickly between chapters).
    let leaving_id = match active_pane.get() {
        // ...and only if it was actually edited. Without that, leaving a chapter you
        // merely looked at rewrites it with whatever the editor was handed — which is
        // how a divergent or mis-loaded document overwrites the stored one.
        BookPane::Editor(id)
            if loaded_chapter_id.get().as_deref() == Some(id.as_str()) && chapter_dirty.get() =>
        {
            Some(id)
        }
        _ => None,
    };
    if let Some(current_id) = leaving_id {
        // Every edit is already in the body's own document, which sync carries; leaving
        // settles the count (the debounced one may not have fired for the last edits).
        record_chapter_word_count(
            store,
            &bid,
            &current_id,
            editor_utils::editor_word_count(&chapter_handle.get()),
        );
        chapter_dirty.set(false);
    }

    // Switch pane. The title field follows at once: until the fetch below lands it would
    // hold the title of the chapter being left, and typing in it would save that.
    let new_cid = new_chapter_id.to_string();
    let device_title = {
        let (bid, cid) = (bid.clone(), new_cid.clone());
        move || {
            crate::local_project::node_title(&bid, &cid)
                .or_else(|| store.chapters.with(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.title.clone())))
        }
    };
    chapter_title.set(device_title().unwrap_or_default());
    active_pane.set(BookPane::Editor(new_cid.clone()));
    save_status.set("saved");
    store.sidebar_open.set(false);

    // Mark the editor as not-yet-loaded for the new chapter so a save can't fire
    // against `new_cid` while the model still holds the previous chapter.
    loaded_chapter_id.set(None);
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
        }
        if let Ok(chapter) = result {
            // Bail if the user switched away while this fetch was in flight, so a
            // slow stale response can't clobber the now-current chapter's editor.
            if active_pane.get() != BookPane::Editor(new_cid.clone()) {
                return;
            }
            // This device's copy of the book is the truth for titles: the server may not
            // have heard of a rename made here yet. And if the author is already typing
            // a new one, that stays.
            if chapter_title_save_timer_id.get().is_none() {
                chapter_title.set(device_title().unwrap_or_else(|| chapter.title.clone()));
            }
            editor_word_count.set(chapter.word_count);

            // Load into the editor model (synchronous). Legacy-tolerant: DocNode JSON
            // if it parses, else the legacy Markdown → HTML path.
            let handle = chapter_handle.get();
            editor_utils::load_chapter_content(&handle, &chapter.content);
            handle.set_dark_mode(store.dark_mode.get());

            // The model now reflects the current chapter — save-on-leave / autosave
            // may safely persist it.
            loaded_chapter_id.set(Some(new_cid.clone()));
            // What a rescued copy is compared against (see `store.open_body`).
            store.open_body.set(Some((
                crate::local_project::body_name(&bid, &new_cid, crate::local_store::BodyKind::Chapter),
                chapter.content.clone(),
            )));
            // Freshly loaded: nothing to save until the author changes something.
            chapter_dirty.set(false);

            // Local-first (Phase 2 · Slice 1 · deliverable 1): back this chapter body
            // with a durable document in rinch-storage.
            // If a local doc exists it is adopted (guest + delta replay); otherwise
            // the just-loaded REST content seeds a fresh host doc. Every subsequent
            // keystroke's change delta is persisted locally.
            crate::local_store::attach_chapter(
                handle.clone(),
                bid.clone(),
                new_cid.clone(),
                chapter.content.clone(),
            );

            // Execute pending feedback scroll if any (walks the editor's rendered
            // text nodes under #editor-main). Delay a tick to let the view settle.
            if let Some(scroll_signal) = pending_scroll {
                if let Some((selected_text, context_block)) = scroll_signal.get() {
                    // Clearing the pending scroll is target-independent.
                    scroll_signal.set(None);
                    // Web-only: `scroll_to_text_in_editor` walks the DOM editor's
                    // rendered text nodes, so the scroll itself can't run natively.
                    let _ = (&selected_text, &context_block);
                    crate::web_only! {
                        let closure2 = wasm_bindgen::closure::Closure::once(move || {
                            scroll_to_text_in_editor(&selected_text, &context_block);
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
