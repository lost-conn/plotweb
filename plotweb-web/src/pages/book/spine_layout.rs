//! The phone's timeline: a list read top to bottom, by date.
//!
//! `design/07-timeline-mockup.html`, "On a phone": a heading per year, a line saying how
//! many years pass when nothing happens in them, and scenes and events in the order they
//! happen, an event inside another a step in. What there is, and where on the axis, is the
//! wide drawing's own [`Story`]; this only puts it in order and in words, so the two can
//! never disagree. Pure, host-tested; `panes::timeline_spine` draws it.
//!
//! A note placed only against an event ("after the siege") has no date to sort by: it is
//! listed right beside that event, or with the rest of what waits for a date when the
//! event is not in the list.

use plotweb_common::{Calendar, fold_token};

use super::timeline_layout::Place;
use super::timeline_rows::{Event, Loose, Scene, Story};

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// "1206", over everything that starts in it.
    Year(String),
    /// "Three years pass".
    Gap(String),
    Event(Entry),
    Scene(Entry),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    pub id: String,
    pub title: String,
    /// What the heading above does not already say ("Mar 3", "until 1209"), and for a
    /// scene which manuscript it is in.
    pub detail: String,
    /// How the span rule drew an event, or an excluded scene's place.
    pub note: String,
    /// The spoken name of a scene.
    pub aria: String,
    pub tone: Option<usize>,
    pub depth: usize,
    /// `is-fuzzy is-muted is-excluded is-cut`.
    pub class: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct List {
    pub lines: Vec<Line>,
    pub loose: Vec<Loose>,
}

/// `when` under the heading `year`, without repeating it.
fn under(year: &str, when: &str, unit: &str) -> String {
    let (about, rest) = match when.strip_prefix('~') {
        Some(rest) => (true, rest),
        None => (false, when),
    };
    // "1206" is not the start of "12060".
    let Some(rest) = rest.strip_prefix(year).filter(|r| !r.starts_with(|c: char| c.is_alphanumeric())) else {
        return when.to_string();
    };
    let rest = rest.trim_start_matches([' ', ',']);
    let said = match rest.strip_prefix('\u{2013}').or_else(|| rest.strip_prefix("to ")) {
        Some(end) if end.trim().is_empty() => "from this ".to_string() + unit + " on",
        Some(end) => format!("until {}", end.trim()),
        None if rest.is_empty() => format!("this {unit}"),
        None => rest.to_string(),
    };
    if about { format!("about {said}") } else { said }
}

fn count_word(n: i64) -> String {
    const WORDS: [&str; 5] = ["Two", "Three", "Four", "Five", "Six"];
    usize::try_from(n - 2).ok().and_then(|i| WORDS.get(i)).map_or(n.to_string(), |w| w.to_string())
}

fn classes(flags: &[(bool, &str)]) -> String {
    flags.iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect::<Vec<_>>().join(" ")
}

/// The list, of the whole story or of one manuscript: its scenes, and the events that
/// overlap them.
pub fn list(story: &Story, calendar: &Calendar, only: Option<&str>) -> List {
    let stretch = only.and_then(|m| story.manuscripts.iter().find(|r| r.id.as_deref() == Some(m))?.extent);
    let several = story.manuscripts.len() > 1;
    let unit = calendar.precision_name(0).to_lowercase();
    let year_of = |tick: i64| {
        let n = calendar.index_at(0, tick);
        (n, calendar.format_point(&plotweb_common::TimePoint { tick: calendar.start_tick(0, n), precision: 0 }))
    };

    let event = |e: &Event| {
        Line::Event(Entry {
            id: e.id.clone(),
            title: e.title.clone(),
            detail: under(&year_of(e.start).1, &e.when, &unit),
            note: e.rule_note(),
            depth: e.depth,
            class: classes(&[(e.fuzzy, "is-fuzzy"), (e.muted, "is-muted")]),
            ..Entry::default()
        })
    };
    let scene = |s: &Scene| {
        let title = |id: &str| story.manuscripts.iter().find(|m| m.id.as_deref() == Some(id)).map(|m| m.title.clone());
        let mut detail = vec![under(&year_of(s.start).1, &s.when, &unit)];
        if only.is_none() && several {
            detail.extend(s.row.as_deref().and_then(title));
        }
        Line::Scene(Entry {
            id: s.id.clone(),
            title: s.title.clone(),
            detail: detail.join(" \u{b7} "),
            note: match s.place {
                Place::Included => String::new(),
                Place::Excluded => "excluded".to_string(),
                Place::Cut => "cut: not in a manuscript".to_string(),
            },
            aria: s.tip.clone(),
            tone: s.tone,
            class: classes(&[
                (s.fuzzy, "is-fuzzy"),
                (s.place == Place::Excluded, "is-excluded"),
                (s.place == Place::Cut, "is-cut"),
            ]),
            ..Entry::default()
        })
    };

    // By start; at one moment, scenes placed before it, then events (outermost first),
    // then the scenes that happen in them.
    let mut dated: Vec<((i64, u8, usize, String), &str, Line)> = Vec::new();
    for e in story.events.values() {
        let end = e.end.unwrap_or(i64::MAX);
        if stretch.is_none_or(|(a, b)| e.start <= b && end >= a) && (only.is_none() || stretch.is_some()) {
            dated.push(((e.start, 1, e.depth, fold_token(&e.title)), &e.id, event(e)));
        }
    }
    for (order, s) in story.scenes.iter().enumerate() {
        if only.is_none() || s.row.as_deref() == only {
            let bias = if s.before { 0 } else { 2 };
            dated.push(((s.start, bias, order, String::new()), &s.id, scene(s)));
        }
    }
    dated.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = List::default();
    // The notes placed right before or after `target`, one step in as it is.
    let beside = |target: &str, before: bool, depth: usize| -> Vec<Line> {
        let placed = |l: &&Loose| l.beside.as_ref().is_some_and(|(t, b)| t == target && *b == before);
        let line = |l: &Loose| {
            Line::Event(Entry {
                id: l.id.clone(),
                title: l.title.clone(),
                detail: l.why.clone(),
                depth,
                class: "is-fuzzy".to_string(),
                ..Entry::default()
            })
        };
        story.loose.iter().filter(placed).map(line).collect()
    };
    let mut at: Option<i64> = None;
    for ((start, ..), id, line) in dated.iter() {
        let (n, label) = year_of(*start);
        if at != Some(n) {
            if let Some(gap) = at.map(|was| n - was).filter(|gap| *gap > 1) {
                out.lines.push(Line::Gap(format!("{} {unit}s pass", count_word(gap))));
            }
            out.lines.push(Line::Year(label));
            at = Some(n);
        }
        let depth = if let Line::Event(e) = line { e.depth } else { 0 };
        out.lines.extend(beside(id, true, depth));
        out.lines.push(line.clone());
        out.lines.extend(beside(id, false, depth));
    }
    let listed = |l: &&Loose| {
        l.beside.as_ref().is_some_and(|(target, _)| dated.iter().any(|(_, id, _)| id == target))
    };
    out.loose = story.loose.iter().filter(|l| !listed(l)).cloned().collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::notes_filter::Filter;
    use super::super::timeline_layout::{LaneOrder, SceneInput};
    use super::super::timeline_rows::{self as tr, Input};
    use crate::scenes_model::SceneLine;
    use plotweb_common::{Note, NoteLinks, RelativeTime, SpanRule, TimeRelation, TimeSpan};

    fn when(text: &str) -> TimeSpan {
        let cal = Calendar::default();
        let (text, approximate) = text.strip_prefix('~').map_or((text, false), |t| (t, true));
        let (from, to) = text.split_once("..").map_or((text, None), |(a, b)| (a, Some(b)));
        TimeSpan {
            end: to.map(|t| cal.parse_point(t).unwrap()),
            approximate,
            ..TimeSpan::at(cal.parse_point(from).unwrap())
        }
    }

    fn event(id: &str, span: &str, parent: Option<&str>) -> Note {
        Note {
            id: id.into(),
            book_id: "b".into(),
            title: id.into(),
            content: String::new(),
            color: None,
            created_at: String::new(),
            updated_at: String::new(),
            span: (!span.is_empty()).then(|| when(span)),
            relative: None,
            is_entity: false,
            event_parent: parent.map(str::to_string),
            pinned: false,
            links: NoteLinks::default(),
        }
    }

    fn beside(id: &str, relation: TimeRelation, target: &str) -> Note {
        Note { relative: Some(RelativeTime { relation, note_id: target.into() }), ..event(id, "", None) }
    }

    fn scene(id: &str, ms: &str, span: &str) -> SceneLine {
        SceneLine {
            id: id.into(),
            title: id.into(),
            manuscript: Some(ms.into()),
            place: Place::Included,
            label: "Chapter".into(),
            place_label: "Chapter".into(),
            span: Some(when(span)),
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

    fn listed(notes: &[Note], scenes: &[SceneLine], only: Option<&str>) -> List {
        let manuscripts = [("m1".to_string(), "Harbor".to_string()), ("m2".to_string(), "Winter".to_string())];
        let cal = Calendar::default();
        let story = tr::story(&Input {
            notes,
            filter: &Filter::default(),
            calendar: &cal,
            order: LaneOrder::default(),
            rule: SpanRule::Fit,
            scenes: SceneInput { scenes, manuscripts: &manuscripts, unread: false, only: None },
        });
        list(&story, &cal, only)
    }

    /// `= 1206`, `… Three years pass`, `id: detail`, indented by depth.
    fn said(l: &List) -> Vec<String> {
        l.lines
            .iter()
            .map(|l| match l {
                Line::Year(y) => format!("= {y}"),
                Line::Gap(g) => format!("\u{2026} {g}"),
                Line::Event(e) | Line::Scene(e) => format!("{}{}: {}", "  ".repeat(e.depth), e.id, e.detail),
            })
            .collect()
    }

    #[test]
    fn it_reads_by_date_under_a_heading_per_year_and_says_when_years_pass() {
        let notes = [event("siege", "1206..1207", None), event("breach", "1207", Some("siege")), event("fair", "~1215", None)];
        let scenes = [scene("dawn", "m1", "1206 Mar 3"), scene("snow", "m2", "1210 Jan 2")];
        assert_eq!(
            said(&listed(&notes, &scenes, None)),
            [
                "= 1206",
                "siege: until 1207",
                "dawn: Mar 3 \u{b7} Harbor",
                "= 1207",
                "  breach: this year",
                "\u{2026} Three years pass",
                "= 1210",
                "snow: Jan 2 \u{b7} Winter",
                "\u{2026} Five years pass",
                "= 1215",
                "fair: about this year",
            ]
        );
    }

    #[test]
    fn one_manuscript_lists_its_scenes_and_the_events_around_them() {
        let notes = [event("siege", "1206..1207", None), event("fair", "1215", None)];
        let scenes = [scene("dawn", "m1", "1206 Mar 3"), scene("snow", "m2", "1210 Jan 2")];
        assert_eq!(said(&listed(&notes, &scenes, Some("m1"))), ["= 1206", "siege: until 1207", "dawn: Mar 3"]);
        // One with nothing dated lists nothing, never everything.
        assert!(listed(&notes, &scenes[..1], Some("m2")).lines.is_empty());
    }

    #[test]
    fn a_note_placed_against_an_event_is_beside_it_and_the_rest_wait() {
        let notes = [
            event("siege", "1206", None),
            beside("truce", TimeRelation::After, "siege"),
            beside("muster", TimeRelation::Before, "siege"),
            beside("lost", TimeRelation::After, "truce"),
        ];
        let l = listed(&notes, &[], None);
        assert_eq!(said(&l), ["= 1206", "muster: before siege", "siege: this year", "truce: after siege"]);
        assert_eq!(l.loose.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["lost"]);
    }

    #[test]
    fn a_scene_before_an_event_is_above_it() {
        let notes = [event("siege", "1206", None)];
        let eve = SceneLine {
            span: None,
            relative: Some(RelativeTime { relation: TimeRelation::Before, note_id: "siege".into() }),
            ..scene("eve", "m1", "1206")
        };
        let l = listed(&notes, &[eve, scene("day", "m1", "1206")], None);
        assert_eq!(said(&l)[1..], ["eve: before siege", "siege: this year", "day: this year"]);
    }

    #[test]
    fn a_heading_is_only_taken_off_a_date_it_is_the_whole_first_part_of() {
        assert_eq!(under("120", "1206", "year"), "1206");
        assert_eq!(under("1206", "1206 Mar 3 \u{2013} 1207", "year"), "Mar 3 \u{2013} 1207");
        assert_eq!(under("1206", "1206 \u{2013}", "year"), "from this year on");
    }

    #[test]
    fn nothing_dated_is_an_empty_list() {
        assert!(listed(&[], &[], None).lines.is_empty());
    }
}
