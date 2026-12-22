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
//! [`super::binder::open_row`] (or [`super::surface::set_view`]), which flushes the pane
//! first. Returns live on the pane (P10b: per-pane Back). A return
//! is remembered with the scene it belongs to, so a scene opened since by other means
//! (the binder, Find) goes back where it always did.

use std::cell::RefCell;

use rinch::prelude::*;

use crate::binder_model::Opens;
use crate::store::AppStore;

use super::BookPane;
use super::stage::{self, How};
use super::state::BookState;

thread_local! {
    /// The timeline page (`#timeline-pane`), for its scroll place and its ticks.
    static TIMELINE_ROOT: RefCell<Option<NodeHandle>> = const { RefCell::new(None) };
}

/// The timeline page registers itself here once it is built.
pub(super) fn remember_timeline(root: &NodeHandle) {
    TIMELINE_ROOT.with(|r| *r.borrow_mut() = Some(root.clone()));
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

/// How often, and how many times, [`focus_once_drawn`] looks for its target: about 2 s
/// in all, long enough for a page whose content waits on a slow fetch (a note reopened
/// from the server) to draw it.
const FOCUS_EVERY_MS: u32 = 100;
const FOCUS_TRIES: u32 = 20;

/// Give the keyboard to something once laid out: `f` focuses it and says whether it was
/// there. Tried again every [`FOCUS_EVERY_MS`] while it is not (a page still loading or
/// drawing), for about 2 s, and never again once it was. It stops early if the page is no
/// longer live, or if the author has put the keyboard somewhere since (anything but the
/// element that had it when this was asked, or the page itself): a late try must never
/// take the keyboard back from what they pressed.
pub(super) fn focus_once_drawn(state: BookState, f: impl Fn() -> bool + 'static) {
    let held = focused();
    try_focus(state, std::rc::Rc::new(f), held, 0, 0);
}

fn try_focus(state: BookState, f: std::rc::Rc<dyn Fn() -> bool>, held: Option<web_sys::Element>, tried: u32, delay: u32) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(delay, move || {
            if !state.live() || author_moved(held.as_ref()) || f() || tried + 1 >= FOCUS_TRIES {
                return;
            }
            try_focus(state, f.clone(), held.clone(), tried + 1, FOCUS_EVERY_MS);
        })
    });
}

/// The element holding the keyboard, if a browser says (never on the desktop, where the
/// tries are bounded by [`FOCUS_TRIES`] alone).
fn focused() -> Option<web_sys::Element> {
    crate::platform::document().and_then(|d| d.active_element())
}

/// Whether the keyboard has gone somewhere other than `held` (what had it when the focus
/// was asked for) or the page's body (where a browser puts it when that is hidden).
fn author_moved(held: Option<&web_sys::Element>) -> bool {
    let Some(doc) = crate::platform::document() else { return false };
    let Some(now) = doc.active_element() else { return false };
    let on_body = doc.body().is_some_and(|b| {
        let b: &web_sys::Node = b.as_ref();
        b.is_same_node(Some(now.as_ref()))
    });
    let still_held = held.is_some_and(|h| {
        let h: &web_sys::Node = h.as_ref();
        h.is_same_node(Some(now.as_ref()))
    });
    !(on_body || still_held)
}

/// Open scene `id` from the timeline (a tick, or an entry on the phone spine).
pub(super) fn open_from_timeline(state: BookState, store: AppStore, id: &str, how: How) {
    if state.split {
        // Each pane's Back is its own, and keeps the scroll place (`stage::back`).
        super::binder::open_row(state, store, id, Opens::Chapter, how);
        return;
    }
    let pane = state.here();
    pane.timeline_scroll.set(timeline_place());
    pane.timeline_back.set(None);
    super::binder::open_row(state, store, id, Opens::Chapter, how);
    pane.scene_return.set(Some((id.to_string(), BookPane::Timeline)));
}

/// Open scene `scene` from note `note`'s rail.
pub(super) fn open_from_note(state: BookState, store: AppStore, scene: &str, note: &str) {
    super::panes::note_editor::close_sigil_menu(state);
    super::binder::open_row(state, store, scene, Opens::Chapter, How::pressed_beside());
    if state.split {
        return;
    }
    state.here().scene_return.set(Some((scene.to_string(), BookPane::NoteEditor(note.to_string()))));
}

/// The chapter editor's back arrow, for a scene opened from the timeline or a note:
/// `true` if it went back there (else the arrow does what it always did).
pub(super) fn back_from_scene(state: BookState, store: AppStore) -> bool {
    let pane = state.here();
    let Some((scene, to)) = pane.scene_return.get() else { return false };
    pane.scene_return.set(None);
    let showing = pane.scene().as_deref() == Some(scene.as_str());
    if !showing {
        return false;
    }
    match to {
        BookPane::Timeline => {
            super::surface::set_view(state, store, pane, BookPane::Timeline);
            store.sidebar_open.set(false);
            let place = pane.timeline_scroll.get();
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
            let shown = BookPane::NoteEditor(note.clone());
            super::panes::note_editor::open_note_by_id(state, store, note);
            focus_once_drawn(state, move || {
                // The note's pane shows only once its fetch lands; until then the rail
                // found is the one last drawn, hidden, where focusing does nothing.
                if pane.view.get() != shown {
                    return false;
                }
                let entry = format!(".note-scene[data-id=\"{scene}\"]");
                pane.find(&entry).map(|el| el.focus()).is_some()
            });
        }
        other => {
            super::surface::show_in(state, store, pane, other);
        }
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
    let from = state.here();
    // Beside the scene, with panes (§3.2); a timeline on screen already is brought to the
    // tick (§8).
    if let Some(pane) = stage::place(state, store, &crate::panes_model::View::Timeline, How::pressed_beside()) {
        // `set_view` writes the scene out first.
        let opened = super::surface::set_view(state, store, pane, BookPane::Timeline);
        if opened == crate::panes_model::Opened::Refused {
            return;
        }
        pane.scene_return.set(None);
        pane.timeline_back.set((pane.id == from.id).then(|| (scene.to_string(), editor_top)));
    }
    store.sidebar_open.set(false);
    reveal(state, store, scene);
    let scene_id = scene.to_string();
    focus_once_drawn(state, move || focus_tick(&scene_id));
}

/// Whether scene `scene` has a tick on the timeline as it is drawn now: an excluded or cut
/// scene's is there only with "excluded & cut" on. Reactive.
pub(super) fn tick_shown(state: BookState, store: AppStore, scene: &str) -> bool {
    tick_place(state, store, scene)
        .is_some_and(|p| p == crate::scenes_model::Place::Included || state.timeline_unread.get())
}

/// Bring the timeline to scene `scene`'s tick, as the author asked: an excluded or cut
/// scene's shows only with "excluded & cut" on, so that is turned on. The keyboard stays
/// where it is.
fn reveal(state: BookState, store: AppStore, scene: &str) {
    if tick_place(state, store, scene).is_some_and(|p| p != crate::scenes_model::Place::Included) {
        state.timeline_unread.set(true);
    }
    scroll_to_tick(state, scene);
}

/// Scroll the timeline to scene `scene`'s tick, if it has one there.
pub(super) fn scroll_to_tick(state: BookState, scene: &str) {
    let desk = format!(".tl-hit-scene[data-id=\"{scene}\"]");
    let phone = format!(".spine-scene[data-id=\"{scene}\"]");
    twice(state, move || {
        for selector in [&desk, &phone] {
            if let Some(el) = timeline_node(selector) {
                el.scroll_into_view();
            }
        }
    });
}

/// Give the keyboard to scene `id` on the timeline: its tick, or its entry on the phone
/// spine. Both are tried, the spine first: the one the screen hides takes no focus in a
/// browser, and the native shell (which always shows the drawing) ends on the tick.
/// `true` if either was there.
fn focus_tick(id: &str) -> bool {
    let mut found = false;
    let mut on_drawing = false;
    for selector in [format!(".spine-scene[data-id=\"{id}\"]"), format!(".tl-hit-scene[data-id=\"{id}\"]")] {
        if let Some(el) = timeline_node(&selector) {
            el.focus();
            found = true;
            on_drawing = selector.starts_with(".tl-hit");
        }
    }
    // A scene behind a "+N" on the drawing (P8d): the "+N" that lists it (the spine,
    // which has no cap, still has its entry: the one the screen hides takes no focus).
    if !on_drawing && let Some(el) = timeline_node(&format!(".tl-hit-more[data-ids~=\"{id}\"]")) {
        el.focus();
        found = true;
    }
    found
}

/// Put the keyboard on the timeline's first element matching `selector`; whether there
/// was one.
pub(super) fn focus_in_timeline(selector: &str) -> bool {
    timeline_node(selector).map(|el| el.focus()).is_some()
}

/// The timeline's "Back to …": the scene it was opened from, at its scroll place, with
/// the keyboard on its *When* chip.
pub(super) fn back_to_scene(state: BookState, store: AppStore) {
    let pane = state.here();
    let Some((scene, top)) = pane.timeline_back.get() else { return };
    pane.timeline_back.set(None);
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
    let (scene, _) = state.here().timeline_back.get()?;
    store.binder.with(|b| {
        b.as_ref()
            .and_then(|v| v.scenes.iter().find(|s| s.id == scene).map(|s| s.shown_title()))
    })
}
