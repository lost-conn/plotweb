//! Who is joined to whom: the rules of the Connections view
//! (`design/08-graph-mockup.html`). Pure, so `cargo test` covers them; where things are
//! drawn is [`super::connections_layout`], the drawing [`super::panes::connections`].
//!
//! [`web`] reads the project once per change: the notes' stored link index and the scene
//! cards, never a text. Two notes are joined when
//!
//! * a scene has both on its card (POV, setting, cast);
//! * an event names both with `$` in its text;
//! * one names the other with `$`, or mentions it with `@`.
//!
//! Where a note is filed, a tag two notes share, and an event inside another join nothing:
//! the binder, the filter and the timeline show those.
//!
//! **Which scenes count** follows "Appears in" (`plotweb_common::tree::cards::appears_in`):
//! only scenes a reader of a manuscript meets. A scene that is excluded or cut never joins
//! two notes and is in no number; where two notes are joined by something else it is listed
//! with what they share, after the rest and saying what it is ([`Join::aside`]).
//!
//! A token that names no note is a **name with no note yet**: one dot for everything that
//! folds to the same name. The index resolves tokens against the notes tree and the primary
//! manuscript's top level only, so a token that matches a note filed inside a chapter, or a
//! scene anywhere, is taken for that here rather than offered as a note to make.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use plotweb_common::{fold_token, LinkTarget, Note, NoteLink};

use crate::scenes_model::{Place, SceneLine, TONES};

use super::notes_filter::{Facet, Filter, Term};

/// What a dot is grouped as. An entity with dates is an entity here ([`Dot::both`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Entity,
    Event,
    Other,
    /// Named in some note, with no note of its own.
    Nameless,
}

impl Kind {
    pub fn heading(self) -> &'static str {
        match self {
            Kind::Entity => "Entities",
            Kind::Event => "Events",
            Kind::Other => "Other notes",
            Kind::Nameless => "No note yet",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Kind::Entity => "entity",
            Kind::Event => "event",
            Kind::Other => "note",
            Kind::Nameless => "no note yet",
        }
    }

    /// How many a group shows before "N more".
    pub fn cap(self) -> usize {
        match self {
            Kind::Entity => 12,
            Kind::Event => 8,
            Kind::Other => 5,
            Kind::Nameless => 3,
        }
    }

    pub fn css(self) -> &'static str {
        match self {
            Kind::Entity => "en",
            Kind::Event => "ev",
            Kind::Other => "lo",
            Kind::Nameless => "no",
        }
    }
}

/// A note, or a name with no note yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Dot {
    /// The note's id, or `name:` and the folded name.
    pub key: String,
    /// The note, if it is one.
    pub note: Option<String>,
    pub title: String,
    pub kind: Kind,
    /// An entity with dates of its own.
    pub both: bool,
    pub color: Option<String>,
    /// When it happens, as its time field says it.
    pub when: Option<String>,
    pub tags: Vec<String>,
    /// How many scenes have it on their card; excluded and cut ones apart.
    pub scenes: usize,
    pub aside: usize,
    /// Chapters and scenes its text mentions, by title.
    pub chapters: Vec<String>,
    /// How many notes name it, with either sign.
    pub named_by: usize,
    /// What the map places it by, oldest first.
    pub age: usize,
}

impl Dot {
    fn holds(&self, term: &Term) -> bool {
        match term {
            Term::Facet(Facet::Entity) => self.kind == Kind::Entity,
            Term::Facet(Facet::Event) => self.kind == Kind::Event || self.both,
            Term::Facet(Facet::Lore) => self.kind == Kind::Other,
            Term::Tag(t) => {
                let want = fold_token(t);
                self.tags.iter().any(|tag| fold_token(tag) == want)
            }
        }
    }
}

/// A scene as the lists of what two notes share name it.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub id: String,
    pub title: String,
    pub place: Place,
    /// Its manuscript's colour, as the timeline draws it.
    pub tone: Option<usize>,
}

/// What joins two dots (`a` the lower index).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Join {
    /// Scenes with both on the card, in reading order: indexes of [`Web::scenes`].
    pub scenes: Vec<usize>,
    /// Excluded and cut ones: listed, never counted, never a join by themselves.
    pub aside: Vec<usize>,
    /// Events naming both, in the order events are listed: indexes of [`Web::dots`].
    pub events: Vec<usize>,
    /// Who names whom with `$`, and with `@`.
    pub refs: Vec<(usize, usize)>,
    pub mentions: Vec<(usize, usize)>,
}

/// How a join is drawn: only its strongest kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stroke {
    /// `@`: dotted.
    Mention,
    /// `$`: thin.
    Ref,
    /// One scene or event together, a few, many.
    One,
    Few,
    Many,
}

impl Stroke {
    pub const ALL: [Stroke; 5] = [Stroke::Mention, Stroke::Ref, Stroke::One, Stroke::Few, Stroke::Many];

    pub fn css(self) -> &'static str {
        match self {
            Stroke::Mention => "cn-mn",
            Stroke::Ref => "cn-rf",
            Stroke::One => "cn-t1",
            Stroke::Few => "cn-t2",
            Stroke::Many => "cn-t3",
        }
    }
}

impl Join {
    pub fn together(&self) -> usize {
        self.scenes.len() + self.events.len()
    }

    fn joins(&self) -> bool {
        self.together() + self.refs.len() + self.mentions.len() > 0
    }

    /// What a long group keeps first.
    pub fn strength(&self) -> usize {
        self.scenes.len() * 3 + self.events.len() * 2 + self.refs.len() * 2 + self.mentions.len()
    }

    pub fn stroke(&self) -> Stroke {
        match self.together() {
            0 if self.refs.is_empty() => Stroke::Mention,
            0 => Stroke::Ref,
            1 => Stroke::One,
            2..=4 => Stroke::Few,
            _ => Stroke::Many,
        }
    }
}

/// Everything, once per change of the project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Web {
    /// In the order groups list them: events by date, everything else as the binder has
    /// it, then the names with no note, A to Z.
    pub dots: Vec<Dot>,
    pub scenes: Vec<Scene>,
    joins: HashMap<(usize, usize), Join>,
    /// Who each dot is joined to, in the order of `dots`.
    near: Vec<Vec<usize>>,
    by_key: HashMap<String, usize>,
}

pub struct Input<'a> {
    /// The notes that are no scenes, whatever their order.
    pub notes: &'a [Note],
    /// Notes filed inside a chapter, which the notes list leaves out.
    pub local: &'a [Note],
    /// Every node's place in the binder.
    pub order: &'a HashMap<String, usize>,
    /// Every node's place by when it was made.
    pub ages: &'a HashMap<String, usize>,
    pub scenes: &'a [SceneLine],
    /// The manuscripts in binder order, by root.
    pub manuscripts: &'a [(String, String)],
    /// Where the timeline draws each event, and the words for when each note happens.
    pub starts: &'a HashMap<String, i64>,
    pub when: &'a HashMap<String, String>,
}

const NAME: &str = "name:";

fn pair(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// A token as a name: `@Mother-Quill` stands for "Mother Quill".
fn spoken(token: &str) -> String {
    token.replace(['-', '_'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn web(input: &Input) -> Web {
    // The notes, in the order they are listed.
    let mut notes: Vec<&Note> = Vec::new();
    let mut seen = BTreeSet::new();
    for n in input.notes.iter().chain(input.local) {
        if seen.insert(n.id.as_str()) {
            notes.push(n);
        }
    }
    let kind = |n: &Note| match (n.is_entity, n.is_event()) {
        (true, _) => Kind::Entity,
        (_, true) => Kind::Event,
        _ => Kind::Other,
    };
    notes.sort_by_cached_key(|n| {
        let start = (kind(n) == Kind::Event).then(|| input.starts.get(&n.id).copied().unwrap_or(i64::MAX));
        (start, input.order.get(&n.id).copied().unwrap_or(usize::MAX), n.id.clone())
    });
    let mut dots: Vec<Dot> = notes
        .iter()
        .map(|n| Dot {
            key: n.id.clone(),
            note: Some(n.id.clone()),
            title: if n.title.trim().is_empty() { "Untitled".to_string() } else { n.title.clone() },
            kind: kind(n),
            both: n.is_entity && n.is_event(),
            color: n.color.clone(),
            when: input.when.get(&n.id).cloned(),
            tags: n.links.tags.clone(),
            scenes: 0,
            aside: 0,
            chapters: Vec::new(),
            named_by: 0,
            age: input.ages.get(&n.id).copied().unwrap_or(usize::MAX),
        })
        .collect();
    let by_id: HashMap<&str, usize> = notes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let by_title: HashMap<String, usize> =
        notes.iter().enumerate().rev().map(|(i, n)| (fold_token(&n.title), i)).collect();
    let scene_by_id: HashMap<&str, usize> = input.scenes.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    let scene_by_title: HashMap<String, usize> =
        input.scenes.iter().enumerate().rev().map(|(i, s)| (fold_token(&s.title), i)).collect();

    // The names that are no note's, each with one dot after the notes.
    enum To {
        Dot(usize),
        Scene(String),
        Name(String),
        Nothing,
    }
    let resolve = |link: &NoteLink| -> To {
        if let Some(id) = link.id.as_deref() {
            if let Some(&i) = by_id.get(id) {
                return To::Dot(i);
            }
            if let Some(&s) = scene_by_id.get(id) {
                return To::Scene(input.scenes[s].shown_title());
            }
            // A chapter with no card, or one that is gone and not derived again yet.
            if link.target == LinkTarget::Chapter {
                return To::Scene(spoken(&link.text));
            }
        }
        let name = fold_token(&link.text);
        match (name.is_empty(), by_title.get(&name), scene_by_title.get(&name)) {
            (true, ..) => To::Nothing,
            (_, Some(&i), _) => To::Dot(i),
            (_, _, Some(&s)) => To::Scene(input.scenes[s].shown_title()),
            _ => To::Name(name),
        }
    };
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for n in &notes {
        for link in n.links.refs.iter().chain(&n.links.mentions) {
            if let To::Name(name) = resolve(link) {
                names.entry(name).or_insert_with(|| spoken(&link.text));
            }
        }
    }
    let name_at: HashMap<String, usize> =
        names.keys().enumerate().map(|(i, name)| (name.clone(), notes.len() + i)).collect();
    dots.extend(names.into_iter().map(|(name, title)| Dot {
        key: format!("{NAME}{name}"),
        note: None,
        title,
        kind: Kind::Nameless,
        both: false,
        color: None,
        when: None,
        tags: Vec::new(),
        scenes: 0,
        aside: 0,
        chapters: Vec::new(),
        named_by: 0,
        age: usize::MAX,
    }));

    let mut joins: HashMap<(usize, usize), Join> = HashMap::new();
    let mut naming: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (from, n) in notes.iter().enumerate() {
        let mut named: Vec<usize> = Vec::new();
        for (links, with_ref) in [(&n.links.refs, true), (&n.links.mentions, false)] {
            for link in links {
                let to = match resolve(link) {
                    To::Dot(i) => i,
                    To::Name(name) => name_at[&name],
                    To::Scene(title) => {
                        if !dots[from].chapters.contains(&title) {
                            dots[from].chapters.push(title);
                        }
                        continue;
                    }
                    To::Nothing => continue,
                };
                if to == from {
                    continue;
                }
                let join = joins.entry(pair(from, to)).or_default();
                let list = if with_ref { &mut join.refs } else { &mut join.mentions };
                if !list.contains(&(from, to)) {
                    list.push((from, to));
                }
                naming.insert((from, to));
                if with_ref && !named.contains(&to) {
                    named.push(to);
                }
            }
        }
        if n.is_event() {
            for (i, &a) in named.iter().enumerate() {
                for &b in &named[i + 1..] {
                    joins.entry(pair(a, b)).or_default().events.push(from);
                }
            }
        }
    }
    for (_, to) in naming {
        dots[to].named_by += 1;
    }

    let mut scenes = Vec::with_capacity(input.scenes.len());
    let mut asides: Vec<((usize, usize), usize)> = Vec::new();
    for (at, s) in input.scenes.iter().enumerate() {
        let tone = s.manuscript.as_ref().and_then(|m| input.manuscripts.iter().position(|(id, _)| id == m));
        scenes.push(Scene { id: s.id.clone(), title: s.shown_title(), place: s.place, tone: tone.map(|t| t % TONES) });
        let on_card: BTreeSet<usize> = s
            .pov_id
            .iter()
            .chain(&s.setting)
            .chain(&s.cast)
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        let counts = s.place == Place::Included;
        for &a in &on_card {
            if counts {
                dots[a].scenes += 1;
            } else {
                dots[a].aside += 1;
            }
            for &b in on_card.range(a + 1..) {
                if counts {
                    joins.entry((a, b)).or_default().scenes.push(at);
                } else {
                    asides.push(((a, b), at));
                }
            }
        }
    }
    for (who, at) in asides {
        if let Some(join) = joins.get_mut(&who) {
            join.aside.push(at);
        }
    }

    let mut near = vec![Vec::new(); dots.len()];
    for &(a, b) in joins.keys() {
        near[a].push(b);
        near[b].push(a);
    }
    near.iter_mut().for_each(|n: &mut Vec<usize>| n.sort_unstable());
    let by_key = dots.iter().enumerate().map(|(i, d)| (d.key.clone(), i)).collect();
    debug_assert!(joins.values().all(Join::joins));
    Web { dots, scenes, joins, near, by_key }
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What two dots share, listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shared {
    /// Counted, then those excluded and cut.
    pub scenes: Vec<Scene>,
    pub scenes_counted: usize,
    /// (note id, title).
    pub events: Vec<(String, String)>,
    /// "Ines Varga names The Crown with $".
    pub lines: Vec<String>,
}

/// A dot by itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub joined: usize,
    pub scenes: usize,
    /// Of those joined, how many the filter leaves out.
    pub hidden: usize,
    pub chapters: Vec<String>,
    pub tags: Vec<String>,
}

/// One list of loose ends: who, and what is said beside the name.
pub type Loose = Vec<(usize, String)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LooseEnds {
    /// Names with no note, most named first.
    pub nameless: Loose,
    /// Notes nothing is joined to and no scene card has.
    pub alone: Loose,
    /// Entities some note names, on no card of a scene that counts.
    pub unseen: Loose,
}

impl LooseEnds {
    pub fn count(&self) -> usize {
        self.nameless.len() + self.alone.len() + self.unseen.len()
    }
}

impl Web {
    pub fn dot(&self, i: usize) -> &Dot {
        &self.dots[i]
    }

    pub fn join(&self, a: usize, b: usize) -> Option<&Join> {
        self.joins.get(&pair(a, b))
    }

    pub fn near(&self, i: usize) -> &[usize] {
        &self.near[i]
    }

    /// Who `key` is now. A name that has got a note since is that note.
    pub fn find(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied().or_else(|| {
            let name = key.strip_prefix(NAME)?;
            self.dots.iter().position(|d| fold_token(&d.title) == name)
        })
    }

    /// Where the page starts with nothing to go by: the entity joined to the most, else
    /// the note.
    pub fn busiest(&self) -> Option<usize> {
        let most = |only: Option<Kind>| {
            (0..self.dots.len())
                .filter(|&i| self.dots[i].note.is_some() && only.is_none_or(|k| self.dots[i].kind == k))
                .max_by_key(|&i| (self.near[i].len(), std::cmp::Reverse(i)))
        };
        most(Some(Kind::Entity)).filter(|&i| !self.near[i].is_empty()).or_else(|| most(None))
    }

    /// Which dots the notes filter keeps. A name with no note holds nothing a chip asks
    /// for, not even that it lacks a tag: any filter leaves it out.
    pub fn kept(&self, filter: &Filter) -> Vec<bool> {
        self.dots
            .iter()
            .map(|d| filter.is_empty() || (d.note.is_some() && filter.matches_by(|t| d.holds(t))))
            .collect()
    }

    /// "4 scenes", "Y.T. 3", "$", "@": how `i` is joined to `to`, beside its name.
    pub fn how(&self, to: usize, i: usize) -> String {
        let (dot, Some(join)) = (self.dot(i), self.join(to, i)) else { return String::new() };
        if dot.kind == Kind::Event
            && !join.refs.is_empty()
            && let Some(when) = &dot.when
        {
            return when.clone();
        }
        if !join.scenes.is_empty() {
            count(join.scenes.len(), "scene", "scenes")
        } else if !join.events.is_empty() {
            count(join.events.len(), "event", "events")
        } else if !join.refs.is_empty() {
            "$".to_string()
        } else {
            "@".to_string()
        }
    }

    /// The same in full, for a screen reader.
    pub fn said(&self, to: usize, i: usize) -> String {
        let (dot, middle) = (self.dot(i), self.dot(to));
        let mut how = Vec::new();
        if let Some(join) = self.join(to, i) {
            if !join.scenes.is_empty() {
                how.push(count(join.scenes.len(), "scene", "scenes"));
            }
            if !join.events.is_empty() {
                how.push(count(join.events.len(), "event", "events"));
            }
            if !join.refs.is_empty() {
                how.push("named with $".to_string());
            }
            if !join.mentions.is_empty() {
                how.push("mentioned with @".to_string());
            }
        }
        let when = dot.when.as_ref().filter(|_| dot.kind == Kind::Event).map(|w| format!(", {w}")).unwrap_or_default();
        format!("{}, {}{when}: {} with {}", dot.title, dot.kind.word(), how.join(", "), middle.title)
    }

    pub fn shared(&self, a: usize, b: usize) -> Shared {
        let Some(join) = self.join(a, b) else { return Shared::default() };
        let say = |list: &[(usize, usize)], verb: &str, sign: &str| {
            list.iter()
                .map(|&(from, to)| format!("{} {verb} {} with {sign}", self.dot(from).title, self.dot(to).title))
                .collect::<Vec<_>>()
        };
        let mut lines = say(&join.refs, "names", "$");
        lines.extend(say(&join.mentions, "mentions", "@"));
        Shared {
            scenes: join.scenes.iter().chain(&join.aside).map(|&s| self.scenes[s].clone()).collect(),
            scenes_counted: join.scenes.len(),
            events: join.events.iter().map(|&e| (self.dots[e].key.clone(), self.dots[e].title.clone())).collect(),
            lines,
        }
    }

    pub fn about(&self, i: usize, kept: &[bool]) -> About {
        let dot = self.dot(i);
        About {
            joined: self.near[i].len(),
            scenes: dot.scenes,
            hidden: self.near[i].iter().filter(|&&n| !kept[n]).count(),
            chapters: dot.chapters.clone(),
            tags: dot.tags.clone(),
        }
    }

    pub fn loose_ends(&self, kept: &[bool]) -> LooseEnds {
        let mut out = LooseEnds::default();
        for (i, dot) in self.dots.iter().enumerate().filter(|(i, _)| kept[*i]) {
            let notes = count(dot.named_by, "note", "notes");
            if dot.kind == Kind::Nameless {
                out.nameless.push((i, format!("in {notes}")));
            } else if self.near[i].is_empty() && dot.scenes + dot.aside == 0 && dot.chapters.is_empty() {
                out.alone.push((i, dot.kind.word().to_string()));
            } else if dot.kind == Kind::Entity && dot.scenes == 0 && dot.named_by > 0 {
                out.unseen.push((i, notes));
            }
        }
        let often = |list: &mut Loose| list.sort_by_key(|&(i, _)| std::cmp::Reverse(self.dots[i].named_by));
        often(&mut out.nameless);
        often(&mut out.unseen);
        out
    }

    /// "Go to a note": names starting with what is typed, then names with a word that
    /// does, then names it is anywhere in.
    pub fn search(&self, typed: &str, most: usize) -> Vec<usize> {
        let want = fold_token(typed);
        if want.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(usize, usize)> = self
            .dots
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let name = fold_token(&d.title);
                let rank = if name.starts_with(&want) {
                    0
                } else if name.contains(&format!(" {want}")) {
                    1
                } else if name.contains(&want) {
                    2
                } else {
                    return None;
                };
                Some((rank, i))
            })
            .collect();
        found.sort_unstable();
        found.into_iter().take(most).map(|(_, i)| i).collect()
    }
}

// ── One note in the middle ───────────────────────────────────────────────────

/// What the author has done to the picture round the middle note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub center: usize,
    pub selected: Option<usize>,
    /// Groups shown whole.
    pub whole: BTreeSet<Kind>,
    /// Names unfolded, by index.
    pub unfolded: BTreeSet<usize>,
}

/// How many an unfolded name lists.
pub const UNFOLDS: usize = 6;

/// A name joined to the middle one.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub dot: usize,
    pub stroke: Stroke,
    pub selected: bool,
    /// Something else is selected, and this is not joined to it.
    pub away: bool,
    /// What it is joined to that the middle one is not.
    pub others: usize,
    /// Those, once unfolded: the first [`UNFOLDS`].
    pub open: Option<Vec<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub total: usize,
    pub entries: Vec<Entry>,
    /// Left out for want of room.
    pub more: usize,
    /// Shown whole because the author asked, and can be shortened again.
    pub shortens: bool,
}

/// The groups round `ask.center`, in the order they are read.
pub fn around(web: &Web, kept: &[bool], ask: &Ask) -> Vec<Group> {
    let center = ask.center;
    let joined: Vec<usize> = web.near(center).iter().copied().filter(|&i| kept[i]).collect();
    let selected = ask.selected.filter(|s| joined.contains(s));
    let entry = |dot: usize| {
        let others: Vec<usize> = web
            .near(dot)
            .iter()
            .copied()
            .filter(|&o| o != center && kept[o] && web.join(center, o).is_none())
            .collect();
        Entry {
            dot,
            stroke: web.join(center, dot).map_or(Stroke::Mention, Join::stroke),
            selected: selected == Some(dot),
            away: selected.is_some_and(|s| s != dot && web.join(s, dot).is_none()),
            others: others.len(),
            open: ask.unfolded.contains(&dot).then(|| others.into_iter().take(UNFOLDS).collect()),
        }
    };
    [Kind::Entity, Kind::Event, Kind::Other, Kind::Nameless]
        .into_iter()
        .filter_map(|kind| {
            let all: Vec<usize> = joined.iter().copied().filter(|&i| web.dot(i).kind == kind).collect();
            let total = all.len();
            // One more than the cap is shown: "1 more" would take its place.
            let long = total > kind.cap() + 1;
            let whole = ask.whole.contains(&kind);
            let shown = if long && !whole {
                let mut best = all.clone();
                best.sort_by_key(|&i| {
                    let strength = web.join(center, i).map_or(0, Join::strength);
                    (selected != Some(i), std::cmp::Reverse(strength), i)
                });
                best.truncate(kind.cap());
                all.into_iter().filter(|i| best.contains(i)).collect()
            } else {
                all
            };
            (total > 0).then(|| Group {
                kind,
                total,
                more: total - shown.len(),
                entries: shown.into_iter().map(entry).collect(),
                shortens: long && whole,
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "connections_tests.rs"]
pub(super) mod tests;
