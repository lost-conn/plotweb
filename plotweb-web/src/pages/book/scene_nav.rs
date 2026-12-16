//! Opening a scene from where it shows outside its editor, and Back (phase P, P8c;
//! `docs/phase-p8-scene-card.md` §3.2, §4.2, decision 8: follow mode is P10).
//!
//! * A tick on the timeline (or a scene on the phone spine) opens the scene in the
//!   chapter editor, as a binder click does; the editor's back arrow returns to the
//!   timeline at the place it was left.
//! * An entry of a note's "Appears in" or "Scenes during this event" opens the scene;
//!   Back returns to the note.
//! * A scene's *When* chip opens the timeline at that scene's tick; the timeline's
//!   "Back to …" returns to the scene at the scroll place it was left at.
//!
//! Each opening is an exit from what was being edited: it goes through
//! [`super::binder::open_row`] (or [`super::flush::flush_pending_edits`]) first. A return
//! is remembered with the scene it belongs to, so a scene opened since by other means
//! (the binder, Find) goes back where it always did.

use std::cell::RefCell;

use rinch::prelude::*;

use crate::binder_model::Opens;
use crate::store::AppStore;

use super::BookPane;
use super::state::BookState;

thread_local! {
    /// The timeline page (`#timeline-pane`), for its scroll place and its ticks.
    static TIMELINE_ROOT: RefCell<Option<NodeHandle>> = const { RefCell::new(None) };
    /// The note editor's rail, for its scene entries.
    static NOTE_RAIL: RefCell<Option<NodeHandle>> = const { RefCell::new(None) };
}

/// The timeline page registers itself here once it is built.
pub(super) fn remember_timeline(root: &NodeHandle) {
    TIMELINE_ROOT.with(|r| *r.borrow_mut() = Some(root.clone()));
}

/// The note editor's rail registers itself here once it is built.
pub(super) fn remember_note_rail(root: &NodeHandle) {
    NOTE_RAIL.with(|r| *r.borrow_mut() = Some(root.clone()));
}

fn timeline_node(selector: &str) -> Option<NodeHandle> {
    TIMELINE_ROOT.with(|r| r.borrow().as_ref().and_then(|root| root.query_selector(selector)))
}

/// The timeline's place: the page's scroll, and the drawing's sideways scroll.
fn timeline_place() -> Option<(f64, f64)> {
    let page = TIMELINE_ROOT.with(|r| r.borrow().clone())?;
    let across = timeline_node(".tl-scroll").map_or(0.0, |s| s.scroll_left());
    Some((page.scroll_top(), across))
}

/// Run `f` once laid out, and again once a page switch has surely landed, while the
/// book page is still the one open.
fn twice(state: BookState, f: impl Fn() + Clone + 'static) {
    for delay in [0, 250] {
        let f = f.clone();
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(delay, move || {
                if state.live() {
                    f();
                }
            })
        });
    }
}

/// Give the keyboard to something once laid out: `f` focuses it and says whether it was
/// there. Tried a moment later only if it was not (a reopened page still drawing), never
/// again once it was: a late second try would take the keyboard back from whatever the
/// author has pressed since.
pub(super) fn focus_once_drawn(state: BookState, f: impl Fn() -> bool + 'static) {
    let f = std::rc::Rc::new(f);
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if !state.live() || f() {
                return;
            }
            let f = f.clone();
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(250, move || {
                    if state.live() {
                        f();
                    }
                })
            });
        })
    });
}

/// Open scene `id` from the timeline (a tick, or an entry on the phone spine).
pub(super) fn open_from_timeline(state: BookState, store: AppStore, id: &str) {
    state.timeline_scroll.set(timeline_place());
    state.timeline_back.set(None);
    super::binder::open_row(state, store, id, Opens::Chapter);
    state.scene_return.set(Some((id.to_string(), BookPane::Timeline)));
}

/// Open scene `scene` from note `note`'s rail.
pub(super) fn open_from_note(state: BookState, store: AppStore, scene: &str, note: &str) {
    super::panes::note_editor::close_sigil_menu(state);
    super::binder::open_row(state, store, scene, Opens::Chapter);
    state.scene_return.set(Some((scene.to_string(), BookPane::NoteEditor(note.to_string()))));
}

/// The chapter editor's back arrow, for a scene opened from the timeline or a note:
/// `true` if it went back there (else the arrow does what it always did).
pub(super) fn back_from_scene(state: BookState, store: AppStore) -> bool {
    let Some((scene, to)) = state.scene_return.get() else { return false };
    state.scene_return.set(None);
    let showing = matches!(state.active_pane.get(), BookPane::Editor(id) if id == scene);
    if !showing {
        return false;
    }
    match to {
        BookPane::Timeline => {
            state.active_pane.set(BookPane::Timeline);
            store.sidebar_open.set(false);
            let place = state.timeline_scroll.get();
            twice(state, move || {
                if let Some((top, across)) = place {
                    if let Some(page) = TIMELINE_ROOT.with(|r| r.borrow().clone()) {
                        page.set_scroll_top(top);
                    }
                    if let Some(s) = timeline_node(".tl-scroll") {
                        s.set_scroll_left(across);
                    }
                }
            });
            focus_once_drawn(state, move || focus_tick(&scene));
        }
        BookPane::NoteEditor(note) => {
            super::panes::note_editor::open_note_by_id(state, store, note);
            focus_once_drawn(state, move || {
                let entry = format!(".note-scene[data-id=\"{scene}\"]");
                let el = NOTE_RAIL.with(|r| r.borrow().as_ref().and_then(|root| root.query_selector(&entry)));
                el.map(|el| el.focus()).is_some()
            });
        }
        other => state.active_pane.set(other),
    }
    true
}

/// Whether scene `id` has a tick on the timeline (with "excluded & cut" on), and where
/// it is ([`super::timeline_layout::tick_place`]).
pub(super) fn tick_place(state: BookState, store: AppStore, id: &str) -> Option<crate::scenes_model::Place> {
    let bid = state.bid_signal.get();
    let notes = store.notes.get();
    let calendar = super::panes::calendar::book_calendar(store);
    let rule = super::panes::timeline::book_span_rule(store);
    store.binder.with(|b| {
        let v = b.as_ref().filter(|v| v.book_id == bid)?;
        super::timeline_layout::tick_place(id, &notes, &v.scenes, &calendar, rule)
    })
}

/// A scene's *When* chip: the timeline, scrolled to that scene's tick, which has the
/// keyboard. Its "Back to …" returns to the scene. An excluded or cut scene's tick shows
/// only with "excluded & cut" on, so the chip turns it on.
pub(super) fn open_timeline_at(state: BookState, store: AppStore, scene: &str, editor_top: f64) {
    super::flush::flush_pending_edits(state, store);
    if tick_place(state, store, scene).is_some_and(|p| p != crate::scenes_model::Place::Included) {
        state.timeline_unread.set(true);
    }
    state.scene_return.set(None);
    state.timeline_back.set(Some((scene.to_string(), editor_top)));
    state.active_pane.set(BookPane::Timeline);
    store.sidebar_open.set(false);
    let desk = format!(".tl-hit-scene[data-id=\"{scene}\"]");
    let scene_id = scene.to_string();
    let phone = format!(".spine-scene[data-id=\"{scene}\"]");
    twice(state, move || {
        for selector in [&desk, &phone] {
            if let Some(el) = timeline_node(selector) {
                el.scroll_into_view();
            }
        }
    });
    focus_once_drawn(state, move || focus_tick(&scene_id));
}

/// Give the keyboard to scene `id` on the timeline: its tick, or its entry on the phone
/// spine. Both are tried, the spine first: the one the screen hides takes no focus in a
/// browser, and the native shell (which always shows the drawing) ends on the tick.
/// `true` if either was there.
fn focus_tick(id: &str) -> bool {
    let mut found = false;
    for selector in [format!(".spine-scene[data-id=\"{id}\"]"), format!(".tl-hit-scene[data-id=\"{id}\"]")] {
        if let Some(el) = timeline_node(&selector) {
            el.focus();
            found = true;
        }
    }
    found
}

/// The timeline's "Back to …": the scene it was opened from, at its scroll place, with
/// the keyboard on its *When* chip.
pub(super) fn back_to_scene(state: BookState, store: AppStore) {
    let Some((scene, top)) = state.timeline_back.get() else { return };
    state.timeline_back.set(None);
    super::scene_card::return_to_scene(state, store, &scene, top);
    super::scene_card::focus_when(state);
}

/// The scenes a time may be placed against besides `notes`
/// ([`super::timeline_layout::scene_targets`]), for the note time field and the card.
pub(super) fn scene_targets(state: BookState, store: AppStore, notes: &[plotweb_common::Note]) -> Vec<plotweb_common::Note> {
    let bid = state.bid_signal.get();
    store.binder.with(|b| match b.as_ref().filter(|v| v.book_id == bid) {
        Some(v) if !v.scenes.is_empty() => super::timeline_layout::scene_targets(notes, &v.scenes),
        _ => Vec::new(),
    })
}

/// The title of the scene the timeline's "Back to …" returns to.
pub(super) fn back_title(state: BookState, store: AppStore) -> Option<String> {
    let (scene, _) = state.timeline_back.get()?;
    store.binder.with(|b| {
        b.as_ref()
            .and_then(|v| v.scenes.iter().find(|s| s.id == scene).map(|s| s.shown_title()))
    })
}
