//! The timeline's wide drawing (`design/07-timeline-mockup.html`): events, manuscripts and
//! entities in rows of HTML on one time axis that zooms.
//!
//! Every rule of the drawing is [`super::super::timeline_rows`], host-tested; nothing here
//! decides anything. What this module owns is the wiring:
//!
//! * **The window** ([`TimelineView::window`]): the wheel with Ctrl (or a pinch) zooms at
//!   the pointer, sideways or Shift pans, the background drags, the overview strip and the
//!   keys do both. `None` is the whole story, and stays it as the story grows. Kept on this
//!   device per project ([`remember`]).
//! * **Opening**: a scene opens in the chapter editor, whose back arrow returns here
//!   ([`super::super::scene_nav`]); an event or an entity opens its note, an **exit**
//!   through [`super::notes::open_note_row`]. Several things under one mark spread out
//!   ([`near`]), or are listed when no zoom can part them.
//! * **Dating** something from the tray by dragging it onto the line, and **nesting** an
//!   event by dragging its bar onto another: the note's go through the note editor's own
//!   writes, a scene's through its card's *When*. Each can be undone from its notice.
//!
//! One element per thing drawn, keyed by what it is ([`Item::key`]), so moving the window
//! moves elements and never rebuilds them: an item reads its place from [`Placed`] by key.
//!
//! The phone's list ([`super::timeline_spine`]) is mounted beside this and CSS shows one of
//! them. The header with the Filter and View menus ([`render_header`]) serves both.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use plotweb_common::{Calendar, SpanRule, TimeSpan};
use rinch::prelude::*;
use rinch_core::Drag;
use rinch_core::events::get_click_context;

use crate::binder_model::Opens;
use crate::store::AppStore;

use super::super::BookPane;
use super::super::binder::{self, Undo};
use super::super::ribbon::{self, Nest};
use super::super::scene_nav;
use super::super::stage::{self, How};
use super::super::state::{BookState, PaneState};
use super::super::timeline_layout::{LaneOrder, SceneInput};
use super::super::timeline_rows::{self as tr, Drawing, Item, Kind, Label, Loose, Row, Story, Window};

// ── Its state ────────────────────────────────────────────────────────────────

/// What the timeline remembers while the project is open.
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct TimelineView {
    /// The stretch of time shown; `None`: the whole story.
    pub window: Signal<Option<Window>>,
    /// Sections folded away: `events`, `manuscripts`, `entities`.
    pub folded: Signal<BTreeSet<String>>,
    /// The entity being followed: everything it is not in is dimmed.
    pub follow: Signal<Option<String>>,
    /// The open menu: `filter` or `view`.
    menu: Signal<Option<&'static str>>,
    /// The rows' width in pixels, once measured.
    width: Signal<f32>,
    /// The pointer over the plot, in pixels from its left edge.
    pointer: Signal<Option<f32>>,
    /// What the pointer is on, and where on screen.
    hover: Signal<Option<(Vec<String>, f32, f32)>>,
    /// Scenes no zoom can part, listed: who, and where on screen.
    list: Signal<Option<Listed>>,
    /// The phone list's manuscript; `None`: the whole story.
    pub phone: Signal<Option<String>>,
}

#[derive(Clone, PartialEq, Debug)]
struct Listed {
    ids: Vec<String>,
    /// The mark it hangs from, which takes the keyboard back.
    key: String,
    x: f32,
    y: f32,
}

impl TimelineView {
    pub(in crate::pages::book) fn new() -> Self {
        TimelineView {
            window: Signal::new(None),
            folded: Signal::new(BTreeSet::new()),
            follow: Signal::new(None),
            menu: Signal::new(None),
            width: Signal::new(0.0),
            pointer: Signal::new(None),
            hover: Signal::new(None),
            list: Signal::new(None),
            phone: Signal::new(None),
        }
    }
}

/// What this device keeps of the timeline, per project.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Kept {
    #[serde(default)]
    window: Option<Window>,
    #[serde(default)]
    folded: BTreeSet<String>,
}

fn kept_key(book: &str) -> String {
    format!("plotweb_timeline/{book}")
}

/// Take up the timeline where this device left it, as the page opens.
pub(in crate::pages::book) fn restore(state: BookState) {
    let book = state.bid_signal.get();
    let take = move |text: Option<String>| {
        let Some(kept) = text.and_then(|t| serde_json::from_str::<Kept>(&t).ok()) else { return };
        // Never over what the author has done since the page opened.
        if state.live() && state.timeline.window.get().is_none() && state.timeline.folded.with(|f| f.is_empty()) {
            state.timeline.window.set(kept.window);
            state.timeline.folded.set(kept.folded);
        }
    };
    #[cfg(target_arch = "wasm32")]
    take(
        crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(&kept_key(&book)).ok().flatten()),
    );
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let stored = match crate::local_store::backend().await {
            Ok(backend) => backend.get(&kept_key(&book)).await.ok().flatten(),
            Err(_) => None,
        };
        take(stored.and_then(|bytes| String::from_utf8(bytes).ok()));
    });
}

thread_local! {
    /// Counts the changes [`remember`] is told of: only the last of a run is kept.
    static CHANGES: Cell<u64> = const { Cell::new(0) };
}

/// Keep where the timeline is, once it has stopped moving.
fn remember(state: BookState) {
    let change = CHANGES.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(400, move || {
            if !state.live() || CHANGES.with(Cell::get) != change {
                return;
            }
            let kept = Kept { window: state.timeline.window.get(), folded: state.timeline.folded.get() };
            let (Ok(text), key) = (serde_json::to_string(&kept), kept_key(&state.bid_signal.get())) else { return };
            #[cfg(target_arch = "wasm32")]
            if let Some(s) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
                let _ = s.set_item(&key, &text);
            }
            #[cfg(not(target_arch = "wasm32"))]
            crate::local_store::spawn(async move {
                if let Ok(backend) = crate::local_store::backend().await {
                    let _ = backend.put(&key, text.as_bytes()).await;
                }
            });
        })
    });
}

// ── What is drawn ────────────────────────────────────────────────────────────

/// A drawing, and each of its items by key.
#[derive(Clone, PartialEq, Default)]
struct Placed {
    drawing: Drawing,
    items: HashMap<String, Item>,
}

/// The page's memos: the story once per change of the book or a filter, the drawing once
/// per change of that, the window or the width.
#[derive(Clone, Copy)]
struct Data {
    calendar: Memo<Rc<Calendar>>,
    story: Memo<Rc<Story>>,
    placed: Memo<Rc<Placed>>,
}

impl Data {
    fn story<T>(self, f: impl FnOnce(&Story) -> T) -> T {
        f(&self.story.get())
    }

    fn placed<T>(self, f: impl FnOnce(&Placed) -> T) -> T {
        f(&self.placed.get())
    }
}

thread_local! {
    static DATA: Cell<Option<Data>> = const { Cell::new(None) };
    /// The rows' element, for where the pointer is on the plot.
    static ROWS: RefCell<Option<NodeHandle>> = const { RefCell::new(None) };
}

/// While the timeline is in no pane every memo keeps its last answer and reads nothing
/// else, so typing in a scene recomputes nothing here.
fn on_screen(state: BookState) -> bool {
    state.all_panes().iter().any(|p| matches!(p.view.get(), BookPane::Timeline))
}

fn install(state: BookState, store: AppStore) -> Data {
    fn kept<T: Clone + PartialEq + Default + 'static>(state: BookState, f: impl Fn() -> T + 'static) -> Memo<Rc<T>> {
        let last: RefCell<Rc<T>> = RefCell::default();
        Memo::new(move || {
            if on_screen(state) {
                let next = Rc::new(f());
                *last.borrow_mut() = next;
            }
            last.borrow().clone()
        })
    }
    let calendar = kept(state, move || super::calendar::book_calendar(store));
    let story = kept(state, move || {
        let notes = store.notes.get();
        let filter = state.notes_filter.get();
        let calendar = calendar.get();
        let bid = state.bid_signal.get();
        let shown = super::super::ms_filter::current(state, store);
        store.binder.with(|b| {
            let view = b.as_ref().filter(|v| v.book_id == bid);
            tr::story(&tr::Input {
                notes: &notes,
                filter: &filter,
                calendar: &calendar,
                order: state.timeline_order.get(),
                rule: book_span_rule(store),
                scenes: SceneInput {
                    scenes: view.map_or(&[][..], |v| &v.scenes[..]),
                    manuscripts: view.map_or(&[][..], |v| &v.manuscript_titles[..]),
                    unread: state.timeline_unread.get(),
                    only: shown.active.then_some(&shown.scenes),
                },
            })
        })
    });
    let placed = kept(state, move || {
        let story = story.get();
        let view = state.timeline;
        let window = story.window(view.window.get());
        let width = plot_width(view.width.get());
        let drawing = view.follow.with(|f| tr::draw(&story, &calendar.get(), window, width, f.as_deref()));
        let items = drawing.rows().flat_map(|r| &r.items).map(|i| (i.key.clone(), i.clone())).collect();
        Placed { drawing, items }
    });
    let data = Data { calendar, story, placed };
    DATA.with(|d| d.set(Some(data)));
    data
}

/// The story both drawings read, once the header has been drawn.
pub(super) fn story() -> Option<(Rc<Story>, Rc<Calendar>)> {
    let data = DATA.with(Cell::get)?;
    Some((data.story.get(), data.calendar.get()))
}

/// Room for the row names, by the rows' width: none on a narrow pane, where a row's name
/// sits above it.
fn gutter(width: f32) -> f32 {
    match width {
        w if w < 524.0 => 0.0,
        w if w < 744.0 => 128.0,
        _ => 148.0,
    }
}

fn plot_width(width: f32) -> f32 {
    // Before the first measure: any sensible width, drawn for one frame.
    if width <= 0.0 { 900.0 } else { (width - gutter(width)).max(80.0) }
}

/// The project's span rule: its own, or auto-fit.
pub(in crate::pages::book) fn book_span_rule(store: AppStore) -> SpanRule {
    SpanRule::effective(store.current_book.get().and_then(|b| b.span_rule))
}

/// Whether the project has any scene.
pub(in crate::pages::book) fn has_scenes(state: BookState, store: AppStore) -> bool {
    let bid = state.bid_signal.get();
    store.binder.with(|b| b.as_ref().is_some_and(|v| v.book_id == bid && !v.scenes.is_empty()))
}

/// The scene the focused pane's editor last held in scene mode: its tick is outlined, and
/// "now" runs through every row at it (a note opened in that pane since does not take it
/// away).
///
/// With split panes on, any scene a pane shows: the timeline is beside them, and follows
/// the one being written (§3.3).
pub(in crate::pages::book) fn is_open_scene(state: BookState, id: &str) -> bool {
    if state.split {
        return state.all_panes().iter().any(|p| p.view.with(|v| matches!(v, BookPane::Editor(s) if s == id)));
    }
    state.focused().scene_loaded.get().as_deref() == Some(id)
}

// ── Moving the window ────────────────────────────────────────────────────────

fn go(state: BookState, story: &Story, window: Window) {
    let view = state.timeline;
    let whole = story.shows(window, &story.presets[0]);
    view.window.set((!whole).then_some(window));
    view.hover.set(None);
    remember(state);
}

fn now_showing(data: Data) -> (Rc<Story>, Window) {
    rinch_core::untracked(|| (data.story.get(), data.placed.get().drawing.window))
}

fn zoom(state: BookState, data: Data, factor: f64, share: f64) {
    let (story, window) = now_showing(data);
    go(state, &story, story.zoom(window, factor, share));
}

fn pan(state: BookState, data: Data, share: f64) {
    let (story, window) = now_showing(data);
    go(state, &story, story.pan(window, share));
}

const IN: f64 = 0.625;
const OUT: f64 = 1.6;

/// Bring the moment of scene `id` into the window, if it is not comfortably there.
pub(in crate::pages::book) fn show_scene(state: BookState, id: &str) {
    let Some(data) = DATA.with(Cell::get).filter(|d| d.placed.is_alive()) else { return };
    let (story, window) = now_showing(data);
    if let Some(scene) = story.scene(id) {
        let next = story.focus(&data.calendar.get(), window, scene.start);
        if next != window {
            go(state, &story, next);
        }
    }
}

/// Where the plot starts on screen.
fn plot_left(state: BookState) -> Option<f32> {
    let rows = ROWS.with(|r| r.borrow().clone())?.bounding_rect()?;
    Some(rows.x + gutter(state.timeline.width.get()))
}

fn wheel(state: BookState, data: Data, w: &rinch_core::WheelEvent) -> bool {
    let width = data.placed.get().drawing.width as f64;
    if w.modifiers.ctrl || w.modifiers.meta {
        let share = plot_left(state).map_or(0.5, |left| ((w.x - left) as f64 / width).clamp(0.0, 1.0));
        zoom(state, data, (w.delta_y as f64 * 0.004).exp(), share);
        return true;
    }
    let sideways = if w.modifiers.shift && w.delta_x == 0.0 { w.delta_y } else { w.delta_x };
    if w.modifiers.shift || w.delta_x.abs() > w.delta_y.abs() {
        pan(state, data, sideways as f64 / width);
        return true;
    }
    // Up and down scrolls the page, as everywhere.
    false
}

fn keys(state: BookState, data: Data, e: &KeyEventData) -> bool {
    if e.ctrl || e.meta || e.alt {
        return false;
    }
    match e.key.as_str() {
        "+" | "=" => zoom(state, data, IN, 0.5),
        "-" | "_" => zoom(state, data, OUT, 0.5),
        "0" => {
            let (story, _) = now_showing(data);
            go(state, &story, story.full);
        }
        "ArrowLeft" => pan(state, data, -0.15),
        "ArrowRight" => pan(state, data, 0.15),
        _ => return false,
    }
    true
}

/// A press in the pane, which focuses it: the nearest press handler is the only one that
/// hears a press, so each here says so itself.
fn pressed(state: BookState, pane: PaneState) {
    if state.split {
        stage::pressed_in(state, pane);
    }
    state.timeline.hover.set(None);
}

/// A press on a row's background: dragging it moves the window with the pointer.
fn grab(state: BookState, data: Data, pane: PaneState) {
    pressed(state, pane);
    let (story, from) = now_showing(data);
    let width = data.placed.get().drawing.width as f64;
    let start = get_click_context().mouse_x;
    let moved = Cell::new(false);
    Drag::absolute()
        .on_move(move |x, _| {
            // A press that hardly moves is a press.
            if !moved.get() && (x - start).abs() < 4.0 {
                return;
            }
            moved.set(true);
            state.timeline.pointer.set(None);
            go(state, &story, story.pan(from, (start - x) as f64 / width));
        })
        .start();
}

// ── Opening ──────────────────────────────────────────────────────────────────

/// Open a note from the timeline. An exit: see the module header.
pub(super) fn open_note(state: BookState, store: AppStore, id: &str, how: How) {
    let view = crate::panes_model::View::Node(id.to_string());
    let Some(pane) = stage::place(state, store, &view, how) else { return };
    pane.note_return.set(BookPane::Timeline);
    super::notes::open_note_row(state, store, pane, id.to_string());
}

/// What a press on an item does: one thing opens, several are brought apart.
fn open_item(state: BookState, store: AppStore, data: Data, item: &Item, how: How) {
    state.timeline.hover.set(None);
    let is_scene = rinch_core::untracked(|| data.story.get().scene(&item.ids[0]).is_some());
    match &item.ids[..] {
        [id] if is_scene => scene_nav::open_from_timeline(state, store, id, how),
        [id] => open_note(state, store, id, how),
        _ => near(state, data, item),
    }
}

/// Zoom to several things until they can be told apart; list them when nothing can.
fn near(state: BookState, data: Data, item: &Item) {
    let (story, _) = now_showing(data);
    let first = item.ids[0].clone();
    if let Some(window) = story.spread(&item.ids, data.placed.get().drawing.width) {
        go(state, &story, window);
        // The number pressed is gone: the keyboard goes to the first thing it held.
        scene_nav::focus_once_drawn(state, move || {
            scene_nav::focus_in_timeline(&format!(".tl-rows [data-key$=\":{first}\"]"))
        });
        return;
    }
    // Under its mark, which is where the keyboard (or the pointer) is.
    let key = item.key.clone();
    let at = scene_nav::timeline_rect(&format!("[data-key=\"{key}\"]"));
    let (x, y) = at.map_or((0.0, 0.0), |r| (r.x, r.y + r.height));
    state.timeline.list.set(Some(Listed { ids: item.ids.clone(), key, x, y }));
    scene_nav::focus_once_drawn(state, || scene_nav::focus_in_timeline(".tl-more-list .tl-more-item"));
}

fn close_list(state: BookState) {
    let Some(list) = state.timeline.list.get() else { return };
    state.timeline.list.set(None);
    let selector = format!("[data-key=\"{}\"]", list.key);
    scene_nav::focus_once_drawn(state, move || scene_nav::focus_in_timeline(&selector));
}

// ── Dating something from the tray ───────────────────────────────────────────

fn drop_point(state: BookState, data: Data) -> Option<plotweb_common::TimePoint> {
    let px = state.timeline_drop.get()?;
    Some(data.placed.get().drawing.drop_at(&data.calendar.get(), px))
}

/// Date the dragged thing where it was dropped.
fn drop_on_line(state: BookState, store: AppStore, data: Data) {
    let (dragged, point) = (state.timeline_dragging.get(), drop_point(state, data));
    // Ended here, not in `ondragend`: the write takes the thing out of the tray, and the
    // drag's source, with the handler that would have ended the drag, goes with it.
    state.timeline_drop.set(None);
    state.timeline_dragging.set(None);
    state.ghost_visible.set(false);
    let (Some(id), Some(point)) = (dragged, point) else { return };
    let Some(what) = data.story.get().loose.iter().find(|l| l.id == id).cloned() else { return };
    let when = data.calendar.get().format_point(&point);
    // Only the date: a relation it already has ("after the siege") is the author's and
    // stays; a time may hold both.
    let undo = if what.scene {
        if !set_scene_when(state, &id, Some(TimeSpan::at(point))) {
            return;
        }
        Undo::SceneWhen { id, was: None }
    } else {
        let bid = state.bid_signal.get();
        super::note_editor::write_note_time(store, &bid, &id, Some(Some(TimeSpan::at(point))), None);
        Undo::NoteWhen { id, was: None }
    };
    binder::toast(state, format!("\u{201c}{}\u{201d} is now {when}.", what.title), Some(undo));
}

/// Write a scene's date on its card.
pub(in crate::pages::book) fn set_scene_when(state: BookState, id: &str, span: Option<TimeSpan>) -> bool {
    let patch = plotweb_crdt::project::card::CardPatch { span: Some(span), ..Default::default() };
    crate::local_project::set_card(&state.bid_signal.get(), id, patch)
}

fn follow_ghost(state: BookState) {
    let at = get_click_context();
    state.ghost_pos.set((at.mouse_x, at.mouse_y));
}

fn lift(state: BookState, title: &str, color: &str) {
    // The desktop would draw a picture of the thing itself, over the words that say what
    // the drop does.
    rinch_core::suppress_drag_ghost();
    state.timeline.hover.set(None);
    state.ghost_label.set(title.to_string());
    state.ghost_color.set(color.to_string());
    state.ghost_visible.set(true);
}

// ── Nesting an event ─────────────────────────────────────────────────────────

/// What dropping the dragged event onto `target` (`None`: the empty row) would do. Asked
/// of the parents as stored, loops and all.
fn nest_for(state: BookState, store: AppStore, target: Option<&str>) -> Option<Nest> {
    let dragged = state.ribbon_dragging.get()?;
    let raw: HashMap<String, String> =
        store.notes.with(|n| n.iter().filter_map(|n| Some((n.id.clone(), n.event_parent.clone()?))).collect());
    Some(ribbon::nest_drop(&raw, &dragged, target))
}

fn note_title(store: AppStore, id: &str) -> String {
    store.notes.with(|n| n.iter().find(|n| n.id == id).map(|n| n.title.clone())).unwrap_or_default()
}

/// The drag is over `target`: the ghost says what a drop there does.
fn nest_over(state: BookState, store: AppStore, target: Option<String>) {
    if state.ribbon_dragging.get().is_none() || state.ribbon_over.get().as_ref() == Some(&target) {
        return;
    }
    let dragged = state.ribbon_dragging.get().unwrap_or_default();
    state.ghost_label.set(match nest_for(state, store, target.as_deref()) {
        Some(Nest::Under(p)) => format!("Put inside \u{201c}{}\u{201d}", note_title(store, &p)),
        Some(Nest::Out) => "Take out".to_string(),
        Some(Nest::Refused) => "Cannot go here".to_string(),
        _ => note_title(store, &dragged),
    });
    state.ribbon_over.set(Some(target));
}

fn end_nest(state: BookState) {
    state.ribbon_dragging.set(None);
    state.ribbon_over.set(None);
    state.ghost_visible.set(false);
}

/// Drop the dragged event onto `target`: put it inside, take it out, or say why not.
fn drop_nest(state: BookState, store: AppStore, target: Option<String>) {
    let Some(id) = state.ribbon_dragging.get() else { return };
    let decision = nest_for(state, store, target.as_deref());
    // Ended here, not in `ondragend`, as [`drop_on_line`]'s.
    end_nest(state);
    let was = store.notes.with(|n| n.iter().find(|n| n.id == id).and_then(|n| n.event_parent.clone()));
    let title = note_title(store, &id);
    let bid = state.bid_signal.get();
    let undo = Some(Undo::EventParent { id: id.clone(), was });
    match decision {
        Some(Nest::Under(parent)) => {
            let into = note_title(store, &parent);
            super::note_editor::write_event_parent(store, &bid, &id, Some(parent));
            let said = format!("\u{201c}{title}\u{201d} is now part of \u{201c}{into}\u{201d}. Its own dates stay as typed.");
            binder::toast(state, said, undo);
        }
        Some(Nest::Out) => {
            super::note_editor::write_event_parent(store, &bid, &id, None);
            binder::toast(state, format!("\u{201c}{title}\u{201d} stands on its own."), undo);
        }
        Some(Nest::Refused) => {
            let into = target.map(|t| note_title(store, &t)).unwrap_or_default();
            binder::toast(state, format!("\u{201c}{into}\u{201d} is already inside \u{201c}{title}\u{201d}."), None);
        }
        Some(Nest::Unchanged) | None => {}
    }
}

// ── The items ────────────────────────────────────────────────────────────────

pub(super) fn tone_class(tone: Option<usize>) -> String {
    tone.map_or("is-cut".to_string(), |t| format!("tone-{t}"))
}

/// Half of a tick's target to the left of the tick itself.
const TICK_AIR: f32 = 7.0;

/// An item's box. A tick's is wider than the tick, to be pressed.
fn item_style(i: &Item) -> String {
    let (x, w) = if i.kind == Kind::Scene { (i.x - TICK_AIR, i.w + 2.0 * TICK_AIR) } else { (i.x, i.w) };
    format!("left:{x:.1}px;top:{:.1}px;width:{w:.1}px;height:{:.1}px;", i.y, i.h)
}

fn item_class(i: &Item) -> String {
    let kind = match i.kind {
        Kind::Event => "tl-event",
        Kind::Holds => "tl-contain",
        Kind::Scene => "tl-hit-scene",
        Kind::Count => "tl-count",
        Kind::Band => "tl-band",
        Kind::Life => "tl-life",
        Kind::EventMark => "tl-mark is-event",
        Kind::SceneMark => "tl-mark is-scene",
    };
    let tone = match i.kind {
        Kind::Scene | Kind::Count | Kind::Band | Kind::SceneMark => i.tone.map_or(String::new(), |t| format!(" tone-{t}")),
        _ => String::new(),
    };
    let label = match i.label {
        Label::None => "",
        Label::Inside => " lbl-in",
        Label::Right => " lbl-right",
        Label::Left => " lbl-left",
    };
    let several = if i.ids.len() > 1 { " is-several" } else { "" };
    let extra = if i.class.is_empty() { String::new() } else { format!(" {}", i.class) };
    format!("tl-item {kind}{tone}{label}{several}{extra}")
}

/// Read item `key` as it is drawn now; `f`'s empty answer once it is not.
fn look<T: Default>(data: Data, key: &str, f: impl FnOnce(&Item) -> T) -> T {
    data.placed(|p| p.items.get(key).map(f)).unwrap_or_default()
}

fn item_node(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, pane: PaneState, item: Item) -> NodeHandle {
    let key = item.key.clone();
    let [k_class, k_style] = std::array::from_fn(|_| item.key.clone());
    // Nothing to press or read: the tint, the box round what an event holds, a life.
    if matches!(item.kind, Kind::Holds | Kind::Life | Kind::Band) {
        let id = item.ids.first().cloned().unwrap_or_default();
        return rsx! {
            div {
                class: {move || look(data, &k_class, item_class)},
                style: {move || look(data, &k_style, item_style)},
                data-id: {id.clone()},
                aria-hidden: "true",
            }
        };
    }
    let kind = item.kind;
    let id = item.ids[0].clone();
    let [on_id, drag_id, enter_id, leave_id, drop_id] = std::array::from_fn(|_| id.clone());
    let [k_aria, k_text, k_room, k_ids, k_open, k_keyed, k_hover] = std::array::from_fn(|_| item.key.clone());
    let title = item.text.clone();
    let ghost = item.text.clone();
    let named = matches!(kind, Kind::Event | Kind::Scene | Kind::Count);
    // What it is just now, beyond what the drawing says: open in a pane, or, over an event
    // while another is dragged, what a drop does.
    let now = Memo::new(move || {
        let on = match kind {
            Kind::Scene => is_open_scene(state, &on_id),
            Kind::Event => state.notes_selected.get().as_deref() == Some(on_id.as_str()),
            _ => false,
        };
        if on {
            return " is-on";
        }
        if kind != Kind::Event || state.ribbon_over.get() != Some(Some(on_id.clone())) {
            return "";
        }
        match nest_for(state, store, Some(&on_id)) {
            Some(Nest::Under(_)) => " is-drop-into",
            Some(Nest::Refused) => " is-drop-refused",
            _ => "",
        }
    });
    rsx! {
        div {
            class: {move || {
                let base = look(data, &k_class, item_class);
                format!("{base}{}", now.get())
            }},
            style: {move || look(data, &k_style, item_style)},
            data-key: {key.clone()},
            data-id: {id.clone()},
            data-ids: {move || look(data, &k_ids, |i| i.ids.join(" "))},
            data-title: {title.clone()},
            role: "button",
            tabindex: "0",
            aria-label: {move || look(data, &k_aria, |i| i.aria.clone())},
            onmousedown: move || pressed(state, pane),
            onclick: move || {
                if let Some(i) = look(data, &k_open, |i| Some(i.clone())) {
                    open_item(state, store, data, &i, How::pressed());
                }
            },
            onkeydown: move |e: &KeyEventData| {
                if e.key != "Enter" && !e.is_space() {
                    return false;
                }
                if let Some(i) = look(data, &k_keyed, |i| Some(i.clone())) {
                    open_item(state, store, data, &i, How::keyed(e));
                }
                true
            },
            onmouseenter: move || {
                if state.ghost_visible.get() {
                    return;
                }
                let at = get_click_context();
                state.timeline.hover.set(look(data, &k_hover, |i| Some((i.ids.clone(), at.mouse_x, at.mouse_y))));
            },
            onmouseleave: move || state.timeline.hover.set(None),
            // An event is dragged onto another, or onto the empty row; with split panes
            // on, a scene onto a pane (§5.2). Nothing else is dragged, so its press opens
            // at once.
            draggable: if kind == Kind::Event || (kind == Kind::Scene && state.split) { "true" } else { "false" },
            ondragstart: move || {
                if kind == Kind::Event {
                    state.ribbon_dragging.set(Some(drag_id.clone()));
                    state.ribbon_over.set(None);
                    lift(state, &ghost, "orange");
                } else {
                    state.timeline.hover.set(None);
                    stage::drag_started(state, &drag_id, Opens::Chapter);
                }
            },
            ondragmove: move || {
                if kind == Kind::Event {
                    follow_ghost(state);
                }
            },
            ondragend: move || if kind == Kind::Event { end_nest(state) } else { stage::drag_ended(state) },
            ondragover: move || {
                if kind == Kind::Event {
                    nest_over(state, store, Some(enter_id.clone()));
                }
            },
            ondragleave: move || {
                if state.ribbon_over.get() == Some(Some(leave_id.clone())) {
                    state.ribbon_over.set(None);
                }
            },
            ondrop: move || drop_nest(state, store, Some(drop_id.clone())),
            if named {
                span {
                    class: "tl-lbl",
                    style: {move || look(data, &k_room, |i| i.room.map_or(String::new(), |r| format!("max-width:{r:.0}px;")))},
                    {move || look(data, &k_text, |i| if i.label == Label::None { String::new() } else { i.text.clone() })}
                }
            }
            if kind != Kind::Event && kind != Kind::Count {
                span { class: "tl-in", aria-hidden: "true" }
            }
        }
    }
}

// ── The rows ─────────────────────────────────────────────────────────────────

/// Which row a [`row_node`] draws, by what it is rather than where: it stays the same
/// element as rows come and go around it.
#[derive(Clone, PartialEq)]
enum Which {
    Events,
    Manuscript(String),
    Entity(String),
}

impl Which {
    fn key(&self) -> String {
        match self {
            Which::Events => "events".to_string(),
            Which::Manuscript(id) => format!("m/{id}"),
            Which::Entity(id) => format!("e/{id}"),
        }
    }

    fn read<T: Default>(&self, data: Data, f: impl FnOnce(&Row) -> T) -> T {
        data.placed(|p| {
                let d = &p.drawing;
                match self {
                    Which::Events => d.events.as_ref(),
                    Which::Manuscript(id) => d.manuscripts.iter().find(|r| r.id == *id),
                    Which::Entity(id) => d.entities.iter().find(|r| r.id == *id),
                }
                .map(f)
            })
            .unwrap_or_default()
    }
}

/// The ruler's lines, as one background-free list: every row draws the same ones.
fn grid(data: Data) -> Vec<(String, bool)> {
    data.placed(|p| p.drawing.ruler.iter().map(|t| (format!("{:.1}", t.x), t.major)).collect())
}

fn row_node(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, pane: PaneState, which: Which) -> NodeHandle {
    let [w_class, w_height, w_items, w_bare] = std::array::from_fn(|_| which.clone());
    let is_events = which == Which::Events;
    let entity = match &which {
        Which::Entity(id) => Some(id.clone()),
        _ => None,
    };
    let is_entity = entity.is_some();
    let plot = rsx! {
        div {
            class: "tl-plot",
            style: {move || {
                let h = w_height.read(data, |r| r.height);
                format!("height:{h:.0}px;")
            }},
            onmousedown: move || grab(state, data, pane),
            for (x, major) in grid(data) {
                i { key: {x.clone()}, class: {if major { "tl-line is-major" } else { "tl-line" }}, style: {format!("left:{x}px;")} }
            }
            for item in w_items.read(data, |r| r.items.clone()) {
                div { key: {item.key.clone()}, style: "display:contents;",
                    {item_node(__scope, state, store, data, pane, item.clone())}
                }
            }
            if w_bare.read(data, |r| r.bare) {
                span { class: "tl-bare", "not named anywhere dated" }
            }
            if is_entity {
                {age_node(__scope, state, data, entity.clone().unwrap_or_default())}
            }
        }
    };
    if is_events {
        plot.set_attribute("id", "tl-ribbon-drop");
    }
    let name = match &which {
        Which::Events => rsx! { div { class: "tl-name" } },
        Which::Manuscript(id) => ms_name(__scope, state, store, data, id.clone()),
        Which::Entity(id) => entity_name(__scope, state, store, data, id.clone()),
    };
    rsx! {
        div {
            class: {move || {
                let muted = w_class.read(data, |r| r.muted);
                let out = is_events && state.ribbon_over.get() == Some(None) && nest_for(state, store, None) == Some(Nest::Out);
                format!("tl-row{}{}", if muted { " is-muted" } else { "" }, if out { " is-drop-out" } else { "" })
            }},
            // The events' empty row takes an event out of whatever it is in.
            ondragover: move || {
                if is_events {
                    nest_over(state, store, None);
                }
            },
            ondragleave: move || {
                if state.ribbon_over.get() == Some(None) {
                    state.ribbon_over.set(None);
                }
            },
            ondrop: move || {
                if is_events {
                    drop_nest(state, store, None);
                }
            },
            {name}
            {plot}
        }
    }
}

/// How old someone is under the pointer, beside it.
fn age_node(__scope: &mut RenderScope, state: BookState, data: Data, id: String) -> NodeHandle {
    let said = Memo::new(move || {
        let px = state.timeline.pointer.get()?;
        let life = data.story(|s| s.entities.iter().find(|e| e.id == id).and_then(|e| e.life))?;
        data.placed(|p| p.drawing.age_at(&data.calendar.get(), life, px))
    });
    rsx! {
        span {
            class: "tl-age",
            aria-hidden: "true",
            style: {move || {
                let Some(px) = state.timeline.pointer.get().filter(|_| said.get().is_some()) else {
                    return "display:none;".to_string();
                };
                let w = data.placed(|p| p.drawing.width);
                // On the other side of the pointer near the right edge.
                if px + 64.0 > w { format!("right:{:.0}px;", w - px + 6.0) } else { format!("left:{:.0}px;", px + 6.0) }
            }},
            {move || said.get().unwrap_or_default()}
        }
    }
}

fn ms_name(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, id: String) -> NodeHandle {
    let row = Which::Manuscript(id.clone());
    let w_title = row.clone();
    if id.is_empty() {
        return rsx! { div { class: "tl-name is-cut", span { class: "tl-name-t", "Cut" } } };
    }
    let (a, b, dot) = (id.clone(), id.clone(), id.clone());
    rsx! {
        div { class: "tl-name",
            div {
                class: "tl-ms-name tl-name-b",
                data-id: {id.clone()},
                role: "button",
                tabindex: "0",
                aria-label: {move || {
                    let title = row.read(data, |r| r.title.clone());
                    format!("Open the manuscript {title}")
                }},
                onclick: move || binder::open_row(state, store, &a, Opens::Manuscript, How::pressed()),
                onkeydown: move |e: &KeyEventData| {
                    if e.key == "Enter" || e.is_space() {
                        binder::open_row(state, store, &b, Opens::Manuscript, How::keyed(e));
                        return true;
                    }
                    false
                },
                span {
                    class: {move || {
                        let tone = data.story(|s| s.manuscripts.iter().find(|m| m.id.as_deref() == Some(dot.as_str())).and_then(|m| m.tone));
                        format!("tl-dot {}", tone_class(tone))
                    }},
                    aria-hidden: "true",
                }
                span { class: "tl-name-t", {move || w_title.read(data, |r| r.title.clone())} }
            }
        }
    }
}

fn entity_name(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, id: String) -> NodeHandle {
    let row = Which::Entity(id.clone());
    let title = Memo::new(move || row.read(data, |r| r.title.clone()));
    let [f_on, f_click, f_key, open_a, open_b, data_id] = std::array::from_fn(|_| id.clone());
    let follow = state.timeline.follow;
    let toggle = move |id: &str| {
        let on = follow.get().as_deref() == Some(id);
        follow.set((!on).then(|| id.to_string()));
    };
    rsx! {
        div { class: "tl-name", data-id: {data_id.clone()},
            div {
                class: "tl-follow",
                role: "button",
                tabindex: "0",
                aria-pressed: {move || (follow.get().as_deref() == Some(f_on.as_str())).to_string()},
                aria-label: {move || format!("Follow {}", title.get())},
                title: "Follow: dim everything they are not in",
                onclick: move || toggle(&f_click),
                onkeydown: move |e: &KeyEventData| {
                    if e.key == "Enter" || e.is_space() {
                        toggle(&f_key);
                        return true;
                    }
                    false
                },
                span { class: "tl-follow-o", aria-hidden: "true" }
            }
            div {
                class: "tl-entity-name tl-name-b",
                role: "button",
                tabindex: "0",
                aria-label: {move || format!("Open {}", title.get())},
                onclick: move || open_note(state, store, &open_a, How::pressed()),
                onkeydown: move |e: &KeyEventData| {
                    if e.key == "Enter" || e.is_space() {
                        open_note(state, store, &open_b, How::keyed(e));
                        return true;
                    }
                    false
                },
                span { class: "tl-name-t", {move || title.get()} }
            }
        }
    }
}

/// A section's head: its name and count, and a press folds it away.
fn head_node(
    __scope: &mut RenderScope,
    state: BookState,
    id: &'static str,
    name: impl Fn() -> &'static str + 'static,
    count: impl Fn() -> String + 'static,
) -> NodeHandle {
    let name = Memo::new(name);
    let count = Memo::new(count);
    let folded = state.timeline.folded;
    let is_folded = move || folded.with(|f| f.contains(id));
    let toggle = move || {
        folded.update(|f| {
            if !f.remove(id) {
                f.insert(id.to_string());
            }
        });
        remember(state);
    };
    rsx! {
        div {
            class: "tl-head",
            id: {format!("tl-head-{id}")},
            role: "button",
            tabindex: "0",
            aria-expanded: {move || (!is_folded()).to_string()},
            onclick: toggle,
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    toggle();
                    return true;
                }
                false
            },
            span { class: "tl-fold", aria-hidden: "true", {move || if is_folded() { "\u{25b8}" } else { "\u{25be}" }} }
            span { class: "tl-head-t", {move || name.get()} }
            span { class: "tl-status", {move || count.get()} }
        }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn scenes_count(data: Data) -> String {
    data.story(|s| {
        if s.scenes_drawn == s.scenes_all {
            plural(s.scenes_all, "scene", "scenes")
        } else {
            format!("{} of {}", s.scenes_drawn, plural(s.scenes_all, "scene", "scenes"))
        }
    })
}

// ── The overview strip ───────────────────────────────────────────────────────

/// The whole story in one strip, with the window over it: drag the window or one of its
/// edges, or press elsewhere to go there.
fn overview_node(__scope: &mut RenderScope, state: BookState, data: Data, pane: PaneState) -> NodeHandle {
    // How far a pixel of the strip is, and the window as the drag starts.
    let grip = move |left: bool, right: bool| {
        pressed(state, pane);
        let (story, from) = now_showing(data);
        let per = (story.full.1 - story.full.0) / data.placed.get().drawing.width as f64;
        let start = get_click_context().mouse_x;
        Drag::absolute()
            .on_move(move |x, _| {
                let by = (x - start) as f64 * per;
                let next = (
                    if left { (from.0 + by).min(from.1 - story.min) } else { from.0 },
                    if right { (from.1 + by).max(from.0 + story.min) } else { from.1 },
                );
                go(state, &story, story.window(Some(next)));
            })
            .start();
    };
    let jump = move || {
        pressed(state, pane);
        let at = get_click_context();
        if at.element_width <= 0.0 {
            return;
        }
        let (story, now) = now_showing(data);
        let share = ((at.mouse_x - at.element_x) / at.element_width).clamp(0.0, 1.0) as f64;
        let middle = story.full.0 + (story.full.1 - story.full.0) * share;
        let half = (now.1 - now.0) / 2.0;
        go(state, &story, story.window(Some((middle - half, middle + half))));
    };
    let place = move || {
        let full = data.story(|s| s.full);
        let now = data.placed(|p| p.drawing.window);
        let share = |t: f64| ((t - full.0) / (full.1 - full.0) * 100.0).clamp(0.0, 100.0);
        let (a, b) = (share(now.0), share(now.1));
        format!("left:{a:.2}%;width:{:.2}%;", b - a)
    };
    rsx! {
        div { class: "tl-row tl-overview", id: "tl-overview",
            div { class: "tl-name", span { class: "tl-name-t", "Whole story" } }
            div { class: "tl-plot", onmousedown: jump,
                for (i, m) in data.story(|s| s.overview.clone()).into_iter().enumerate() {
                    i {
                        key: {format!("{i}|{m:?}")},
                        class: {format!("tl-mini {}", m.tone.map_or("is-event".to_string(), |t| format!("tone-{t}")))},
                        style: {format!("left:{:.2}%;top:{}px;width:{:.2}%;height:{}px;", m.left, m.top, m.width, m.height)},
                    }
                }
                div { class: "tl-win", id: "tl-window", style: {move || place()}, onmousedown: move || grip(true, true),
                    div { class: "tl-win-edge is-left", onmousedown: move || grip(true, false) }
                    div { class: "tl-win-edge is-right", onmousedown: move || grip(false, true) }
                }
            }
        }
    }
}

// ── The tray ─────────────────────────────────────────────────────────────────

fn loose_node(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, l: Loose) -> NodeHandle {
    let (scene, tone) = (l.scene, l.tone);
    let [id, drag_id, open_a, open_b] = std::array::from_fn(|_| l.id.clone());
    let [title, text, ghost] = std::array::from_fn(|_| l.title.clone());
    let why = l.why.clone();
    let aria = format!("{} {}, {}", if scene { "Open scene:" } else { "Open" }, l.title, l.why);
    let open = move |id: &str, how: How| {
        if scene {
            scene_nav::open_from_timeline(state, store, id, how);
        } else {
            open_note(state, store, id, how);
        }
    };
    let color = match (scene, tone) {
        (true, Some(1)) => "violet",
        (true, Some(2)) => "blue",
        (true, Some(3)) => "pink",
        (true, _) => "teal",
        _ => "orange",
    };
    rsx! {
        div {
            class: {format!("tl-held {}", if scene { tone_class(tone) } else { "is-note".to_string() })},
            data-id: {id.clone()},
            data-title: {title.clone()},
            role: "button",
            tabindex: "0",
            aria-label: {aria.clone()},
            draggable: "true",
            onmousedown: move || pressed(state, pane),
            ondragstart: move || {
                state.timeline_dragging.set(Some(drag_id.clone()));
                state.timeline_drop.set(None);
                lift(state, &ghost, color);
            },
            ondragmove: move || follow_ghost(state),
            ondragend: move || {
                state.timeline_dragging.set(None);
                state.timeline_drop.set(None);
                state.ghost_visible.set(false);
            },
            onclick: move || open(&open_a, How::pressed()),
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    open(&open_b, How::keyed(e));
                    return true;
                }
                false
            },
            span { class: "tl-held-title", {text.clone()} }
            span { class: "tl-held-why", {why.clone()} }
        }
    }
}

/// Over the plots while something from the tray is dragged: where it is dropped is when it
/// happens.
fn drop_node(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data) -> NodeHandle {
    let titled = move |px: Option<f32>| {
        let id = state.timeline_dragging.get().unwrap_or_default();
        let title = data.story(|s| s.loose.iter().find(|l| l.id == id).map(|l| l.title.clone())).unwrap_or_default();
        state.timeline_drop.set(px);
        match drop_point(state, data) {
            Some(p) => state.ghost_label.set(format!("{title} \u{b7} {}", data.calendar.get().format_point(&p))),
            None => state.ghost_label.set(title),
        }
    };
    let guide = move || {
        let x = drop_point(state, data).map(|p| data.placed(|d| d.drawing.x_of(p.tick)));
        x.map_or("display:none;".to_string(), |x| format!("left:{:.1}px;", x.max(0.0)))
    };
    rsx! {
        div {
            class: "tl-drop is-armed",
            id: "tl-drop",
            style: {move || format!("left:{:.0}px;", gutter(state.timeline.width.get()))},
            ondragover: move || {
                let at = get_click_context();
                titled(Some(at.mouse_x - at.element_x));
            },
            ondragleave: move || titled(None),
            ondrop: move || drop_on_line(state, store, data),
            div { class: "tl-drop-guide", style: {move || guide()} }
        }
    }
}

// ── What floats: the hover card, and the list of scenes on one moment ────────

/// `left`/`top` for something `w` by `h` beside a point on screen, kept on screen.
fn beside(x: f32, y: f32, w: f32, h: f32) -> String {
    let at = get_click_context();
    let (vw, vh) = (at.viewport_width.max(320.0), at.viewport_height.max(240.0));
    let left = if x + w > vw { (x - w - 14.0).max(8.0) } else { x };
    let top = if y + h > vh { (y - h - 14.0).max(8.0) } else { y };
    format!("left:{left:.0}px;top:{top:.0}px;")
}

fn tip_node(__scope: &mut RenderScope, x: f32, y: f32, tip: tr::Tip) -> NodeHandle {
    let (title, body, below) = (tip.title.clone(), tip.body.clone(), tip.below.clone());
    let (has_body, has_below) = (!body.is_empty(), !below.is_empty());
    let style = beside(x + 14.0, y + 16.0, 290.0, 130.0);
    rsx! {
        div { class: "tl-tip", id: "tl-tip", aria-hidden: "true", style: {style.clone()},
            b { {title.clone()} }
            for line in tip.above.clone() {
                div { key: {line.clone()}, class: "tl-tip-q", {line.clone()} }
            }
            if has_body {
                div { class: "tl-tip-b", {body.clone()} }
            }
            if has_below {
                div { class: "tl-tip-q", {below.clone()} }
            }
        }
    }
}

fn list_node(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, list: Listed) -> NodeHandle {
    let n = list.ids.len();
    let what = if data.story(|s| s.scene(&list.ids[0]).is_some()) { "scenes" } else { "events" };
    let heading = format!("{n} {what} at the same time");
    let label = heading.clone();
    let style = beside(list.x, list.y + 4.0, 260.0, (48.0 + 30.0 * n as f32).min(320.0));
    // A press anywhere else closes it.
    let backdrop = rsx! { div { class: "tl-more-backdrop", onclick: move || state.timeline.list.set(None) } };
    backdrop.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
    let box_ = rsx! {
        div {
            class: "tl-more-list",
            id: "tl-more-list",
            role: "dialog",
            aria-label: {label.clone()},
            style: {style.clone()},
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Escape" {
                    close_list(state);
                    return true;
                }
                false
            },
            div { class: "tl-more-head",
                span { {heading.clone()} }
                button {
                    class: "tl-more-x",
                    aria-label: "Close the list",
                    onclick: move || close_list(state),
                    // The keyboard stays in the list, a dialog: from its first control back
                    // to its last entry, and from that on to its first.
                    onkeydown: move |e: &KeyEventData| {
                        e.key == "Tab" && e.shift && scene_nav::focus_in_timeline(".tl-more-item[data-last]")
                    },
                    "\u{2715}"
                }
            }
            ul { class: "tl-more-items",
                for (i, id) in list.ids.clone().into_iter().enumerate() {
                    li { key: {id.clone()},
                        {list_item(__scope, state, store, data, id.clone(), i + 1 == n)}
                    }
                }
            }
        }
    };
    rsx! {
        Fragment {
            {backdrop}
            {box_}
        }
    }
}

fn list_item(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data, id: String, last: bool) -> NodeHandle {
    let (title, scene) = data.story(|s| (s.title_of(&id), s.scene(&id).is_some()));
    let shown = id.clone();
    let item = rsx! {
        button {
            class: "tl-more-item",
            data-id: {shown.clone()},
            onclick: move || {
                state.timeline.list.set(None);
                if scene {
                    scene_nav::open_from_timeline(state, store, &id, How::pressed());
                } else {
                    open_note(state, store, &id, How::pressed());
                }
            },
            onkeydown: move |e: &KeyEventData| {
                last && e.key == "Tab" && !e.shift && scene_nav::focus_in_timeline(".tl-more-list .tl-more-x")
            },
            {title.clone()}
        }
    };
    if last {
        item.set_attribute("data-last", "");
    }
    item
}

// ── The header: presets, zoom, and the two menus ─────────────────────────────

fn filter_count(state: BookState) -> usize {
    use super::super::notes_filter::ChipState::{AnyOf, Must, Without};
    let states = [Must, AnyOf, Without];
    state.notes_filter.with(|f| states.iter().map(|s| f.terms_in(*s).len()).sum::<usize>())
        + state.ms_filter.with(|f| states.iter().map(|s| f.terms_in(*s).len()).sum::<usize>())
}

fn rule_words(rule: SpanRule) -> &'static str {
    match rule {
        SpanRule::Fit => "nesting: auto-fit",
        SpanRule::Clamp => "nesting: clamp",
        SpanRule::Free => "nesting: free",
    }
}

/// Close the open menu and give the keyboard back to its button.
fn close_menu(state: BookState) {
    let Some(menu) = state.timeline.menu.get() else { return };
    state.timeline.menu.set(None);
    scene_nav::focus_in_timeline(&format!("#tl-{menu}-button"));
}

fn menu_button(__scope: &mut RenderScope, state: BookState, id: &'static str, label: impl Fn() -> String + 'static, on: impl Fn() -> bool + 'static) -> NodeHandle {
    let label = Memo::new(label);
    let on = Memo::new(on);
    let menu = state.timeline.menu;
    rsx! {
        button {
            class: {move || if on.get() || menu.get() == Some(id) { "tl-btn is-on" } else { "tl-btn" }},
            id: {format!("tl-{id}-button")},
            aria-haspopup: "true",
            aria-expanded: {move || (menu.get() == Some(id)).to_string()},
            onclick: move || menu.set((menu.get() != Some(id)).then_some(id)),
            {move || label.get()}
        }
    }
}

fn check_node(__scope: &mut RenderScope, id: &'static str, class: &'static str, label: impl Fn() -> String + 'static, on: impl Fn() -> bool + Copy + 'static, flip: impl Fn() + Copy + 'static) -> NodeHandle {
    let label = Memo::new(label);
    rsx! {
        div {
            class: {class},
            id: {id},
            role: "checkbox",
            tabindex: "0",
            aria-checked: {move || on().to_string()},
            onclick: flip,
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    flip();
                    return true;
                }
                false
            },
            span { class: "tl-box", aria-hidden: "true", {move || if on() { "\u{2713}" } else { "" }} }
            span { {move || label.get()} }
        }
    }
}

fn menu_node(__scope: &mut RenderScope, state: BookState, store: AppStore, data: Data) -> NodeHandle {
    let menu = state.timeline.menu;
    let backdrop = rsx! { div { class: "tl-more-backdrop", onclick: move || menu.set(None) } };
    backdrop.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
    let open_calendar = move || {
        menu.set(None);
        super::calendar::open_calendar(state, store);
    };
    let filters = move |__scope: &mut RenderScope| rsx! {
        div { class: "tl-pop", id: "tl-filter-menu", role: "group", tabindex: "-1", aria-label: "Filter the timeline",
            if has_scenes(state, store) {
                div { class: "tl-pop-h", "Scenes by status" }
                {super::super::ms_filter::render_chips(__scope, state, store, true)}
                div { class: "tl-pop-h", "Scenes by point of view" }
                {super::super::ms_filter::render_chips(__scope, state, store, false)}
            }
            div { class: "tl-pop-h", "Notes" }
            {super::notes::render_chips(__scope, state, store)}
            if filter_count(state) > 0 {
                button {
                    class: "tl-link",
                    id: "tl-filter-clear",
                    onclick: move || {
                        state.notes_filter.set(Default::default());
                        state.ms_filter.set(Default::default());
                        // This button goes with the filter: the keyboard stays in the menu.
                        scene_nav::focus_in_timeline("#tl-filter-menu");
                    },
                    "Clear all"
                }
            }
        }
    };
    let views = move |__scope: &mut RenderScope| rsx! {
        div { class: "tl-pop", id: "tl-view-menu", role: "group", tabindex: "-1", aria-label: "What the timeline shows",
            div { class: "tl-pop-h", "Show" }
            {check_node(__scope, "tl-unread", "tl-check",
                move || match data.story(|s| s.scenes_hidden) {
                    0 => "Excluded and cut scenes".to_string(),
                    n => format!("Excluded and cut scenes ({n} hidden)"),
                },
                move || state.timeline_unread.get(),
                move || state.timeline_unread.set(!state.timeline_unread.get()))}
            {check_node(__scope, "tl-order", "tl-check tl-wide-only",
                || "Entities A to Z".to_string(),
                move || state.timeline_order.get() == LaneOrder::Alphabetical,
                move || state.timeline_order.set(state.timeline_order.get().toggled()))}
            div { class: "tl-pop-h", "Set in the calendar" }
            div { class: "tl-pop-q",
                span {
                    {move || match data.calendar.get().name.trim() {
                        "" => String::new(),
                        name => format!("{name} \u{b7} "),
                    }}
                }
                span { id: "tl-rule", {move || rule_words(book_span_rule(store))} }
            }
            button { class: "tl-link", id: "notes-calendar", onclick: open_calendar, "Open calendar" }
        }
    };
    rsx! {
        div {
            style: "display:contents;",
            {backdrop}
            if menu.get() == Some("filter") {
                {filters(__scope)}
            } else {
                {views(__scope)}
            }
        }
    }
}

/// The page's header, for both drawings. The presets and the zoom are the wide one's (the
/// phone's list has presets of its own).
pub(super) fn render_header(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let data = install(state, store);
    let back = move || scene_nav::back_to_scene(state, store);
    let is_shown = move |i: usize| {
        let window = data.placed(|p| p.drawing.window);
        data.story(|s| s.presets.get(i).is_some_and(|p| s.shows(window, p)))
    };
    let preset = move |i: usize| {
        let (story, _) = now_showing(data);
        if let Some(p) = story.presets.get(i) {
            go(state, &story, story.window(Some(p.window)));
        }
    };
    rsx! {
        div {
            class: "notes-pane-header tl-header",
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Escape" && state.timeline.menu.get().is_some() {
                    close_menu(state);
                    return true;
                }
                false
            },
            // Opened from a scene's When chip: back to it (P8c).
            if scene_nav::back_title(state, store).is_some() {
                div {
                    class: "tl-back",
                    id: "timeline-back",
                    role: "button",
                    tabindex: "0",
                    aria-label: {move || format!("Back to {}", scene_nav::back_title(state, store).unwrap_or_default())},
                    onclick: back,
                    onkeydown: move |e: &KeyEventData| {
                        if e.key == "Enter" || e.is_space() {
                            back();
                            return true;
                        }
                        false
                    },
                    {move || format!("\u{2190} {}", scene_nav::back_title(state, store).unwrap_or_default())}
                }
            }
            h1 { class: "tl-title", "Timeline" }
            if data.story(|s| s.presets.len() > 1) {
                div { class: "tl-seg tl-wide-only", id: "tl-presets", role: "group", aria-label: "Show",
                    for (i, p) in data.story(|s| s.presets.clone()).into_iter().enumerate() {
                        button {
                            key: {format!("{i}|{}", p.title)},
                            class: {move || if is_shown(i) { "is-on" } else { "" }},
                            aria-pressed: {move || is_shown(i).to_string()},
                            onclick: move || preset(i),
                            {p.title.clone()}
                        }
                    }
                }
            }
            span { class: "tl-gap" }
            div { class: "tl-seg tl-wide-only", role: "group", aria-label: "Zoom",
                button { id: "tl-zoom-out", aria-label: "Zoom out", title: "Zoom out (\u{2212})", onclick: move || zoom(state, data, OUT, 0.5), "\u{2212}" }
                button { id: "tl-zoom-in", aria-label: "Zoom in", title: "Zoom in (+)", onclick: move || zoom(state, data, IN, 0.5), "+" }
            }
            {menu_button(__scope, state, "filter",
                move || match filter_count(state) { 0 => "Filter".to_string(), n => format!("Filter \u{b7} {n}") },
                move || filter_count(state) > 0)}
            {menu_button(__scope, state, "view", || "View".to_string(), || false)}
            if state.timeline.menu.get().is_some() {
                {menu_node(__scope, state, store, data)}
            }
        }
    }
}

// ── The drawing ──────────────────────────────────────────────────────────────

fn ids(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|r| r.id.clone()).collect()
}

fn manuscript_rows(data: Data) -> Vec<String> {
    data.placed(|p| ids(&p.drawing.manuscripts))
}

fn entity_rows(data: Data) -> Vec<String> {
    data.placed(|p| ids(&p.drawing.entities))
}

pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let Some(data) = DATA.with(Cell::get) else { return rsx! { div {} } };
    let view = state.timeline;
    let open = move |id: &'static str| !view.folded.with(|f| f.contains(id));
    let undated = move || data.story(|s| s.undated);
    let events = move || data.story(|s| s.events.len());
    // The open scene's moment, through every row.
    let now = move || {
        let at = data.story(|s| s.scenes.iter().find(|s| is_open_scene(state, &s.id)).map(|s| s.start));
        let x = at.map(|t| data.placed(|p| (p.drawing.x_of(t), p.drawing.width)));
        match x {
            Some((x, w)) if (0.0..=w).contains(&x) => format!("left:{:.1}px;", x + gutter(view.width.get())),
            _ => "display:none;".to_string(),
        }
    };
    let cross = move || match view.pointer.get() {
        Some(px) => format!("left:{:.1}px;", px + gutter(view.width.get())),
        None => "display:none;".to_string(),
    };
    let date = move || {
        let px = view.pointer.get();
        px.map(|px| data.placed(|p| p.drawing.date_at(&data.calendar.get(), px))).unwrap_or_default()
    };
    let rows = rsx! {
        div {
            class: "tl-rows",
            onwheel: move |w: &rinch_core::WheelEvent| wheel(state, data, w),
            onmousemove: move || {
                let at = get_click_context();
                let px = plot_left(state).map(|left| at.mouse_x - left);
                let w = data.placed(|p| p.drawing.width);
                view.pointer.set(px.filter(|x| (0.0..=w).contains(x) && !state.ghost_visible.get()));
            },
            onmouseleave: move || {
                view.pointer.set(None);
                view.hover.set(None);
            },
            div { class: "tl-row tl-axis",
                div { class: "tl-name" }
                div { class: "tl-plot", onmousedown: move || grab(state, data, pane),
                    for (i, t) in data.placed(|p| p.drawing.ruler.clone()).into_iter().enumerate() {
                        span {
                            key: {format!("{i}|{t:?}")},
                            class: {if t.major { "tl-tick is-major" } else { "tl-tick" }},
                            style: {format!("left:{:.1}px;", t.x)},
                            {t.label.clone()}
                        }
                    }
                }
            }
            if undated() {
                div { class: "tl-row",
                    div { class: "tl-name" }
                    div { class: "tl-plot tl-nothing",
                        for (x, major) in grid(data) {
                            i { key: {x.clone()}, class: {if major { "tl-line is-major" } else { "tl-line" }}, style: {format!("left:{x}px;")} }
                        }
                        p { class: "tl-hint",
                            "Nothing has a date yet. Drag something up from below, or type a date on a note or a scene card."
                        }
                    }
                }
            }
            if events() > 0 {
                {head_node(__scope, state, "events", || "Events", move || events().to_string())}
                if open("events") {
                    {row_node(__scope, state, store, data, pane, Which::Events)}
                }
            }
            if !data.story(|s| s.manuscripts.is_empty()) {
                {head_node(__scope, state, "manuscripts",
                    move || if data.story(|s| s.manuscripts.iter().filter(|m| m.id.is_some()).count() > 1) { "Manuscripts" } else { "Manuscript" },
                    move || scenes_count(data))}
                if open("manuscripts") {
                    for id in manuscript_rows(data) {
                        div { key: {Which::Manuscript(id.clone()).key()}, style: "display:contents;",
                            {row_node(__scope, state, store, data, pane, Which::Manuscript(id.clone()))}
                        }
                    }
                }
            }
            if !undated() && data.story(|s| !s.entities.is_empty()) {
                {head_node(__scope, state, "entities", || "Entities", move || data.story(|s| s.entities.len()).to_string())}
                if open("entities") {
                    for id in entity_rows(data) {
                        div { key: {Which::Entity(id.clone()).key()}, style: "display:contents;",
                            {row_node(__scope, state, store, data, pane, Which::Entity(id.clone()))}
                        }
                    }
                }
            }
            div { class: "tl-now", aria-hidden: "true", style: {move || now()} }
            div { class: "tl-cross", aria-hidden: "true", style: {move || cross()},
                span { class: "tl-cross-d", {move || date()} }
            }
            if state.timeline_dragging.get().is_some() {
                {drop_node(__scope, state, store, data)}
            }
        }
    };
    ROWS.with(|r| *r.borrow_mut() = Some(rows.clone()));
    // Measured by the layout engine, whatever changed it: the window, a pane, the binder.
    let bounds = rows.bounds_signal();
    __scope.create_effect(move || {
        let w = bounds.get().width.floor();
        // Zero while the page is hidden, or a phone shows its list instead.
        if w > 0.0 {
            view.width.set_if_changed(w);
        }
    });
    rsx! {
        div {
            class: {move || {
                let mut c = "tl".to_string();
                if view.width.get() > 0.0 && gutter(view.width.get()) == 0.0 {
                    c.push_str(" is-compact");
                } else if gutter(view.width.get()) < 148.0 {
                    c.push_str(" is-mid");
                }
                if state.ribbon_dragging.get().is_some() {
                    c.push_str(" is-nesting");
                }
                c
            }},
            id: "notes-timeline",
            tabindex: "0",
            aria-label: "The timeline. Plus and minus zoom, the arrow keys move along it, 0 shows the whole story.",
            onkeydown: move |e: &KeyEventData| keys(state, data, e),
            // On a scale of its own, so outside the rows the pointer's line runs through.
            if !undated() {
                {overview_node(__scope, state, data, pane)}
            }
            {rows}
            if data.story(|s| !s.loose.is_empty()) {
                div { class: "tl-tray", id: "tl-rail",
                    div { class: "tl-tray-h",
                        span { class: "tl-tray-t", "Not placed yet" }
                        span { class: "tl-tray-q", "Drag one onto the line to date it" }
                    }
                    div { class: "tl-tray-items",
                        for l in data.story(|s| s.loose.clone()) {
                            div { key: {format!("{l:?}")}, style: "display:contents;",
                                {loose_node(__scope, state, store, pane, l.clone())}
                            }
                        }
                    }
                }
            }
            if let Some((x, y, tip)) = view.hover.get().and_then(|(ids, x, y)| Some((x, y, data.story(|s| tr::tip(s, &ids))?))) {
                {tip_node(__scope, x, y, tip)}
            }
            if let Some(list) = view.list.get() {
                {list_node(__scope, state, store, data, list)}
            }
        }
    }
}
