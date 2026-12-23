//! What the timeline is drawn from: the rules both of its drawings share, none of the DOM.
//!
//! The wide drawing ([`super::timeline_rows`]) and the phone list
//! ([`super::spine_layout`]) agree on which notes are events, how long each is drawn
//! ([`super::ribbon`]), what a filter keeps, and where a scene goes, because they ask
//! here. Pure functions over the note list, host-tested.
//!
//! # Drawn from the structure document alone
//!
//! Everything read here (span, relative constraint, entity mark, `$ref` edges, title,
//! scene cards) is in the structure document. A note's `content` is never read, so
//! drawing the timeline never opens a `note:{id}` body document.
//!
//! **A node with a role is never a note here**: a cut scene sits in the notes tree, but it
//! is drawn as a scene only, never as an event, an entity or something waiting for a date
//! ([`notes_only`]).
//!
//! # The filter, applied the way the binder applies it
//!
//! The binder keeps a non-matching ancestor of a match, dimmed, because without it the
//! match has nowhere to hang. The same here: an event is drawn when it matches or, muted,
//! when it holds one that does ([`shown_events`]); an entity has a row when it matches or,
//! muted, when a drawn event names it.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use std::collections::BTreeMap;

use plotweb_common::{fold_token, Calendar, LinkTarget, Note, SpanRule, TimePoint, TimeRelation, TimeSpan};

pub use crate::scenes_model::{Place, SceneLine};

use super::notes_filter::Filter;
use super::ribbon;

/// How the lanes are stacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaneOrder {
    /// By the first moment each entity appears on the line — the reading order of the
    /// book's events, and the default.
    #[default]
    FirstAppearance,
    Alphabetical,
}

impl LaneOrder {
    pub fn toggled(self) -> Self {
        match self {
            LaneOrder::FirstAppearance => LaneOrder::Alphabetical,
            LaneOrder::Alphabetical => LaneOrder::FirstAppearance,
        }
    }
}

/// What the Manuscripts zone reads (phase P, P8c).
#[derive(Clone, Copy, Default)]
pub struct SceneInput<'a> {
    /// Every live scene ([`crate::scenes_model::scene_lines`]).
    pub scenes: &'a [SceneLine],
    /// The manuscripts in binder order: (root id, title).
    pub manuscripts: &'a [(String, String)],
    /// "Show excluded and cut": off by default.
    pub unread: bool,
    /// The manuscript filter's scenes (P8d): when set, only these are drawn, and the
    /// rest are counted.
    pub only: Option<&'a std::collections::BTreeSet<String>>,
}

impl SceneInput<'_> {
    /// Whether the manuscript filter leaves `id` out.
    pub fn filtered_out(&self, id: &str) -> bool {
        self.only.is_some_and(|only| !only.contains(id))
    }
}

// ── Time extents ─────────────────────────────────────────────────────────────

/// The first tick after the unit `point` is known to — the end of "1206" is the start
/// of 1207. An instant is drawn across that whole unit rather than as a hairline at its
/// first tick, which would read as a date nobody typed.
fn end_of_unit(calendar: &Calendar, point: &TimePoint) -> i64 {
    let level = (point.precision as usize).min(calendar.units.len().saturating_sub(1));
    let n = calendar.index_at(level, point.tick);
    calendar.start_tick(level, n.saturating_add(1)).max(point.tick + 1)
}

/// A span's extent in ticks: `(start, end)`, with `end = None` for open-ended.
pub(super) fn extent(calendar: &Calendar, span: &TimeSpan) -> (i64, Option<i64>) {
    let start = span.start.tick;
    let end = match (&span.end, span.open_ended) {
        (Some(end), _) => Some(end_of_unit(calendar, end).max(start + 1)),
        (None, true) => None,
        (None, false) => Some(end_of_unit(calendar, &span.start)),
    };
    (start, end)
}

// ── Ticks ────────────────────────────────────────────────────────────────────

/// The next "nice" step at or above `raw`: 1, 2, 5, 10, 20, 50, …
pub(super) fn nice_step(raw: f64) -> i64 {
    let mut base = 1i64;
    loop {
        for m in [1, 2, 5] {
            let s = base.saturating_mul(m);
            if s as f64 >= raw {
                return s.max(1);
            }
        }
        if base > i64::MAX / 10 {
            return i64::MAX;
        }
        base *= 10;
    }
}

/// The years an event with no dates of its own is drawn across, in words.
pub(super) fn format_extent(calendar: &Calendar, start: i64, end: Option<i64>) -> String {
    let year = |tick: i64| {
        let tick = calendar.start_tick(0, calendar.index_at(0, tick));
        calendar.format_point(&TimePoint { tick, precision: 0 })
    };
    let from = year(start);
    match end.map(|e| year(e.saturating_sub(1).max(start))) {
        None => format!("from {from} on"),
        Some(to) if to == from => from,
        Some(to) => format!("{from} to {to}"),
    }
}

// ── Lanes ────────────────────────────────────────────────────────────────────

/// The entities an event puts on the line: every `$ref` that resolves to an entity,
/// in the order the body names them, once each. `@` mentions stay quiet here — only
/// `$` is participation (`design/05-notes-build-plan.md`, "Decisions taken").
pub fn participants(note: &Note, entities: &HashSet<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for link in &note.links.refs {
        if link.target != LinkTarget::Note {
            continue;
        }
        let Some(id) = link.id.as_deref() else { continue };
        if id == note.id || !entities.contains(id) || out.iter().any(|o| o == id) {
            continue;
        }
        out.push(id.to_string());
    }
    out
}

/// Order lanes. `first` is each entity's first appearance on the line, if it has one;
/// entities that never appear go last. Ties — and the whole of the alphabetical
/// order — fall back to the title, case-folded, and then the id so the order is total.
pub fn order_lanes(
    lanes: &mut [(String, String)],
    first: &HashMap<String, i64>,
    order: LaneOrder,
) {
    lanes.sort_by(|(a_id, a_title), (b_id, b_title)| {
        let by_title = fold_token(a_title)
            .cmp(&fold_token(b_title))
            .then_with(|| a_id.cmp(b_id));
        match order {
            LaneOrder::Alphabetical => by_title,
            LaneOrder::FirstAppearance => {
                let fa = first.get(a_id);
                let fb = first.get(b_id);
                match (fa, fb) {
                    (Some(a), Some(b)) => a.cmp(b).then(by_title),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => by_title,
                }
            }
        }
    });
}

// ── Scenes ───────────────────────────────────────────────────────────────────

/// Only the notes: every node with a role (a cut scene sits in the notes tree) is left
/// out, so a scene is drawn in the Manuscripts zone and nowhere else (§3.3).
/// Borrowed (no copy) when no scene is among them, the usual case: only a cut scene sits
/// in the notes tree.
pub fn notes_only<'a>(notes: &'a [Note], scenes: &[SceneLine]) -> Cow<'a, [Note]> {
    let roleful: HashSet<&str> = scenes.iter().map(|s| s.id.as_str()).collect();
    if !notes.iter().any(|n| roleful.contains(n.id.as_str())) {
        return Cow::Borrowed(notes);
    }
    Cow::Owned(notes.iter().filter(|n| !roleful.contains(n.id.as_str())).cloned().collect())
}

/// Whether the zone draws `scene`: included ones always, excluded and cut ones only
/// under the toggle (§3.3).
pub fn scene_shown(scene: &SceneLine, unread: bool) -> bool {
    scene.place == Place::Included || unread
}

/// Where a scene goes on the axis, before it has a place on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePlacing {
    pub start: i64,
    /// The end of a bar; `None` for a tick (an instant) or a span that runs on.
    pub end: Option<i64>,
    pub bar: bool,
    pub open: bool,
    pub fuzzy: bool,
}

/// Where `scene` is placed on the axis, or `None` (no *When*, or one placed only against
/// a note that is not drawn).
///
/// A dated scene: at its span's start, and a bar to its end when the span has one (the
/// ribbon's own extent rules, so a precision is honoured). A scene placed only relative
/// to another ("after *Tamsin's offer*") is ticked against what it names, if that is
/// drawn: an event on the ribbon, or a dated scene: before it at its start, during it
/// at its start, after it at its end; always soft, since it is a placement, not a date.
pub fn place_scene(
    scene: &SceneLine,
    scenes: &[SceneLine],
    calendar: &Calendar,
    rib: &Ribbon,
) -> Option<ScenePlacing> {
    if let Some(span) = &scene.span {
        let (start, end) = extent(calendar, span);
        let bar = span.end.is_some() || span.open_ended;
        return Some(ScenePlacing {
            start,
            end: if bar { end } else { None },
            bar,
            open: bar && end.is_none(),
            fuzzy: span.approximate,
        });
    }
    let rel = scene.relative.as_ref()?;
    let anchor = match rib.drawn.get(&rel.note_id) {
        Some(d) => Some((d.start, d.end)),
        None => scenes
            .iter()
            .find(|s| s.id == rel.note_id && s.id != scene.id)
            .and_then(|s| s.span.as_ref())
            .map(|span| extent(calendar, span)),
    }?;
    let at = match rel.relation {
        TimeRelation::Before | TimeRelation::During => anchor.0,
        TimeRelation::After => anchor.1.unwrap_or(anchor.0),
    };
    Some(ScenePlacing { start: at, end: None, bar: false, open: false, fuzzy: true })
}

/// Whether scene `id` gets a tick (with excluded and cut scenes shown), and where it is: what a
/// *When* chip asks before it offers the timeline, and whether the timeline must show
/// excluded and cut scenes for it. `None` for a scene that is not live (trashed) or that
/// [`place_scene`] cannot place.
pub fn tick_place(
    id: &str,
    notes: &[Note],
    scenes: &[SceneLine],
    calendar: &Calendar,
    rule: SpanRule,
) -> Option<Place> {
    let scene = scenes.iter().find(|s| s.id == id)?;
    if scene.span.is_some() {
        return Some(scene.place);
    }
    scene.relative.as_ref()?;
    let rib = ribbon_of(&notes_only(notes, scenes), calendar, rule);
    place_scene(scene, scenes, calendar, &rib).map(|_| scene.place)
}

/// A scene's tooltip and spoken name: its title, where it is, its *When* as typed, its
/// POV and status. Excluded and cut are said, never left to the drawing alone.
pub fn scene_tip(scene: &SceneLine, when: &str) -> String {
    let mut parts: Vec<String> = vec![scene.shown_title()];
    if !scene.label.is_empty() && scene.place != Place::Cut {
        parts.push(scene.label.clone());
    }
    if scene.place != Place::Included {
        parts.push(scene.place.word().to_string());
    }
    if !when.is_empty() {
        parts.push(when.to_string());
    }
    if let Some(pov) = &scene.pov {
        parts.push(format!("POV {pov}"));
    }
    if let Some(status) = &scene.status {
        parts.push(status.label.clone());
    }
    parts.join(" \u{b7} ")
}

/// The scenes a relative *When* may name besides the notes, as notes for
/// [`super::time_entry`]'s `_in` readers (a scene's own field can say "after *Dawn*",
/// §2.3, and a note's time can be placed against a scene): every scene not already among
/// `notes` (a cut one is), by its title. The notes are not copied; the readers look in
/// them first, so a name both could mean is the note's.
pub fn scene_targets(notes: &[Note], scenes: &[SceneLine]) -> Vec<Note> {
    let known: HashSet<&str> = notes.iter().map(|n| n.id.as_str()).collect();
    let mut out = Vec::new();
    for s in scenes.iter().filter(|s| !known.contains(s.id.as_str())) {
        out.push(Note {
            id: s.id.clone(),
            book_id: String::new(),
            title: s.title.clone(),
            content: String::new(),
            color: None,
            created_at: String::new(),
            updated_at: String::new(),
            span: s.span.clone(),
            relative: s.relative.clone(),
            is_entity: false,
            event_parent: None,
            pinned: false,
            links: Default::default(),
        });
    }
    out
}

// ── Events ───────────────────────────────────────────────────────────────────

/// The ribbon's view of the book: every event under the book's rule, before the filter.
///
/// Which notes are events here: every non-entity note with a span, and every non-entity
/// note that contains one through `event_parent` (a parent with no dates of its own is
/// fitted from its children). A dated entity is a lifespan on its lane, not a bar, and
/// an `event_parent` pointing at an entity — or at nothing — is not drawn as nesting.
pub struct Ribbon {
    pub drawn: BTreeMap<String, ribbon::Drawn>,
    /// Cycle-free, and naming only events.
    pub parent: HashMap<String, String>,
}

pub fn ribbon_of(notes: &[Note], calendar: &Calendar, rule: SpanRule) -> Ribbon {
    let by_id: HashMap<&str, &Note> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
    let eligible = |id: &str| by_id.get(id).is_some_and(|n| !n.is_entity);
    let raw: HashMap<String, String> = notes
        .iter()
        .filter(|n| !n.is_entity)
        .filter_map(|n| {
            let p = n.event_parent.as_ref()?;
            eligible(p).then(|| (n.id.clone(), p.clone()))
        })
        .collect();
    let parent = ribbon::break_cycles(&raw);

    // The dated events, then every ancestor of one.
    let mut nodes: BTreeMap<String, ribbon::Node> = BTreeMap::new();
    for n in notes.iter().filter(|n| !n.is_entity) {
        if let Some(span) = &n.span {
            nodes.insert(
                n.id.clone(),
                ribbon::Node {
                    typed: Some(extent(calendar, span)),
                    pinned: n.pinned,
                },
            );
        }
    }
    let dated: Vec<String> = nodes.keys().cloned().collect();
    for id in dated {
        let mut cur = id;
        // `parent` is a forest now, so this ends; the bound is belt and braces.
        for _ in 0..notes.len() {
            let Some(p) = parent.get(&cur) else { break };
            if !nodes.contains_key(p) {
                let pinned = by_id.get(p.as_str()).is_some_and(|n| n.pinned);
                nodes.insert(p.clone(), ribbon::Node { typed: None, pinned });
            }
            cur = p.clone();
        }
    }
    let parent: HashMap<String, String> =
        parent.into_iter().filter(|(c, _)| nodes.contains_key(c)).collect();
    let drawn = ribbon::resolve(&nodes, &parent, rule);
    Ribbon { drawn, parent }
}

/// Which events are drawn under the shared filter, and whether each is itself a match
/// (`false`) or only present because it contains one (`true`, muted) — the tree's
/// "ancestor of a match" rule, applied to `event_parent` instead of the tree parent.
///
/// Shared by the wide drawing (`super::timeline_rows`) and the phone list (`super::spine_layout`): both
/// draw the same set of events, one over the axis, one down the page.
pub fn shown_events(notes: &[Note], filter: &Filter, rib: &Ribbon) -> BTreeMap<String, bool> {
    let by_id: HashMap<&str, &Note> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut shown: BTreeMap<String, bool> = BTreeMap::new();
    for id in rib.drawn.keys() {
        let Some(n) = by_id.get(id.as_str()) else { continue };
        if !filter.matches(n) {
            continue;
        }
        shown.insert(id.clone(), false);
        let mut cur = id.clone();
        for _ in 0..notes.len() {
            let Some(p) = rib.parent.get(&cur) else { break };
            shown.entry(p.clone()).or_insert(true);
            cur = p.clone();
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_common::{RelativeTime, TICKS_PER_BASE_UNIT as YEAR};

    fn note(id: &str) -> Note {
        Note {
            id: id.to_string(),
            book_id: "b".to_string(),
            title: id.to_string(),
            content: String::new(),
            color: None,
            created_at: String::new(),
            updated_at: String::new(),
            span: None,
            relative: None,
            is_entity: false,
            event_parent: None,
            pinned: false,
            links: Default::default(),
        }
    }

    fn scene(id: &str, place: Place, span: Option<TimeSpan>) -> SceneLine {
        SceneLine {
            id: id.to_string(),
            title: id.to_string(),
            manuscript: Some("m1".into()),
            place,
            label: "Chapter".to_string(),
            place_label: "Chapter".to_string(),
            span,
            relative: None,
            pov: None,
            pov_id: None,
            setting: None,
            cast: Vec::new(),
            synopsis: None,
            status: None,
            unit: true,
        }
    }

    fn year(y: i64) -> TimeSpan {
        TimeSpan::at(TimePoint::base_unit(y))
    }

    #[test]
    fn an_instant_covers_the_unit_it_is_known_to() {
        let cal = Calendar::default();
        let year = TimeSpan::at(TimePoint::base_unit(1206));
        assert_eq!(extent(&cal, &year), (1206 * YEAR, Some(1207 * YEAR)));
        let day = TimeSpan::at(cal.parse_point("1206 Mar 4").unwrap());
        let (a, b) = extent(&cal, &day);
        assert_eq!(b.unwrap() - a, 86_400);
        let open = TimeSpan {
            open_ended: true,
            ..year.clone()
        };
        assert_eq!(extent(&cal, &open).1, None);
    }

    #[test]
    fn a_scene_time_may_name_a_scene() {
        let notes = vec![note("flood")];
        let scenes = vec![scene("Dawn at the stones", Place::Included, Some(year(1214)))];
        let targets = scene_targets(&notes, &scenes);
        let cal = Calendar::default();
        let entry =
            super::super::time_entry::parse_entry_in("after dawn at the", &cal, &notes, &targets, "x").unwrap();
        assert_eq!(entry.relative.unwrap().note_id, "Dawn at the stones");
        assert_eq!(targets.len(), 1, "the scenes only: the notes are not copied");
        // A cut scene already in the notes list is not offered twice.
        let both = scene_targets(&[note("Dawn at the stones")], &scenes);
        assert!(both.is_empty());
    }

    #[test]
    fn tick_place_says_whether_a_when_chip_has_a_tick_to_show() {
        let cal = Calendar::default();
        let rule = SpanRule::default();
        let mut after = scene("after", Place::Included, None);
        after.relative = Some(RelativeTime { relation: TimeRelation::After, note_id: "flood".into() });
        let mut against_lore = scene("lore-ish", Place::Included, None);
        against_lore.relative = Some(RelativeTime { relation: TimeRelation::After, note_id: "lore".into() });
        let scenes = vec![
            scene("dawn", Place::Included, Some(year(1206))),
            scene("alt", Place::Excluded, Some(year(1207))),
            scene("bare", Place::Included, None),
            after,
            against_lore,
        ];
        let notes = vec![Note { span: Some(year(1210)), ..note("flood") }, note("lore")];
        let at = |id: &str| tick_place(id, &notes, &scenes, &cal, rule);
        assert_eq!(at("dawn"), Some(Place::Included));
        assert_eq!(at("alt"), Some(Place::Excluded), "drawn only with excluded and cut scenes shown");
        assert_eq!(at("bare"), None);
        assert_eq!(at("after"), Some(Place::Included), "placed against a drawn event");
        assert_eq!(at("lore-ish"), None, "placed against a note the timeline does not draw");
        assert_eq!(at("trashed"), None, "not a live scene");
    }
}
