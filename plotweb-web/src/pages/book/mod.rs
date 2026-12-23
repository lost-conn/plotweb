use wasm_bindgen::JsCast;
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{
    BetaFeedback, BetaReaderLink, Book, Chapter, CreateBetaLinkRequest,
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
mod columns;
#[cfg(any(target_arch = "wasm32", test))]
mod columns_motion;
mod composing;
mod css;
mod feedback;
mod flush;
mod follow;
mod duplicate;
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
mod scene_card;
mod scene_nav;
pub(crate) mod sigils;
mod spine_layout;
mod stage;
mod stall;
mod state;
mod surface;
mod time_entry;
mod views;
mod ribbon;
mod timeline_layout;
mod timeline_rows;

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
    // The manuscript filter's result, once per write or filter change (P8d).
    ms_filter::install(state, store);
    // Only the fields `book_page`'s own closures (not a pane/modal file) touch directly
    // are destructured here; the rest ride along on `state`, passed whole to the
    // `panes::*::render` / `modals::render` calls at the bottom of this function.
    let BookState {
        editor_writing,
        bid_signal,
        beta_links,
        beta_feedback,
        show_beta_link_modal,
        new_beta_reader_name,
        new_beta_max_chapter,
        editing_beta_link,
        edit_beta_reader_name,
        edit_beta_max_chapter,
        new_beta_pin_version,
        edit_beta_pinned,
        new_beta_username,
        edit_beta_username,
        beta_link_error,
        history,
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

    // The switch. Held in the store so the Typography pane can flip it from a
    // pane that knows nothing about editors.
    __scope.create_effect(move || {
        let enabled = store.spellcheck_enabled.get();
        let handles: Vec<_> = state.all_panes().iter().map(|p| p.handle.get()).collect();
        if let Some((first, rest)) = handles.split_first() {
            crate::spell::plugin::set_enabled(first, enabled);
            rest.iter().for_each(crate::spell::plugin::force_redraw);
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
    // Ctrl+Alt+Shift+Right and Down a split, Ctrl+Alt+W a close, Ctrl+Alt+F follow. On both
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

    // Leaving the book page entirely has to flush for the same reason switching
    // panes does — these three were the only exits that didn't. An edit made in
    // the last ~3s was silently discarded, and the still-armed debounce timer
    // went on to read signals belonging to the disposed page scope. Every pane's
    // (`flush::flush_all`, §7.4), and the layout record with them.
    let leave_page = move || {
        flush::flush_all(state, store);
        panes_store::save_now(state);
    };
    let go_dashboard = move || {
        leave_page();
        router::navigate(Route::Dashboard);
    };

    let logout = move || {
        leave_page();
        crate::logout::sign_out(store);
    };

    let toggle_dark = move || {
        store.dark_mode.update(|d| *d = !*d);
    };

    let toggle_sidebar = move || {
        store.sidebar_open.update(|o| *o = !*o);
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

    // ── Sidebar click handlers ──────────────────────────────────
    // ── The tools: each shows its view in the focused pane (`surface::set_view`, which
    // writes the pane out first, and focuses a pane that shows it already, §8.1) ──
    // With split panes on, each opens by the rules of §3.2 (`stage::open_tool`).
    let open_typography_pane = move || {
        if split {
            stage::open_tool(state, store, BookPane::Typography, stage::How::pressed());
            return;
        }
        // The open manuscript's typography (P9c), shown unless a pane shows it already.
        let root = open_ms::current(state, store);
        let previous = state.typography_of.get();
        state.typography_of.set(root.clone());
        match surface::show(state, store, BookPane::Typography) {
            crate::panes_model::Opened::Placed(_) => panes::typography::show_open_manuscripts(state, store),
            _ => {
                if previous != root {
                    state.typography_of.set(previous);
                }
            }
        }
        store.sidebar_open.set(false);
    };

    let open_beta_pane = move || {
        if split {
            stage::open_tool(state, store, BookPane::BetaReaders, stage::How::pressed());
            return;
        }
        surface::show(state, store, BookPane::BetaReaders);
        store.sidebar_open.set(false);
    };

    let open_history_pane = move || {
        if split {
            stage::open_tool(state, store, BookPane::History, stage::How::pressed());
            return;
        }
        // The open manuscript's versions (P9c), named only when there are several.
        let root = open_ms::current(state, store);
        let previous = state.history_of.get();
        state.history_of.set(root.clone());
        store.sidebar_open.set(false);
        match surface::show(state, store, BookPane::History) {
            crate::panes_model::Opened::Placed(_) => history.reload(&bid_signal.get(), open_ms::param(state, store)),
            _ => {
                if previous != root {
                    state.history_of.set(previous);
                }
            }
        }
    };

    let open_timeline_pane = move || {
        if split {
            stage::open_tool(state, store, BookPane::Timeline, stage::How::pressed());
            return;
        }
        if let crate::panes_model::Opened::Placed(_) = surface::show(state, store, BookPane::Timeline) {
            pane.timeline_back.set(None);
        }
        store.sidebar_open.set(false);
    };

    let preview = move || {
        leave_page();
        // The open manuscript's pages (P9c), named only when there are several.
        router::navigate(Route::ReaderPreview(bid_signal.get(), open_ms::param(state, store)));
    };

    let tools_rail = move |__scope: &mut RenderScope| {
        render_rail(__scope, state, store, move |tool| match tool {
            RailTool::Binder => toggle_sidebar(),
            RailTool::Layout => state.presets_open.update(|open| *open = !*open),
            RailTool::Timeline => open_timeline_pane(),
            RailTool::Typography => open_typography_pane(),
            RailTool::NewManuscript => manuscripts::open_new(state, store),
            RailTool::BetaReaders => open_beta_pane(),
            RailTool::History => open_history_pane(),
            RailTool::Preview => preview(),
            RailTool::Theme => toggle_dark(),
            RailTool::AllProjects => go_dashboard(),
            RailTool::SignOut => logout(),
        })
    };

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
            style { {css::BOOK_WORKSPACE_CSS} }
            style { {css::BINDER_CSS} }
            style { {crate::components::dialog::DIALOG_CSS} }
            style { {crate::components::sheet::SHEET_CSS} }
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
                        // Over a sheet it would go with it: then it is the page's, below.
                        if !split {
                            {binder::render_toast(__scope, state, store)}
                        }
                    }

                    // Tools footer strip — Timeline / Typography / Beta readers /
                    // History / Preview, demoted from equal-weight section headers to a row
                    // of icon buttons: these open roughly once a week, unlike the
                    // manuscript above. Sits above the theme/dashboard/logout row.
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
                                onclick: move || state.presets_open.update(|open| *open = !*open),
                                onkeydown: move |e: &KeyEventData| (e.key == "Enter" || e.is_space()) && { state.presets_open.update(|open| *open = !*open); true },
                                {render_tabler_icon(__scope, TablerIcon::LayoutGrid, TablerIconStyle::Outline)}
                            }
                        }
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
                            onclick: preview,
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

/// What the tools rail holds (P10c, §4.1): the binder's own button, then the tools strip's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailTool {
    Binder,
    Layout,
    Timeline,
    Typography,
    NewManuscript,
    BetaReaders,
    History,
    Preview,
    Theme,
    AllProjects,
    SignOut,
}

/// The tools rail: the sidebar's place while the binder is a sheet over the panes, with the
/// same tools, by the same names.
fn render_rail(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    act: impl Fn(RailTool) + Copy + 'static,
) -> NodeHandle {
    let mut button = |tool: RailTool, tip: &'static str, icon: TablerIcon| {
        rsx! {
            div {
                class: "tool", role: "button", tabindex: "0",
                data-tip: tip, aria-label: tip,
                onclick: move || act(tool),
                onkeydown: move |e: &KeyEventData| (e.key == "Enter" || e.is_space()) && { act(tool); true },
                {render_tabler_icon(__scope, icon, TablerIconStyle::Outline)}
            }
        }
    };
    let binder = button(RailTool::Binder, "Binder", TablerIcon::LayoutSidebar);
    let layout = button(RailTool::Layout, "Layout", TablerIcon::LayoutGrid);
    let timeline = button(RailTool::Timeline, "Timeline", TablerIcon::Timeline);
    let typography = button(RailTool::Typography, "Typography", TablerIcon::Typography);
    let manuscript = button(RailTool::NewManuscript, "New manuscript", TablerIcon::Books);
    let readers = button(RailTool::BetaReaders, "Beta readers", TablerIcon::Users);
    let history = button(RailTool::History, "History", TablerIcon::History);
    let preview = button(RailTool::Preview, "Preview as reader", TablerIcon::Eye);
    let theme = button(RailTool::Theme, "Theme", TablerIcon::Contrast);
    let projects = button(RailTool::AllProjects, "All projects", TablerIcon::Home);
    let sign_out = button(RailTool::SignOut, "Sign out", TablerIcon::Logout);
    // Both write to the project, so a book without a binder has neither.
    let writes = move || if state.read_only.get() { "display:none;" } else { "" };
    let _ = store;
    rsx! {
        div { class: "tools-rail", id: "tools-rail",
            {binder}
            {layout}
            div { class: "rail-group", style: {move || writes()},
                {timeline}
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
        "[data-pane=\"{pane}\"] .editor-content {{ font-family: '{body}', serif; }}
         {p} {{ margin: 0 0 {p_spacing}px 0; text-indent: {p_indent}px; }}
         {h1s} {{ font-family: '{h1}', cursive; text-indent: {h_indent}px; }}
         {h2s} {{ font-family: '{h2}', cursive; text-indent: {h_indent}px; }}
         {h3s} {{ font-family: '{h3}', cursive; text-indent: {h_indent}px; }}
         {bq} {{ font-family: '{quote}', serif; }}
         {code_sel} {{ font-family: '{code}', monospace; }}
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
