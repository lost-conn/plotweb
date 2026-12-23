//! The wide timeline laid out (`design/07-timeline-mockup.html`): rows of HTML on one
//! time axis that zooms. Every rule of the drawing is here, none of the DOM.
//!
//! Two steps, so that panning and zooming never read the book again:
//!
//! * [`story`] reads the notes and scenes once per change of either (or of a filter):
//!   which events, scenes and entities there are and when, what is not placed yet, how
//!   far the whole story reaches, the presets, and the overview strip.
//! * [`draw`] puts that on screen for one window of time and one plot width in pixels:
//!   the ruler, events packed in rows inside the event they belong to, scenes named where
//!   there is room and counted where there is not, and the marks on each entity's row.
//!
//! Everything drawn is an [`Item`] with a key that stays the same while the window moves,
//! so the pane keeps one element per thing and only moves it: a scene with the keyboard
//! keeps it through a zoom.
//!
//! What is read (nesting, the span rule, filters, where a scene is placed) are the shared
//! rules in [`super::timeline_layout`] and [`super::ribbon`], which the phone list follows
//! too. No note body is ever read.

use std::collections::{BTreeMap, HashMap, HashSet};

use plotweb_common::{Calendar, Note, SpanRule, TimePoint};

use super::notes_filter::Filter;
use super::timeline_layout::{self as tl, LaneOrder, Place, SceneInput, extent};

/// A window of time, in ticks. Fractional: a zoom of a zoom must not drift.
pub type Window = (f64, f64);

// ── Text ─────────────────────────────────────────────────────────────────────

/// About how wide `text` is at the drawing's 13px. An estimate that errs wide (there is
/// no font to ask on the host): a label too long for its place is worse than one with a
/// little air after it.
pub fn text_w(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '\u{2019}' | '\u{2018}' | '|' | '!' => 3.6,
            ' ' | 'f' | 't' | 'r' | '(' | ')' | '-' => 4.7,
            'm' | 'w' | 'M' | 'W' | '\u{2014}' => 11.0,
            c if c.is_ascii_digit() => 6.9,
            c if c.is_ascii_uppercase() => 8.2,
            c if c.is_ascii() => 6.8,
            // Anything else (accents, other scripts, emoji) is taken as wide.
            c if (c as u32) < 0x2000 => 8.2,
            _ => 13.5,
        })
        .sum()
}

// ── The story ────────────────────────────────────────────────────────────────

pub struct Input<'a> {
    pub notes: &'a [Note],
    pub filter: &'a Filter,
    pub calendar: &'a Calendar,
    pub order: LaneOrder,
    pub rule: SpanRule,
    pub scenes: SceneInput<'a>,
}

/// One event, wherever the window is.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub title: String,
    pub start: i64,
    /// `None`: it runs on.
    pub end: Option<i64>,
    /// The event it is drawn inside.
    pub parent: Option<String>,
    pub depth: usize,
    /// Drawn only because an event inside it matches the filter.
    pub muted: bool,
    pub fuzzy: bool,
    pub fitted: bool,
    pub derived: bool,
    pub pinned: bool,
    pub clipped: (bool, bool),
    pub escapes: (bool, bool),
    /// The entities it names with `$`.
    pub who: Vec<String>,
    /// Its time as typed (its extent, for one with no dates of its own).
    pub when: String,
}

impl Event {
    /// How the span rule drew it, in words; empty when it is drawn as typed.
    pub fn rule_note(&self) -> String {
        let mut out: Vec<&str> = Vec::new();
        if self.derived {
            out.push("no dates of its own, drawn across what it contains");
        } else if self.fitted {
            out.push("stretched to fit what it contains");
        }
        if self.clipped.0 || self.clipped.1 {
            out.push("cut off at the edge of the event it is in");
        }
        if self.escapes.0 || self.escapes.1 {
            out.push("runs outside the event it is in");
        }
        if self.pinned {
            out.push("pinned");
        }
        out.join("; ")
    }
}

/// One dated scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub id: String,
    pub title: String,
    /// Its manuscript, `None` for a cut one.
    pub row: Option<String>,
    pub tone: Option<usize>,
    pub start: i64,
    /// The end of a bar; `None` for a moment.
    pub end: Option<i64>,
    pub open: bool,
    /// Approximate, or placed only against something else.
    pub fuzzy: bool,
    /// Placed "before" something: it belongs above what starts at the same moment.
    pub before: bool,
    pub place: Place,
    /// Told from this entity's side, or set there.
    pub main: Vec<String>,
    /// Also in it.
    pub cast: Vec<String>,
    /// Title, place, *When*, POV, status: the spoken name.
    pub tip: String,
    pub when: String,
    pub synopsis: String,
    /// "Ines Varga · draft".
    pub detail: String,
}

impl Scene {
    fn names(&self, entity: &str) -> bool {
        self.main.iter().chain(&self.cast).any(|e| e == entity)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub id: String,
    pub title: String,
    /// Here only because an event that is drawn names it.
    pub muted: bool,
    /// Its own dates: start, and end if it has one.
    pub life: Option<(i64, Option<i64>)>,
}

/// One manuscript's row (`id` `None`: the Cut row).
#[derive(Debug, Clone, PartialEq)]
pub struct Manuscript {
    pub id: Option<String>,
    pub title: String,
    pub tone: Option<usize>,
    /// From its first dated scene to its last, whatever the filter shows.
    pub extent: Option<(i64, i64)>,
}

/// Something with no place on the line yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Loose {
    pub id: String,
    pub title: String,
    /// "scene, no date", "after The siege", "no date".
    pub why: String,
    pub scene: bool,
    pub tone: Option<usize>,
    /// The note it is placed against, and whether before it.
    pub beside: Option<(String, bool)>,
}

/// A stretch of time one press shows: the whole story, or one manuscript.
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub id: Option<String>,
    pub title: String,
    pub window: Window,
}

/// A mark on the overview strip, as shares of the whole story.
#[derive(Debug, Clone, PartialEq)]
pub struct Mini {
    pub left: f32,
    pub width: f32,
    pub top: f32,
    pub height: f32,
    /// `None`: an event.
    pub tone: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Story {
    /// How far everything reaches, with a little air.
    pub full: Window,
    /// The narrowest window worth having.
    pub min: f64,
    /// Nothing has a date: the axis is there to drop onto.
    pub undated: bool,
    pub presets: Vec<Preset>,
    pub overview: Vec<Mini>,
    /// Every drawn event by id.
    pub events: BTreeMap<String, Event>,
    pub manuscripts: Vec<Manuscript>,
    /// Every drawn scene, in binder order.
    pub scenes: Vec<Scene>,
    pub entities: Vec<Entity>,
    pub loose: Vec<Loose>,
    /// How many scenes are drawn, and how many there would be without the filter. Units
    /// only: a chapter holding scenes has its own tick but is never counted.
    pub scenes_drawn: usize,
    pub scenes_all: usize,
    /// Dated excluded and cut scenes the View menu hides.
    pub scenes_hidden: usize,
}

/// What a scene with this manuscript and place is drawn in.
fn tone_of(manuscripts: &[(String, String)], ms: Option<&str>) -> Option<usize> {
    let at = ms.and_then(|m| manuscripts.iter().position(|(id, _)| id == m))?;
    Some(at % crate::scenes_model::TONES)
}

pub fn story(input: &Input) -> Story {
    let Input { notes, filter, calendar, order, rule, scenes: scene_input } = *input;
    let SceneInput { scenes, manuscripts, unread, .. } = scene_input;
    // A node with a role is a scene, never also an event or an entity.
    let notes_owned = tl::notes_only(notes, scenes);
    let notes: &[Note] = &notes_owned;
    let by_id: HashMap<&str, &Note> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
    let entity_ids: HashSet<&str> = notes.iter().filter(|n| n.is_entity).map(|n| n.id.as_str()).collect();
    let scene_notes = if scenes.is_empty() { Vec::new() } else { tl::scene_targets(notes, scenes) };
    let when_of = |span: Option<&_>, rel: Option<&_>| {
        super::time_entry::format_entry_in(span, rel, calendar, notes, &scene_notes)
    };

    // ── Events ──
    // Over every note, not the filtered ones: how long the siege is drawn is a fact about
    // the book, and a filter must not shrink it around what is left.
    let rib = tl::ribbon_of(notes, calendar, rule);
    let shown = tl::shown_events(notes, filter, &rib);
    let mut events: BTreeMap<String, Event> = BTreeMap::new();
    for (id, muted) in &shown {
        let (Some(n), Some(d)) = (by_id.get(id.as_str()), rib.drawn.get(id)) else { continue };
        let mut depth = 0;
        let mut cur = id;
        while let Some(p) = rib.parent.get(cur) {
            depth += 1;
            cur = p;
            if depth > notes.len() {
                break;
            }
        }
        events.insert(
            id.clone(),
            Event {
                id: id.clone(),
                title: shown_title(&n.title),
                start: d.start,
                end: d.end,
                parent: rib.parent.get(id).filter(|p| shown.contains_key(*p)).cloned(),
                depth,
                muted: *muted,
                fuzzy: n.span.as_ref().is_some_and(|s| s.approximate),
                fitted: d.fitted,
                derived: d.derived,
                pinned: n.pinned,
                clipped: (d.clipped_start, d.clipped_end),
                escapes: (d.escapes_start, d.escapes_end),
                who: tl::participants(n, &entity_ids),
                when: match &n.span {
                    Some(span) => when_of(Some(span), None),
                    None => tl::format_extent(calendar, d.start, d.end),
                },
            },
        );
    }

    // ── Scenes ──
    let mut drawn: Vec<Scene> = Vec::new();
    let mut loose: Vec<Loose> = Vec::new();
    let (mut scenes_drawn, mut scenes_all, mut scenes_hidden) = (0, 0, 0);
    let mut reach: Vec<(i64, i64)> = Vec::new();
    let mut ms_extent: HashMap<&str, (i64, i64)> = HashMap::new();
    let mut minis: Vec<(i64, i64, usize)> = Vec::new();
    let mut deepest = 0usize;
    for sc in scenes {
        let placing = tl::place_scene(sc, scenes, calendar, &rib);
        let visible = tl::scene_shown(sc, unread);
        let kept = !scene_input.filtered_out(&sc.id);
        let unit = usize::from(sc.unit);
        let tone = tone_of(manuscripts, sc.manuscript.as_deref());
        let Some(p) = placing else {
            // Only a scene waits for a date, never a chapter that holds scenes.
            if visible && kept && sc.unit {
                loose.push(Loose {
                    id: sc.id.clone(),
                    title: sc.shown_title(),
                    why: match when_of(None, sc.relative.as_ref()) {
                        w if w.is_empty() => "scene, no date".to_string(),
                        w => w,
                    },
                    scene: true,
                    tone,
                    beside: None,
                });
            }
            continue;
        };
        if let Some(span) = &sc.span {
            deepest = deepest.max(span.start.precision as usize);
        }
        let end = p.end.unwrap_or(p.start);
        if visible {
            reach.push((p.start, end));
        } else {
            scenes_hidden += unit;
            continue;
        }
        if sc.place == Place::Included
            && let Some(ms) = sc.manuscript.as_deref()
        {
            let e = ms_extent.entry(ms).or_insert((p.start, end));
            *e = (e.0.min(p.start), e.1.max(end));
            if let Some(i) = manuscripts.iter().position(|(id, _)| id == ms) {
                minis.push((p.start, end, i));
            }
        }
        scenes_all += unit;
        if !kept {
            continue;
        }
        scenes_drawn += unit;
        let when = when_of(sc.span.as_ref(), sc.relative.as_ref());
        let main: Vec<String> = sc.pov_id.iter().chain(&sc.setting).cloned().collect();
        let status = sc.status.as_ref().map(|s| s.label.clone());
        let detail: Vec<String> = sc.pov.iter().cloned().chain(status).collect();
        drawn.push(Scene {
            id: sc.id.clone(),
            title: sc.shown_title(),
            row: if sc.place == Place::Cut { None } else { sc.manuscript.clone() },
            tone: if sc.place == Place::Cut { None } else { tone },
            start: p.start,
            end: p.end,
            open: p.open,
            fuzzy: p.fuzzy,
            before: sc.span.is_none()
                && sc.relative.as_ref().is_some_and(|r| r.relation == plotweb_common::TimeRelation::Before),
            place: sc.place,
            cast: sc.cast.iter().filter(|c| !main.contains(c)).cloned().collect(),
            main,
            tip: tl::scene_tip(sc, &when),
            when,
            synopsis: sc.synopsis.clone().unwrap_or_default(),
            detail: detail.join(" \u{b7} "),
        });
    }
    let mut ms_rows: Vec<Manuscript> = manuscripts
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| {
            ms_extent.contains_key(id.as_str()) || drawn.iter().any(|s| s.row.as_deref() == Some(id.as_str()))
        })
        .map(|(i, (id, title))| Manuscript {
            id: Some(id.clone()),
            title: shown_title(title),
            tone: Some(i % crate::scenes_model::TONES),
            extent: ms_extent.get(id.as_str()).copied(),
        })
        .collect();
    if drawn.iter().any(|s| s.row.is_none()) {
        ms_rows.push(Manuscript { id: None, title: "Cut".to_string(), tone: None, extent: None });
    }

    // ── Entities: every matching one, plus (muted) anyone a drawn event names ──
    let mut lanes: Vec<(String, String)> = Vec::new();
    let mut muted: HashSet<String> = HashSet::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for n in notes.iter().filter(|n| n.is_entity && filter.matches(n)) {
        if seen.insert(n.id.as_str()) {
            lanes.push((n.id.clone(), shown_title(&n.title)));
        }
    }
    for ev in events.values().filter(|e| !e.muted) {
        for who in &ev.who {
            if let Some(n) = by_id.get(who.as_str())
                && seen.insert(n.id.as_str())
            {
                lanes.push((n.id.clone(), shown_title(&n.title)));
                muted.insert(n.id.clone());
            }
        }
    }
    let life = |id: &str| by_id.get(id).and_then(|n| n.span.as_ref()).map(|s| {
        let (start, end) = extent(calendar, s);
        // A bare start is a beginning ("born 1181"), not a life one year long.
        (start, if s.end.is_some() { end } else { None })
    });
    let mut first: HashMap<String, i64> = HashMap::new();
    let mut appears = |id: &str, at: i64| {
        let e = first.entry(id.to_string()).or_insert(at);
        *e = (*e).min(at);
    };
    for ev in events.values() {
        ev.who.iter().for_each(|w| appears(w, ev.start));
    }
    for s in &drawn {
        s.main.iter().chain(&s.cast).for_each(|w| appears(w, s.start));
    }
    for (id, _) in &lanes {
        if let Some((start, _)) = life(id) {
            appears(id, start);
        }
    }
    tl::order_lanes(&mut lanes, &first, order);
    let entities: Vec<Entity> = lanes
        .into_iter()
        .map(|(id, title)| Entity { muted: muted.contains(&id), life: life(&id), id, title })
        .collect();

    // ── What waits: notes that happen, but not yet anywhere on the line ──
    let mut held: Vec<Loose> = notes
        .iter()
        .filter(|n| n.span.is_none() && !n.is_entity && filter.matches(n) && !rib.drawn.contains_key(&n.id))
        // Plain lore stays out, or it would bury the rest.
        .filter(|n| n.relative.is_some() || !tl::participants(n, &entity_ids).is_empty())
        .map(|n| Loose {
            id: n.id.clone(),
            title: shown_title(&n.title),
            why: match when_of(None, n.relative.as_ref()) {
                w if w.is_empty() => "no date".to_string(),
                w => w,
            },
            scene: false,
            tone: None,
            beside: n
                .relative
                .as_ref()
                .map(|r| (r.note_id.clone(), r.relation == plotweb_common::TimeRelation::Before)),
        })
        .collect();
    held.sort_by_cached_key(|h| (plotweb_common::fold_token(&h.title), h.id.clone()));
    loose.extend(held);

    // ── How far it all reaches ──
    for (id, d) in &rib.drawn {
        reach.push((d.start, d.end.unwrap_or(d.start)));
        if let Some(span) = by_id.get(id.as_str()).and_then(|n| n.span.as_ref()) {
            deepest = deepest.max(span.start.precision as usize);
        }
    }
    if reach.is_empty() {
        // Only then: a birth long before chapter one must not squeeze the story.
        reach.extend(entities.iter().filter_map(|e| e.life).map(|(a, b)| (a, b.unwrap_or(a))));
    }
    let undated = reach.is_empty();
    let unit = calendar.unit_ticks(deepest.min(calendar.units.len().saturating_sub(1)));
    let air = |a: i64, b: i64, left: f64, right: f64| {
        let (a, b) = (a as f64, b as f64);
        let pad = |share: f64| ((b - a) * share).max(unit * 2.0);
        (a - pad(left), b + pad(right))
    };
    let full = if undated {
        (0.0, calendar.start_tick(0, 10) as f64)
    } else {
        let lo = reach.iter().map(|r| r.0).min().unwrap_or(0);
        let hi = reach.iter().map(|r| r.1).max().unwrap_or(0);
        air(lo, hi, 0.04, 0.04)
    };

    let mut presets = vec![Preset { id: None, title: "Whole story".to_string(), window: full }];
    // With one manuscript and hardly an event, "whole story" already is the manuscript.
    if manuscripts.len() > 1 || rib.drawn.len() > 1 {
        presets.extend(ms_rows.iter().filter_map(|m| {
            let (a, b) = m.extent?;
            Some(Preset { id: m.id.clone(), title: m.title.clone(), window: air(a, b, 0.06, 0.12) })
        }));
    }

    // ── The overview strip: the whole story, whatever the filters show ──
    let share = |t: i64| ((t as f64 - full.0) / (full.1 - full.0) * 100.0) as f32;
    let mut overview: Vec<Mini> = Vec::new();
    for (id, d) in &rib.drawn {
        let left = share(d.start);
        let right = d.end.map_or(100.0, share);
        let top = if rib.parent.contains_key(id) { 9.0 } else { 5.0 };
        overview.push(Mini { left, width: (right - left).max(0.0), top, height: 3.0, tone: None });
    }
    let several = manuscripts.len() > 1;
    for (start, _, i) in minis {
        // Four manuscripts fit the strip; more share its last line.
        let (top, height) = if several { (13.0 + i.min(2) as f32 * 7.0, 6.0) } else { (15.0, 12.0) };
        overview.push(Mini { left: share(start), width: 0.0, top, height, tone: Some(i % crate::scenes_model::TONES) });
    }

    Story {
        full,
        // Half a day in a calendar with hours; twelve bells in one with bells.
        min: (calendar.unit_ticks(calendar.deepest() as usize) * 12.0).min((full.1 - full.0) / 2.0),
        undated,
        presets,
        overview,
        events,
        manuscripts: ms_rows,
        scenes: drawn,
        entities,
        loose,
        scenes_drawn,
        scenes_all,
        scenes_hidden,
    }
}

fn shown_title(title: &str) -> String {
    if title.trim().is_empty() { "Untitled".to_string() } else { title.to_string() }
}

// ── The window ───────────────────────────────────────────────────────────────

impl Story {
    /// The window to draw: `wanted` held to what there is to see, else the whole story.
    pub fn window(&self, wanted: Option<Window>) -> Window {
        match wanted {
            Some((lo, hi)) if lo.is_finite() && hi.is_finite() && hi > lo => self.hold(lo, hi),
            _ => self.full,
        }
    }

    /// `lo..hi`, no narrower than [`Story::min`], no wider than the story and a little,
    /// and its middle inside the story.
    fn hold(&self, lo: f64, hi: f64) -> Window {
        let (first, last) = self.full;
        let width = (hi - lo).clamp(self.min, (last - first) * 1.15);
        let middle = ((lo + hi) / 2.0).clamp(first, last);
        (middle - width / 2.0, middle + width / 2.0)
    }

    /// `win` made `factor` times as wide around the point at `share` of its width, which
    /// stays where it is.
    pub fn zoom(&self, win: Window, factor: f64, share: f64) -> Window {
        let width = win.1 - win.0;
        let next = (width * factor).clamp(self.min, (self.full.1 - self.full.0) * 1.15);
        let at = win.0 + width * share;
        self.hold(at - next * share, at + next * (1.0 - share))
    }

    /// `win` moved by `share` of its width, its width kept.
    pub fn pan(&self, win: Window, share: f64) -> Window {
        let by = (win.1 - win.0) * share;
        self.hold(win.0 + by, win.1 + by)
    }

    /// Whether `win` shows what `preset` shows, near enough to light its button.
    pub fn shows(&self, win: Window, preset: &Preset) -> bool {
        let (a, b) = self.window(Some(preset.window));
        (win.0 - a).abs() + (win.1 - b).abs() < (b - a) * 0.02
    }

    /// The window that shows the moment `at`, close enough to tell its neighbours apart:
    /// `win` itself while the moment is comfortably inside a close window already.
    pub fn focus(&self, calendar: &Calendar, win: Window, at: i64) -> Window {
        let (at, width) = (at as f64, win.1 - win.0);
        let close = calendar.unit_ticks(0) * 1.2;
        if width <= close && at > win.0 + width * 0.05 && at < win.1 - width * 0.12 {
            return win;
        }
        let width = width.min(close);
        self.hold(at - width / 2.0, at + width / 2.0)
    }

    /// The window that spreads `ids` (scenes, or events) out over a plot `w` pixels wide;
    /// `None` when they share a moment and no zoom can part them.
    pub fn spread(&self, ids: &[String], w: f32) -> Option<Window> {
        let at: Vec<i64> = ids.iter().filter_map(|id| self.start_of(id)).collect();
        let (a, b) = (*at.iter().min()? as f64, *at.iter().max()? as f64);
        // Even at the closest zoom they would still sit under one another.
        if (b - a) / self.min * w as f64 <= 10.0 {
            return None;
        }
        let pad = (b - a) * 0.35;
        Some(self.hold(a - pad, b + pad * 1.4))
    }

    pub fn scene(&self, id: &str) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.id == id)
    }

    fn start_of(&self, id: &str) -> Option<i64> {
        self.scene(id).map(|s| s.start).or_else(|| self.events.get(id).map(|e| e.start))
    }

    pub fn title_of(&self, id: &str) -> String {
        self.scene(id)
            .map(|s| s.title.clone())
            .or_else(|| self.events.get(id).map(|e| e.title.clone()))
            .or_else(|| self.entities.iter().find(|e| e.id == id).map(|e| e.title.clone()))
            .unwrap_or_default()
    }
}

// ── The drawing ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// An event's bar.
    Event,
    /// The box behind an event that holds others.
    Holds,
    /// A scene's tick.
    Scene,
    /// Several scenes too close to tell apart: their number.
    Count,
    /// The tint from a manuscript's first scene to its last.
    Band,
    /// An entity's own dates.
    Life,
    /// An event naming an entity, on the entity's row.
    EventMark,
    /// A scene told by an entity or set there (or, a ring, one it is only in).
    SceneMark,
}

/// Where an item's name goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Label {
    #[default]
    None,
    Inside,
    Right,
    Left,
}

/// One thing in a row. `x` and `y` are pixels from the row's plot's top left.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub kind: Kind,
    /// What it stands for: one opens, several spread out (or list).
    pub ids: Vec<String>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub text: String,
    pub label: Label,
    /// Room for a name that has to be cut short; `None`: it fits.
    pub room: Option<f32>,
    /// A manuscript's colour. `None` on a scene: cut.
    pub tone: Option<usize>,
    /// Its state in classes: `is-fuzzy`, `is-excluded`, `is-dim`…
    pub class: String,
    pub aria: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The manuscript or entity it is; empty for the events' and the Cut row.
    pub id: String,
    pub title: String,
    pub height: f32,
    pub items: Vec<Item>,
    pub muted: bool,
    /// An entity named by nothing that has a date.
    pub bare: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub x: f32,
    /// Empty where it has no room.
    pub label: String,
    /// Where a coarser part of the calendar turns.
    pub major: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Drawing {
    pub window: Window,
    pub width: f32,
    /// The ruler's unit: what a drop is dated to.
    pub level: usize,
    pub ruler: Vec<Tick>,
    /// The events' one row (`None`: no event to draw).
    pub events: Option<Row>,
    pub manuscripts: Vec<Row>,
    pub entities: Vec<Row>,
}

/// A row of events: from one to the next, and a bar's height.
pub const EVENT_PITCH: f32 = 27.0;
pub const EVENT_H: f32 = 22.0;
const EVENT_TOP: f32 = 7.0;
/// The same for lines of named scenes.
const SCENE_PITCH: f32 = 28.0;
const SCENE_H: f32 = 24.0;
/// Named scenes take at most this many lines; more, and they are drawn unnamed on one.
const SCENE_LINES: usize = 3;
pub const ENTITY_H: f32 = 32.0;
/// The least room between two things on one line.
const GAP: f32 = 8.0;
/// Nesting deeper than this is drawn flat: a corrupt book must not exhaust the stack.
const MAX_NEST: usize = 64;

/// Lines for `(x0, x1, height)` boxes given left to right, and how many lines in all.
fn pack(boxes: &[(f32, f32, usize)]) -> (Vec<usize>, usize) {
    let at = super::ribbon::pack_rows(boxes, GAP);
    let lines = at.iter().zip(boxes).map(|(row, b)| row + b.2).max().unwrap_or(0);
    (at, lines)
}

struct Scale {
    lo: f64,
    per: f64,
    w: f32,
}

impl Scale {
    fn x(&self, tick: i64) -> f32 {
        ((tick as f64 - self.lo) * self.per) as f32
    }
}

pub fn draw(story: &Story, calendar: &Calendar, window: Window, w: f32, follow: Option<&str>) -> Drawing {
    let w = w.max(80.0);
    let scale = Scale { lo: window.0, per: w as f64 / (window.1 - window.0).max(1.0), w };
    // Someone who has left the timeline (filtered out, deleted) is not followed.
    let follow = follow.filter(|f| story.entities.iter().any(|e| e.id == *f));
    let (level, ruler) = ruler(calendar, window, w);
    Drawing {
        window,
        width: w,
        level,
        ruler,
        events: event_row(story, &scale, follow),
        manuscripts: story.manuscripts.iter().map(|m| scene_row(story, m, &scale, follow)).collect(),
        entities: story.entities.iter().map(|e| entity_row(story, e, &scale, follow)).collect(),
    }
}

fn classes(flags: &[(bool, &str)]) -> String {
    flags.iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect::<Vec<_>>().join(" ")
}

// ── Events ───────────────────────────────────────────────────────────────────

/// An event with what it holds, packed into lines under it.
struct Block<'a> {
    event: &'a Event,
    left: f32,
    right: f32,
    label: Label,
    room: Option<f32>,
    /// Its whole extent across, names included.
    x0: f32,
    x1: f32,
    lines: usize,
    kids: Vec<(usize, Block<'a>)>,
}

fn blocks<'a>(
    ids: &[&'a str],
    story: &'a Story,
    kids_of: &BTreeMap<&'a str, Vec<&'a str>>,
    scale: &Scale,
    depth: usize,
) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    for id in ids {
        let Some(event) = story.events.get(*id) else { continue };
        let inner = match kids_of.get(id) {
            Some(kids) if depth < MAX_NEST => blocks(kids, story, kids_of, scale, depth + 1),
            _ => Vec::new(),
        };
        let l = scale.x(event.start);
        let r = event.end.map_or(scale.w + 3.0, |e| scale.x(e)).max(l + 6.0);
        if r < 0.0 || l > scale.w {
            // Out of view itself; what it holds may still be in it (a rule can let an
            // event run outside the one it is in).
            out.extend(inner);
            continue;
        }
        let (left, right) = (l.max(-3.0), r.min(scale.w + 3.0));
        let text = text_w(&event.title);
        let (mut x0, mut x1, mut label, mut room) = (left, right, Label::Inside, None);
        if right - left < text + 14.0 {
            if right + text + GAP <= scale.w {
                (label, x1) = (Label::Right, right + text + GAP);
            } else if left - text - GAP >= 0.0 {
                (label, x0) = (Label::Left, left - text - GAP);
            } else {
                // It fits nowhere whole: cut it on the roomier side, or in the bar.
                let (before, inside, after) = (left, right - left - 14.0, scale.w - right);
                if inside >= before.max(after) - 10.0 {
                    room = Some(inside.max(0.0));
                } else if after > before {
                    (label, room, x1) = (Label::Right, Some((after - 10.0).max(20.0)), scale.w);
                } else {
                    (label, room, x0) = (Label::Left, Some((before - 10.0).max(20.0)), 0.0);
                }
            }
        }
        let (kids, held) = pack_blocks(inner);
        for (_, k) in &kids {
            x0 = x0.min(k.x0);
            x1 = x1.max(k.x1);
        }
        out.push(Block { event, left, right, label, room, x0, x1, lines: 1 + held, kids });
    }
    out
}

fn pack_blocks(mut blocks: Vec<Block>) -> (Vec<(usize, Block)>, usize) {
    blocks.sort_by(|a, b| {
        a.x0.total_cmp(&b.x0)
            .then_with(|| a.event.start.cmp(&b.event.start))
            .then_with(|| a.event.id.cmp(&b.event.id))
    });
    let (at, lines) = pack(&blocks.iter().map(|b| (b.x0, b.x1, b.lines)).collect::<Vec<_>>());
    (at.into_iter().zip(blocks).collect(), lines)
}

fn event_row(story: &Story, scale: &Scale, follow: Option<&str>) -> Option<Row> {
    if story.events.is_empty() {
        return None;
    }
    let mut kids_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut roots: Vec<&str> = Vec::new();
    for e in story.events.values() {
        match &e.parent {
            Some(p) => kids_of.entry(p.as_str()).or_default().push(&e.id),
            None => roots.push(&e.id),
        }
    }
    let (packed, lines) = pack_blocks(blocks(&roots, story, &kids_of, scale, 0));
    let mut items = Vec::new();
    // Boxes first, so that every bar lies over every box.
    for (row, b) in &packed {
        holds(b, *row, follow, &mut items);
    }
    for (row, b) in &packed {
        bars(b, *row, follow, &mut items);
    }
    Some(Row {
        id: String::new(),
        title: String::new(),
        height: lines.max(1) as f32 * EVENT_PITCH + 10.0,
        items,
        muted: false,
        bare: false,
    })
}

fn event_dim(e: &Event, follow: Option<&str>) -> bool {
    follow.is_some_and(|f| !e.who.iter().any(|w| w == f))
}

fn holds(b: &Block, row: usize, follow: Option<&str>, out: &mut Vec<Item>) {
    if b.kids.is_empty() {
        return;
    }
    out.push(Item {
        key: format!("h:{}", b.event.id),
        kind: Kind::Holds,
        ids: vec![b.event.id.clone()],
        x: b.left - 3.0,
        y: EVENT_TOP + row as f32 * EVENT_PITCH - 3.0,
        w: b.right - b.left + 6.0,
        h: b.lines as f32 * EVENT_PITCH + 1.0,
        text: String::new(),
        label: Label::None,
        room: None,
        tone: None,
        class: classes(&[(event_dim(b.event, follow), "is-dim")]),
        aria: String::new(),
    });
    for (at, k) in &b.kids {
        holds(k, row + 1 + at, follow, out);
    }
}

fn bars(b: &Block, row: usize, follow: Option<&str>, out: &mut Vec<Item>) {
    let e = b.event;
    let depth = ["depth-0", "depth-1", "depth-2", "depth-3"][e.depth.min(3)];
    let note = e.rule_note();
    out.push(Item {
        key: format!("e:{}", e.id),
        kind: Kind::Event,
        ids: vec![e.id.clone()],
        x: b.left,
        y: EVENT_TOP + row as f32 * EVENT_PITCH,
        w: b.right - b.left,
        h: EVENT_H,
        text: e.title.clone(),
        label: b.label,
        room: b.room,
        tone: None,
        class: classes(&[
            (true, depth),
            (e.muted, "is-muted"),
            (e.fuzzy, "is-fuzzy"),
            (e.end.is_none(), "is-open"),
            (e.fitted, "is-fitted"),
            (e.derived, "is-derived"),
            (e.pinned, "is-pinned"),
            (e.clipped.0 || e.clipped.1, "is-clipped"),
            (e.clipped.0, "clip-start"),
            (e.clipped.1, "clip-end"),
            (e.escapes.0 || e.escapes.1, "is-escaping"),
            (e.escapes.0, "escape-start"),
            (e.escapes.1, "escape-end"),
            (event_dim(e, follow), "is-dim"),
        ]),
        aria: format!(
            "Open event: {}, {}{}{}",
            e.title,
            e.when,
            if note.is_empty() { "" } else { "; " },
            note
        ),
    });
    for (at, k) in &b.kids {
        bars(k, row + 1 + at, follow, out);
    }
}

// ── Scenes ───────────────────────────────────────────────────────────────────

fn scene_class(s: &Scene, follow: Option<&str>) -> String {
    classes(&[
        (s.end.is_some() || s.open, "is-bar"),
        (s.fuzzy, "is-fuzzy"),
        (s.place == Place::Excluded, "is-excluded"),
        (s.place == Place::Cut, "is-cut"),
        (follow.is_some_and(|f| !s.names(f)), "is-dim"),
    ])
}

/// A scene in view: where its tick starts, and how wide it is.
struct Seen<'a> {
    scene: &'a Scene,
    x: f32,
    w: f32,
}

fn scene_item(s: &Seen, y: f32, label: Label, follow: Option<&str>) -> Item {
    Item {
        key: format!("s:{}", s.scene.id),
        kind: Kind::Scene,
        ids: vec![s.scene.id.clone()],
        x: s.x,
        y,
        w: s.w,
        h: SCENE_H,
        text: s.scene.title.clone(),
        label,
        room: None,
        tone: s.scene.tone,
        class: scene_class(s.scene, follow),
        aria: format!("Open scene: {}", s.scene.tip),
    }
}

fn scene_row(story: &Story, m: &Manuscript, scale: &Scale, follow: Option<&str>) -> Row {
    let mut seen: Vec<Seen> = story
        .scenes
        .iter()
        .filter(|s| s.row == m.id)
        .filter_map(|scene| {
            let x = scale.x(scene.start);
            let end = if scene.open { scale.w + 3.0 } else { scene.end.map_or(x, |e| scale.x(e)) };
            if end < -2.0 || x > scale.w + 2.0 {
                return None;
            }
            let x = x.max(-6.0);
            Some(Seen { scene, x, w: (end.min(scale.w + 3.0) - x).max(4.0) })
        })
        .collect();
    seen.sort_by(|a, b| {
        a.x.total_cmp(&b.x).then(a.scene.start.cmp(&b.scene.start)).then_with(|| a.scene.id.cmp(&b.scene.id))
    });

    let mut items = Vec::new();
    if let Some((a, b)) = m.extent {
        let x0 = (scale.x(a) - 9.0).max(-9.0);
        let x1 = (scale.x(b) + 9.0).min(scale.w + 9.0);
        if x1 > x0 {
            items.push(Item {
                key: format!("b:{}", m.id.as_deref().unwrap_or("cut")),
                kind: Kind::Band,
                ids: Vec::new(),
                x: x0,
                y: 4.0,
                w: x1 - x0,
                h: 0.0, // The row's own height, known below.
                text: String::new(),
                label: Label::None,
                room: None,
                tone: m.tone,
                class: String::new(),
                aria: String::new(),
            });
        }
    }

    // Named, where the names fit in a few lines.
    let named: Vec<(Label, (f32, f32, usize))> = seen
        .iter()
        .map(|s| {
            let text = text_w(&s.scene.title) + 16.0;
            if s.x + s.w + text > scale.w && s.x - text > 0.0 {
                (Label::Left, (s.x - text, s.x + s.w, 1))
            } else {
                (Label::Right, (s.x - 4.0, s.x + s.w + text, 1))
            }
        })
        .collect();
    // The boxes must go left to right by their own left edge.
    let mut by_left: Vec<usize> = (0..seen.len()).collect();
    by_left.sort_by(|&a, &b| named[a].1.0.total_cmp(&named[b].1.0).then(a.cmp(&b)));
    let (at, lines) = pack(&by_left.iter().map(|&i| named[i].1).collect::<Vec<_>>());
    let height;
    if lines <= SCENE_LINES {
        height = lines.max(1) as f32 * SCENE_PITCH + 4.0;
        let mut lines_of = vec![0; seen.len()];
        by_left.iter().zip(at).for_each(|(&i, line)| lines_of[i] = line);
        for (i, s) in seen.iter().enumerate() {
            items.push(scene_item(s, 4.0 + lines_of[i] as f32 * SCENE_PITCH, named[i].0, follow));
        }
    } else {
        height = ENTITY_H;
        for group in groups(&seen) {
            let list = &seen[group.0..group.1];
            if let [one] = list {
                items.push(scene_item(one, 4.0, Label::None, follow));
                continue;
            }
            let (x0, x1) = count_box(list);
            let n = list.len();
            let titles: Vec<&str> = list.iter().take(4).map(|s| s.scene.title.as_str()).collect();
            items.push(Item {
                key: format!("c:{}", list[0].scene.id),
                kind: Kind::Count,
                ids: list.iter().map(|s| s.scene.id.clone()).collect(),
                x: x0,
                y: 4.0,
                w: x1 - x0,
                h: SCENE_H,
                text: n.to_string(),
                label: Label::Inside,
                room: None,
                tone: m.tone,
                class: classes(&[
                    (m.id.is_none(), "is-cut"),
                    (follow.is_some_and(|f| !list.iter().any(|s| s.scene.names(f))), "is-dim"),
                ]),
                aria: format!(
                    "{n} scenes in {}: {}{}. Zoom in.",
                    m.title,
                    titles.join(", "),
                    if n > 4 { format!(" and {} more", n - 4) } else { String::new() }
                ),
            });
        }
    }
    if let Some(band) = items.first_mut().filter(|i| i.kind == Kind::Band) {
        band.h = height - 8.0;
    }
    Row {
        id: m.id.clone().unwrap_or_default(),
        title: m.title.clone(),
        height,
        items,
        muted: false,
        bare: false,
    }
}

/// Where a run of scenes is drawn: a tick as it is, several as a number with room for it.
fn count_box(list: &[Seen]) -> (f32, f32) {
    let (a, z) = (list[0].x, list[list.len() - 1].x);
    if list.len() == 1 {
        return (a - 2.0, a + list[0].w.max(4.0) - 2.0);
    }
    let w = (z - a + 6.0).max(if list.len() > 99 { 30.0 } else { 20.0 });
    ((a + z - w) / 2.0 + 2.0, (a + z + w) / 2.0 + 2.0)
}

/// Runs of scenes (as index ranges) too close to tell apart, widened until no two boxes
/// touch.
fn groups(seen: &[Seen]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for i in 0..seen.len() {
        match out.last_mut() {
            Some(g) if seen[i].x - seen[g.1 - 1].x < 8.0 && seen[i].x - seen[g.0].x < 30.0 => g.1 = i + 1,
            _ => out.push((i, i + 1)),
        }
    }
    let mut i = 1;
    while i < out.len() {
        let (a, b) = (out[i - 1], out[i]);
        if count_box(&seen[b.0..b.1]).0 < count_box(&seen[a.0..a.1]).1 + 2.0 {
            out[i - 1].1 = b.1;
            out.remove(i);
            // Wider now: it may touch the one before it.
            i = i.saturating_sub(1).max(1);
        } else {
            i += 1;
        }
    }
    out
}

// ── Entities ─────────────────────────────────────────────────────────────────

fn entity_row(story: &Story, entity: &Entity, scale: &Scale, follow: Option<&str>) -> Row {
    let id = entity.id.as_str();
    let mut items = Vec::new();
    if let Some((start, end)) = entity.life {
        let x0 = scale.x(start).max(-6.0);
        let x1 = end.map_or(scale.w, |e| scale.x(e).min(scale.w + 6.0));
        if x1 > x0 {
            items.push(Item {
                key: format!("l:{id}"),
                kind: Kind::Life,
                ids: Vec::new(),
                x: x0,
                y: 11.0,
                w: x1 - x0,
                h: 16.0,
                text: String::new(),
                label: Label::None,
                room: None,
                tone: None,
                class: classes(&[(end.is_none(), "is-open")]),
                aria: String::new(),
            });
        }
    }

    struct Mark<'a> {
        x: f32,
        event: bool,
        ring: bool,
        tone: Option<usize>,
        id: &'a str,
        title: &'a str,
        dim: bool,
    }
    let away = follow.filter(|f| *f != id);
    let mut marks: Vec<Mark> = Vec::new();
    for e in story.events.values().filter(|e| !e.muted && e.who.iter().any(|w| w == id)) {
        let dim = event_dim(e, away);
        marks.push(Mark { x: scale.x(e.start), event: true, ring: false, tone: None, id: &e.id, title: &e.title, dim });
    }
    for s in story.scenes.iter().filter(|s| s.names(id)) {
        marks.push(Mark {
            x: scale.x(s.start),
            event: false,
            ring: !s.main.iter().any(|m| m == id),
            tone: s.tone,
            id: &s.id,
            title: &s.title,
            dim: away.is_some_and(|f| !s.names(f)),
        });
    }
    let bare = marks.is_empty() && entity.life.is_none();
    marks.retain(|m| m.x >= -4.0 && m.x <= scale.w + 4.0);
    marks.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.id.cmp(b.id)));
    let mut runs: Vec<Vec<Mark>> = Vec::new();
    // Marks of one colour under 13px apart are one mark; another colour between them
    // does not part them, since it is drawn on its own.
    for m in marks {
        let run = runs.iter_mut().rev().find(|r| r[0].event == m.event && r[0].tone == m.tone);
        match run {
            Some(r) if m.x - r[r.len() - 1].x < 13.0 => r.push(m),
            _ => runs.push(vec![m]),
        }
    }
    for r in runs {
        let (a, z) = (&r[0], &r[r.len() - 1]);
        let one = r.len() == 1;
        items.push(Item {
            key: format!("m:{id}:{}", a.id),
            kind: if a.event { Kind::EventMark } else { Kind::SceneMark },
            ids: r.iter().map(|m| m.id.to_string()).collect(),
            x: a.x - 8.0,
            y: if a.event { 0.0 } else { 11.0 },
            w: z.x - a.x + 16.0,
            h: if a.event { 11.0 } else { 16.0 },
            text: String::new(),
            label: Label::None,
            room: None,
            tone: a.tone,
            class: classes(&[
                (r.iter().all(|m| m.ring), "is-cast"),
                (!a.event && a.tone.is_none(), "is-cut"),
                (r.iter().all(|m| m.dim), "is-dim"),
            ]),
            aria: if one {
                format!("{}: {}", entity.title, a.title)
            } else {
                format!("{}: {} {} here. Zoom in.", entity.title, r.len(), if a.event { "events" } else { "scenes" })
            },
        });
    }
    Row {
        id: entity.id.clone(),
        title: entity.title.clone(),
        height: ENTITY_H,
        items,
        muted: entity.muted,
        bare,
    }
}

// ── The ruler, and time under the pointer ────────────────────────────────────

/// The least room for a label of `level`, going by how the calendar writes the dates in
/// `window`.
fn label_room(calendar: &Calendar, window: Window, level: usize) -> f32 {
    let widest = [window.0, (window.0 + window.1) / 2.0, window.1]
        .iter()
        .map(|t| text_w(&calendar.format_part(&point_at(calendar, *t, level))))
        .fold(0.0f32, f32::max);
    // A finer unit's first label also names the coarser part it starts.
    (widest + 18.0).max(if level == 0 { 54.0 } else { 62.0 })
}

fn point_at(calendar: &Calendar, tick: f64, level: usize) -> TimePoint {
    let n = calendar.index_at(level, tick.round() as i64);
    TimePoint { tick: calendar.start_tick(level, n), precision: level as u8 }
}

/// The finest unit (and every how many) whose labels fit, among those the calendar shows
/// for this much time.
fn step(calendar: &Calendar, window: Window, w: f32) -> (usize, i64) {
    let span = window.1 - window.0;
    let shown: Vec<usize> = (0..calendar.units.len()).filter(|&l| calendar.shown_at(l, span)).collect();
    for &level in shown.iter().rev() {
        let px = (calendar.unit_ticks(level) / span * w as f64) as f32;
        let room = label_room(calendar, window, level);
        if level == 0 {
            break;
        }
        // Every 2nd, 5th or 10th, while that still divides the part above it usefully.
        let per = calendar.unit_ticks(level - 1) / calendar.unit_ticks(level);
        for every in [1i64, 2, 5, 10] {
            if (every == 1 || every as f64 * 2.0 < per) && px * every as f32 >= room {
                return (level, every);
            }
        }
    }
    let level = shown.first().copied().unwrap_or(0);
    let px = calendar.unit_ticks(level) / span * w as f64;
    (level, tl::nice_step(label_room(calendar, window, level) as f64 / px))
}

fn ruler(calendar: &Calendar, window: Window, w: f32) -> (usize, Vec<Tick>) {
    let (level, every) = step(calendar, window, w);
    let scale = Scale { lo: window.0, per: w as f64 / (window.1 - window.0).max(1.0), w };
    let value = |n: i64| {
        let p = TimePoint { tick: calendar.start_tick(level, n), precision: level as u8 };
        calendar.components(&p)
    };
    let last = |n: i64| value(n).last().copied().unwrap_or(0);
    let mut out: Vec<Tick> = Vec::new();
    let mut n = calendar.index_at(level, window.0.floor() as i64);
    if level == 0 {
        n -= n.rem_euclid(every);
    }
    // Bounded, whatever a stored window or calendar says.
    for _ in 0..4000 {
        let tick = calendar.start_tick(level, n);
        if tick as f64 > window.1 {
            break;
        }
        let point = TimePoint { tick, precision: level as u8 };
        let parts = calendar.components(&point);
        let own = parts.last().copied().unwrap_or(0);
        let next = n.saturating_add(if level == 0 { every } else { 1 });
        // Within its part: the 1st, 6th, 11th… and none so near the next part's own label
        // that the two would run together.
        let crowded = own != 0 && (1..=every * 3 / 5).any(|k| last(n + k) == 0);
        if tick as f64 >= window.0 && (level == 0 || (own % every == 0 && !crowded)) {
            // The coarsest part that turns here.
            let turns = (1..=level).rev().take_while(|&l| parts.get(l) == Some(&0)).last().map_or(level, |l| l - 1);
            let label = if turns == level {
                calendar.format_part(&point)
            } else {
                let coarse = |l: usize| TimePoint { tick, precision: l as u8 };
                if turns == 0 { calendar.format_point(&coarse(level - 1)) } else { calendar.format_part(&coarse(turns)) }
            };
            out.push(Tick { x: scale.x(tick), label, major: turns < level });
        }
        if next == n {
            break;
        }
        n = next;
    }
    // Zoomed inside one part, nothing says which: the first label does, in full.
    if level > 0
        && !out.iter().any(|t| t.major)
        && let Some(first) = out.first_mut()
    {
        let tick = window.0 + (first.x as f64 + 0.5) / scale.per;
        first.label = calendar.format_point(&point_at(calendar, tick, level));
    }
    let mut free = f32::MIN;
    for t in &mut out {
        let end = t.x + text_w(&t.label) + if t.major { 10.0 } else { 6.0 };
        if t.x < free || end > w {
            t.label.clear();
        } else {
            free = end;
        }
    }
    (level, out)
}

impl Drawing {
    fn tick_at(&self, px: f32) -> f64 {
        self.window.0 + (px / self.width) as f64 * (self.window.1 - self.window.0)
    }

    pub fn x_of(&self, tick: i64) -> f32 {
        ((tick as f64 - self.window.0) / (self.window.1 - self.window.0) * self.width as f64) as f32
    }

    /// What a drop at `px` is dated: exactly as precise as the ruler it lands on.
    pub fn drop_at(&self, calendar: &Calendar, px: f32) -> TimePoint {
        point_at(calendar, self.tick_at(px.clamp(0.0, self.width)), self.level)
    }

    /// The date under the pointer, as finely as a pixel or two can tell.
    pub fn date_at(&self, calendar: &Calendar, px: f32) -> String {
        let span = self.window.1 - self.window.0;
        let level = (0..calendar.units.len())
            .rev()
            .find(|&l| calendar.unit_ticks(l) / span * self.width as f64 >= 2.0)
            .unwrap_or(0);
        calendar.format_point(&point_at(calendar, self.tick_at(px), level))
    }

    /// How old an entity with this life is under the pointer ("born", "age 9"), if it is
    /// alive there.
    pub fn age_at(&self, calendar: &Calendar, life: (i64, Option<i64>), px: f32) -> Option<String> {
        let now = self.tick_at(px);
        if now < life.0 as f64 || life.1.is_some_and(|end| now >= end as f64) {
            return None;
        }
        let years = ((now - life.0 as f64) / calendar.unit_ticks(0) + 1e-6).floor() as i64;
        Some(if years == 0 { "born".to_string() } else { format!("age {years}") })
    }

    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.events.iter().chain(&self.manuscripts).chain(&self.entities)
    }
}

// ── The hover card ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tip {
    pub title: String,
    /// Quiet lines around the body.
    pub above: Vec<String>,
    pub body: String,
    pub below: String,
}

/// What hovering something standing for `ids` says.
pub fn tip(story: &Story, ids: &[String]) -> Option<Tip> {
    let [id] = ids else {
        if ids.is_empty() {
            return None;
        }
        let what = if story.scene(&ids[0]).is_some() { "scenes" } else { "events" };
        let mut above: Vec<String> = ids.iter().take(4).map(|id| story.title_of(id)).collect();
        if ids.len() > 4 {
            above.push(format!("and {} more", ids.len() - 4));
        }
        return Some(Tip { title: format!("{} {what}", ids.len()), above, ..Default::default() });
    };
    if let Some(s) = story.scene(id) {
        let ms = story.manuscripts.iter().find(|m| m.id.is_some() && m.id == s.row).map(|m| m.title.clone());
        let place = Some(s.place.word().to_string()).filter(|w| !w.is_empty());
        let line: Vec<String> = ms.into_iter().chain(Some(s.when.clone()).filter(|w| !w.is_empty())).chain(place).collect();
        return Some(Tip {
            title: s.title.clone(),
            above: vec![line.join(" \u{b7} ")],
            body: s.synopsis.clone(),
            below: s.detail.clone(),
        });
    }
    let e = story.events.get(id)?;
    let who: Vec<String> = e.who.iter().map(|w| story.title_of(w)).filter(|t| !t.is_empty()).collect();
    let note = e.rule_note();
    let mut above = vec![e.when.clone()];
    if !note.is_empty() {
        above.push(note);
    }
    Some(Tip { title: e.title.clone(), above, body: String::new(), below: who.join(", ") })
}

#[cfg(test)]
#[path = "timeline_rows_tests.rs"]
mod tests;
