//! Chapters pane (the book's table of contents) plus the chapter-switch and
//! chapter-body-save machinery it and the editor pane share.

use rinch::prelude::*;
// `JsCast` is only used inside `web_only!` blocks now (the inline title input
// went cross-backend), so the import is wasm-only too.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{Chapter, SaveReceipt, UpdateChapterRequest};

use crate::api;
use crate::components::pane_header::PaneHeader;
use crate::pages::editor_utils;
use crate::rinch_backend::EditorHandle;
use crate::store::AppStore;

use super::super::state::BookState;
use super::super::BookPane;
#[cfg(target_arch = "wasm32")]
use super::editor::scroll_to_text_in_editor;

/// Record the open chapter's live word count in the chapter list.
///
/// `Chapter::word_count` only ever arrives from REST (the book load), so without this
/// an edited chapter keeps the count it was loaded with (0 for a new chapter) in the
/// sidebar, the manuscript list and the book total until the book is reloaded. Both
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

/// "3,140" — full comma-grouped count for the pane's rows, where there's room
/// for the exact number. The sidebar's abbreviated "3.1k" is a different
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

/// "3.1k" — abbreviated count for the sidebar row, which has one line and no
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

/// Apply a save response to the editor's status and the author-facing alert.
///
/// A `200` is not by itself success. The server answers with a [`SaveReceipt`] saying
/// where the content actually went — git, the canonical document, or deliberately
/// neither because a healthy sync engine is carrying it — and a write that reached
/// none of those, or that only landed after the server overruled how this client
/// believed the body was being carried, is precisely the case that used to read as
/// "Saved" while two days of writing went nowhere.
/// PUT a chapter body, and take the write back if the server could not place it.
///
/// One writer decides who carries a cut-over book's body, and the server is the one who
/// knows: it lets sync own the body only while the canonical document is one it can
/// actually read and write (`canonical_is_authoritative`). When that check fails it
/// intends to take the content to git after all and say so on the receipt — but the
/// client stopped sending content for a cut-over book at all, so there was nothing to
/// take. The save then landed nowhere and the author was told nothing beyond a
/// four-word status: exactly the two-day silence #48 set out to end, arrived at from
/// the other side.
///
/// So a non-durable receipt is answered once, with the content: the canonical copy is
/// broken, sync has already stood down server-side, and git is the only writer left.
/// Once, deliberately — a second refusal is reported rather than retried.
pub(in crate::pages::book) fn save_chapter_body(
    url: String,
    content: String,
    cut_over: bool,
    save_status: Signal<&'static str>,
    save_alert: Signal<Option<String>>,
) {
    // Held (a 426 for this book), or project-backed (phase P: the body syncs, titles are
    // in the project): the edit is in this device's store and goes no further over REST.
    if api::book_of(&url).is_some_and(|b| crate::sync::book_is_held(b) || crate::local_book::is_project(b)) {
        save_status.set("saved");
        return;
    }
    let req = UpdateChapterRequest {
        title: None,
        content: (!cut_over).then(|| content.clone()),
    };
    let retry_url = url.clone();
    api::put::<_, SaveReceipt>(&url, &req, move |result| match result {
        Ok(receipt) if cut_over && !receipt.is_durable() => {
            let req = UpdateChapterRequest {
                title: None,
                content: Some(content),
            };
            api::put::<_, SaveReceipt>(&retry_url, &req, move |result| {
                apply_save_receipt(result, save_status, save_alert)
            });
        }
        other => apply_save_receipt(other, save_status, save_alert),
    });
}

pub(in crate::pages::book) fn apply_save_receipt(
    result: Result<SaveReceipt, api::ApiError>,
    save_status: Signal<&'static str>,
    save_alert: Signal<Option<String>>,
) {
    match result {
        Ok(receipt) => {
            save_status.set(if receipt.is_durable() { "saved" } else { "error" });
            // The warning clears itself on the next clean save, so a condition that
            // resolves stops nagging without the author dismissing anything.
            save_alert.set(receipt.warning);
        }
        Err(e) if e.is_held() => {
            save_status.set("saved");
            save_alert.set(None);
        }
        Err(e) => {
            save_status.set("error");
            save_alert.set(Some(format!(
                "This save didn't reach the server ({}). Your work is still on this \
                 device — keep this tab open.",
                e.message
            )));
        }
    }
}

/// Switch to editing a chapter. Saves current chapter if editing, clears timers, loads new chapter.
/// All parameters are Copy or Clone so this can be called from rsx! closures without ownership issues.
#[allow(clippy::too_many_arguments)]
pub(in crate::pages::book) fn do_switch_chapter(
    active_pane: Signal<BookPane>,
    save_alert: Signal<Option<String>>,
    auto_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    chapter_title_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    save_status: Signal<&'static str>,
    editor_word_count: Signal<u64>,
    loaded_chapter_id: Signal<Option<String>>,
    chapter_dirty: Signal<bool>,
    chapter_handle: Signal<EditorHandle>,
    chapter_title: Signal<String>,
    store: AppStore,
    bid: &str,
    new_chapter_id: &str,
) {
    do_switch_chapter_inner(active_pane, save_alert, auto_save_timer_id, chapter_title_save_timer_id, save_status, editor_word_count, loaded_chapter_id, chapter_dirty, chapter_handle, chapter_title, store, bid, new_chapter_id, None);
}

#[allow(clippy::too_many_arguments)]
pub(in crate::pages::book) fn do_switch_chapter_inner(
    active_pane: Signal<BookPane>,
    save_alert: Signal<Option<String>>,
    auto_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    chapter_title_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    save_status: Signal<&'static str>,
    editor_word_count: Signal<u64>,
    loaded_chapter_id: Signal<Option<String>>,
    chapter_dirty: Signal<bool>,
    chapter_handle: Signal<EditorHandle>,
    chapter_title: Signal<String>,
    store: AppStore,
    bid: &str,
    new_chapter_id: &str,
    pending_scroll: Option<Signal<Option<(String, String)>>>,
) {
    // Clear any pending auto-save timer
    if let Some(h) = auto_save_timer_id.get() {
        rinch_core::clear_timeout(h);
        auto_save_timer_id.set(None);
    }

    // Flush, then clear, any pending chapter-title save. The debounced title PUT
    // (save_chapter_title_inline) hasn't fired yet; cancelling its timer without
    // saving would drop a title edit made just before switching. Persist the
    // leaving chapter's current title now via its own PUT (mirroring the debounce).
    if let Some(h) = chapter_title_save_timer_id.get() {
        rinch_core::clear_timeout(h);
        chapter_title_save_timer_id.set(None);
        if let BookPane::Editor(leaving_cid) = active_pane.get() {
            let title = chapter_title.get();
            store.chapters.update(|chapters| {
                if let Some(ch) = chapters.iter_mut().find(|c| c.id == leaving_cid) {
                    ch.title = title.clone();
                }
            });
            let bid = bid.to_string();
            // A project-backed book's title travels with its project only (phase P; a
            // native write since P7b).
            if crate::local_book::is_project(&bid) {
                crate::local_project::rename_chapter(&bid, &leaving_cid, &title);
            } else {
                crate::local_book::sync_chapters(&bid, &store.chapters.get());
                let req = UpdateChapterRequest {
                    title: Some(title),
                    content: None,
                };
                api::put::<_, serde_json::Value>(
                    &format!("/api/books/{}/chapters/{}", bid, leaving_cid),
                    &req,
                    move |_result| {},
                );
            }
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
        let bid = bid.to_string();
        // Read the durable save shape straight from the editor model (synchronous,
        // no DOM race): the model always reflects the loaded chapter.
        if let Some(content) = editor_utils::editor_content_json(&chapter_handle.get()) {
            // The debounced count may not have fired yet for the last few edits.
            record_chapter_word_count(
                store,
                &bid,
                &current_id,
                editor_utils::editor_word_count(&chapter_handle.get()),
            );
            chapter_dirty.set(false);
            save_status.set("saving");
            // Same rule as the autosave's — this path builds its own PUT rather than
            // going through `save_content`. A cut-over book takes body edits through
            // sync only, so this write carries structure and not content.
            let cut_over = store.current_book.get().map(|b| b.cutover).unwrap_or(false);
            // The just-left chapter's save is reported like any other: an optimistic
            // "saved" is set below for the chapter being opened, and a receipt that
            // says this write went nowhere has to win over it.
            save_chapter_body(
                format!("/api/books/{}/chapters/{}", bid, current_id),
                content,
                cut_over,
                save_status,
                save_alert,
            );
        }
    }

    // Switch pane. The title field follows at once: until the fetch below lands it would
    // hold the title of the chapter being left, and typing in it would save that.
    let new_cid = new_chapter_id.to_string();
    let device_title = {
        let (bid, cid) = (bid.to_string(), new_cid.clone());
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
    let bid = bid.to_string();
    api::get::<Chapter>(
        &format!("/api/books/{}/chapters/{}", bid, new_cid),
        move |result| {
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
                // A binder book's node outside the section list (cut to the notes,
                // excluded) made here: from the project (P7c).
                .or_else(|| crate::local_book::node_as_chapter(&bid, &new_cid))
                .ok_or(()),
            other => other.map_err(|_| ()),
        };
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
            // with a durable Automerge doc in rinch-storage. Additive — the REST
            // load above and the REST autosave elsewhere are unchanged (dual-write).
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

/// The inline chapter-title field shared by an existing row's rename and the
/// draft row from "Add chapter" (only one is ever in edit mode at a time).
///
/// Enter commits, Escape cancels, and losing focus commits, on **both**
/// backends: the handlers are rinch's own `onkeydown` / `onblur` element
/// props, and focus goes through `NodeHandle::focus`. This used to be wired
/// with browser-only DOM listeners, which left the desktop app with no way to
/// commit a new chapter or a rename at all — the field took typing and then
/// went nowhere.
///
/// The field focuses itself once mounted, which covers every entry point
/// (this pane's pencil and "Add chapter", and the sidebar's "+", which only
/// sets `pending_new_chapter` and switches pane). `set_timeout(0)` because the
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

/// Render the Chapters pane (CSS toggle, always in DOM).
#[allow(clippy::too_many_arguments)]
pub(in crate::pages::book) fn render<OC, OCO, RC, DC, DCO, AC, SRC>(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    open_chapter: OC,
    reorder_chapter: RC,
    request_delete_chapter: DC,
    add_chapter: AC,
    save_rename_chapter: SRC,
) -> NodeHandle
where
    OC: Fn(String) -> OCO + 'static + Copy,
    RC: Fn(String, usize) + 'static + Copy,
    DC: Fn(String, String, u64) -> DCO + 'static + Copy,
    DCO: Fn() + 'static,
    AC: Fn(String) + 'static + Copy,
    SRC: Fn(String, String) + 'static + Copy,
    OCO: Fn() + 'static,
{
    let BookState {
        active_pane,
        show_import_modal,
        import_preview,
        import_full_chapters,
        import_error,
        import_filename,
        export_selected,
        export_format,
        export_loading,
        export_error,
        show_export_modal,
        editing_chapter_id,
        editing_chapter_title,
        pending_new_chapter,
        dragging_chapter_id,
        chapter_drop_target,
        show_chapters_menu,
        ..
    } = state;

    let chapter_count = move || store.chapters.get().len();
    let total_words = move || store.chapters.get().iter().map(|c| c.word_count).sum::<u64>();

    // Cancel whatever inline edit is in progress — the existing-row rename, or
    // the not-yet-created draft row from "Add chapter". Escape's handler.
    let cancel_inline_edit = move || {
        editing_chapter_id.set(None);
        pending_new_chapter.set(false);
        editing_chapter_title.set(String::new());
    };

    // Commit the draft row from "Add chapter": create the chapter for real.
    let commit_new_chapter = move || {
        let title = editing_chapter_title.get();
        editing_chapter_title.set(String::new());
        pending_new_chapter.set(false);
        add_chapter(title);
    };

    // Commit an existing row's inline rename.
    let commit_rename = move |cid: String| {
        let title = editing_chapter_title.get();
        editing_chapter_title.set(String::new());
        editing_chapter_id.set(None);
        save_rename_chapter(cid, title);
    };

    // The field's Enter/blur commit doesn't know which of the two edit modes
    // is live, so it asks.
    let commit_whichever_is_active = move || {
        if let Some(cid) = editing_chapter_id.get() {
            commit_rename(cid);
        } else if pending_new_chapter.get() {
            commit_new_chapter();
        }
    };

    rsx! {
        div {
            class: "book-main-scroll",
            style: {move || if matches!(active_pane.get(), BookPane::Chapters) && store.binder.with(|b| b.is_none()) { "" } else { "display:none;" }},

            div { class: "chapters-pane",
                PaneHeader {
                    title: "Manuscript",
                    subtitle: {|| format!(
                        "{} chapter{} · {} words",
                        chapter_count(),
                        if chapter_count() == 1 { "" } else { "s" },
                        format_word_count_full(total_words()),
                    )},

                    Popover {
                        opened_fn: move || show_chapters_menu.get(),
                        onclose: move || show_chapters_menu.set(false),
                        position: "bottom-end",
                        close_on_click_outside: true,
                        close_on_escape: true,
                        shadow: "md",
                        radius: "sm",

                        PopoverTarget {
                            ActionIcon {
                                variant: "subtle",
                                size: "sm",
                                onclick: move || show_chapters_menu.update(|v| *v = !*v),
                                {render_tabler_icon(__scope, TablerIcon::DotsVertical, TablerIconStyle::Outline)}
                            }
                        }
                        PopoverDropdown {
                            div { class: "chapters-menu",
                                button {
                                    class: "chapters-menu-item",
                                    onclick: move || {
                                        show_chapters_menu.set(false);
                                        show_import_modal.set(true);
                                        import_preview.set(Vec::new());
                                        import_full_chapters.set(Vec::new());
                                        import_error.set(None);
                                        import_filename.set(String::new());
                                    },
                                    {render_tabler_icon(__scope, TablerIcon::Upload, TablerIconStyle::Outline)}
                                    "Import"
                                }
                                button {
                                    class: "chapters-menu-item",
                                    onclick: move || {
                                        show_chapters_menu.set(false);
                                        // Default to exporting the whole book.
                                        let bid = store.current_book.get().map(|b| b.id).unwrap_or_default();
                                        let all: std::collections::HashSet<String> =
                                            crate::local_book::export_choices(&bid, &store.chapters.get())
                                                .iter()
                                                .map(|c| c.id.clone())
                                                .collect();
                                        export_selected.set(all);
                                        export_format.set("md");
                                        export_error.set(None);
                                        export_loading.set(false);
                                        show_export_modal.set(true);
                                    },
                                    {render_tabler_icon(__scope, TablerIcon::Download, TablerIconStyle::Outline)}
                                    "Export"
                                }
                            }
                        }
                    }

                    Button {
                        size: "sm",
                        onclick: move || {
                            editing_chapter_id.set(None);
                            editing_chapter_title.set(String::new());
                            pending_new_chapter.set(true);
                        },
                        {render_tabler_icon(__scope, TablerIcon::Plus, TablerIconStyle::Outline)}
                        "Add chapter"
                    }
                }

                if store.chapters.get().is_empty() {
                    Center {
                        style: "padding: 40px 0;",
                        Text { color: "dimmed", "No chapters yet. Add one to start writing!" }
                    }
                }

                div {
                    class: "chapter-rows",
                    for (_i, chapter) in ({
                        store.chapters.get().into_iter().enumerate()
                    }) {
                        // Wrapped in Signals (as `panes/notes.rs`'s `nid` does for the
                        // same reason): the `for` body's prop closures each want their
                        // own copy of the id/title, and a plain `String` moved into the
                        // first closure that captures it is gone for the rest — a
                        // Signal is `Copy`, so every closure below can read it freely.
                        let cid = Signal::new(chapter.id.clone());
                        let ctitle = Signal::new(chapter.title.clone());
                        let cwords = chapter.word_count;
                        div {
                            key: chapter.id.clone(),
                            class: {move || {
                                let mut cls = "crow".to_string();
                                if dragging_chapter_id.get().as_deref() == Some(cid.get().as_str()) {
                                    cls.push_str(" dragging");
                                }
                                if chapter_drop_target.get() == Some(_i) && dragging_chapter_id.get().is_some() {
                                    cls.push_str(" drop-target");
                                }
                                cls
                            }},
                            // The row is a drop target but NOT itself draggable: rinch
                            // drops clicks on interactive descendants of a
                            // `draggable="true"` element when the drag never activates,
                            // because the deferred pointerup is dispatched against the
                            // draggable ancestor rather than the original pointerdown
                            // target. With the whole row draggable, the rename and
                            // delete buttons inside it were simply dead.
                            //
                            // Dragging by the handle alone is the better interaction
                            // anyway — it matches the mockup and stops a text selection
                            // across a title from turning into a drag.
                            ondragover: move || {
                                chapter_drop_target.set(Some(_i));
                            },
                            ondrop: move || {
                                if let Some(dragged) = dragging_chapter_id.get() {
                                    reorder_chapter(dragged, _i);
                                }
                                dragging_chapter_id.set(None);
                                chapter_drop_target.set(None);
                            },

                            span {
                                class: "grip",
                                draggable: "true",
                                ondragstart: move || dragging_chapter_id.set(Some(cid.get())),
                                ondragend: move || {
                                    dragging_chapter_id.set(None);
                                    chapter_drop_target.set(None);
                                },
                                {render_tabler_icon(__scope, TablerIcon::GripVertical, TablerIconStyle::Outline)}
                            }
                            span { class: "n", {format!("{}", _i + 1)} }
                            // Tier 1 (design/01-language.html#overlays): renaming edits
                            // the row in place instead of opening a dialog. A reactive
                            // node swap has to be an `if`/`match` in the macro (a
                            // closure returning a node renders as its Debug text here).
                            if editing_chapter_id.get().as_deref() == Some(cid.get().as_str()) {
                                {inline_title_input(
                                    __scope,
                                    "",
                                    editing_chapter_title,
                                    commit_whichever_is_active,
                                    cancel_inline_edit,
                                )}
                            } else {
                                span {
                                    class: "t",
                                    onclick: open_chapter(cid.get()),
                                    {move || ctitle.get()}
                                }
                            }
                            span { class: "m", {format_word_count_full(cwords)} }
                            span { class: "acts",
                                ActionIcon {
                                    variant: "subtle",
                                    size: "sm",
                                    onclick: move || {
                                        pending_new_chapter.set(false);
                                        editing_chapter_title.set(ctitle.get());
                                        editing_chapter_id.set(Some(cid.get()));
                                    },
                                    {render_tabler_icon(
                                        __scope,
                                        TablerIcon::Pencil,
                                        TablerIconStyle::Outline,
                                    )}
                                }
                                ActionIcon {
                                    variant: "subtle",
                                    color: "red",
                                    size: "sm",
                                    onclick: request_delete_chapter(cid.get(), ctitle.get(), cwords),
                                    {render_tabler_icon(
                                        __scope,
                                        TablerIcon::Trash,
                                        TablerIconStyle::Outline,
                                    )}
                                }
                            }
                        }
                    }

                    // Tier 1: the draft row appended by "Add chapter" — an empty
                    // title field with focus already in it, instead of a dialog
                    // asking for a title up front.
                    if pending_new_chapter.get() {
                        div {
                            key: "pending-new-chapter",
                            class: "crow",
                            span { class: "grip" }
                            span { class: "n", {format!("{}", chapter_count() + 1)} }
                            {inline_title_input(
                                __scope,
                                "Chapter title",
                                editing_chapter_title,
                                commit_whichever_is_active,
                                cancel_inline_edit,
                            )}
                            span { class: "m" }
                            span { class: "acts" }
                        }
                    }
                }
            }
        }
    }
}
