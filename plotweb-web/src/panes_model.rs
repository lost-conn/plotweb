//! One device's layout of one project's book page (phase P, P10; `docs/phase-p10-panes.md`
//! §2): a list of 1–3 columns of 1–3 panes each, which pane has the focus, and which pane
//! follow panes follow. Pure and host-tested; the page draws it (`pages::book::panes`)
//! and keeps it per device (`pages::book::panes_store`).
//!
//! Every operation is a function on [`Layout`], and the caps are enforced here, never by a
//! caller: [`Layout::split_right`] refuses a fourth column, [`Layout::split_down`] a fourth
//! pane in a column, [`Layout::close`] never removes the last pane (it empties it).
//!
//! **One invariant above the caps (Q3 = (c), §8): no view appears twice.** Every
//! operation that puts a view in a pane first asks [`Layout::find`]; if a pane already
//! shows it, the operation focuses that pane and changes nothing else
//! ([`Opened::Focused`]). [`View::Empty`] is the only view that may repeat. The property
//! test at the foot of this file drives random sequences of every operation against it.
//!
//! The page draws columns of up to three panes each (P10c columns, P10d stacking; split
//! panes switched on), and offers the presets and the drop targets on a pane's edges
//! (P10e: [`Layout::apply_preset`], [`Layout::drop_zone`]).

use serde_json::{Map, Value, json};

/// A pane's id: stable for the life of the pane, never reused within a layout.
pub type PaneId = u32;

/// The most columns, and panes per column (decision 4).
pub const MAX_COLUMNS: usize = 3;
pub const MAX_PER_COLUMN: usize = 3;

/// The format version this build writes and reads (§2.3).
pub const FORMAT: u64 = 1;

/// The narrowest a pane is drawn (§4.1), the binder's width as a sidebar, the tools rail's
/// width when the binder is a sheet, and the widths where the drawing changes (§6.1).
pub const PANE_MIN_PX: f32 = 400.0;
pub const BINDER_PX: f32 = 276.0;
pub const RAIL_PX: f32 = 44.0;
pub const PHONE_MAX_PX: f32 = 768.0;
pub const TABS_BELOW_PX: f32 = 1000.0;

/// The lowest a stacked pane is drawn (§4.2), and the height under which it folds: its
/// scene card one line, its toolbar only while focused, its strip one 28px line.
pub const ROW_MIN_PX: f32 = 120.0;
pub const SHORT_PX: f32 = 260.0;

/// What a pane shows (§2.2).
///
/// Two views are the same when their variant and target are equal. A manuscript-specific
/// view naming `None` means "the open manuscript" and is resolved by the page before it
/// asks this model anything, so the two spellings never sit in two panes; likewise a
/// `Node` that is a manuscript root is given as `Manuscript(root)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum View {
    /// A node's text, in scene mode (it has a role) or note mode (it has none): the mode
    /// is the pane's, decided when it opens the node.
    Node(String),
    /// A manuscript's view (outline, cards, stack, numbering); `None` for a book without a
    /// binder, whose page lists what it holds instead.
    Manuscript(Option<String>),
    Timeline,
    /// Who is joined to whom: one note in the middle, the loose ends, the map.
    Connections,
    Calendar,
    History(Option<String>),
    Typography(Option<String>),
    BetaReaders(Option<String>),
    /// Nothing yet.
    Empty,
}

impl View {
    pub fn is_empty(&self) -> bool {
        matches!(self, View::Empty)
    }
}

/// What a follow pane follows of the source scene's card (§3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    Pov,
    Setting,
    When,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub id: PaneId,
    /// Share of the column's height (a column's panes sum to 1).
    pub height: f32,
    pub view: View,
    pub follow: Option<Follow>,
    /// Keys this build does not know, kept as they were read (§2.3).
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// Share of the stage's width (the columns sum to 1). Drawn as pixels (§4.1).
    pub width: f32,
    pub panes: Vec<Pane>,
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub columns: Vec<Column>,
    /// The focused pane. Always names a pane in `columns`.
    pub focus: PaneId,
    /// The pane the author last wrote a scene in: what follow panes follow.
    pub source: Option<PaneId>,
    /// The id the next new pane gets: ids are never reused within a layout.
    pub next: PaneId,
    pub extra: Map<String, Value>,
}

/// Where [`Layout::open`] puts a view that no pane shows yet (§3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// In this pane, replacing what it shows (a click).
    Here(PaneId),
    /// In a new pane to the right of this one (Shift-click).
    Right(PaneId),
    /// In a new pane below this one (Alt-click).
    Below(PaneId),
}

/// What [`Layout::beside`] is asked for (§3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A link, a chip or a tool: the follow pane first, never the pane it is asked from.
    Link,
    /// A Shift-click: a pane of its own, to the right before below.
    Right,
    /// An Alt-click: a pane of its own, below before to the right.
    Below,
}

/// Where a new pane could be drawn beside the one something is asked from: a column to its
/// right, a pane below it. The page knows its size ([`Layout::room_for_column`],
/// [`Layout::room_for_row`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub right: bool,
    pub below: bool,
}

/// What [`Layout::open`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    /// A pane already showed it: that pane is focused and nothing else changed.
    Focused(PaneId),
    /// It is shown in this pane now (focused), replacing what the pane showed.
    Placed(PaneId),
    /// The placement is not possible (a split at its cap, a pane that does not exist):
    /// nothing changed.
    Refused,
}

/// Which way [`Layout::focus_move`] goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// What [`Layout::retarget_follow`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retarget {
    /// The follow pane shows the target now.
    Shown,
    /// It already did.
    Unchanged,
    /// Another pane shows the target: the follow pane keeps what it showed (its badge
    /// points there, §3.3).
    OpenIn(PaneId),
    /// Not a follow pane (or no such pane).
    NotFollowing,
}

/// Why repair emptied a pane (§2.4): the page words it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gone {
    /// The node or manuscript is in the trash.
    Trashed,
    /// It is no longer in this project.
    Missing,
    /// Another pane earlier in reading order shows it.
    Twice,
}

/// The four presets (§5.4, Q5 = (a)): the number of panes in each column.
pub const PRESETS: [&[usize]; 4] = [&[1], &[1, 1], &[1, 2], &[1, 1, 1]];

/// What each preset is called.
pub const PRESET_NAMES: [&str; 4] = ["Single", "Side by side", "Writing + notes", "Three columns"];

/// What a preset puts in a place none of the panes it keeps takes (§5.4): a view, and what
/// it follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub view: View,
    pub follow: Option<Follow>,
}

impl Fill {
    pub const EMPTY: Fill = Fill { view: View::Empty, follow: None };

    /// A pane following the scene's POV (it starts empty: the page shows the POV).
    pub const POV: Fill = Fill { view: View::Empty, follow: Some(Follow::Pov) };

    /// The timeline, following the scene's place on it.
    pub const WHEN: Fill = Fill { view: View::Timeline, follow: Some(Follow::When) };
}

/// The places of preset `i` after the focused pane's, in order (§5.4's table).
pub fn preset_fills(i: usize) -> Vec<Fill> {
    match i {
        0 => vec![],
        1 => vec![Fill::POV],
        _ => vec![Fill::POV, Fill::WHEN],
    }
}

fn preset_shape_ok(shape: &[usize]) -> bool {
    !shape.is_empty() && shape.len() <= MAX_COLUMNS && shape.iter().all(|&n| n > 0 && n <= MAX_PER_COLUMN)
}

/// Where a row dropped on a pane opens (§5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    /// A new pane to its right.
    Right,
    /// A new pane below it.
    Below,
    /// In it, replacing what it shows.
    Here,
}

/// How much of a pane, from its right or its bottom edge, is that edge's drop target.
pub const EDGE_SHARE: f32 = 0.3;

/// How the layout is drawn at a width (§6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawing {
    /// Columns of stacked panes, side by side.
    Columns,
    /// One pane at a time, a tab strip across the top (P10f, §6.2).
    Tabs,
    /// One pane at a time, a switcher along the bottom: a phone (P10f, §6.3).
    Stops,
}

impl Drawing {
    /// Whether one pane is drawn at a time (the focused one), the others kept as they are.
    pub fn one_at_a_time(self) -> bool {
        self != Drawing::Columns
    }
}

/// How the binder is drawn (§6.4): the sidebar, a sheet from the left beside the tools
/// rail, or a phone's bottom sheet ([`binder_drawn`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinderAs {
    Sidebar,
    Sheet,
    BottomSheet,
}

impl Pane {
    fn new(id: PaneId, height: f32, view: View) -> Self {
        Pane { id, height, view, follow: None, extra: Map::new() }
    }
}

impl Layout {
    /// One pane showing `view`: today's page.
    pub fn single(view: View) -> Self {
        Layout {
            columns: vec![Column { width: 1.0, panes: vec![Pane::new(1, 1.0, view)], extra: Map::new() }],
            focus: 1,
            source: None,
            next: 2,
            extra: Map::new(),
        }
    }

    /// Every pane, in reading order (column by column, top to bottom).
    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.columns.iter().flat_map(|c| c.panes.iter())
    }

    pub fn pane_count(&self) -> usize {
        self.columns.iter().map(|c| c.panes.len()).sum()
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes().find(|p| p.id == id)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.columns.iter_mut().flat_map(|c| c.panes.iter_mut()).find(|p| p.id == id)
    }

    /// (column, row) of pane `id`.
    fn place_of(&self, id: PaneId) -> Option<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .find_map(|(c, col)| col.panes.iter().position(|p| p.id == id).map(|r| (c, r)))
    }

    /// The pane showing `view`, if one does (`Empty` is never found: it may repeat).
    pub fn find(&self, view: &View) -> Option<PaneId> {
        if view.is_empty() {
            return None;
        }
        self.panes().find(|p| &p.view == view).map(|p| p.id)
    }

    /// The pane that follows, if any (the first in reading order).
    pub fn follow_pane(&self) -> Option<PaneId> {
        self.panes().find(|p| p.follow.is_some()).map(|p| p.id)
    }

    fn mint(&mut self) -> PaneId {
        let id = self.next.max(self.max_id() + 1);
        self.next = id + 1;
        id
    }

    fn max_id(&self) -> PaneId {
        self.panes().map(|p| p.id).max().unwrap_or(0)
    }

    /// Focus pane `id` (no other change). `false` if there is no such pane.
    pub fn focus_pane(&mut self, id: PaneId) -> bool {
        if self.pane(id).is_none() {
            return false;
        }
        self.focus = id;
        true
    }

    /// Record pane `id` as the follow source (§3.3): the page calls it when the author
    /// focuses a pane showing a scene.
    pub fn set_source(&mut self, id: PaneId) {
        if self.pane(id).is_some() {
            self.source = Some(id);
        }
    }

    /// Put `view` in a pane, by `how`, unless a pane already shows it: then that pane is
    /// focused and nothing else changes (§2.1, §8).
    pub fn open(&mut self, view: View, how: Placement) -> Opened {
        if let Some(shown) = self.find(&view) {
            self.focus = shown;
            return Opened::Focused(shown);
        }
        let target = match how {
            Placement::Here(p) => {
                if self.pane(p).is_none() {
                    return Opened::Refused;
                }
                p
            }
            Placement::Right(p) => match self.split_right(p) {
                Some(new) => new,
                None => return Opened::Refused,
            },
            Placement::Below(p) => match self.split_down(p) {
                Some(new) => new,
                None => return Opened::Refused,
            },
        };
        let Some(pane) = self.pane_mut(target) else { return Opened::Refused };
        pane.view = view;
        // The author put it there: a follow pane stops following (§3.3).
        pane.follow = None;
        self.focus = target;
        Opened::Placed(target)
    }

    /// Where something opened beside `from` goes (§3.2), asked for by `ask`.
    ///
    /// For a link, the follow pane; else a pane that shows nothing (a link never lands on
    /// `from`, a Shift- or Alt-click may: it asked for a pane of its own); else a new pane
    /// where there is room (`room`, which the page knows from its size): a column to the
    /// right, then a pane below `from` (an Alt-click: below first); else the other pane the
    /// author was in longest ago (`recent`, the latest first; one never focused counts as
    /// longest), else `from` itself, the only pane. A pane `usable` says no to is never
    /// given: it holds text that cannot be written out.
    ///
    /// Only where: nothing changes. `None` if there is nowhere (or `from` is no pane).
    pub fn beside(
        &self,
        from: PaneId,
        ask: Ask,
        room: Room,
        recent: &[PaneId],
        usable: impl Fn(PaneId) -> bool,
    ) -> Option<Placement> {
        self.pane(from)?;
        let link = ask == Ask::Link;
        // `usable` writes a pane's text out: asked only of one about to be taken.
        let others = || self.panes().filter(|p| p.id != from);
        if link && let Some(f) = others().find(|p| p.follow.is_some() && usable(p.id)) {
            return Some(Placement::Here(f.id));
        }
        if let Some(empty) = self.panes().find(|p| p.view.is_empty() && !(link && p.id == from)) {
            return Some(Placement::Here(empty.id));
        }
        let right = (room.right && self.columns.len() < MAX_COLUMNS).then_some(Placement::Right(from));
        let below = (room.below && self.place_of(from).is_some_and(|(c, _)| self.columns[c].panes.len() < MAX_PER_COLUMN))
            .then_some(Placement::Below(from));
        let split = if ask == Ask::Below { below.or(right) } else { right.or(below) };
        if split.is_some() {
            return split;
        }
        let since = |id: PaneId| recent.iter().position(|&r| r == id).unwrap_or(usize::MAX);
        // The last one wins a tie: the one furthest right, lowest.
        if let Some(old) = others().filter(|p| usable(p.id)).max_by_key(|p| since(p.id)) {
            return Some(Placement::Here(old.id));
        }
        usable(from).then_some(Placement::Here(from))
    }

    /// The pane whose scene follow panes follow (§3.3): the one the author was last in
    /// while it showed a scene. The focused pane, if it shows one; else the recorded
    /// [`Layout::source`]; else, that one showing something else now or being gone, the
    /// latest of `recent` that does (the latest first), and only then the first in reading
    /// order. `scene`: whether a pane shows a scene. A pane that follows is never it.
    pub fn follow_source(&self, recent: &[PaneId], scene: impl Fn(PaneId) -> bool) -> Option<PaneId> {
        let stays = |id: &PaneId| self.pane(*id).is_some_and(|p| p.follow.is_none()) && scene(*id);
        std::iter::once(self.focus)
            .chain(self.source)
            .chain(recent.iter().copied())
            .chain(self.panes().map(|p| p.id))
            .find(stays)
    }

    /// The author typed in `pane`: it stops following (§3.3), so that nothing retargets it
    /// under what they write. What it followed, if it did.
    pub fn typed_in(&mut self, pane: PaneId) -> Option<Follow> {
        self.pane_mut(pane).and_then(|p| p.follow.take())
    }

    /// Whether one more column would still be drawn as columns in a window `width` pixels
    /// wide ([`drawing`]).
    pub fn room_for_column(&self, width: f32) -> bool {
        let n = self.columns.len() + 1;
        n <= MAX_COLUMNS && drawing_of(width, n, self.pane_count() + 1) == Drawing::Columns
    }

    /// Where a new pane could go beside pane `from` in a window `width` × `height` (the
    /// stage's height) (§4.1, §4.2, §6): while the panes are drawn as columns, a column to
    /// the right if one more still fits as a column, a pane below if `from` is drawn tall
    /// enough for two. Where they are drawn one at a time (tabs, stops), or would be once
    /// there are two (under [`TABS_BELOW_PX`]), a new pane is one more tab or stop: only
    /// the caps limit it (a fourth column, a fourth pane in `from`'s column), and the
    /// record keeps the shape for when the window is wide again (P10f).
    ///
    /// The phone's own rule (only "beside", never a split the author asks for) is the
    /// page's: this is where there is room, not who may use it.
    pub fn room(&self, from: PaneId, width: f32, height: f32) -> Room {
        let Some((c, _)) = self.place_of(from) else { return Room::default() };
        let caps = Room { right: self.columns.len() < MAX_COLUMNS, below: self.columns[c].panes.len() < MAX_PER_COLUMN };
        if width < TABS_BELOW_PX || drawing(width, self).one_at_a_time() {
            return caps;
        }
        Room { right: caps.right && self.room_for_column(width), below: caps.below && self.room_for_row(from, height) }
    }

    /// Whether pane `pane` can be split down in a stage `height` pixels high: its column
    /// has fewer than three panes, and the pane is drawn tall enough ([`row_px`]) for two
    /// of at least [`ROW_MIN_PX`].
    pub fn room_for_row(&self, pane: PaneId, height: f32) -> bool {
        let Some((c, r)) = self.place_of(pane) else { return false };
        let column = &self.columns[c];
        column.panes.len() < MAX_PER_COLUMN && row_px(height, column).get(r).is_some_and(|h| *h >= 2.0 * ROW_MIN_PX)
    }

    /// A new empty pane in a column to the right of `pane`'s, taking half its column's
    /// width, focused. `None` at three columns (or no such pane).
    pub fn split_right(&mut self, pane: PaneId) -> Option<PaneId> {
        let (c, _) = self.place_of(pane)?;
        if self.columns.len() >= MAX_COLUMNS {
            return None;
        }
        let id = self.mint();
        let half = self.columns[c].width / 2.0;
        self.columns[c].width = half;
        self.columns.insert(
            c + 1,
            Column { width: half, panes: vec![Pane::new(id, 1.0, View::Empty)], extra: Map::new() },
        );
        self.focus = id;
        Some(id)
    }

    /// A new empty pane below `pane`, taking half its height, focused. `None` at three
    /// panes in the column.
    pub fn split_down(&mut self, pane: PaneId) -> Option<PaneId> {
        let (c, r) = self.place_of(pane)?;
        if self.columns[c].panes.len() >= MAX_PER_COLUMN {
            return None;
        }
        let id = self.mint();
        let half = self.columns[c].panes[r].height / 2.0;
        self.columns[c].panes[r].height = half;
        self.columns[c].panes.insert(r + 1, Pane::new(id, half, View::Empty));
        self.focus = id;
        Some(id)
    }

    /// Close `pane` (§4.1, §4.2): its height goes to the pane above (below if it was the
    /// top one), an emptied column's width to its left neighbour (right if it was first).
    /// The last pane is emptied, never removed. Returns `false` if there is no such pane.
    ///
    /// The page flushes the pane before calling this (§7.3 rule 4).
    pub fn close(&mut self, pane: PaneId) -> bool {
        let Some((c, r)) = self.place_of(pane) else { return false };
        if self.pane_count() == 1 {
            let p = &mut self.columns[c].panes[r];
            p.view = View::Empty;
            p.follow = None;
            return true;
        }
        let gone = self.columns[c].panes.remove(r);
        let heir = if self.columns[c].panes.is_empty() {
            let col = self.columns.remove(c);
            let to = if c == 0 { 0 } else { c - 1 };
            self.columns[to].width += col.width;
            // The pane the space went to, at the same height.
            let rows = &self.columns[to].panes;
            rows[r.min(rows.len() - 1)].id
        } else {
            let to = if r == 0 { 0 } else { r - 1 };
            self.columns[c].panes[to].height += gone.height;
            self.columns[c].panes[to].id
        };
        if self.focus == pane {
            self.focus = heir;
        }
        if self.source == Some(pane) {
            self.source = None;
        }
        true
    }

    /// Move the focus to the neighbouring pane in `dir`, if there is one. Across columns,
    /// the pane level with the middle of the focused one as the panes are drawn on a stage
    /// `height` pixels high ([`row_px`]; by the shares while the height is not known).
    pub fn focus_move(&mut self, dir: Dir, height: f32) -> bool {
        let Some((c, r)) = self.place_of(self.focus) else { return false };
        let to = match dir {
            Dir::Up if r > 0 => Some((c, r - 1)),
            Dir::Down if r + 1 < self.columns[c].panes.len() => Some((c, r + 1)),
            Dir::Left if c > 0 => Some((c - 1, self.level_with(c, r, c - 1, height))),
            Dir::Right if c + 1 < self.columns.len() => Some((c + 1, self.level_with(c, r, c + 1, height))),
            _ => None,
        };
        let Some((c, r)) = to else { return false };
        self.focus = self.columns[c].panes[r].id;
        true
    }

    /// The row of column `to` level with the middle of pane (`c`, `r`), as drawn.
    fn level_with(&self, c: usize, r: usize, to: usize, height: f32) -> usize {
        let drawn = |column: &Column| -> Vec<f32> {
            if height > 0.0 { row_px(height, column) } else { column.panes.iter().map(|p| p.height).collect() }
        };
        let from = drawn(&self.columns[c]);
        let middle = from[..r].iter().sum::<f32>() + from[r] / 2.0;
        let mut top = 0.0;
        let rows = drawn(&self.columns[to]);
        for (i, h) in rows.iter().enumerate() {
            top += h;
            // On a line between two, the upper one.
            if middle <= top + 1e-4 {
                return i;
            }
        }
        rows.len() - 1
    }

    /// The next pane in reading order (the previous one if not `forward`), focused: how the
    /// panes are stepped through when only one is drawn at a time. `false` at either end.
    pub fn focus_step(&mut self, forward: bool) -> bool {
        let ids: Vec<PaneId> = self.panes().map(|p| p.id).collect();
        let Some(at) = ids.iter().position(|&id| id == self.focus) else { return false };
        let next = if forward { at.checked_add(1) } else { at.checked_sub(1) };
        match next.and_then(|i| ids.get(i)) {
            Some(&id) => {
                self.focus = id;
                true
            }
            None => false,
        }
    }

    /// Set column `col`'s share to `width`, taking the difference from its right
    /// neighbour (left for the last), each kept at least `min` of the stage.
    pub fn resize_column(&mut self, col: usize, width: f32, min: f32) -> bool {
        let n = self.columns.len();
        if col >= n || n < 2 {
            return false;
        }
        let other = if col + 1 < n { col + 1 } else { col - 1 };
        let pair = self.columns[col].width + self.columns[other].width;
        let w = width.clamp(min.min(pair / 2.0), (pair - min).max(pair / 2.0));
        self.columns[col].width = w;
        self.columns[other].width = pair - w;
        true
    }

    /// Take the shares from the widths the columns are drawn at ([`column_px`] holds them
    /// above the minimum): what a handle starts from, so the first move does not jump.
    pub fn take_widths(&mut self, px: &[f32]) {
        let whole: f32 = px.iter().sum();
        if px.len() != self.columns.len() || whole <= 0.0 {
            return;
        }
        for (column, w) in self.columns.iter_mut().zip(px) {
            column.width = w / whole;
        }
    }

    /// Every column the same width (a double click on a handle, §4.1).
    pub fn equal_columns(&mut self) {
        let share = 1.0 / self.columns.len().max(1) as f32;
        self.columns.iter_mut().for_each(|c| c.width = share);
    }

    /// The same for pane `row` of column `col`, against the pane below (above for the
    /// last).
    pub fn resize_row(&mut self, col: usize, row: usize, height: f32, min: f32) -> bool {
        let Some(column) = self.columns.get_mut(col) else { return false };
        let n = column.panes.len();
        if row >= n || n < 2 {
            return false;
        }
        let other = if row + 1 < n { row + 1 } else { row - 1 };
        let pair = column.panes[row].height + column.panes[other].height;
        let h = height.clamp(min.min(pair / 2.0), (pair - min).max(pair / 2.0));
        column.panes[row].height = h;
        column.panes[other].height = pair - h;
        true
    }

    /// Take column `col`'s pane shares from the heights they are drawn at ([`row_px`]):
    /// what a row handle starts from.
    pub fn take_heights(&mut self, col: usize, px: &[f32]) {
        let whole: f32 = px.iter().sum();
        let Some(column) = self.columns.get_mut(col) else { return };
        if px.len() != column.panes.len() || whole <= 0.0 {
            return;
        }
        for (pane, h) in column.panes.iter_mut().zip(px) {
            pane.height = h / whole;
        }
    }

    /// Every pane of column `col` the same height (a double press on a row handle).
    pub fn equal_rows(&mut self, col: usize) {
        if let Some(column) = self.columns.get_mut(col) {
            let share = 1.0 / column.panes.len().max(1) as f32;
            column.panes.iter_mut().for_each(|p| p.height = share);
        }
    }

    /// Turn following on or off for `pane`.
    pub fn set_follow(&mut self, pane: PaneId, follow: Option<Follow>) -> bool {
        match self.pane_mut(pane) {
            Some(p) => {
                p.follow = follow;
                true
            }
            None => false,
        }
    }

    /// A follow pane's target changed to `view` (§3.3): it shows it, unless another pane
    /// does. Never changes the focus. The page calls this only for a pane holding no
    /// unsaved text (typing pins a pane, §7.3 rule 3).
    pub fn retarget_follow(&mut self, pane: PaneId, view: View) -> Retarget {
        match self.pane(pane) {
            Some(p) if p.follow.is_some() => {
                if p.view == view {
                    return Retarget::Unchanged;
                }
            }
            _ => return Retarget::NotFollowing,
        }
        if let Some(other) = self.find(&view) {
            return Retarget::OpenIn(other);
        }
        if let Some(p) = self.pane_mut(pane) {
            p.view = view;
        }
        Retarget::Shown
    }

    /// Per-pane Back (§3.2): the newest entry of `stack` no pane shows now, if any (its
    /// index). Entries another pane shows are skipped: they are on screen already.
    pub fn back_target(&self, stack: &[View]) -> Option<usize> {
        stack.iter().rposition(|v| !v.is_empty() && self.find(v).is_none())
    }

    /// Which panes preset `shape` closes (§5.4), or `None` if it cannot be applied: more
    /// panes must stay than it has places for. Kept, in this order until the places are
    /// taken: the focused pane, every pane `must_keep` says must stay (it holds text that
    /// cannot be written out), the panes that show something, then empty ones, each in
    /// reading order. Only where: nothing changes.
    pub fn preset_closes(&self, shape: &[usize], must_keep: impl Fn(PaneId) -> bool) -> Option<Vec<PaneId>> {
        if !preset_shape_ok(shape) {
            return None;
        }
        let places: usize = shape.iter().sum();
        let rank = |p: &Pane| -> u8 {
            if p.id == self.focus {
                0
            } else if must_keep(p.id) {
                1
            } else if !p.view.is_empty() {
                2
            } else {
                3
            }
        };
        let mut ranked: Vec<(u8, usize, PaneId)> = self.panes().enumerate().map(|(i, p)| (rank(p), i, p.id)).collect();
        if ranked.iter().filter(|(r, _, _)| *r <= 1).count() > places {
            return None;
        }
        // Stable: reading order within each rank.
        ranked.sort();
        Some(ranked.into_iter().skip(places).map(|(_, _, id)| id).collect())
    }

    /// Apply preset `shape` (§5.4): keep the panes [`Layout::preset_closes`] keeps, **in
    /// reading order**; fill the places after them from `fills`, skipping any fill a kept
    /// pane (or an earlier fill) shows or follows the same way, else `Empty`; close the
    /// rest. Every column and every pane of a column gets the same share. Returns the ids
    /// of the panes closed (the page closes each first, through its own close, so here it
    /// closes none), or `None` when the preset cannot be applied (nothing changed).
    pub fn apply_preset(&mut self, shape: &[usize], fills: &[Fill], must_keep: impl Fn(PaneId) -> bool) -> Option<Vec<PaneId>> {
        let closed = self.preset_closes(shape, must_keep)?;
        let places: usize = shape.iter().sum();
        let mut order: Vec<Pane> =
            self.columns.iter().flat_map(|c| c.panes.iter().cloned()).filter(|p| !closed.contains(&p.id)).collect();
        let mut fill = fills.iter();
        while order.len() < places {
            let taken = |f: &Fill| {
                order.iter().any(|p| (!f.view.is_empty() && p.view == f.view) || (f.follow.is_some() && p.follow == f.follow))
            };
            let next = loop {
                match fill.next() {
                    Some(f) if taken(f) => continue,
                    Some(f) => break f.clone(),
                    None => break Fill::EMPTY,
                }
            };
            // `mint` counts the panes still in `columns`, closed ones included: no id
            // is given twice.
            let id = self.mint();
            let mut pane = Pane::new(id, 1.0, next.view);
            pane.follow = next.follow;
            order.push(pane);
        }
        let mut it = order.into_iter();
        self.columns = shape
            .iter()
            .map(|&n| {
                let panes: Vec<Pane> = (&mut it)
                    .take(n)
                    .map(|mut p| {
                        p.height = 1.0 / n as f32;
                        p
                    })
                    .collect();
                Column { width: 1.0 / shape.len() as f32, panes, extra: Map::new() }
            })
            .collect();
        if self.source.is_some_and(|s| closed.contains(&s)) {
            self.source = None;
        }
        Some(closed)
    }

    /// Which of [`PRESETS`] the layout is now, if one: its columns hold that many panes.
    pub fn preset(&self) -> Option<usize> {
        let shape: Vec<usize> = self.columns.iter().map(|c| c.panes.len()).collect();
        PRESETS.iter().position(|p| *p == shape.as_slice())
    }

    /// Where a row dropped at (`fx`, `fy`) of pane `pane` (fractions of its width and
    /// height, from its top left) opens (§5.1): its right edge (the right 30%) splits right
    /// while there is room for a column, its bottom edge (the bottom 30%) splits down while
    /// there is room below it, the right edge winning where the two meet; anywhere else it
    /// opens in the pane. `room` is what the page has room for ([`Layout::beside`]); the
    /// caps are checked here as well. `None` for no such pane.
    pub fn drop_zone(&self, pane: PaneId, fx: f32, fy: f32, room: Room) -> Option<DropZone> {
        let (c, _) = self.place_of(pane)?;
        let right = room.right && self.columns.len() < MAX_COLUMNS;
        let below = room.below && self.columns[c].panes.len() < MAX_PER_COLUMN;
        Some(if right && fx > 1.0 - EDGE_SHARE {
            DropZone::Right
        } else if below && fy > 1.0 - EDGE_SHARE {
            DropZone::Below
        } else {
            DropZone::Here
        })
    }

    /// Repair a stored layout before it is drawn (§2.4): over-cap columns and panes are
    /// dropped from the end, shares renormalised, a pane whose view `check` says is gone
    /// shows `Empty`, a view stored twice is kept in the first pane in reading order, ids
    /// made unique, and `focus`/`source` naming no pane fall back. Returns the panes
    /// emptied, with why, for the page to say so.
    pub fn repair(&mut self, check: impl Fn(&View) -> Option<Gone>) -> Vec<(PaneId, Gone)> {
        let mut emptied = Vec::new();
        // Empty columns go first, so they do not take a place under the cap.
        self.columns.retain(|c| !c.panes.is_empty());
        self.columns.truncate(MAX_COLUMNS);
        for col in &mut self.columns {
            col.panes.truncate(MAX_PER_COLUMN);
        }
        if self.columns.is_empty() {
            *self = Layout::single(View::Empty);
            return emptied;
        }
        // Unique ids, and `next` past them all.
        let mut seen_ids = std::collections::HashSet::new();
        let mut next = self.next.max(1);
        for p in self.columns.iter_mut().flat_map(|c| c.panes.iter_mut()) {
            next = next.max(p.id + 1);
        }
        for p in self.columns.iter_mut().flat_map(|c| c.panes.iter_mut()) {
            if p.id == 0 || !seen_ids.insert(p.id) {
                p.id = next;
                next += 1;
                seen_ids.insert(p.id);
            }
        }
        self.next = next;
        // Views: gone, or twice.
        let mut seen_views: Vec<View> = Vec::new();
        for p in self.columns.iter_mut().flat_map(|c| c.panes.iter_mut()) {
            if p.view.is_empty() {
                continue;
            }
            let why = if seen_views.contains(&p.view) { Some(Gone::Twice) } else { check(&p.view) };
            match why {
                Some(why) => {
                    p.view = View::Empty;
                    p.follow = None;
                    emptied.push((p.id, why));
                }
                None => seen_views.push(p.view.clone()),
            }
        }
        // Shares.
        normalise(self.columns.iter_mut().map(|c| &mut c.width));
        for col in &mut self.columns {
            normalise(col.panes.iter_mut().map(|p| &mut p.height));
        }
        let first = self.columns[0].panes[0].id;
        if self.pane(self.focus).is_none() {
            self.focus = first;
        }
        if self.source.is_some_and(|s| self.pane(s).is_none()) {
            self.source = None;
        }
        emptied
    }

    // ── The stored format (§2.3) ──────────────────────────────────────────────

    /// The layout as stored: `{"v":1,"focus":…,"source":…,"next":…,"columns":[…]}`.
    pub fn to_json(&self) -> String {
        let mut top = self.extra.clone();
        top.insert("v".into(), json!(FORMAT));
        top.insert("focus".into(), json!(self.focus));
        top.insert("source".into(), self.source.map_or(Value::Null, |s| json!(s)));
        top.insert("next".into(), json!(self.next));
        let columns: Vec<Value> = self
            .columns
            .iter()
            .map(|c| {
                let mut col = c.extra.clone();
                col.insert("w".into(), json!(c.width));
                let panes: Vec<Value> = c
                    .panes
                    .iter()
                    .map(|p| {
                        let mut pane = p.extra.clone();
                        pane.insert("id".into(), json!(p.id));
                        pane.insert("h".into(), json!(p.height));
                        pane.insert("view".into(), view_json(&p.view));
                        match p.follow {
                            Some(f) => pane.insert("follow".into(), json!(follow_name(f))),
                            None => pane.remove("follow"),
                        };
                        Value::Object(pane)
                    })
                    .collect();
                col.insert("panes".into(), Value::Array(panes));
                Value::Object(col)
            })
            .collect();
        top.insert("columns".into(), Value::Array(columns));
        Value::Object(top).to_string()
    }

    /// Read a stored layout. A value this build cannot read (it does not parse, or it was
    /// written in a newer format) is [`Stored::SetAside`]: kept, never written over, and
    /// the page opens as one pane (§2.3). The layout read still needs [`Layout::repair`].
    pub fn from_json(text: &str) -> Stored {
        let Ok(Value::Object(mut top)) = serde_json::from_str::<Value>(text) else {
            return Stored::SetAside;
        };
        match top.get("v").and_then(Value::as_u64) {
            Some(v) if v <= FORMAT => {}
            _ => return Stored::SetAside,
        }
        let Some(Value::Array(cols)) = top.remove("columns") else { return Stored::SetAside };
        let id_of = |v: Option<&Value>| v.and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as PaneId);
        let focus = id_of(top.get("focus")).unwrap_or(0);
        let source = id_of(top.get("source"));
        let next = id_of(top.get("next")).unwrap_or(1);
        for k in ["v", "focus", "source", "next"] {
            top.remove(k);
        }
        let mut columns = Vec::new();
        for col in cols {
            let Value::Object(mut col) = col else { continue };
            let width = col.remove("w").and_then(|w| w.as_f64()).unwrap_or(0.0) as f32;
            let mut panes = Vec::new();
            if let Some(Value::Array(ps)) = col.remove("panes") {
                for p in ps {
                    let Value::Object(mut p) = p else { continue };
                    let id = id_of(p.get("id")).unwrap_or(0);
                    let height = p.get("h").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let view = p.get("view").map(view_from_json).unwrap_or(View::Empty);
                    let follow = p.get("follow").and_then(Value::as_str).and_then(follow_from_name);
                    for k in ["id", "h", "view", "follow"] {
                        p.remove(k);
                    }
                    panes.push(Pane { id, height, view, follow, extra: p });
                }
            }
            columns.push(Column { width, panes, extra: col });
        }
        Stored::Layout(Layout { columns, focus, source, next, extra: top })
    }
}

/// What a stored value read as.
#[derive(Clone, Debug, PartialEq)]
pub enum Stored {
    Layout(Layout),
    /// Unreadable or newer: set aside (`plotweb_panes/{book}.unread`), never written over.
    SetAside,
}

/// Scale `shares` to sum to 1 (equal shares if they sum to nothing or are not finite).
fn normalise<'a>(shares: impl Iterator<Item = &'a mut f32>) {
    let mut all: Vec<&mut f32> = shares.collect();
    let n = all.len();
    if n == 0 {
        return;
    }
    for s in all.iter_mut() {
        if !s.is_finite() || **s < 0.0 {
            **s = 0.0;
        }
    }
    let sum: f32 = all.iter().map(|s| **s).sum();
    for s in all.iter_mut() {
        **s = if sum > 0.0 { **s / sum } else { 1.0 / n as f32 };
    }
}

fn follow_name(f: Follow) -> &'static str {
    match f {
        Follow::Pov => "pov",
        Follow::Setting => "setting",
        Follow::When => "when",
    }
}

fn follow_from_name(s: &str) -> Option<Follow> {
    match s {
        "pov" => Some(Follow::Pov),
        "setting" => Some(Follow::Setting),
        "when" => Some(Follow::When),
        _ => None,
    }
}

fn view_json(view: &View) -> Value {
    let opt = |o: &Option<String>| o.as_ref().map_or(Value::Null, |s| json!(s));
    match view {
        View::Node(id) => json!({ "node": id }),
        View::Manuscript(m) => json!({ "manuscript": opt(m) }),
        View::Timeline => json!("timeline"),
        View::Connections => json!("connections"),
        View::Calendar => json!("calendar"),
        View::History(m) => json!({ "history": opt(m) }),
        View::Typography(m) => json!({ "typography": opt(m) }),
        View::BetaReaders(m) => json!({ "beta_readers": opt(m) }),
        View::Empty => json!("empty"),
    }
}

/// A view as stored; anything this build does not know reads as `Empty`.
fn view_from_json(v: &Value) -> View {
    match v {
        Value::String(s) => match s.as_str() {
            "timeline" => View::Timeline,
            "connections" => View::Connections,
            "calendar" => View::Calendar,
            _ => View::Empty,
        },
        Value::Object(o) if o.len() == 1 => {
            let (k, v) = o.iter().next().expect("one key");
            let opt = || v.as_str().map(str::to_string);
            match k.as_str() {
                "node" => opt().map_or(View::Empty, View::Node),
                "manuscript" => View::Manuscript(opt()),
                "history" => View::History(opt()),
                "typography" => View::Typography(opt()),
                "beta_readers" => View::BetaReaders(opt()),
                _ => View::Empty,
            }
        }
        _ => View::Empty,
    }
}

/// How `layout` is drawn in a window `width` pixels wide (§4.1, §6.1): stops on a phone
/// (up to [`PHONE_MAX_PX`]); tabs under [`TABS_BELOW_PX`] once there are two panes; at
/// 1000px and wider, columns when every column gets at least [`PANE_MIN_PX`] (beside the
/// binder, or beside the tools rail when the binder is a sheet), tabs otherwise. One pane
/// alone is drawn as it always was ([`Drawing::Columns`]) above a phone's width.
///
/// Only the drawing depends on the width: the layout is the same at every width, so a
/// window made narrower, or a tablet turned, flushes, closes and drops nothing (P10f).
pub fn drawing(width: f32, layout: &Layout) -> Drawing {
    drawing_of(width, layout.columns.len(), layout.pane_count())
}

/// [`drawing`], of a layout with `columns` columns and `panes` panes.
fn drawing_of(width: f32, columns: usize, panes: usize) -> Drawing {
    if width <= PHONE_MAX_PX {
        return Drawing::Stops;
    }
    let n = columns.max(1) as f32;
    if panes <= 1 {
        return Drawing::Columns;
    }
    if width < TABS_BELOW_PX {
        return Drawing::Tabs;
    }
    let sheet = columns >= MAX_COLUMNS || BINDER_PX + n * PANE_MIN_PX > width;
    let stage = width - if sheet { RAIL_PX } else { BINDER_PX };
    if n <= 1.0 || stage / n >= PANE_MIN_PX { Drawing::Columns } else { Drawing::Tabs }
}

/// The width of each column in a stage `stage` pixels wide, in whole pixels (§4.1: panes
/// are drawn at definite sizes, never as shares), filling the stage exactly: each its
/// share, but none under [`PANE_MIN_PX`] while the stage has room for that (halving a
/// column twice makes a share too small for one; the others give what it lacks).
pub fn column_px(stage: f32, layout: &Layout) -> Vec<f32> {
    let shares: Vec<f32> = layout.columns.iter().map(|c| c.width).collect();
    share_px(stage, &shares, PANE_MIN_PX)
}

/// The height of each pane of `column` in a stage `height` pixels high, the same way
/// (§4.2): whole pixels filling the column, none under [`ROW_MIN_PX`] while there is room.
pub fn row_px(height: f32, column: &Column) -> Vec<f32> {
    let shares: Vec<f32> = column.panes.iter().map(|p| p.height).collect();
    share_px(height, &shares, ROW_MIN_PX)
}

/// `total` pixels shared out by `shares` in whole pixels that sum to it exactly, each at
/// least `min` while `total` holds that many. When it does not, every one is given the
/// same: a share of nothing (a repaired column, or rows dragged to the minimum in a taller
/// window) is never drawn at nothing, so a focused pane is always seen (§20.1).
fn share_px(total: f32, shares: &[f32], min: f32) -> Vec<f32> {
    let n = shares.len();
    let whole = total.max(0.0).floor();
    let mut px: Vec<f32> = shares.iter().map(|s| whole * s).collect();
    if whole < n as f32 * min {
        px = vec![whole / n as f32; n];
    } else {
        let mut held = vec![false; n];
        // Each pass holds at least one more at the minimum, so `n` passes settle it.
        for _ in 0..n {
            for i in 0..n {
                held[i] |= px[i] < min;
            }
            let room = whole - min * held.iter().filter(|h| **h).count() as f32;
            let free: f32 = (0..n).filter(|&i| !held[i]).map(|i| shares[i]).sum();
            for i in 0..n {
                px[i] = if held[i] { min } else { room * shares[i] / free };
            }
        }
    }
    let mut left = whole;
    for (i, w) in px.iter_mut().enumerate() {
        *w = if i + 1 == n { left } else { w.round().min(left) };
        left -= *w;
    }
    px
}

/// Where a pane is drawn on the stage, in whole pixels ([`pane_rects`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneRect {
    pub id: PaneId,
    pub col: usize,
    pub row: usize,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// Where each pane is drawn on a stage `width` × `height` pixels, in reading order: every
/// pane a definite size ([`column_px`], [`row_px`]), the panes of a column filling it.
pub fn pane_rects(width: f32, height: f32, layout: &Layout) -> Vec<PaneRect> {
    let widths = column_px(width, layout);
    let mut out = Vec::new();
    let mut left = 0.0;
    for (col, (column, w)) in layout.columns.iter().zip(widths).enumerate() {
        let mut top = 0.0;
        for (row, (pane, h)) in column.panes.iter().zip(row_px(height, column)).enumerate() {
            out.push(PaneRect { id: pane.id, col, row, left, top, width: w, height: h });
            top += h;
        }
        left += w;
    }
    out
}

/// Whether the binder is a sheet rather than the sidebar (§6.4): on a phone; with three
/// columns drawn; or when the columns drawn do not fit beside it. Tabs draw one pane, so
/// beside tabs it is the sidebar wherever one 400px pane fits beside it (every width above
/// a phone's).
pub fn binder_is_sheet(width: f32, layout: &Layout) -> bool {
    if width <= PHONE_MAX_PX {
        return true;
    }
    let drawn = match drawing(width, layout) {
        Drawing::Columns => layout.columns.len().max(1),
        Drawing::Tabs | Drawing::Stops => 1,
    };
    drawn >= MAX_COLUMNS || BINDER_PX + drawn as f32 * PANE_MIN_PX > width
}

/// How the binder is drawn (§6.4), from [`binder_is_sheet`]: a sheet on a phone is the
/// bottom sheet it has always been there (P7c); elsewhere a sheet slides in from the left
/// beside the tools rail.
pub fn binder_drawn(width: f32, layout: &Layout) -> BinderAs {
    match (binder_is_sheet(width, layout), width <= PHONE_MAX_PX) {
        (false, _) => BinderAs::Sidebar,
        (true, true) => BinderAs::BottomSheet,
        (true, false) => BinderAs::Sheet,
    }
}

/// Where a row dropped at (`fx`, `fy`) of the pane `pane` lands, as the layout is drawn
/// (§5.1, P10f): as columns, [`Layout::drop_zone`]. As tabs only the pane in front is a
/// target, and its right edge is "a new tab after it" while the caps leave room for one
/// (`room`, [`Layout::room`]: recorded right of it, or below it with three columns); the
/// rest of it replaces. On a phone a split is never asked for by a drop: the pane in front
/// is replaced, nothing else (§6.3).
pub fn drop_zone_drawn(layout: &Layout, drawing: Drawing, pane: PaneId, fx: f32, fy: f32, room: Room) -> Option<DropZone> {
    layout.pane(pane)?;
    match drawing {
        Drawing::Columns => layout.drop_zone(pane, fx, fy, room),
        Drawing::Tabs => Some(if (room.right || room.below) && fx > 1.0 - EDGE_SHARE { DropZone::Right } else { DropZone::Here }),
        Drawing::Stops => Some(DropZone::Here),
    }
}

/// The tab (or stop) a key on a tab strip moves to (§11, the WAI-ARIA tabs pattern; the
/// panes' strip, and the manuscript page's Content and Settings): the
/// one before or after `at` in reading order, round from either end, or the first or the
/// last. `None` for any other key, or a tab that is not in `order`.
pub fn tab_key<T: Copy + PartialEq>(order: &[T], at: T, key: &str) -> Option<T> {
    let i = order.iter().position(|&id| id == at)?;
    let n = order.len();
    match key {
        "ArrowRight" | "ArrowDown" => Some(order[(i + 1) % n]),
        "ArrowLeft" | "ArrowUp" => Some(order[(i + n - 1) % n]),
        "Home" => order.first().copied(),
        "End" => order.last().copied(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(s: &str) -> View {
        View::Node(s.into())
    }

    /// Room for a column only, as P10c had.
    fn cols(right: bool) -> Room {
        Room { right, below: false }
    }

    fn views(l: &Layout) -> Vec<View> {
        l.panes().map(|p| p.view.clone()).collect()
    }

    /// Every invariant the page relies on, checked after any operation.
    fn check(l: &Layout) {
        assert!(!l.columns.is_empty() && l.columns.len() <= MAX_COLUMNS, "1..=3 columns");
        for c in &l.columns {
            assert!(!c.panes.is_empty() && c.panes.len() <= MAX_PER_COLUMN, "1..=3 panes a column");
            let h: f32 = c.panes.iter().map(|p| p.height).sum();
            assert!((h - 1.0).abs() < 1e-3, "heights sum to 1: {h}");
        }
        let w: f32 = l.columns.iter().map(|c| c.width).sum();
        assert!((w - 1.0).abs() < 1e-3, "widths sum to 1: {w}");
        assert!(l.pane(l.focus).is_some(), "the focus names a pane");
        if let Some(s) = l.source {
            assert!(l.pane(s).is_some(), "the source names a pane");
        }
        let mut ids: Vec<PaneId> = l.panes().map(|p| p.id).collect();
        assert!(ids.iter().all(|&i| i < l.next), "next is past every id");
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), l.pane_count(), "ids are unique");
        let shown: Vec<View> = views(l).into_iter().filter(|v| !v.is_empty()).collect();
        for (i, v) in shown.iter().enumerate() {
            assert!(!shown[i + 1..].contains(v), "{v:?} is shown twice: {:?}", views(l));
        }
    }

    #[test]
    fn opening_what_a_pane_shows_focuses_it_and_changes_nothing_else() {
        let mut l = Layout::single(node("a"));
        let right = l.split_right(1).unwrap();
        assert_eq!(l.open(node("b"), Placement::Here(right)), Opened::Placed(right));
        let before = l.clone();
        for how in [Placement::Here(right), Placement::Right(right), Placement::Below(right)] {
            assert_eq!(l.open(node("a"), how), Opened::Focused(1));
            assert_eq!(l.focus, 1);
            let mut same = l.clone();
            same.focus = before.focus;
            assert_eq!(same, before, "only the focus moved");
        }
        check(&l);
    }

    #[test]
    fn the_caps_hold_and_the_last_pane_empties() {
        let mut l = Layout::single(node("a"));
        assert!(l.split_right(1).is_some());
        assert!(l.split_right(1).is_some());
        assert_eq!(l.split_right(1), None, "a fourth column is refused");
        assert_eq!(l.open(node("z"), Placement::Right(1)), Opened::Refused);
        assert!(l.split_down(1).is_some());
        assert!(l.split_down(1).is_some());
        assert_eq!(l.split_down(1), None, "a fourth pane in a column is refused");
        assert_eq!(l.open(node("z"), Placement::Below(1)), Opened::Refused);
        check(&l);
        let ids: Vec<PaneId> = l.panes().map(|p| p.id).collect();
        for id in &ids[1..] {
            assert!(l.close(*id));
            check(&l);
        }
        assert_eq!(l.pane_count(), 1);
        assert!(l.close(1));
        assert_eq!(l.pane_count(), 1, "the last pane is emptied, not removed");
        assert_eq!(views(&l), vec![View::Empty]);
        assert!(!l.close(99));
    }

    #[test]
    fn closing_gives_the_space_to_the_neighbour_and_ids_are_never_reused() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        assert!((l.columns[0].width - 0.5).abs() < 1e-6);
        assert!(l.close(b));
        assert!((l.columns[0].width - 1.0).abs() < 1e-6);
        let c = l.split_right(1).unwrap();
        assert!(c > b, "a closed pane's id is never given again");
        let d = l.split_down(c).unwrap();
        assert!(l.close(c));
        assert!((l.pane(d).unwrap().height - 1.0).abs() < 1e-6, "the top pane's height goes below");
        assert_eq!(l.focus, d);
        check(&l);
    }

    #[test]
    fn beside_prefers_the_follow_pane_then_splits_then_reuses() {
        let all = |_: PaneId| true;
        let mut l = Layout::single(node("a"));
        let f = l.split_right(1).unwrap();
        // One that shows nothing is taken before a new one is made.
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(1, Ask::Right, cols(true), &[], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(f, Ask::Link, cols(true), &[], all), Some(Placement::Right(f)), "a link never lands on its own pane");
        assert_eq!(l.beside(f, Ask::Right, cols(true), &[], all), Some(Placement::Here(f)), "a Shift-click from it does");
        l.set_follow(f, Some(Follow::Pov));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[], all), Some(Placement::Here(f)));
        assert_eq!(l.open(node("b"), Placement::Here(f)), Opened::Placed(f));
        assert_eq!(l.pane(f).unwrap().follow, None, "opening into a follow pane pins it");
        // No follow pane: a split right, while there is room.
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[], all), Some(Placement::Right(1)));
        // No room: the other pane the author was in longest ago.
        assert_eq!(l.beside(1, Ask::Link, cols(false), &[1, f], all), Some(Placement::Here(f)));
        let third = l.split_right(f).unwrap();
        assert_eq!(l.open(node("c"), Placement::Here(third)), Opened::Placed(third));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[1, f, third], all), Some(Placement::Here(third)), "three columns: none more");
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[third, 1, f], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[1, f], all), Some(Placement::Here(third)), "never focused: longest");
        // Never one holding text that cannot be written out, a follow pane neither.
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[third, 1, f], |p| p != f), Some(Placement::Here(third)));
        l.set_follow(f, Some(Follow::Pov));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[f, third, 1], |p| p != f), Some(Placement::Here(third)));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[], |_| false), None, "nowhere");
        assert_eq!(l.beside(99, Ask::Link, cols(true), &[], all), None);
        // A Shift-click is for a pane of its own: the follow pane is one like any other.
        l.set_follow(f, None);
        l.set_follow(third, Some(Follow::Pov));
        assert_eq!(l.beside(1, Ask::Link, cols(true), &[third, 1, f], all), Some(Placement::Here(third)));
        assert_eq!(l.beside(1, Ask::Right, cols(true), &[third, 1, f], all), Some(Placement::Here(f)));
        l.set_follow(third, None);
        l.set_follow(f, Some(Follow::Pov));
        // From the follow pane itself: not in it.
        assert_eq!(l.beside(f, Ask::Link, cols(true), &[f, 1, third], all), Some(Placement::Here(third)));
        // The only pane, and no room: where the author is.
        let one = Layout::single(node("a"));
        assert_eq!(one.beside(1, Ask::Link, cols(false), &[1], all), Some(Placement::Here(1)));
        check(&l);
    }

    #[test]
    fn columns_are_whole_pixels_that_fill_the_stage() {
        let mut l = Layout::single(node("a"));
        assert_eq!(column_px(1164.0, &l), vec![1164.0]);
        l.split_right(1);
        l.split_right(1);
        let shares: Vec<f32> = l.columns.iter().map(|c| c.width).collect();
        assert_eq!(shares, vec![0.25, 0.25, 0.5]);
        // A quarter of it is too narrow for a pane: the widest gives what is missing.
        assert_eq!(column_px(1396.0, &l), vec![400.0, 400.0, 596.0]);
        assert_eq!(column_px(2000.0, &l), vec![500.0, 500.0, 1000.0]);
        l.take_widths(&[400.0, 400.0, 596.0]);
        assert_eq!(column_px(1396.0, &l), vec![400.0, 400.0, 596.0]);
        l.equal_columns();
        assert_eq!(column_px(1396.0, &l), vec![465.0, 465.0, 466.0]);
        check(&l);
        for stage in [0.0, 1.0, 801.5, 1199.0, 1200.0, 2515.9] {
            let px = column_px(stage, &l);
            assert_eq!(px.iter().sum::<f32>(), stage.floor(), "{px:?}");
            assert!(px.iter().all(|w| w.fract() == 0.0 && *w >= 0.0));
        }
    }

    #[test]
    fn there_is_room_for_a_column_only_where_it_would_be_drawn_as_one() {
        let one = Layout::single(node("a"));
        let mut two = one.clone();
        two.split_right(1);
        let mut three = two.clone();
        three.split_right(1);
        assert!(one.room_for_column(1440.0) && two.room_for_column(1440.0));
        assert!(!three.room_for_column(4000.0), "three is the most");
        assert!(one.room_for_column(1000.0), "two columns and the rail");
        assert!(!one.room_for_column(999.0));
        assert!(!two.room_for_column(1200.0));
        assert!(!one.room_for_column(390.0));
    }

    #[test]
    fn a_follow_pane_never_shows_what_another_pane_shows() {
        let mut l = Layout::single(node("scene"));
        let f = l.split_right(1).unwrap();
        l.set_follow(f, Some(Follow::Pov));
        assert_eq!(l.retarget_follow(f, node("ines")), Retarget::Shown);
        assert_eq!(l.retarget_follow(f, node("ines")), Retarget::Unchanged);
        assert_eq!(l.retarget_follow(f, node("scene")), Retarget::OpenIn(1));
        assert_eq!(l.pane(f).unwrap().view, node("ines"), "kept what it showed");
        assert_eq!(l.retarget_follow(1, node("x")), Retarget::NotFollowing);
        assert_eq!(l.focus, f, "a retarget never moves the focus");
    }

    #[test]
    fn the_follow_source_is_the_scene_the_author_was_last_in() {
        let mut l = Layout::single(node("harbour"));
        let cliff = l.split_right(1).unwrap();
        let ford = l.split_right(cliff).unwrap();
        l.focus_pane(1);
        let all = |_: PaneId| true;
        // The focused pane's scene; from a pane without one, the pane recorded.
        assert_eq!(l.follow_source(&[], all), Some(1));
        l.set_source(cliff);
        l.focus_pane(ford);
        assert_eq!(l.follow_source(&[ford, cliff, 1], |p| p != ford), Some(cliff));
        // Recorded, but it shows a note now, or follows: the scene before it, not the leftmost.
        l.set_source(ford);
        assert_eq!(l.follow_source(&[ford, cliff, 1], |p| p != ford), Some(cliff));
        l.set_follow(ford, Some(Follow::Pov));
        assert_eq!(l.follow_source(&[ford, cliff, 1], all), Some(cliff), "a follow pane is never followed");
        assert_eq!(l.follow_source(&[ford, 1, cliff], all), Some(1));
        // Not known: the first in reading order; none, with no scene anywhere.
        assert_eq!(l.follow_source(&[], all), Some(1));
        assert_eq!(l.follow_source(&[ford, 99], |p| p == cliff), Some(cliff));
        assert_eq!(l.follow_source(&[ford, cliff, 1], |_| false), None);
        // The source closed: the one before it.
        l.set_follow(ford, None);
        l.set_source(ford);
        l.focus_pane(ford);
        l.close(ford);
        assert_eq!(l.source, None);
        assert_eq!(l.follow_source(&[1, cliff], |p| p != l.focus), Some(1));
    }

    #[test]
    fn typing_pins_a_follow_pane_and_nothing_retargets_it_after() {
        let mut l = Layout::single(node("scene"));
        let f = l.split_right(1).unwrap();
        l.set_follow(f, Some(Follow::Setting));
        assert_eq!(l.retarget_follow(f, node("quay")), Retarget::Shown);
        let others = l.pane(1).cloned();
        assert_eq!(l.typed_in(f), Some(Follow::Setting));
        assert_eq!(l.pane(f).unwrap().follow, None);
        assert_eq!(l.retarget_follow(f, node("ford")), Retarget::NotFollowing);
        assert_eq!(l.pane(f).unwrap().view, node("quay"), "what is being typed in stays");
        assert_eq!(l.pane(1).cloned(), others);
        // Once is enough, and a pane that did not follow is nothing to say.
        assert_eq!(l.typed_in(f), None);
        assert_eq!(l.typed_in(1), None);
        assert_eq!(l.typed_in(99), None);
    }

    #[test]
    fn back_skips_what_other_panes_show() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        l.open(node("b"), Placement::Here(b));
        let stack = vec![View::Timeline, node("b"), View::Empty];
        assert_eq!(l.back_target(&stack), Some(0), "b is on screen already");
        assert_eq!(l.back_target(&[node("a")]), None);
    }

    #[test]
    fn a_preset_keeps_panes_in_reading_order_and_never_fills_twice() {
        let none = |_: PaneId| false;
        let mut l = Layout::single(node("scene"));
        let timeline = Fill { view: View::Timeline, follow: None };
        let closed = l.apply_preset(&[1, 2], &[Fill { view: node("scene"), follow: None }, timeline.clone(), timeline], none);
        assert_eq!(closed, Some(vec![]));
        assert_eq!(views(&l), vec![node("scene"), View::Timeline, View::Empty]);
        check(&l);
        let focus = l.focus;
        let closed = l.apply_preset(&[1], &[], none).unwrap();
        assert_eq!(closed.len(), 2);
        assert_eq!(l.focus, focus, "the focused pane is kept");
        check(&l);
    }

    #[test]
    fn a_preset_keeps_the_focused_pane_and_the_others_in_reading_order() {
        let none = |_: PaneId| false;
        // a | b | c, the focus in c: two columns keep a and c, in that order.
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        let c = l.split_right(b).unwrap();
        l.open(node("b"), Placement::Here(b));
        l.open(node("c"), Placement::Here(c));
        l.equal_columns();
        l.focus_pane(c);
        assert_eq!(l.preset_closes(PRESETS[1], none), Some(vec![b]));
        let mut side = l.clone();
        assert_eq!(side.apply_preset(PRESETS[1], &preset_fills(1), none), Some(vec![b]));
        assert_eq!(views(&side), vec![node("a"), node("c")], "reading order, not the focused one first");
        assert_eq!(side.focus, c);
        check(&side);
        // Writing + notes from three columns: nothing to close, a stacked under c.
        let mut notes = l.clone();
        assert_eq!(notes.apply_preset(PRESETS[2], &preset_fills(2), none), Some(vec![]));
        assert_eq!(notes.columns.iter().map(|c| c.panes.len()).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(views(&notes), vec![node("a"), node("b"), node("c")]);
        assert_eq!(notes.preset(), Some(2));
        check(&notes);
        // An empty pane goes before one that shows something; a pane holding text that
        // cannot be written out stays, before either.
        let mut e = l.clone();
        e.columns[0].panes[0].view = View::Empty;
        assert_eq!(e.preset_closes(PRESETS[1], none), Some(vec![1]));
        assert_eq!(e.preset_closes(PRESETS[1], |id| id == 1), Some(vec![b]));
        assert_eq!(e.preset_closes(PRESETS[0], |id| id == 1), None, "two must stay, one place");
        let before = e.clone();
        assert_eq!(e.apply_preset(PRESETS[0], &[], |id| id == 1), None);
        assert_eq!(e, before, "refused: nothing changed");
        // The source closed is no source.
        l.set_source(b);
        l.apply_preset(PRESETS[0], &[], none);
        assert_eq!(l.source, None);
        assert_eq!(views(&l), vec![node("c")]);
    }

    #[test]
    fn a_preset_fills_its_places_and_skips_what_a_kept_pane_shows_or_follows() {
        let none = |_: PaneId| false;
        // One scene: side by side adds a POV follow pane; three columns a POV and a timeline
        // following When.
        let mut l = Layout::single(node("scene"));
        l.apply_preset(PRESETS[3], &preset_fills(3), none);
        let panes: Vec<(View, Option<Follow>)> = l.panes().map(|p| (p.view.clone(), p.follow)).collect();
        assert_eq!(
            panes,
            vec![(node("scene"), None), (View::Empty, Some(Follow::Pov)), (View::Timeline, Some(Follow::When))]
        );
        assert_eq!(l.focus, 1, "the focus stays where it was");
        check(&l);
        // A kept pane shows the timeline: the place goes to the next fill, else Empty.
        let mut t = Layout::single(node("scene"));
        let r = t.split_right(1).unwrap();
        t.open(View::Timeline, Placement::Here(r));
        t.focus_pane(1);
        t.apply_preset(PRESETS[3], &preset_fills(3), none);
        let panes: Vec<(View, Option<Follow>)> = t.panes().map(|p| (p.view.clone(), p.follow)).collect();
        assert_eq!(panes, vec![(node("scene"), None), (View::Timeline, None), (View::Empty, Some(Follow::Pov))]);
        check(&t);
        // A kept pane follows the POV already: no second one.
        let mut f = Layout::single(node("scene"));
        let r = f.split_right(1).unwrap();
        f.open(node("ines"), Placement::Here(r));
        f.set_follow(r, Some(Follow::Pov));
        f.focus_pane(1);
        f.apply_preset(PRESETS[3], &preset_fills(3), none);
        let panes: Vec<(View, Option<Follow>)> = f.panes().map(|p| (p.view.clone(), p.follow)).collect();
        assert_eq!(
            panes,
            vec![(node("scene"), None), (node("ines"), Some(Follow::Pov)), (View::Timeline, Some(Follow::When))]
        );
        // Only what a kept pane shows is skipped: a POV note open in a kept pane (not
        // following) still gets its follow pane, which starts empty (its badge points there).
        let mut n = Layout::single(node("scene"));
        let r = n.split_right(1).unwrap();
        n.open(node("ines"), Placement::Here(r));
        n.focus_pane(1);
        n.apply_preset(PRESETS[3], &preset_fills(3), none);
        let panes: Vec<(View, Option<Follow>)> = n.panes().map(|p| (p.view.clone(), p.follow)).collect();
        assert_eq!(panes[2], (View::Empty, Some(Follow::Pov)));
        check(&n);
        // Single: the focused pane alone; an unknown shape is refused.
        let mut s = f.clone();
        assert_eq!(s.apply_preset(PRESETS[0], &preset_fills(0), none).map(|c| c.len()), Some(2));
        assert_eq!(views(&s), vec![node("scene")]);
        assert_eq!(s.preset(), Some(0));
        for bad in [&[][..], &[1, 1, 1, 1], &[4], &[0, 1]] {
            assert_eq!(s.clone().apply_preset(bad, &[], none), None);
        }
    }

    #[test]
    fn the_edges_are_drop_targets_while_there_is_room_and_the_right_one_wins() {
        let both = Room { right: true, below: true };
        let l = Layout::single(node("a"));
        assert_eq!(l.drop_zone(1, 0.5, 0.5, both), Some(DropZone::Here));
        assert_eq!(l.drop_zone(1, 0.71, 0.2, both), Some(DropZone::Right));
        assert_eq!(l.drop_zone(1, 0.7, 0.2, both), Some(DropZone::Here), "the right 30% only");
        assert_eq!(l.drop_zone(1, 0.2, 0.71, both), Some(DropZone::Below));
        assert_eq!(l.drop_zone(1, 0.9, 0.9, both), Some(DropZone::Right), "the right edge wins the corner");
        assert_eq!(l.drop_zone(1, 0.9, 0.9, Room { right: false, below: true }), Some(DropZone::Below));
        assert_eq!(l.drop_zone(1, 0.9, 0.9, Room::default()), Some(DropZone::Here), "no room: replace");
        assert_eq!(l.drop_zone(99, 0.5, 0.5, both), None);
        // At the caps no edge is offered, whatever the page has room for.
        let g = grid();
        for p in g.panes() {
            assert_eq!(g.drop_zone(p.id, 0.95, 0.95, both), Some(DropZone::Here));
        }
        let mut three = Layout::single(node("a"));
        let b = three.split_right(1).unwrap();
        three.split_right(b);
        assert_eq!(three.drop_zone(1, 0.95, 0.5, both), Some(DropZone::Here), "three columns");
        assert_eq!(three.drop_zone(1, 0.95, 0.95, both), Some(DropZone::Below), "but room below");
        let mut col = Layout::single(node("a"));
        let m = col.split_down(1).unwrap();
        col.split_down(m);
        assert_eq!(col.drop_zone(1, 0.5, 0.95, both), Some(DropZone::Here), "three in the column");
        assert_eq!(col.drop_zone(1, 0.95, 0.95, both), Some(DropZone::Right));
    }

    #[test]
    fn focus_moves_between_neighbours() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        let c = l.split_down(b).unwrap();
        assert_eq!(l.focus, c);
        assert!(l.focus_move(Dir::Up, 0.0));
        assert_eq!(l.focus, b);
        assert!(l.focus_move(Dir::Left, 0.0));
        assert_eq!(l.focus, 1);
        assert!(!l.focus_move(Dir::Left, 0.0));
        assert!(l.focus_move(Dir::Right, 0.0));
        assert_eq!(l.focus, b);
    }

    #[test]
    fn resizing_keeps_the_shares_whole_and_above_the_minimum() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        l.split_down(b);
        assert!(l.resize_column(0, 0.95, 0.2));
        assert!((l.columns[0].width - 0.8).abs() < 1e-6);
        assert!(l.resize_row(1, 1, 0.01, 0.2));
        assert!((l.columns[1].panes[1].height - 0.2).abs() < 1e-6);
        check(&l);
        assert!(!l.resize_column(5, 0.5, 0.1));
    }

    #[test]
    fn repair_mends_every_malformed_layout() {
        // Over the caps, a duplicate view, a duplicate and a zero id, a gone node, a
        // focus and source naming nothing, shares that do not sum.
        let pane = |id, view: View| Pane { id, height: 3.0, view, follow: Some(Follow::Pov), extra: Map::new() };
        let col = |panes| Column { width: 7.0, panes, extra: Map::new() };
        let mut l = Layout {
            columns: vec![
                col(vec![pane(1, node("a")), pane(1, node("a")), pane(0, node("gone")), pane(4, View::Timeline)]),
                col(vec![]),
                col(vec![pane(5, node("trashed"))]),
                col(vec![pane(6, View::Calendar)]),
                col(vec![pane(7, View::History(None))]),
            ],
            focus: 99,
            source: Some(98),
            next: 0,
            extra: Map::new(),
        };
        let emptied = l.repair(|v| match v {
            View::Node(n) if n == "gone" => Some(Gone::Missing),
            View::Node(n) if n == "trashed" => Some(Gone::Trashed),
            _ => None,
        });
        check(&l);
        assert_eq!(l.columns.len(), 3);
        assert_eq!(l.columns[0].panes.len(), 3);
        let whys: Vec<Gone> = emptied.iter().map(|(_, g)| g.clone()).collect();
        assert_eq!(whys, vec![Gone::Twice, Gone::Missing, Gone::Trashed]);
        assert_eq!(views(&l), vec![node("a"), View::Empty, View::Empty, View::Empty, View::Calendar]);
        assert_eq!(l.focus, l.columns[0].panes[0].id);
        assert_eq!(l.source, None);

        // Nothing at all: today's page, one pane.
        let mut none = Layout { columns: vec![], focus: 0, source: None, next: 0, extra: Map::new() };
        none.repair(|_| None);
        check(&none);
        assert_eq!(none.pane_count(), 1);
    }

    #[test]
    fn the_format_round_trips_and_keeps_what_it_does_not_know() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        l.open(View::History(Some("ms".into())), Placement::Here(b));
        l.set_follow(b, Some(Follow::When));
        l.set_source(1);
        l.split_down(b);
        let json = l.to_json();
        assert_eq!(Layout::from_json(&json), Stored::Layout(l.clone()));

        // Unknown keys (a later build's) are kept through a read and a write.
        let mut v: Value = serde_json::from_str(&json).unwrap();
        v["future"] = json!({"x": 1});
        v["columns"][0]["tint"] = json!("blue");
        v["columns"][0]["panes"][0]["pinned"] = json!(true);
        v["columns"][1]["panes"][0]["view"] = json!({"graph": "g"});
        let Stored::Layout(read) = Layout::from_json(&v.to_string()) else { panic!("readable") };
        let again: Value = serde_json::from_str(&read.to_json()).unwrap();
        assert_eq!(again["future"], json!({"x": 1}));
        assert_eq!(again["columns"][0]["tint"], json!("blue"));
        assert_eq!(again["columns"][0]["panes"][0]["pinned"], json!(true));
        assert_eq!(again["columns"][1]["panes"][0]["view"], json!("empty"), "an unknown view reads as Empty");

        // Newer, or unreadable: set aside.
        v["v"] = json!(FORMAT + 1);
        assert_eq!(Layout::from_json(&v.to_string()), Stored::SetAside);
        assert_eq!(Layout::from_json("not json"), Stored::SetAside);
        assert_eq!(Layout::from_json("[1,2]"), Stored::SetAside);
        assert_eq!(Layout::from_json(r#"{"v":1}"#), Stored::SetAside);
    }

    #[test]
    fn the_binder_is_a_sheet_on_phones_at_three_columns_and_when_columns_do_not_fit() {
        let one = Layout::single(node("a"));
        let mut two = one.clone();
        two.split_right(1);
        let mut three = two.clone();
        three.split_right(1);
        assert!(binder_is_sheet(390.0, &one));
        assert!(binder_is_sheet(768.0, &one));
        assert!(!binder_is_sheet(769.0, &one));
        assert!(!binder_is_sheet(1440.0, &one));
        assert!(!binder_is_sheet(1440.0, &two));
        assert!(binder_is_sheet(1075.0, &two), "276 + 2 x 400 > 1075");
        assert!(!binder_is_sheet(1076.0, &two));
        assert!(binder_is_sheet(1440.0, &three));
        assert_eq!(drawing(1440.0, &three), Drawing::Columns);
        assert_eq!(drawing(1150.0, &three), Drawing::Tabs, "three columns under 1200px");
        assert_eq!(drawing(900.0, &two), Drawing::Tabs);
        assert!(!binder_is_sheet(900.0, &two), "tabs: the sidebar fits beside one pane");
        assert_eq!(drawing(900.0, &one), Drawing::Columns);
        assert_eq!(drawing(390.0, &one), Drawing::Stops);
    }

    // ── Narrow screens (P10f, §6) ─────────────────────────────────────────────

    /// One pane; two columns; one column of two; three columns; a 3×3 grid.
    fn shapes() -> [(&'static str, Layout); 5] {
        let one = Layout::single(node("a"));
        let mut two = one.clone();
        two.split_right(1);
        let mut stacked = one.clone();
        stacked.split_down(1);
        let mut three = two.clone();
        three.split_right(1);
        [("one", one), ("two", two), ("stacked", stacked), ("three", three), ("grid", grid())]
    }

    #[test]
    fn the_drawing_at_each_width() {
        use Drawing::{Columns as C, Stops as S, Tabs as T};
        // Widths: 360, 390 (phones), 768 (the last phone width), 769, 900, 999 (tabs once
        // there are two), 1000, 1075, 1150, 1199, 1244, 1280, 1440.
        let widths = [360.0, 390.0, 768.0, 769.0, 900.0, 999.0, 1000.0, 1075.0, 1150.0, 1199.0, 1244.0, 1280.0, 1440.0];
        let want: [(&str, [Drawing; 13]); 5] = [
            ("one", [S, S, S, C, C, C, C, C, C, C, C, C, C]),
            ("two", [S, S, S, T, T, T, C, C, C, C, C, C, C]),
            ("stacked", [S, S, S, T, T, T, C, C, C, C, C, C, C]),
            ("three", [S, S, S, T, T, T, T, T, T, T, C, C, C]),
            ("grid", [S, S, S, T, T, T, T, T, T, T, C, C, C]),
        ];
        for ((name, layout), (want_name, want)) in shapes().iter().zip(want.iter()) {
            assert_eq!(name, want_name);
            for (w, d) in widths.iter().zip(want.iter()) {
                assert_eq!(drawing(*w, layout), *d, "{name} at {w}px");
            }
        }
    }

    #[test]
    fn the_binder_sheet_rule_at_each_width() {
        use BinderAs::{BottomSheet as B, Sheet as H, Sidebar as I};
        let widths = [360.0, 390.0, 768.0, 769.0, 900.0, 999.0, 1000.0, 1075.0, 1076.0, 1150.0, 1244.0, 1440.0];
        let want: [(&str, [BinderAs; 12]); 5] = [
            ("one", [B, B, B, I, I, I, I, I, I, I, I, I]),
            // Two columns from 1000px: beside the binder from 1076px (276 + 2 × 400).
            ("two", [B, B, B, I, I, I, H, H, I, I, I, I]),
            ("stacked", [B, B, B, I, I, I, I, I, I, I, I, I]),
            // Three columns drawn (from 1244px with the rail): always a sheet. As tabs, the
            // sidebar fits beside the one pane drawn.
            ("three", [B, B, B, I, I, I, I, I, I, I, H, H]),
            ("grid", [B, B, B, I, I, I, I, I, I, I, H, H]),
        ];
        for ((name, layout), (_, want)) in shapes().iter().zip(want.iter()) {
            for (w, b) in widths.iter().zip(want.iter()) {
                assert_eq!(binder_drawn(*w, layout), *b, "{name} at {w}px");
                assert_eq!(binder_is_sheet(*w, layout), *b != I, "{name} at {w}px");
            }
        }
    }

    #[test]
    fn a_width_changes_only_the_drawing() {
        // The record is read, never written, by the drawing: every shape keeps every pane,
        // its view and its follow at every width, and stores the same.
        for (name, layout) in shapes() {
            let stored = layout.to_json();
            for w in (300..=1600).step_by(7) {
                let _ = drawing(w as f32, &layout);
                let _ = binder_drawn(w as f32, &layout);
                let _ = layout.room(layout.focus, w as f32, 800.0);
            }
            assert_eq!(layout.to_json(), stored, "{name}");
        }
    }

    #[test]
    fn room_one_at_a_time_is_only_the_caps() {
        let [(_, one), (_, two), _, (_, three), (_, grid)] = shapes();
        // A tab more, as long as the caps allow; drawn columns as before.
        assert_eq!(one.room(1, 900.0, 800.0), Room { right: true, below: true }, "one pane under 1000px: the next makes tabs");
        assert_eq!(two.room(1, 900.0, 800.0), Room { right: true, below: true });
        assert_eq!(three.room(1, 1150.0, 800.0), Room { right: false, below: true }, "tabs at three columns");
        assert_eq!(grid.room(1, 900.0, 800.0), Room::default(), "nine is the most");
        assert_eq!(one.room(1, 390.0, 800.0), Room { right: true, below: true }, "a phone: room for another stop");
        // Columns: what fits on the stage, as P10c–P10e had it.
        assert_eq!(two.room(1, 1440.0, 800.0), Room { right: true, below: true });
        assert_eq!(two.room(1, 1100.0, 800.0), Room { right: false, below: true }, "a third column would be tabs");
        assert_eq!(two.room(1, 1100.0, 200.0), Room { right: false, below: false }, "too low for two");
        assert_eq!(one.room(99, 1440.0, 800.0), Room::default(), "no such pane");
    }

    #[test]
    fn a_drop_as_tabs_is_a_new_tab_or_this_one_and_on_a_phone_only_this_one() {
        let [(_, one), (_, two), _, (_, three), (_, grid)] = shapes();
        let caps = |l: &Layout| l.room(1, 900.0, 800.0);
        assert_eq!(drop_zone_drawn(&two, Drawing::Tabs, 1, 0.9, 0.9, caps(&two)), Some(DropZone::Right));
        assert_eq!(drop_zone_drawn(&two, Drawing::Tabs, 1, 0.5, 0.9, caps(&two)), Some(DropZone::Here), "no bottom edge as tabs");
        assert_eq!(drop_zone_drawn(&three, Drawing::Tabs, 1, 0.9, 0.5, caps(&three)), Some(DropZone::Right), "below it, then");
        assert_eq!(drop_zone_drawn(&grid, Drawing::Tabs, 1, 0.9, 0.5, caps(&grid)), Some(DropZone::Here), "at nine, no new tab");
        assert_eq!(drop_zone_drawn(&one, Drawing::Stops, 1, 0.9, 0.9, caps(&one)), Some(DropZone::Here));
        assert_eq!(drop_zone_drawn(&two, Drawing::Stops, 1, 0.99, 0.99, caps(&two)), Some(DropZone::Here));
        assert_eq!(drop_zone_drawn(&two, Drawing::Tabs, 99, 0.5, 0.5, caps(&two)), None);
        assert_eq!(
            drop_zone_drawn(&two, Drawing::Columns, 1, 0.9, 0.1, Room { right: true, below: true }),
            two.drop_zone(1, 0.9, 0.1, Room { right: true, below: true })
        );
    }

    #[test]
    fn the_tab_keys_go_round_and_to_either_end() {
        let order = [4, 2, 7];
        assert_eq!(tab_key(&order, 4, "ArrowRight"), Some(2));
        assert_eq!(tab_key(&order, 7, "ArrowRight"), Some(4), "round from the last");
        assert_eq!(tab_key(&order, 4, "ArrowLeft"), Some(7), "round from the first");
        assert_eq!(tab_key(&order, 2, "ArrowUp"), Some(4));
        assert_eq!(tab_key(&order, 2, "ArrowDown"), Some(7));
        assert_eq!(tab_key(&order, 2, "Home"), Some(4));
        assert_eq!(tab_key(&order, 2, "End"), Some(7));
        assert_eq!(tab_key(&order, 2, "Enter"), None);
        assert_eq!(tab_key(&order, 9, "ArrowRight"), None);
        assert_eq!(tab_key(&[5], 5, "ArrowRight"), Some(5));
    }

    #[test]
    fn a_split_as_tabs_is_the_tab_after_it() {
        // §6.2: a split from a tab adds a tab after it, whichever way it is recorded.
        let mut l = Layout::single(node("a"));
        l.split_right(1);
        let mut right = l.clone();
        let new = right.split_right(1).unwrap();
        let order: Vec<PaneId> = right.panes().map(|p| p.id).collect();
        assert_eq!(order, vec![1, new, 2]);
        let mut below = l.clone();
        let new = below.split_down(1).unwrap();
        let order: Vec<PaneId> = below.panes().map(|p| p.id).collect();
        assert_eq!(order, vec![1, new, 2]);
    }

    // ── Stacking (P10d, §4.2) ─────────────────────────────────────────────────

    /// A 3×3 grid, its panes 1–9 in reading order, each showing `n1`…`n9`.
    fn grid() -> Layout {
        let mut l = Layout::single(View::Empty);
        let b = l.split_right(1).unwrap();
        let c = l.split_right(b).unwrap();
        for top in [1, b, c] {
            let mid = l.split_down(top).unwrap();
            l.split_down(mid).unwrap();
        }
        let ids: Vec<PaneId> = l.panes().map(|p| p.id).collect();
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(l.open(node(&format!("n{}", i + 1)), Placement::Here(*id)), Opened::Placed(*id));
        }
        l.equal_columns();
        for c in 0..3 {
            l.equal_rows(c);
        }
        check(&l);
        l
    }

    fn heights(l: &Layout, col: usize) -> Vec<f32> {
        l.columns[col].panes.iter().map(|p| p.height).collect()
    }

    #[test]
    fn a_column_holds_three_panes_and_each_split_halves_the_one_split() {
        let mut l = Layout::single(node("a"));
        let b = l.split_down(1).unwrap();
        assert_eq!(heights(&l, 0), vec![0.5, 0.5]);
        assert_eq!(l.focus, b, "the new pane is focused");
        assert_eq!(l.pane(b).unwrap().view, View::Empty);
        let c = l.split_down(1).unwrap();
        assert_eq!(heights(&l, 0), vec![0.25, 0.25, 0.5]);
        assert_eq!(l.panes().map(|p| p.id).collect::<Vec<_>>(), vec![1, c, b], "inserted below the one split");
        assert_eq!(l.split_down(b), None, "a fourth pane in a column is refused");
        // The other columns have their own three.
        let r = l.split_right(b).unwrap();
        assert!(l.split_down(r).is_some() && l.split_down(r).is_some());
        assert_eq!(l.split_down(r), None);
        assert_eq!(l.pane_count(), 6);
        check(&l);
        let full = grid();
        assert_eq!(full.pane_count(), 9);
        assert!(full.panes().all(|p| { let mut g = full.clone(); g.split_down(p.id).is_none() && g.split_right(p.id).is_none() }));
    }

    #[test]
    fn closing_within_a_column_gives_the_height_above_or_below_for_the_top() {
        let mut l = grid();
        let col = |l: &Layout| l.columns[0].panes.iter().map(|p| p.id).collect::<Vec<_>>();
        let [top, mid, low] = col(&l)[..] else { panic!() };
        l.resize_row(0, 0, 0.5, 0.1);
        let before = heights(&l, 0);
        // The middle one: its height goes up.
        l.focus_pane(mid);
        assert!(l.close(mid));
        assert_eq!(col(&l), vec![top, low]);
        assert!((l.pane(top).unwrap().height - (before[0] + before[1])).abs() < 1e-6);
        assert_eq!(l.focus, top, "the pane that took the space takes the focus");
        // The top one: down.
        assert!(l.close(top));
        assert_eq!(col(&l), vec![low]);
        assert!((l.pane(low).unwrap().height - 1.0).abs() < 1e-6);
        assert_eq!(l.columns.len(), 3, "the column stays while it holds a pane");
        check(&l);
        // The last of a column: the column goes, its width to the left.
        let w = (l.columns[0].width, l.columns[1].width);
        assert!(l.close(low));
        assert_eq!(l.columns.len(), 2);
        assert!((l.columns[0].width - (w.0 + w.1)).abs() < 1e-6);
        check(&l);
    }

    #[test]
    fn rows_are_whole_pixels_that_fill_the_column_above_the_minimum() {
        let mut l = Layout::single(node("a"));
        let b = l.split_down(1).unwrap();
        l.split_down(b);
        // Halving twice: a quarter of 780 is 195; of 400, 100, too low.
        assert_eq!(row_px(780.0, &l.columns[0]), vec![390.0, 195.0, 195.0]);
        assert_eq!(row_px(400.0, &l.columns[0]), vec![160.0, 120.0, 120.0]);
        // Too low for three at the minimum: the same for each, whatever the shares.
        assert_eq!(row_px(300.0, &l.columns[0]), vec![100.0, 100.0, 100.0]);
        assert_eq!(row_px(359.0, &l.columns[0]), vec![120.0, 120.0, 119.0]);
        for h in [0.0, 1.0, 359.5, 900.0, 1079.9] {
            let px = row_px(h, &l.columns[0]);
            assert_eq!(px.iter().sum::<f32>(), h.floor(), "{px:?}");
            assert!(px.iter().all(|r| r.fract() == 0.0 && *r >= 0.0));
        }
        l.take_heights(0, &[160.0, 120.0, 120.0]);
        assert_eq!(row_px(400.0, &l.columns[0]), vec![160.0, 120.0, 120.0], "taken back as drawn: no jump");
        l.equal_rows(0);
        assert_eq!(row_px(900.0, &l.columns[0]), vec![300.0, 300.0, 300.0]);
        check(&l);
    }

    #[test]
    fn every_pane_has_a_definite_place_and_the_places_tile_the_stage() {
        let l = grid();
        let rects = pane_rects(1920.0, 1000.0, &l);
        assert_eq!(rects.len(), 9);
        assert_eq!(rects.iter().map(|r| r.id).collect::<Vec<_>>(), l.panes().map(|p| p.id).collect::<Vec<_>>());
        let area: f32 = rects.iter().map(|r| r.width * r.height).sum();
        assert_eq!(area, 1920.0 * 1000.0, "no gap, no overlap");
        for r in &rects {
            assert!([r.left, r.top, r.width, r.height].iter().all(|v| v.fract() == 0.0));
            assert_eq!(r.left, column_px(1920.0, &l)[..r.col].iter().sum::<f32>());
        }
        assert_eq!((rects[4].col, rects[4].row), (1, 1));
        assert_eq!((rects[4].top, rects[4].height), (333.0, 333.0));
        assert_eq!(rects[2].top + rects[2].height, 1000.0);
    }

    #[test]
    fn there_is_room_below_only_for_a_pane_tall_enough_for_two() {
        let mut l = Layout::single(node("a"));
        assert!(l.room_for_row(1, 240.0));
        assert!(!l.room_for_row(1, 239.0));
        let b = l.split_down(1).unwrap();
        assert!(l.room_for_row(1, 600.0) && !l.room_for_row(1, 400.0));
        l.split_down(b);
        assert!(!l.room_for_row(1, 4000.0), "three is the most");
        assert!(!l.room_for_row(99, 4000.0));
    }

    #[test]
    fn a_shift_click_goes_right_then_below_and_an_alt_click_below_then_right() {
        let all = |_: PaneId| true;
        let both = Room { right: true, below: true };
        let mut l = Layout::single(node("a"));
        assert_eq!(l.beside(1, Ask::Right, both, &[], all), Some(Placement::Right(1)));
        assert_eq!(l.beside(1, Ask::Below, both, &[], all), Some(Placement::Below(1)));
        assert_eq!(l.beside(1, Ask::Link, both, &[], all), Some(Placement::Right(1)));
        let below_only = Room { right: false, below: true };
        assert_eq!(l.beside(1, Ask::Right, below_only, &[], all), Some(Placement::Below(1)));
        assert_eq!(l.beside(1, Ask::Link, below_only, &[], all), Some(Placement::Below(1)), "a link: right, else below");
        assert_eq!(l.beside(1, Ask::Below, cols(true), &[], all), Some(Placement::Right(1)), "no room below: right");
        // An empty pane is taken first, by an Alt-click too.
        let e = l.split_right(1).unwrap();
        assert_eq!(l.beside(1, Ask::Below, both, &[], all), Some(Placement::Here(e)));
        assert_eq!(l.open(node("b"), Placement::Here(e)), Opened::Placed(e));
        // A full column has no room below, whatever the page says.
        let m = l.split_down(1).unwrap();
        let n = l.split_down(m).unwrap();
        for id in [m, n] {
            l.open(node(&format!("x{id}")), Placement::Here(id));
        }
        assert_eq!(l.beside(1, Ask::Below, Room { right: false, below: true }, &[1, m, n, e], all), Some(Placement::Here(e)));
        // Nine: the one the author was in longest ago.
        let g = grid();
        let ids: Vec<PaneId> = g.panes().map(|p| p.id).collect();
        for ask in [Ask::Link, Ask::Right, Ask::Below] {
            assert_eq!(g.beside(ids[0], ask, both, &ids, all), Some(Placement::Here(ids[8])));
        }
    }

    #[test]
    fn the_focus_moves_up_and_down_a_column_and_across_to_the_pane_level_with_it() {
        let mut l = grid();
        let ids: Vec<PaneId> = l.panes().map(|p| p.id).collect();
        l.focus_pane(ids[0]);
        assert!(!l.focus_move(Dir::Up, 900.0));
        assert!(l.focus_move(Dir::Down, 900.0));
        assert_eq!(l.focus, ids[1]);
        assert!(l.focus_move(Dir::Down, 900.0));
        assert!(!l.focus_move(Dir::Down, 900.0));
        assert!(l.focus_move(Dir::Right, 900.0));
        assert_eq!(l.focus, ids[5], "the bottom of the middle column");
        // Level with the middle of the pane, not its index: the right column is one pane.
        l.close(ids[6]);
        l.close(ids[7]);
        assert!(l.focus_move(Dir::Right, 900.0));
        assert_eq!(l.focus, ids[8]);
        assert!(l.focus_move(Dir::Left, 900.0));
        assert_eq!(l.focus, ids[4], "the middle one is level with the middle of the whole column");
        // Reading order, for one pane at a time.
        l.focus_pane(ids[0]);
        assert!(!l.focus_step(false));
        assert!(l.focus_step(true));
        assert_eq!(l.focus, ids[1]);
        let last = l.panes().last().unwrap().id;
        l.focus_pane(last);
        assert!(!l.focus_step(true));
    }

    #[test]
    fn a_column_too_low_for_its_panes_draws_each_the_same_and_none_at_nothing() {
        // A repaired column ([0, 0, 1]), or rows dragged to the minimum, in a low window.
        let mut l = grid();
        for (r, h) in [0.0, 0.0, 1.0].into_iter().enumerate() {
            l.columns[1].panes[r].height = h;
        }
        l.focus_pane(l.columns[1].panes[0].id);
        for height in [359.0, 300.0, 200.0, 3.0] {
            let rows = row_px(height, &l.columns[1]);
            assert_eq!(rows.iter().sum::<f32>(), height, "{rows:?}");
            assert!(rows.iter().all(|h| *h >= (height / 3.0).floor()), "{height}: {rows:?}");
            let rects = pane_rects(1920.0, height, &l);
            let focused = rects.iter().find(|r| r.id == l.focus).unwrap();
            assert!(focused.height > 0.0, "the focused pane is seen at {height}px: {rects:?}");
            assert!(rects.iter().all(|r| r.height > 0.0), "{rects:?}");
        }
        assert_eq!(row_px(300.0, &l.columns[1]), vec![100.0, 100.0, 100.0]);
        // Tall enough again: the minimum, and the rest to the one with the share.
        assert_eq!(row_px(360.0, &l.columns[1]), vec![120.0, 120.0, 120.0]);
        assert_eq!(row_px(900.0, &l.columns[1]), vec![120.0, 120.0, 660.0]);
    }

    #[test]
    fn across_columns_the_focus_goes_level_with_the_pane_as_drawn_and_on_a_line_to_the_upper() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        l.split_down(1).unwrap();
        let d = l.split_down(b).unwrap();
        let e = l.split_down(d).unwrap();
        // Right: two shares of a tenth are drawn at the minimum, 120px each.
        for (r, h) in [0.1, 0.1, 0.8].into_iter().enumerate() {
            l.columns[1].panes[r].height = h;
        }
        check(&l);
        // The middle of the top left pane is 225px down: in the second right pane as drawn
        // (120..240), though by the shares (90..180) it would be the third.
        l.focus_pane(1);
        assert!(l.focus_move(Dir::Right, 900.0));
        assert_eq!(l.focus, d);
        l.focus_pane(1);
        assert!(l.focus_move(Dir::Right, 0.0));
        assert_eq!(l.focus, e, "no height known: by the shares");
        // A middle on the line between two: the upper one.
        let mut t = Layout::single(node("a"));
        let r = t.split_right(1).unwrap();
        let below = t.split_down(r).unwrap();
        t.focus_pane(1);
        assert!(t.focus_move(Dir::Right, 900.0));
        assert_eq!(t.focus, r, "450px is the line between 0..450 and 450..900");
        t.focus_pane(below);
        assert!(t.focus_move(Dir::Left, 900.0));
        assert_eq!(t.focus, 1);
    }

    #[test]
    fn repair_keeps_the_rows_and_a_column_layout_stored_before_them_reads_as_it_was() {
        // As P10c stored it: one pane a column, each `h` 1.
        let p10c = r#"{"v":1,"focus":2,"source":1,"next":3,"columns":[{"w":0.5,"panes":[{"id":1,"h":1,"view":{"node":"a"}}]},{"w":0.5,"panes":[{"id":2,"h":1,"view":"timeline"}]}]}"#;
        let Stored::Layout(mut l) = Layout::from_json(p10c) else { panic!("readable") };
        assert!(l.repair(|_| None).is_empty());
        check(&l);
        assert_eq!(l.pane_count(), 2);
        assert_eq!((l.focus, l.source), (2, Some(1)));
        // Rows: kept in order through a write and a read; over three dropped from the end;
        // heights that do not sum, or are no number, shared again.
        let mut g = grid();
        g.resize_row(1, 0, 0.6, 0.1);
        let Stored::Layout(back) = Layout::from_json(&g.to_json()) else { panic!() };
        assert_eq!(back, g);
        let mut v: Value = serde_json::from_str(&g.to_json()).unwrap();
        v["columns"][0]["panes"].as_array_mut().unwrap().push(json!({"id": 40, "h": 0.5, "view": {"node": "z"}}));
        v["columns"][1]["panes"][0]["h"] = json!(-3);
        v["columns"][1]["panes"][1]["h"] = json!("tall");
        v["columns"][2]["panes"][0]["h"] = json!(5);
        let Stored::Layout(mut r) = Layout::from_json(&v.to_string()) else { panic!() };
        r.repair(|_| None);
        check(&r);
        assert_eq!(r.columns[0].panes.len(), 3);
        assert_eq!(r.columns[0].panes[0].view, node("n1"));
        assert!(r.pane(40).is_none(), "the fourth of a column is dropped");
        assert_eq!(heights(&r, 1)[..2], [0.0, 0.0], "no height: none");
        assert!((heights(&r, 1)[2] - 1.0).abs() < 1e-6);
        // Drawn, a pane with no share is still the minimum high.
        assert_eq!(row_px(900.0, &r.columns[1]), vec![120.0, 120.0, 660.0]);
    }

    // ── §8.3's property test: no operation sequence ever places a view twice ──────

    /// A small seeded generator (xorshift64*): the sequences are reproducible from the
    /// seed printed on failure, with no dependency.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    fn any_view(r: &mut Rng) -> View {
        let ms = |r: &mut Rng| match r.below(3) {
            0 => None,
            1 => Some("ms-a".to_string()),
            _ => Some("ms-b".to_string()),
        };
        match r.below(11) {
            0..=3 => View::Node(format!("n{}", r.below(6))),
            4 => View::Manuscript(ms(r)),
            5 => View::Timeline,
            6 => View::Calendar,
            7 => View::History(ms(r)),
            8 => View::Typography(ms(r)),
            9 => View::Connections,
            _ => View::Empty,
        }
    }

    fn any_pane(l: &Layout, r: &mut Rng) -> PaneId {
        let ids: Vec<PaneId> = l.panes().map(|p| p.id).collect();
        // Now and then a pane that does not exist (a closed one's id).
        if r.below(12) == 0 { l.next + 3 } else { ids[r.below(ids.len())] }
    }

    #[test]
    fn no_operation_sequence_ever_places_a_view_twice() {
        let cases: u64 = std::env::var("PROPTEST_CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(400);
        for seed in 1..=cases {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut l = Layout::single(any_view(&mut r));
            for step in 0..60 {
                let before = l.clone();
                match r.below(12) {
                    0..=3 => {
                        let view = any_view(&mut r);
                        let p = any_pane(&l, &mut r);
                        let how = match r.below(4) {
                            0 => Placement::Here(p),
                            1 => Placement::Right(p),
                            2 => Placement::Below(p),
                            _ => {
                                let recent: Vec<PaneId> = (0..3).map(|_| any_pane(&l, &mut r)).collect();
                                l.beside(p, [Ask::Link, Ask::Right, Ask::Below][r.below(3)], Room { right: r.below(2) == 0, below: r.below(2) == 0 }, &recent, |_| true).unwrap_or(Placement::Here(p))
                            }
                        };
                        let shown = before.find(&view);
                        let got = l.open(view.clone(), how);
                        if let Some(s) = shown {
                            assert_eq!(got, Opened::Focused(s), "seed {seed} step {step}");
                            let mut same = l.clone();
                            same.focus = before.focus;
                            assert_eq!(same, before, "seed {seed} step {step}: only the focus moved");
                        }
                        if let Opened::Placed(p) = got {
                            assert_eq!(l.pane(p).unwrap().view, view);
                        }
                    }
                    4 => {
                        let p = any_pane(&l, &mut r);
                        l.split_right(p);
                    }
                    5 => {
                        let p = any_pane(&l, &mut r);
                        l.split_down(p);
                    }
                    6 => {
                        let p = any_pane(&l, &mut r);
                        l.close(p);
                    }
                    7 => {
                        let p = any_pane(&l, &mut r);
                        let field = [None, Some(Follow::Pov), Some(Follow::Setting), Some(Follow::When)][r.below(4)];
                        l.set_follow(p, field);
                        let target = any_view(&mut r);
                        if !target.is_empty() {
                            l.retarget_follow(p, target);
                        }
                    }
                    8 => {
                        let shape = PRESETS[r.below(PRESETS.len())];
                        let fills: Vec<Fill> = (0..4)
                            .map(|_| Fill { view: any_view(&mut r), follow: [None, Some(Follow::Pov), Some(Follow::When)][r.below(3)] })
                            .collect();
                        let stuck = r.below(4) as PaneId;
                        let before = l.clone();
                        match l.apply_preset(shape, &fills, |id| id % 4 == stuck) {
                            Some(closed) => {
                                assert_eq!(l.pane_count(), shape.iter().sum::<usize>(), "seed {seed} step {step}");
                                assert_eq!(l.focus, before.focus, "seed {seed} step {step}: the focused pane is kept");
                                for p in before.panes() {
                                    assert_eq!(closed.contains(&p.id), l.pane(p.id).is_none(), "seed {seed} step {step}");
                                    if l.pane(p.id).is_some() {
                                        assert_eq!(l.pane(p.id).unwrap().view, p.view, "seed {seed} step {step}: kept as it was");
                                    } else {
                                        assert!(p.id == before.focus || p.id % 4 != stuck, "seed {seed} step {step}: a stuck pane closed");
                                    }
                                }
                                // The kept ones in the order they were.
                                let kept: Vec<PaneId> = before.panes().map(|p| p.id).filter(|id| l.pane(*id).is_some()).collect();
                                let now: Vec<PaneId> = l.panes().map(|p| p.id).filter(|id| before.pane(*id).is_some()).collect();
                                assert_eq!(kept, now, "seed {seed} step {step}: reading order");
                            }
                            None => assert_eq!(l, before, "seed {seed} step {step}"),
                        }
                    }
                    9 => {
                        let dir = [Dir::Left, Dir::Right, Dir::Up, Dir::Down][r.below(4)];
                        l.focus_move(dir, 900.0);
                        let c = r.below(3);
                        l.resize_column(c, r.below(100) as f32 / 100.0, 0.1);
                        l.resize_row(c, r.below(3), r.below(100) as f32 / 100.0, 0.1);
                    }
                    10 => {
                        let stack: Vec<View> = (0..3).map(|_| any_view(&mut r)).collect();
                        if let Some(i) = l.back_target(&stack) {
                            assert!(l.find(&stack[i]).is_none());
                            let p = l.focus;
                            l.open(stack[i].clone(), Placement::Here(p));
                        }
                    }
                    _ => {
                        // A stored value, hand-mangled: two panes given one view, and
                        // read back through repair.
                        let mut v: Value = serde_json::from_str(&l.to_json()).unwrap();
                        let dup = view_json(&any_view(&mut r));
                        for col in v["columns"].as_array_mut().unwrap() {
                            for p in col["panes"].as_array_mut().unwrap() {
                                if r.below(2) == 0 {
                                    p["view"] = dup.clone();
                                }
                            }
                        }
                        let Stored::Layout(mut read) = Layout::from_json(&v.to_string()) else {
                            panic!("seed {seed}: its own value is readable")
                        };
                        read.repair(|_| None);
                        l = read;
                    }
                }
                check(&l);
            }
        }
    }
}
