use std::cell::Cell;
use wasm_bindgen::JsCast;
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{
    BetaFeedback, BetaReaderLink, Book, Chapter, CreateBetaLinkRequest,
    CreateBetaReplyRequest,
    NoteTree, NotesResponse,
    UpdateBetaLinkRequest, UpdateBookRequest,
};

use crate::api;
use crate::fonts;
use crate::pages::editor_utils;
use crate::router;
use crate::store::{AppStore, Route};

mod binder;
mod calendar_form;
mod chrome_zone;
mod css;
mod feedback;
mod flush;
mod duplicate;
mod manuscripts;
mod modals;
mod ms_filter;
mod open_ms;
pub(crate) use open_ms::query as manuscript_query;
pub(crate) mod notes_filter;
mod panes;
// The P10a nine-editor typing-latency harness (`docs/phase-p10-panes.md`, "P10a results").
// Only in a build with `--features perf-harness`; a normal build has no such module.
#[cfg(feature = "perf-harness")]
pub(crate) mod perf_panes;
mod plain_list;
mod scene_card;
mod scene_nav;
pub(crate) mod sigils;
mod spine_layout;
mod stall;
mod state;
mod time_entry;
mod ribbon;
mod timeline_layout;

use state::BookState;

/// What the main pane shows.
#[derive(Clone, PartialEq)]
enum BookPane {
    /// The manuscript view (`panes::manuscript`), or the notice page of a book without
    /// a binder (`plain_list`).
    Chapters,
    Editor(String),
    Typography,
    BetaReaders,
    /// The notes on a timeline (`panes::notes`).
    Timeline,
    NoteEditor(String),
    History,
    /// The book's calendar (notes card 4). Reached from the timeline and from a
    /// note's time field, never from the tools strip: a book that keeps the default
    /// calendar need never see it.
    Calendar,
}

/// Fetch the book, its chapters, notes and feedback, and open its structure document. If
/// the server does not send the book or its chapters the page says so (`load_failed`), and
/// all of it is asked for again, unless the answer was one that will not change.
fn load_book(state: BookState, store: AppStore, tries: u32) {
    let BookState { beta_links, beta_feedback, font_settings, bid_signal, .. } = state;
    let bid = bid_signal.get();
    api::get::<Book>(&format!("/api/books/{}", bid), move |book_result| {
        if !state.live() {
            return;
        }
        // The status of the request that failed, if one did.
        let mut failed: Option<u16> = None;
        let book_opt = match book_result {
            Ok(book) => {
                // Loaded by the page's effect (every manuscript's, P9c), once the book is set.
                let fs = book.font_settings.clone().unwrap_or_default();
                font_settings.set(fs);
                // Before the signal that renders the page, not after: the gate is read
                // from plain state rather than a signal (as the flag always was), so
                // the render triggered by `current_book` has to see the answer already
                // recorded. It also has to be recorded before an editor can attach — a
                // body registers for sync only if its book's gate is open by then.
                crate::sync::note_cutover(&book.id, book.cutover, store);
                store.current_book.set(Some(book.clone()));
                Some(book)
            }
            Err(e) => {
                failed = Some(e.status);
                None
            }
        };
        api::get::<Vec<Chapter>>(&format!("/api/books/{}/chapters", bid), move |ch_result| {
            if !state.live() {
                return;
            }
            // Whether this was a real answer or a failure. A failed fetch used to
            // become an empty list, and that empty list then *seeded the local
            // `book:` document* — which is authoritative, so the book was left
            // genuinely empty until something happened to refill it. The store can
            // take an empty list harmlessly; the document cannot.
            let chapters = match ch_result {
                Ok(chapters) => {
                    store.chapters.set(chapters.clone());
                    Some(chapters)
                }
                Err(e) => {
                    failed = failed.or(Some(e.status));
                    None
                }
            };
            match failed {
                None => {
                    state.load_failed.set(false);
                    state.load_refused.set(false);
                }
                // Open as a project in this session already, and still, and the server could
                // not be asked (offline, or passing trouble): the author goes on with that, as
                // before the page was left. Never on an answer: a 401, 403 or 404 says this
                // account may not, or can no longer, open it (signed out, another account, the
                // book deleted elsewhere), and that is what the page then shows.
                Some(status)
                    if crate::open_page::may_pass(status) && crate::local_book::reopen_held(&bid, store) =>
                {
                    return;
                }
                Some(status) => {
                    state.load_failed.set(true);
                    state.load_refused.set(!crate::open_page::may_pass(status));
                    if crate::open_page::may_pass(status) {
                        crate::open_page::retry(state.page, tries, move || load_book(state, store, tries + 1));
                    }
                }
            }

            // Also fetch the notes, then open the book's structure document (its project,
            // or `book:` where it has none) and project it over the REST signals. On
            // divergence the document wins.
            let bid_book = bid.clone();
            api::get::<NotesResponse>(&format!("/api/books/{}/notes", bid), move |notes_result| {
                if !state.live() {
                    return;
                }
                state.notes_failed.set(notes_result.is_err());
                let (notes, tree) = match notes_result {
                    Ok(resp) => (resp.notes, resp.tree),
                    Err(_) => (
                        Vec::new(),
                        NoteTree {
                            root_order: Vec::new(),
                            children: Default::default(),
                            collapsed: Vec::new(),
                        },
                    ),
                };
                store.notes.set(notes.clone());
                store.note_tree.set(Some(tree.clone()));
                if let (Some(book), Some(chapters)) = (book_opt, chapters) {
                    // The nested sections, with their text, and every body's word count.
                    crate::local_book::load_tree_extras(&bid_book, store);
                    crate::local_book::enter(bid_book, book, chapters, notes, tree, store);
                }
            });

            api::get::<Vec<BetaReaderLink>>(&format!("/api/books/{}/beta-links", bid), move |links_result| {
                if !state.live() {
                    return;
                }
                if let Ok(links) = links_result {
                    beta_links.set(links);
                }
                api::get::<Vec<BetaFeedback>>(&format!("/api/books/{}/feedback", bid), move |fb_result| {
                    if !state.live() {
                        return;
                    }
                    if let Ok(fb) = fb_result {
                        beta_feedback.set(fb);
                    }
                });
            });
        });
    });
}

#[component]
pub fn book_page(book_id: String) -> NodeHandle {
    let store = use_store::<AppStore>();
    // First of all: what the store holds is still the last project's page.
    let page = crate::local_book::open_page(&book_id, store);
    __scope.on_cleanup(move || crate::open_page::leave(page));
    // The canonical document is the source of truth and sync is how an edit reaches it, so
    // with sync off this device is writing only to itself. The save indicator must not
    // claim otherwise — "Saved" meaning two different things depending on a flag the
    // author cannot see is how a lost session looks like a finished one.
    // Also while the book is held for an upgrade (the server answered 426): the edit is
    // in this device's store and goes no further until PlotWeb is updated.
    let saved_here_only = move || {
        store.current_book.get().is_some_and(|b| {
            (b.cutover && !crate::sync::enabled_for_book(&b.id))
                || store.sync_holds.get().iter().any(|h| h.book_id == b.id)
        })
    };
    // All of book_page's ~89 signals live on one `Copy` struct (see `state.rs`) so
    // pane/modal render functions take `state: BookState` instead of a long, drifting
    // parameter list. Destructured back into plain locals immediately below so every
    // closure and rsx block downstream is unchanged from before the split.
    let state = BookState::new(&book_id, page);
    // Where the author left this project on this device (P9c, Q6).
    open_ms::restore(state);
    // The manuscript filter's result, once per write or filter change (P8d).
    ms_filter::install(state, store);
    // Only the fields `book_page`'s own closures (not a pane/modal file) touch directly
    // are destructured here; the rest ride along on `state`, passed whole to the
    // `panes::*::render` / `modals::render` calls at the bottom of this function.
    let BookState {
        active_pane,
        chapter_title,
        save_status,
        editor_word_count,
        loaded_chapter_id,
        chapter_dirty,
        note_dirty,
        auto_save_timer_id,
        editor_writing,
        chapter_handle,
        note_handle,
        bid_signal,
        chapter_title_save_timer_id,
        beta_links,
        beta_feedback,
        show_beta_link_modal,
        new_beta_reader_name,
        new_beta_max_chapter,
        show_feedback_sidebar,
        reply_drafts,
        pending_feedback_scroll,
        editing_beta_link,
        edit_beta_reader_name,
        edit_beta_max_chapter,
        new_beta_pin_version,
        edit_beta_pinned,
        new_beta_username,
        edit_beta_username,
        beta_link_error,
        note_save_status,
        note_save_timer_id,
        history,
        show_book_settings_modal,
        edit_book_title,
        edit_book_desc,
        edit_book_cover,
        ..
    } = state;

    // Keep the editors' color scheme in sync with the app theme. `set_dark_mode` is a
    // no-op before mount; the load paths (chapter/note open) also set it, so the
    // initial state is applied once an editor is actually shown.
    __scope.create_effect(move || {
        let dark = store.dark_mode.get();
        chapter_handle.get().set_dark_mode(dark);
        note_handle.get().set_dark_mode(dark);
    });

    // Leaving the page: no note save may fire after it. The leave paths flush first, so
    // nothing pending is lost; the debounce callback already bails on a freed scope
    // (`bail_if_stale!`), and this cancels it outright. Read with `is_alive` +
    // `try_get`: whether the page's signals are still alive while its cleanups run is
    // not something to lean on, and `get` panics on a freed slot.
    // A chapter title still waiting is written here for the one exit that flushes nothing
    // first, the browser's Back button. Nothing else of the page is read.
    let cleanup_book = book_id.clone();
    __scope.on_cleanup(move || {
        if state.chapter_title_edit.is_alive()
            && let Some(Some(edit)) = state.chapter_title_edit.try_get()
        {
            let _ = edit.write(&cleanup_book, store);
        }
        if note_save_timer_id.is_alive()
            && let Some(Some(handle)) = note_save_timer_id.try_get()
        {
            rinch_core::clear_timeout(handle);
        }
    });

    // A manuscript just made opens once the binder shows it (P9d).
    manuscripts::install(__scope, state, store);

    // The fonts of every manuscript the page can show (P9c): the book's, and each other
    // manuscript's own, as one set, so neither a scene nor a pane unloads another's.
    __scope.create_effect(move || {
        fonts::load_fonts(&open_ms::all_fonts(store));
    });

    // Whether anything here can be changed (see the field). Written only when that
    // changes, so nothing drawn under it is redrawn by an ordinary edit.
    __scope.create_effect(move || {
        let read_only = !plain_list::has_binder(state, store);
        state.read_only.set_if_changed(read_only);
    });

    // What is open was opened on the structure, and with the right to edit, there was
    // then. When either changes (the project arrives late, or the book moves to one
    // mid-session) open it again: that attaches the right document, editable or not.
    let opened_as = std::rc::Rc::new(Cell::new((None, true)));
    __scope.create_effect(move || {
        let structure = store.opened.get().map(|(_, s)| s);
        let now = (structure, state.read_only.get());
        if opened_as.replace(now) == now || structure.is_none() {
            return;
        }
        rinch_core::untracked(|| match active_pane.get() {
            BookPane::Editor(id) => binder::open_row(state, store, &id, crate::binder_model::Opens::Chapter),
            BookPane::NoteEditor(id) => binder::open_row(state, store, &id, crate::binder_model::Opens::Note),
            _ => {}
        });
    });

    // A container's own text is optional: say what it is for while there is none.
    __scope.create_effect(move || {
        store.binder.with(|_| ());
        let container = match active_pane.get() {
            BookPane::Editor(id) => {
                crate::local_book::with_open_project(&bid_signal.get(), |p| !p.tree().children(&id).is_empty())
                    .unwrap_or(false)
            }
            _ => false,
        };
        chapter_handle.get().set_placeholder(if container { state::CONTAINER_PLACEHOLDER } else { "" });
    });

    // The "no text of its own" line (phase P, P7b) is about the node it was opened for:
    // clear it once the author opens anything else.
    __scope.create_effect(move || {
        let stays = match active_pane.get() {
            BookPane::Editor(id) => {
                crate::local_project::body_to_open(&bid_signal.get(), &id, crate::local_store::BodyKind::Chapter)
                    == crate::local_project::BodyOpen::NoText
            }
            _ => false,
        };
        if !stays {
            rinch_core::untracked(|| crate::local_book::clear_notice(crate::local_project::NO_TEXT_NOTICE));
        }
    });

    // The open chapter's or note's title follows its row when it is renamed elsewhere (the
    // binder, another device), unless the author is typing one here.
    __scope.create_effect(move || {
        store.binder.with(|_| ());
        rinch_core::untracked(|| {
            let bid = bid_signal.get();
            match active_pane.get() {
                BookPane::Editor(id) if chapter_title_save_timer_id.get().is_none() => {
                    if let Some(title) = crate::local_project::node_title(&bid, &id)
                        && title != chapter_title.get()
                    {
                        chapter_title.set(title);
                    }
                }
                BookPane::NoteEditor(id) => {
                    let shown = (state.note_editor_title.get(), state.note_editor_color.get());
                    if shown == state.note_heading_saved.get()
                        && let Some((title, color)) = crate::local_project::note_heading(&bid, &id)
                        && shown != (title.clone(), color.clone())
                    {
                        state.show_note_heading(title, color);
                    }
                }
                _ => {}
            }
        });
    });

    // ── Keep the spellchecker's word lists current ───────────────
    // The book's entity notes are its proper nouns; feeding their titles to the
    // speller is what stops a character's name being underlined on every page.
    // Re-run whenever the notes change (a note created, renamed, or given the
    // entity facet), because each of those changes the set of names.
    //
    // All three effects repaint both prose surfaces: one speller serves them, a
    // note's body is prose too, and a word added from the chapter editor should
    // stop being underlined in the note editor as well.
    __scope.create_effect(move || {
        let words = crate::spell::entity_words_from_notes(&store.notes.get());
        crate::spell::plugin::set_entity_words(&chapter_handle.get(), words);
        crate::spell::plugin::force_redraw(&note_handle.get());
    });

    // The account's own words. `local_dictionary` hands them to the plugin as they
    // arrive (from local storage, then the server, then an "Add to dictionary")
    // and then sets this signal; this is the half that makes the editor redraw.
    __scope.create_effect(move || {
        let _ = store.user_dictionary.get();
        crate::spell::plugin::user_words_changed(&chapter_handle.get());
        crate::spell::plugin::force_redraw(&note_handle.get());
    });

    // The switch. Held in the store so the Typography pane can flip it from a
    // pane that knows nothing about editors.
    __scope.create_effect(move || {
        crate::spell::plugin::set_enabled(&chapter_handle.get(), store.spellcheck_enabled.get());
        crate::spell::plugin::force_redraw(&note_handle.get());
    });

    // Whether the chapter currently open in the editor has any feedback — the
    // mobile hamburger bar's message-circle toggle only makes sense to show when
    // there's something for it to open. (The desktop editor topbar has its own
    // copy of this same check — see `current_chapter_feedback` in
    // `panes::editor::render` — because that one also needs the filtered list
    // itself, not just whether it's non-empty.)
    let current_chapter_has_feedback = move || {
        match active_pane.get() {
            BookPane::Editor(ref cid) => beta_feedback.get().iter().any(|f| f.chapter_id == *cid),
            _ => false,
        }
    };

    // Return early unless this opening of the page is still the one on screen
    // (`BookState::live` says what that guards against).
    macro_rules! bail_if_stale {
        () => {
            if !state.live() {
                return;
            }
        };
    }

    // Trigger font catalog fetch
    fonts::fetch_font_catalog();

    // Say so if the book is still not open after a while (`plain_list`).
    rinch_core::reactive::unowned(|| rinch_core::set_timeout(plain_list::SLOW_MS, move || {
        bail_if_stale!();
        state.load_slow.set(true);
    }));

    load_book(state, store, 0);

    // Connect WebSocket for real-time feedback
    {
        let bid = book_id.clone();
        let ws_url = crate::ws::ws_url(&format!("/api/books/{}/feedback/ws", bid));
        let socket = crate::ws::connect_feedback_ws(&ws_url, crate::ws::SocketFor::Account, move |msg| {
            bail_if_stale!();
            match msg {
                crate::ws::WsMessage::NewFeedback(fb) => {
                    beta_feedback.update(|list| {
                        if !list.iter().any(|f| f.id == fb.id) {
                            list.insert(0, fb);
                        }
                    });
                }
                crate::ws::WsMessage::NewReply { feedback_id, reply } => {
                    beta_feedback.update(|list| {
                        if let Some(fb) = list.iter_mut().find(|f| f.id == feedback_id) {
                            if !fb.replies.iter().any(|r| r.id == reply.id) {
                                fb.replies.push(reply);
                            }
                        }
                    });
                }
                crate::ws::WsMessage::FeedbackResolved { feedback_id, resolved } => {
                    beta_feedback.update(|list| {
                        if let Some(fb) = list.iter_mut().find(|f| f.id == feedback_id) {
                            fb.resolved = resolved;
                        }
                    });
                }
                crate::ws::WsMessage::FeedbackDeleted { feedback_id } => {
                    beta_feedback.update(|list| list.retain(|f| f.id != feedback_id));
                }
            }
        });
        // Leaving the page closes it (one socket per page opened used to stay open, and
        // reconnect, for the rest of the tab's life).
        __scope.on_cleanup(move || socket.close());
    }

    // ── Save helper for the editor ──────────────────────────────
    let save_content = move |chapter_id_to_save: String| {
        // Bail if this page instance is no longer current (user navigated away and back)
        bail_if_stale!();
        // Only save if this chapter's content is the one currently loaded in the
        // editor model — otherwise the model still holds a previous chapter and we'd
        // overwrite the wrong one.
        if loaded_chapter_id.get().as_deref() != Some(chapter_id_to_save.as_str()) {
            return;
        }
        // The edits are about to be written: anything typed from here re-marks the
        // surface through `schedule_chapter_autosave`. Without clearing, the flag stays
        // set for the life of the page and the next switch re-saves content nobody
        // touched — which is the very write this guard exists to prevent.
        chapter_dirty.set(false);
        let bid = bid_signal.get();
        // Sync is the only writer of this body, so if it is stalled "Saved" would be
        // false. Re-mark the surface dirty on the way out: it was
        // cleared above for a write that is now refused, and leaving it clean would
        // hide this text from the later flush that runs once the unsupported content
        // is gone — the same rule `flush.rs` calls "a refused write never marks the
        // surface clean".
        if stall::veto_if_stalled(
            crate::local_store::BodyKind::Chapter,
            &chapter_handle.get(),
            &bid,
            save_status,
        ) {
            chapter_dirty.set(true);
            return;
        }
        // Every edit is already in the body's own document on this device, which sync
        // carries: there is nothing else to send.
        save_status.set("saved");
    };

    // Schedule a debounced chapter autosave (3s). Called on editor edits and
    // after toolbar formatting actions (via the toolbar's `on_edit`). The model-first
    // editor emits no DOM `input` event (no `contenteditable`), so edits are detected
    // via `EditorHandle::on_change` below.
    let schedule_chapter_autosave = move || {
        chapter_dirty.set(true);
        if !matches!(active_pane.get(), BookPane::Editor(_)) {
            return;
        }
        save_status.set("unsaved");
        // Asked here, per edit, because this is the one function every chapter edit
        // reaches — the `on_change` hook below *and* the toolbar's `on_edit` (which is
        // how a blockquote arrives). Doing it now rather than at the end of the 3s
        // debounce means the footer stops claiming anything the moment the document
        // goes out of scope, instead of three seconds later.
        stall::veto_if_stalled(
            crate::local_store::BodyKind::Chapter,
            &chapter_handle.get(),
            &bid_signal.get(),
            save_status,
        );
        if let Some(h) = auto_save_timer_id.get() {
            rinch_core::clear_timeout(h);
        }
        let captured_cid = match active_pane.get() {
            BookPane::Editor(cid) => cid,
            _ => return,
        };
        auto_save_timer_id.set(Some(rinch_core::reactive::unowned(|| rinch_core::set_timeout(3000, move || {
            bail_if_stale!();
            // Recompute the word count from the model (debounced, not per-keystroke).
            let words = editor_utils::editor_word_count(&chapter_handle.get());
            editor_word_count.set(words);
            if let BookPane::Editor(ref current_cid) = active_pane.get() {
                if *current_cid == captured_cid {
                    // Only when the model still holds this chapter (see `save_content`).
                    if loaded_chapter_id.get().as_deref() == Some(captured_cid.as_str()) {
                        panes::chapters::record_chapter_word_count(
                            store,
                            &bid_signal.get(),
                            &captured_cid,
                            words,
                        );
                    }
                    save_content(captured_cid.clone());
                }
            }
        }))));
    };

    // ── Chrome collapse while typing ─────────────────────────────
    // Sidebar, editor header/toolbar and feedback rail fade (and on desktop
    // the sidebar and feedback rail also collapse to zero width — CSS on
    // `editor_writing`, see EDITOR_CSS / book/css.rs) while the author is
    // actively typing, and return only on Escape or a pointer move into a
    // reveal zone (`chrome_zone::in_reveal_zone` — a mousemove over the prose
    // itself is a no-op, see that module) — no idle timer brings it back on
    // its own, so the chrome stays out of the way for as long as the author
    // keeps their eyes on the page. Driven off real edits (`EditorHandle::
    // on_change`), not DOM `keydown`: `#editor-main` is rinch's own
    // editor-view, not a `contenteditable`, so there is no native
    // `input`/`keydown` to hang this on at the DOM level the way the
    // reference mockup does.
    let stop_writing = move || {
        editor_writing.set(false);
    };
    let start_writing = move || {
        // `store.chrome_fade_enabled` is the per-device off switch (Typography
        // pane, "Fade chrome while writing") — off means typing never collapses
        // the chrome in the first place, so there's nothing for a reveal zone or
        // Escape to bring back.
        if store.chrome_fade_enabled.get() {
            editor_writing.set(true);
        }
    };

    // ── Set up Ctrl+S, Escape-to-return, and auto-save (once, on mount) ──
    if let Some(window) = crate::platform::window() {
        // Ctrl+S — immediate save of the current chapter. Escape — bring the
        // collapsed chrome back immediately.
        // Both listeners below are `forget()`-ed, so they stay bound to `window`
        // for the life of the tab — including after this page's scope is gone.
        // Every signal they touch is freed at that point and `Signal::get()`
        // panics on a freed slot, so each one has to check first. The mousemove
        // handler is the sharp edge: it runs on *any* pointer movement, so a
        // single unguarded read takes the whole WASM instance down the moment
        // the reader moves their mouse on the next page.
        let keydown = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            bail_if_stale!();
            let accel = event.ctrl_key() || event.meta_key();
            if accel && event.key() == "s" {
                event.prevent_default();
                if let BookPane::Editor(ref cid) = active_pane.get() {
                    save_content(cid.clone());
                }
            } else if accel && event.key().eq_ignore_ascii_case("f") {
                // Ctrl+F searches the open chapter, Ctrl+Shift+F the whole book
                // — the same panel either way, with its scope switch preset.
                // `eq_ignore_ascii_case` because Shift makes `key()` report "F".
                // `prevent_default` is what keeps the browser's own find bar
                // out of the way; without it two find UIs open at once and only
                // one of them knows what a chapter is.
                event.prevent_default();
                panes::find::open(state, store, event.shift_key());
            } else if event.key() == "Escape" {
                // Escape belongs to the find panel while it is open — closing it
                // clears the highlights, which is the thing the author wants
                // back first. The chrome-collapse escape still runs underneath.
                if panes::find::is_open(state) {
                    panes::find::close(state);
                }
                stop_writing();
            }
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref()).ok();
        keydown.forget();

        // Pointer move — brings the chrome back, but only when it's a reach for
        // the chrome itself (see `chrome_zone::in_reveal_zone`): a strip down the
        // left edge (the sidebar), a band across the top (topbar/toolbar/"Notes
        // here"), a strip down the right edge (the feedback rail). A move that
        // stays over the prose in the middle of the screen — which is most of
        // them, while reading back what was just typed — is a no-op. Only acts
        // while collapsed (the `editor_writing.get()` check), so a mousemove
        // while the chrome is already showing is a no-op rather than a signal
        // write on every pixel of cursor travel. A layout shift from the
        // collapse itself never fires this — `mousemove` only follows real
        // pointer motion.
        let mousemove = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
            bail_if_stale!();
            if !editor_writing.get() {
                return;
            }
            // `inner_width` is read fresh on every move rather than cached: a
            // window resize/rotate between two moves must not leave the zone
            // computed against a stale width.
            let Some(viewport_w) = crate::platform::window()
                .and_then(|w| w.inner_width().ok())
                .and_then(|v| v.as_f64())
            else {
                return;
            };
            if chrome_zone::in_reveal_zone(event.client_x() as f64, event.client_y() as f64, viewport_w) {
                stop_writing();
            }
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback("mousemove", mousemove.as_ref().unchecked_ref()).ok();
        mousemove.forget();

        // The page going away (a reload, a closed tab, another site) or out of sight
        // (a phone switching apps, which may then kill it without `pagehide`): write
        // what waits for the project now, while writes can still be issued
        // (`flush::flush_on_hide`). The note's own debounce would otherwise never fire.
        let hide = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
            bail_if_stale!();
            let hidden = event.type_() == "pagehide"
                || crate::platform::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
            if hidden {
                flush::flush_on_hide(state, store);
            }
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback("pagehide", hide.as_ref().unchecked_ref()).ok();
        if let Some(document) = window.document() {
            document
                .add_event_listener_with_callback("visibilitychange", hide.as_ref().unchecked_ref())
                .ok();
        }
        hide.forget();
    }

    // ── Native (desktop) key shortcuts ──────────────────────────
    // The block above is browser-only (`platform::window()` is `None` and
    // `Closure::wrap` aborts off-wasm), which left the desktop app with no
    // Escape-to-reveal, Ctrl+S or Ctrl+F at all — and, with the chrome faded,
    // no way back to the dashboard. `on_app_key` is rinch's own window-level key
    // listener: it hears every press nothing focused has consumed, and is
    // released with this page's scope. Web keeps its `window` listener above
    // (it also handles Enter-in-find via the DOM), so this is native-only.
    #[cfg(not(target_arch = "wasm32"))]
    rinch_core::on_app_key(move |e| {
        // Same stale guard as `bail_if_stale!`, spelled out because that macro
        // `return`s `()` and this closure answers a bool.
        if !state.live() {
            return false;
        }
        if !e.is_down() {
            return false;
        }
        let accel = e.ctrl || e.meta;
        if accel && e.key.eq_ignore_ascii_case("s") {
            if let BookPane::Editor(ref cid) = active_pane.get() {
                save_content(cid.clone());
            }
            true
        } else if accel && e.key.eq_ignore_ascii_case("f") {
            panes::find::open(state, store, e.shift);
            true
        } else if e.key == "Escape" {
            // Not consumed: Escape also dismisses popups and the like, which
            // run after the app listeners.
            if panes::find::is_open(state) {
                panes::find::close(state);
            }
            stop_writing();
            false
        } else {
            false
        }
    });

    // Auto-save on edit, and mark the editor "writing" so the chrome collapses.
    // Cross-platform: the editor notifies us after any local edit (typing/paste/
    // IME/commands), and deliberately not for selection-only changes or for
    // `load_doc`, so opening a chapter can't re-trigger a save or a collapse.
    // Registered outside the `window` guard above so it runs on native too;
    // the way back (Escape, edge reveal) is wired for native just above and on
    // the workspace's `onmousemove`.
    chapter_handle.get().on_change(move || {
        bail_if_stale!();
        if matches!(active_pane.get(), BookPane::Editor(_)) && !state.read_only.get() {
            schedule_chapter_autosave();
            start_writing();
        }
        // An open find panel is a question about the document, so an edit is a
        // new answer: typing (or undoing a replace) has to move the counts.
        // Debounced, like the autosave beside it.
        //
        // Not while a whole-book replace is walking, though — it is switching
        // chapters underneath this, and its own final re-search is the one that
        // should have the last word. The empty transaction the highlighter uses
        // to repaint changes no document, so it never reaches here and there is
        // no loop to break.
        if panes::find::is_open(state) && state.find_busy.get().is_none() {
            panes::find::schedule_search(state, store);
        }
    });

    // ── Book settings save ──────────────────────────────────────
    let save_book_settings = move || {
        let title = edit_book_title.get();
        if title.trim().is_empty() {
            return;
        }
        show_book_settings_modal.set(false);
        let bid = bid_signal.get();
        let desc = edit_book_desc.get();
        let cover = edit_book_cover.get();
        let req = UpdateBookRequest {
            title: Some(title.clone()),
            description: Some(desc.clone()),
            font_settings: None,
            cover_image: Some(cover.clone()),
            calendar: None,
            span_rule: None,
            manuscript: None,
        };
        api::put::<_, serde_json::Value>(
            &format!("/api/books/{}", bid),
            &req,
            move |result| {
                if result.is_ok() {
                    // Dual-write: update the dashboard's cached title/cover for this
                    // book in the local `user:` doc (updated_at preserved — the PUT
                    // returns no body, so there is no fresh server timestamp).
                    if let Some(user) = store.current_user.get() {
                        crate::local_user::update_book(&user.id, &bid, &title, cover.as_deref());
                    }
                    // The project open by now may be another.
                    store.current_book.update(|book| {
                        if let Some(b) = book.as_mut().filter(|b| b.id == bid) {
                            b.title = title;
                            b.description = desc;
                            b.cover_image = cover;
                        }
                    });
                }
            },
        );
    };

    // ── Inline chapter title save (debounced) ─────────────────────
    let save_chapter_title_inline = move |new_title: String| {
        chapter_title.set(new_title.clone());
        if let Some(h) = chapter_title_save_timer_id.get() {
            rinch_core::clear_timeout(h);
        }
        let BookPane::Editor(chapter) = active_pane.get() else { return };
        let over = crate::local_project::node_title(&bid_signal.get(), &chapter);
        state.chapter_title_edit.set(Some(flush::TitleEdit { chapter, title: new_title, over }));
        chapter_title_save_timer_id.set(Some(rinch_core::reactive::unowned(|| rinch_core::set_timeout(1000, move || {
            // Bail if this page instance is stale (user navigated away and back)
            bail_if_stale!();
            flush::flush_chapter_title(state, store);
        }))));
    };

    // Synchronously flush whichever prose surface is active before leaving it — see
    // `flush.rs` for why every exit must do this and what each guard is for. Was
    // `flush_editor_if_active` (chapter-only); the note editor had no equivalent, so
    // every exit but its back arrow discarded the last ~800ms of a note.
    let flush_pending_edits = move || flush::flush_pending_edits(state, store);

    // Leaving the book page entirely has to flush for the same reason switching
    // panes does — these three were the only exits that didn't. An edit made in
    // the last ~3s was silently discarded, and the still-armed debounce timer
    // went on to read signals belonging to the disposed page scope.
    let go_dashboard = move || {
        flush_pending_edits();
        router::navigate(Route::Dashboard);
    };

    let logout = move || {
        flush_pending_edits();
        crate::logout::sign_out(store);
    };

    let toggle_dark = move || {
        store.dark_mode.update(|d| *d = !*d);
    };

    let toggle_sidebar = move || {
        store.sidebar_open.update(|o| *o = !*o);
    };

    // Navigate to a feedback item: switch to the chapter editor, open the feedback
    // sidebar, and scroll to the quoted text after content loads.
    // (A factory closure: it captures only `Copy` types, so it is `Copy` itself and the
    // rsx loops can use it many times.)
    let navigate_to_feedback = move |chapter_id: String, selected_text: String, context_block: String| {
        move || {
            // If already viewing this chapter, just scroll directly
            if let BookPane::Editor(ref cid) = active_pane.get() {
                if *cid == chapter_id {
                    panes::editor::scroll_to_text_in_editor(&selected_text, &context_block);
                    show_feedback_sidebar.set(true);
                    return;
                }
            }
            // Otherwise switch chapter and scroll after load — an exit from whatever
            // was open before, a note included, so flush first.
            flush_pending_edits();
            pending_feedback_scroll.set(Some((selected_text.clone(), context_block.clone())));
            show_feedback_sidebar.set(true);
            panes::chapters::do_switch_chapter_inner(state, store, &chapter_id, Some(pending_feedback_scroll));
        }
    };

    // ── Beta reader actions ────────────────────────────────────────
    let add_beta_link = move || {
        let name = new_beta_reader_name.get();
        if name.trim().is_empty() { return; }
        beta_link_error.set(None);
        let bid = bid_signal.get();
        let max_ch = new_beta_max_chapter.get();
        let pinned = if new_beta_pin_version.get() { Some("HEAD".to_string()) } else { None };
        let username_val = new_beta_username.get();
        let username = if username_val.trim().is_empty() { None } else { Some(username_val) };
        // For the open manuscript (P9c, §2.5), named only when the project has several.
        let manuscript_id = open_ms::param(state, store);
        let req = CreateBetaLinkRequest { reader_name: name, max_chapter_index: max_ch, pinned_commit: pinned, username, manuscript_id };
        api::post::<_, BetaReaderLink>(
            &format!("/api/books/{}/beta-links", bid), &req,
            move |result| {
                bail_if_stale!();
                match result {
                    Ok(link) => {
                        show_beta_link_modal.set(false);
                        beta_links.update(|l| l.insert(0, link));
                    }
                    Err(e) => {
                        beta_link_error.set(Some(format!("{}", e)));
                    }
                }
            },
        );
    };

    let delete_beta_link = move |link_id: String| {
        move || {
            let bid = bid_signal.get();
            let lid = link_id.clone();
            api::delete_req::<serde_json::Value>(
                &format!("/api/books/{}/beta-links/{}", bid, lid),
                move |result| {
                    bail_if_stale!();
                    if result.is_ok() {
                        beta_links.update(|l| l.retain(|x| x.id != lid));
                    }
                },
            );
        }
    };

    let update_beta_link = move || {
        let link = match editing_beta_link.get() {
            Some(l) => l,
            None => return,
        };
        let name = edit_beta_reader_name.get();
        if name.trim().is_empty() { return; }
        let max_ch = edit_beta_max_chapter.get();
        let is_pinned = edit_beta_pinned.get();
        let was_pinned = link.pinned_commit.is_some();
        let pinned_commit = if is_pinned && !was_pinned {
            Some(Some("HEAD".to_string()))
        } else if !is_pinned && was_pinned {
            Some(None)
        } else {
            None
        };
        let new_username = edit_beta_username.get();
        let old_username = link.username.clone().unwrap_or_default();
        let username = if new_username.trim() != old_username.trim() {
            if new_username.trim().is_empty() {
                Some(None) // Detach
            } else {
                Some(Some(new_username)) // Attach new user
            }
        } else {
            None // No change
        };
        let bid = bid_signal.get();
        let lid = link.id.clone();
        beta_link_error.set(None);
        let req = UpdateBetaLinkRequest {
            reader_name: Some(name.clone()),
            max_chapter_index: Some(max_ch),
            active: None,
            pinned_commit,
            username,
        };
        let bid_refresh = bid.clone();
        api::put::<_, serde_json::Value>(
            &format!("/api/books/{}/beta-links/{}", bid, lid), &req,
            move |result| {
                bail_if_stale!();
                match result {
                    Ok(_) => {
                        editing_beta_link.set(None);
                        // Refresh links to get resolved data
                        api::get::<Vec<BetaReaderLink>>(
                            &format!("/api/books/{}/beta-links", bid_refresh),
                            move |links_result| {
                                bail_if_stale!();
                                if let Ok(links) = links_result {
                                    beta_links.set(links);
                                }
                            },
                        );
                    }
                    Err(e) => {
                        beta_link_error.set(Some(format!("{}", e)));
                    }
                }
            },
        );
    };

    let toggle_beta_link_active = move |link_id: String, currently_active: bool| {
        move || {
            let bid = bid_signal.get();
            let lid = link_id.clone();
            let req = UpdateBetaLinkRequest {
                reader_name: None,
                max_chapter_index: None,
                active: Some(!currently_active),
                pinned_commit: None,
                username: None,
            };
            api::put::<_, serde_json::Value>(
                &format!("/api/books/{}/beta-links/{}", bid, lid), &req,
                move |result| {
                    bail_if_stale!();
                    if result.is_ok() {
                        beta_links.update(|l| {
                            if let Some(link) = l.iter_mut().find(|x| x.id == lid) {
                                link.active = !currently_active;
                            }
                        });
                    }
                },
            );
        }
    };

    let resolve_feedback = move |feedback_id: String| {
        move || {
            let bid = bid_signal.get();
            let fid = feedback_id.clone();
            api::put::<_, serde_json::Value>(
                &format!("/api/books/{}/feedback/{}/resolve", bid, fid),
                &serde_json::json!({}),
                move |result| {
                    bail_if_stale!();
                    if result.is_ok() {
                        beta_feedback.update(|fb| {
                            if let Some(f) = fb.iter_mut().find(|x| x.id == fid) {
                                f.resolved = !f.resolved;
                            }
                        });
                    }
                },
            );
        }
    };

    let delete_feedback = move |feedback_id: String| {
        move || {
            let bid = bid_signal.get();
            let fid = feedback_id.clone();
            api::delete_req::<serde_json::Value>(
                &format!("/api/books/{}/feedback/{}", bid, fid),
                move |result| {
                    bail_if_stale!();
                    if result.is_ok() {
                        beta_feedback.update(|fb| fb.retain(|x| x.id != fid));
                    }
                },
            );
        }
    };

    let author_reply = move |feedback_id: String| {
        move || {
            let content = reply_drafts
                .get()
                .get(&feedback_id)
                .cloned()
                .unwrap_or_default();
            if content.trim().is_empty() { return; }
            let clear_key = feedback_id.clone();
            reply_drafts.update(|m| { m.remove(&clear_key); });
            let bid = bid_signal.get();
            let fid = feedback_id.clone();
            let req = CreateBetaReplyRequest { content };
            let bid_refresh = bid.clone();
            api::post::<_, serde_json::Value>(
                &format!("/api/books/{}/feedback/{}/replies", bid, fid), &req,
                move |result| {
                    bail_if_stale!();
                    if result.is_ok() {
                        // Refresh feedback
                        api::get::<Vec<BetaFeedback>>(&format!("/api/books/{}/feedback", bid_refresh), move |fb_result| {
                            bail_if_stale!();
                            if let Ok(fb) = fb_result {
                                beta_feedback.set(fb);
                            }
                        });
                    }
                },
            );
        }
    };

    let copy_beta_link = move |token: String| {
        move || {
            let origin = crate::platform::window()
                .and_then(|w| w.location().origin().ok())
                .unwrap_or_default();
            let url = format!("{}/read/{}", origin, token);
            if let Some(window) = crate::platform::window() {
                if let Ok(clipboard) = js_sys::Reflect::get(&window.navigator(), &"clipboard".into()) {
                    let clipboard: web_sys::Clipboard = clipboard.unchecked_into();
                    let _ = clipboard.write_text(&url);
                }
            }
        }
    };


    // ── Sidebar click handlers ──────────────────────────────────
    let open_typography_pane = move || {
        flush_pending_edits();
        // The open manuscript's typography (P9c).
        panes::typography::show_open_manuscripts(state, store);
        active_pane.set(BookPane::Typography);
        store.sidebar_open.set(false);
    };

    let open_beta_pane = move || {
        flush_pending_edits();
        active_pane.set(BookPane::BetaReaders);
        store.sidebar_open.set(false);
    };

    let open_history_pane = move || {
        flush_pending_edits();
        active_pane.set(BookPane::History);
        store.sidebar_open.set(false);
        // The open manuscript's versions (P9c), named only when there are several.
        history.reload(&bid_signal.get(), open_ms::param(state, store));
    };

    let open_timeline_pane = move || {
        flush_pending_edits();
        state.timeline_back.set(None);
        active_pane.set(BookPane::Timeline);
        store.sidebar_open.set(false);
    };

    // The debounced note save and the save-on-leave are the same write, so they are the
    // same code (`flush::flush_note`). Keeping them separate is what let them disagree:
    // this one used to clear `note_dirty` *before* checking the pane, so once any exit
    // had moved the pane on, the 800ms timer would mark the note clean and save nothing
    // — the edit was gone, and no later flush could recover it because the surface now
    // looked untouched.
    let save_note_content = move || flush::flush_pending_edits(state, store);

    let schedule_note_save = move || {
        if state.read_only.get() {
            return;
        }
        note_dirty.set(true);
        note_save_status.set("unsaved");
        // Same question as the chapter autosave above, same reason — a note body
        // travels by sync alone too.
        stall::veto_if_stalled(
            crate::local_store::BodyKind::Note,
            &note_handle.get(),
            &bid_signal.get(),
            note_save_status,
        );
        if let Some(h) = note_save_timer_id.get() {
            rinch_core::clear_timeout(h);
        }
        note_save_timer_id.set(Some(rinch_core::reactive::unowned(|| rinch_core::set_timeout(800, move || {
            // Same guard as the chapter autosave timer (PR #62): this callback can
            // outlive the page scope, and the first thing the save does is read
            // `note_dirty` — `Signal::get()` panics on a freed slot.
            bail_if_stale!();
            save_note_content();
        }))));
    };

    // Note-editor autosave on edit. Like the chapter editor, the model-first note
    // editor emits no DOM `input` event, so edits are detected via the cross-platform
    // `EditorHandle::on_change` hook, gated on the note editor being active. (Toolbar
    // formatting and color changes call `schedule_note_save` directly.)
    note_handle.get().on_change(move || {
        bail_if_stale!();
        if matches!(active_pane.get(), BookPane::NoteEditor(_)) {
            schedule_note_save();
            // A sigil only ever arrives by being typed, so the edit notification is
            // also the completion menu's trigger — rinch has no selection-change
            // callback, and this is the one moment it would need.
            panes::note_editor::refresh_sigil_menu(state, store);
        }
    });

    // Jump from the chapter editor's "Notes here" strip to the note that named it —
    // the same load the binder does, so the note arrives with its body attached.
    let open_note_by_id = move |note_id: String| {
        state.note_return.set(BookPane::Chapters);
        panes::note_editor::open_note_by_id(state, store, note_id);
    };

    let leave_note = move || {
        // The back arrow was already the one exit that saved — it is now the same
        // `flush_pending_edits` every other exit calls, rather than its own private copy
        // of the logic.
        panes::note_editor::close_sigil_menu(state);
        flush_pending_edits();
        // Back to where the note was opened from; a scene a card chip left, at the
        // scroll place it was left at (P8b).
        scene_card::go_back(state, store);
    };

    let go_back_to_chapters = move || {
        flush_pending_edits();
        // A scene opened from the timeline or a note's rail goes back there (P8c).
        if !scene_nav::back_from_scene(state, store) {
            active_pane.set(BookPane::Chapters);
        }
    };

    rsx! {
        Fragment {
            style { {css::TYPOGRAPHY_CSS} }
            style { {css::NOTES_CSS} }
            style { {css::BOOK_WORKSPACE_CSS} }
            style { {css::BINDER_CSS} }
            style { {crate::components::dialog::DIALOG_CSS} }
            style { {crate::components::sheet::SHEET_CSS} }
            style { {editor_utils::EDITOR_CSS} }
            style { {css::FIND_CSS} }
            // Editor font styles
            style {
                {move || {
                    // The typography of the manuscript the open text is in (P9c, §5.2;
                    // a note's is the primary's), the book's while there is one.
                    let fs = open_ms::fonts_of(store, open_ms::fonts_root(state, store).as_deref());

                    let h1 = fs.h1.as_deref().unwrap_or("Macondo Swash Caps");
                    let h2 = fs.h2.as_deref().unwrap_or("Macondo Swash Caps");
                    let h3 = fs.h3.as_deref().unwrap_or("Macondo Swash Caps");
                    let body = fs.body.as_deref().unwrap_or("Playwrite DE Grund");
                    let quote = fs.quote.as_deref().unwrap_or("inherit");
                    let code = fs.code.as_deref().unwrap_or("monospace");
                    let p_spacing = fs.paragraph_spacing.unwrap_or(8.0);
                    let p_indent = fs.paragraph_indent.unwrap_or(0.0);
                    let h_indent = fs.heading_indent.unwrap_or(0.0);

                    format!(
                        ".book-workspace {{ --rinch-font-family: '{body}', serif; font-family: '{body}', serif; }}
                         .book-workspace h1, .book-workspace h2,
                         .book-workspace h3, .book-workspace h4,
                         .book-workspace h5, .book-workspace h6,
                         .book-workspace .rinch-title,
                         .book-workspace .book-sidebar-title,
                         .book-workspace .ws-book-title,
                         .book-workspace .brow-wrap.ms .btitle,
                         .book-workspace .manuscript-view .mv-stack {{ font-family: '{h1}', cursive; }}
                         .book-workspace .editor-topbar .rinch-text,
                         .book-workspace .editor-topbar .editor-title-input input {{ font-family: '{h1}', cursive; }}
                         /* The book's body font sits on the wrapper; the editor's
                            own container inherits it (EDITOR_CSS sets
                            `font-family: inherit` there). Everything below has to
                            out-specify rinch-editor-view's injected defaults,
                            which style `[data-pm-editor]` directly and would
                            otherwise win — hence the wrapper ids. */
                         .editor-content {{ font-family: '{body}', serif; }}
                         #editor-main [data-pm-editor] p,
                         #note-editor-main [data-pm-editor] p {{ margin: 0 0 {p_spacing}px 0; text-indent: {p_indent}px; }}
                         #editor-main [data-pm-editor] h1,
                         #note-editor-main [data-pm-editor] h1 {{ font-family: '{h1}', cursive; text-indent: {h_indent}px; }}
                         #editor-main [data-pm-editor] h2,
                         #note-editor-main [data-pm-editor] h2 {{ font-family: '{h2}', cursive; text-indent: {h_indent}px; }}
                         #editor-main [data-pm-editor] h3, #editor-main [data-pm-editor] h4,
                         #editor-main [data-pm-editor] h5, #editor-main [data-pm-editor] h6,
                         #note-editor-main [data-pm-editor] h3, #note-editor-main [data-pm-editor] h4,
                         #note-editor-main [data-pm-editor] h5, #note-editor-main [data-pm-editor] h6 {{ font-family: '{h3}', cursive; text-indent: {h_indent}px; }}
                         #editor-main [data-pm-editor] blockquote,
                         #note-editor-main [data-pm-editor] blockquote {{ font-family: '{quote}', serif; }}
                         #editor-main [data-pm-editor] code, #editor-main [data-pm-editor] pre,
                         #note-editor-main [data-pm-editor] code, #note-editor-main [data-pm-editor] pre {{ font-family: '{code}', monospace; }}"
                    )
                }}
            }

            div {
                class: {move || {
                    let mut c = "book-workspace".to_string();
                    if editor_writing.get() {
                        c.push_str(" is-writing");
                    }
                    if state.read_only.get() {
                        c.push_str(" is-read-only");
                    }
                    c
                }},
                // Edge-reveal for the faded chrome on desktop (web has its
                // `window` mousemove listener). The workspace fills the window,
                // so its move coordinates are viewport coordinates.
                onmousemove: move || {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        bail_if_stale!();
                        if !editor_writing.get() {
                            return;
                        }
                        let ctx = rinch_core::events::get_click_context();
                        if chrome_zone::in_reveal_zone(
                            ctx.mouse_x as f64,
                            ctx.mouse_y as f64,
                            ctx.viewport_width as f64,
                        ) {
                            stop_writing();
                        }
                    }
                },
                // ── Backdrop for mobile sidebar ──
                div {
                    class: {move || if store.sidebar_open.get() { "sidebar-backdrop open" } else { "sidebar-backdrop" }},
                    onclick: move || store.sidebar_open.set(false),
                }

                // ── Sidebar ──
                div {
                    // A bottom sheet on a phone (P7c).
                    class: {move || if store.sidebar_open.get() { "book-sidebar open" } else { "book-sidebar" }},

                    // Book header — mini jacket, title, quiet word-count line.
                    // Content up, tools down (#chapters mockup): this replaces the
                    // old flat title-plus-edit-pencil row with the object the rest
                    // of the app treats a book as (see `components/book_jacket.rs`).
                    div {
                        class: "ws-book",
                        onclick: move || {
                            let book = store.current_book.get();
                            if let Some(b) = book {
                                edit_book_title.set(b.title.clone());
                                edit_book_desc.set(b.description.clone());
                                edit_book_cover.set(b.cover_image.clone());
                                show_book_settings_modal.set(true);
                            }
                        },
                        div { class: "ws-book-mini" }
                        div {
                            style: "min-width: 0; flex: 1;",
                            div {
                                class: "ws-book-title",
                                {move || store.current_book.get().map(|b| b.title.clone()).unwrap_or_default()}
                            }
                            div {
                                class: "ws-book-words",
                                {move || {
                                    // The open manuscript's included bodies (P7c; P9c: only its
                                    // own); without a binder, the chapters.
                                    let open = open_ms::current(state, store);
                                    let words: u64 = match store.binder.get() {
                                        Some(view) => crate::binder_model::words_of(
                                            view.included_bodies(open.as_deref().unwrap_or_default()),
                                            &store.word_counts.get(),
                                        ),
                                        None => store.chapters.get().iter().map(|c| c.word_count).sum(),
                                    };
                                    format!("{} words", panes::chapters::format_word_count_full(words))
                                }}
                            }
                        }
                    }

                    div { class: "sheet-grab" }
                    if state.read_only.get() {
                        {plain_list::render(__scope, state, store)}
                    } else {
                        {binder::render(__scope, state, store)}
                        {binder::render_toast(__scope, state)}
                    }

                    // Tools footer strip — Timeline / Typography / Beta readers /
                    // History / Preview, demoted from equal-weight section headers to a row
                    // of icon buttons: these open roughly once a week, unlike the
                    // manuscript above. Sits above the theme/dashboard/logout row.
                    div { class: "ws-tools",
                        // Both write to the project, so a book without a binder has neither.
                        if !state.read_only.get() {
                            div {
                                class: "tool",
                                data-tip: "Timeline",
                                onclick: open_timeline_pane,
                                {render_tabler_icon(__scope, TablerIcon::Timeline, TablerIconStyle::Outline)}
                            }
                            div {
                                class: "tool",
                                data-tip: "Typography",
                                onclick: open_typography_pane,
                                {render_tabler_icon(__scope, TablerIcon::Typography, TablerIconStyle::Outline)}
                            }
                        }
                        // A project's manuscripts are its own to make (P9d, §3.1).
                        if !state.read_only.get() {
                            div {
                                class: "tool",
                                id: "tool-new-manuscript",
                                data-tip: "New manuscript",
                                onclick: move || manuscripts::open_new(state, store),
                                {render_tabler_icon(__scope, TablerIcon::Books, TablerIconStyle::Outline)}
                            }
                        }
                        div {
                            class: "tool",
                            data-tip: "Beta readers",
                            onclick: open_beta_pane,
                            {render_tabler_icon(__scope, TablerIcon::Users, TablerIconStyle::Outline)}
                            if !beta_links.get().is_empty() {
                                span { class: "badge", {move || format!("{}", beta_links.get().len())} }
                            }
                        }
                        div {
                            class: "tool",
                            data-tip: "History",
                            onclick: open_history_pane,
                            {render_tabler_icon(__scope, TablerIcon::History, TablerIconStyle::Outline)}
                        }
                        div {
                            class: "tool",
                            data-tip: "Preview as reader",
                            onclick: move || {
                                flush_pending_edits();
                                // The open manuscript's pages (P9c), named only when there are several.
                                router::navigate(Route::ReaderPreview(bid_signal.get(), open_ms::param(state, store)));
                            },
                            {render_tabler_icon(__scope, TablerIcon::Eye, TablerIconStyle::Outline)}
                        }
                        span { class: "sp" }
                        div {
                            class: "tool",
                            data-tip: "Theme",
                            onclick: toggle_dark,
                            // Reactive icon: an rsx `if` block re-renders the child
                            // node when dark_mode toggles. A bare `{expr}` block is
                            // captured once; a `{|| ...}` child closure is treated as
                            // reactive text by rinch, not a node.
                            if store.dark_mode.get() {
                                {render_tabler_icon(__scope, TablerIcon::Sun, TablerIconStyle::Outline)}
                            } else {
                                {render_tabler_icon(__scope, TablerIcon::Moon, TablerIconStyle::Outline)}
                            }
                        }
                        div {
                            class: "tool",
                            data-tip: "All projects",
                            onclick: go_dashboard,
                            {render_tabler_icon(__scope, TablerIcon::Home, TablerIconStyle::Outline)}
                        }
                        div {
                            class: "tool",
                            data-tip: "Sign out",
                            onclick: logout,
                            {render_tabler_icon(__scope, TablerIcon::Logout, TablerIconStyle::Outline)}
                        }
                    }
                }

                // ── Main Pane ──
                div { class: "book-main-pane",
                    // Mobile hamburger bar
                    div { class: "mobile-topbar",
                        ActionIcon {
                            variant: "subtle",
                            onclick: toggle_sidebar,
                            {render_tabler_icon(__scope, TablerIcon::Menu2, TablerIconStyle::Outline)}
                        }
                        if current_chapter_has_feedback() {
                            ActionIcon {
                                variant: {move || if show_feedback_sidebar.get() { "filled".to_string() } else { "subtle".to_string() }},
                                size: "sm",
                                onclick: move || show_feedback_sidebar.update(|v| *v = !*v),
                                {render_tabler_icon(__scope, TablerIcon::MessageCircle, TablerIconStyle::Outline)}
                            }
                        }
                    }

                    // The manuscript view, or the notice page of a book without a binder
                    {panes::manuscript::render(__scope, state, store)}
                    {plain_list::render_pane(__scope, state, store)}
                    {binder::render_move_to(__scope, state, store)}

                    // Editor pane (CSS toggle, always in DOM — preserves undo history)
                    {panes::editor::render(
                        __scope,
                        state,
                        store,
                        open_note_by_id,
                        book_id.clone(),
                        saved_here_only,
                        go_back_to_chapters,
                        save_chapter_title_inline,
                        schedule_chapter_autosave,
                        author_reply,
                        resolve_feedback,
                        delete_feedback,
                    )}

                    // Typography pane (CSS toggle)
                    {panes::typography::render(__scope, state, store)}

                    // Beta Readers pane (CSS toggle)
                    {panes::beta_readers::render(
                        __scope,
                        state,
                        store,
                        copy_beta_link,
                        toggle_beta_link_active,
                        delete_beta_link,
                        author_reply,
                        resolve_feedback,
                        delete_feedback,
                        navigate_to_feedback,
                    )}

                    // Timeline pane (CSS toggle)
                    {panes::notes::render(__scope, state, store)}

                    // Note Editor pane (CSS toggle)
                    {panes::note_editor::render(
                        __scope,
                        state,
                        store,
                        book_id.clone(),
                        saved_here_only,
                        leave_note,
                        schedule_note_save,
                    )}

                    // History pane (CSS toggle)
                    {panes::history::render(__scope, state, store)}

                    // Calendar pane (CSS toggle) — notes card 4
                    {panes::calendar::render(__scope, state, store)}
                }
            }

            {modals::render(
                __scope,
                state,
                store,
                book_id.clone(),
                save_book_settings,
                add_beta_link,
                update_beta_link,
            )}

            // New manuscript and Delete manuscript (P9d).
            {manuscripts::render(__scope, state, store)}
            {duplicate::render(__scope, state, store)}

            // Find and replace — a floating overlay, not a pane: it stays open
            // over whichever pane is showing, which is the whole point of a
            // book-wide search.
            {panes::find::render(__scope, state, store)}
        }
    }
}
