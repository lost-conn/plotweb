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
//! The page draws columns of one pane each (P10c, split panes switched on); stacking and
//! the presets are here, with the rule's proof, before either is reachable (P10d, P10e).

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

/// How the layout is drawn at a width (§6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawing {
    Columns,
    Tabs,
    Stops,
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

    /// Where something opened beside `from` goes (§3.2). `link`: a link, a chip or a tool
    /// asked for it, which the follow pane is for first (and which never lands on `from`);
    /// else it was a Shift-click, which an empty `from` can take itself.
    ///
    /// The follow pane (for a link), else a pane that shows nothing, else a new column to
    /// the right if there is room for one (`may_split`: the page knows its width,
    /// [`Layout::room_for_column`]), else the other pane the author was in longest ago
    /// (`recent`, the latest first; one never focused counts as longest), else `from`
    /// itself, the only pane. A pane `usable` says no to is never given: it holds text that
    /// cannot be written out. Stacking joins in P10d.
    ///
    /// Only where: nothing changes. `None` if there is nowhere (or `from` is no pane).
    pub fn beside(
        &self,
        from: PaneId,
        link: bool,
        may_split: bool,
        recent: &[PaneId],
        usable: impl Fn(PaneId) -> bool,
    ) -> Option<Placement> {
        self.pane(from)?;
        // `usable` writes a pane's text out: asked only of one about to be taken.
        let others = || self.panes().filter(|p| p.id != from);
        if link && let Some(f) = others().find(|p| p.follow.is_some() && usable(p.id)) {
            return Some(Placement::Here(f.id));
        }
        if let Some(empty) = self.panes().find(|p| p.view.is_empty() && !(link && p.id == from)) {
            return Some(Placement::Here(empty.id));
        }
        if may_split && self.columns.len() < MAX_COLUMNS {
            return Some(Placement::Right(from));
        }
        let since = |id: PaneId| recent.iter().position(|&r| r == id).unwrap_or(usize::MAX);
        // The last one wins a tie: the one furthest right.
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
        n <= MAX_COLUMNS && drawing_of(width, n) == Drawing::Columns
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

    /// Move the focus to the neighbouring pane in `dir`, if there is one.
    pub fn focus_move(&mut self, dir: Dir) -> bool {
        let Some((c, r)) = self.place_of(self.focus) else { return false };
        let to = match dir {
            Dir::Up if r > 0 => Some((c, r - 1)),
            Dir::Down if r + 1 < self.columns[c].panes.len() => Some((c, r + 1)),
            Dir::Left if c > 0 => Some((c - 1, r)),
            Dir::Right if c + 1 < self.columns.len() => Some((c + 1, r)),
            _ => None,
        };
        let Some((c, r)) = to else { return false };
        let col = &self.columns[c];
        self.focus = col.panes[r.min(col.panes.len() - 1)].id;
        true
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

    /// Apply preset `shape` (§5.4): keep every pane it can, in reading order; fill new
    /// places from `fills`, skipping anything a kept pane (or an earlier fill) shows, else
    /// `Empty`; close the rest. Returns the ids of the panes closed (the page flushed each
    /// one first). The focused pane is kept first, so it is never closed.
    pub fn apply_preset(&mut self, shape: &[usize], fills: &[View]) -> Vec<PaneId> {
        if shape.is_empty()
            || shape.len() > MAX_COLUMNS
            || shape.iter().any(|&n| n == 0 || n > MAX_PER_COLUMN)
        {
            return Vec::new();
        }
        let mut order: Vec<Pane> = self.columns.iter().flat_map(|c| c.panes.iter().cloned()).collect();
        // The focused pane takes the first place.
        if let Some(at) = order.iter().position(|p| p.id == self.focus) {
            let focused = order.remove(at);
            order.insert(0, focused);
        }
        let places: usize = shape.iter().sum();
        let closed: Vec<PaneId> = order.iter().skip(places).map(|p| p.id).collect();
        order.truncate(places);
        let mut fill = fills.iter();
        while order.len() < places {
            let view = loop {
                match fill.next() {
                    Some(v) if !v.is_empty() && order.iter().any(|p| &p.view == v) => continue,
                    Some(v) => break v.clone(),
                    None => break View::Empty,
                }
            };
            // `mint` counts the panes still in `columns`, closed ones included: no id
            // is given twice.
            let id = self.mint();
            order.push(Pane::new(id, 1.0, view));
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
        closed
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

/// How `layout` is drawn in a window `width` pixels wide (§4.1, §6.1): stops on a phone,
/// columns at 1000px and wider when every column gets at least [`PANE_MIN_PX`] (beside the
/// binder, or beside the tools rail when the binder is a sheet), tabs otherwise.
pub fn drawing(width: f32, layout: &Layout) -> Drawing {
    drawing_of(width, layout.columns.len())
}

/// [`drawing`], of a layout with `columns` columns.
fn drawing_of(width: f32, columns: usize) -> Drawing {
    if width <= PHONE_MAX_PX {
        return Drawing::Stops;
    }
    let n = columns.max(1) as f32;
    if width < TABS_BELOW_PX {
        return if n <= 1.0 { Drawing::Columns } else { Drawing::Tabs };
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
    let n = layout.columns.len();
    let whole = stage.max(0.0).floor();
    let mut px: Vec<f32> = layout.columns.iter().map(|c| whole * c.width).collect();
    if whole >= n as f32 * PANE_MIN_PX {
        let mut held = vec![false; n];
        // Each pass holds at least one more at the minimum, so `n` passes settle it.
        for _ in 0..n {
            for i in 0..n {
                held[i] |= px[i] < PANE_MIN_PX;
            }
            let room = whole - PANE_MIN_PX * held.iter().filter(|h| **h).count() as f32;
            let shares: f32 = (0..n).filter(|&i| !held[i]).map(|i| layout.columns[i].width).sum();
            for i in 0..n {
                px[i] = if held[i] { PANE_MIN_PX } else { room * layout.columns[i].width / shares };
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

/// Whether the binder is a sheet rather than the sidebar (§6.4): on a phone; with three
/// columns drawn; or when the columns drawn do not fit beside it.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn node(s: &str) -> View {
        View::Node(s.into())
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
        assert_eq!(l.beside(1, true, true, &[], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(1, false, true, &[], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(f, true, true, &[], all), Some(Placement::Right(f)), "a link never lands on its own pane");
        assert_eq!(l.beside(f, false, true, &[], all), Some(Placement::Here(f)), "a Shift-click from it does");
        l.set_follow(f, Some(Follow::Pov));
        assert_eq!(l.beside(1, true, true, &[], all), Some(Placement::Here(f)));
        assert_eq!(l.open(node("b"), Placement::Here(f)), Opened::Placed(f));
        assert_eq!(l.pane(f).unwrap().follow, None, "opening into a follow pane pins it");
        // No follow pane: a split right, while there is room.
        assert_eq!(l.beside(1, true, true, &[], all), Some(Placement::Right(1)));
        // No room: the other pane the author was in longest ago.
        assert_eq!(l.beside(1, true, false, &[1, f], all), Some(Placement::Here(f)));
        let third = l.split_right(f).unwrap();
        assert_eq!(l.open(node("c"), Placement::Here(third)), Opened::Placed(third));
        assert_eq!(l.beside(1, true, true, &[1, f, third], all), Some(Placement::Here(third)), "three columns: none more");
        assert_eq!(l.beside(1, true, true, &[third, 1, f], all), Some(Placement::Here(f)));
        assert_eq!(l.beside(1, true, true, &[1, f], all), Some(Placement::Here(third)), "never focused: longest");
        // Never one holding text that cannot be written out, a follow pane neither.
        assert_eq!(l.beside(1, true, true, &[third, 1, f], |p| p != f), Some(Placement::Here(third)));
        l.set_follow(f, Some(Follow::Pov));
        assert_eq!(l.beside(1, true, true, &[f, third, 1], |p| p != f), Some(Placement::Here(third)));
        assert_eq!(l.beside(1, true, true, &[], |_| false), None, "nowhere");
        assert_eq!(l.beside(99, true, true, &[], all), None);
        // A Shift-click is for a pane of its own: the follow pane is one like any other.
        l.set_follow(f, None);
        l.set_follow(third, Some(Follow::Pov));
        assert_eq!(l.beside(1, true, true, &[third, 1, f], all), Some(Placement::Here(third)));
        assert_eq!(l.beside(1, false, true, &[third, 1, f], all), Some(Placement::Here(f)));
        l.set_follow(third, None);
        l.set_follow(f, Some(Follow::Pov));
        // From the follow pane itself: not in it.
        assert_eq!(l.beside(f, true, true, &[f, 1, third], all), Some(Placement::Here(third)));
        // The only pane, and no room: where the author is.
        let one = Layout::single(node("a"));
        assert_eq!(one.beside(1, true, false, &[1], all), Some(Placement::Here(1)));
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
        let mut l = Layout::single(node("scene"));
        let closed = l.apply_preset(&[1, 2], &[node("scene"), View::Timeline, View::Timeline]);
        assert!(closed.is_empty());
        assert_eq!(views(&l), vec![node("scene"), View::Timeline, View::Empty]);
        check(&l);
        let focus = l.focus;
        let closed = l.apply_preset(&[1], &[]);
        assert_eq!(closed.len(), 2);
        assert_eq!(l.focus, focus, "the focused pane is kept");
        check(&l);
    }

    #[test]
    fn focus_moves_between_neighbours() {
        let mut l = Layout::single(node("a"));
        let b = l.split_right(1).unwrap();
        let c = l.split_down(b).unwrap();
        assert_eq!(l.focus, c);
        assert!(l.focus_move(Dir::Up));
        assert_eq!(l.focus, b);
        assert!(l.focus_move(Dir::Left));
        assert_eq!(l.focus, 1);
        assert!(!l.focus_move(Dir::Left));
        assert!(l.focus_move(Dir::Right));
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
        match r.below(10) {
            0..=3 => View::Node(format!("n{}", r.below(6))),
            4 => View::Manuscript(ms(r)),
            5 => View::Timeline,
            6 => View::Calendar,
            7 => View::History(ms(r)),
            8 => View::Typography(ms(r)),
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
                                l.beside(p, r.below(2) == 0, r.below(2) == 0, &recent, |_| true).unwrap_or(Placement::Here(p))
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
                        let fills: Vec<View> = (0..4).map(|_| any_view(&mut r)).collect();
                        l.apply_preset(shape, &fills);
                    }
                    9 => {
                        let dir = [Dir::Left, Dir::Right, Dir::Up, Dir::Down][r.below(4)];
                        l.focus_move(dir);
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
