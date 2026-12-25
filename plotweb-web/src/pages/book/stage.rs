//! The stage: several panes side by side (phase P, P10c; `docs/phase-p10-panes.md` §3–§5,
//! §19). Only with the device's "Split panes" switch on ([`BookState::split`]); with it
//! off nothing here is drawn, and every function here that an opener calls leaves the page
//! as it always was.
//!
//! * **Where something opens**: [`place`]. Every opener (a binder row, a card, a chip, a
//!   tool) asks it for a pane first, saying how it was asked ([`How`]). It answers with the
//!   pane already showing that thing by focusing it ([`shown_there`]) and giving the opener
//!   nothing to do: one document, one pane (§8).
//! * **What a pane shows, by name**: [`show_view`], for what is not an author's click on a
//!   row: Back, a follow pane's next target, the stored layout.
//! * **Back**, per pane ([`back`]), **close**, **split**, the focus and the keyboard.
//! * **The drawing**: [`render`], the panes in columns of definite pixel widths (§4.1),
//!   each with its strip and the one view it shows.
//!
//! The text rules are the surface's (`super::surface`): every change of what a pane shows
//! goes through [`surface::move_view`], every close through [`surface::close`], and both
//! write the pane out first and refuse while its text cannot be written out ([`stuck`]).

use rinch::prelude::*;
use rinch_core::untracked;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::binder_model::Opens;
use crate::panes_model::{
    self, Ask, Dir, Drawing, DropZone, Follow, Layout, MAX_COLUMNS, Opened, PANE_MIN_PX, PaneId, Placement, ROW_MIN_PX, Room,
    SHORT_PX, View,
};
use crate::store::AppStore;

use super::BookPane;
use super::state::{BookState, PaneState};
use super::surface::{self, Move};

/// How many places a pane remembers for Back.
const BACK_CAP: usize = 20;

/// How many of the things opened lately are remembered for an empty pane's list.
const OPENED_CAP: usize = 12;

/// How long a pane message stays (the mockup's toast).
const TOAST_MS: u32 = 5200;

/// How long after an opener moved the focus the browser may still be settling the press
/// that did it ([`shown_there`]).
const FOCUS_GUARD_MS: u32 = 300;

/// Two presses on a column handle this close together are a double click.
const DOUBLE_PRESS_MS: u32 = 400;

/// How a thing was asked for (§3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// A click: in the focused pane.
    Click,
    /// Shift (or Ctrl, or Cmd) held: in a pane of its own to the right.
    Right,
    /// Alt held: in a pane of its own below (P10d).
    Below,
    /// A link or a chip: beside what is being read.
    Beside,
    /// A new pane right of the focused one (below it if `true`), and nowhere else while
    /// there is room for it: a drop on a pane's edge, the row menu's "Open in new pane"
    /// (P10e, §5.1, §5.3). Without room, as a Shift-click (Alt-click).
    Edge(bool),
}

impl How {
    /// What the press being handled asked for: for the openers whose plain click is
    /// [`How::Click`]. Only inside an `onclick`; a key handler passes its own event's.
    pub fn pressed() -> How {
        let m = rinch_core::events::get_click_context().modifiers;
        How::held(m.shift || m.ctrl || m.meta, m.alt)
    }

    /// What a key press on an opener asked for (Enter with Shift, or with Alt).
    pub fn keyed(e: &KeyEventData) -> How {
        How::held(e.shift || e.ctrl || e.meta, e.alt)
    }

    /// The same for a press that opens beside.
    pub fn pressed_beside() -> How {
        match How::pressed() {
            How::Click => How::Beside,
            how => how,
        }
    }

    /// Shift, Ctrl or Cmd (`modified`) ask for a pane to the right, Alt for one below; Alt
    /// wins when both are held, as it is the rarer reach.
    pub fn held(modified: bool, alt: bool) -> How {
        if alt {
            How::Below
        } else if modified {
            How::Right
        } else {
            How::Click
        }
    }
}

/// Where a pane was before ([`PaneState::back`]).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct BackEntry {
    pub view: View,
    /// The scroll place it was left at.
    pub top: f64,
}

/// A handle being dragged: between columns (§4.1), or between the panes of column `col`
/// below pane `row` (§4.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Resizing {
    col: usize,
    row: Option<usize>,
    /// Where the pointer was pressed, across (x) for a column, down (y) for a row.
    start: f64,
    start_px: f32,
}

// ── Names ────────────────────────────────────────────────────────────────────

fn manuscript_title(store: AppStore, root: &str) -> Option<String> {
    store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(root))).filter(|t| !t.is_empty())
}

fn several_manuscripts(store: AppStore) -> bool {
    store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()))
}

/// What `view` is called: in a pane's strip, a message, the list of an empty pane. Reactive
/// (titles follow the binder).
pub(super) fn view_title(state: BookState, store: AppStore, view: &View) -> String {
    // A tool names its manuscript once there are several.
    let of = |tool: &str, root: &Option<String>| match root.as_deref().filter(|_| several_manuscripts(store)) {
        Some(root) => match manuscript_title(store, root) {
            Some(title) => format!("{tool} \u{b7} {title}"),
            None => tool.to_string(),
        },
        None => tool.to_string(),
    };
    match view {
        View::Node(id) => node_title(state, store, id),
        View::Manuscript(root) => root
            .as_deref()
            .and_then(|r| manuscript_title(store, r))
            .unwrap_or_else(|| "Manuscript".to_string()),
        View::Timeline => "Timeline".to_string(),
        View::Connections => "Connections".to_string(),
        View::Calendar => "Calendar".to_string(),
        View::History(root) => of("History", root),
        View::Typography(root) => of("Typography", root),
        View::BetaReaders(root) => of("Beta readers", root),
        View::Empty => "Empty".to_string(),
    }
}

/// Node `id`'s title as this device's project has it ("Untitled" for none).
pub(super) fn node_title(state: BookState, store: AppStore, id: &str) -> String {
    store.binder.with(|_| ());
    crate::local_project::node_title(&state.bid_signal.get(), id)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Untitled".to_string())
}

/// The path to `view` for a pane's strip: the titles above it, outermost first, and its
/// own last.
fn crumb(state: BookState, store: AppStore, view: &View) -> Vec<String> {
    let own = view_title(state, store, view);
    let View::Node(id) = view else { return vec![own] };
    let above = crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
        let tree = p.tree();
        let mut above = Vec::new();
        let mut at = tree.parent(id).map(|p| p.as_str().to_string());
        // Bounded: a tree holds no cycle, and nothing here should rely on it.
        while let Some(record) = at.as_deref().and_then(|a| tree.record(a)).filter(|_| above.len() < 12) {
            if !record.title.trim().is_empty() {
                above.push(record.title.clone());
            }
            at = tree.parent(record.id.as_str()).map(|p| p.as_str().to_string());
        }
        above.reverse();
        above
    })
    .unwrap_or_default();
    above.into_iter().chain([own]).collect()
}

/// Where pane `id` is on the stage (§3.3's badge): "left column", "middle column", "right
/// column"; in a column of several, "top pane of the left column", "lower pane", and so
/// on; with one column, "top pane". Drawn one at a time, "second tab" or "third stop".
pub(super) fn place_name(layout: &Layout, id: PaneId, drawing: Drawing) -> String {
    // One at a time, a pane is a tab or a stop: "the second tab" (P10f).
    if drawing.one_at_a_time() && layout.pane_count() > 1 {
        let at = layout.panes().position(|p| p.id == id).unwrap_or(0);
        let nth = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth"];
        let what = if drawing == Drawing::Stops { "stop" } else { "tab" };
        return format!("{} {what}", nth.get(at).copied().unwrap_or("next"));
    }
    let (c, r) = layout
        .columns
        .iter()
        .enumerate()
        .find_map(|(c, col)| col.panes.iter().position(|p| p.id == id).map(|r| (c, r)))
        .unwrap_or((0, 0));
    let column = match (layout.columns.len(), c) {
        (_, 0) => "left",
        (3, 1) => "middle",
        _ => "right",
    };
    let rows = layout.columns.get(c).map_or(1, |col| col.panes.len());
    let row = match (rows, r) {
        (_, 0) => "top",
        (3, 1) => "middle",
        _ => "bottom",
    };
    match (layout.columns.len(), rows) {
        (_, 1) => format!("{column} column"),
        (1, _) => format!("{row} pane"),
        _ => format!("{row} pane of the {column} column"),
    }
}

// ── The message line ─────────────────────────────────────────────────────────

/// Say `text` at the foot of the stage for a moment.
pub(super) fn say(state: BookState, text: String) {
    say_about(state, text, None);
}

/// [`say`], about text in pane `stuck` that could not be saved: with the way out of it.
fn say_about(state: BookState, text: String, stuck: Option<PaneId>) {
    state.pane_toast.set(Some((text, stuck)));
    let said = state.pane_toast_gen.get().wrapping_add(1);
    state.pane_toast_gen.set(said);
    rinch_core::reactive::unowned(|| {
        // Longer when there is something to decide.
        rinch_core::set_timeout(if stuck.is_some() { TOAST_MS * 3 } else { TOAST_MS }, move || {
            if state.live() && state.pane_toast_gen.get() == said {
                state.pane_toast.set(None);
            }
        })
    });
}

/// Whether `pane` holds text that has nowhere to go: typed, and still not written out once
/// the pane was flushed (its document could not be opened on this device, or holds what
/// sync cannot carry: `super::stall`). That text is in the pane's editor and nowhere else,
/// so nothing closes, replaces or retargets the pane until it is put right.
pub(super) fn stuck(pane: PaneState) -> bool {
    let text = match pane.view.get() {
        BookPane::Editor(_) => true,
        // A note's title is written without its text (`flush::flush_note`).
        BookPane::NoteEditor(_) => pane.text_edited.get(),
        _ => return false,
    };
    text && pane.dirty.get() && pane.loaded.get().is_some() && pane.loaded.get() == pane.node()
}

/// Whether `pane` may not be given something else to show: written out, it still holds text
/// that is nowhere else ([`stuck`]).
pub(super) fn cannot_leave(state: BookState, store: AppStore, pane: PaneState) -> bool {
    super::flush::flush_surface(state, store, pane);
    stuck(pane)
}

/// Why `pane` was left as it is ([`stuck`]).
pub(super) fn say_stuck(state: BookState, store: AppStore, pane: PaneState) {
    let what = pane.node().map(|id| node_title(state, store, &id)).unwrap_or_default();
    say_about(
        state,
        format!("\u{201c}{what}\u{201d} holds text that could not be saved, so its pane stays as it is. Copy that text first."),
        Some(pane.id),
    );
}

/// The way out of [`stuck`], offered beside [`say_stuck`]: what could not be saved is let
/// go, on the author's word, and the node opened again as this device has it.
fn discard(state: BookState, store: AppStore, pane: PaneState) {
    state.pane_toast.set(None);
    if !stuck(pane) {
        return;
    }
    pane.dirty.set(false);
    pane.text_edited.set(false);
    surface::reopen(state, store, pane);
    keyboard_to(state, pane.id, false);
}

// ── Focus and the keyboard ───────────────────────────────────────────────────

/// How the layout is drawn in the window as it is now (§6.1).
pub(super) fn drawn(state: BookState) -> Drawing {
    state.layout.with(|l| panes_model::drawing(state.workspace_px.get(), l))
}

/// Pane `id` shows what was asked for already (§8): it is focused, flashes its line once
/// so the eye finds it, and takes the keyboard.
pub(super) fn shown_there(state: BookState, id: PaneId) {
    surface::focus(state, id);
    if !state.split {
        return;
    }
    let next = state.flash.get().map_or(1, |(_, n)| n.wrapping_add(1));
    state.flash.set(Some((id, next)));
    keyboard_to(state, id, true);
}

/// Put the keyboard in pane `id`, once what the press that asked for it does is over: in
/// its text if `into_text` and it shows one, else on the pane itself.
///
/// The browser still has that press to finish: it gives the keyboard to what was pressed,
/// in the pane just left, and that focus must not take the focus back. So until it is
/// over only `id` may take the focus from the keyboard ([`took_keyboard`]).
///
/// Not on a phone, where opening or looking at something would bring its keyboard up.
pub(super) fn keyboard_to(state: BookState, id: PaneId, into_text: bool) {
    if drawn(state) == Drawing::Stops && crate::platform::touch_first() {
        return;
    }
    keyboard_after_press(state, id, into_text);
}

/// [`keyboard_to`], wherever the panes are drawn: asked for with a key, so there is a
/// keyboard to go on with.
fn keyboard_after_press(state: BookState, id: PaneId, into_text: bool) {
    let guard = state.focus_guard.get().map_or(1, |(_, n)| n.wrapping_add(1));
    state.focus_guard.set(Some((id, guard)));
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live() && state.layout.with(|l| l.focus) == id {
                give_keyboard(state, id, into_text);
            }
        });
        rinch_core::set_timeout(FOCUS_GUARD_MS, move || {
            if state.live() && state.focus_guard.get().is_some_and(|(_, n)| n == guard) {
                state.focus_guard.set(None);
            }
        })
    });
}

/// The keyboard to pane `id`, now.
fn give_keyboard(state: BookState, id: PaneId, into_text: bool) {
    let Some(pane) = state.pane(id) else { return };
    if into_text && pane.node().is_some() && pane.node() == pane.loaded.get() {
        pane.handle.get().focus();
    } else if let Some(root) = pane.root.get() {
        root.focus();
    }
}

/// Drawn one at a time (tabs, stops), a pane that is not in front never keeps the keyboard,
/// however another came to the front (a tap, a key, an open, a close, a preset, a narrower
/// window): what is typed next would go into text nobody sees. A word still being composed
/// ends into its own document as its editor lets go.
fn hidden_panes_let_go(__scope: &mut RenderScope, state: BookState) {
    let front = Memo::new(move || drawn(state).one_at_a_time().then(|| state.layout.with(|l| l.focus)));
    __scope.create_effect(move || {
        let Some(front) = front.get() else { return };
        untracked(|| {
            for pane in state.all_panes().into_iter().filter(|p| p.id != front) {
                super::composing::letting_go(|| pane.handle.get().blur());
            }
        });
    });
}

/// The keyboard arrived in `pane` (Tab, a click, a screen reader): it is the focused one.
fn took_keyboard(state: BookState, pane: PaneState) {
    if untracked(|| state.focus_guard.get()).is_some_and(|(only, _)| only != pane.id) {
        return;
    }
    untracked(|| surface::focus(state, pane.id));
}

/// A press in `pane` (§3.1): it is focused before the press does anything else.
pub(super) fn pressed_in(state: BookState, pane: PaneState) {
    untracked(|| {
        state.focus_guard.set(None);
        if state.pane_menu.get().is_some_and(|open| open != pane.id) {
            state.pane_menu.set(None);
        }
        surface::focus(state, pane.id);
    });
}

/// Ctrl+Alt+Left, Right, Up and Down (§5.3): the neighbouring pane. `true` if there was one.
pub(super) fn focus_move(state: BookState, dir: Dir) -> bool {
    if !state.split {
        return false;
    }
    let mut next = state.layout.get();
    // One at a time (tabs, stops), the arrows step through them in reading order (P10f).
    let moved = if drawn(state).one_at_a_time() {
        next.focus_step(matches!(dir, Dir::Right | Dir::Down))
    } else {
        next.focus_move(dir, state.stage_h.get())
    };
    if !moved {
        // No pane on that side: nothing, but not a word's move in the text either.
        return next.pane_count() > 1;
    }
    surface::focus(state, next.focus);
    // At once: no press is left to finish, and the next key typed belongs there.
    state.focus_guard.set(None);
    give_keyboard(state, next.focus, true);
    true
}

/// Ctrl+B (§5.3): the binder, while it is a sheet. `false` when it is not: the key is then
/// the editor's, or nobody's.
pub(super) fn toggle_sheet(state: BookState, store: AppStore) -> bool {
    if !state.split || !sheet(state) {
        return false;
    }
    store.sidebar_open.update(|open| *open = !*open);
    true
}

/// How the binder is drawn now (§6.4: `panes_model::binder_is_sheet`, the one rule). With
/// split panes off the page is as it was: the sidebar, a bottom sheet on a phone (CSS).
pub(super) fn binder_as(state: BookState) -> panes_model::BinderAs {
    let width = state.workspace_px.get();
    if !state.split || width <= 0.0 {
        return panes_model::BinderAs::Sidebar;
    }
    state.layout.with(|l| panes_model::binder_drawn(width, l))
}

/// Whether the binder is a sheet over the panes, opened from the tools rail (§4.1). On a
/// phone it is the bottom sheet it always was, and there is no rail.
pub(super) fn sheet(state: BookState) -> bool {
    binder_as(state) == panes_model::BinderAs::Sheet
}

/// The author typed in `pane`, in its text, its title or its card, before anything of it is
/// saved: the pane stops following (§3.3), so nothing retargets it under what is being
/// written, and it is the focused one, however the keyboard got there; but not
/// for the end of a word the page ended as the author left it (`composing::let_go`).
pub(super) fn author_typed(state: BookState, store: AppStore, pane: PaneState) {
    if !state.split {
        return;
    }
    untracked(|| {
        super::follow::pin(state, store, pane);
        // Not for Find's walk: its replacements are made in whatever pane shows a scene.
        if state.find_busy.get().is_none() && !super::composing::let_go() {
            surface::focus(state, pane.id);
        }
    });
}

// ── Where something opens (§3.2) ─────────────────────────────────────────────

/// `view` was opened: the first in an empty pane's list.
pub(super) fn note_opened(state: BookState, view: &View) {
    if view.is_empty() {
        return;
    }
    state.opened.update(|opened| {
        opened.retain(|v| v != view);
        opened.insert(0, view.clone());
        opened.truncate(OPENED_CAP);
    });
}

/// Where a new pane could go beside pane `from` now (`Layout::room`): drawn as columns, a
/// column to the right while one more is drawn as a column (§4.1), a pane below while its
/// column draws it at least [`ROW_MIN_PX`] high, each half (§4.2); one at a time, one more
/// tab or stop while the caps allow (P10f).
fn space(state: BookState, from: PaneId) -> Room {
    state.layout.with(|l| l.room(from, state.workspace_px.get(), state.stage_h.get()))
}

/// The splits the author may ask for beside pane `from` (a strip's Split right and Split
/// down, the keys, a row menu's Open in new pane, an edge drop): [`space`]'s, but none on a
/// phone, where a pane opens only beside what is being read (§6.3).
pub(super) fn room(state: BookState, from: PaneId) -> Room {
    if drawn(state) == Drawing::Stops { Room::default() } else { space(state, from) }
}

/// A new, empty pane to the right of `from` (below it if `below`), focused. `None` with no
/// room for one.
fn new_pane(state: BookState, store: AppStore, from: PaneId, below: bool) -> Option<PaneState> {
    let room = space(state, from);
    if !(if below { room.below } else { room.right }) {
        return None;
    }
    let mut next = state.layout.get();
    let id = if below { next.split_down(from)? } else { next.split_right(from)? };
    let pane = rinch_core::batch(|| {
        let pane = state.make_pane(id);
        pane.view.set(BookPane::Empty);
        // Where the author is working: what is opened next says otherwise if it is elsewhere.
        pane.manuscript.set(super::open_ms::current(state, store));
        state.editor_writing.set(false);
        state.layout.set(next);
        pane
    });
    surface::install(state, store, pane);
    super::panes_store::save_soon(state);
    Some(pane)
}

/// The pane to open `view` in, asked for by `how`; `None` if a pane shows it already, which
/// is then focused instead (§8). With split panes off, always the pane it is asked from,
/// and the opener asks the surface itself.
///
/// Nothing but the focus (and a new, empty pane) changes here: the opener goes through
/// [`surface::set_view`], which writes the pane out first.
pub(super) fn place(state: BookState, store: AppStore, view: &View, how: How) -> Option<PaneState> {
    // Here as well as in `surface::move_view`: a view shown already changes nothing there,
    // but its row's sheet still goes away from under the finger.
    super::tap_through::opened();
    let here = state.here();
    if !state.split {
        return Some(here);
    }
    untracked(|| {
        let layout = state.layout.get();
        if let Some(shown) = layout.find(view) {
            if shown != here.id {
                shown_there(state, shown);
                store.sidebar_open.set(false);
                return None;
            }
            surface::focus(state, shown);
            return Some(here);
        }
        // Asked before a pane is made for it: one that opened nothing would stay, empty.
        if !can_show(state, store, view) {
            let trashed = gone(state, store, view).filter(|why| *why == panes_model::Gone::Trashed);
            let why = trashed.and_then(|why| gone_text(state, store, view, &why));
            // Gone, or made on another device a moment ago: not to be told apart from here.
            say(state, why.unwrap_or_else(|| "That is not in this project on this device.".to_string()));
            return None;
        }
        if how == How::Click {
            surface::focus(state, here.id);
            return Some(here);
        }
        // On a phone nothing splits: a Shift-, Alt-click or a new pane asked for opens one
        // more stop, beside what is being read (§6.3).
        let how = if drawn(state) == Drawing::Stops { How::Beside } else { how };
        if let How::Edge(below) = how {
            let side = room(state, here.id);
            if (below && side.below) || (!below && side.right) {
                if let Some(pane) = new_pane(state, store, here.id, below) {
                    return Some(take(state, here, pane));
                }
            }
            return Some(place_beside(state, store, &layout, here, if below { How::Below } else { How::Right }));
        }
        Some(place_beside(state, store, &layout, here, how))
    })
}

fn place_beside(state: BookState, store: AppStore, layout: &Layout, here: PaneState, how: How) -> PaneState {
    let usable = |id: PaneId| state.pane(id).is_some_and(|p| !cannot_leave(state, store, p));
    let ask = match how {
        How::Below | How::Edge(true) => Ask::Below,
        How::Right | How::Edge(false) => Ask::Right,
        How::Beside | How::Click => Ask::Link,
    };
    let to = layout.beside(here.id, ask, space(state, here.id), &state.recent.get(), usable);
    match to {
        Some(Placement::Here(id)) if id != here.id => {
            let Some(pane) = state.pane(id) else { return here };
            // Someone's pane, taken for want of room: say whose.
            if let Some(shown) = layout.pane(id).filter(|p| !p.view.is_empty() && !(ask == Ask::Link && p.follow.is_some())) {
                let name = view_title(state, store, &shown.view);
                say(state, format!("{}, so it opened in {}.", no_room(layout), whose_pane(&name)));
            }
            take(state, here, pane)
        }
        Some(Placement::Right(from) | Placement::Below(from)) => {
            match new_pane(state, store, from, matches!(to, Some(Placement::Below(_)))) {
                Some(pane) => take(state, here, pane),
                None => here,
            }
        }
        _ => take(state, here, here),
    }
}

/// Why something opened in a pane that showed something else (§3.2): every pane the stage
/// can hold is there, or the window has no room for another.
fn no_room(layout: &Layout) -> String {
    let n = layout.pane_count();
    let full = layout.columns.len() >= MAX_COLUMNS
        && (n >= MAX_COLUMNS * panes_model::MAX_PER_COLUMN || layout.columns.iter().all(|c| c.panes.len() == 1));
    if full {
        let words = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
        format!("All {} panes are in use", words.get(n.wrapping_sub(1)).copied().unwrap_or("the"))
    } else {
        // Another column may have room below (§20.1): a new pane opens only beside the
        // one it was asked from.
        "There is no room for another pane beside this one".to_string()
    }
}

/// "*Ines Varga*'s pane" (§3.2).
fn whose_pane(name: &str) -> String {
    format!("{name}\u{2019}s pane")
}

/// Something opens in `pane`, from `here`: it has the focus, and the keyboard.
fn take(state: BookState, here: PaneState, pane: PaneState) -> PaneState {
    surface::focus(state, pane.id);
    if pane.id != here.id {
        keyboard_to(state, pane.id, false);
    }
    pane
}

/// A pane's Split right, or Split down (`below`) (§3.2, §4.2): a new empty pane beside it.
pub(super) fn split(state: BookState, store: AppStore, pane: PaneState, below: bool) {
    if let Some(new) = new_pane(state, store, pane.id, below) {
        keyboard_to(state, new.id, false);
    }
}

/// A pane's Close (§7.3 rule 4): the pane its space goes to takes the focus.
pub(super) fn close(state: BookState, store: AppStore, pane: PaneState) {
    let focused = state.layout.with(|l| l.focus) == pane.id;
    state.pane_menu.set(None);
    if surface::close(state, store, pane) && focused {
        let heir = state.layout.with(|l| l.focus);
        write_on_in(state, heir);
    }
}

/// Other panes closed, and `id` looks focused: the next key typed belongs in its text. Not
/// where that brings up a keyboard on the screen, which nobody asked for.
fn write_on_in(state: BookState, id: PaneId) {
    keyboard_to(state, id, !crate::platform::touch_first());
}

/// Close every pane but `pane`. One that cannot be closed ([`stuck`]) stays.
fn close_others(state: BookState, store: AppStore, pane: PaneState) {
    surface::focus(state, pane.id);
    state.pane_menu.set(None);
    for other in state.all_panes().into_iter().filter(|p| p.id != pane.id) {
        surface::close(state, store, other);
    }
    // The menu that was pressed, and had the keyboard, is gone.
    write_on_in(state, pane.id);
}

// ── A view by name ───────────────────────────────────────────────────────────

/// Run `f` so that what watches the panes sees only what it comes to: a pane's manuscript
/// and its view change together. With split panes off, just `f`.
pub(super) fn together<R>(state: BookState, f: impl FnOnce() -> R) -> R {
    if state.split { rinch_core::batch(f) } else { f() }
}

/// What a click on node `id` opens it as, if this device's project has it.
fn opens(state: BookState, id: &str) -> Option<Opens> {
    crate::local_book::with_open_project(&state.bid_signal.get(), |p| crate::binder_model::opens_of(&p.tree(), id)).flatten()
}

/// Whether [`show_view`], or the opener of a node, has something to show for `view`: what it
/// names is in this device's project, trashed or not. A book whose project is not open here
/// (a plain list) shows what its server sends, so there it is never refused.
fn can_show(state: BookState, store: AppStore, view: &View) -> bool {
    match view {
        View::Node(id) => crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
            matches!(crate::binder_model::opens_of(&p.tree(), id), Some(Opens::Chapter | Opens::Note))
        })
        .unwrap_or(true),
        View::Manuscript(Some(root)) => store.binder.with(|b| b.as_ref().is_none_or(|v| v.is_manuscript(root))),
        _ => true,
    }
}

/// Show `view` in `pane` and load what it needs. `why` says who asked ([`Move`]).
pub(super) fn show_view(state: BookState, store: AppStore, pane: PaneState, view: &View, why: Move) -> Opened {
    let state = state.at(pane);
    let opened = together(state, || {
        let before = (pane.manuscript.get(), state.typography_of.get(), state.history_of.get());
        let of = |root: &Option<String>| {
            if root.is_some() {
                pane.manuscript.set(root.clone());
            }
        };
        let to = match view {
            View::Node(id) => {
                let root = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_of.get(id).cloned()));
                of(&root);
                match opens(state, id) {
                    Some(Opens::Chapter) => BookPane::Editor(id.clone()),
                    Some(Opens::Note) => BookPane::NoteEditor(id.clone()),
                    Some(Opens::Manuscript) | None => return Opened::Refused,
                }
            }
            View::Manuscript(root) => {
                of(root);
                BookPane::Chapters
            }
            View::Typography(root) => {
                of(root);
                state.typography_of.set(root.clone());
                BookPane::Typography
            }
            View::History(root) => {
                of(root);
                state.history_of.set(root.clone());
                BookPane::History
            }
            View::BetaReaders(root) => {
                of(root);
                BookPane::BetaReaders
            }
            View::Timeline => BookPane::Timeline,
            View::Connections => BookPane::Connections,
            View::Calendar => BookPane::Calendar,
            View::Empty => BookPane::Empty,
        };
        let opened = surface::move_view(state, store, pane, to, why);
        if opened != Opened::Placed(pane.id) && opened != Opened::Focused(pane.id) {
            pane.manuscript.set(before.0);
            state.typography_of.set(before.1);
            state.history_of.set(before.2);
        }
        opened
    });
    if opened == Opened::Placed(pane.id) {
        // As the page: what it fetches is for the pane, not for what was clicked.
        state.owner.run(|| fill(state, store, pane));
    }
    opened
}

/// Load what `pane` shows now, its view just set.
fn fill(state: BookState, store: AppStore, pane: PaneState) {
    let state = state.at(pane);
    match pane.view.get() {
        BookPane::Editor(id) => super::panes::chapters::load_chapter(state, store, pane, &id, None),
        BookPane::NoteEditor(id) => super::panes::notes::load_note(state, store, pane, id),
        BookPane::Typography => super::panes::typography::show_manuscripts(state, store, state.typography_of.get()),
        BookPane::History => {
            // Named only while there are several, or it is in the trash (P9d).
            let of = state.history_of.get();
            let root = of.filter(|r| several_manuscripts(store) || super::open_ms::gone(store, Some(r)));
            state.history.reload(&state.bid_signal.get(), root);
        }
        BookPane::Calendar => super::panes::calendar::load_form_of(state, store),
        BookPane::Chapters | BookPane::BetaReaders | BookPane::Timeline | BookPane::Connections | BookPane::Empty => {}
    }
}

/// A tool from the strip or the rail, for the manuscript the author is in.
pub(super) fn open_tool(state: BookState, store: AppStore, tool: BookPane, how: How) {
    let root = super::open_ms::current(state, store);
    let view = match tool {
        BookPane::Typography => View::Typography(root),
        BookPane::BetaReaders => View::BetaReaders(root),
        BookPane::History => View::History(root),
        BookPane::Calendar => View::Calendar,
        BookPane::Connections => View::Connections,
        _ => View::Timeline,
    };
    open_tool_view(state, store, view, how);
}

/// A tool (§3.2, Q4): beside what is being written, unless one pane is open (then in it, as
/// always) or the pane the author is in shows a tool already (then there: a tool takes a
/// tool's place, never the scene's).
pub(super) fn open_tool_view(state: BookState, store: AppStore, view: View, how: How) {
    let here = state.here();
    let how = match how {
        How::Click if state.layout.with(|l| l.pane_count()) > 1 && here.node().is_some() => How::Beside,
        how => how,
    };
    store.sidebar_open.set(false);
    if let Some(pane) = place(state, store, &view, how) {
        show_view(state, store, pane, &view, Move::Open);
    }
}

// ── Back (§3.2) ──────────────────────────────────────────────────────────────

/// The element of `pane` that scrolls what it shows.
fn scroller(pane: PaneState) -> Option<NodeHandle> {
    pane.find(match pane.view.get() {
        BookPane::Editor(_) => ".editor-scroll",
        BookPane::NoteEditor(_) => ".note-editor-body",
        BookPane::Timeline => "#timeline-pane",
        BookPane::Connections => ".cn-scroll",
        // The manuscript page's cards, or its settings (`ms_halves`); a page of another kind
        // while the project has no binder or no manuscript.
        BookPane::Chapters => {
            return pane.find("[data-scrolls=\"true\"]").or_else(|| pane.find(".book-main-scroll"));
        }
        _ => ".book-main-scroll",
    })
}

/// `pane` is about to show something else, asked for by the author: remember what it shows
/// and where it is scrolled to. Called by [`surface::move_view`] while the layout still has
/// the view being left (and [`together`] keeps it so).
pub(super) fn remember_place(state: BookState, _store: AppStore, pane: PaneState) {
    let Some(view) = state.layout.with(|l| l.pane(pane.id).map(|p| p.view.clone())).filter(|v| !v.is_empty()) else {
        return;
    };
    let entry = BackEntry {
        view,
        top: scroller(pane).map_or(0.0, |s| super::columns::place_of(&s)),
    };
    pane.back.update(|stack| {
        stack.push(entry);
        let over = stack.len().saturating_sub(BACK_CAP);
        stack.drain(..over);
    });
}

/// Whether `view` can be shown again: what it names is still in the project, and not in the
/// trash.
pub(super) fn still_there(state: BookState, store: AppStore, view: &View) -> bool {
    match view {
        View::Node(id) => {
            crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
                let tree = p.tree();
                tree.record(id).is_some() && !tree.is_deleted(id)
            })
            .unwrap_or(false)
        }
        View::Manuscript(Some(root)) | View::BetaReaders(Some(root)) => {
            store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(root)))
        }
        View::Empty => false,
        _ => true,
    }
}

/// Where Back goes from `pane`: the latest place still there that no pane shows now.
/// Reactive: it decides whether the button is drawn.
fn back_to(state: BookState, store: AppStore, pane: PaneState) -> Option<usize> {
    store.binder.with(|_| ());
    let stack = pane.back.get();
    // What cannot be shown is passed over like what is on screen already.
    let views: Vec<View> =
        stack.iter().map(|e| if still_there(state, store, &e.view) { e.view.clone() } else { View::Empty }).collect();
    state.layout.with(|l| l.back_target(&views))
}

/// Back in `pane` (§3.2): what it showed before, at its scroll place. With nothing to go
/// back to (the in-view arrow of a page's only pane), the manuscript's view.
pub(super) fn back(state: BookState, store: AppStore, pane: PaneState) {
    let state = state.at(pane);
    untracked(|| {
        super::panes::note_editor::close_sigil_menu(state);
        let Some(i) = back_to(state, store, pane) else {
            let root = super::open_ms::current(state, store);
            show_view(state, store, pane, &View::Manuscript(root), Move::Back);
            return;
        };
        let stack = pane.back.get();
        let entry = stack[i].clone();
        if show_view(state, store, pane, &entry.view, Move::Back) == Opened::Placed(pane.id) {
            pane.back.set(stack[..i].to_vec());
            scroll_to(state, pane, entry, 0);
            keyboard_to(state, pane.id, false);
        }
    });
}

/// How often, and how many times, [`scroll_to`] looks for the text it returns to (a fetch,
/// then the stored document).
const SCROLL_EVERY_MS: u32 = 100;
const SCROLL_TRIES: u32 = 40;

/// Put `pane` back at `entry`'s scroll place once what it shows is there, unless the pane
/// or its reader has moved on.
fn scroll_to(state: BookState, pane: PaneState, entry: BackEntry, tried: u32) {
    if entry.top <= 0.0 {
        return;
    }
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(if tried == 0 { 0 } else { SCROLL_EVERY_MS }, move || {
            if !state.live() || state.pane(pane.id).is_none() || tried >= SCROLL_TRIES {
                return;
            }
            let still = state.layout.with(|l| l.pane(pane.id).is_some_and(|p| p.view == entry.view));
            if !still {
                return;
            }
            let there = match pane.node() {
                // Its text, and the stored document over it.
                Some(id) => pane.loaded.get() == Some(id) && !crate::local_store::waits_for_text(pane.id),
                None => true,
            };
            if there && let Some(s) = scroller(pane) {
                super::columns::go_to_place(&s, entry.top);
                // Drawn this moment, its content may not be as tall yet.
                if super::columns::shows_place(&s, entry.top) {
                    return;
                }
            }
            scroll_to(state, pane, entry.clone(), tried + 1);
        })
    });
}

// ── What left the project while shown ────────────────────────────────────────

/// What `pane` showed was deleted here: it is empty, and says so (§2.4). With one pane, the
/// manuscript's view instead, as always.
pub(super) fn after_delete(state: BookState, store: AppStore, pane: PaneState, title: &str) {
    if !state.split || state.layout.with(|l| l.pane_count()) == 1 {
        surface::set_view(state, store, pane, BookPane::Chapters);
        return;
    }
    if surface::move_view(state, store, pane, BookPane::Empty, Move::Quiet) == Opened::Placed(pane.id) {
        pane.gone.set(Some(format!("\u{201c}{title}\u{201d} is in the trash.")));
    }
}

/// Each pane names the manuscript it is in, once the binder says; and one showing the view
/// or the beta readers of a manuscript that has left the project (trashed on another
/// device) is emptied, as `open_ms::current` would show it another manuscript's, perhaps
/// one a pane beside it shows already.
pub(super) fn drop_gone_manuscripts(state: BookState, store: AppStore) {
    if store.binder.with(|b| b.is_none()) {
        return;
    }
    for pane in state.all_panes() {
        let Some(root) = pane.manuscript.get() else {
            // The one this device last worked in (`open_ms::restore`), which the desktop
            // can still be reading: the primary, taken in its place, would be remembered.
            if state.open_ms_read.get()
                && let Some(root) = super::open_ms::current(state, store)
            {
                pane.manuscript.set(Some(root));
            }
            continue;
        };
        let lives = store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(&root)));
        let shows_it = matches!(pane.view.get(), BookPane::Chapters | BookPane::BetaReaders);
        if !lives && shows_it && state.layout.with(|l| l.pane_count()) > 1 {
            surface::move_view(state, store, pane, BookPane::Empty, Move::Quiet);
            pane.gone.set(Some("That manuscript is no longer in this project.".to_string()));
        }
    }
}

// ── The stored layout (§2.3, §2.4) ───────────────────────────────────────────

/// Why a stored view cannot be shown any more.
fn gone(state: BookState, store: AppStore, view: &View) -> Option<panes_model::Gone> {
    use panes_model::Gone;
    let in_tree = |id: &str| {
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
            let tree = p.tree();
            tree.record(id).map(|_| tree.is_deleted(id))
        })
        .flatten()
    };
    match view {
        View::Node(id) => match in_tree(id) {
            None => Some(Gone::Missing),
            Some(true) => Some(Gone::Trashed),
            Some(false) => None,
        },
        View::Manuscript(Some(root)) | View::BetaReaders(Some(root)) | View::Typography(Some(root)) => {
            let lives = store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(root)));
            match (lives, in_tree(root)) {
                (true, _) => None,
                (false, Some(true)) => Some(Gone::Trashed),
                (false, _) => Some(Gone::Missing),
            }
        }
        // A trashed manuscript's versions can be read (P9d).
        View::History(Some(root)) if in_tree(root).is_none() => Some(Gone::Missing),
        _ => None,
    }
}

/// Put the stored layout on the page, once the binder is here to check what it names
/// ([`BookState::layout_wanted`]). Once, as the page opens: the page has one pane until
/// then, and what the author opened in it meanwhile is written out and opened again after.
/// (The desktop reads the layout from its store, so a quick click can be before it.)
fn apply_wanted(state: BookState, store: AppStore) {
    let Some(mut layout) = state.layout_wanted.get() else { return };
    state.layout_wanted.set(None);
    // The author has put panes side by side already: theirs is the layout now.
    if state.layout.with(|l| l.pane_count()) > 1 {
        state.layout_writes.set(super::panes_store::Writes::Allowed);
        super::panes_store::save_soon(state);
        return;
    }
    let first = state.focused();
    // Nor is text that cannot be saved taken off the screen for it: the stored layout stays
    // stored, and is put up the next time the project opens.
    if cannot_leave(state, store, first) {
        return;
    }
    let opened_meanwhile = Some(first.view.get())
        .filter(|v| !matches!(v, BookPane::Chapters | BookPane::Empty))
        .map(|v| surface::model_view(state.at(first), store, &v));
    if first.node().is_some() {
        surface::let_go(first);
    }
    let wanted = layout.clone();
    let mut emptied = layout.repair(|view| gone(state, store, view));
    // A node's own root is its manuscript's view, never a second spelling of it (§2.2).
    let roots: Vec<(PaneId, String)> = layout
        .panes()
        .filter_map(|p| match &p.view {
            View::Node(id) if opens(state, id) == Some(Opens::Manuscript) => Some((p.id, id.clone())),
            _ => None,
        })
        .collect();
    for (id, root) in roots {
        let view = View::Manuscript(Some(root));
        let twice = layout.find(&view).is_some();
        if let Some(p) = layout.columns.iter_mut().flat_map(|c| c.panes.iter_mut()).find(|p| p.id == id) {
            p.view = if twice { View::Empty } else { view };
        }
    }
    if !emptied.is_empty() {
        log::info!("panes: {} pane(s) of the stored layout named something gone", emptied.len());
    }
    let order: Vec<(PaneId, View)> = layout.panes().map(|p| (p.id, p.view.clone())).collect();
    rinch_core::batch(|| {
        let page_ms = super::open_ms::current(state, store);
        let mut panes = Vec::new();
        for (id, _) in &order {
            let pane = match state.pane(*id) {
                Some(pane) => pane,
                None => {
                    let pane = state.make_pane(*id);
                    surface::install(state, store, pane);
                    pane
                }
            };
            pane.manuscript.set(page_ms.clone());
            pane.view.set(BookPane::Empty);
            if let Some(at) = emptied.iter().position(|(e, _)| e == id) {
                let (_, why) = emptied.remove(at);
                let was = wanted.pane(*id).map(|p| p.view.clone()).unwrap_or(View::Empty);
                pane.gone.set(gone_text(state, store, &was, &why));
            }
            panes.push(pane);
        }
        // As nothing shows yet, every pane starts empty; each is filled below by the path
        // any open takes, which refuses what is shown already.
        let mut blank = layout.clone();
        for p in blank.columns.iter_mut().flat_map(|c| c.panes.iter_mut()) {
            p.view = View::Empty;
        }
        // Half of it up, what is open where is not known: nothing follows until it all is.
        state.filling.set(true);
        state.layout.set(blank);
        state.panes.set(panes);
    });
    for (id, view) in &order {
        let (Some(pane), false) = (state.pane(*id), view.is_empty()) else { continue };
        show_view(state, store, pane, view, Move::Quiet);
    }
    match opened_meanwhile {
        Some(view @ View::Node(_)) => {
            if let Some(pane) = place(state, store, &view, How::Click) {
                show_view(state, store, pane, &view, Move::Open);
            }
        }
        Some(tool) => open_tool_view(state, store, tool, How::Click),
        None => {}
    }
    state.filling.set(false);
    state.layout_writes.set(super::panes_store::Writes::Allowed);
    super::panes_store::save_soon(state);
}

fn gone_text(state: BookState, store: AppStore, view: &View, why: &panes_model::Gone) -> Option<String> {
    use panes_model::Gone;
    match why {
        Gone::Trashed => {
            let name = match view {
                View::Node(id) => node_title(state, store, id),
                View::Manuscript(Some(id)) | View::BetaReaders(Some(id)) | View::Typography(Some(id)) => {
                    node_title(state, store, id)
                }
                _ => return None,
            };
            Some(format!("\u{201c}{name}\u{201d} is in the trash."))
        }
        Gone::Missing => Some("That is no longer in this project.".to_string()),
        Gone::Twice => None,
    }
}

// ── What the page watches ────────────────────────────────────────────────────

/// The page's own effects for its panes (split panes on).
pub(super) fn install(__scope: &mut RenderScope, state: BookState, store: AppStore) {
    if !state.split {
        return;
    }
    // The stored layout waits for the binder of this very project.
    __scope.create_effect(move || {
        let ready = store.binder.with(|b| b.as_ref().is_some_and(|v| v.book_id == state.bid_signal.get()));
        let wanted = state.layout_wanted.with(|w| w.is_some());
        // What it is opened on (told a moment after the binder) is settled, or every pane
        // would be opened twice.
        let on = store.opened.get().filter(|(id, _)| *id == state.bid_signal.get()).map(|(_, s)| s);
        let settled = on.is_some() && state.opened_as.get() == (on, false);
        // Each pane starts in the manuscript last worked in: that has to be known too.
        if ready && wanted && settled && state.open_ms_read.get() {
            untracked(|| apply_wanted(state, store));
        }
    });
    // The focused pane: the latest, for "the pane the author was in longest ago"; and the
    // pane a follow pane follows, while it shows a scene and follows nothing itself (§3.3).
    __scope.create_effect(move || {
        let focus = state.layout.with(|l| l.focus);
        let Some(pane) = state.pane(focus) else { return };
        let scene = pane.scene().is_some();
        untracked(|| {
            if state.recent.with(|r| r.first() != Some(&focus)) {
                state.recent.update(|r| {
                    r.retain(|id| *id != focus);
                    r.insert(0, focus);
                });
            }
            let follows = state.layout.with(|l| l.pane(focus).is_some_and(|p| p.follow.is_some()));
            if scene && !follows && state.layout.with(|l| l.source) != Some(focus) {
                state.layout.update(|l| l.set_source(focus));
                super::panes_store::save_soon(state);
            }
        });
    });
    hidden_panes_let_go(__scope, state);
    // The open manuscript is the focused pane's, while it shows something that is one's
    // (§3.4): a note, the timeline and the calendar leave it as it was.
    __scope.create_effect(move || {
        let pane = state.focused();
        let root = match pane.view.get() {
            BookPane::Chapters | BookPane::Editor(_) | BookPane::BetaReaders => pane.manuscript.get(),
            BookPane::Typography => pane.tools.typography_of.get(),
            BookPane::History => pane.tools.history_of.get(),
            _ => None,
        };
        if let Some(root) = root {
            untracked(|| super::open_ms::open(state, store, &root));
        }
    });
    // Only the focused pane's text asks the server for news by itself (§9).
    __scope.create_effect(move || {
        let several = state.layout.with(|l| l.pane_count()) > 1;
        let doc = several.then(|| super::panes::note_editor::doc_attr(state, state.focused()));
        crate::sync::poll_only(doc);
    });
    super::follow::install(__scope, state, store);
}

// ── Dropping a row on a pane (P10e, §5.1, §5.2) ──────────────────────────────

/// What is being dragged that a pane can open: a binder row, a manuscript view's card or a
/// timeline's tick, by the node it opens and how. The same drag moves a row within the
/// binder; dropped on a pane it opens there and moves nothing.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PaneDrag {
    pub id: String,
    pub opens: Opens,
}

impl PaneDrag {
    fn view(&self) -> View {
        match self.opens {
            Opens::Manuscript => View::Manuscript(Some(self.id.clone())),
            Opens::Chapter | Opens::Note => View::Node(self.id.clone()),
        }
    }
}

/// A drag of node `id` began (it opens as `opens`): the panes offer their targets while it
/// lasts. Split panes only.
pub(super) fn drag_started(state: BookState, id: &str, opens: Opens) {
    if !state.split {
        return;
    }
    state.pane_drop.set(None);
    state.pane_drag.set(Some(PaneDrag { id: id.to_string(), opens }));
}

thread_local! {
    /// The page whose drags, and presses on a stop, the one listener of each ends
    /// ([`hear_drag_ends`], [`hear_stop_releases`]).
    static OPEN_PAGE: std::cell::Cell<Option<BookState>> = const { std::cell::Cell::new(None) };
    static HEARS_DRAG_ENDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Every element drag's end, dropped or not, ends this page's drags: the panes' targets,
/// the binder's and the timeline's. A source's own `ondragend` is not enough: a row or a
/// card drawn again mid-drag (another device renamed it, say) is a new node, and the
/// handler went with the old one, leaving the targets over every pane. rinch's listener
/// lives as long as the thread, so it is registered once, and hears whichever page is
/// open now (and nothing of a page that has left).
pub(super) fn hear_drag_ends(state: BookState) {
    OPEN_PAGE.with(|p| p.set(Some(state)));
    if HEARS_DRAG_ENDS.with(|h| h.replace(true)) {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    hear_stop_releases();
    rinch_core::on_element_drag_end(|| {
        if let Some(state) = OPEN_PAGE.with(|p| p.get()).filter(|s| s.live()) {
            every_drag_ended(state);
        }
    });
}

fn every_drag_ended(state: BookState) {
    fn clear<T: Clone + PartialEq + 'static>(signal: Signal<Option<T>>) {
        if signal.with(|v| v.is_some()) {
            signal.set(None);
        }
    }
    untracked(|| {
        drag_ended(state);
        clear(state.binder_drag);
        clear(state.binder_drop);
        clear(state.timeline_dragging);
        clear(state.timeline_drop);
        clear(state.ribbon_dragging);
        clear(state.ribbon_over);
        if state.ghost_visible.get() {
            state.ghost_visible.set(false);
        }
    });
}

/// The drag ended, dropped or not.
pub(super) fn drag_ended(state: BookState) {
    if untracked(|| state.pane_drag.get().is_some() || state.pane_drop.get().is_some()) {
        state.pane_drag.set(None);
        state.pane_drop.set(None);
    }
}

/// The pane showing what is being dragged, if one does: it offers no targets, and a drop
/// anywhere focuses it (§5.1, §8.1).
fn drag_shown(state: BookState) -> Option<PaneId> {
    let view = state.pane_drag.with(|d| d.as_ref().map(PaneDrag::view))?;
    state.layout.with(|l| l.find(&view))
}

/// Whether the panes offer drop targets now: something they can open is being dragged. One
/// at a time (tabs, stops), the pane in front is the one target (P10f).
fn dropping(state: BookState) -> bool {
    state.split && state.pane_drag.with(|d| d.is_some())
}

/// The drag is over pane `id`: which of its targets is under the pointer.
fn over_pane(state: BookState, id: PaneId) {
    let ctx = rinch_core::events::get_click_context();
    let zone = if drag_shown(state).is_some() || ctx.element_width <= 0.0 || ctx.element_height <= 0.0 {
        None
    } else {
        let (fx, fy) = (ctx.relative_x() / ctx.element_width, ctx.relative_y() / ctx.element_height);
        state.layout.with(|l| panes_model::drop_zone_drawn(l, drawn(state), id, fx, fy, room(state, id)))
    };
    if state.pane_drop.get() != Some((id, zone)) {
        state.pane_drop.set(Some((id, zone)));
    }
}

/// Dropped on pane `id`: opened where its target says, or, if a pane shows it already, that
/// pane focused (§8). Nothing in the binder moves.
fn dropped_on(state: BookState, store: AppStore, id: PaneId) {
    let Some(drag) = state.pane_drag.get() else { return };
    let zone = state.pane_drop.get().filter(|(on, _)| *on == id).and_then(|(_, zone)| zone).unwrap_or(DropZone::Here);
    drag_ended(state);
    // The binder's own drop is not this one.
    state.binder_drag.set(None);
    state.binder_drop.set(None);
    store.sidebar_open.set(false);
    if let Some(shown) = state.layout.with(|l| l.find(&drag.view())) {
        shown_there(state, shown);
        return;
    }
    if !can_show(state, store, &drag.view()) {
        // Gone while it was dragged: the opener says why, and the focus stays put.
        super::binder::open_row(state, store, &drag.id, drag.opens, How::Click);
        return;
    }
    surface::focus(state, id);
    let how = match zone {
        DropZone::Right => How::Edge(false),
        DropZone::Below => How::Edge(true),
        DropZone::Here => How::Click,
    };
    super::binder::open_row(state, store, &drag.id, drag.opens, how);
}

fn drop_class(state: BookState, id: PaneId) -> String {
    let mut class = String::from("pane-drop");
    match drag_shown(state) {
        Some(shown) if shown == id => class.push_str(" is-open-here"),
        Some(_) => {}
        None => match state.pane_drop.get() {
            Some((on, Some(zone))) if on == id => class.push_str(match zone {
                DropZone::Right => " is-right",
                DropZone::Below => " is-below",
                DropZone::Here => " is-here",
            }),
            _ => {}
        },
    }
    class
}

fn drop_style(state: BookState, size: (f32, f32), id: PaneId) -> String {
    match rect_of(state, size, id) {
        Some(r) => format!("left:{}px;top:{}px;width:{}px;height:{}px;", r.left, r.top, r.width, r.height),
        None => "display:none;".to_string(),
    }
}

/// What the author sees over the panes while a row is dragged: each pane's target under
/// the pointer, or the pane that shows the row already, outlined.
fn render_drops(__scope: &mut RenderScope, state: BookState, store: AppStore, size: Signal<(f32, f32)>, order: Memo<Vec<PaneId>>) -> NodeHandle {
    rsx! {
        div { class: "pane-drops", id: "pane-drops",
            for id in order.get() {
                div {
                    key: {id},
                    class: {move || drop_class(state, id)},
                    style: {move || drop_style(state, size.get(), id)},
                    data-pane: {id.to_string()},
                    ondragenter: move || over_pane(state, id),
                    ondragover: move || over_pane(state, id),
                    ondragleave: move || {
                        if state.pane_drop.get().is_some_and(|(on, _)| on == id) {
                            state.pane_drop.set(None);
                        }
                    },
                    ondrop: move || dropped_on(state, store, id),
                    div { class: "pd-zone" }
                    if drag_shown(state) == Some(id) {
                        span { class: "pd-label", "Open here" }
                    }
                }
            }
        }
    }
}

// ── The keyboard (§5.3) ──────────────────────────────────────────────────────

/// The panes' own keys, on both targets (rinch's `on_app_key`, which is asked before the
/// focused editor): Ctrl+Alt+arrows move the focus, Ctrl+Alt+Shift+→ and ↓ split the
/// focused pane right and down, Ctrl+Alt+W closes it, Ctrl+Alt+F turns its following of the
/// scene's POV on or off. Whether the key was the panes'.
///
/// GNOME keeps the arrow chords for its workspaces, so letters do the same: Ctrl+Alt+H, J,
/// K, U move left, down, right and up (an inverted T), and Ctrl+Alt+Shift+K and J split
/// right and down.
pub(super) fn pane_key(state: BookState, store: AppStore, e: &KeyEventData) -> bool {
    if e.is_up() {
        HELD.with(|h| {
            if h.borrow().as_deref() == Some(e.code.as_str()) {
                h.borrow_mut().take();
            }
        });
        return false;
    }
    if !e.is_down() {
        return false;
    }
    // A repeat only ever repeats the last key pressed, so any other press ends a hold.
    let held = HELD.with(|h| {
        let mut h = h.borrow_mut();
        let held = h.as_deref() == Some(e.code.as_str());
        if !held {
            h.take();
        }
        held
    });
    if !state.split || !e.ctrl || !e.alt || e.meta {
        return false;
    }
    let arrow = match e.key.as_str() {
        "ArrowLeft" => Some(Dir::Left),
        "ArrowRight" => Some(Dir::Right),
        "ArrowUp" => Some(Dir::Up),
        "ArrowDown" => Some(Dir::Down),
        _ => None,
    };
    let key = match (arrow, e.shift) {
        (Some(Dir::Right), true) => PaneKey::Split(false),
        (Some(Dir::Down), true) => PaneKey::Split(true),
        (Some(dir), false) => PaneKey::Focus(dir),
        (None, shift) => match (chord_letter(e), shift) {
            (Some('h'), false) => PaneKey::Focus(Dir::Left),
            (Some('j'), false) => PaneKey::Focus(Dir::Down),
            (Some('k'), false) => PaneKey::Focus(Dir::Right),
            (Some('u'), false) => PaneKey::Focus(Dir::Up),
            (Some('k'), true) => PaneKey::Split(false),
            (Some('j'), true) => PaneKey::Split(true),
            (Some('w'), false) => PaneKey::Close,
            (Some('f'), false) => PaneKey::Follow,
            _ => return false,
        },
        _ => return false,
    };
    // Held down, the system repeats the press: one split, close or toggle a press (and
    // the repeats are taken, so they type nothing). Moving the focus repeats, as arrows do.
    if held && !matches!(key, PaneKey::Focus(_)) {
        return true;
    }
    let took = untracked(|| match key {
        PaneKey::Split(below) => split_focused(state, store, below),
        PaneKey::Focus(dir) => focus_move(state, dir),
        PaneKey::Close => close_focused(state, store),
        PaneKey::Follow => toggle_follow(state, store),
    });
    if took {
        HELD.with(|h| *h.borrow_mut() = Some(e.code.clone()));
    }
    took
}

thread_local! {
    /// The key of the last pane key acted on, until it is let go or another key is pressed.
    static HELD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy)]
enum PaneKey {
    Split(bool),
    Focus(Dir),
    Close,
    Follow,
}

/// The letter a Ctrl+Alt press is the chord of, if it is one. Windows sends AltGr as
/// Ctrl+Alt and rinch's key event does not say which was held (it has no `AltGraph`), so
/// the key typed decides. A plain Latin letter is the chord, by the letter (AZERTY's and
/// Dvorak's W are where their W is). Another script goes by the key's place (a Russian
/// Ctrl+Alt+W types `ц`). Everything else is AltGr typing and left to be typed: a sign
/// (AltGr+W is `|` on a Czech layout), a digit, a dead key, or a Latin letter beyond a–z
/// (`å`, or Polish AltGr+L's `ł`).
fn chord_letter(e: &KeyEventData) -> Option<char> {
    let by_place = || e.code.strip_prefix("Key").filter(|l| l.len() == 1).and_then(|l| l.chars().next()).map(|c| c.to_ascii_lowercase());
    let mut chars = e.key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
        (Some(c), None) if latin_beyond_ascii(c) => None,
        (Some(c), None) if c.is_alphabetic() || c.is_control() => by_place(),
        (Some(_), None) => None,
        _ if e.key == "Dead" => None,
        _ => by_place(),
    }
}

/// An accented or otherwise extended Latin letter (Latin-1, the Latin Extended blocks and
/// the phonetic ones), `µ`, `ª` and `º` among them.
fn latin_beyond_ascii(c: char) -> bool {
    matches!(c,
        '\u{aa}' | '\u{b5}' | '\u{ba}' | '\u{c0}'..='\u{2af}' | '\u{1d00}'..='\u{1eff}'
        | '\u{2c60}'..='\u{2c7f}' | '\u{a720}'..='\u{a7ff}')
}

/// Ctrl+Alt+Shift+→ (↓): Split right (down) on the focused pane, as its strip's button.
fn split_focused(state: BookState, store: AppStore, below: bool) -> bool {
    let pane = state.focused();
    let side = room(state, pane.id);
    if (below && side.below) || (!below && side.right) {
        split(state, store, pane, below);
    } else if drawn(state) == Drawing::Stops {
        say(state, PHONE_SPLIT.to_string());
    } else {
        let layout = state.layout.get();
        say(state, format!("{}.", no_room(&layout)));
    }
    true
}

/// Ctrl+Alt+W: the focused pane's Close. Not the only pane's: it has no Close.
fn close_focused(state: BookState, store: AppStore) -> bool {
    if state.layout.with(|l| l.pane_count()) < 2 {
        return false;
    }
    close(state, store, state.focused());
    true
}

/// Ctrl+Alt+F: the focused pane follows the scene's POV, or stops following.
fn toggle_follow(state: BookState, store: AppStore) -> bool {
    let pane = state.focused();
    if super::follow::of(state, pane.id).is_some() {
        super::follow::set(state, store, pane, None);
        say(state, "This pane follows nothing now.".to_string());
    } else if super::follow::may_follow(state, pane) {
        super::follow::set(state, store, pane, Some(Follow::Pov));
    } else {
        say(state, "This pane shows the scene being written: follow its POV from another pane.".to_string());
    }
    true
}

/// What a split asked for on a phone says (§6.3).
const PHONE_SPLIT: &str = "Here a pane opens beside what you are reading: from a link, or a row\u{2019}s Open beside.";

// ── Presets (§5.4) ───────────────────────────────────────────────────────────

/// Preset `i` of [`panes_model::PRESETS`]: the panes it can keep stay, in reading order, the
/// focused one among them; the places left are filled by its list, skipping what a kept
/// pane shows; the rest are closed by the panes' own close, each written out first. A pane
/// holding text that cannot be written out is kept, and if there are more of those than
/// places, nothing changes and the page says why.
pub(super) fn use_preset(state: BookState, store: AppStore, i: usize) {
    state.presets_open.set(false);
    if !state.split || i >= panes_model::PRESETS.len() {
        return;
    }
    untracked(|| {
        let shape = panes_model::PRESETS[i];
        let focus = state.layout.with(|l| l.focus);
        // Asking writes each pane out (§7.4: a preset flushes every pane it changes).
        let stuck: Vec<PaneId> =
            state.all_panes().into_iter().filter(|p| p.id != focus && cannot_leave(state, store, *p)).map(|p| p.id).collect();
        let keep = |id: PaneId| stuck.contains(&id);
        let Some(closes) = state.layout.with(|l| l.preset_closes(shape, keep)) else {
            say(
                state,
                "A pane holds text that could not be saved, so the layout stays as it is. Copy that text first.".to_string(),
            );
            return;
        };
        // Nothing follows until the preset is up: a follow pane is not moved, nor its
        // target fetched, for each pane closed on the way.
        state.filling.set(true);
        let done = move || {
            state.filling.set(false);
            super::panes_store::save_soon(state);
        };
        for id in closes {
            let Some(pane) = state.pane(id) else { continue };
            if !surface::close(state, store, pane) {
                // It says why (`say_stuck`); what is closed stays closed.
                done();
                return;
            }
        }
        let mut next = state.layout.get();
        if next.apply_preset(shape, &panes_model::preset_fills(i), keep).is_none() {
            done();
            return;
        }
        let known: Vec<PaneId> = state.all_panes().iter().map(|p| p.id).collect();
        let fresh: Vec<(PaneId, View)> =
            next.panes().filter(|p| !known.contains(&p.id)).map(|p| (p.id, p.view.clone())).collect();
        // Each new pane starts empty and is filled by the path every open takes; nothing
        // follows until they are all up, as when the stored layout is put back.
        let mut blank = next.clone();
        for p in blank.columns.iter_mut().flat_map(|c| c.panes.iter_mut()) {
            if fresh.iter().any(|(id, _)| *id == p.id) {
                p.view = View::Empty;
            }
        }
        let made = rinch_core::batch(|| {
            let ms = super::open_ms::current(state, store);
            let made: Vec<PaneState> = fresh
                .iter()
                .map(|(id, _)| {
                    let pane = state.make_pane(*id);
                    pane.view.set(BookPane::Empty);
                    pane.manuscript.set(ms.clone());
                    pane
                })
                .collect();
            state.editor_writing.set(false);
            state.layout.set(blank);
            made
        });
        for pane in &made {
            surface::install(state, store, *pane);
        }
        for (id, view) in &fresh {
            if let (false, Some(pane)) = (view.is_empty(), state.pane(*id)) {
                show_view(state, store, pane, view, Move::Quiet);
            }
        }
        done();
        keyboard_to(state, focus, !crate::platform::touch_first());
    });
}

/// The presets: a row of small drawings of their shapes, over the stage's foot, opened from
/// the tools strip or the rail.
pub(super) fn render_presets(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let close = move || state.presets_open.set(false);
    let current = move || state.layout.with(|l| l.preset());
    let pop = rsx! {
        div {
            class: {move || if sheet(state) { "preset-pop is-rail" } else { "preset-pop" }},
            id: "preset-pop",
            role: "group",
            aria-label: "Layout presets",
            for (i, name) in panes_model::PRESET_NAMES.iter().copied().enumerate() {
                div {
                    key: {name},
                    class: {move || if current() == Some(i) { "preset is-on" } else { "preset" }},
                    role: "button",
                    tabindex: "0",
                    title: {name},
                    aria-label: {format!("Layout: {name}")},
                    aria-pressed: {move || if current() == Some(i) { "true" } else { "false" }},
                    onclick: move || use_preset(state, store, i),
                    onkeydown: move |e: &KeyEventData| key_presses(e) && { use_preset(state, store, i); true },
                    div { class: "preset-shape",
                        for (c, n) in panes_model::PRESETS[i].iter().copied().enumerate() {
                            div { key: {c}, class: "preset-col",
                                for r in 0..n {
                                    div { key: {r}, class: "preset-cell" }
                                }
                            }
                        }
                    }
                    span { class: "preset-name", {name} }
                }
            }
        }
    };
    // Escape and a press anywhere else close it, as the binder's ⋯ menu does. Escape gives
    // the keyboard back to what opened it (the Layout tool, in the strip or the rail).
    let opener: std::rc::Rc<std::cell::RefCell<Option<NodeHandle>>> = Default::default();
    let shown = pop.clone();
    let back_to = opener.clone();
    let on_escape = rinch_core::push_dismiss_handler_within(&pop, move || {
        if !state.presets_open.is_alive() || !shown.is_rendered() {
            return false;
        }
        state.presets_open.set(false);
        if let Some(tool) = back_to.borrow_mut().take().filter(|t| t.is_rendered()) {
            tool.focus();
        }
        true
    });
    __scope.on_cleanup(move || drop(on_escape));
    let backdrop = rsx! { div { class: "preset-backdrop", onclick: close } };
    backdrop.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
    // The first preset has the keyboard, so the arrows and Tab go on from there.
    let first = pop.clone();
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live() && state.presets_open.get() {
                if let Some(on) = first.query_selector(".preset.is-on").or_else(|| first.query_selector(".preset")) {
                    *opener.borrow_mut() = first.active_element();
                    on.focus();
                }
            }
        })
    });
    rsx! {
        Fragment {
            {backdrop}
            {pop}
        }
    }
}

// ── The drawing ──────────────────────────────────────────────────────────────

/// What a pane draws: one block per kind, so a chapter after a chapter keeps its editor's
/// page and only another kind of view builds a new one (the old one goes first: an editor
/// is mounted in one place at a time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    Manuscript,
    Scene,
    Note,
    Typography,
    BetaReaders,
    Timeline,
    Connections,
    History,
    Calendar,
    Empty,
}

fn shows(view: &BookPane) -> Shows {
    match view {
        BookPane::Chapters => Shows::Manuscript,
        BookPane::Editor(_) => Shows::Scene,
        BookPane::NoteEditor(_) => Shows::Note,
        BookPane::Typography => Shows::Typography,
        BookPane::BetaReaders => Shows::BetaReaders,
        BookPane::Timeline => Shows::Timeline,
        BookPane::Connections => Shows::Connections,
        BookPane::History => Shows::History,
        BookPane::Calendar => Shows::Calendar,
        BookPane::Empty => Shows::Empty,
    }
}

/// The panes in reading order.
fn in_order(state: BookState) -> Vec<PaneState> {
    let order: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
    order.into_iter().filter_map(|id| state.pane(id)).collect()
}

/// The stage: every pane, its place in definite pixels (§4.1, §4.2).
///
/// The pixels are the stage's own measured size shared out by the record
/// ([`panes_model::pane_rects`]: each column's width, each pane's height in its column),
/// written again whenever it is measured anew: the window, the binder turning into a sheet
/// or back, a handle. Never a track or a flex share left to the layout engine: on the
/// desktop that makes every keystroke measure the whole pane again (§17.3). The columns are
/// the grid's pixel tracks; the panes of a column share its one cell, each at its own top
/// and height.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, book_id: String) -> NodeHandle {
    let size: Signal<(f32, f32)> = Signal::new((0.0, 0.0));
    let pressed: Signal<Option<Grip>> = Signal::new(None);
    let order = Memo::new(move || in_order(state).iter().map(|p| p.id).collect::<Vec<_>>());
    // A handle pressed twice: the panes it lies between made equal (rinch has no
    // double-click event).
    let press = move |grip: Grip| -> bool {
        if pressed.get() == Some(grip) {
            pressed.set(None);
            state.resizing.set(None);
            state.layout.update(|l| match grip.row {
                None => l.equal_columns(),
                Some(_) => l.equal_rows(grip.col),
            });
            super::panes_store::save_soon(state);
            return false;
        }
        pressed.set(Some(grip));
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(DOUBLE_PRESS_MS, move || {
                if state.live() {
                    pressed.set(None);
                }
            })
        });
        true
    };
    let stage = rsx! {
        div { class: "pane-stage", id: "pane-stage",
            style: {move || stage_style(state, size.get())},
            for id in order.get() {
                div {
                    key: {id},
                    class: {move || slot_class(state, id)},
                    style: {move || slot_style(state, size.get(), id)},
                    {render_pane(__scope, state, store, id, book_id.clone())}
                }
            }
            for grip in grips(state) {
                div {
                    key: {grip.key()},
                    class: if grip.row.is_some() { "pane-grip is-row" } else { "pane-grip" },
                    role: "separator",
                    aria-orientation: if grip.row.is_some() { "horizontal" } else { "vertical" },
                    aria-label: if grip.row.is_some() { "Resize the panes above and below this line" } else { "Resize the panes beside this line" },
                    tabindex: "0",
                    style: {move || grip_style(state, size.get(), grip)},
                    onmousedown: move || {
                        if press(grip) {
                            start_resize(state, size.get(), grip);
                        }
                    },
                    onkeydown: move |e: &KeyEventData| {
                        let by = match (e.key.as_str(), grip.row.is_some()) {
                            ("ArrowLeft", false) | ("ArrowUp", true) => -32.0,
                            ("ArrowRight", false) | ("ArrowDown", true) => 32.0,
                            _ => return false,
                        };
                        if e.ctrl || e.alt {
                            return false;
                        }
                        let now = grip_px(state, size.get(), grip).unwrap_or(0.0);
                        resize(state, size.get(), grip, now + by);
                        true
                    },
                }
            }
            if dropping(state) {
                {render_drops(__scope, state, store, size, order)}
            }
            if state.resizing.get().is_some() {
                div {
                    class: {move || if state.resizing.get().is_some_and(|r| r.row.is_some()) { "pane-drag is-row" } else { "pane-drag" }},
                    onmousemove: move || {
                        let Some(r) = state.resizing.get() else { return };
                        let at = rinch_core::events::get_click_context();
                        let now = if r.row.is_some() { at.mouse_y } else { at.mouse_x } as f64;
                        resize(state, size.get(), Grip { col: r.col, row: r.row }, r.start_px + (now - r.start) as f32);
                    },
                    onmouseup: move || end_resize(state),
                    // Desktop: the overlay covers the window, so leaving it is leaving the
                    // window, where a release may never be heard (web: `mod.rs`'s window
                    // `mouseup`, and a move with no button held).
                    onmouseleave: move || {
                        #[cfg(not(target_arch = "wasm32"))]
                        end_resize(state);
                    },
                }
            }
        }
    };
    // Measured by the layout engine itself, whatever moved it.
    let bounds = stage.bounds_signal();
    __scope.create_effect(move || {
        let b = bounds.get();
        if b.width > 0.0 && b.height > 0.0 {
            size.set_if_changed((b.width.floor(), b.height.floor()));
            state.stage_px.set_if_changed(b.width.floor());
            state.stage_h.set_if_changed(b.height.floor());
            state.stage_at.set_if_changed((b.x, b.y));
        }
    });
    stage
}

fn stage_style(state: BookState, (width, height): (f32, f32)) -> String {
    if width <= 0.0 || height <= 0.0 {
        // Not measured yet (the first frame): nothing is drawn at a size that would be wrong.
        return "visibility:hidden;".to_string();
    }
    let tracks = match drawn(state) {
        Drawing::Columns => state.layout.with(|l| panes_model::column_px(width, l)),
        // One pane at a time: the focused one, the whole width (§6.2, §6.3).
        Drawing::Tabs | Drawing::Stops => vec![width],
    };
    let tracks: Vec<String> = tracks.iter().map(|w| format!("{w}px")).collect();
    format!("grid-template-columns:{};grid-template-rows:{height}px;", tracks.join(" "))
}

/// Is a pointer at `(x, y)` in the window reaching for a pane's strip (P10d): the top of
/// any pane drawn, a stacked one's included, while the chrome is faded for writing.
pub(super) fn reaching_for_a_strip(state: BookState, x: f64, y: f64) -> bool {
    if drawn(state) != Drawing::Columns {
        return false;
    }
    let (sx, sy) = stage_origin(state);
    let size = (state.stage_px.get(), state.stage_h.get());
    let rects = state.layout.with(|l| panes_model::pane_rects(size.0, size.1, l));
    super::chrome_zone::at_a_pane_top(
        x,
        y,
        rects.iter().map(|r| (sx + r.left as f64, sy + r.top as f64, r.width as f64)),
    )
}

/// Where the stage's top left corner is in the window now: measured at the moment on the
/// web (the stage can move without changing size, and the bounds signal hears some moves
/// only once they end), from the last layout pass on desktop, which runs before every
/// event is handled.
fn stage_origin(state: BookState) -> (f64, f64) {
    if let Some(stage) = crate::platform::document().and_then(|d| d.get_element_by_id("pane-stage")) {
        let at = stage.get_bounding_client_rect();
        return (at.left(), at.top());
    }
    let (x, y) = state.stage_at.get();
    (x as f64, y as f64)
}

/// Where pane `id` is drawn on a stage `width` × `height`: its place among the columns, or,
/// drawn one at a time (tabs, stops), the whole stage for the pane in front and nowhere for
/// the others. `None` for a pane not drawn.
fn rect_of(state: BookState, (width, height): (f32, f32), id: PaneId) -> Option<panes_model::PaneRect> {
    if drawn(state).one_at_a_time() {
        let front = state.layout.with(|l| l.focus) == id;
        return front.then_some(panes_model::PaneRect { id, col: 0, row: 0, left: 0.0, top: 0.0, width, height });
    }
    state.layout.with(|l| panes_model::pane_rects(width, height, l).into_iter().find(|r| r.id == id))
}

/// The width pane `id` is drawn at, in whole pixels: the one its column is given, whatever
/// its content does. `None` while it is not drawn (behind another tab or stop, or the stage
/// not measured yet). Reactive. What a view that lays itself out by its pane's width asks.
pub(super) fn drawn_width(state: BookState, id: PaneId) -> Option<f32> {
    rect_of(state, (state.stage_px.get(), state.stage_h.get()), id).map(|r| r.width).filter(|w| *w > 0.0)
}

/// A pane's place: its column's cell, at its own top and height (§4.2). Drawn one at a time
/// (tabs, stops: P10f) only the focused pane is drawn, the whole stage; the others stay as
/// they are, mounted and hidden, so nothing is flushed, closed or lost by a window getting
/// narrower, and a follow pane is retargeted while it is hidden.
fn slot_style(state: BookState, size: (f32, f32), id: PaneId) -> String {
    match rect_of(state, size, id) {
        Some(r) => format!(
            "grid-column:{};grid-row:1;align-self:start;margin-top:{}px;height:{}px;",
            r.col + 1,
            r.top,
            r.height
        ),
        None => "display:none;".to_string(),
    }
}

/// The lines between panes: one on the left of every column but the first, one above every
/// pane below another.
fn slot_class(state: BookState, id: PaneId) -> String {
    let at = state.layout.with(|l| {
        l.columns.iter().enumerate().find_map(|(c, col)| col.panes.iter().position(|p| p.id == id).map(|r| (c, r)))
    });
    let mut class = String::from("pane-slot");
    if drawn(state) == Drawing::Columns
        && let Some((c, r)) = at
    {
        if c > 0 {
            class.push_str(" after-col");
        }
        if r > 0 {
            class.push_str(" below");
        }
    }
    class
}

/// A handle: between column `col` and the next (`row` none), or between pane `row` of
/// column `col` and the pane below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Grip {
    col: usize,
    row: Option<usize>,
}

impl Grip {
    fn key(&self) -> usize {
        self.col * 8 + self.row.map_or(0, |r| r + 1)
    }
}

/// The handles, when the panes are drawn as columns.
fn grips(state: BookState) -> Vec<Grip> {
    if drawn(state) != Drawing::Columns {
        return Vec::new();
    }
    state.layout.with(|l| {
        let n = l.columns.len();
        let between = (0..n.saturating_sub(1)).map(|col| Grip { col, row: None });
        let rows = l
            .columns
            .iter()
            .enumerate()
            .flat_map(|(col, c)| (0..c.panes.len().saturating_sub(1)).map(move |r| Grip { col, row: Some(r) }));
        between.chain(rows).collect()
    })
}

/// The size of what handle `grip` moves: its column's width, or its pane's height.
fn grip_px(state: BookState, (width, height): (f32, f32), grip: Grip) -> Option<f32> {
    state.layout.with(|l| match grip.row {
        None => panes_model::column_px(width, l).get(grip.col).copied(),
        Some(row) => l.columns.get(grip.col).and_then(|c| panes_model::row_px(height, c).get(row).copied()),
    })
}

fn grip_style(state: BookState, (width, height): (f32, f32), grip: Grip) -> String {
    let rects = state.layout.with(|l| panes_model::pane_rects(width, height, l));
    match grip.row {
        None => {
            let px = state.layout.with(|l| panes_model::column_px(width, l));
            format!("left:{}px;", px.iter().take(grip.col + 1).sum::<f32>() - 3.0)
        }
        Some(row) => match rects.iter().find(|r| r.col == grip.col && r.row == row) {
            Some(r) => format!("left:{}px;width:{}px;top:{}px;", r.left, r.width, r.top + r.height - 3.0),
            None => "display:none;".to_string(),
        },
    }
}

fn start_resize(state: BookState, size: (f32, f32), grip: Grip) {
    let Some(start_px) = grip_px(state, size, grip) else { return };
    let at = rinch_core::events::get_click_context();
    let start = if grip.row.is_some() { at.mouse_y } else { at.mouse_x } as f64;
    state.resizing.set(Some(Resizing { col: grip.col, row: grip.row, start, start_px }));
}

/// A handle drag ends: at the release, wherever it is heard, or at the first move with no
/// button held (a release outside the window, never heard).
pub(super) fn end_resize(state: BookState) {
    if untracked(|| state.resizing.get().is_some()) {
        state.resizing.set(None);
    }
}

/// What handle `grip` moves drawn `px` wide (or high), the one after it taking the
/// difference, neither under its minimum ([`PANE_MIN_PX`], [`ROW_MIN_PX`]).
fn resize(state: BookState, (width, height): (f32, f32), grip: Grip, px: f32) {
    let whole = if grip.row.is_some() { height } else { width };
    if whole <= 0.0 {
        return;
    }
    state.layout.update(|l| match grip.row {
        None => {
            let drawn = panes_model::column_px(width, l);
            l.take_widths(&drawn);
            l.resize_column(grip.col, px / whole, PANE_MIN_PX / whole);
        }
        Some(row) => {
            let Some(drawn) = l.columns.get(grip.col).map(|c| panes_model::row_px(height, c)) else { return };
            l.take_heights(grip.col, &drawn);
            l.resize_row(grip.col, row, px / whole, ROW_MIN_PX / whole);
        }
    });
    super::panes_store::save_soon(state);
}

/// One pane: its strip, and the one view it shows.
fn render_pane(__scope: &mut RenderScope, page: BookState, store: AppStore, id: PaneId, book_id: String) -> NodeHandle {
    let Some(pane) = untracked(|| page.pane(id)) else {
        return rsx! { div { class: "pane" } };
    };
    // Everything in here is this pane's, whichever is focused.
    let state = page.at(pane);
    surface::watch(__scope, state, store, pane);
    let shown = Memo::new(move || pane.view.with(shows));
    let root = rsx! {
        div {
            class: {move || pane_class(state, pane)},
            data-pane: {id.to_string()},
            id: {format!("pane-{id}")},
            // Drawn one at a time, a pane is the panel of its tab or stop (§11).
            role: {move || if tabbed(state) { "tabpanel" } else { "region" }},
            tabindex: "-1",
            aria-label: {move || region_label(state, store, pane)},
            aria-current: {move || if state.layout.with(|l| l.focus) == id { "true" } else { "false" }},
            onmousedown: move || pressed_in(state, pane),
            onfocusin: move || took_keyboard(state, pane),
            if state.layout.with(|l| l.pane_count()) > 1 {
                {render_strip(__scope, state, store, pane)}
            }
            div { class: "pane-body",
                match shown.get() {
                    Shows::Manuscript => {
                        div { class: "pane-view",
                            {super::panes::manuscript::render(__scope, state, store, pane)}
                            {super::plain_list::render_pane(__scope, state, store, pane)}
                        }
                    }
                    Shows::Scene => {super::views::scene(__scope, state, store, pane, book_id.clone())}
                    Shows::Note => {super::views::note(__scope, state, store, pane, book_id.clone())}
                    Shows::Typography => {super::panes::typography::render(__scope, state, store, pane)}
                    Shows::BetaReaders => {super::views::beta_readers(__scope, state, store, pane)}
                    Shows::Timeline => {super::panes::notes::render(__scope, state, store, pane)}
                    Shows::Connections => {super::panes::connections::render(__scope, state, store, pane)}
                    Shows::History => {super::panes::history::render(__scope, state, store, pane)}
                    Shows::Calendar => {super::panes::calendar::render(__scope, state, store, pane)}
                    Shows::Empty => {render_empty(__scope, state, store, pane)}
                }
            }
        }
    };
    pane.root.set(Some(root.clone()));
    root
}

fn pane_class(state: BookState, pane: PaneState) -> String {
    let mut class = String::from("pane");
    let focused = state.layout.with(|l| l.focus) == pane.id;
    if state.layout.with(|l| l.pane_count()) > 1 {
        class.push_str(" is-beside");
        class.push_str(if focused { " on" } else { " off" });
    }
    if state.stage_px.get() > 0.0 && column_width(state, pane.id) < NARROW_PX {
        class.push_str(" is-narrow");
    }
    if is_short(state, pane.id) {
        class.push_str(" is-short");
    }
    // Two names for one animation, so a second flash in a row runs again.
    if let Some((id, n)) = state.flash.get()
        && id == pane.id
    {
        class.push_str(if n % 2 == 0 { " flash-a" } else { " flash-b" });
    }
    class
}

/// Below this a pane lays its view out as a phone does: the note's rail under its text, not
/// beside it.
const NARROW_PX: f32 = 720.0;

fn column_width(state: BookState, id: PaneId) -> f32 {
    let stage = state.stage_px.get();
    if drawn(state) != Drawing::Columns {
        return stage;
    }
    state.layout.with(|l| {
        let at = l.columns.iter().position(|c| c.panes.iter().any(|p| p.id == id)).unwrap_or(0);
        panes_model::column_px(stage, l).get(at).copied().unwrap_or(stage)
    })
}

/// Whether pane `id` is drawn under [`SHORT_PX`] high, stacked in a column (§4.2): it
/// folds. Only where the panes are drawn as columns: one drawn alone has the whole stage.
pub(super) fn is_short(state: BookState, id: PaneId) -> bool {
    let height = state.stage_h.get();
    if height <= 0.0 || drawn(state) != Drawing::Columns {
        return false;
    }
    state.layout.with(|l| {
        l.columns.iter().find(|c| c.panes.iter().any(|p| p.id == id)).is_some_and(|c| {
            let at = c.panes.iter().position(|p| p.id == id).unwrap_or(0);
            c.panes.len() > 1 && panes_model::row_px(height, c).get(at).is_some_and(|h| *h < SHORT_PX)
        })
    })
}

fn position(state: BookState, id: PaneId) -> (usize, usize) {
    state.layout.with(|l| (l.panes().position(|p| p.id == id).map_or(1, |i| i + 1), l.pane_count()))
}

/// Whether the panes are drawn as tabs or stops now, a tab (stop) each: one at a time, and
/// more than one of them.
fn tabbed(state: BookState) -> bool {
    drawn(state).one_at_a_time() && state.layout.with(|l| l.pane_count()) > 1
}

fn region_label(state: BookState, store: AppStore, pane: PaneState) -> String {
    let title = view_title(state, store, &pane_view(state, pane));
    let (at, of) = position(state, pane.id);
    if of == 1 { title } else { format!("{title}, pane {at} of {of}") }
}

fn pane_view(state: BookState, pane: PaneState) -> View {
    state.layout.with(|l| l.pane(pane.id).map(|p| p.view.clone())).unwrap_or(View::Empty)
}

/// Whether what `pane` shows is in the trash: deleted on another device while it was open
/// here (it stays, and what is typed in it is kept), or opened from the trash.
fn in_trash(state: BookState, store: AppStore, pane: PaneState) -> bool {
    store.binder.with(|_| ());
    pane.node().is_some_and(|id| {
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| p.tree().is_deleted(&id)).unwrap_or(false)
    })
}

/// The pane's save line as a dot: (class, what it says).
fn save_dot(pane: PaneState) -> Option<(&'static str, &'static str)> {
    let status = match pane.view.get() {
        BookPane::Editor(_) => pane.save_status,
        BookPane::NoteEditor(_) => pane.note_status,
        _ => return None,
    };
    Some(match surface::shown_status(pane.id, status) {
        "saved" | "queued" => ("ok", "Saved"),
        "opening" => ("wait", "Opening\u{2026}"),
        "unsaved" => ("wait", "Unsaved"),
        "not-read" => ("bad", "Not opened for saving"),
        "heading-refused" => ("bad", "Title or colour not saved"),
        _ => ("bad", "Not saved"),
    })
}

/// A press on a strip's button is the button's: it must not give the keyboard to the pane
/// (that is for what the button does).
fn key_presses(e: &KeyEventData) -> bool {
    e.key == "Enter" || e.is_space()
}

/// The strip across the top of a pane (§4.3), drawn with two panes or more.
fn render_strip(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let id = pane.id;
    let menu_open = move || state.pane_menu.get() == Some(id);
    rsx! {
        div { class: "pane-strip",
            if back_to(state, store, pane).is_some() {
                div {
                    class: "ps-btn ps-back", role: "button", tabindex: "0", aria-label: "Back", title: "Back",
                    onclick: move || back(state, store, pane),
                    onkeydown: move |e: &KeyEventData| key_presses(e) && { back(state, store, pane); true },
                    {render_tabler_icon(__scope, TablerIcon::ArrowLeft, TablerIconStyle::Outline)}
                }
            }
            div { class: "pane-crumb",
                for (i, part) in crumb(state, store, &pane_view(state, pane)).into_iter().enumerate() {
                    span { key: {format!("{i}:{part}")}, class: "crumb-part", {part.clone()} }
                }
            }
            if save_dot(pane).is_some() {
                span {
                    class: {move || format!("pane-dot {}", save_dot(pane).map_or("", |d| d.0))},
                    title: {move || save_dot(pane).map_or("", |d| d.1).to_string()},
                    role: "img",
                    aria-label: {move || save_dot(pane).map_or("", |d| d.1).to_string()},
                }
            }
            if in_trash(state, store, pane) {
                span { class: "pane-badge is-trash", "In the trash" }
            }
            {super::follow::render_badge(__scope, state, store, pane)}
            span { class: "sp" }
            div { class: "pane-tools",
                if room(state, id).right {
                    div {
                        class: "ps-btn ps-split", role: "button", tabindex: "0", aria-label: "Split right", title: "Split right",
                        onclick: move || split(state, store, pane, false),
                        onkeydown: move |e: &KeyEventData| key_presses(e) && { split(state, store, pane, false); true },
                        {render_tabler_icon(__scope, TablerIcon::LayoutColumns, TablerIconStyle::Outline)}
                    }
                }
                if room(state, id).below {
                    div {
                        class: "ps-btn ps-split-down", role: "button", tabindex: "0", aria-label: "Split down", title: "Split down",
                        onclick: move || split(state, store, pane, true),
                        onkeydown: move |e: &KeyEventData| key_presses(e) && { split(state, store, pane, true); true },
                        {render_tabler_icon(__scope, TablerIcon::LayoutRows, TablerIconStyle::Outline)}
                    }
                }
                div {
                    class: "ps-btn ps-more", role: "button", tabindex: "0", aria-label: "More", title: "More",
                    aria-expanded: {move || if menu_open() { "true" } else { "false" }},
                    onclick: move || toggle_menu(state, id),
                    onkeydown: move |e: &KeyEventData| key_presses(e) && { toggle_menu(state, id); true },
                    {render_tabler_icon(__scope, TablerIcon::Dots, TablerIconStyle::Outline)}
                }
                div {
                    class: "ps-btn ps-close", role: "button", tabindex: "0", aria-label: "Close this pane", title: "Close",
                    onclick: move || close(state, store, pane),
                    onkeydown: move |e: &KeyEventData| key_presses(e) && { close(state, store, pane); true },
                    {render_tabler_icon(__scope, TablerIcon::X, TablerIconStyle::Outline)}
                }
            }
            if menu_open() {
                div { class: "pane-menu-away", onclick: move || state.pane_menu.set(None) }
                div { class: "pane-menu", role: "menu",
                    if super::follow::may_follow(state, pane) {
                        div { class: "pane-menu-head", "Follow the scene\u{2019}s" }
                        for (follow, name) in [(Some(Follow::Pov), "POV"), (Some(Follow::Setting), "Setting"), (Some(Follow::When), "When"), (None, "Off")] {
                            div {
                                key: {name},
                                class: {move || if super::follow::of(state, id) == follow { "pane-menu-item is-set" } else { "pane-menu-item" }},
                                role: "menuitemradio", tabindex: "0",
                                aria-checked: {move || if super::follow::of(state, id) == follow { "true" } else { "false" }},
                                onclick: move || set_follow(state, store, pane, follow),
                                onkeydown: move |e: &KeyEventData| key_presses(e) && { set_follow(state, store, pane, follow); true },
                                {name}
                            }
                        }
                        div { class: "pane-menu-rule" }
                    }
                    div {
                        class: "pane-menu-item", role: "menuitem", tabindex: "0",
                        onclick: move || close_others(state, store, pane),
                        onkeydown: move |e: &KeyEventData| key_presses(e) && { close_others(state, store, pane); true },
                        "Close others"
                    }
                }
            }
        }
    }
}

fn toggle_menu(state: BookState, id: PaneId) {
    state.pane_menu.update(|open| *open = if *open == Some(id) { None } else { Some(id) });
}

fn set_follow(state: BookState, store: AppStore, pane: PaneState, follow: Option<Follow>) {
    state.pane_menu.set(None);
    super::follow::set(state, store, pane, follow);
}

/// An empty pane (§3.2): why it is empty if something went, and what could go in it.
fn render_empty(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let offers = move || -> Vec<(String, View)> {
        store.binder.with(|_| ());
        let shown: Vec<View> = state.layout.with(|l| l.panes().map(|p| p.view.clone()).collect());
        let mut seen: Vec<(String, View)> = Vec::new();
        for view in state.opened.get() {
            if !shown.contains(&view) && still_there(state, store, &view) && seen.len() < 6 {
                seen.push((view_title(state, store, &view), view));
            }
        }
        seen
    };
    rsx! {
        div { class: "pane-empty",
            if pane.gone.get().is_some() {
                p { class: "pane-empty-gone", role: "status", {move || pane.gone.get().unwrap_or_default()} }
            }
            p { class: "pane-empty-say", "Open something from the binder." }
            if super::follow::may_follow(state, pane) {
                div { class: "pane-empty-list",
                    div { class: "pane-empty-head", "Or keep beside the scene you are writing" }
                    for (follow, name) in [(Follow::Pov, "Its POV character"), (Follow::Setting, "Its setting"), (Follow::When, "Its place on the timeline")] {
                        div {
                            key: {name},
                            class: "pane-empty-row", role: "button", tabindex: "0",
                            onclick: move || set_follow(state, store, pane, Some(follow)),
                            onkeydown: move |e: &KeyEventData| key_presses(e) && { set_follow(state, store, pane, Some(follow)); true },
                            {name}
                        }
                    }
                }
            }
            if !offers().is_empty() {
                div { class: "pane-empty-list",
                    div { class: "pane-empty-head", "Opened lately" }
                    for offer in offers() {
                        {render_offer(__scope, state, store, offer)}
                    }
                }
            }
        }
    }
}

/// One of the things opened lately, by its title.
fn render_offer(__scope: &mut RenderScope, state: BookState, store: AppStore, offer: (String, View)) -> NodeHandle {
    let (title, view) = offer;
    let by_key = view.clone();
    rsx! {
        div {
            class: "pane-empty-row is-recent", role: "button", tabindex: "0",
            onclick: move || open_recent(state, store, &view),
            onkeydown: move |e: &KeyEventData| key_presses(e) && { open_recent(state, store, &by_key); true },
            {title.clone()}
        }
    }
}

fn open_recent(state: BookState, store: AppStore, view: &View) {
    if let Some(pane) = place(state, store, view, How::Click) {
        show_view(state, store, pane, view, Move::Open);
    }
}

// ── Tabs and stops (§6.2, §6.3) ──────────────────────────────────────────────

/// How long a stop is held down to close it (§6.3).
const LONG_PRESS_MS: u32 = 550;

/// How far a press may move and still be a long press, not a swipe along the switcher.
const LONG_PRESS_SLOP_PX: f32 = 10.0;

/// Which switcher [`render_switcher`] draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Switcher {
    /// The tab strip across the top (769–999px, or where the columns do not fit).
    Tabs,
    /// The phone's switcher along the bottom.
    Stops,
}

/// Whether `which` is drawn now: the panes drawn one at a time that way, more than one of
/// them, and for the stops, not while the author writes with the chrome away (not where
/// only the sidebar fades) or a phone's keyboard is up (§6.3).
pub(super) fn switcher_shown(state: BookState, store: AppStore, which: Switcher) -> bool {
    let want = match which {
        Switcher::Tabs => Drawing::Tabs,
        Switcher::Stops => Drawing::Stops,
    };
    state.split
        && drawn(state) == want
        && state.layout.with(|l| l.pane_count()) > 1
        && !(which == Switcher::Stops
            && ((state.editor_writing.get() && store.chrome_fade.get().fades_toolbar()) || state.keyboard_up.get()))
}

/// Bring pane `id` to the front (its tab or stop pressed): focused, and the keyboard put
/// in its text (not on a phone, where that would bring up the keyboard for a look).
fn select_tab(state: BookState, id: PaneId) {
    surface::focus(state, id);
    keyboard_to(state, id, !crate::platform::touch_first());
}

/// After a key moved the selection along the strip: the keyboard on the tab now selected,
/// once it is drawn (the WAI-ARIA tabs pattern, §11).
fn keyboard_to_tab(strip: NodeHandle, state: BookState, id: PaneId) {
    // Now, where the tab is drawn already (a key along the strip), so a second key pressed
    // at once starts from it; and again once drawn, for a tab the strip is drawing.
    if let Some(tab) = strip.query_selector(&format!("[data-tab=\"{id}\"]")) {
        tab.focus();
    }
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live()
                && let Some(tab) = strip.query_selector(&format!("[data-tab=\"{id}\"]"))
            {
                tab.focus();
            }
        })
    });
}

/// The tab strip (§6.2) or the phone's switcher (§6.3): one tab per pane, in reading order,
/// with what it shows, a dot if it follows the scene being written, and (tabs) a close ×.
/// The focused pane is the selected tab. A `tablist` (§11): ← → (↑ ↓) and Home, End move
/// along it, Enter puts the keyboard in the pane, Delete closes it. A stop is closed by a
/// long press.
pub(super) fn render_switcher(__scope: &mut RenderScope, state: BookState, store: AppStore, which: Switcher) -> NodeHandle {
    let order = Memo::new(move || in_order(state).iter().map(|p| p.id).collect::<Vec<_>>());
    // The strip itself, for the key handlers (a signal: they are copied into every tab).
    let strip_node: Signal<Option<NodeHandle>> = Signal::new(None);
    let on_key = move |id: PaneId, e: &KeyEventData| -> bool {
        // Ctrl+Alt+arrows are the panes' own (`pane_key`), Ctrl+Home the browser's.
        if e.ctrl || e.alt || e.meta {
            return false;
        }
        let order = order.get();
        if let Some(to) = panes_model::tab_key(&order, id, e.key.as_str()) {
            surface::focus(state, to);
            state.focus_guard.set(None);
            if let Some(strip) = untracked(|| strip_node.get()) {
                keyboard_to_tab(strip, state, to);
            }
            return true;
        }
        if key_presses(e) {
            surface::focus(state, id);
            keyboard_after_press(state, id, true);
            return true;
        }
        match e.key.as_str() {
            "Delete" | "Backspace" => {
                if let Some(pane) = state.pane(id) {
                    close(state, store, pane);
                    let heir = state.layout.with(|l| l.focus);
                    if let Some(strip) = untracked(|| strip_node.get()) {
                        keyboard_to_tab(strip, state, heir);
                    }
                }
                true
            }
            _ => false,
        }
    };
    let strip = rsx! {
        div {
            class: if which == Switcher::Stops { "pane-switch is-stops" } else { "pane-switch is-tabs" },
            id: if which == Switcher::Stops { "pane-stops" } else { "pane-tabs" },
            role: "tablist",
            aria-label: "Panes",
            aria-orientation: "horizontal",
            for id in order.get() {
                div {
                    key: {id},
                    class: {move || if state.layout.with(|l| l.focus) == id { "pane-tab-wrap on" } else { "pane-tab-wrap" }},
                    role: "presentation",
                    div {
                        class: "pane-tab",
                        role: "tab",
                        id: {format!("pane-tab-{id}")},
                        data-tab: {id.to_string()},
                        aria-controls: {format!("pane-{id}")},
                        aria-selected: {move || if state.layout.with(|l| l.focus) == id { "true" } else { "false" }},
                        tabindex: {move || if state.layout.with(|l| l.focus) == id { "0" } else { "-1" }},
                        title: {move || tab_title(state, store, id)},
                        onclick: move || {
                            if state.stop_pressed_long.get() == Some(id) {
                                // The release of the press that closed it.
                                state.stop_pressed_long.set(None);
                                return;
                            }
                            select_tab(state, id);
                        },
                        onmousedown: move || {
                            if which == Switcher::Stops {
                                press_stop(state, store, id);
                            }
                        },
                        onmousemove: move || {
                            let at = rinch_core::events::get_click_context();
                            if let Some((pressed, (x, y), _)) = state.stop_press.get()
                                && pressed == id
                                && ((at.mouse_x - x).abs() > LONG_PRESS_SLOP_PX || (at.mouse_y - y).abs() > LONG_PRESS_SLOP_PX)
                            {
                                state.stop_press.set(None);
                            }
                        },
                        onmouseup: move || stop_released(state),
                        // Only the pressed stop's own: a press that lands with no move first
                        // (a touch) is followed by the leave of the stop the pointer was on.
                        onmouseleave: move || {
                            if state.stop_press.get().is_some_and(|(pressed, _, _)| pressed == id) {
                                state.stop_press.set(None);
                            }
                        },
                        // A phone's own long press opens no menu over the stop: the press
                        // closes it (above).
                        oncontextmenu: move || {},
                        onkeydown: move |e: &KeyEventData| on_key(id, e),
                        span { class: "pane-tab-title", {move || tab_title(state, store, id)} }
                        if super::follow::of(state, id).is_some() {
                            span { class: "pane-tab-follow", role: "img", aria-label: "Following the scene", title: "Following the scene" }
                        }
                    }
                    if which == Switcher::Tabs {
                        div {
                            class: "pane-tab-x",
                            role: "button",
                            // The press leaves the keyboard where it is: closing a tab
                            // behind the one being written in must not take it away.
                            data-nofocus: "true",
                            tabindex: "-1",
                            aria-label: {move || format!("Close {}", tab_title(state, store, id))},
                            title: "Close",
                            onclick: move || {
                                if let Some(pane) = state.pane(id) {
                                    close(state, store, pane);
                                }
                            },
                            {render_tabler_icon(__scope, TablerIcon::X, TablerIconStyle::Outline)}
                        }
                    }
                }
            }
        }
    };
    strip_node.set(Some(strip.clone()));
    // The selected tab in view, as the strip scrolls sideways past the width.
    let shown = strip.clone();
    __scope.create_effect(move || {
        let focus = state.layout.with(|l| l.focus);
        let shown = shown.clone();
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(0, move || {
                if state.live()
                    && let Some(tab) = shown.query_selector(&format!("[data-tab=\"{focus}\"]"))
                {
                    tab.scroll_into_view();
                }
            })
        });
    });
    strip
}

/// Whether a phone's keyboard is on the screen: the visual viewport (`seen`) is a quarter or
/// more shorter than the window (`inner`), in the window's own pixels: pinch zoom (`scale`)
/// shows less of the page at a time and is no keyboard.
pub(super) fn keyboard_is_up(inner: f64, seen: f64, scale: f64) -> bool {
    inner > 0.0 && seen * scale < inner * 0.75
}

/// What a tab or a stop says: what its pane shows.
fn tab_title(state: BookState, store: AppStore, id: PaneId) -> String {
    let view = state.layout.with(|l| l.pane(id).map(|p| p.view.clone())).unwrap_or(View::Empty);
    view_title(state, store, &view)
}

/// A press on stop `id` began: held [`LONG_PRESS_MS`] without moving or letting go, it
/// closes the stop (§6.3), and the pane that was in front as it began is in front again (a
/// mouse's click, at the press, selects the stop first). A stop that cannot be closed (its
/// text has nowhere to go) says so, as its Close does. The main button only.
fn press_stop(state: BookState, store: AppStore, id: PaneId) {
    let at = rinch_core::events::get_click_context();
    if at.button != rinch_core::events::MouseButton::Left {
        return;
    }
    let front = state.layout.with(|l| l.focus);
    let n = state.stop_press.get().map_or(1, |(_, _, n)| n.wrapping_add(1));
    state.stop_pressed_long.set(None);
    state.stop_press.set(Some((id, (at.mouse_x, at.mouse_y), n)));
    #[cfg(not(target_arch = "wasm32"))]
    hold_stop(state, (at.mouse_x, at.mouse_y));
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(LONG_PRESS_MS, move || {
            if !state.live() || state.stop_press.get().is_none_or(|(p, _, m)| p != id || m != n) {
                return;
            }
            state.stop_press.set(None);
            state.stop_pressed_long.set(Some(id));
            close_pressed(state, store, id, front);
        })
    });
}

/// Close stop `id`, held down, and go back to `front`, the pane that was in front before.
fn close_pressed(state: BookState, store: AppStore, id: PaneId, front: PaneId) {
    let Some(pane) = state.pane(id) else { return };
    let back = front != id && state.pane(front).is_some();
    if back && state.layout.with(|l| l.focus) == id {
        surface::focus(state, front);
    }
    close(state, store, pane);
    if back && state.layout.with(|l| l.focus) == front {
        // The press had the keyboard, on a stop that is gone.
        write_on_in(state, front);
    }
}

/// The press on a stop is over: let go, or taken over by the browser for a swipe or a
/// system gesture. The click a release still ends in is asked about first ([`press_stop`]).
fn stop_released(state: BookState) {
    untracked(|| {
        state.stop_press.set_if_changed(None);
        if state.stop_pressed_long.get().is_some() {
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(0, move || {
                    if state.live() {
                        state.stop_pressed_long.set(None);
                    }
                })
            });
        }
    });
}

/// Desktop: the press on a stop holds the pointer, so that its end is heard wherever it
/// comes and however: let go, moved away, or taken away with no release (the window lost
/// the keyboard, the system took the touch over). The stop's own handlers hear only what
/// happens over it, and never a press taken away.
///
/// As the page: a press that closes its stop outlives it.
#[cfg(not(target_arch = "wasm32"))]
fn hold_stop(state: BookState, (x, y): (f32, f32)) {
    state.owner.run(|| {
        Drag::absolute()
            .on_move(move |to_x, to_y| {
                if (to_x - x).abs() > LONG_PRESS_SLOP_PX || (to_y - y).abs() > LONG_PRESS_SLOP_PX {
                    state.stop_press.set_if_changed(None);
                }
            })
            .on_end(move |_, _| stop_released(state))
            .on_cancel(move |_, _| stop_released(state))
            .start();
    });
}

/// Web: hear every release and every cancelled touch, wherever it ends: a stop hears only
/// those over it, and no cancel. On the window for as long as the thread lives, so added
/// once ([`hear_drag_ends`]), for whichever page is open.
#[cfg(target_arch = "wasm32")]
fn hear_stop_releases() {
    use wasm_bindgen::JsCast;
    let Some(window) = crate::platform::window() else { return };
    let ended = wasm_bindgen::closure::Closure::wrap(Box::new(move |_: web_sys::Event| {
        if let Some(state) = OPEN_PAGE.with(|p| p.get()).filter(|s| s.live()) {
            stop_released(state);
        }
    }) as Box<dyn FnMut(_)>);
    for name in ["pointerup", "pointercancel"] {
        window.add_event_listener_with_callback_and_bool(name, ended.as_ref().unchecked_ref(), true).ok();
    }
    ended.forget();
    // On Linux a middle click pastes the selection into whatever has the keyboard: after a
    // press that leaves it in the text, into the scene. There is no `mouseup` to refuse after
    // such a press, so the paste is, up to the next press or key.
    let refuse = std::cell::Cell::new(false);
    let middle = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
        match event.type_().as_str() {
            "pointerdown" => {
                let button = event.dyn_ref::<web_sys::MouseEvent>().map(|e| e.button());
                let on = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                let nofocus = on.and_then(|el| el.closest("[data-nofocus]").ok().flatten()).is_some();
                refuse.set(button == Some(1) && nofocus);
            }
            "keydown" => refuse.set(false),
            _ if refuse.get() => {
                event.prevent_default();
                event.stop_immediate_propagation();
            }
            _ => {}
        }
    }) as Box<dyn FnMut(_)>);
    for name in ["pointerdown", "keydown", "paste"] {
        window.add_event_listener_with_callback_and_bool(name, middle.as_ref().unchecked_ref(), true).ok();
    }
    middle.forget();
}

/// The message line at the foot of the stage, said aloud too.
pub(super) fn render_toast(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let stuck_pane = move || state.pane_toast.get().and_then(|(_, pane)| pane);
    let let_go = move || {
        if let Some(pane) = stuck_pane().and_then(|id| state.pane(id)) {
            discard(state, store, pane);
        }
    };
    rsx! {
        div {
            // Above a phone's switcher, never over it: found covering the stop it named.
            class: {move || if switcher_shown(state, store, Switcher::Stops) { "pane-toast above-stops" } else { "pane-toast" }},
            role: "status",
            aria-live: "polite",
            style: {move || if state.pane_toast.get().is_some() { "" } else { "display:none;" }},
            span { {move || state.pane_toast.get().map(|(text, _)| text).unwrap_or_default()} }
            if stuck_pane().is_some() {
                span {
                    class: "pane-toast-act", role: "button", tabindex: "0",
                    onclick: let_go,
                    onkeydown: move |e: &KeyEventData| key_presses(e) && { let_go(); true },
                    "Discard that text"
                }
            }
            span { class: "pane-toast-x", role: "button", aria-label: "Dismiss", onclick: move || state.pane_toast.set(None), "\u{2715}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with split panes on, and pane `n` of `views.len()` columns showing each scene,
    /// focused on the first.
    fn page(views: &[&str]) -> (BookState, AppStore) {
        let state = BookState::make("book-preset-tests", 0, true);
        let store = AppStore::new();
        let first = state.focused();
        let mut layout = state.layout.get();
        let mut from = first.id;
        let mut ids = vec![first.id];
        for _ in 1..views.len() {
            from = layout.split_right(from).expect("room for a column");
            ids.push(from);
        }
        layout.focus_pane(first.id);
        state.layout.set(layout);
        for (i, id) in ids.iter().enumerate() {
            let pane = if i == 0 { first } else { state.make_pane(*id) };
            surface::set_view(state, store, pane, BookPane::Editor(views[i].to_string()));
            pane.loaded.set(Some(views[i].to_string()));
        }
        surface::focus(state, first.id);
        (state, store)
    }

    #[test]
    fn a_preset_closes_through_the_panes_own_close_and_writes_each_out_first() {
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        // Typed into the last pane, inside its debounce.
        let last = state.pane(ids[2]).unwrap();
        last.dirty.set(true);
        last.save_status.set("unsaved");
        use_preset(state, store, 1);
        assert!(!last.dirty.get(), "its edit was written before it was closed");
        assert_eq!(last.save_status.get(), "saved");
        assert!(state.pane(ids[2]).is_none() && state.layout.with(|l| l.pane(ids[2]).is_none()));
        let kept: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        assert_eq!(kept, vec![ids[0], ids[1]], "the focused pane and the next, in reading order");
        assert_eq!(state.layout.with(|l| l.focus), ids[0]);
        assert_eq!(state.layout.with(|l| l.preset()), Some(1));
        assert_eq!(state.panes.with(|p| p.len()), 2, "a PaneState for each pane, and no more");
    }

    #[test]
    fn a_preset_makes_its_new_panes_and_fills_them() {
        let (state, store) = page(&["harbour"]);
        use_preset(state, store, 3);
        let panes: Vec<(View, Option<Follow>)> =
            state.layout.with(|l| l.panes().map(|p| (p.view.clone(), p.follow)).collect());
        assert_eq!(panes.len(), 3);
        assert_eq!(panes[0], (View::Node("harbour".into()), None));
        assert_eq!(panes[1].1, Some(Follow::Pov));
        assert_eq!(panes[2], (View::Timeline, Some(Follow::When)));
        let timeline = state.layout.with(|l| l.panes().nth(2).map(|p| p.id)).unwrap();
        assert_eq!(state.pane(timeline).unwrap().view.get(), BookPane::Timeline, "drawn as it is named");
        assert_eq!(state.panes.with(|p| p.len()), 3);
        assert!(!state.filling.get());
        // Back to one: the two it made are closed, the scene stays focused.
        use_preset(state, store, 0);
        assert_eq!(state.layout.with(|l| l.pane_count()), 1);
        assert_eq!(state.focused().view.get(), BookPane::Editor("harbour".into()));
    }

    #[test]
    fn a_pane_holding_text_that_cannot_be_saved_keeps_the_layout() {
        let (state, store) = page(&["harbour", "cliff"]);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        let other = state.pane(ids[1]).unwrap();
        // Typed, and still not written once flushed: its document could not be opened here.
        other.dirty.set(true);
        crate::local_store::not_opened_for_test(other.id);
        assert!(cannot_leave(state, store, other));
        let before = state.layout.get();
        use_preset(state, store, 0);
        assert_eq!(state.layout.get(), before, "nothing changed");
        assert!(state.pane(other.id).is_some() && other.dirty.get(), "the text is where it was");
        assert!(state.pane_toast.get().is_some_and(|(t, _)| t.contains("could not be saved")));
        // With a place for it, it is kept and another goes.
        let mut three = state.layout.get();
        let r = three.split_right(other.id).unwrap();
        three.focus_pane(ids[0]);
        state.layout.set(three);
        let extra = state.make_pane(r);
        surface::set_view(state, store, extra, BookPane::Editor("ford".into()));
        surface::focus(state, ids[0]);
        use_preset(state, store, 1);
        let kept: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        assert_eq!(kept, vec![ids[0], other.id]);
        crate::local_store::release_surface(other.id);
    }

    fn opened(l: &mut Layout, id: PaneId, name: &str) {
        l.open(View::Node(name.into()), Placement::Here(id));
    }

    #[test]
    fn a_pane_taken_for_want_of_room_says_whether_every_pane_is_in_use() {
        // Three columns of one pane each, in a window too low for one below: all in use.
        let mut l = Layout::single(View::Node("a".into()));
        let b = l.split_right(1).unwrap();
        let c = l.split_right(b).unwrap();
        opened(&mut l, b, "b");
        opened(&mut l, c, "c");
        assert_eq!(no_room(&l), "All three panes are in use");
        // One stacked, the others not: another column may have room below, so not "all".
        let d = l.split_down(c).unwrap();
        opened(&mut l, d, "d");
        assert_eq!(no_room(&l), "There is no room for another pane beside this one");
        // Two columns in a window too narrow for a third.
        let mut two = Layout::single(View::Node("a".into()));
        let r = two.split_right(1).unwrap();
        opened(&mut two, r, "r");
        assert_eq!(no_room(&two), "There is no room for another pane beside this one");
        // Nine.
        for top in [1, b, c] {
            while l.columns.iter().find(|col| col.panes.iter().any(|p| p.id == top)).unwrap().panes.len() < 3 {
                let last = l.columns.iter().find(|col| col.panes.iter().any(|p| p.id == top)).unwrap().panes.last().unwrap().id;
                let n = l.split_down(last).unwrap();
                opened(&mut l, n, &format!("x{n}"));
            }
        }
        assert_eq!(l.pane_count(), 9);
        assert_eq!(no_room(&l), "All nine panes are in use");
    }

    fn chord(key: &str, code: &str) -> KeyEventData {
        KeyEventData::new(key, code).with_modifiers(true, false, true, false)
    }

    fn released(key: &str, code: &str) -> KeyEventData {
        chord(key, code).with_kind(rinch_core::events::KeyEventKind::Up)
    }

    #[test]
    fn altgr_text_is_not_a_pane_key() {
        // Windows sends AltGr as Ctrl+Alt: on a Czech, Slovak, Hungarian or Croatian layout
        // AltGr+W types `|` and AltGr+F `[`. They are typing, not the pane's keys.
        let (state, store) = page(&["harbour", "cliff"]);
        assert!(!pane_key(state, store, &chord("|", "KeyW")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 2, "no pane closed");
        assert!(!pane_key(state, store, &chord("[", "KeyF")));
        assert!(state.layout.with(|l| l.panes().all(|p| p.follow.is_none())), "nothing follows");
        assert!(!pane_key(state, store, &chord("Dead", "KeyF")), "nor a dead key AltGr makes");
        // A Latin layout goes by the letter it types (Dvorak's W is where QWERTY has `,`)…
        assert!(!pane_key(state, store, &chord("z", "KeyW")), "AZERTY's Z, where QWERTY has W");
        assert!(pane_key(state, store, &chord("w", "Comma")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 1);
        // …another script by the key's place: a Russian Ctrl+Alt+W types `ц`.
        let (state, store) = page(&["harbour", "cliff"]);
        assert!(pane_key(state, store, &chord("ц", "KeyW")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 1);
    }

    #[test]
    fn an_accented_latin_letter_is_typing_wherever_its_key_is() {
        // AltGr+W types `å` on some layouts, AltGr+L `ł` on a Polish one: typed, though
        // the key's place says W, F or a pane move.
        let (state, store) = page(&["harbour", "cliff"]);
        for (key, code) in [("å", "KeyW"), ("Å", "KeyW"), ("é", "KeyF"), ("đ", "KeyF"), ("ł", "KeyK"), ("Í", "KeyJ"), ("ú", "KeyU"), ("µ", "KeyW")] {
            assert!(!pane_key(state, store, &chord(key, code)), "{key} on {code}");
        }
        assert_eq!(state.layout.with(|l| l.pane_count()), 2, "no pane closed or made");
        // Scripts that are not Latin still go by the key's place.
        for (key, code) in [("а", "KeyF"), ("ς", "KeyW"), ("ص", "KeyW")] {
            let (state, store) = page(&["harbour", "cliff"]);
            assert!(pane_key(state, store, &chord(key, code)), "{key} on {code}");
        }
    }

    #[test]
    fn letters_move_and_split_where_the_system_keeps_the_arrows() {
        let (state, store) = page(&["harbour", "cliff"]);
        // A window with room for three columns and a pane below.
        state.workspace_px.set(1600.0);
        state.stage_h.set(900.0);
        let ids: Vec<_> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        surface::focus(state, ids[1]);
        assert!(pane_key(state, store, &chord("h", "KeyH")));
        assert_eq!(state.layout.with(|l| l.focus), ids[0]);
        assert!(pane_key(state, store, &chord("k", "KeyK")));
        assert_eq!(state.layout.with(|l| l.focus), ids[1]);
        // A Russian layout's H key types `р`.
        assert!(pane_key(state, store, &chord("р", "KeyH")));
        assert_eq!(state.layout.with(|l| l.focus), ids[0]);
        let shifted = |key: &str, code: &str| KeyEventData::new(key, code).with_modifiers(true, true, true, false);
        assert!(pane_key(state, store, &shifted("J", "KeyJ")));
        assert_eq!(state.layout.with(|l| (l.pane_count(), l.columns.len())), (3, 2), "below");
        assert!(pane_key(state, store, &chord("u", "KeyU")));
        assert_eq!(state.layout.with(|l| l.focus), ids[0]);
        assert!(pane_key(state, store, &chord("j", "KeyJ")));
        assert_ne!(state.layout.with(|l| l.focus), ids[0]);
        pane_key(state, store, &released("j", "KeyJ"));
        assert!(pane_key(state, store, &shifted("K", "KeyK")));
        assert_eq!(state.layout.with(|l| (l.pane_count(), l.columns.len())), (4, 3), "right");
        // Only those: Shift with the others is nobody's.
        assert!(!pane_key(state, store, &shifted("H", "KeyH")));
        assert!(!pane_key(state, store, &shifted("U", "KeyU")));
    }

    #[test]
    fn a_held_pane_key_acts_once_until_it_is_let_go() {
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        // Held: the system repeats the press, and the repeat is taken (it types nothing)
        // but does nothing.
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 2, "one pane closed, not three");
        // Let go and pressed again: a fresh press.
        assert!(!pane_key(state, store, &released("w", "KeyW")));
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 1);
        pane_key(state, store, &released("w", "KeyW"));
        // A press of another key between (the modifiers again, say) ends the hold too: a
        // repeat only ever repeats the last key pressed.
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        pane_key(state, store, &KeyEventData::new("Control", "ControlLeft").with_modifiers(true, false, true, false));
        assert!(pane_key(state, store, &chord("w", "KeyW")));
        assert_eq!(state.layout.with(|l| l.pane_count()), 1);
        // Follow held down is turned on once, not on and off again.
        let (state, store) = page(&["harbour", "cliff"]);
        let other = state.layout.with(|l| l.panes().nth(1).map(|p| p.id)).unwrap();
        surface::set_view(state, store, state.pane(other).unwrap(), BookPane::Empty);
        surface::focus(state, other);
        assert!(pane_key(state, store, &chord("f", "KeyF")));
        assert!(pane_key(state, store, &chord("f", "KeyF")));
        assert_eq!(super::super::follow::of(state, other), Some(Follow::Pov));
    }

    #[test]
    fn a_drag_ends_on_the_page_even_when_its_source_was_drawn_again() {
        // The source's own `ondragend` went with it (a rename synced in mid-drag); rinch's
        // end of every element drag is heard once per page, whichever page is open.
        let first = BookState::make("book-drag-end", crate::open_page::begin(), true);
        hear_drag_ends(first);
        let state = BookState::make("book-drag-end", crate::open_page::begin(), true);
        hear_drag_ends(state);
        state.pane_drag.set(Some(PaneDrag { id: "cliff".into(), opens: Opens::Chapter }));
        state.pane_drop.set(Some((state.focused().id, Some(DropZone::Here))));
        state.binder_drag.set(Some("cliff".into()));
        state.timeline_dragging.set(Some("ines".into()));
        state.ghost_visible.set(true);
        rinch_core::events::notify_element_drag_ended();
        assert_eq!(state.pane_drag.get(), None, "the panes offer no targets");
        assert_eq!(state.pane_drop.get(), None);
        assert_eq!(state.binder_drag.get(), None, "nor the binder");
        assert_eq!(state.timeline_dragging.get(), None, "nor the timeline");
        assert!(!state.ghost_visible.get());
        // The page left: a drag's end there touches nothing of it.
        crate::open_page::begin();
        state.binder_drag.set(Some("cliff".into()));
        rinch_core::events::notify_element_drag_ended();
        assert_eq!(state.binder_drag.get(), Some("cliff".into()));
    }

    #[test]
    fn a_refused_drop_moves_no_focus() {
        let (state, store) = page(&["harbour", "cliff"]);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        // A manuscript deleted on another device while it was dragged.
        store.binder.set(Some(crate::binder_model::BinderView::default()));
        state.pane_drag.set(Some(PaneDrag { id: "gone".into(), opens: Opens::Manuscript }));
        state.pane_drop.set(Some((ids[1], Some(DropZone::Here))));
        dropped_on(state, store, ids[1]);
        assert_eq!(state.layout.with(|l| l.focus), ids[0], "the focus stays where it was");
        assert!(state.pane_toast.get().is_some(), "and the page says why");
        assert_eq!(state.pane(ids[1]).unwrap().view.get(), BookPane::Editor("cliff".into()));
    }

    #[test]
    fn nothing_follows_while_a_preset_is_put_up() {
        // Following waits for `filling`, so a pane that follows is not moved, nor its
        // target fetched, for each pane the preset closes on the way.
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let _watch = rinch_core::Effect::new(move || {
            let n = state.layout.with(|l| l.pane_count());
            log.borrow_mut().push((n, untracked(|| state.filling.get())));
        });
        use_preset(state, store, 0);
        let seen = seen.borrow();
        assert_eq!(seen.first(), Some(&(3, false)));
        assert!(seen[1..].iter().all(|(_, filling)| *filling), "every change on the way was made filling: {seen:?}");
        assert_eq!(seen.last().map(|(n, _)| *n), Some(1));
        assert!(!state.filling.get(), "and following is back once it is done");
    }

    // ── Tabs and stops (P10f) ──

    #[test]
    fn a_width_draws_tabs_or_stops_and_loses_nothing() {
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        // Typed into, inside its save's delay.
        let typed = state.pane(ids[2]).unwrap();
        typed.dirty.set(true);
        let before = state.layout.with(|l| l.to_json());
        for (width, tabs, stops) in [(1440.0, false, false), (900.0, true, false), (390.0, false, true), (360.0, false, true), (1440.0, false, false)] {
            state.workspace_px.set(width);
            assert_eq!(switcher_shown(state, store, Switcher::Tabs), tabs, "tabs at {width}px");
            assert_eq!(switcher_shown(state, store, Switcher::Stops), stops, "stops at {width}px");
            assert_eq!(state.layout.with(|l| l.to_json()), before, "the same layout at {width}px");
            assert_eq!(state.panes.with(|p| p.len()), 3, "every pane kept at {width}px");
            assert!(typed.dirty.get(), "nothing flushed at {width}px");
        }
        // The stops are put away while the author writes or the keyboard is up.
        state.workspace_px.set(390.0);
        state.editor_writing.set(true);
        assert!(!switcher_shown(state, store, Switcher::Stops));
        // With only the sidebar fading, the stops stay.
        store.chrome_fade.set(crate::chrome_settings::ChromeFade::Sidebar);
        assert!(switcher_shown(state, store, Switcher::Stops));
        state.editor_writing.set(false);
        state.keyboard_up.set(true);
        assert!(!switcher_shown(state, store, Switcher::Stops));
        state.keyboard_up.set(false);
        assert!(switcher_shown(state, store, Switcher::Stops));
    }

    #[test]
    fn one_pane_has_no_switcher() {
        let (state, store) = page(&["harbour"]);
        for width in [390.0, 900.0, 1440.0] {
            state.workspace_px.set(width);
            assert!(!switcher_shown(state, store, Switcher::Tabs) && !switcher_shown(state, store, Switcher::Stops), "{width}px");
        }
    }

    #[test]
    fn as_tabs_a_split_is_the_tab_after_the_focused_one() {
        let (state, store) = page(&["harbour", "cliff"]);
        state.workspace_px.set(900.0);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        assert!(split_focused(state, store, false));
        let now: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        assert_eq!(now.len(), 3);
        assert_eq!((now[0], now[2]), (ids[0], ids[1]), "the new one between them");
        assert_eq!(state.layout.with(|l| l.focus), now[1], "and selected");
    }

    #[test]
    fn on_a_phone_a_split_is_never_right_or_below() {
        let (state, store) = page(&["harbour", "cliff"]);
        state.workspace_px.set(390.0);
        let id = state.focused().id;
        assert_eq!(room(state, id), Room::default(), "no Right or Below in a menu");
        assert!(split_focused(state, store, false));
        assert!(split_focused(state, store, true));
        assert_eq!(state.layout.with(|l| l.pane_count()), 2, "no pane made");
        assert_eq!(state.pane_toast.get().map(|(t, _)| t), Some(PHONE_SPLIT.to_string()));
    }

    #[test]
    fn the_keyboard_is_up_when_the_visible_part_is_a_quarter_shorter() {
        assert!(keyboard_is_up(800.0, 420.0, 1.0));
        assert!(keyboard_is_up(800.0, 599.0, 1.0));
        assert!(!keyboard_is_up(800.0, 600.0, 1.0));
        assert!(!keyboard_is_up(800.0, 800.0, 1.0));
        assert!(!keyboard_is_up(0.0, 0.0, 1.0), "nothing measured yet");
        // Zoomed in to twice the size: half the page is seen, and no keyboard is up.
        assert!(!keyboard_is_up(800.0, 400.0, 2.0));
        assert!(keyboard_is_up(800.0, 210.0, 2.0), "one is, zoomed in or not");
    }

    #[test]
    fn text_that_arrives_late_in_a_hidden_pane_leaves_the_tab_in_front() {
        let (state, store) = page(&["harbour", "cliff"]);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        for width in [390.0, 900.0, 1600.0] {
            state.workspace_px.set(width);
            surface::focus(state, ids[1]);
            // The end of a word being composed as the author left.
            super::super::composing::letting_go(|| author_typed(state, store, state.pane(ids[0]).unwrap()));
            assert_eq!(state.layout.with(|l| l.focus), ids[1], "at {width}px");
        }
    }

    #[test]
    fn a_stop_held_down_closes_and_the_one_in_front_before_is_in_front_again() {
        let (state, store) = page(&["harbour", "cliff", "ford"]);
        state.workspace_px.set(390.0);
        let ids: Vec<PaneId> = state.layout.with(|l| l.panes().map(|p| p.id).collect());
        // A mouse's click selected the stop as the press began.
        surface::focus(state, ids[2]);
        close_pressed(state, store, ids[2], ids[0]);
        assert_eq!(state.layout.with(|l| (l.pane_count(), l.focus)), (2, ids[0]));
        // The stop in front itself: its neighbour, as with any close.
        close_pressed(state, store, ids[0], ids[0]);
        assert_eq!(state.layout.with(|l| (l.pane_count(), l.focus)), (1, ids[1]));
    }

    #[test]
    fn a_press_on_a_stop_ends_wherever_and_however_it_is_let_go() {
        let (state, store) = page(&["harbour", "cliff"]);
        state.workspace_px.set(390.0);
        let id = state.layout.with(|l| l.panes().next().unwrap().id);
        let held = || state.stop_press.get().is_some();
        let press = || {
            press_stop(state, store, id);
            assert!(held());
        };
        let at = rinch_core::events::get_click_context();
        // Taken away with no release: a cancelled touch, the window losing the keyboard.
        press();
        Drag::cancel();
        assert!(!held(), "cancelled");
        // Let go over something else, which the stop itself does not hear.
        press();
        rinch_core::finish_drag(at.mouse_x, at.mouse_y);
        assert!(!held(), "let go");
        // Moved: a little is still a press, more is not.
        press();
        rinch_core::update_drag(at.mouse_x + 4.0, at.mouse_y);
        assert!(held());
        rinch_core::update_drag(at.mouse_x + 40.0, at.mouse_y);
        assert!(!held(), "moved away");
        Drag::cancel();
    }
}
