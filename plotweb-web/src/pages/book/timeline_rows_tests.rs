use std::collections::BTreeSet;

use super::*;
use crate::pages::book::notes_filter::{ChipState, Facet, Term};
use crate::scenes_model::SceneLine;
use plotweb_common::{
    LinkTarget, NoteLink, NoteLinks, RelativeTime, TimeRelation, TimeSpan, TICKS_PER_BASE_UNIT as YEAR,
};

const W: f32 = 1000.0;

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
        links: NoteLinks::default(),
    }
}

fn entity(id: &str) -> Note {
    Note { is_entity: true, ..note(id) }
}

fn refs(ids: &[&str]) -> NoteLinks {
    let link = |i: &&str| NoteLink { text: i.to_string(), target: LinkTarget::Note, id: Some(i.to_string()) };
    NoteLinks { refs: ids.iter().map(link).collect(), ..Default::default() }
}

fn at(text: &str) -> TimeSpan {
    TimeSpan::at(Calendar::default().parse_point(text).unwrap())
}

fn spanned(id: &str, from: i64, to: i64, who: &[&str]) -> Note {
    let span = TimeSpan {
        start: TimePoint::base_unit(from),
        end: Some(TimePoint::base_unit(to)),
        approximate: false,
        open_ended: false,
    };
    Note { span: Some(span), links: refs(who), ..note(id) }
}

fn event(id: &str, year: i64, who: &[&str]) -> Note {
    Note { span: Some(TimeSpan::at(TimePoint::base_unit(year))), links: refs(who), ..note(id) }
}

fn inside(mut n: Note, parent: &str) -> Note {
    n.event_parent = Some(parent.to_string());
    n
}

fn scene(id: &str, ms: Option<&str>, place: Place, when: Option<&str>) -> SceneLine {
    SceneLine {
        id: id.to_string(),
        title: id.to_string(),
        manuscript: ms.map(str::to_string),
        place,
        label: "Chapter".to_string(),
        place_label: "Chapter".to_string(),
        span: when.map(at),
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

fn dated(id: &str, when: &str) -> SceneLine {
    scene(id, Some("m1"), Place::Included, Some(when))
}

fn after(note_id: &str) -> Option<RelativeTime> {
    Some(RelativeTime { relation: TimeRelation::After, note_id: note_id.into() })
}

/// What a test varies; everything else is the page as it opens.
struct Book<'a> {
    notes: &'a [Note],
    scenes: &'a [SceneLine],
    filter: Filter,
    rule: SpanRule,
    unread: bool,
    only: Option<BTreeSet<String>>,
    order: LaneOrder,
}

fn book<'a>(notes: &'a [Note], scenes: &'a [SceneLine]) -> Book<'a> {
    Book {
        notes,
        scenes,
        filter: Filter::default(),
        rule: SpanRule::Fit,
        unread: false,
        only: None,
        order: LaneOrder::FirstAppearance,
    }
}

impl Book<'_> {
    fn story(&self) -> Story {
        let ms = [("m1".to_string(), "The Salt Road".to_string()), ("m2".to_string(), "Tidewater".to_string())];
        story(&Input {
            notes: self.notes,
            filter: &self.filter,
            calendar: &Calendar::default(),
            order: self.order,
            rule: self.rule,
            scenes: SceneInput {
                scenes: self.scenes,
                manuscripts: &ms,
                unread: self.unread,
                only: self.only.as_ref(),
            },
        })
    }

    fn draw(&self) -> Drawing {
        let s = self.story();
        whole(&s, None)
    }
}

fn whole(s: &Story, follow: Option<&str>) -> Drawing {
    draw(s, &Calendar::default(), s.full, W, follow)
}

fn item<'a>(row: &'a Row, key: &str) -> &'a Item {
    row.items.iter().find(|i| i.key == key).unwrap_or_else(|| panic!("no {key} in {:?}", keys(row)))
}

fn keys(row: &Row) -> Vec<&str> {
    row.items.iter().map(|i| i.key.as_str()).collect()
}

fn events(d: &Drawing) -> &Row {
    d.events.as_ref().expect("no events row")
}

fn has(i: &Item, class: &str) -> bool {
    i.class.split(' ').any(|c| c == class)
}

fn ids(e: &[Entity]) -> Vec<&str> {
    e.iter().map(|e| e.id.as_str()).collect()
}

/// The siege (1206 to 1207) holds the breach (1207 to 1209), which runs past it; the
/// parley (1206) overlaps the siege without being in it.
fn siege_book() -> Vec<Note> {
    vec![
        entity("Vess"),
        entity("Corin"),
        spanned("siege", 1206, 1207, &["Corin", "Vess"]),
        inside(spanned("breach", 1207, 1209, &["Corin"]), "siege"),
        event("parley", 1206, &["Vess"]),
    ]
}

// ── The window ──

#[test]
fn the_whole_story_shows_until_a_window_is_asked_for_and_nonsense_reads_as_none() {
    let notes = [event("flood", 1204, &[]), event("siege", 1210, &[])];
    let s = book(&notes, &[]).story();
    assert!(s.full.0 < (1204 * YEAR) as f64 && s.full.1 > (1211 * YEAR) as f64);
    assert_eq!(s.window(None), s.full);
    assert_eq!(s.window(Some((f64::NAN, 1.0))), s.full);
    assert_eq!(s.window(Some((5.0, 5.0))), s.full);
}

#[test]
fn zooming_keeps_the_time_under_the_pointer_and_stops_at_both_ends() {
    let notes = [event("flood", 1204, &[]), event("siege", 1210, &[])];
    let s = book(&notes, &[]).story();
    let win = s.zoom(s.full, 0.5, 0.25);
    let under = |w: Window| w.0 + (w.1 - w.0) * 0.25;
    assert!((under(win) - under(s.full)).abs() < 1.0);
    let mut win = s.full;
    for _ in 0..200 {
        win = s.zoom(win, 0.5, 0.5);
    }
    assert!((win.1 - win.0 - s.min).abs() < 1.0);
    for _ in 0..200 {
        win = s.zoom(win, 2.0, 0.5);
    }
    assert!(win.1 - win.0 <= (s.full.1 - s.full.0) * 1.15 + 1.0);
}

#[test]
fn panning_keeps_the_width_and_never_loses_the_story() {
    let notes = [event("flood", 1204, &[]), event("siege", 1210, &[])];
    let s = book(&notes, &[]).story();
    let mut win = s.zoom(s.full, 0.2, 0.5);
    let width = win.1 - win.0;
    for _ in 0..100 {
        win = s.pan(win, 0.5);
    }
    assert!((win.1 - win.0 - width).abs() < 1.0);
    assert!(((win.0 + win.1) / 2.0 - s.full.1).abs() < 1.0, "the end of the story is the middle at most");
}

#[test]
fn a_birth_long_before_does_not_squeeze_the_story() {
    let mut old = entity("Vess");
    old.span = Some(at("1100"));
    let s = book(&[old, event("siege", 1210, &["Vess"])], &[]).story();
    assert!(s.full.0 > (1200 * YEAR) as f64);
    let row = &whole(&s, None).entities[0];
    let life = item(row, "l:Vess");
    assert!(life.x <= 0.0 && life.x + life.w >= W, "the life runs through the whole window");
}

#[test]
fn each_manuscript_with_a_date_gets_a_preset() {
    let mut scenes = vec![dated("dawn", "1206 Mar 4"), dated("dusk", "1206 Apr 9")];
    scenes.push(scene("prequel", Some("m2"), Place::Included, Some("1190 Jan 2")));
    let s = book(&[], &scenes).story();
    assert_eq!(s.presets.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Whole story", "The Salt Road", "Tidewater"]);
    let near = s.window(Some(s.presets[1].window));
    assert!(s.shows(near, &s.presets[1]) && !s.shows(near, &s.presets[0]));
    let d = draw(&s, &Calendar::default(), near, W, None);
    assert!(item(&d.manuscripts[0], "s:dawn").x > 0.0);
    assert!(d.manuscripts[1].items.iter().all(|i| i.kind != Kind::Scene), "the prequel is out of view");
}

#[test]
fn a_count_spreads_out_until_its_scenes_share_a_moment() {
    let scenes = [dated("a", "1206 Mar 4"), dated("b", "1206 Mar 9"), dated("c", "1206 Mar 9")];
    let s = book(&[], &scenes).story();
    let ids = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let win = s.spread(&ids(&["a", "b", "c"]), W).expect("they can be parted");
    assert!(win.1 - win.0 < (30 * YEAR / 365) as f64);
    assert_eq!(s.spread(&ids(&["b", "c"]), W), None, "one moment: a list instead");
}

#[test]
fn focusing_a_scene_moves_only_when_it_has_to() {
    let scenes = [dated("a", "1206 Mar 4"), dated("b", "1226 Mar 9")];
    let s = book(&[], &scenes).story();
    let cal = Calendar::default();
    let t = s.scene("b").unwrap().start;
    let win = s.focus(&cal, s.full, t);
    assert!(win.0 < t as f64 && (t as f64) < win.1 && win.1 - win.0 <= 1.21 * YEAR as f64);
    assert_eq!(s.focus(&cal, win, t), win);
}

// ── The ruler ──

fn labels(d: &Drawing) -> Vec<&str> {
    d.ruler.iter().map(|t| t.label.as_str()).filter(|l| !l.is_empty()).collect()
}

fn over(from: &str, to: &str) -> Drawing {
    let cal = Calendar::default();
    let t = |s: &str| cal.parse_point(s).unwrap().tick as f64;
    draw(&Story { full: (t(from), t(to)), min: 1.0, ..Default::default() }, &cal, (t(from), t(to)), W, None)
}

#[test]
fn the_ruler_is_as_fine_as_its_labels_have_room_for() {
    let years = over("1200", "1210");
    assert_eq!(years.level, 0);
    assert_eq!(labels(&years)[..2], ["1200", "1201"]);
    let months = over("1206", "1207");
    assert_eq!(months.level, 1);
    assert_eq!(labels(&months)[..3], ["1206", "Feb", "Mar"], "the year turns on its first month");
    assert!(months.ruler[0].major && !months.ruler[1].major);
    let days = over("1206 Mar 4", "1206 Mar 12");
    assert_eq!(days.level, 2);
    assert!(labels(&days)[0].contains("1206"), "inside one month, the first label says which");
}

#[test]
fn centuries_step_by_a_nice_number_and_no_label_overprints_another() {
    let d = over("1000", "1500");
    let l = labels(&d);
    assert!(l.len() > 4 && l.iter().all(|y| y.parse::<i64>().unwrap() % 50 == 0), "{l:?}");
    for (from, to) in [("1000", "1500"), ("1206", "1207"), ("1206 Jan", "1206 Mar"), ("1206 Mar 4", "1206 Mar 6")] {
        let d = over(from, to);
        assert!(!labels(&d).is_empty(), "{from}..{to} has no label");
        let mut end = f32::MIN;
        for t in d.ruler.iter().filter(|t| !t.label.is_empty()) {
            assert!(t.x >= end, "{t:?} overprints in {from}..{to}");
            end = t.x + text_w(&t.label);
            assert!(end <= W);
        }
    }
}

#[test]
fn a_drop_is_dated_as_finely_as_the_ruler_it_lands_on() {
    let cal = Calendar::default();
    let d = over("1200", "1210");
    let p = d.drop_at(&cal, 552.0);
    assert_eq!((p.precision, p.tick), (0, 1205 * YEAR));
    assert_eq!(d.drop_at(&cal, -50.0), d.drop_at(&cal, 0.0));
    let days = over("1206 Mar 4", "1206 Mar 12");
    assert_eq!(cal.format_point(&days.drop_at(&cal, 130.0)), cal.format_point(&cal.parse_point("1206 Mar 5").unwrap()));
}

#[test]
fn the_pointer_reads_a_date_and_an_age() {
    let cal = Calendar::default();
    let d = over("1200", "1210");
    let life = (1201 * YEAR, Some(1207 * YEAR));
    assert_eq!(d.age_at(&cal, life, 50.0), None, "not born");
    assert_eq!(d.age_at(&cal, life, 150.0).as_deref(), Some("born"));
    assert_eq!(d.age_at(&cal, life, 450.0).as_deref(), Some("age 3"));
    assert_eq!(d.age_at(&cal, life, 850.0), None, "dead");
    assert!(d.date_at(&cal, 450.0).contains("1204"));
}

// ── Events ──

#[test]
fn an_event_is_drawn_inside_the_one_it_belongs_to() {
    let d = book(&siege_book(), &[]).draw();
    let row = events(&d);
    let (siege, breach, held) = (item(row, "e:siege"), item(row, "e:breach"), item(row, "h:siege"));
    assert_eq!(breach.y - siege.y, EVENT_PITCH, "one line under it");
    assert!(held.x < breach.x && breach.x + breach.w < held.x + held.w && held.y + held.h > breach.y + breach.h);
    assert!(has(siege, "is-fitted") && has(breach, "depth-1"));
    // Overlapping is never nesting.
    let parley = item(row, "e:parley");
    assert!(has(parley, "depth-0") && (parley.y < held.y || parley.y >= held.y + held.h));
    // Boxes lie under every bar.
    let first_bar = row.items.iter().position(|i| i.kind == Kind::Event).unwrap();
    assert!(row.items[first_bar..].iter().all(|i| i.kind == Kind::Event));
}

#[test]
fn the_span_rule_decides_what_a_long_child_does() {
    let clamp = Book { rule: SpanRule::Clamp, ..book(&siege_book(), &[]) }.draw();
    let breach = item(events(&clamp), "e:breach").clone();
    let siege = item(events(&clamp), "e:siege");
    assert!(has(&breach, "is-clipped") && has(&breach, "clip-end") && !has(siege, "is-fitted"));
    assert!((breach.x + breach.w - siege.x - siege.w).abs() < 1.0);
    let free = Book { rule: SpanRule::Free, ..book(&siege_book(), &[]) }.draw();
    let breach = item(events(&free), "e:breach");
    assert!(has(breach, "escape-end") && breach.aria.contains("runs outside the event it is in"));
}

#[test]
fn names_go_inside_beside_or_are_cut_and_never_overprint() {
    let mut notes = Vec::new();
    for y in 0..40 {
        notes.push(event(&format!("A rather long name for an event, number {y}"), 1200 + y % 13, &[]));
    }
    let d = book(&notes, &[]).draw();
    let mut boxes: Vec<(f32, f32, f32)> = Vec::new();
    for i in events(&d).items.iter().filter(|i| i.kind == Kind::Event) {
        let text = i.room.unwrap_or(text_w(&i.text));
        let (x0, x1) = match i.label {
            Label::Left => (i.x - text - GAP, i.x + i.w),
            Label::Right => (i.x, i.x + i.w + text + GAP),
            _ => (i.x, i.x + i.w),
        };
        assert!(x0 >= -4.0 && x1 <= W + 4.0, "{i:?} leaves the plot");
        assert!(!boxes.iter().any(|b| b.2 == i.y && x0 < b.1 && b.0 < x1), "{i:?} overprints");
        boxes.push((x0, x1, i.y));
    }
    assert_eq!(boxes.len(), 40, "every event has a name");
    assert!(events(&d).height > boxes.iter().map(|b| b.2).fold(0.0, f32::max) + EVENT_H);
}

#[test]
fn the_filter_keeps_an_ancestor_muted_and_does_not_shrink_it() {
    let mut notes = siege_book();
    notes[3].links.tags = vec!["raid".into()];
    let mut b = book(&notes, &[]);
    let all = item(events(&b.draw()), "e:siege").clone();
    b.filter = Filter::default().cycled(&Term::Tag("raid".into()));
    let d = b.draw();
    let siege = item(events(&d), "e:siege");
    assert!(has(siege, "is-muted") && has(siege, "is-fitted"));
    assert!((siege.x - all.x).abs() < 1.0 && (siege.w - all.w).abs() < 1.0);
    assert!(events(&d).items.iter().all(|i| i.ids != ["parley"]));
    // Corin is in the breach, so has a row; muted, for he does not match.
    let s = b.story();
    assert_eq!(ids(&s.entities), ["Corin"]);
    assert!(s.entities[0].muted);
}

#[test]
fn a_corrupt_loop_and_a_very_deep_nest_still_draw() {
    let looped = [inside(event("a", 1200, &[]), "b"), inside(event("b", 1201, &[]), "a")];
    let d = book(&looped, &[]).draw();
    assert_eq!(events(&d).items.iter().filter(|i| i.kind == Kind::Event).count(), 2);
    let mut deep = vec![event("0", 1200, &[])];
    for n in 1..3000 {
        deep.push(inside(event(&n.to_string(), 1200, &[]), &(n - 1).to_string()));
    }
    assert!(events(&book(&deep, &[]).draw()).height > 0.0);
}

#[test]
fn a_dateless_parent_is_drawn_from_its_children_and_does_not_wait_for_a_date() {
    let mut war = note("war");
    war.links = refs(&["Vess"]);
    let notes = [entity("Vess"), war, inside(event("siege", 1206, &[]), "war"), inside(event("flood", 1209, &[]), "war")];
    let s = book(&notes, &[]).story();
    assert!(s.events["war"].derived);
    assert_eq!(s.events["war"].when, "1206 to 1209");
    assert!(s.loose.is_empty());
}

// ── Scenes ──

#[test]
fn scenes_are_named_while_the_names_fit_and_counted_when_they_do_not() {
    let few = [dated("Dawn", "1206"), dated("Noon", "1208"), dated("Dusk", "1210")];
    let d = book(&[], &few).draw();
    let row = &d.manuscripts[0];
    assert_eq!(keys(row), ["b:m1", "s:Dawn", "s:Noon", "s:Dusk"]);
    assert!(row.items[1..].iter().all(|i| i.label != Label::None));
    let many: Vec<SceneLine> = (0..60).map(|n| {
        dated(&format!("A long scene name {n}"), &format!("1206 {} {}", ["Mar", "Apr", "May"][n / 28], n % 28 + 1))
    }).collect();
    let far = SceneLine { span: Some(at("1220")), ..dated("Far", "1220") };
    let many: Vec<SceneLine> = many.into_iter().chain([far]).collect();
    let s = book(&[], &many).story();
    let d = whole(&s, None);
    let row = &d.manuscripts[0];
    assert_eq!(row.height, ENTITY_H, "one line, however many");
    let counts: Vec<&Item> = row.items.iter().filter(|i| i.kind == Kind::Count).collect();
    assert_eq!(counts.iter().map(|c| c.ids.len()).sum::<usize>(), 60);
    assert_eq!(counts[0].text, counts[0].ids.len().to_string());
    assert_eq!(item(row, "s:Far").ids, ["Far"], "one alone is itself");
    // Zoomed in far enough, they are named again.
    let win = s.spread(&counts[0].ids[..3], W).unwrap();
    let near = draw(&s, &Calendar::default(), win, W, None);
    assert!(near.manuscripts[0].items.iter().any(|i| i.kind == Kind::Scene));
}

#[test]
fn counts_never_touch_and_no_scene_is_lost() {
    let scenes: Vec<SceneLine> = (0..300)
        .map(|n| dated(&format!("Scene number {n}"), &format!("{} Mar {}", 1200 + (n * 7) % 40, n % 28 + 1)))
        .collect();
    let d = book(&[], &scenes).draw();
    let mut items: Vec<&Item> = d.manuscripts[0].items.iter().filter(|i| i.kind != Kind::Band).collect();
    assert_eq!(items.iter().map(|i| i.ids.len()).sum::<usize>(), 300);
    items.sort_by(|a, b| a.x.total_cmp(&b.x));
    let w = |i: &Item| if i.kind == Kind::Scene { 4.0 } else { i.w };
    assert!(items.windows(2).all(|p| p[0].x + w(p[0]) <= p[1].x + 0.1));
}

#[test]
fn excluded_and_cut_scenes_show_only_when_asked_for() {
    let scenes = [
        dated("dawn", "1214"),
        scene("alt", Some("m1"), Place::Excluded, Some("1210")),
        scene("gone", None, Place::Cut, Some("1215")),
    ];
    let mut b = book(&[], &scenes);
    let off = b.story();
    assert_eq!((off.scenes.len(), off.scenes_hidden, off.manuscripts.len()), (1, 2, 1));
    b.unread = true;
    let d = b.draw();
    let alt = item(&d.manuscripts[0], "s:alt");
    assert!(has(alt, "is-excluded") && alt.aria.contains("excluded"));
    assert_eq!(d.manuscripts[1].title, "Cut");
    assert!(has(item(&d.manuscripts[1], "s:gone"), "is-cut"));
    // The tint is what a reader meets: the excluded scene does not stretch it.
    assert!(alt.x < item(&d.manuscripts[0], "b:m1").x);
}

#[test]
fn a_cut_scene_is_drawn_as_a_scene_only() {
    let mut later = note("later");
    later.relative = after("flood");
    let notes = [entity("Ines"), event("flood", 1204, &[]), event("gone", 1215, &["Ines"]), later];
    let waiting = SceneLine { relative: after("flood"), ..scene("later", None, Place::Cut, None) };
    let scenes = [scene("gone", None, Place::Cut, Some("1215")), waiting];
    let s = Book { unread: true, ..book(&notes, &scenes) }.story();
    assert!(!s.events.contains_key("gone") && s.loose.is_empty());
    assert_eq!(s.scenes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["gone", "later"]);
    assert!(book(&notes, &[]).story().events.contains_key("gone"), "a note, were it no scene");
}

#[test]
fn a_scene_placed_only_against_an_event_is_drawn_softly_beside_it() {
    let notes = [spanned("flood", 1204, 1206, &[]), note("lore")];
    let scenes = [
        SceneLine { relative: after("flood"), ..scene("wake", Some("m1"), Place::Included, None) },
        SceneLine { relative: after("lore"), ..scene("nowhere", Some("m1"), Place::Included, None) },
    ];
    let s = book(&notes, &scenes).story();
    let d = whole(&s, None);
    let (flood, wake) = (item(events(&d), "e:flood"), item(&d.manuscripts[0], "s:wake"));
    assert!((wake.x - flood.x - flood.w).abs() < 1.0 && has(wake, "is-fuzzy"));
    assert_eq!((s.loose[0].id.as_str(), s.loose[0].why.as_str()), ("nowhere", "after lore"));
}

#[test]
fn the_scene_filter_draws_only_its_scenes_and_the_story_keeps_its_length() {
    let scenes = [dated("dawn", "1206"), dated("noon", "1210"), scene("dusk", Some("m1"), Place::Included, None)];
    let mut b = book(&[], &scenes);
    let full = b.story().full;
    b.only = Some(["noon".to_string()].into());
    let s = b.story();
    assert_eq!((s.scenes_drawn, s.scenes_all), (1, 2));
    assert_eq!(s.full, full);
    assert!(s.loose.is_empty());
}

/// A chapter holding scenes has a card, so it is drawn; the counts count scenes.
#[test]
fn a_container_is_drawn_but_never_counted_nor_waiting() {
    let scenes = [
        SceneLine { unit: false, ..dated("dawn-ch", "1206") },
        SceneLine { unit: false, ..scene("noon-ch", Some("m1"), Place::Included, None) },
        dated("gulls", "1206"),
        scene("tide", Some("m1"), Place::Included, None),
    ];
    let s = book(&[], &scenes).story();
    assert_eq!((s.scenes.len(), s.scenes_drawn), (2, 1));
    assert_eq!(s.loose.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["tide"]);
}

// ── Entities ──

#[test]
fn entities_order_by_first_appearance_or_by_name() {
    let notes = [
        entity("Vess"),
        entity("Corin"),
        entity("Nobody"),
        entity("Maera"),
        event("siege", 1206, &["Corin", "Vess"]),
        event("harrowgate", 1204, &["Vess"]),
    ];
    let scenes = [SceneLine { pov_id: Some("Maera".into()), ..dated("dawn", "1201") }];
    let mut b = book(&notes, &scenes);
    assert_eq!(ids(&b.story().entities), ["Maera", "Vess", "Corin", "Nobody"], "a scene is an appearance too");
    assert!(b.draw().entities[3].bare);
    b.order = LaneOrder::Alphabetical;
    assert_eq!(ids(&b.story().entities), ["Corin", "Maera", "Nobody", "Vess"]);
}

#[test]
fn an_entitys_row_marks_its_events_and_its_scenes() {
    let notes = [entity("Vess"), event("siege", 1206, &["Vess"]), event("flood", 1212, &[])];
    let scenes = [
        SceneLine { pov_id: Some("Vess".into()), cast: vec!["Vess".into()], ..dated("dawn", "1208") },
        SceneLine { cast: vec!["Vess".into()], ..dated("dusk", "1210") },
        dated("noon", "1209"),
    ];
    let d = book(&notes, &scenes).draw();
    let row = &d.entities[0];
    assert_eq!(keys(row), ["m:Vess:siege", "m:Vess:dawn", "m:Vess:dusk"]);
    assert_eq!(item(row, "m:Vess:siege").kind, Kind::EventMark);
    assert!(!has(item(row, "m:Vess:dawn"), "is-cast"), "told by Vess");
    assert!(has(item(row, "m:Vess:dusk"), "is-cast"), "only in it");
}

#[test]
fn marks_too_close_to_part_are_one_mark_with_a_count() {
    let notes = [entity("Vess"), event("flood", 1240, &[])];
    let scenes: Vec<SceneLine> =
        (1..9).map(|n| SceneLine { pov_id: Some("Vess".into()), ..dated(&format!("s{n}"), &format!("1206 Mar {n}")) }).collect();
    let d = book(&notes, &scenes).draw();
    assert_eq!(d.entities[0].items.len(), 1);
    assert_eq!(d.entities[0].items[0].ids.len(), 8);
    assert!(d.entities[0].items[0].aria.contains("8 scenes"));
}

#[test]
fn following_an_entity_dims_everything_it_is_not_in() {
    let notes = [
        entity("Vess"),
        entity("Corin"),
        event("siege", 1206, &["Corin", "Vess"]),
        event("flood", 1212, &["Corin"]),
    ];
    let scenes = [SceneLine { cast: vec!["Vess".into()], ..dated("dawn", "1208") }, dated("noon", "1209")];
    let s = book(&notes, &scenes).story();
    let d = whole(&s, Some("Vess"));
    let dim = |i: &Item| has(i, "is-dim");
    assert!(!dim(item(events(&d), "e:siege")) && dim(item(events(&d), "e:flood")));
    assert!(!dim(item(&d.manuscripts[0], "s:dawn")) && dim(item(&d.manuscripts[0], "s:noon")));
    let corin = d.entities.iter().find(|r| r.id == "Corin").unwrap();
    assert!(!dim(item(corin, "m:Corin:siege")) && dim(item(corin, "m:Corin:flood")));
    // Following someone who is not here follows nobody.
    assert!(whole(&s, Some("deleted")).rows().flat_map(|r| &r.items).all(|i| !dim(i)));
}

// ── What waits ──

#[test]
fn what_has_no_date_waits_but_lore_does_not() {
    let mut rumour = note("rumour");
    rumour.relative = after("dawn");
    let mut duel = note("duel");
    duel.links = refs(&["Vess"]);
    let notes = [entity("Vess"), note("Just lore"), rumour, duel];
    let scenes = [scene("dawn", Some("m1"), Place::Included, None)];
    let mut b = book(&notes, &scenes);
    let s = b.story();
    let waits: Vec<(&str, &str)> = s.loose.iter().map(|l| (l.id.as_str(), l.why.as_str())).collect();
    assert_eq!(waits, [("dawn", "scene, no date"), ("duel", "no date"), ("rumour", "after dawn")]);
    assert!(s.undated && whole(&s, None).ruler.len() > 3, "a line to drop onto all the same");
    b.filter = Filter::default().cycled(&Term::Facet(Facet::Entity));
    assert_eq!(b.filter.state_of(&Term::Facet(Facet::Entity)), ChipState::Must);
    assert_eq!(b.story().loose.len(), 1, "the filter narrows the notes that wait");
}

#[test]
fn a_note_body_is_never_read() {
    let mut notes = siege_book();
    notes[4].content = "$Corin was also there".into();
    let s = book(&notes, &[]).story();
    assert_eq!(s.events["parley"].who, ["Vess"]);
}

// ── The hover card ──

#[test]
fn hovering_says_what_it_is_or_lists_the_first_few() {
    let scenes: Vec<SceneLine> = (0..6)
        .map(|n| SceneLine { pov: Some("Vess".into()), synopsis: Some("She waits.".into()), ..dated(&format!("s{n}"), "1206") })
        .collect();
    let s = book(&siege_book(), &scenes).story();
    let one = tip(&s, &["s0".to_string()]).unwrap();
    assert_eq!(one.above, ["The Salt Road \u{b7} 1206"]);
    assert_eq!((one.body.as_str(), one.below.as_str()), ("She waits.", "Vess"));
    let many: Vec<String> = s.scenes.iter().map(|s| s.id.clone()).collect();
    let many = tip(&s, &many).unwrap();
    assert_eq!((many.title.as_str(), many.above.len()), ("6 scenes", 5));
    assert_eq!(many.above[4], "and 2 more");
    assert_eq!(tip(&s, &["siege".to_string()]).unwrap().below, "Corin, Vess");
}
