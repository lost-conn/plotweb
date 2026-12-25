use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::text_preset;
use plotweb_common::{
    BetaFeedback, BetaReaderLink, Book,
    NoteTree,
    UpdateBookRequest,
};

use crate::api;
use crate::fonts;
use crate::local_store::SurfaceId;
use crate::pages::editor_utils;
use crate::store::AppStore;

mod beta_links;
mod link_stop;
mod binder;
mod calendar_form;
mod chrome_zone;
mod columns;
#[cfg(any(target_arch = "wasm32", test))]
mod columns_motion;
mod composing;
mod connections;
mod connections_layout;
mod css;
mod feedback;
mod kept_here;
mod flush;
mod follow;
mod duplicate;
mod export;
mod send_first;
mod manuscripts;
mod modals;
mod ms_filter;
mod open_ms;
mod panes_store;
pub(crate) use open_ms::query as manuscript_query;
pub(crate) mod notes_filter;
mod panes;
// The P10a nine-editor typing-latency harness (`docs/phase-p10-panes.md`, "P10a results").
// Only in a build with `--features perf-harness`; a normal build has no such module.
#[cfg(feature = "perf-harness")]
pub(crate) mod perf_panes;
mod plain_list;
mod quote_highlight;
mod recount;
mod scene_card;
mod scene_nav;
pub(crate) mod sigils;
mod spine_layout;
mod stage;
mod stall;
mod state;
mod surface;
mod tap_through;
mod time_entry;
mod views;
mod ribbon;
mod timeline_layout;
mod timeline_rows;
mod tools;

use state::BookState;

/// What a pane shows (phase P, P10b: one per pane, `surface::PaneState::view`; the
/// layout's own name for it is `panes_model::View`, `surface::model_view`).
#[derive(Clone, Debug, PartialEq)]
enum BookPane {
    /// The manuscript view (`panes::manuscript`), or the notice page of a book without
    /// a binder (`plain_list`).
    Chapters,
    /// A node in the pane's editor, scene mode (a node with a role: the chapter editor's
    /// tools).
    Editor(String),
    Typography,
    BetaReaders,
    /// The notes on a timeline (`panes::notes`).
    Timeline,
    /// Who is joined to whom (`panes::connections`).
    Connections,
    /// A node in the pane's editor, note mode (a role-less node: the note editor's tools).
    NoteEditor(String),
    History,
    /// The book's calendar (notes card 4). Reached from the timeline and from a
    /// note's time field, never from the tools strip: a book that keeps the default
    /// calendar need never see it.
    Calendar,
    /// Nothing yet (P10c, split panes): what could go here, and why it is empty if what it
    /// showed is gone (`stage::render_empty`).
    Empty,
}

/// How long the server is waited for before the project opens from this device.
const DEVICE_COPY_MS: u32 = 5_000;

/// Open the project from what this device stores of it, if it can be.
fn open_from_device(state: BookState, store: AppStore) {
    crate::local_book::open_stored(&state.bid_signal.get(), store, move |book| {
        if state.live() {
            state.load_failed.set(false);
            state.font_settings.set(book.font_settings.clone().unwrap_or_default());
        }
    });
}

/// Fetch the book, its chapters, notes and feedback, and open its structure document. If
/// the server does not send the book or its chapters the page says so (`load_failed`), and
/// all of it is asked for again, unless the answer was one that will not change. Meanwhile
/// the page shows what this device holds of the project, if it holds it.
fn load_book(state: BookState, store: AppStore, tries: u32) {
    let BookState { font_settings, bid_signal, .. } = state;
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
                if crate::local_book::opened_here(&bid) {
                    // Opened from this device while the server could not be asked: the
                    // project stays as it is, and only what comes beside it is taken.
                    crate::sync::note_cutover(&book.id, book.cutover, store);
                    crate::local_book::caught_up(book, store);
                    state.load_failed.set(false);
                    load_feedback(state, bid);
                    return;
                }
                crate::local_book::remember(&book);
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
                if matches!(e.status, 403 | 404 | 410) {
                    crate::local_book::forget_record(&bid);
                }
                failed = Some(e.status);
                None
            }
        };
        crate::unreadable::get_chapters(&format!("/api/books/{}/chapters", bid), move |ch_result| {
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
                    if !crate::local_book::opened_here(&bid) {
                        store.chapters.set(chapters.clone());
                    }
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
                    if crate::open_page::may_pass(status)
                        && (crate::local_book::opened_here(&bid) || crate::local_book::reopen_held(&bid, store)) =>
                {
                    crate::open_page::retry(state.page, tries, move || load_book(state, store, tries + 1));
                    return;
                }
                Some(status) => {
                    state.load_failed.set(true);
                    state.load_refused.set(!crate::open_page::may_pass(status));
                    if crate::open_page::may_pass(status) {
                        // Not open in this session: from what this device stores, if it can.
                        open_from_device(state, store);
                        crate::open_page::retry(state.page, tries, move || load_book(state, store, tries + 1));
                    }
                }
            }

            // Also fetch the notes, then open the book's structure document (its project,
            // or `book:` where it has none) and project it over the REST signals. On
            // divergence the document wins.
            let bid_book = bid.clone();
            crate::unreadable::get_notes(&format!("/api/books/{}/notes", bid), move |notes_result| {
                if !state.live() {
                    return;
                }
                // Opened from this device meanwhile: the project's own notes are shown.
                if crate::local_book::opened_here(&bid_book) {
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

            load_feedback(state, bid);
        });
    });
}

/// `pane` has no text to show for node `id`, which could not be asked for: open it again
/// after a delay, unless it shows something else by then. `asked`: how often each was, and
/// whether its timer runs.
fn ask_again(
    state: BookState,
    store: AppStore,
    pane: surface::PaneState,
    id: String,
    asked: Rc<RefCell<HashMap<(SurfaceId, String), (u32, bool)>>>,
) {
    let key = (pane.id, id);
    let tries = {
        let mut asked = asked.borrow_mut();
        let (tries, waiting) = asked.entry(key.clone()).or_default();
        if std::mem::replace(waiting, true) {
            return;
        }
        *tries
    };
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(crate::open_page::delay_ms(tries), move || {
            if !state.live() {
                return;
            }
            // Nothing is asked while the server has not said who is signed in.
            let ask = !crate::session::unconfirmed();
            asked.borrow_mut().insert(key.clone(), (if ask { tries.saturating_add(1) } else { tries }, false));
            let waits = state.all_panes().iter().any(|p| p.id == pane.id)
                && matches!(pane.view.get(), BookPane::Editor(id) | BookPane::NoteEditor(id) if id == key.1)
                && crate::local_store::no_text(pane.id)
                && !crate::unreadable::is(&key.1);
            if !waits {
                return;
            }
            if ask {
                surface::reopen(state, store, pane);
            } else {
                ask_again(state, store, pane, key.1, asked);
            }
        })
    });
}

/// The project's beta links, then its feedback.
fn load_feedback(state: BookState, bid: String) {
    let BookState { beta_links, beta_feedback, .. } = state;
    api::get::<Vec<BetaReaderLink>>(&format!("/api/books/{}/beta-links", bid), move |links_result| {
        if !state.live() {
            return;
        }
        state.beta_links_unknown.set(links_result.is_err());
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
}

#[component]
pub fn book_page(book_id: String) -> NodeHandle {
    let store = use_store::<AppStore>();
    // First of all: what the store holds is still the last project's page.
    let page = crate::local_book::open_page(&book_id, store);
    __scope.on_cleanup(move || crate::open_page::leave(page));
    // All of book_page's ~89 signals live on one `Copy` struct (see `state.rs`) so
    // pane/modal render functions take `state: BookState` instead of a long, drifting
    // parameter list. Destructured back into plain locals immediately below so every
    // closure and rsx block downstream is unchanged from before the split.
    let split = rinch_core::untracked(|| store.split_panes.get());
    let state = BookState::make(&book_id, page, split);
    // What the last page's panes were bound to is nobody's now: a document stays "open", and
    // is refused to any other pane, for as long as a surface holds it (P10c).
    crate::local_store::release_page_surfaces(split);
    __scope.on_cleanup(move || {
        // Unless another page took over, which did it as it opened.
        if split && crate::open_page::is_current(page) {
            crate::local_store::release_page_surfaces(true);
        }
        crate::sync::poll_only(None);
    });
    // The panes (`docs/phase-p10-panes.md`): each is a `surface::PaneState` with its own
    // editor. With "Split panes" off the page draws this one, as it always has; with it on
    // (P10c) this is the first, and `stage` draws the layout's.
    let pane = state.focused();
    surface::install(state, store, pane);
    surface::keep_layout_in_step(__scope, state, store);
    // This device's record of the layout: read, repaired, kept, and with split panes on put
    // up (`stage::install`).
    panes_store::restore(state);
    stage::install(__scope, state, store);
    // Where the author left this project on this device (P9c, Q6).
    open_ms::restore(state);
    panes::timeline::restore(state);
    panes::connections::restore(state);
    // The manuscript filter's result, once per write or filter change (P8d).
    ms_filter::install(state, store);
    // How much feedback waits on each manuscript.
    tools::install(state, store);
    // Only the fields `book_page`'s own closures (not a pane/modal file) touch directly
    // are destructured here; the rest ride along on `state`, passed whole to the
    // `panes::*::render` / `modals::render` calls at the bottom of this function.
    let BookState {
        editor_writing,
        bid_signal,
        beta_feedback,
        show_book_settings_modal,
        edit_book_title,
        edit_book_desc,
        edit_book_cover,
        ..
    } = state;

    // The editor's change callback runs outside any render scope, so the document handle
    // the sigil menu's caret geometry needs is captured here, once, while there is one
    // (it used to be captured by the note editor's render, which now runs again whenever
    // a pane's editor changes mode).
    state.sigil_doc.set(Some(__scope.doc_weak()));
    panes::note_editor::install_sigil_keys(state, book_id.clone());

    // Keep the editors' color scheme in sync with the app theme. `set_dark_mode` is a
    // no-op before mount; the load paths (chapter/note open) also set it, so the
    // initial state is applied once an editor is actually shown.
    __scope.create_effect(move || {
        let dark = store.dark_mode.get();
        for p in state.all_panes() {
            p.handle.get().set_dark_mode(dark);
        }
    });

    // Leaving the page: no note save may fire after it. The leave paths flush first, so
    // nothing pending is lost; the debounce callback already bails on a freed scope
    // (`bail_if_stale!`), and this cancels it outright. Read with `is_alive` +
    // `try_get`: whether the page's signals are still alive while its cleanups run is
    // not something to lean on, and `get` panics on a freed slot.
    // A chapter title still waiting is written here for the one exit that flushes nothing
    // first, the browser's Back button. Nothing else of the page is read.
    // Every pane's: its title waiting, its timer.
    let cleanup_book = book_id.clone();
    __scope.on_cleanup(move || {
        if !state.panes.is_alive() {
            return;
        }
        let Some(panes) = state.panes.try_get() else { return };
        for p in panes {
            if p.title_edit.is_alive()
                && let Some(Some(edit)) = p.title_edit.try_get()
            {
                let _ = edit.write(&cleanup_book, store);
            }
            if p.timer.is_alive()
                && let Some(Some(handle)) = p.timer.try_get()
            {
                rinch_core::clear_timeout(handle);
            }
        }
    });

    // A manuscript just made opens once the binder shows it (P9d).
    manuscripts::install(__scope, state, store);
    beta_links::install(__scope, state, store);

    // The fonts of every manuscript the page can show (P9c): the book's, and each other
    // manuscript's own, as one set, so neither a scene nor a pane unloads another's.
    __scope.create_effect(move || {
        fonts::load_fonts(&open_ms::all_fonts(store));
    });
    // And those of the text presets that what is shown here names.
    __scope.create_effect(move || store.text_presets.with(fonts::follow_presets));

    // Whether anything here can be changed (see the field). Written only when that
    // changes, so nothing drawn under it is redrawn by an ordinary edit.
    __scope.create_effect(move || {
        let read_only = !plain_list::has_binder(state, store);
        state.read_only.set_if_changed(read_only);
    });

    // What is open was opened on the structure, and with the right to edit, there was
    // then. When either changes (the project arrives late, or the book moves to one
    // mid-session) open it again: that attaches the right document, editable or not.
    __scope.create_effect(move || {
        let structure = store.opened.get().map(|(_, s)| s);
        let now = (structure, state.read_only.get());
        // Each pane's, in its own pane: the same document, so not an "open" for the
        // never-twice rule (§8.1).
        rinch_core::untracked(|| {
            if state.opened_as.get() == now {
                return;
            }
            if structure.is_some() {
                for p in state.all_panes() {
                    surface::reopen(state, store, p);
                }
            }
            // Last: the stored layout waits for it (`stage::install`).
            state.opened_as.set(now);
        });
    });

    // A text the server could not read can be read again: a pane that had nothing to show
    // for it opens it. So does one whose text could not be asked for, once it can.
    let asked: Rc<RefCell<HashMap<(SurfaceId, String), (u32, bool)>>> = Rc::default();
    __scope.create_effect(move || {
        store.reached.get();
        for p in state.all_panes() {
            let (BookPane::Editor(id) | BookPane::NoteEditor(id)) = p.view.get() else { continue };
            if !crate::unreadable::is(&id) && rinch_core::untracked(|| crate::local_store::no_text(p.id)) {
                rinch_core::untracked(|| surface::reopen(state, store, p));
            }
        }
    });
    // Nor does the server have to have been away for long enough to be noticed: a text that
    // did not come is asked for again by itself, ever more slowly.
    __scope.create_effect(move || {
        for p in state.all_panes() {
            let (BookPane::Editor(id) | BookPane::NoteEditor(id)) = p.view.get() else { continue };
            if crate::local_store::no_text(p.id) && !crate::unreadable::is(&id) {
                ask_again(state, store, p, id, asked.clone());
            }
        }
    });

    // The "no text of its own" line (phase P, P7b) is about the node it was opened for:
    // clear it once no pane shows it.
    __scope.create_effect(move || {
        let stays = state.all_panes().iter().any(|p| {
            p.scene().is_some_and(|id| {
                crate::local_project::body_to_open(&bid_signal.get(), &id, crate::local_store::BodyKind::Chapter)
                    == crate::local_project::BodyOpen::NoText
            })
        });
        if !stays {
            rinch_core::untracked(|| crate::local_book::clear_notice(crate::local_project::NO_TEXT_NOTICE));
        }
    });

    // Its empty editor's prompt, and its title following its row (each pane's: the stage's
    // panes have theirs where they are drawn).
    if !split {
        surface::watch(__scope, state, store, pane);
    }

    // ── Keep the spellchecker's word lists current ───────────────
    // The book's entity notes are its proper nouns; feeding their titles to the
    // speller is what stops a character's name being underlined on every page.
    // Re-run whenever the notes change (a note created, renamed, or given the
    // entity facet), because each of those changes the set of names.
    //
    // All three effects repaint every pane's editor: one speller serves them, a
    // note's body is prose too, and a word added in one editor should stop being
    // underlined in every other as well.
    __scope.create_effect(move || {
        let words = crate::spell::entity_words_from_notes(&store.notes.get());
        let handles: Vec<_> = state.all_panes().iter().map(|p| p.handle.get()).collect();
        if let Some((first, rest)) = handles.split_first() {
            crate::spell::plugin::set_entity_words(first, words);
            rest.iter().for_each(crate::spell::plugin::force_redraw);
        }
    });

    // The account's own words. `local_dictionary` hands them to the plugin as they
    // arrive (from local storage, then the server, then an "Add to dictionary")
    // and then sets this signal; this is the half that makes the editor redraw.
    __scope.create_effect(move || {
        let _ = store.user_dictionary.get();
        let handles: Vec<_> = state.all_panes().iter().map(|p| p.handle.get()).collect();
        if let Some((first, rest)) = handles.split_first() {
            crate::spell::plugin::user_words_changed(first);
            rest.iter().for_each(crate::spell::plugin::force_redraw);
        }
    });

    // The switch is each manuscript's (synced with the project), so each pane's editor
    // follows what it shows: a scene its own manuscript, a note the pane's open one.
    __scope.create_effect(move || {
        let spelling = store.spelling.get();
        for pane in state.all_panes() {
            let node = match pane.view.get() {
                BookPane::Editor(id) => Some(id),
                _ => None,
            };
            let open = open_ms::current(state.at(pane), store);
            let on = spelling.editor(node.as_deref(), open.as_deref());
            crate::spell::plugin::set_switch(&pane.handle.get(), &pane.spell.get(), on);
        }
    });

    // Whether the chapter currently open in the editor has any feedback — the
    // mobile hamburger bar's message-circle toggle only makes sense to show when
    // there's something for it to open. (The desktop editor topbar has its own
    // copy of this same check — see `current_chapter_feedback` in
    // `panes::editor::render` — because that one also needs the filtered list
    // itself, not just whether it's non-empty.)
    let current_chapter_has_feedback = move || {
        state.focused().scene().is_some_and(|cid| beta_feedback.get().iter().any(|f| f.chapter_id == cid))
    };
    // The focused pane's feedback rail.
    let feedback_rail = move || state.focused().tools.show_feedback_sidebar;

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
    // The server may take its time, or hang: this device's copy opens meanwhile, if it has one.
    rinch_core::reactive::unowned(|| rinch_core::set_timeout(DEVICE_COPY_MS, move || {
        if state.live() && store.current_book.get().is_none() {
            open_from_device(state, store);
        }
    }));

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
                // Said, and fetched now if a pane has the note open (an open body
                // otherwise asks every 20 s; a closed one has the sweep).
                crate::ws::WsMessage::NoteWrittenByAgent { note_id, title, by } => {
                    let bid = state.bid_signal.get();
                    let body = crate::local_project::body_name(&bid, &note_id, crate::local_store::BodyKind::Note);
                    crate::sync::send_now(&bid, &[body]);
                    let title = if title.trim().is_empty() { "Untitled" } else { title.trim() };
                    stage::say(state, format!("{by} (AI) wrote in the note \u{201c}{title}\u{201d}"));
                }
            }
        });
        // Leaving the page closes it (one socket per page opened used to stay open, and
        // reconnect, for the rest of the tab's life).
        __scope.on_cleanup(move || socket.close());
    }

    // ── The pane's saves (`surface`: the debounced scene and note saves, the title) ──
    // Ctrl+S: the focused pane's scene.
    let save_focused = move || {
        let pane = state.focused();
        if let Some(cid) = pane.scene() {
            surface::save_scene(state, pane, &cid);
        }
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
    // The workspace's node, once drawn: where the text is, for the pointer over it.
    let workspace_node: Signal<Option<NodeHandle>> = Signal::new(None);
    // Where the pointer last was, and the window's width then, while the chrome is faded:
    // where it was reaching when it leaves the window.
    let pointer_was: Signal<Option<(f64, f64, f64)>> = Signal::new(None);
    let near_chrome = move |x: f64, y: f64, w: f64| {
        if store.chrome_fade.get().fades_toolbar() {
            chrome_zone::in_reveal_zone(x, y, w) || stage::reaching_for_a_strip(state, x, y)
        } else {
            // Only the sidebar is away: a reach for the toolbar or a pane's strip is not one.
            chrome_zone::in_sidebar_zone(x, y, w, state.beside())
        }
    };
    // A pointer moved to `(x, y)` while the author writes. `finger`: a tap's own move, which
    // comes after the caret is placed.
    let pointer_moved = move |x: f64, y: f64, w: f64, finger: bool| {
        pointer_was.set((!finger).then_some((x, y, w)));
        let near = near_chrome(x, y, w);
        // Beside another pane the chrome fades in place and moves nothing.
        let over_text = near
            && !finger
            && chrome_zone::chrome_moves_text(w)
            && !state.beside()
            && over_the_text(state, workspace_node, x, y);
        if chrome_zone::is_reaching(x, y, w, near, over_text) {
            stop_writing();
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
                save_focused();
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
            } else if accel && event.key().eq_ignore_ascii_case("b") && !in_prose(&event) {
                // Ctrl+B: the binder, while it is a sheet. In the prose it is Bold.
                if stage::toggle_sheet(state, store) {
                    event.prevent_default();
                }
            }
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref()).ok();
        keydown.forget();

        // Before anything else hears a press: a tap is spent by what it opened.
        tap_through::watch(state);

        // Before `composing` hears the press: what it writes narrows the sigil menu.
        let menu_press = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
            bail_if_stale!();
            let on_menu = event.type_() == "pointerdown"
                && event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .is_some_and(|el| el.closest(".sigil-menu").ok().flatten().is_some());
            panes::note_editor::sigil_menu_pressed(state.at(state.focused()), store, on_menu);
        }) as Box<dyn FnMut(_)>);
        for name in ["pointerdown", "pointerup", "pointercancel"] {
            window.add_event_listener_with_callback_and_bool(name, menu_press.as_ref().unchecked_ref(), true).ok();
        }
        menu_press.forget();

        // A word being composed is written where it was begun, before a press is anything
        // else's.
        composing::watch(state);

        if state.split {
            // A phone's keyboard on the screen (P10f, §6.3): the visual viewport is much
            // shorter than the window. The stops' switcher is put away while it is up, and
            // the chrome comes back when it goes down (the author has stopped typing).
            if let Some(viewport) = window.visual_viewport() {
                let resized = wasm_bindgen::closure::Closure::wrap(Box::new(move |_: web_sys::Event| {
                    bail_if_stale!();
                    let Some(window) = crate::platform::window() else { return };
                    let inner = window.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let (seen, scale) = window.visual_viewport().map_or((inner, 1.0), |v| (v.height(), v.scale()));
                    let up = stage::keyboard_is_up(inner, seen, scale);
                    if state.keyboard_up.get() != up {
                        state.keyboard_up.set(up);
                        if !up {
                            stop_writing();
                        }
                    }
                }) as Box<dyn FnMut(_)>);
                viewport.add_event_listener_with_callback("resize", resized.as_ref().unchecked_ref()).ok();
                resized.forget();
            }
        }

        // A tap's `mousemove` does not say it was a finger's; the pointer event before it does.
        let finger_last = std::rc::Rc::new(std::cell::Cell::new(false));
        let kind = wasm_bindgen::closure::Closure::wrap(Box::new({
            let finger_last = finger_last.clone();
            move |event: web_sys::Event| {
                if let Some(pointer) = event.dyn_ref::<web_sys::PointerEvent>() {
                    finger_last.set(pointer.pointer_type() == "touch");
                }
            }
        }) as Box<dyn FnMut(_)>);
        for name in ["pointerdown", "pointermove"] {
            window.add_event_listener_with_callback_and_bool(name, kind.as_ref().unchecked_ref(), true).ok();
        }
        kind.forget();

        // Pointer move — brings the chrome back, but only when it's a reach for
        // the chrome itself (see `chrome_zone::in_reveal_zone`): a strip down the
        // left edge (the sidebar), a band across the top (topbar/toolbar/"Notes
        // here"), a strip down the right edge (the feedback rail). A move that
        // stays over the prose — which is most of them, while reading back what
        // was just typed, or on the way to a line — is a no-op. Only acts
        // while collapsed (the `editor_writing.get()` check), so a mousemove
        // while the chrome is already showing is a no-op rather than a signal
        // write on every pixel of cursor travel. A layout shift from the
        // collapse itself never fires this — `mousemove` only follows real
        // pointer motion.
        let mousemove = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
            bail_if_stale!();
            // A handle drag whose release was never heard (let go outside the window):
            // the first move with no button held ends it.
            if event.buttons() == 0 {
                stage::end_resize(state);
            }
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
            pointer_moved(
                event.client_x() as f64,
                event.client_y() as f64,
                viewport_w,
                finger_last.get(),
            );
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback("mousemove", mousemove.as_ref().unchecked_ref()).ok();
        mousemove.forget();
        // A handle drag ends at the release wherever it lands, outside the drag overlay
        // too (a browser sends a release outside the window to it, from a press inside).
        let mouseup = wasm_bindgen::closure::Closure::wrap(Box::new(move |_: web_sys::MouseEvent| {
            bail_if_stale!();
            stage::end_resize(state);
        }) as Box<dyn FnMut(_)>);
        window.add_event_listener_with_callback_and_bool("mouseup", mouseup.as_ref().unchecked_ref(), true).ok();
        mouseup.forget();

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
                panes_store::save_now(state);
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

    // The panes' keys (§5.3): Ctrl+Alt+Left, Right, Up and Down the next pane over,
    // Ctrl+Alt+Shift+Right and Down a split (Ctrl+Alt+H, J, K, U and Ctrl+Alt+Shift+J, K do
    // the same where the system keeps the arrows), Ctrl+Alt+W a close, Ctrl+Alt+F follow. On both
    // targets through rinch's own listener, which is asked before the focused editor: its
    // Alt+Left and Ctrl+Left take the key, and the page's `window` listener above never
    // hears it.
    rinch_core::on_app_key(move |e| state.live() && stage::pane_key(state, store, e));
    // A drag ends here whatever became of its source (`stage::hear_drag_ends`).
    stage::hear_drag_ends(state);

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
        let in_text = surface::key_in_prose();
        if !state.live() {
            return false;
        }
        if !e.is_down() {
            return false;
        }
        let accel = e.ctrl || e.meta;
        if accel && e.key.eq_ignore_ascii_case("s") {
            save_focused();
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
        } else if accel && e.key.eq_ignore_ascii_case("b") {
            // Ctrl+B: the binder, while it is a sheet. In the prose it is Bold, and this
            // listener is asked before the editor is.
            !in_text && stage::toggle_sheet(state, store)
        } else {
            false
        }
    });

    // Auto-save on edit, and the chrome fade: each pane's editor's change hook
    // (`surface::install`, above).

    // ── Book settings save ──────────────────────────────────────
    let save_book_settings = move || {
        let title = edit_book_title.get();
        if title.trim().is_empty() {
            return;
        }
        state.book_settings_error.set(None);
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
                // The sheet stays open, with what was typed, until the server has it.
                if state.live() {
                    match &result {
                        Ok(_) => show_book_settings_modal.set(false),
                        Err(e) => state.book_settings_error.set(Some(e.after("The settings were not saved."))),
                    }
                }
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

    let toggle_sidebar = move || {
        store.sidebar_open.update(|o| *o = !*o);
    };

    let tools_rail = move |__scope: &mut RenderScope| render_rail(__scope, state, store);

    let topbar = rsx! {
        // Mobile hamburger bar
        div { class: "mobile-topbar",
            ActionIcon {
                variant: "subtle",
                onclick: toggle_sidebar,
                {render_tabler_icon(__scope, TablerIcon::Menu2, TablerIconStyle::Outline)}
            }
            if current_chapter_has_feedback() {
                ActionIcon {
                    variant: {move || if feedback_rail().get() { "filled".to_string() } else { "subtle".to_string() }},
                    size: "sm",
                    onclick: move || feedback_rail().update(|v| *v = !*v),
                    {render_tabler_icon(__scope, TablerIcon::MessageCircle, TablerIconStyle::Outline)}
                }
            }
        }
    };
    let main_pane = if split {
        rsx! {
            div { class: "book-main-pane",
                {topbar}
                // Drawn one at a time (P10f, §6.2): the tabs above the pane in front.
                if stage::switcher_shown(state, store, stage::Switcher::Tabs) {
                    {stage::render_switcher(__scope, state, store, stage::Switcher::Tabs)}
                }
                {stage::render(__scope, state, store, book_id.clone())}
                {binder::render_move_to(__scope, state, store)}
                // On a phone (§6.3): the stops along the bottom, away while the author
                // writes.
                if stage::switcher_shown(state, store, stage::Switcher::Stops) {
                    {stage::render_switcher(__scope, state, store, stage::Switcher::Stops)}
                }
            }
        }
    } else {
        let (scene_book, note_book) = (book_id.clone(), book_id.clone());
        let main = rsx! {
            div { class: "book-main-pane",
                {topbar}

                // ── The pane: one (`pane`). Each of its views is always in the DOM,
                // toggled by CSS on what the pane shows. ──

                // The manuscript view, or the notice page of a book without a binder
                {panes::manuscript::render(__scope, state, store, pane)}
                {plain_list::render_pane(__scope, state, store, pane)}
                {binder::render_move_to(__scope, state, store)}

                // The pane's one editor surface (P10b, Q1 = (b)): the chapter editor's
                // chrome in scene mode, the note editor's in note mode, around the
                // pane's one editor. Only the chrome is rebuilt when the mode changes
                // (the old chrome goes before the new one mounts the handle); the
                // editor itself is the pane's for its life, and stays in the DOM
                // while the pane shows a tool (CSS toggle).
                if pane.mode.get() == surface::Mode::Scene {
                    {views::scene(__scope, state, store, pane, scene_book.clone())}
                } else {
                    {views::note(__scope, state, store, pane, note_book.clone())}
                }

                // The tools (CSS toggle)
                {panes::typography::render(__scope, state, store, pane)}
                {views::beta_readers(__scope, state, store, pane)}
                {panes::notes::render(__scope, state, store, pane)}
                {panes::connections::render(__scope, state, store, pane)}
                {panes::history::render(__scope, state, store, pane)}
                {panes::calendar::render(__scope, state, store, pane)}
            }
        };
        pane.root.set(Some(main.clone()));
        main
    };

    let page_node = rsx! {
        Fragment {
            style { {css::TYPOGRAPHY_CSS} }
            style { {css::NOTES_CSS} }
            style { {css::CONNECTIONS_CSS} }
            style { {css::BOOK_WORKSPACE_CSS} }
            style { {css::BINDER_CSS} }
            style { {crate::components::dialog::DIALOG_CSS} }
            style { {crate::components::sheet::SHEET_CSS} }
            style { {link_stop::CSS} }
            style { {editor_utils::EDITOR_CSS} }
            style { {css::FIND_CSS} }
            // Editor font styles: the page's chrome follows the focused pane's
            // manuscript, and each pane's editor its own (P10b, §5.2 per pane).
            style { {move || page_font_css(&open_ms::fonts_of(store, open_ms::fonts_root(state, store).as_deref()))} }
            for p in state.all_panes() {
                style {
                    key: {p.id},
                    {move || pane_font_css(p.id, &open_ms::fonts_of(store, open_ms::fonts_root_of(state, store, p).as_deref()))}
                }
            }
            // The project's text presets, in whatever of the page shows a text: the editors of
            // scenes and notes, an old version in History.
            style { {move || store.text_presets.with(|p| text_preset::css(p, ".book-workspace"))} }
            if split {
                style { {css::STAGE_CSS} }
            }
            if store.editor_columns.get() {
                style { {columns::COLUMNS_CSS} }
            }

            div {
                class: {move || {
                    let mut c = "book-workspace".to_string();
                    if editor_writing.get() {
                        c.push_str(" is-writing");
                    }
                    if !store.chrome_fade.get().fades_toolbar() {
                        c.push_str(" keeps-bars");
                    }
                    if state.read_only.get() {
                        c.push_str(" is-read-only");
                    }
                    if state.beside() {
                        c.push_str(" has-panes");
                    }
                    if store.editor_columns.get() {
                        c.push_str(" keeps-size");
                    }
                    if stage::sheet(state) {
                        c.push_str(" has-rail");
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
                        pointer_moved(ctx.mouse_x as f64, ctx.mouse_y as f64, ctx.viewport_width as f64, false);
                    }
                },
                // Out of the window from beside its edge: pushed past the text, to the chrome.
                onmouseleave: move || {
                    bail_if_stale!();
                    if editor_writing.get()
                        && let Some((x, y, w)) = pointer_was.get()
                        && near_chrome(x, y, w)
                    {
                        stop_writing();
                    }
                },
                // ── Backdrop for mobile sidebar ──
                div {
                    class: {move || {
                        let mut c = "sidebar-backdrop".to_string();
                        if stage::sheet(state) {
                            c.push_str(" is-sheet");
                        }
                        if store.sidebar_open.get() {
                            c.push_str(" open");
                        }
                        c
                    }},
                    onclick: move || store.sidebar_open.set(false),
                }

                // ── Sidebar ──
                div {
                    // A bottom sheet on a phone (P7c), one from the left beside several panes
                    // (P10c).
                    class: {move || {
                        let mut c = "book-sidebar".to_string();
                        if stage::sheet(state) {
                            c.push_str(" is-sheet");
                        }
                        if store.sidebar_open.get() {
                            c.push_str(" open");
                        }
                        c
                    }},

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
                                state.book_settings_error.set(None);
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
                                    crate::binder_model::words_phrase(words)
                                }}
                            }
                        }
                        // The open manuscript's fonts. It writes, so not without a binder.
                        if !state.read_only.get() {
                            {tools::header_button(__scope, "tool-typography", "Typography", TablerIcon::Typography, move || tools::typography(state, store))}
                        }
                    }

                    div { class: "sheet-grab" }
                    if state.read_only.get() {
                        {plain_list::render(__scope, state, store)}
                    } else {
                        {binder::render(__scope, state, store)}
                        // Over a sheet it would go with it: then it is the page's, below.
                        if !split {
                            {binder::render_toast(__scope, state, store)}
                        }
                    }

                    // What acts on no one thing listed above it: the page's layout, its
                    // versions, the app. (Every other tool sits beside what it acts on.)
                    div { class: "ws-tools",
                        // The layout presets (P10e, §5.4), with split panes on. Not on a
                        // phone, where a pane opens only beside (§6.3).
                        if split && stage::binder_as(state) != crate::panes_model::BinderAs::BottomSheet {
                            div {
                                class: "tool",
                                id: "tool-layout",
                                role: "button",
                                tabindex: "0",
                                data-tip: "Layout",
                                aria-label: "Layout",
                                aria-expanded: {move || if state.presets_open.get() { "true" } else { "false" }},
                                onclick: move || tools::toggle_presets(state),
                                onkeydown: move |e: &KeyEventData| tools::activates(e) && { tools::toggle_presets(state); true },
                                {render_tabler_icon(__scope, TablerIcon::LayoutGrid, TablerIconStyle::Outline)}
                            }
                        }
                        {tools::tool(__scope, "History", TablerIcon::History, move || tools::history(state, store))}
                        span { class: "sp" }
                        // An `if` block: a node picked by a signal is captured once
                        // anywhere else (a `{|| ...}` child is reactive text).
                        if store.dark_mode.get() {
                            {tools::tool(__scope, "Theme", TablerIcon::Sun, move || tools::toggle_theme(store))}
                        } else {
                            {tools::tool(__scope, "Theme", TablerIcon::Moon, move || tools::toggle_theme(store))}
                        }
                        {tools::tool(__scope, "All projects", TablerIcon::Home, move || tools::all_projects(state, store))}
                    }
                }

                // ── Main Pane ── (after the tools rail, which takes the sidebar's place
                // while the binder is a sheet over the panes: P10c, §4.1)
                if stage::sheet(state) {
                    {tools_rail(__scope)}
                }
                {main_pane}
                if split {
                    {binder::render_toast(__scope, state, store)}
                    {stage::render_toast(__scope, state, store)}
                    if state.presets_open.get() {
                        {stage::render_presets(__scope, state, store)}
                    }
                }
            }

            {modals::render(
                __scope,
                state,
                store,
                book_id.clone(),
                save_book_settings,
            )}

            {beta_links::render_sheets(__scope, state, store)}

            // New manuscript and Delete manuscript (P9d).
            {manuscripts::render(__scope, state, store)}
            {duplicate::render(__scope, state, store)}

            // Find and replace — a floating overlay, not a pane: it stays open
            // over whichever pane is showing, which is the whole point of a
            // book-wide search.
            {panes::find::render(__scope, state, store)}
        }
    };
    workspace_node.set(page_node.query_selector(".book-workspace"));
    if split && let Some(workspace) = page_node.query_selector(".book-workspace") {
        // How much room there is for the columns, the binder included (§6.1).
        let bounds = workspace.bounds_signal();
        __scope.create_effect(move || {
            let width = bounds.get().width.floor();
            if width > 0.0 {
                state.workspace_px.set_if_changed(width);
            }
        });
    }
    page_node
}

/// Whether `(x, y)` in the window is over the text of the pane the author writes in.
fn over_the_text(state: BookState, workspace: Signal<Option<NodeHandle>>, x: f64, y: f64) -> bool {
    let text = format!(".editor-content[data-surface=\"{}\"] [data-pm-editor]", state.focused().id);
    workspace
        .get()
        .and_then(|w| w.query_selector(&text))
        .and_then(|text| text.bounding_rect())
        .is_some_and(|r| {
            let (x, y) = (x as f32, y as f32);
            x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height
        })
}

/// The tools rail (P10c, §4.1): the sidebar's place while the binder is a sheet over the
/// panes, so it has every tool, those of the sheet's own rows and headers too.
fn render_rail(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let binder = tools::tool(__scope, "Binder", TablerIcon::LayoutSidebar, move || store.sidebar_open.update(|o| *o = !*o));
    let layout = tools::tool(__scope, "Layout", TablerIcon::LayoutGrid, move || tools::toggle_presets(state));
    let timeline = tools::tool(__scope, "Timeline", TablerIcon::Timeline, move || tools::timeline(state, store));
    let connections = tools::tool(__scope, "Connections", TablerIcon::Affiliate, move || tools::connections(state, store));
    let typography = tools::tool(__scope, "Typography", TablerIcon::Typography, move || tools::typography(state, store));
    let manuscript = tools::tool(__scope, "New manuscript", TablerIcon::Books, move || manuscripts::open_new(state, store));
    let readers = tools::tool(__scope, "Beta readers", TablerIcon::Users, move || tools::beta_readers(state, store, None));
    let history = tools::tool(__scope, "History", TablerIcon::History, move || tools::history(state, store));
    let preview = tools::tool(__scope, "Preview as reader", TablerIcon::Eye, move || tools::preview(state, store));
    let theme = tools::tool(__scope, "Theme", TablerIcon::Contrast, move || tools::toggle_theme(store));
    let projects = tools::tool(__scope, "All projects", TablerIcon::Home, move || tools::all_projects(state, store));
    let sign_out = tools::tool(__scope, "Sign out", TablerIcon::Logout, move || tools::sign_out(state, store));
    // They write to the project, so a book without a binder has none of them.
    let writes = move || if state.read_only.get() { "display:none;" } else { "" };
    rsx! {
        div { class: "tools-rail", id: "tools-rail",
            {binder}
            {layout}
            div { class: "rail-group", style: {move || writes()},
                {timeline}
                {connections}
                {typography}
                {manuscript}
            }
            {readers}
            {history}
            {preview}
            span { class: "sp" }
            {theme}
            {projects}
            {sign_out}
        }
    }
}

/// Whether a key was pressed in an editor's text.
fn in_prose(event: &web_sys::KeyboardEvent) -> bool {
    event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|el| el.closest(".editor-content").ok().flatten().is_some())
}

/// The page's chrome in the typography of `fs` (the focused pane's manuscript, §5.2).
fn page_font_css(fs: &plotweb_common::FontSettings) -> String {
    let h1 = fs.h1.as_deref().unwrap_or("Macondo Swash Caps");
    let body = fs.body.as_deref().unwrap_or("Playwrite DE Grund");
    format!(
        ".book-workspace {{ --rinch-font-family: '{body}', serif; font-family: '{body}', serif; --pw-text-font: '{body}', serif; }}
         .book-workspace h1, .book-workspace h2,
         .book-workspace h3, .book-workspace h4,
         .book-workspace h5, .book-workspace h6,
         .book-workspace .rinch-title,
         .book-workspace .book-sidebar-title,
         .book-workspace .ws-book-title,
         .book-workspace .brow-wrap.ms .btitle,
         .book-workspace .manuscript-view .mv-stack {{ font-family: '{h1}', cursive; --pw-text-font: '{h1}', cursive; }}
         .book-workspace .editor-topbar .rinch-text,
         .book-workspace .editor-topbar .editor-title-input input {{ font-family: '{h1}', cursive; }}"
    )
}

/// Pane `pane`'s editor in the typography of `fs` (its own manuscript's, §5.2; P10b: each
/// pane's own rules, scoped by its `data-pane`).
///
/// The book's body font sits on the wrapper; the editor's own container inherits it
/// (EDITOR_CSS sets `font-family: inherit` there). Everything below has to out-specify
/// rinch-editor-view's injected defaults, which style `[data-pm-editor]` directly and would
/// otherwise win — hence the wrapper ids, and the pane's attribute before them. That
/// attribute raises these rules above EDITOR_CSS's own centred/right-aligned paragraph
/// rule (`text-indent: 0`), so that rule is repeated here at the same specificity, after.
///
/// Every font given to text is also `--pw-text-font`: what stands in for a text preset's font
/// that is not there (`plotweb_common::text_preset::AROUND_VAR`).
fn pane_font_css(pane: u32, fs: &plotweb_common::FontSettings) -> String {
    let h1 = fs.h1.as_deref().unwrap_or("Macondo Swash Caps");
    let h2 = fs.h2.as_deref().unwrap_or("Macondo Swash Caps");
    let h3 = fs.h3.as_deref().unwrap_or("Macondo Swash Caps");
    let body = fs.body.as_deref().unwrap_or("Playwrite DE Grund");
    let quote = fs.quote.as_deref().unwrap_or("inherit");
    let code = fs.code.as_deref().unwrap_or("monospace");
    let p_spacing = fs.paragraph_spacing.unwrap_or(8.0);
    let p_indent = fs.paragraph_indent.unwrap_or(0.0);
    let h_indent = fs.heading_indent.unwrap_or(0.0);
    let ed = |rest: &str| -> String {
        rest.split(',')
            .map(|sel| {
                let sel = sel.trim();
                format!("[data-pane=\"{pane}\"] #editor-main [data-pm-editor] {sel}, [data-pane=\"{pane}\"] #note-editor-main [data-pm-editor] {sel}")
            })
            .collect::<Vec<_>>()
            .join(",\n")
    };
    format!(
        "[data-pane=\"{pane}\"] .editor-content {{ font-family: '{body}', serif; --pw-text-font: '{body}', serif; }}
         {p} {{ margin: 0 0 {p_spacing}px 0; text-indent: {p_indent}px; }}
         {h1s} {{ font-family: '{h1}', cursive; --pw-text-font: '{h1}', cursive; text-indent: {h_indent}px; }}
         {h2s} {{ font-family: '{h2}', cursive; --pw-text-font: '{h2}', cursive; text-indent: {h_indent}px; }}
         {h3s} {{ font-family: '{h3}', cursive; --pw-text-font: '{h3}', cursive; text-indent: {h_indent}px; }}
         {bq} {{ font-family: '{quote}', serif; --pw-text-font: '{quote}', serif; }}
         {code_sel} {{ font-family: '{code}', monospace; --pw-text-font: '{code}', monospace; }}
         {aligned} {{ text-indent: 0; }}",
        p = ed("p"),
        h1s = ed("h1"),
        h2s = ed("h2"),
        h3s = ed("h3, h4, h5, h6"),
        bq = ed("blockquote"),
        code_sel = ed("code, pre"),
        aligned = ed("p[style*=\"text-align: center\"], p[style*=\"text-align:center\"], p[style*=\"text-align: right\"], p[style*=\"text-align:right\"]"),
    )
}
