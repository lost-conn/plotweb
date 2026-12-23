//! What the book page gives each pane's views to act with: the saves, the Back arrows, the
//! feedback and beta reader actions. They were closures of `book_page`; a pane is drawn in
//! two places since P10c (the page's one pane, and the stage), so they are here once.
//!
//! Each function takes the page's state and the pane it is for, and speaks for that pane
//! ([`BookState::at`]).

use rinch::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

use plotweb_common::{BetaFeedback, CreateBetaReplyRequest, UpdateBetaLinkRequest};

use crate::api;
use crate::store::AppStore;

use super::BookPane;
use super::state::{BookState, PaneState};
use super::{flush, panes, scene_card, scene_nav, surface};

/// Whether "Saved" must say "on this device": the book does not sync here, or is held for
/// an upgrade (the server answered 426), so the edit is in this device's store and goes no
/// further. "Saved" meaning two different things depending on a flag the author cannot see
/// is how a lost session looks like a finished one.
pub(super) fn saved_here_only(store: AppStore) -> bool {
    store.current_book.get().is_some_and(|b| {
        (b.cutover && !crate::sync::enabled_for_book(&b.id)) || store.sync_holds.get().iter().any(|h| h.book_id == b.id)
    })
}

/// The chapter editor, in `pane`.
pub(super) fn scene(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, book_id: String) -> NodeHandle {
    let state = state.at(pane);
    // From the "Notes here" strip to the note that named the scene.
    let open_note = move |note_id: String| {
        pane.note_return.set(BookPane::Chapters);
        panes::note_editor::open_note_by_id(state, store, note_id);
    };
    let back = move || {
        if state.split {
            super::stage::back(state, store, pane);
            return;
        }
        flush::flush_surface(state, store, pane);
        // A scene opened from the timeline or a note's rail goes back there (P8c).
        if !scene_nav::back_from_scene(state, store) {
            surface::set_view(state, store, pane, BookPane::Chapters);
        }
    };
    panes::editor::render(
        __scope,
        state,
        store,
        pane,
        open_note,
        book_id,
        move || saved_here_only(store),
        back,
        move |new_title: String| surface::title_typed(state, store, pane, new_title),
        move || surface::schedule_scene_save(state, store, pane),
        move |id: String| move || author_reply(state, &id),
        move |id: String| move || resolve_feedback(state, &id),
        move |id: String| move || delete_feedback(state, &id),
    )
}

/// The note editor, in `pane`.
pub(super) fn note(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, book_id: String) -> NodeHandle {
    let state = state.at(pane);
    let back = move || {
        if state.split {
            super::stage::back(state, store, pane);
            return;
        }
        // The back arrow was already the one exit that saved — it is now the same
        // flush every other exit runs, rather than its own private copy of the logic.
        panes::note_editor::close_sigil_menu(state);
        flush::flush_surface(state, store, pane);
        // Back to where the note was opened from; a scene a card chip left, at the
        // scroll place it was left at (P8b).
        scene_card::go_back(state, store);
    };
    panes::note_editor::render(
        __scope,
        state,
        store,
        pane,
        book_id,
        move || saved_here_only(store),
        back,
        move || surface::schedule_note_save(state, store, pane),
    )
}

/// The beta readers, in `pane`.
pub(super) fn beta_readers(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let state = state.at(pane);
    panes::beta_readers::render(
        __scope,
        state,
        store,
        pane,
        move |token: String| move || copy_beta_link(&token),
        move |id: String, active: bool| move || toggle_beta_link_active(state, &id, active),
        move |id: String| move || delete_beta_link(state, &id),
        move |id: String| move || author_reply(state, &id),
        move |id: String| move || resolve_feedback(state, &id),
        move |id: String| move || delete_feedback(state, &id),
        move |chapter: String, text: String, context: String| {
            move || navigate_to_feedback(state, store, &chapter, &text, &context)
        },
    )
}

/// Navigate to a feedback item: switch to the chapter editor, open the feedback sidebar,
/// and scroll to the quoted text after content loads.
fn navigate_to_feedback(state: BookState, store: AppStore, chapter_id: &str, selected_text: &str, context_block: &str) {
    let quote = (selected_text.to_string(), context_block.to_string());
    let here = state.here();
    // Already viewing this chapter: just scroll. (One pane; beside others it is found below.)
    if here.scene().as_deref() == Some(chapter_id) {
        panes::editor::scroll_to_text_in_editor(here, selected_text, context_block);
        state.show_feedback_sidebar.set(true);
        return;
    }
    // Otherwise switch chapter and scroll after load — an exit from whatever was open
    // before, a note included: the opener flushes the pane first (and a chapter another
    // pane shows is focused and scrolled there, §8.1).
    let view = crate::panes_model::View::Node(chapter_id.to_string());
    let shown = state.layout.with(|l| l.find(&view)).and_then(|id| state.pane(id));
    let opened_in = super::stage::place(state, store, &view, super::stage::How::pressed_beside());
    let Some(pane) = shown.or(opened_in) else { return };
    state.pending_feedback_scroll.set(Some(quote));
    pane.tools.show_feedback_sidebar.set(true);
    panes::chapters::do_switch_chapter_inner(state, store, pane, chapter_id, Some(state.pending_feedback_scroll));
}

fn delete_beta_link(state: BookState, link_id: &str) {
    let lid = link_id.to_string();
    state.beta_list_error.set(None);
    api::delete_req::<serde_json::Value>(
        &format!("/api/books/{}/beta-links/{}", state.bid_signal.get(), lid),
        move |result| {
            if !state.live() {
                return;
            }
            match result {
                Ok(_) => state.beta_links.update(|l| l.retain(|x| x.id != lid)),
                Err(e) => state.beta_list_error.set(Some(format!("{}", e))),
            }
        },
    );
}

fn toggle_beta_link_active(state: BookState, link_id: &str, currently_active: bool) {
    let lid = link_id.to_string();
    let req = UpdateBetaLinkRequest {
        reader_name: None,
        max_chapter_index: None,
        active: Some(!currently_active),
        pinned_commit: None,
        username: None,
    };
    state.beta_list_error.set(None);
    api::put::<_, serde_json::Value>(
        &format!("/api/books/{}/beta-links/{}", state.bid_signal.get(), lid),
        &req,
        move |result| {
            if !state.live() {
                return;
            }
            match result {
                Ok(_) => state.beta_links.update(|l| {
                    if let Some(link) = l.iter_mut().find(|x| x.id == lid) {
                        link.active = !currently_active;
                    }
                }),
                Err(e) => state.beta_list_error.set(Some(format!("{}", e))),
            }
        },
    );
}

fn resolve_feedback(state: BookState, feedback_id: &str) {
    let fid = feedback_id.to_string();
    api::put::<_, serde_json::Value>(
        &format!("/api/books/{}/feedback/{}/resolve", state.bid_signal.get(), fid),
        &serde_json::json!({}),
        move |result| {
            if state.live() && result.is_ok() {
                state.beta_feedback.update(|fb| {
                    if let Some(f) = fb.iter_mut().find(|x| x.id == fid) {
                        f.resolved = !f.resolved;
                    }
                });
            }
        },
    );
}

fn delete_feedback(state: BookState, feedback_id: &str) {
    let fid = feedback_id.to_string();
    api::delete_req::<serde_json::Value>(
        &format!("/api/books/{}/feedback/{}", state.bid_signal.get(), fid),
        move |result| {
            if state.live() && result.is_ok() {
                state.beta_feedback.update(|fb| fb.retain(|x| x.id != fid));
            }
        },
    );
}

fn author_reply(state: BookState, feedback_id: &str) {
    let content = state.reply_drafts.get().get(feedback_id).cloned().unwrap_or_default();
    if content.trim().is_empty() {
        return;
    }
    state.reply_drafts.update(|m| {
        m.remove(feedback_id);
    });
    let bid = state.bid_signal.get();
    let refresh = format!("/api/books/{bid}/feedback");
    api::post::<_, serde_json::Value>(
        &format!("/api/books/{bid}/feedback/{feedback_id}/replies"),
        &CreateBetaReplyRequest { content },
        move |result| {
            if !state.live() || result.is_err() {
                return;
            }
            api::get::<Vec<BetaFeedback>>(&refresh, move |fb_result| {
                if state.live()
                    && let Ok(fb) = fb_result
                {
                    state.beta_feedback.set(fb);
                }
            });
        },
    );
}

fn copy_beta_link(token: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = token;
    #[cfg(target_arch = "wasm32")]
    {
        let Some(window) = crate::platform::window() else { return };
        let origin = window.location().origin().unwrap_or_default();
        if let Ok(clipboard) = js_sys::Reflect::get(&window.navigator(), &"clipboard".into()) {
            let clipboard: web_sys::Clipboard = clipboard.unchecked_into();
            let _ = clipboard.write_text(&format!("{origin}/read/{token}"));
        }
    }
}
