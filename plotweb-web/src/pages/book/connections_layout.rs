//! Where the Connections view puts things (`design/08-graph-mockup.html`): one note with
//! what it is joined to on both sides of it, and the whole project as a map. Pure: the
//! rules about who is joined to whom are [`super::connections`]'s, the drawing is
//! [`super::panes::connections`]'s.
//!
//! **One note.** Rows have fixed heights, so a line's end is worked out here and nothing is
//! ever measured but the width of the pane ([`Form`]). Two forms are drawn as a fan, one is
//! a list.
//!
//! **The map** places the notes one at a time, oldest first, each on the free cell nearest
//! to the notes it is joined to that are already there ([`places`]). A note is placed by
//! what is older than it and by nothing else, so the same project always gives the same
//! picture and one more note never moves another. Nothing is stored. What a filter hides
//! keeps its place.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::connections::{Group, Kind, Stroke, Web, UNFOLDS};
use super::timeline_rows::text_w;

/// How the page is drawn, by the width of the pane and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Form {
    /// The middle note with names on both sides.
    #[default]
    Wide,
    /// The middle note at the left, every name to its right.
    Side,
    /// Names one under the other, no lines.
    List,
}

pub const WIDE_FROM: f32 = 900.0;
pub const SIDE_FROM: f32 = 560.0;

pub fn form(width: f32) -> Form {
    match width {
        w if w >= WIDE_FROM => Form::Wide,
        w if w >= SIDE_FROM => Form::Side,
        _ => Form::List,
    }
}

/// What the page keeps free at its sides, a scroll bar's room included.
pub const MARGINS: f32 = 48.0;

const HEAD_H: f32 = 34.0;
const ROW_H: f32 = 30.0;
const CHILD_H: f32 = 26.0;
/// The middle card's top, and where on it the lines start.
pub const CARD_TOP: f32 = 112.0;
const LINES_AT: f32 = CARD_TOP + 40.0;

/// One row of a column.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Heading { kind: Kind, total: usize },
    /// A name joined to the middle one: its place in the groups given.
    Name { group: usize, entry: usize },
    /// One of what an unfolded name is joined to.
    Under { of: usize, dot: usize },
    /// The rest of those.
    Deeper { of: usize, n: usize },
    More { kind: Kind, n: usize },
    Fewer { kind: Kind },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What it is, not where: a row that moves stays the same element.
    pub key: String,
    pub item: Item,
    pub y: f32,
    pub h: f32,
}

impl Row {
    fn stops(&self) -> bool {
        !matches!(self.item, Item::Heading { .. })
    }
}

/// The line to one name.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub dot: usize,
    pub stroke: Stroke,
    pub away: bool,
    pub d: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fan {
    pub form: Form,
    pub width: f32,
    pub height: f32,
    /// The middle card's left edge and width.
    pub card: (f32, f32),
    /// The columns' left edges and widths (`left` is empty but in the wide form).
    pub left_at: (f32, f32),
    pub right_at: (f32, f32),
    pub left: Vec<Row>,
    pub right: Vec<Row>,
    pub edges: Vec<Edge>,
}

fn column<'a>(web: &Web, groups: &[Group], which: impl Iterator<Item = &'a Kind>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut y = 0.0;
    let mut add = |key: String, item: Item, h: f32| {
        out.push(Row { key, item, y, h });
        y += h;
    };
    for kind in which {
        let Some((g, group)) = groups.iter().enumerate().find(|(_, g)| g.kind == *kind) else { continue };
        add(format!("h:{}", kind.css()), Item::Heading { kind: *kind, total: group.total }, HEAD_H);
        for (e, entry) in group.entries.iter().enumerate() {
            let name = &web.dot(entry.dot).key;
            add(name.clone(), Item::Name { group: g, entry: e }, ROW_H);
            let Some(open) = &entry.open else { continue };
            for &dot in open {
                add(format!("{name}>{}", web.dot(dot).key), Item::Under { of: entry.dot, dot }, CHILD_H);
            }
            if entry.others > UNFOLDS {
                add(format!("{name}>>"), Item::Deeper { of: entry.dot, n: entry.others - UNFOLDS }, CHILD_H);
            }
        }
        if group.more > 0 {
            add(format!("m:{}", kind.css()), Item::More { kind: *kind, n: group.more }, ROW_H);
        } else if group.shortens {
            add(format!("m:{}", kind.css()), Item::Fewer { kind: *kind }, ROW_H);
        }
    }
    out
}

fn curve(x0: f32, x1: f32, y: f32) -> String {
    let m = (x0 + x1) / 2.0;
    format!("M{x0:.1} {LINES_AT:.1}C{m:.1} {LINES_AT:.1} {m:.1} {y:.1} {x1:.1} {y:.1}")
}

/// The picture round the middle note, in a pane `width` pixels wide.
pub fn fan(web: &Web, groups: &[Group], width: f32) -> Fan {
    let form = form(width);
    let w = (width - MARGINS).max(240.0).min(if form == Form::Wide { 1240.0 } else { f32::MAX }).floor();
    let mut out = Fan { form, width: w, ..Fan::default() };
    use Kind::*;
    match form {
        Form::Wide => {
            const CARD: f32 = 250.0;
            const GAP: f32 = 86.0;
            let side = ((w - CARD - 2.0 * GAP) / 2.14).floor();
            out.left_at = (0.0, side);
            out.card = (side + GAP, CARD);
            let right = side + 2.0 * GAP + CARD;
            out.right_at = (right, w - right);
            out.left = column(web, groups, [Entity, Nameless].iter());
            out.right = column(web, groups, [Event, Other].iter());
        }
        Form::Side => {
            const CARD: f32 = 200.0;
            const GAP: f32 = 70.0;
            out.card = (0.0, CARD);
            out.right_at = (CARD + GAP, w - CARD - GAP);
            out.right = column(web, groups, [Entity, Event, Other, Nameless].iter());
        }
        Form::List => {
            out.card = (0.0, w);
            out.right_at = (0.0, w);
            out.right = column(web, groups, [Entity, Event, Other, Nameless].iter());
        }
    }
    let end = |rows: &[Row]| rows.last().map_or(0.0, |r| r.y + r.h);
    out.height = end(&out.left).max(end(&out.right)).max(CARD_TOP + 90.0);
    if form != Form::List {
        let mut edges = |rows: &[Row], from: f32, to: f32| {
            for row in rows {
                let Item::Name { group, entry } = row.item else { continue };
                let e = &groups[group].entries[entry];
                let d = curve(from, to, row.y + row.h / 2.0);
                out.edges.push(Edge { dot: e.dot, stroke: e.stroke, away: e.away, d });
            }
        };
        let (left, right) = (out.left.clone(), out.right.clone());
        edges(&left, out.card.0, out.left_at.1 - 2.0);
        edges(&right, out.card.0 + out.card.1, out.right_at.0 + 2.0);
    }
    out
}

/// A key that moves the keyboard among the names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
    First,
    Last,
}

impl Fan {
    pub fn row(&self, key: &str) -> Option<&Row> {
        self.left.iter().chain(&self.right).find(|r| r.key == key)
    }

    /// The first row the keyboard can be on.
    pub fn first(&self) -> Option<&str> {
        self.left.iter().chain(&self.right).find(|r| r.stops()).map(|r| r.key.as_str())
    }

    /// Where the keyboard goes from `key`; `None` where there is nothing that way.
    pub fn step(&self, key: &str, step: Step) -> Option<&str> {
        let in_left = self.left.iter().any(|r| r.key == key);
        let (here, there) = if in_left { (&self.left, &self.right) } else { (&self.right, &self.left) };
        let stops: Vec<&Row> = here.iter().filter(|r| r.stops()).collect();
        let at = stops.iter().position(|r| r.key == key)?;
        let to = match step {
            Step::Up => at.checked_sub(1).map(|i| stops[i]),
            Step::Down => stops.get(at + 1).copied(),
            Step::First => stops.first().copied(),
            Step::Last => stops.last().copied(),
            Step::Left if in_left => None,
            Step::Right if !in_left => None,
            Step::Left | Step::Right => {
                let y = stops[at].y;
                there.iter().filter(|r| r.stops()).min_by(|a, b| (a.y - y).abs().total_cmp(&(b.y - y).abs()))
            }
        };
        to.filter(|r| r.key != key).map(|r| r.key.as_str())
    }
}

// ── The map ──────────────────────────────────────────────────────────────────

/// A cell of the map's grid.
pub type Cell = (i32, i32);

const CELL_W: f32 = 58.0;
const CELL_H: f32 = 42.0;

/// Where every note goes (a name with no note has no place), whatever the filter.
///
/// Each is placed by the notes older than it: by whether it shares scenes or events with
/// them, or only names them. How many scenes does not matter, so writing on changes little;
/// an event counts only for notes placed after it, or a new event would move the notes it
/// names.
pub fn places(web: &Web) -> Vec<Option<Cell>> {
    let mut order: Vec<usize> = (0..web.dots.len()).filter(|&i| web.dot(i).note.is_some()).collect();
    order.sort_by_key(|&i| (web.dot(i).age, web.dot(i).key.as_str()));
    let mut at: Vec<Option<Cell>> = vec![None; web.dots.len()];
    let mut used: HashSet<Cell> = HashSet::new();
    for (nth, &i) in order.iter().enumerate() {
        let mut pulls: Vec<(f64, Cell)> = web
            .near(i)
            .iter()
            .filter_map(|&o| {
                let cell = at[o]?;
                let join = web.join(i, o)?;
                let weight = if !join.scenes.is_empty() {
                    3.0
                } else if join.events.iter().any(|&e| at[e].is_some()) {
                    2.0
                } else if join.refs.len() + join.mentions.len() > 0 {
                    1.0
                } else {
                    return None;
                };
                Some((weight, cell))
            })
            .collect();
        // Summed in one order, so that two machines round alike.
        pulls.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        pulls.truncate(24);
        let whole: f64 = pulls.iter().map(|p| p.0).sum();
        let to_middle = if pulls.is_empty() { 0.12 } else { 0.035 };
        // Room for all placed so far and a ring round them.
        let reach = 3 + ((nth + 1) as f64).sqrt().ceil() as i32;
        let mut best: Option<(f64, Cell)> = None;
        for y in -reach..=reach {
            for x in -reach..=reach {
                if used.contains(&(x, y)) {
                    continue;
                }
                let (fx, fy) = (x as f64, y as f64);
                let mut cost = (fx * fx * 0.75 + fy * fy * 1.15) * to_middle;
                for &(weight, (ox, oy)) in &pulls {
                    let (dx, dy) = (fx - ox as f64, (fy - oy as f64) * 0.8);
                    cost += weight * (dx * dx + dy * dy).sqrt() / whole;
                }
                cost += [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .filter(|(dx, dy)| used.contains(&(x + dx, y + dy)))
                    .count() as f64
                    * 0.55;
                if best.is_none_or(|(least, _)| cost < least - 1e-9) {
                    best = Some((cost, (x, y)));
                }
            }
        }
        let cell = best.map_or((0, 0), |(_, c)| c);
        used.insert(cell);
        at[i] = Some(cell);
    }
    at
}

/// A cell's middle, from the map's.
fn spot((x, y): Cell) -> (f32, f32) {
    let shift = if y.rem_euclid(2) == 1 { CELL_W / 2.0 } else { 0.0 };
    // Off the grid a little, or three in a row would share one line.
    let nudge = ((x * 7 + y * 3).rem_euclid(5) - 2) as f32 * 3.0;
    (x as f32 * CELL_W + shift, y as f32 * CELL_H + nudge)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn meets(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// What is already drawn, found by where it is.
#[derive(Default)]
struct Taken {
    cells: HashMap<(i32, i32), Vec<Rect>>,
    /// The map's width: no name runs off it.
    width: f32,
}

impl Taken {
    const SIZE: f32 = 64.0;

    fn on(width: f32) -> Taken {
        Taken { width, ..Taken::default() }
    }

    fn cells(r: &Rect) -> impl Iterator<Item = (i32, i32)> + use<> {
        let at = |v: f32| (v / Self::SIZE).floor() as i32;
        let (x0, x1, y0, y1) = (at(r.x), at(r.x + r.w), at(r.y), at(r.y + r.h));
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
    }

    fn add(&mut self, r: Rect) {
        for c in Self::cells(&r) {
            self.cells.entry(c).or_default().push(r);
        }
    }

    fn free(&self, r: &Rect) -> bool {
        Self::cells(r).all(|c| self.cells.get(&c).is_none_or(|there| there.iter().all(|t| !t.meets(r))))
    }
}

const LABEL_H: f32 = 16.0;
/// The dot, and a little air round it.
const DOT: f32 = 7.0;

/// How wide a name is drawn at most; the rest is cut with an ellipsis.
pub const LABEL_MAX: f32 = 170.0;

fn label_at(title: &str, (x, y): (f32, f32), taken: &Taken) -> Option<Rect> {
    let w = (text_w(title) + 6.0).min(LABEL_MAX);
    [
        (x - w / 2.0, y + 9.0),
        (x - w / 2.0, y - 9.0 - LABEL_H),
        (x + 11.0, y - LABEL_H / 2.0),
        (x - 11.0 - w, y - LABEL_H / 2.0),
    ]
    .into_iter()
    .map(|(x, y)| Rect { x, y, w, h: LABEL_H })
    .find(|r| r.x >= 0.0 && r.x + r.w <= taken.width && taken.free(r))
}

/// A name beside its dot: left, top, width.
pub type Label = (f32, f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub dot: usize,
    pub x: f32,
    pub y: f32,
    /// `None` where there is no room for its name: it shows when the dot is pointed at.
    pub label: Option<Label>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    pub width: f32,
    pub height: f32,
    pub spots: Vec<Spot>,
    /// The lines of each stroke, as one path.
    pub lines: Vec<(Stroke, String)>,
}

fn line(a: &Spot, b: &Spot) -> String {
    format!("M{:.1} {:.1}L{:.1} {:.1}", a.x, a.y, b.x, b.y)
}

/// The map of what the filter keeps. Its middle is the grid's, whatever is on it, so a note
/// at the edge does not push the rest aside.
pub fn map(web: &Web, places: &[Option<Cell>], kept: &[bool]) -> Map {
    const EDGE_W: f32 = 100.0;
    const EDGE_H: f32 = 36.0;
    let spots: Vec<(usize, (f32, f32))> =
        places.iter().enumerate().filter_map(|(i, c)| Some((i, spot((*c)?)))).collect();
    let half = |f: fn(&(f32, f32)) -> f32| spots.iter().map(|(_, p)| f(p).abs()).fold(0.0, f32::max);
    let (hw, hh) = (half(|p| p.0) + EDGE_W, half(|p| p.1) + EDGE_H);
    let mut spots: Vec<Spot> = spots
        .into_iter()
        .filter(|(i, _)| kept[*i])
        .map(|(dot, (x, y))| Spot { dot, x: x + hw, y: y + hh, label: None })
        .collect();
    let mut taken = Taken::on(2.0 * hw);
    for s in &spots {
        taken.add(Rect { x: s.x - DOT, y: s.y - DOT, w: 2.0 * DOT, h: 2.0 * DOT });
    }
    // The notes joined to the most are named first.
    let mut order: Vec<usize> = (0..spots.len()).collect();
    order.sort_by_key(|&s| (std::cmp::Reverse(web.near(spots[s].dot).len()), spots[s].dot));
    for s in order {
        if let Some(r) = label_at(&web.dot(spots[s].dot).title, (spots[s].x, spots[s].y), &taken) {
            taken.add(r);
            spots[s].label = Some((r.x, r.y, r.w));
        }
    }
    let by_dot: HashMap<usize, &Spot> = spots.iter().map(|s| (s.dot, s)).collect();
    let mut lines: Vec<(Stroke, String)> = Stroke::ALL.iter().map(|s| (*s, String::new())).collect();
    for s in &spots {
        for &o in web.near(s.dot).iter().filter(|&&o| o > s.dot) {
            if let (Some(to), Some(join)) = (by_dot.get(&o), web.join(s.dot, o)) {
                let stroke = join.stroke();
                if let Some((_, d)) = lines.iter_mut().find(|(k, _)| *k == stroke) {
                    d.push_str(&line(s, to));
                }
            }
        }
    }
    Map { width: 2.0 * hw, height: 2.0 * hh, spots, lines }
}

/// One dot pointed at: what stays lit, the lines to it, and the names there was no room
/// for while everything was drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lit {
    pub dots: BTreeSet<usize>,
    pub lines: Vec<(Stroke, String)>,
    pub names: Vec<(usize, Label)>,
}

pub fn lit(web: &Web, map: &Map, dot: usize) -> Lit {
    let Some(here) = map.spots.iter().find(|s| s.dot == dot) else { return Lit::default() };
    let shown: Vec<&Spot> = map.spots.iter().filter(|s| web.join(dot, s.dot).is_some()).collect();
    let mut out = Lit { dots: shown.iter().map(|s| s.dot).chain([dot]).collect(), ..Lit::default() };
    let mut taken = Taken::on(map.width);
    for s in shown.iter().chain([&here]) {
        taken.add(Rect { x: s.x - DOT, y: s.y - DOT, w: 2.0 * DOT, h: 2.0 * DOT });
        if let Some((x, y, w)) = s.label {
            taken.add(Rect { x, y, w, h: LABEL_H });
        }
    }
    let mut want: Vec<&Spot> = shown.iter().copied().filter(|s| s.label.is_none()).collect();
    want.sort_by_key(|s| (std::cmp::Reverse(web.join(dot, s.dot).map_or(0, |j| j.strength())), s.dot));
    if here.label.is_none() {
        want.insert(0, here);
    }
    for s in want {
        let title = &web.dot(s.dot).title;
        let r = label_at(title, (s.x, s.y), &taken).or_else(|| {
            // The one pointed at is named whatever is in the way.
            (s.dot == dot).then(|| label_at(title, (s.x, s.y), &Taken::on(map.width))).flatten()
        });
        if let Some(r) = r {
            taken.add(r);
            out.names.push((s.dot, (r.x, r.y, r.w)));
        }
    }
    for s in shown {
        let Some(stroke) = web.join(dot, s.dot).map(|j| j.stroke()) else { continue };
        let d = line(here, s);
        match out.lines.iter_mut().find(|(k, _)| *k == stroke) {
            Some((_, all)) => all.push_str(&d),
            None => out.lines.push((stroke, d)),
        }
    }
    out
}

impl Map {
    /// The nearest dot the arrow key points to.
    pub fn step(&self, from: usize, step: Step) -> Option<usize> {
        let here = self.spots.iter().find(|s| s.dot == from)?;
        let toward = |s: &Spot| {
            let (dx, dy) = (s.x - here.x, s.y - here.y);
            // How far that way, and how far off it.
            let (ahead, aside) = match step {
                Step::Left => (-dx, dy),
                Step::Right => (dx, dy),
                Step::Up => (-dy, dx),
                Step::Down => (dy, dx),
                Step::First | Step::Last => return None,
            };
            (ahead > 1.0 && aside.abs() <= ahead * 1.6).then_some(ahead + aside.abs() * 2.0)
        };
        self.spots
            .iter()
            .filter_map(|s| Some((toward(s)?, s.dot)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, dot)| dot)
    }
}

#[cfg(test)]
#[path = "connections_layout_tests.rs"]
mod tests;
