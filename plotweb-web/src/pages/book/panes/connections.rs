//! The Connections view (`design/08-graph-mockup.html`): one note in the middle with what
//! it is joined to round it, the project's loose ends, and the whole project as a map.
//!
//! Who is joined to whom is [`super::super::connections`], where things go is
//! [`super::super::connections_layout`], both host-tested; nothing here decides either.
//! What this module owns is the wiring:
//!
//! * **Its state** ([`ConnectionsView`]) is the page's, as the timeline's is: a view is never
//!   shown twice. Nothing of it is written to the project. The note in the middle is kept on
//!   this device per project ([`remember`]); opened by its button the page starts at the
//!   note last open ([`start`]), returned to by Back it is as it was left.
//! * **Moving**: a press on a name shows what joins it to the middle one, a second press
//!   puts it there; Back returns.
//! * **Opening** a note or a scene is the timeline's: an exit through
//!   [`super::notes::open_note_row`] and [`super::super::binder::open_row`], beside this
//!   where there are panes, with Back returning here ([`leaving`]).
//! * **Creating** the note for a name that has none is its only write, by the binder's own
//!   operation; the project resolves the name in the same change.
//!
//! One element per row and per dot, keyed by what it is, each reading its place by key, so
//! a press moves elements and the keyboard stays on what had it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use plotweb_common::tree::NOTES_ROOT;
use plotweb_crdt::project::binder::NewNode;
use rinch::prelude::*;

use crate::binder_model::Opens;
use crate::panes_model::View;
use crate::scenes_model::Place;
use crate::store::AppStore;

use super::super::connections::{self as cn, Ask, Kind, LooseEnds, Shared, Stroke, Web};
use super::super::connections_layout::{self as cl, Fan, Form, Item, Lit, Map, Step};
use super::super::notes_filter;
use super::super::stage::{self, How};
use super::super::state::{BookState, PaneState};
use super::super::{BookPane, binder, kept_here, scene_nav, timeline_layout};

// ── Its state ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pages::book) enum Mode {
    #[default]
    One,
    Loose,
    Map,
}

/// What Connections remembers while the project is open. Notes are named by
/// [`cn::Dot::key`]: they are found again whatever has changed since.
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct ConnectionsView {
    mode: Signal<Mode>,
    center: Signal<Option<String>>,
    selected: Signal<Option<String>>,
    /// Who was in the middle before, and what was selected round them.
    trail: Signal<Vec<(String, Option<String>)>>,
    whole: Signal<BTreeSet<Kind>>,
    unfolded: Signal<BTreeSet<String>>,
    /// The row (or, on the map, the dot) the keyboard is on or returns to.
    cursor: Signal<Option<String>>,
    /// The map's selected dot, and the one pointed at.
    spot: Signal<Option<String>>,
    hover: Signal<Option<String>>,
    /// Long lists of what two notes share shown whole.
    long: Signal<bool>,
    typed: Signal<String>,
    results: Signal<bool>,
    menu: Signal<bool>,
    width: Signal<f32>,
    /// Something was opened from here: where the page was, and what was pressed.
    left: Signal<Option<((f64, f64), String)>>,
    /// Counts what this page gave the keyboard to: only the last still tries.
    asked: Signal<u32>,
}

impl ConnectionsView {
    pub(in crate::pages::book) fn new() -> Self {
        ConnectionsView {
            mode: Signal::new(Mode::One),
            center: Signal::new(None),
            selected: Signal::new(None),
            trail: Signal::new(Vec::new()),
            whole: Signal::new(BTreeSet::new()),
            unfolded: Signal::new(BTreeSet::new()),
            cursor: Signal::new(None),
            spot: Signal::new(None),
            hover: Signal::new(None),
            long: Signal::new(false),
            typed: Signal::new(String::new()),
            results: Signal::new(false),
            menu: Signal::new(false),
            width: Signal::new(0.0),
            left: Signal::new(None),
            asked: Signal::new(0),
        }
    }
}

const TRAIL: usize = 50;

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    center: String,
}

fn kept_key(book: &str) -> String {
    format!("plotweb_connections/{book}")
}

/// Take up the middle note this device kept, as the page opens.
pub(in crate::pages::book) fn restore(state: BookState) {
    kept_here::find(kept_key(&state.bid_signal.get()), move |text| {
        let Ok(kept) = serde_json::from_str::<Kept>(&text) else { return };
        if state.live() && state.connections.center.with(|c| c.is_none()) {
            state.connections.center.set(Some(kept.center));
        }
    });
}

fn remember(state: BookState) {
    if let Some(center) = state.connections.center.get()
        && let Ok(text) = serde_json::to_string(&Kept { center })
    {
        kept_here::keep(kept_key(&state.bid_signal.get()), text);
    }
}

/// The page is about to open from its button: one note, the one last open.
pub(in crate::pages::book) fn start(state: BookState, store: AppStore) {
    let view = state.connections;
    let bid = state.bid_signal.get();
    let is_note = |id: &String| {
        store.binder.with(|b| {
            let b = b.as_ref().filter(|v| v.book_id == bid);
            let scene = b.is_some_and(|v| v.scenes.iter().any(|s| s.id == *id));
            let local = b.is_some_and(|v| v.local_notes.iter().any(|n| n.id == *id));
            !scene && (local || store.notes.with(|n| n.iter().any(|n| n.id == *id)))
        })
    };
    let shown = match state.here().view.get() {
        BookPane::NoteEditor(id) => Some(id),
        _ => None,
    };
    let last = shown.or_else(|| state.notes_selected.get()).filter(is_note);
    rinch_core::batch(|| {
        if last.is_some() {
            view.center.set(last);
        }
        view.mode.set(Mode::One);
        view.selected.set(None);
        view.trail.set(Vec::new());
        view.whole.set(BTreeSet::new());
        view.unfolded.set(BTreeSet::new());
        view.cursor.set(None);
        view.spot.set(None);
        view.hover.set(None);
        view.long.set(false);
        view.typed.set(String::new());
        view.results.set(false);
        view.menu.set(false);
        view.left.set(None);
    });
    remember(state);
}

// ── What is drawn ────────────────────────────────────────────────────────────

/// A project's dots, and where the map has them: once per change of the project.
#[derive(Clone, Default, PartialEq)]
struct Project {
    web: Web,
    kept: Vec<bool>,
}

#[derive(Clone, Default, PartialEq)]
struct Drawn {
    fan: Fan,
    groups: Vec<cn::Group>,
    center: Option<usize>,
    selected: Option<usize>,
}

#[derive(Clone, Default, PartialEq)]
struct Mapped {
    map: Map,
    by_dot: HashMap<usize, usize>,
}

#[derive(Clone, Copy)]
struct Data {
    project: Memo<Rc<Project>>,
    drawn: Memo<Rc<Drawn>>,
    loose: Memo<Rc<LooseEnds>>,
    map: Memo<Rc<Mapped>>,
    lit: Memo<Rc<Lit>>,
}

/// Read what a memo holds in place, as a signal's `with`.
trait With<T> {
    fn with<R>(self, f: impl FnOnce(&T) -> R) -> R;
}

impl<T: Clone + PartialEq + 'static> With<T> for Memo<T> {
    fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.get())
    }
}

fn on_screen(state: BookState) -> bool {
    state.all_panes().iter().any(|p| matches!(p.view.get(), BookPane::Connections))
}

/// Read once per change of the notes or the structure, and only while a pane shows this:
/// typing in a scene works nothing out here.
fn install(state: BookState, store: AppStore) -> Data {
    fn kept<T: Clone + PartialEq + Default + 'static>(on: impl Fn() -> bool + 'static, f: impl Fn() -> T + 'static) -> Memo<Rc<T>> {
        let last: RefCell<Rc<T>> = RefCell::default();
        Memo::new(move || {
            if on() {
                let next = Rc::new(f());
                *last.borrow_mut() = next;
            }
            last.borrow().clone()
        })
    }
    let view = state.connections;
    let shown = move || on_screen(state);
    let web: Memo<Rc<Web>> = kept(shown, move || {
        let calendar = super::calendar::book_calendar(store);
        let rule = super::timeline::book_span_rule(store);
        let bid = state.bid_signal.get();
        store.notes.with(|all| {
            store.binder.with(|b| {
                let b = b.as_ref().filter(|v| v.book_id == bid);
                let scenes = b.map_or(&[][..], |v| &v.scenes[..]);
                let local = b.map_or(&[][..], |v| &v.local_notes[..]);
                let notes = timeline_layout::notes_only(all, scenes);
                let order: HashMap<String, usize> =
                    b.map_or(&[][..], |v| &v.open_rows[..]).iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
                let none = HashMap::new();
                let ribbon = timeline_layout::ribbon_of(&notes, &calendar, rule);
                let starts = ribbon.drawn.iter().map(|(id, d)| (id.clone(), d.start)).collect();
                let when = notes
                    .iter()
                    .chain(local)
                    .filter(|n| n.is_event())
                    .filter_map(|n| Some((n.id.clone(), notes_filter::span_label(n, &notes, &calendar)?)))
                    .collect();
                cn::web(&cn::Input {
                    notes: &notes,
                    local,
                    order: &order,
                    ages: b.map_or(&none, |v| &v.ages),
                    scenes,
                    manuscripts: b.map_or(&[][..], |v| &v.manuscript_titles[..]),
                    starts: &starts,
                    when: &when,
                })
            })
        })
    });
    let project = kept(shown, move || {
        let web = web.get();
        Project { kept: web.kept(&state.notes_filter.get()), web: (*web).clone() }
    });
    let drawn = kept(shown, move || {
        let project = project.get();
        let web = &project.web;
        let center = view.center.with(|c| c.as_deref().and_then(|c| web.find(c))).or_else(|| web.busiest());
        let Some(center) = center else { return Drawn::default() };
        let key = |k: &Option<String>| k.as_deref().and_then(|k| web.find(k));
        let ask = Ask {
            center,
            selected: view.selected.with(key),
            whole: view.whole.get(),
            unfolded: view.unfolded.with(|u| u.iter().filter_map(|k| web.find(k)).collect()),
        };
        let groups = cn::around(web, &project.kept, &ask);
        let fan = cl::fan(web, &groups, pane_width(state));
        let selected = groups.iter().flat_map(|g| &g.entries).find(|e| e.selected).map(|e| e.dot);
        Drawn { fan, groups, center: Some(center), selected }
    });
    let loose = kept(shown, move || {
        let project = project.get();
        project.web.loose_ends(&project.kept)
    });
    let mapping = move || shown() && view.mode.get() == Mode::Map;
    let places = kept(mapping, move || cl::places(&project.get().web));
    let map = kept(mapping, move || {
        let project = project.get();
        let places = places.get();
        // The project moved on a moment before its places.
        if places.len() != project.web.dots.len() {
            return Mapped::default();
        }
        let map = cl::map(&project.web, &places, &project.kept);
        let by_dot = map.spots.iter().enumerate().map(|(i, s)| (s.dot, i)).collect();
        Mapped { map, by_dot }
    });
    let lit = kept(mapping, move || {
        let project = project.get();
        let at = view.hover.get().or_else(|| view.spot.get());
        match at.as_deref().and_then(|k| project.web.find(k)) {
            Some(dot) => cl::lit(&project.web, &map.get().map, dot),
            None => Lit::default(),
        }
    });
    Data { project, drawn, loose, map, lit }
}

fn pane_width(state: BookState) -> f32 {
    match state.connections.width.get() {
        // Before the first measure: any sensible width, drawn for one frame.
        w if w <= 0.0 => 1000.0,
        w => w,
    }
}

/// The view shown: the map only where it is offered.
fn mode(state: BookState) -> Mode {
    match state.connections.mode.get() {
        Mode::Map if cl::form(pane_width(state)) == Form::List => Mode::One,
        mode => mode,
    }
}

// ── Moving ───────────────────────────────────────────────────────────────────

/// The element of `pane` that scrolls, and the keyboard's way to something in it.
fn scroller(pane: PaneState) -> Option<NodeHandle> {
    pane.find("#connections-pane .cn-scroll")
}

fn focus(state: BookState, pane: PaneState, selector: String) {
    let asked = state.connections.asked;
    let mine = rinch_core::untracked(|| asked.get()) + 1;
    asked.set(mine);
    scene_nav::focus_once_drawn(state, move || {
        // Something else was given the keyboard since.
        if rinch_core::untracked(|| asked.get()) != mine {
            return true;
        }
        let found = pane.find(&format!("#connections-pane {selector}")).map(|el| el.focus()).is_some();
        // In a browser it is looked at once more: a button drawn again a moment later (a new
        // note arrives in two steps) drops the keyboard, and one that kept it ends the tries.
        found && !cfg!(target_arch = "wasm32")
    });
}

fn at_key(key: &str) -> String {
    format!("[data-key=\"{key}\"]")
}

/// The name in the middle now.
fn center_key(data: Data) -> Option<String> {
    let project = data.project.get();
    data.drawn.get().center.map(|c| project.web.dot(c).key.clone())
}

/// Put `key` in the middle, whatever the view: the one it takes the place of is where Back
/// goes, and has the keyboard if it is among the names now.
fn go(state: BookState, pane: PaneState, data: Data, key: &str) {
    let view = state.connections;
    let from = rinch_core::untracked(|| center_key(data));
    let moved = from.as_deref() != Some(key);
    rinch_core::batch(|| {
        if moved {
            if let Some(from) = from.clone() {
                view.trail.update(|t| {
                    t.push((from, view.selected.get()));
                    let over = t.len().saturating_sub(TRAIL);
                    t.drain(..over);
                });
            }
            view.center.set(Some(key.to_string()));
            view.selected.set(None);
            view.whole.set(BTreeSet::new());
            view.unfolded.set(BTreeSet::new());
        }
        view.mode.set(Mode::One);
        view.long.set(false);
        view.hover.set(None);
    });
    remember(state);
    settle(state, pane, data, from.filter(|_| moved));
}

/// Back to the top. Sideways too: the desktop keeps a map's offset under a view that is
/// not as wide, which would then be drawn half out of the pane.
fn to_corner(page: &NodeHandle) {
    page.set_scroll_top(0.0);
    page.set_scroll_left(0.0);
}

/// After the middle has changed: the top of the page, and the keyboard on `key` or on the
/// first name, or on the middle card's button where nothing is joined.
fn settle(state: BookState, pane: PaneState, data: Data, key: Option<String>) {
    let drawn = rinch_core::untracked(|| data.drawn.get());
    let key = key.filter(|k| drawn.fan.row(k).is_some()).or_else(|| drawn.fan.first().map(str::to_string));
    state.connections.cursor.set(key.clone());
    if let Some(page) = scroller(pane) {
        to_corner(&page);
    }
    focus(state, pane, key.map_or("[data-act]".to_string(), |k| at_key(&k)));
}

fn back(state: BookState, pane: PaneState, data: Data) {
    let view = state.connections;
    let Some((center, selected)) = view.trail.get().pop() else { return };
    let from = rinch_core::untracked(|| center_key(data));
    rinch_core::batch(|| {
        view.trail.update(|t| {
            t.pop();
        });
        view.center.set(Some(center));
        view.selected.set(selected.clone());
        view.whole.set(BTreeSet::new());
        view.unfolded.set(BTreeSet::new());
        view.mode.set(Mode::One);
        view.long.set(false);
    });
    remember(state);
    settle(state, pane, data, selected.or(from));
}

/// A press on a name: what joins it, then into the middle.
fn press(state: BookState, pane: PaneState, data: Data, key: &str) {
    let view = state.connections;
    let drawn = rinch_core::untracked(|| data.drawn.get());
    let project = rinch_core::untracked(|| data.project.get());
    view.cursor.set(Some(key.to_string()));
    if drawn.selected.is_some_and(|s| project.web.dot(s).key == key) {
        go(state, pane, data, key);
    } else {
        view.long.set(false);
        view.selected.set(Some(key.to_string()));
    }
}

fn show(state: BookState, pane: PaneState, data: Data, to: Mode) {
    let view = state.connections;
    rinch_core::batch(|| {
        view.mode.set(to);
        view.hover.set(None);
        view.results.set(false);
        view.cursor.set(None);
    });
    if let Some(page) = scroller(pane) {
        to_corner(&page);
    }
    if to == Mode::Map {
        middle_of_map(state, pane, data);
    }
}

/// Where the map does not fit, start in the middle of it: that is where the notes joined
/// to the most are.
fn middle_of_map(state: BookState, pane: PaneState, data: Data) {
    scene_nav::twice(state, move || {
        let Some(page) = scroller(pane) else { return };
        let mapped = data.map.get();
        page.set_scroll_left(((mapped.map.width as f64 - page.client_width()) / 2.0).max(0.0));
        page.set_scroll_top(((mapped.map.height as f64 - page.client_height()) / 2.0).max(0.0));
    });
}

// ── Opening ──────────────────────────────────────────────────────────────────

/// Something opens from `selector`: if it takes this page's place, Back finds the page as
/// it was and the keyboard on that.
fn leaving(state: BookState, pane: PaneState, selector: String, open: impl FnOnce()) {
    let place = (scroller(pane).map_or((0.0, 0.0), |s| (s.scroll_top(), s.scroll_left())), selector);
    open();
    if state.live() {
        // One pane goes on showing this until the note's text is here: it leaves all the same.
        let stays = state.split && rinch_core::untracked(|| on_screen(state));
        state.connections.left.set((!stays).then_some(place));
    }
}

fn returned(state: BookState, pane: PaneState) {
    let Some(((top, across), selector)) = state.connections.left.get() else { return };
    state.connections.left.set(None);
    scene_nav::twice(state, move || {
        if let Some(page) = scroller(pane) {
            page.set_scroll_top(top);
            page.set_scroll_left(across);
        }
    });
    focus(state, pane, selector);
}

fn open_note(state: BookState, store: AppStore, pane: PaneState, id: &str, selector: String, how: How) {
    let id = id.to_string();
    leaving(state, pane, selector, move || {
        let Some(to) = stage::place(state, store, &View::Node(id.clone()), how) else { return };
        to.note_return.set(BookPane::Connections);
        super::notes::open_note_row(state, store, to, id);
    });
}

fn open_scene(state: BookState, store: AppStore, pane: PaneState, id: &str, how: How) {
    let id = id.to_string();
    leaving(state, pane, format!("[data-scene=\"{id}\"]"), move || {
        binder::open_row(state, store, &id, Opens::Chapter, how);
        if !state.split {
            state.here().scene_return.set(Some((id, BookPane::Connections)));
        }
    });
}

/// Make the note `key` is the name of. It takes the name's place here, joined as the name
/// was.
fn create(state: BookState, pane: PaneState, data: Data, key: &str) {
    let view = state.connections;
    let project = rinch_core::untracked(|| data.project.get());
    let Some(title) = project.web.find(key).map(|i| project.web.dot(i).title.clone()) else { return };
    let bid = state.bid_signal.get();
    let Some(id) = crate::local_project::binder_create(&bid, NOTES_ROOT, usize::MAX, &title, NewNode::Note) else {
        return;
    };
    let renamed = |k: Option<String>| k.map(|k| if k == key { id.clone() } else { k });
    rinch_core::batch(|| {
        view.center.set(renamed(view.center.get()));
        view.selected.set(renamed(view.selected.get()));
        view.cursor.set(renamed(view.cursor.get()));
        view.trail.update(|t| t.iter_mut().filter(|(k, _)| k == key).for_each(|(k, _)| k.clone_from(&id)));
    });
    remember(state);
    binder::toast(state, format!("Made the note \u{201c}{title}\u{201d}."), None);
    focus(state, pane, "[data-act=\"open\"]".to_string());
}

// ── The keyboard ─────────────────────────────────────────────────────────────

/// Keys anywhere on the page but its header.
fn keys(state: BookState, store: AppStore, pane: PaneState, data: Data, e: &KeyEventData) -> bool {
    if e.ctrl || e.meta || e.alt {
        return false;
    }
    let view = state.connections;
    let step = match e.key.as_str() {
        "ArrowUp" => Some(Step::Up),
        "ArrowDown" => Some(Step::Down),
        "ArrowLeft" => Some(Step::Left),
        "ArrowRight" => Some(Step::Right),
        "Home" => Some(Step::First),
        "End" => Some(Step::Last),
        _ => None,
    };
    let project = data.project.get();
    let web = &project.web;
    let now = mode(state);
    if let Some(step) = step {
        let from = view.cursor.get();
        let to = match now {
            Mode::One => {
                let fan = &data.drawn.get().fan;
                match from.as_deref().filter(|k| fan.row(k).is_some()) {
                    Some(k) => fan.step(k, step).map(str::to_string),
                    None => fan.first().map(str::to_string),
                }
            }
            Mode::Loose => loose_step(web, &data.loose.get(), from.as_deref(), step),
            Mode::Map => {
                let map = &data.map.get().map;
                match from.as_deref().and_then(|k| web.find(k)).filter(|d| map.spots.iter().any(|s| s.dot == *d)) {
                    Some(d) => map.step(d, step),
                    None => map.spots.first().map(|s| s.dot),
                }
                .map(|d| web.dot(d).key.clone())
            }
        };
        if let Some(to) = to {
            view.cursor.set(Some(to.clone()));
            if let Some(el) = pane.find(&format!("#connections-pane {}", at_key(&to))) {
                el.focus();
            }
        }
        return true;
    }
    let on = view.cursor.get().and_then(|k| web.find(&k));
    match e.key.as_str() {
        "o" | "O" => match on.and_then(|i| web.dot(i).note.clone()) {
            Some(id) => {
                let back = view.cursor.get().map(|k| at_key(&k)).unwrap_or_default();
                let how = match How::keyed(e) {
                    // Shift only makes the letter a capital.
                    How::Click | How::Right => How::Beside,
                    how => how,
                };
                open_note(state, store, pane, &id, back, how);
            }
            None => return false,
        },
        "+" | "=" if now == Mode::One => match view.cursor.get() {
            Some(key) => unfold(state, data, &key),
            None => return false,
        },
        "Backspace" if !view.trail.with(|t| t.is_empty()) => back(state, pane, data),
        "Escape" if now == Mode::One && view.selected.with(|s| s.is_some()) => view.selected.set(None),
        "Escape" if now == Mode::Map && view.spot.with(|s| s.is_some()) => view.spot.set(None),
        _ => return false,
    }
    true
}

fn unfold(state: BookState, data: Data, key: &str) {
    let drawn = data.drawn.get();
    let project = data.project.get();
    let others = drawn.groups.iter().flat_map(|g| &g.entries).find(|e| project.web.dot(e.dot).key == key);
    if others.is_some_and(|e| e.others > 0) {
        state.connections.unfolded.update(|u| {
            if !u.remove(key) {
                u.insert(key.to_string());
            }
        });
    }
}

fn loose_step(web: &Web, loose: &LooseEnds, from: Option<&str>, step: Step) -> Option<String> {
    let lists: Vec<Vec<usize>> = [&loose.nameless, &loose.alone, &loose.unseen]
        .into_iter()
        .map(|l| l.iter().map(|(i, _)| *i).collect::<Vec<_>>())
        .filter(|l| !l.is_empty())
        .collect();
    let at = from.and_then(|k| web.find(k)).and_then(|d| {
        lists.iter().enumerate().find_map(|(c, l)| l.iter().position(|i| *i == d).map(|r| (c, r)))
    });
    let Some((c, r)) = at else { return lists.first()?.first().map(|&i| web.dot(i).key.clone()) };
    let list = &lists[c];
    let to = match step {
        Step::Up => r.checked_sub(1).map(|r| list[r]),
        Step::Down => list.get(r + 1).copied(),
        Step::First => list.first().copied(),
        Step::Last => list.last().copied(),
        Step::Left => c.checked_sub(1).map(|c| lists[c][r.min(lists[c].len() - 1)]),
        Step::Right => lists.get(c + 1).map(|l| l[r.min(l.len() - 1)]),
    };
    to.map(|i| web.dot(i).key.clone())
}

// ── One note ─────────────────────────────────────────────────────────────────

/// The mark before a name: its shape says what it is, its colour is the note's.
fn mark(web: &Web, dot: usize) -> String {
    let d = web.dot(dot);
    let known = ["teal", "blue", "violet", "pink", "red", "orange", "yellow", "green", "gray"];
    let color = d.color.as_deref().filter(|c| known.contains(c) && d.kind != Kind::Event).unwrap_or("none");
    format!("cn-g is-{}{} cn-c-{color}", d.kind.css(), if d.both { " is-both" } else { "" })
}

/// A row as it is drawn now.
#[derive(Clone, Default, PartialEq)]
struct RowView {
    class: String,
    place: String,
    title: String,
    beside: String,
    aria: String,
    mark: String,
    stroke: &'static str,
    /// "+3", and whether it is unfolded.
    others: usize,
    open: bool,
    on: bool,
    /// Who a press is about.
    dot: String,
}

fn row_view(state: BookState, data: Data, key: &str) -> RowView {
    let drawn = data.drawn.get();
    let project = data.project.get();
    let web = &project.web;
    let (Some(row), Some(center)) = (drawn.fan.row(key), drawn.center) else { return RowView::default() };
    let place = if drawn.fan.form == Form::List {
        String::new()
    } else {
        format!("top:{}px;height:{}px;", row.y, row.h)
    };
    let named = |dot: usize, class: &str| RowView {
        class: class.to_string(),
        title: web.dot(dot).title.clone(),
        mark: mark(web, dot),
        dot: web.dot(dot).key.clone(),
        ..RowView::default()
    };
    let view = match &row.item {
        Item::Heading { kind, total } => {
            RowView { class: "cn-h".into(), title: kind.heading().into(), beside: total.to_string(), ..Default::default() }
        }
        Item::Name { group, entry } => {
            let e = &drawn.groups[*group].entries[*entry];
            let hot = state.connections.hover.with(|h| h.as_deref() == Some(key));
            let class = match (e.selected, e.away, hot) {
                (true, ..) => "cn-row is-on",
                (_, true, false) => "cn-row is-away",
                _ => "cn-row",
            };
            RowView {
                beside: web.how(center, e.dot),
                aria: web.said(center, e.dot),
                stroke: e.stroke.css(),
                others: e.others,
                open: e.open.is_some(),
                on: e.selected,
                ..named(e.dot, class)
            }
        }
        Item::Under { of, dot } => RowView {
            aria: format!("{}, {}: joined to {}", web.dot(*dot).title, web.dot(*dot).kind.word(), web.dot(*of).title),
            ..named(*dot, "cn-row is-under")
        },
        Item::Deeper { of, n } => RowView {
            class: "cn-row is-under".into(),
            title: format!("{n} more: put {} in the middle", web.dot(*of).title),
            dot: web.dot(*of).key.clone(),
            ..Default::default()
        },
        Item::More { kind, n } => {
            RowView { class: "cn-row is-more".into(), title: format!("{n} more"), dot: kind.css().into(), ..Default::default() }
        }
        Item::Fewer { kind } => {
            RowView { class: "cn-row is-more".into(), title: "Show fewer".into(), dot: kind.css().into(), ..Default::default() }
        }
    };
    RowView { place, ..view }
}

/// What kind of element a row is: never changes for a key.
#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Heading,
    Name,
    Under,
    Link,
}

fn row_node(__scope: &mut RenderScope, state: BookState, pane: PaneState, data: Data, key: String, kind: RowKind) -> NodeHandle {
    let view = state.connections;
    let at = {
        let key = key.clone();
        Memo::new(move || row_view(state, data, &key))
    };
    // The one stop of the Tab key: where the keyboard was, else the first name.
    let stop = {
        let key = key.clone();
        Memo::new(move || {
            let fan = &data.drawn.get().fan;
            let cursor = view.cursor.get().filter(|c| fan.row(c).is_some());
            cursor.as_deref().or(fan.first()) == Some(key.as_str())
        })
    };
    let tab = move || if stop.get() { "0" } else { "-1" };
    let class = move || at.with(|r| r.class.clone());
    let place = move || at.with(|r| r.place.clone());
    let [name, take, into, out, fold] = std::array::from_fn(|_| key.clone());
    match kind {
        RowKind::Heading => rsx! {
            div { class: {move || class()}, style: {move || place()},
                span { {move || at.with(|r| r.title.clone())} }
                span { class: "cn-num", {move || at.with(|r| r.beside.clone())} }
            }
        },
        RowKind::Name | RowKind::Under => rsx! {
            div { class: {move || class()}, style: {move || place()},
                button {
                    class: "cn-n",
                    r#type: "button",
                    data-key: {name.clone()},
                    tabindex: {move || tab()},
                    aria-label: {move || at.with(|r| r.aria.clone())},
                    // Only a name that may be cut short: the desktop's tooltip covers the next row.
                    title: {move || at.with(|r| if r.title.chars().count() > 14 { r.title.clone() } else { String::new() })},
                    aria-pressed: {move || at.with(|r| r.on).to_string()},
                    onclick: move || {
                        view.cursor.set(Some(take.clone()));
                        let dot = at.with(|r| r.dot.clone());
                        if kind == RowKind::Name {
                            press(state, pane, data, &dot);
                        } else {
                            go(state, pane, data, &dot);
                        }
                    },
                    onmouseenter: move || view.hover.set(Some(into.clone())),
                    onmouseleave: move || {
                        if view.hover.with(|h| h.as_deref() == Some(out.as_str())) {
                            view.hover.set(None);
                        }
                    },
                    span { class: {move || at.with(|r| r.mark.clone())}, aria-hidden: "true" }
                    span { class: "cn-t", {move || at.with(|r| r.title.clone())} }
                    if at.with(|r| !r.beside.is_empty()) {
                        span {
                            class: {move || if at.with(|r| r.beside.chars().count() > 10) { "cn-m is-long" } else { "cn-m" }},
                            {move || at.with(|r| r.beside.clone())}
                        }
                    }
                    if kind == RowKind::Name && data.drawn.get().fan.form == Form::List {
                        svg { class: "cn-bar", width: "26", height: "8", viewBox: "0 0 26 8", aria-hidden: "true",
                            path { class: {move || at.with(|r| r.stroke)}, d: "M3 4L23 4" }
                        }
                    }
                }
                if at.with(|r| r.others > 0) {
                    button {
                        class: "cn-more",
                        r#type: "button",
                        tabindex: "-1",
                        aria-expanded: {move || at.with(|r| r.open).to_string()},
                        aria-label: {move || at.with(|r| format!("{} is joined to {} more", r.title, r.others))},
                        onclick: {
                            let fold = fold.clone();
                            move || {
                                view.cursor.set(Some(fold.clone()));
                                unfold(state, data, &fold);
                            }
                        },
                        {move || at.with(|r| if r.open { "\u{2212}".to_string() } else { format!("+{}", r.others) })}
                    }
                }
            }
        },
        RowKind::Link => rsx! {
            div { class: {move || class()}, style: {move || place()},
                button {
                    class: "cn-link",
                    r#type: "button",
                    data-key: {name.clone()},
                    tabindex: {move || tab()},
                    onclick: move || {
                        let (dot, more) = at.with(|r| (r.dot.clone(), r.class.contains("is-more")));
                        if !more {
                            go(state, pane, data, &dot);
                            return;
                        }
                        view.cursor.set(Some(take.clone()));
                        let kind = [Kind::Entity, Kind::Event, Kind::Other, Kind::Nameless].into_iter().find(|k| *k.css() == *dot);
                        view.whole.update(|w| {
                            if let Some(kind) = kind
                                && !w.remove(&kind)
                            {
                                w.insert(kind);
                            }
                        });
                    },
                    {move || at.with(|r| r.title.clone())}
                }
            }
        },
    }
}

/// The rows of one column, the detail of the selected name among them in the list form.
#[derive(Clone, PartialEq)]
enum Line {
    Row(String, RowKind),
    Detail,
}

fn lines(data: Data, left: bool) -> Vec<Line> {
    let drawn = data.drawn.get();
    let project = data.project.get();
    let rows = if left { &drawn.fan.left } else { &drawn.fan.right };
    let mut out = Vec::new();
    for row in rows {
        let kind = match row.item {
            Item::Heading { .. } => RowKind::Heading,
            Item::Name { .. } => RowKind::Name,
            Item::Under { .. } => RowKind::Under,
            _ => RowKind::Link,
        };
        out.push(Line::Row(row.key.clone(), kind));
        if drawn.fan.form == Form::List && drawn.selected.is_some_and(|s| project.web.dot(s).key == row.key) {
            out.push(Line::Detail);
        }
    }
    out
}

fn line_key(line: &Line) -> String {
    match line {
        Line::Row(key, _) => key.clone(),
        Line::Detail => "detail".to_string(),
    }
}

/// How a line stands out.
#[derive(Clone, Copy, PartialEq)]
enum Shade {
    Away,
    Plain,
    Hot,
}

/// The lines of one stroke and shade, as one path.
fn path(state: BookState, data: Data, stroke: Stroke, shade: Shade) -> String {
    let drawn = data.drawn.get();
    let project = data.project.get();
    let hover = state.connections.hover.get();
    drawn
        .fan
        .edges
        .iter()
        .filter(|e| e.stroke == stroke)
        .filter(|e| {
            let hot = drawn.selected == Some(e.dot) || hover.as_deref() == Some(project.web.dot(e.dot).key.as_str());
            shade == if hot { Shade::Hot } else if e.away { Shade::Away } else { Shade::Plain }
        })
        .map(|e| e.d.as_str())
        .collect()
}

fn strokes() -> Vec<(Stroke, Shade, String)> {
    [(Shade::Away, " is-away"), (Shade::Plain, ""), (Shade::Hot, " is-hot")]
        .into_iter()
        .flat_map(|(shade, more)| Stroke::ALL.map(|s| (s, shade, format!("{}{more}", s.css()))))
        .collect()
}

/// What is said under the middle note, or on the map's panel.
#[derive(Clone, Debug, PartialEq)]
struct Detail {
    /// Who the buttons are about.
    key: String,
    title: String,
    note: Option<String>,
    /// It is in the middle already.
    middle: bool,
    heading: Option<String>,
    shared: Option<Shared>,
    lines: Vec<String>,
}

fn alone(project: &Project, dot: usize, middle: bool, heading: Option<String>) -> Detail {
    let d = project.web.dot(dot);
    let about = project.web.about(dot, &project.kept);
    let mut lines = Vec::new();
    if about.joined == 0 {
        lines.push(
            "Nothing is joined to this note yet. Write its name after @ or $ in another note, or put it on a scene card."
                .to_string(),
        );
        if about.scenes > 0 {
            lines.push(format!("Alone on {}.", cn::count(about.scenes, "scene card", "scene cards")));
        }
    } else if d.note.is_none() {
        lines.push(format!("Named in {}.", cn::count(d.named_by, "note", "notes")));
    } else {
        lines.push(match about.scenes {
            0 => format!("Joined to {}, on no scene card.", about.joined),
            n => format!("Joined to {}, on {}.", about.joined, cn::count(n, "scene card", "scene cards")),
        });
    }
    if about.hidden > 0 {
        lines.push(format!("{} hidden by the filter.", about.hidden));
    }
    if !about.chapters.is_empty() {
        lines.push(format!("Mentions {}.", about.chapters.iter().map(|c| format!("\u{201c}{c}\u{201d}")).collect::<Vec<_>>().join(", ")));
    }
    if !about.tags.is_empty() {
        lines.push(about.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join("  "));
    }
    Detail { key: d.key.clone(), title: d.title.clone(), note: d.note.clone(), middle, heading, shared: None, lines }
}

fn both(project: &Project, center: usize, dot: usize) -> Detail {
    let (c, d) = (project.web.dot(center), project.web.dot(dot));
    let shared = project.web.shared(center, dot);
    Detail {
        key: d.key.clone(),
        title: d.title.clone(),
        note: d.note.clone(),
        middle: false,
        heading: Some(format!("{} and {}", c.title, d.title)),
        lines: Vec::new(),
        shared: Some(shared),
    }
}

/// An excluded or cut scene says so.
fn scene_name(s: &cn::Scene) -> String {
    match s.place {
        Place::Included => s.title.clone(),
        place => format!("{} \u{b7} {}", s.title, place.word()),
    }
}

/// How many scenes, or events, are listed before "N more".
const LISTED: usize = 6;

fn scene_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, s: cn::Scene) -> NodeHandle {
    let [name, id] = std::array::from_fn(|_| s.id.clone());
    let [says, title] = std::array::from_fn(|_| scene_name(&s));
    let tick = format!("cn-tick {}", s.tone.map_or("is-cut".to_string(), |t| format!("tone-{t}")));
    rsx! {
        button {
            class: if s.place == Place::Included { "cn-s" } else { "cn-s is-aside" },
            r#type: "button",
            data-scene: {name.clone()},
            aria-label: {format!("Open scene {says}")},
            onclick: move || open_scene(state, store, pane, &id, How::pressed_beside()),
            span { class: {tick.clone()}, aria-hidden: "true" }
            span { {title.clone()} }
        }
    }
}

fn event_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, (id, title): (String, String)) -> NodeHandle {
    let (name, says) = (id.clone(), title.clone());
    rsx! {
        button {
            class: "cn-s",
            r#type: "button",
            data-event: {name.clone()},
            aria-label: {format!("Open {says}")},
            onclick: move || open_note(state, store, pane, &id, format!("[data-event=\"{id}\"]"), How::pressed_beside()),
            span { class: "cn-tick is-event", aria-hidden: "true" }
            span { {title.clone()} }
        }
    }
}

fn detail_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data, d: Detail) -> NodeHandle {
    let view = state.connections;
    let [key_go, key_make] = std::array::from_fn(|_| d.key.clone());
    let note = d.note.clone();
    let nameless = d.note.is_none();
    let shared = d.shared.clone().unwrap_or_default();
    let (scenes, events) = (Rc::new(shared.scenes.clone()), Rc::new(shared.events.clone()));
    let cut = move |n: usize| if view.long.get() || n <= LISTED + 1 { n } else { LISTED };
    let (n_scenes, n_events) = (scenes.len(), events.len());
    let rest = move || (n_scenes - cut(n_scenes)) + (n_events - cut(n_events));
    let mut shown_lines = d.lines.clone();
    shown_lines.extend(shared.lines.iter().map(|l| format!("{l}.")));
    rsx! {
        div { class: "cn-dt",
            if let Some(h) = d.heading.clone() {
                h2 { class: "cn-dt-h", {h.clone()} }
            }
            div { class: "cn-acts",
                if !d.middle {
                    button { class: "tl-btn", r#type: "button", data-act: "middle",
                        onclick: { let k = key_go.clone(); move || go(state, pane, data, &k) },
                        "Put in the middle"
                    }
                }
                if let Some(id) = note.clone() {
                    button { class: "tl-btn", r#type: "button", data-act: "open",
                        onclick: move || open_note(state, store, pane, &id, "[data-act=\"open\"]".into(), How::pressed_beside()),
                        "Open note"
                    }
                }
                if nameless && !state.read_only.get() {
                    button { class: "tl-btn", r#type: "button", data-act: "create",
                        onclick: { let k = key_make.clone(); move || create(state, pane, data, &k) },
                        "Create note"
                    }
                }
            }
            if n_scenes > 0 {
                h3 { class: "cn-dt-s", {cn::count(shared.scenes_counted, "scene together", "scenes together")} }
                for s in scenes.iter().take(cut(n_scenes)).cloned().collect::<Vec<_>>() {
                    div { key: {s.id.clone()}, style: "display:contents;",
                        {scene_node(__scope, state, store, pane, s.clone())}
                    }
                }
            }
            if n_events > 0 {
                h3 { class: "cn-dt-s", {cn::count(n_events, "event together", "events together")} }
                for e in events.iter().take(cut(n_events)).cloned().collect::<Vec<_>>() {
                    div { key: {e.0.clone()}, style: "display:contents;",
                        {event_node(__scope, state, store, pane, e.clone())}
                    }
                }
            }
            if rest() > 0 {
                button { class: "cn-link", r#type: "button", data-act: "all", onclick: move || view.long.set(true),
                    {move || format!("{} more", rest())}
                }
            }
            for l in shown_lines.clone() {
                p { key: {l.clone()}, class: "cn-dt-p", {l.clone()} }
            }
        }
    }
}

/// The note in the middle, and what is said under it.
fn middle(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data) -> NodeHandle {
    let card = Memo::new(move || {
        let project = data.project.get();
        let drawn = data.drawn.get();
        let d = drawn.center.map(|c| (project.web.dot(c).clone(), mark(&project.web, c)));
        let (x, w) = drawn.fan.card;
        let style = if drawn.fan.form == Form::List {
            String::new()
        } else {
            format!("position:absolute;left:{x}px;width:{w}px;top:{}px;", cl::CARD_TOP)
        };
        d.map(|(d, mark)| (d, mark, style))
    });
    let about = move || -> Vec<Detail> {
        let project = data.project.get();
        let drawn = data.drawn.get();
        let Some(center) = drawn.center else { return Vec::new() };
        match drawn.selected {
            // In a list what joins the two is under the name pressed, and this stays put.
            Some(s) if drawn.fan.form != Form::List => vec![both(&project, center, s)],
            _ => vec![alone(&project, center, true, None)],
        }
    };
    let of = move |f: fn(&(cn::Dot, String, String)) -> String| card.with(|c| c.as_ref().map(f).unwrap_or_default());
    rsx! {
        div { class: "cn-mid", style: {move || of(|c| c.2.clone())},
            div {
                class: {move || if card.with(|c| c.as_ref().is_some_and(|c| c.0.note.is_none())) { "cn-me is-no" } else { "cn-me" }},
                id: "cn-middle",
                data-note: {move || of(|c| c.0.key.clone())},
                span { class: {move || of(|c| c.1.clone())}, aria-hidden: "true" }
                div { class: "cn-me-t", {move || of(|c| c.0.title.clone())} }
                div { class: "cn-me-k",
                    {move || of(|c| match &c.0.when {
                        Some(when) => format!("{} \u{b7} {when}", c.0.kind.word()),
                        None => c.0.kind.word().to_string(),
                    })}
                }
            }
            for d in about() {
                div { key: {format!("{d:?}")}, {detail_node(__scope, state, store, pane, data, d.clone())} }
            }
        }
    }
}

fn line_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data, line: Line) -> NodeHandle {
    let (key, kind) = match line {
        Line::Row(key, kind) => (key, kind),
        Line::Detail => {
            let shown = move || -> Vec<Detail> {
                let project = data.project.get();
                let drawn = data.drawn.get();
                drawn.center.zip(drawn.selected).map(|(c, s)| both(&project, c, s)).into_iter().collect()
            };
            return rsx! {
                div { class: "cn-in",
                    for d in shown() {
                        div { key: {format!("{d:?}")}, {detail_node(__scope, state, store, pane, data, d.clone())} }
                    }
                }
            };
        }
    };
    row_node(__scope, state, pane, data, key, kind)
}

fn column(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data, left: bool) -> NodeHandle {
    let place = move || {
        let drawn = data.drawn.get();
        let (x, w) = if left { drawn.fan.left_at } else { drawn.fan.right_at };
        if drawn.fan.form == Form::List { String::new() } else { format!("left:{x}px;width:{w}px;") }
    };
    rsx! {
        div { class: if left { "cn-col is-left" } else { "cn-col" }, style: {move || place()},
            for line in lines(data, left) {
                div { key: {line_key(&line)}, style: "display:contents;",
                    {line_node(__scope, state, store, pane, data, line.clone())}
                }
            }
        }
    }
}

fn one_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data) -> NodeHandle {
    let size = move || {
        let fan = &data.drawn.get().fan;
        if fan.form == Form::List { String::new() } else { format!("width:{}px;min-height:{}px;", fan.width, fan.height) }
    };
    rsx! {
        div { class: "cn-one", style: {move || size()},
            {middle(__scope, state, store, pane, data)}
            if data.drawn.get().fan.form != Form::List {
                svg {
                    class: "cn-edges",
                    aria-hidden: "true",
                    width: {move || data.drawn.get().fan.width.to_string()},
                    height: {move || data.drawn.get().fan.height.to_string()},
                    // The desktop takes a drawing without one for a 24px icon.
                    viewBox: {move || {
                        let fan = &data.drawn.get().fan;
                        format!("0 0 {} {}", fan.width, fan.height)
                    }},
                    for (stroke, shade, class) in strokes() {
                        path { key: {class.clone()}, class: {class.clone()}, d: {move || path(state, data, stroke, shade)} }
                    }
                }
            }
            {column(__scope, state, store, pane, data, true)}
            {column(__scope, state, store, pane, data, false)}
        }
    }
}

// ── Loose ends ───────────────────────────────────────────────────────────────

/// A loose end: its key, its title, what is said beside it and its mark.
type LooseRow = (String, String, String, String);

fn loose_row(
    __scope: &mut RenderScope,
    state: BookState,
    pane: PaneState,
    data: Data,
    stop: Memo<Option<String>>,
    (key, title, beside, mark): LooseRow,
) -> NodeHandle {
    let [name, here] = std::array::from_fn(|_| key.clone());
    let says = format!("{title}, {beside}");
    rsx! {
        button {
            class: "cn-n",
            r#type: "button",
            data-key: {name.clone()},
            tabindex: {move || if stop.with(|s| s.as_deref() == Some(here.as_str())) { "0" } else { "-1" }},
            aria-label: {says.clone()},
            onclick: move || go(state, pane, data, &key),
            span { class: {mark.clone()}, aria-hidden: "true" }
            span { class: "cn-t", {title.clone()} }
            span { class: "cn-m", {beside.clone()} }
        }
    }
}

fn loose_node(__scope: &mut RenderScope, state: BookState, pane: PaneState, data: Data) -> NodeHandle {
    let view = state.connections;
    let filtered = move || !state.notes_filter.with(|f| f.is_empty());
    // The one stop of the Tab key: where the keyboard was, else the first name.
    let stop = Memo::new(move || {
        let (project, loose) = (data.project.get(), data.loose.get());
        let listed = |k: &String| {
            let at = project.web.find(k);
            [&loose.nameless, &loose.alone, &loose.unseen].into_iter().flatten().any(|(i, _)| Some(*i) == at)
        };
        view.cursor.get().filter(listed).or_else(|| loose_step(&project.web, &loose, None, Step::First))
    });
    let list = move |__scope: &mut RenderScope, id: &'static str, title: &'static str, why: &'static str, none: &'static str, of: fn(&LooseEnds) -> &cn::Loose| {
        let rows = move || -> Vec<LooseRow> {
            let project = data.project.get();
            of(&data.loose.get())
                .iter()
                .map(|(i, beside)| {
                    let d = project.web.dot(*i);
                    (d.key.clone(), d.title.clone(), beside.clone(), mark(&project.web, *i))
                })
                .collect()
        };
        let empty = move || {
            if id == "cn-nameless" && filtered() {
                "Hidden while a filter is on: a name with no note has no tags."
            } else if filtered() {
                "None of the notes the filter keeps."
            } else {
                none
            }
        };
        rsx! {
            div { class: "cn-loose-col", id: id,
                h2 { class: "cn-loose-h", span { {title} } span { class: "cn-num", {move || rows().len().to_string()} } }
                p { class: "cn-why", {why} }
                if rows().is_empty() {
                    p { class: "cn-none", {move || empty()} }
                }
                for row in rows() {
                    div { key: {format!("{row:?}")}, class: "cn-row",
                        {loose_row(__scope, state, pane, data, stop, row.clone())}
                    }
                }
            }
        }
    };
    rsx! {
        div { class: "cn-loose",
            {list(__scope, "cn-nameless", "Named, with no note yet",
                "Written with @ or $ in a note. Press one to see where, and to make the note.",
                "Every name has a note.", |l| &l.nameless)}
            {list(__scope, "cn-alone", "Joined to nothing",
                "No note names them, they name none, and no scene card has them.",
                "Every note is joined to something.", |l| &l.alone)}
            {list(__scope, "cn-unseen", "In notes, but in no scene",
                "Entities some note names, that no scene in a manuscript has on its card.",
                "Every entity is in a scene.", |l| &l.unseen)}
        }
    }
}

// ── The map ──────────────────────────────────────────────────────────────────

#[derive(Clone, Default, PartialEq)]
struct SpotView {
    class: String,
    place: String,
    title: String,
    aria: String,
    mark: String,
    label: Option<String>,
    on: bool,
}

fn spot_view(state: BookState, data: Data, key: &str) -> SpotView {
    let project = data.project.get();
    let web = &project.web;
    let mapped = data.map.get();
    let Some((dot, spot)) = web.find(key).and_then(|d| Some((d, &mapped.map.spots[*mapped.by_dot.get(&d)?]))) else {
        return SpotView::default();
    };
    let lit = data.lit.get();
    let now = state.connections.hover.get().or_else(|| state.connections.spot.get());
    let pointed = now.as_deref() == Some(key);
    let mut class = "cn-dot".to_string();
    if !lit.dots.is_empty() && !lit.dots.contains(&dot) {
        class.push_str(" is-away");
    }
    if pointed {
        class.push_str(" is-on");
    }
    if data.drawn.get().center == Some(dot) {
        class.push_str(" is-middle");
    }
    let label = spot.label.or_else(|| lit.names.iter().find(|(d, _)| *d == dot).map(|(_, l)| *l));
    let d = web.dot(dot);
    SpotView {
        class,
        place: format!("left:{:.1}px;top:{:.1}px;", spot.x - 10.0, spot.y - 10.0),
        title: d.title.clone(),
        aria: format!("{}, {}, joined to {}", d.title, d.kind.word(), web.near(dot).len()),
        mark: mark(web, dot),
        // Beside the button's own corner.
        label: label.map(|(x, y, w)| {
            format!("left:{:.1}px;top:{:.1}px;width:{w:.1}px;", x - spot.x + 10.0, y - spot.y + 10.0)
        }),
        on: state.connections.spot.with(|s| s.as_deref() == Some(key)),
    }
}

fn spot_node(__scope: &mut RenderScope, state: BookState, pane: PaneState, data: Data, key: String) -> NodeHandle {
    let view = state.connections;
    let at = {
        let key = key.clone();
        Memo::new(move || spot_view(state, data, &key))
    };
    let stop = {
        let key = key.clone();
        Memo::new(move || match view.cursor.get().or_else(|| center_key(data)) {
            Some(c) => c == key,
            None => false,
        })
    };
    let [name, into, out, focus_in, focus_out] = std::array::from_fn(|_| key.clone());
    let clear = move |key: &str| {
        if view.hover.with(|h| h.as_deref() == Some(key)) {
            view.hover.set(None);
        }
    };
    rsx! {
        button {
            class: {move || at.with(|s| s.class.clone())},
            style: {move || at.with(|s| s.place.clone())},
            r#type: "button",
            data-key: {name.clone()},
            tabindex: {move || if stop.get() { "0" } else { "-1" }},
            aria-label: {move || at.with(|s| s.aria.clone())},
            aria-pressed: {move || at.with(|s| s.on).to_string()},
            onclick: move || {
                view.cursor.set(Some(key.clone()));
                if view.spot.with(|s| s.as_deref() == Some(key.as_str())) {
                    go(state, pane, data, &key);
                } else {
                    view.long.set(false);
                    view.spot.set(Some(key.clone()));
                }
            },
            onmouseenter: move || view.hover.set(Some(into.clone())),
            onmouseleave: move || clear(&out),
            onfocus: move || view.hover.set(Some(focus_in.clone())),
            onblur: move || clear(&focus_out),
            span { class: {move || at.with(|s| s.mark.clone())}, aria-hidden: "true" }
            if at.with(|s| s.label.is_some()) {
                span { class: "cn-lb", style: {move || at.with(|s| s.label.clone().unwrap_or_default())}, aria-hidden: "true",
                    {move || at.with(|s| s.title.clone())}
                }
            }
        }
    }
}

fn map_node(__scope: &mut RenderScope, state: BookState, pane: PaneState, data: Data) -> NodeHandle {
    let size = move || {
        let m = data.map.get();
        format!("width:{:.0}px;height:{:.0}px;", m.map.width, m.map.height)
    };
    let spots = move || -> Vec<String> {
        let project = data.project.get();
        data.map.get().map.spots.iter().map(|s| project.web.dot(s.dot).key.clone()).collect()
    };
    let of = |lines: &[(Stroke, String)], stroke: Stroke| {
        lines.iter().find(|(s, _)| *s == stroke).map(|(_, d)| d.clone()).unwrap_or_default()
    };
    rsx! {
        div { class: "cn-map", style: {move || size()}, role: "group", aria-label: "Every note, by what it is joined to",
            svg {
                class: {move || if data.lit.get().dots.is_empty() { "cn-edges is-map" } else { "cn-edges is-map is-lit" }},
                aria-hidden: "true",
                width: {move || format!("{:.0}", data.map.get().map.width)},
                height: {move || format!("{:.0}", data.map.get().map.height)},
                viewBox: {move || {
                    let m = &data.map.get().map;
                    format!("0 0 {:.0} {:.0}", m.width, m.height)
                }},
                for stroke in Stroke::ALL.to_vec() {
                    path { key: {stroke.css()}, class: {stroke.css()}, d: {move || of(&data.map.get().map.lines, stroke)} }
                }
                for stroke in Stroke::ALL.to_vec() {
                    path { key: {stroke.css()}, class: {format!("{} is-hot", stroke.css())}, d: {move || of(&data.lit.get().lines, stroke)} }
                }
            }
            for key in spots() {
                div { key: {key.clone()}, style: "display:contents;",
                    {spot_node(__scope, state, pane, data, key.clone())}
                }
            }
        }
    }
}

/// What the selected dot is, beside the map.
fn panel(data: Data, state: BookState) -> Vec<Detail> {
    let project = data.project.get();
    let web = &project.web;
    let Some(dot) = state.connections.spot.with(|s| s.as_deref().and_then(|s| web.find(s))) else { return Vec::new() };
    match data.drawn.get().center {
        Some(c) if c != dot && web.join(c, dot).is_some() => vec![both(&project, c, dot)],
        c => vec![alone(&project, dot, c == Some(dot), Some(web.dot(dot).title.clone()))],
    }
}

// ── The page ─────────────────────────────────────────────────────────────────

fn header(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, data: Data) -> NodeHandle {
    let view = state.connections;
    let back_to = move || {
        let project = data.project.get();
        view.trail.with(|t| t.last().and_then(|(k, _)| project.web.find(k)).map(|i| project.web.dot(i).title.clone()))
    };
    let found = move || -> Vec<(String, String, String)> {
        let project = data.project.get();
        let web = &project.web;
        web.search(&view.typed.get(), 7).into_iter().map(|i| (web.dot(i).key.clone(), web.dot(i).title.clone(), mark(web, i))).collect()
    };
    let close = move || {
        view.typed.set(String::new());
        view.results.set(false);
    };
    let pick = move |key: &str| {
        close();
        go(state, pane, data, key);
    };
    let results = move || view.results.get() && !view.typed.with(|t| t.trim().is_empty());
    let tab = move |to: Mode| if mode(state) == to { "is-on" } else { "" };
    let pressed = move |to: Mode| (mode(state) == to).to_string();
    let filters = move || {
        use notes_filter::ChipState::*;
        state.notes_filter.with(|f| [Must, AnyOf, Without].into_iter().map(|s| f.terms_in(s).len()).sum::<usize>())
    };
    let backdrop = move |__scope: &mut RenderScope| {
        let away = rsx! {
            div { class: "tl-more-backdrop", onclick: move || { view.menu.set(false); view.results.set(false); } }
        };
        away.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
        away
    };
    let move_in_results = move |down: bool| {
        // The buttons are the results in order: the one with the keyboard gives it on.
        let Some(root) = pane.find("#connections-pane .cn-res") else { return };
        let all = root.query_selector_all("button");
        let now = root.active_element().and_then(|a| all.iter().position(|b| b.node_id() == a.node_id()));
        let to = match (now, down) {
            (Some(i), true) => Some(i + 1),
            (Some(i), false) => i.checked_sub(1),
            (None, _) => Some(0),
        };
        match to {
            Some(i) => {
                if let Some(b) = all.get(i) {
                    b.focus();
                }
            }
            None => {
                if let Some(input) = pane.find("#cn-go") {
                    input.focus();
                }
            }
        }
    };
    rsx! {
        div {
            class: "notes-pane-header tl-header cn-header",
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Escape" && (view.menu.get() || results() || !view.typed.with(|t| t.is_empty())) {
                    let menu = view.menu.get();
                    view.menu.set(false);
                    close();
                    if let Some(el) = pane.find(if menu { "#cn-filter" } else { "#cn-go" }) {
                        el.focus();
                    }
                    return true;
                }
                if results() && (e.key == "ArrowDown" || e.key == "ArrowUp") {
                    move_in_results(e.key == "ArrowDown");
                    return true;
                }
                false
            },
            h1 { class: "tl-title", "Connections" }
            span { class: "tl-gap" }
            button {
                class: "tl-btn", id: "cn-back", r#type: "button",
                disabled: {move || back_to().is_none()},
                title: {move || back_to().map(|t| format!("Back to {t}")).unwrap_or_default()},
                onclick: move || back(state, pane, data),
                "Back"
            }
            div { class: "cn-go",
                input {
                    id: "cn-go",
                    r#type: "text",
                    autocomplete: "off",
                    placeholder: "Go to a note",
                    aria-label: "Go to a note",
                    value: {move || view.typed.get()},
                    oninput: move |v: String| {
                        view.typed.set(v);
                        view.results.set(true);
                    },
                    onkeydown: move |e: &KeyEventData| {
                        if e.key == "Enter" {
                            if let Some((key, ..)) = found().first() {
                                pick(key);
                            }
                            return true;
                        }
                        false
                    },
                }
                if results() {
                    div { class: "cn-res", role: "group", aria-label: "Notes found",
                        if found().is_empty() {
                            p { class: "cn-none", "No note by that name." }
                        }
                        for (key, title, mark) in found() {
                            button {
                                key: {format!("{key}|{title}")},
                                r#type: "button",
                                onclick: { let key = key.clone(); move || pick(&key) },
                                span { class: {mark.clone()}, aria-hidden: "true" }
                                span { class: "cn-t", {title.clone()} }
                            }
                        }
                    }
                }
            }
            div { class: "tl-seg", id: "cn-modes", role: "group", aria-label: "Show",
                button { class: {move || tab(Mode::One)}, aria-pressed: {move || pressed(Mode::One)}, r#type: "button",
                    onclick: move || show(state, pane, data, Mode::One), "One note" }
                button { class: {move || tab(Mode::Loose)}, aria-pressed: {move || pressed(Mode::Loose)}, r#type: "button",
                    onclick: move || show(state, pane, data, Mode::Loose),
                    {move || format!("Loose ends {}", data.loose.get().count())} }
                if cl::form(pane_width(state)) != Form::List {
                    button { class: {move || tab(Mode::Map)}, aria-pressed: {move || pressed(Mode::Map)}, r#type: "button",
                        onclick: move || show(state, pane, data, Mode::Map), "Map" }
                }
            }
            button {
                class: {move || if filters() > 0 { "tl-btn is-on" } else { "tl-btn" }},
                id: "cn-filter", r#type: "button",
                aria-expanded: {move || view.menu.get().to_string()},
                onclick: move || view.menu.update(|m| *m = !*m),
                {move || match filters() { 0 => "Filter".to_string(), n => format!("Filter \u{b7} {n}") }}
            }
            if view.menu.get() || results() {
                {backdrop(__scope)}
            }
            if view.menu.get() {
                div { class: "tl-pop", id: "cn-filter-menu", role: "group", aria-label: "Filter the notes",
                    div { class: "tl-pop-h", "Notes" }
                    {super::notes::render_chips(__scope, state, store)}
                    div { class: "cn-pop-q", "Press to step through must, any of, without. The binder and the timeline follow." }
                    if filters() > 0 {
                        button { class: "tl-link", id: "cn-filter-clear", r#type: "button",
                            onclick: move || {
                                state.notes_filter.set(Default::default());
                                if let Some(el) = pane.find("#cn-filter") {
                                    el.focus();
                                }
                            },
                            "Clear" }
                    }
                }
            }
        }
    }
}

fn legend(__scope: &mut RenderScope) -> NodeHandle {
    rsx! {
        div { class: "cn-key",
            for (stroke, says) in vec![
                (Stroke::Many, "in scenes or events together"),
                (Stroke::Ref, "named with $"),
                (Stroke::Mention, "mentioned with @"),
            ] {
                span { key: {says},
                    svg { class: "cn-bar", width: "26", height: "8", viewBox: "0 0 26 8", aria-hidden: "true",
                        path { class: {stroke.css()}, d: "M3 4L23 4" }
                    }
                    span { {says} }
                }
            }
        }
    }
}

pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let view = state.connections;
    let data = install(state, store);
    let anything = move || !data.project.with(|p| p.web.dots.is_empty());
    let form = Memo::new(move || cl::form(pane_width(state)));
    let now = Memo::new(move || mode(state));
    let head = header(__scope, state, store, pane, data);
    let root = rsx! {
        div {
            class: {move || match form.get() {
                Form::Wide => "cn is-wide",
                Form::Side => "cn is-side",
                Form::List => "cn is-list",
            }},
            id: "connections-pane",
            style: {move || if matches!(pane.view.get(), BookPane::Connections) { "" } else { "display:none;" }},
            {head}
            div { class: "cn-body",
                div {
                    class: "cn-scroll",
                    onkeydown: move |e: &KeyEventData| keys(state, store, pane, data, e),
                    // A press on nothing: nothing is selected.
                    onclick: move || {
                        view.selected.set(None);
                        view.spot.set(None);
                    },
                    if !anything() {
                        p { class: "cn-none", id: "cn-empty",
                            "No notes yet. Add one with the + beside Notes in the binder; name another in it with @ or $, and they are joined here."
                        }
                    }
                    if anything() {
                        div { style: "display:contents;",
                            match now.get() {
                                Mode::One => {one_node(__scope, state, store, pane, data)}
                                Mode::Loose => {loose_node(__scope, state, pane, data)}
                                Mode::Map => {map_node(__scope, state, pane, data)}
                            }
                        }
                    }
                }
                if now.get() == Mode::Map && anything() {
                    div { class: "cn-panel", id: "cn-panel",
                        if panel(data, state).is_empty() {
                            p { class: "cn-dt-p", "Press a note to see what it is joined to." }
                        }
                        for d in panel(data, state) {
                            div { key: {format!("{d:?}")}, {detail_node(__scope, state, store, pane, data, d.clone())} }
                        }
                    }
                }
            }
            if form.get() == Form::Wide && now.get() != Mode::Loose {
                {legend(__scope)}
            }
        }
    };
    let bounds = root.bounds_signal();
    __scope.create_effect(move || {
        let w = bounds.get().width.floor();
        // Zero while the page is hidden.
        if w > 0.0 {
            view.width.set_if_changed(w);
        }
    });
    let was = Cell::new(false);
    __scope.create_effect(move || {
        let on = matches!(pane.view.get(), BookPane::Connections);
        if on && !was.replace(on) {
            rinch_core::untracked(|| {
                returned(state, pane);
                if view.mode.get() == Mode::Map {
                    middle_of_map(state, pane, data);
                }
            });
        }
        was.set(on);
    });
    root
}
