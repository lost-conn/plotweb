use super::*;
use crate::binder_model;
use plotweb_common::tree::{ManuscriptMeta, NOTES_ROOT, PosKey};
use plotweb_common::{TimePoint, TimeRelation};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::card::{self as card_op, CardPatch};
use plotweb_crdt::project::native::{self, FacetPatch, NoteEdit, apply};
use plotweb_crdt::project::{Project, binder, project_from_book};

/// *The Salt Road*: four chapters; notes Ines (an entity), the Salt Flats, Tamsin, and the
/// Royal Survey (an event, Y.T. 14 to 15). A second manuscript, *Tidewater*, with one
/// chapter, made after it.
fn book() -> Project {
    let mut b = BookStructure { title: "The Salt Road".into(), ..Default::default() };
    b.chapters = vec![
        ("c1".into(), "Dawn".into()),
        ("c2".into(), "Noon".into()),
        ("c3".into(), "Dusk".into()),
        ("c4".into(), "Night".into()),
    ];
    b.add_note("ines", "Ines Varga", None, None);
    b.add_note("flats", "The Salt Flats", None, None);
    b.add_note("tamsin", "Tamsin Holt", None, None);
    b.add_note("survey", "Royal Survey", None, None);
    let mut p = project_from_book("b", &b).unwrap().project;
    let facets = FacetPatch { is_entity: Some(true), ..Default::default() };
    apply(&mut p, |p| native::update_note(p, "ines", NoteEdit { facets, ..Default::default() })).unwrap();
    let meta = ManuscriptMeta { levels: vec!["Chapter".into()], ..Default::default() };
    p.create_manuscript(&NodeId("m2".into()), "Tidewater", &meta, PosKey::parse("W").unwrap()).unwrap();
    apply(&mut p, |p| binder::create(p, "t1", "Low water", "m2", 0, binder::NewNode::Section)).unwrap();
    p
}

fn set(p: &mut Project, id: &str, patch: CardPatch) {
    apply(p, |p| card_op::set(p, id, patch)).unwrap();
}

fn pov(id: &str) -> CardPatch {
    CardPatch { pov: Some(Some(id.into())), ..Default::default() }
}

fn year(y: i64) -> TimeSpan {
    TimeSpan::at(TimePoint::base_unit(y))
}

fn when(span: Option<TimeSpan>) -> CardPatch {
    CardPatch { span: Some(span), ..Default::default() }
}

/// The salt road manuscript's root.
fn m1(p: &Project) -> String {
    p.tree().manuscripts().iter().find(|m| m.0 != "m2").unwrap().0.clone()
}

#[test]
fn appears_in_lists_every_manuscript_in_binder_order_then_cut_scenes_and_counts_what_readers_meet() {
    let mut p = book();
    set(&mut p, "c1", pov("ines"));
    set(&mut p, "c2", CardPatch { setting: Some(Some("ines".into())), cast_add: vec!["ines".into()], ..Default::default() });
    set(&mut p, "c3", CardPatch { cast_add: vec!["ines".into()], ..Default::default() });
    set(&mut p, "c4", pov("ines"));
    set(&mut p, "t1", pov("ines"));
    // Dusk excluded, Night cut to the notes, and a fifth scene that names her trashed.
    apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
    apply(&mut p, |p| binder::move_node(p, "c4", NOTES_ROOT, 0)).unwrap();
    let m = m1(&p);
    apply(&mut p, |p| binder::create(p, "c5", "Gone", &m, 9, binder::NewNode::Section)).unwrap();
    set(&mut p, "c5", pov("ines"));
    apply(&mut p, |p| binder::delete(p, "c5")).unwrap();

    let v = binder_model::build("b", &p);
    let ines = v.appears.get("ines").expect("cards name her");
    let titles: Vec<&str> = ines.groups.iter().map(|g| g.title.as_str()).collect();
    let binder_order: Vec<&str> = v.manuscript_titles.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(binder_order.len(), 2);
    assert_eq!(&titles[..2], &binder_order[..], "manuscripts in binder order");
    assert_eq!(titles[2], "Not in a manuscript", "cut scenes last");
    let salt = ines.groups.iter().find(|g| g.title == "The Salt Road").unwrap();
    let rows: Vec<(String, String)> = salt.entries.iter().map(|e| (e.title.clone(), e.detail())).collect();
    assert_eq!(
        rows,
        vec![
            ("Dawn".into(), "Chapter 1 \u{b7} POV".into()),
            ("Noon".into(), "Chapter 2 \u{b7} setting".into()),
            ("Dusk".into(), "Chapter \u{b7} with \u{b7} excluded".into()),
        ],
        "reading order; named twice is listed once (setting before with); excluded kept and marked"
    );
    let cut = &ines.groups[2];
    assert_eq!(cut.entries.len(), 1);
    assert_eq!((cut.entries[0].title.as_str(), cut.entries[0].detail().as_str()), ("Night", "POV \u{b7} cut"));
    assert!(cut.tone.is_none());
    assert!(ines.groups.iter().flat_map(|g| &g.entries).all(|e| e.scene != "c5"), "never the trash");
    // Dawn, Noon and Low water: what a reader meets. POV in Dawn and Low water.
    assert_eq!((ines.scenes, ines.pov), (3, 2));
    assert_eq!(ines.heading(), "Appears in 3 scenes \u{b7} POV in 2");
    assert!(v.appears.get("tamsin").is_none(), "a note no card names has no group");
    assert!(salt.entries[2].aria().contains("excluded"), "status is said, not only dimmed");
}

#[test]
fn the_heading_counts_only_scenes_a_reader_meets() {
    let mut p = book();
    set(&mut p, "c3", pov("tamsin"));
    apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
    let v = binder_model::build("b", &p);
    let t = v.appears.get("tamsin").unwrap();
    assert_eq!((t.scenes, t.pov), (0, 0));
    assert_eq!(t.heading(), "Appears in no scene a reader meets");
    set(&mut p, "c1", CardPatch { cast_add: vec!["tamsin".into()], ..Default::default() });
    let v = binder_model::build("b", &p);
    assert_eq!(v.appears.get("tamsin").unwrap().heading(), "Appears in 1 scene");
}

#[test]
fn scene_lines_say_where_each_scene_is_and_leave_out_the_trash() {
    let mut p = book();
    set(&mut p, "c1", CardPatch { span: Some(Some(year(14))), ..pov("ines") });
    apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
    apply(&mut p, |p| binder::move_node(p, "c4", NOTES_ROOT, 0)).unwrap();
    apply(&mut p, |p| binder::delete(p, "c2")).unwrap();
    let v = binder_model::build("b", &p);
    let lines: Vec<(&str, Place)> = v.scenes.iter().map(|s| (s.id.as_str(), s.place)).collect();
    assert!(lines.contains(&("c1", Place::Included)));
    assert!(lines.contains(&("c3", Place::Excluded)));
    assert!(lines.contains(&("c4", Place::Cut)));
    assert!(lines.contains(&("t1", Place::Included)));
    assert!(!lines.iter().any(|(id, _)| *id == "c2"), "a trashed scene is not on the line");
    assert!(!lines.iter().any(|(id, _)| ["ines", "flats"].contains(id)), "notes are not scenes");
    let c1 = v.scenes.iter().find(|s| s.id == "c1").unwrap();
    assert_eq!(c1.pov.as_deref(), Some("Ines Varga"));
    assert_eq!(c1.span, Some(year(14)));
    assert_eq!(c1.label, "Chapter 1");
    assert_eq!(v.scenes.iter().find(|s| s.id == "c4").unwrap().manuscript, None);
}

#[test]
fn scenes_during_an_event_are_the_included_ones_dated_inside_it_or_placed_during_it() {
    let mut p = book();
    set(&mut p, "c1", when(Some(year(14))));
    set(&mut p, "c2", when(Some(year(20))));
    set(&mut p, "c3", when(Some(year(15))));
    apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
    let during = RelativeTime { relation: TimeRelation::During, note_id: "survey".into() };
    set(&mut p, "t1", CardPatch { relative: Some(Some(during)), ..Default::default() });
    let v = binder_model::build("b", &p);
    let tree = p.tree();
    let lo = year(14).start.tick;
    let hi = year(16).start.tick - 1;
    let ids = cards::during_event(&tree, "survey", Some((lo, hi)));
    let groups = during_groups(&ids, &v.scenes, &v.manuscript_titles);
    let got: Vec<(String, Vec<String>)> = groups
        .iter()
        .map(|g| (g.title.clone(), g.entries.iter().map(|e| e.title.clone()).collect()))
        .collect();
    let mut want = vec![
        ("The Salt Road".to_string(), vec!["Dawn".to_string()]),
        ("Tidewater".to_string(), vec!["Low water".to_string()]),
    ];
    want.sort_by_key(|(t, _)| v.manuscript_titles.iter().position(|(_, m)| m == t));
    assert_eq!(got, want, "Dusk is excluded, Noon is after it");
    assert!(groups.iter().flat_map(|g| &g.entries).all(|e| e.how.is_none()));
}

#[test]
fn a_nested_scene_is_placed_by_the_same_words_in_both_lists() {
    // P8c review: "Scenes during this event" said the scene's own label ("Scene") where
    // "Appears in" said where it sits ("Chapter 1").
    let mut p = book();
    let root = m1(&p);
    apply(&mut p, |p| binder::set_levels(p, &root, &["Chapter".into(), "Scene".into()])).unwrap();
    apply(&mut p, |p| binder::create(p, "s1", "At the stones", "c1", 0, binder::NewNode::Section)).unwrap();
    set(&mut p, "s1", CardPatch { span: Some(Some(year(14))), ..pov("ines") });
    let v = binder_model::build("b", &p);
    let appears = &v.appears["ines"].groups[0].entries[0];
    assert_eq!(appears.scene, "s1");
    let ids = cards::during_event(&p.tree(), "survey", Some(during_extent(year(14).start.tick, Some(year(16).start.tick))));
    let during = &during_groups(&ids, &v.scenes, &v.manuscript_titles)[0].entries[0];
    assert_eq!(during.scene, "s1");
    assert_eq!(appears.place_label, "Chapter 1");
    assert_eq!(during.place_label, appears.place_label);
}

#[test]
fn the_drawn_extent_ends_a_tick_before_the_next_unit_and_an_open_one_never() {
    assert_eq!(during_extent(10, Some(20)), (10, 19));
    assert_eq!(during_extent(10, None), (10, i64::MAX));
    assert_eq!(during_extent(i64::MIN, Some(i64::MIN)), (i64::MIN, i64::MIN), "no wrap at the edge");
}

#[test]
fn rail_rows_flatten_groups_with_their_headings() {
    let mut p = book();
    set(&mut p, "c1", pov("ines"));
    set(&mut p, "t1", pov("ines"));
    let v = binder_model::build("b", &p);
    let rows = rail_rows(&v.appears["ines"].groups);
    assert_eq!(rows.len(), 4);
    assert!(matches!(&rows[0], RailRow::Group { .. }));
    assert!(matches!(&rows[1], RailRow::Scene(s) if s.scene == "c1" || s.scene == "t1"));
    // Each manuscript keeps its colour: its place in the binder.
    let tones: Vec<Option<usize>> = v.appears["ines"].groups.iter().map(|g| g.tone).collect();
    assert_eq!(tones, vec![Some(0), Some(1)]);
}
