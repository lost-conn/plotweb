//! The manuscript filter (P8d, `docs/phase-p8-scene-card.md` §5): the notes filter's
//! matrix (must, any of, without, their composition, the ancestor kept dimmed, the
//! subtree dropped), applied to scenes by status and POV, and what the bar, the header,
//! the outline, a drag and the timeline make of it.

use super::*;
use crate::pages::book::notes_filter::{ChipState, ChipTerm};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::binder::NewNode;
use plotweb_crdt::project::card::{self, CardPatch};
use plotweb_crdt::project::native::apply;
use plotweb_crdt::project::project_from_book;

/// "Salt": Part p1 holds chapters c1 (scenes s1, s2) and c2 (scene s3); chapter c3 at the
/// top holds scene s4, excluded; c4 is cut to the notes. Notes ines and tamsin.
///
/// s1: draft, POV Ines · s2: revised, POV Tamsin · s3: draft, no POV · s4: no status,
/// POV Ines (excluded) · c4 (cut): draft, POV Ines. Chapters and the part have no card
/// fields.
fn book() -> (Project, String) {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into()), ("c3".into(), "Three".into()), ("c4".into(), "Four".into())];
    b.add_note("ines", "Ines Varga", None, None);
    b.add_note("tamsin", "Tamsin Holt", None, None);
    let mut p = project_from_book("b", &b).unwrap().project;
    let m = p.tree().manuscripts()[0].0.clone();
    let levels: Vec<String> = ["Part", "Chapter", "Scene"].iter().map(|s| s.to_string()).collect();
    apply(&mut p, |p| binder::set_levels(p, &m, &levels)).unwrap();
    apply(&mut p, |p| binder::create(p, "p1", "The Flats", &m, 0, NewNode::Section)).unwrap();
    apply(&mut p, |p| binder::move_node(p, "c1", "p1", 0)).unwrap();
    apply(&mut p, |p| binder::move_node(p, "c2", "p1", 1)).unwrap();
    for (id, parent, at) in [("s1", "c1", 0), ("s2", "c1", 1), ("s3", "c2", 0), ("s4", "c3", 0)] {
        apply(&mut p, |p| binder::create(p, id, &id.to_uppercase(), parent, at, NewNode::Section)).unwrap();
    }
    apply(&mut p, |p| binder::set_excluded(p, "s4", true)).unwrap();
    apply(&mut p, |p| binder::cut_to_notes(p, "c4")).unwrap();
    let set = |p: &mut Project, id: &str, status: Option<&str>, pov: Option<&str>| {
        let patch = CardPatch {
            status: status.map(|s| Some(s.to_string())),
            pov: pov.map(|s| Some(s.to_string())),
            ..CardPatch::default()
        };
        apply(p, |p| card::set(p, id, patch)).unwrap();
    };
    set(&mut p, "s1", Some("draft"), Some("ines"));
    set(&mut p, "s2", Some("revised"), Some("tamsin"));
    set(&mut p, "s3", Some("draft"), None);
    set(&mut p, "s4", None, Some("ines"));
    set(&mut p, "c4", Some("draft"), Some("ines"));
    (p, m)
}

fn status(key: &str) -> SceneTerm {
    SceneTerm::Status { key: key.into(), label: key.into() }
}

fn pov(id: &str) -> SceneTerm {
    SceneTerm::Pov { id: id.into(), title: id.into() }
}

fn filter(terms: &[(SceneTerm, ChipState)]) -> SceneFilter {
    let mut f = SceneFilter::default();
    for (term, want) in terms {
        while f.state_of(term) != *want {
            f = f.cycled(term);
        }
    }
    f
}

fn rows(p: &Project, f: &SceneFilter) -> SceneRows {
    filter_rows(&build("b", p), f)
}

/// The scenes (s1..s4) the filter matches, in order.
fn hits(r: &SceneRows) -> Vec<&str> {
    ["s1", "s2", "s3", "s4"].into_iter().filter(|id| r.shown.contains(*id) && !r.muted.contains(*id)).collect()
}

#[test]
fn no_filter_shows_everything_undimmed_and_counts_the_whole_manuscript() {
    let (p, _) = book();
    let r = rows(&p, &SceneFilter::default());
    assert!(!r.active);
    for id in ["p1", "c1", "s1", "s2", "c2", "s3", "c3", "s4"] {
        assert!(r.is_shown(id) && !r.is_muted(id), "{id}");
    }
    // The units: the included leaves s1, s2, s3, and c3 (its only scene is excluded).
    // The part and the chapters holding scenes are containers, never counted.
    assert_eq!((r.matched, r.total), (4, 4));
    assert_eq!(r.noun, "sections", "three scenes and a chapter: no one name for them");
    assert_eq!(r.count_text(), "4 sections");
    assert_eq!(r.scenes.len(), 9, "every live scene, the cut one too: {:?}", r.scenes);
}

#[test]
fn must_by_status_shows_the_matches_and_their_ancestors_dimmed() {
    let (p, m) = book();
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Must)]));
    assert!(r.active);
    assert_eq!(hits(&r), ["s1", "s3"]);
    for way in ["p1", "c1", "c2"] {
        assert!(r.is_shown(way) && r.is_muted(way), "{way} is the way to a match");
    }
    assert!(!r.is_shown("s2"), "a revised scene is hidden");
    assert!(!r.is_shown("c3") && !r.is_shown("s4"), "a subtree with no match is dropped");
    assert!(r.is_shown(&m) && !r.is_muted(&m), "the manuscript's own row stays");
    assert_eq!((r.matched, r.total), (2, 4));
    assert_eq!(r.matched_bodies, ["node:s1", "node:s3"], "the matches' own words only");
    assert!(r.scenes.contains("c4") && r.scenes.contains("s1") && !r.scenes.contains("s2"), "the cut scene ticks too");
}

#[test]
fn by_pov_and_without() {
    let (p, _) = book();
    let r = rows(&p, &filter(&[(pov("ines"), ChipState::Must)]));
    assert_eq!(hits(&r), ["s1", "s4"], "an excluded scene is filtered like the rest");
    assert_eq!(r.matched, 1, "but only what a reader meets is counted");
    let r = rows(&p, &filter(&[(SceneTerm::NoPov, ChipState::Must)]));
    assert_eq!(hits(&r), ["s3"]);
    let r = rows(&p, &filter(&[(pov("ines"), ChipState::Without)]));
    assert_eq!(hits(&r), ["s2", "s3"]);
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Without)]));
    assert_eq!(hits(&r), ["s2", "s4"]);
    assert!(r.is_muted("c1") && r.is_muted("p1"), "a container is only the way to a match, never one itself");
    assert_eq!(r.matched_bodies, ["node:s2", "chapter:c3"], "no container's own words");
    let r = rows(&p, &filter(&[(SceneTerm::NoStatus, ChipState::Must)]));
    assert_eq!(hits(&r), ["s4"]);
    assert!(!r.is_shown("p1") && !r.is_shown("c1") && !r.is_shown("c2"), "containers with no status are not matches");
    assert!(r.is_shown("c3") && !r.is_muted("c3"), "a chapter whose only scene is excluded is a leaf of the reading");
    assert_eq!((r.matched, r.total), (1, 4));
    let r = rows(&p, &filter(&[(SceneTerm::NoPov, ChipState::Without)]));
    assert_eq!((r.matched, r.total), (2, 4), "only s1 and s2 have a POV: no container counts");
}

#[test]
fn any_of_means_at_least_one_and_the_states_compose() {
    let (p, _) = book();
    let r = rows(&p, &filter(&[(status("draft"), ChipState::AnyOf), (status("revised"), ChipState::AnyOf)]));
    assert_eq!(hits(&r), ["s1", "s2", "s3"]);
    // Draft or revised, told by Ines or nobody: not Tamsin.
    let r = rows(
        &p,
        &filter(&[
            (status("draft"), ChipState::AnyOf),
            (status("revised"), ChipState::AnyOf),
            (pov("tamsin"), ChipState::Without),
        ]),
    );
    assert_eq!(hits(&r), ["s1", "s3"]);
    // Must and must: draft and Ines.
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Must), (pov("ines"), ChipState::Must)]));
    assert_eq!(hits(&r), ["s1"]);
    // Nothing matches: only the manuscript's row is left.
    let r = rows(&p, &filter(&[(status("revised"), ChipState::Must), (pov("ines"), ChipState::Must)]));
    assert!(hits(&r).is_empty() && r.matched == 0);
    assert_eq!(r.shown.len(), 1);
}

#[test]
fn a_node_without_a_card_never_matches_even_a_without_only_filter() {
    let (mut p, _) = book();
    apply(&mut p, |p| binder::create(p, "l1", "Local note", "c1", 2, NewNode::Note)).unwrap();
    let r = rows(&p, &filter(&[(pov("tamsin"), ChipState::Without)]));
    assert!(!r.is_shown("l1"), "a chapter-local note is not a scene");
}

#[test]
fn the_bar_offers_the_list_stray_keys_no_status_the_povs_by_title_and_no_pov() {
    let (mut p, _) = book();
    // A list without "draft": the scenes keep the key, and the bar still offers it.
    let list = vec![
        plotweb_common::tree::cards::Status { key: "idea".into(), label: "Idea".into() },
        plotweb_common::tree::cards::Status { key: "revised".into(), label: "Polished".into() },
    ];
    apply(&mut p, |p| card::set_statuses(p, &list)).unwrap();
    let chips: Vec<String> = scene_chips(&build("b", &p)).iter().map(ChipTerm::label).collect();
    assert_eq!(chips, ["Idea", "Polished", "draft", "no status", "Ines Varga", "Tamsin Holt", "no POV"]);
    // A filter on a chip no longer offered narrows nothing.
    let gone = SceneTerm::Status { key: "beta".into(), label: "Beta".into() };
    let r = rows(&p, &filter(&[(gone, ChipState::Must)]));
    assert!(!r.active && r.matched == r.total);
    // A renamed status keeps its chip's state: chips are keyed by status key.
    let on = filter(&[(SceneTerm::Status { key: "revised".into(), label: "revised".into() }, ChipState::Must)]);
    assert_eq!(hits(&rows(&p, &on)), ["s2"]);
}

#[test]
fn a_one_level_book_counts_its_chapters() {
    let mut b = BookStructure { title: "Flat".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    let mut p = project_from_book("b", &b).unwrap().project;
    let patch = CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() };
    apply(&mut p, |p| card::set(p, "c2", patch)).unwrap();
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Must)]));
    assert_eq!(r.count_text(), "1 of 2 chapters");
    assert_eq!(r.matched_bodies, ["chapter:c2"]);
}

#[test]
fn the_outline_keeps_matches_and_the_headings_on_the_way_dimmed() {
    let (p, m) = book();
    let r = rows(&p, &filter(&[(pov("tamsin"), ChipState::Must)]));
    let items = filter_outline(outline(&p, &m), &r);
    let shown: Vec<(String, bool)> = items
        .iter()
        .flat_map(|i| match i {
            OutlineItem::Heading(t) => vec![(t.id.clone(), t.muted)],
            OutlineItem::Cards(ts) => ts.iter().map(|t| (t.id.clone(), t.muted)).collect(),
        })
        .collect();
    assert_eq!(shown, [("p1".to_string(), true), ("c1".to_string(), true), ("s2".to_string(), false)]);
    // No filter: the outline as it was.
    assert_eq!(filter_outline(outline(&p, &m), &SceneRows::default()), outline(&p, &m));
}

#[test]
fn a_drop_among_the_manuscripts_rows_is_refused_while_filtering_but_not_elsewhere() {
    let (p, m) = book();
    let tree = p.tree();
    let on_row = Target::Row("s3".into(), Zone::After);
    assert_eq!(plan_drop_filtered(&tree, "s1", &on_row, true), Err(NoDrop(Some(FILTER_DRAG))));
    assert_eq!(plan_drop_filtered(&tree, "ines", &Target::Row(m.clone(), Zone::Into), true), Err(NoDrop(Some(FILTER_DRAG))));
    assert!(plan_drop_filtered(&tree, "s1", &on_row, false).is_ok(), "without the filter it moves");
    // The notes and the headers are not filtered: a drop there is planned as always.
    assert!(plan_drop_filtered(&tree, "s1", &Target::NotesHeader, true).is_ok());
    assert!(plan_drop_filtered(&tree, "s1", &Target::TrashHeader, true).is_ok());
    assert!(plan_drop_filtered(&tree, "s1", &Target::Row("ines".into(), Zone::After), true).is_ok());
}

/// A nested book whose scenes sit at different depths: in a part's chapter, in a chapter
/// at the top, directly in a part. The filter matches and counts the scenes ("N of M
/// scenes"); parts and chapters are never matches, only muted ancestors.
#[test]
fn a_nested_book_counts_its_scenes_at_any_depth() {
    let mut b = BookStructure { title: "Deep".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    let mut p = project_from_book("b", &b).unwrap().project;
    let m = p.tree().manuscripts()[0].0.clone();
    let levels: Vec<String> = ["Part", "Chapter", "Scene"].iter().map(|s| s.to_string()).collect();
    apply(&mut p, |p| binder::set_levels(p, &m, &levels)).unwrap();
    apply(&mut p, |p| binder::create(p, "p1", "Part", &m, 0, NewNode::Section)).unwrap();
    apply(&mut p, |p| binder::move_node(p, "c1", "p1", 0)).unwrap();
    for (id, parent, at) in [("s1", "c1", 0), ("s2", "c1", 1), ("s3", "c2", 0), ("s5", "p1", 1)] {
        apply(&mut p, |p| binder::create(p, id, &id.to_uppercase(), parent, at, NewNode::Section)).unwrap();
    }
    // A node takes the role of its depth: say what these are (a scene in a top-level
    // chapter, one directly in a part).
    for id in ["s3", "s5"] {
        apply(&mut p, |p| binder::set_role(p, id, Some("Scene"))).unwrap();
    }
    for (id, st) in [("s1", Some("draft")), ("s3", Some("draft")), ("s5", Some("draft")), ("s2", None)] {
        let patch = CardPatch { status: Some(st.map(str::to_string)), ..CardPatch::default() };
        apply(&mut p, |p| card::set(p, id, patch)).unwrap();
    }
    // The containers carry a status too: they still never count.
    for id in ["p1", "c1", "c2"] {
        let patch = CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() };
        apply(&mut p, |p| card::set(p, id, patch)).unwrap();
    }
    let r = rows(&p, &SceneFilter::default());
    assert_eq!(r.count_text(), "4 scenes");
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Must)]));
    assert_eq!(r.count_text(), "3 of 4 scenes");
    assert_eq!(r.matched_bodies.len(), 3);
    for c in ["p1", "c1", "c2"] {
        assert!(r.is_shown(c) && r.is_muted(c), "{c} is shown only as the way to a match");
    }
    assert!(!r.is_shown("s2"));
    let r = rows(&p, &filter(&[(SceneTerm::NoStatus, ChipState::Must)]));
    assert_eq!(r.count_text(), "1 of 4 scenes");
    assert!(r.is_muted("c1") && r.is_muted("p1") && !r.is_shown("c2"));
    let r = rows(&p, &filter(&[(status("draft"), ChipState::Without)]));
    assert_eq!(r.count_text(), "1 of 4 scenes", "\"without\" does not make containers matches");
    assert!(!r.scenes.contains("c1") && !r.scenes.contains("p1"), "nor do they tick on the timeline");
    // The timeline counts what the binder counts: the scene lines know which are units.
    let view = build("b", &p);
    let mut units: Vec<&str> = view.scenes.iter().filter(|s| s.unit).map(|s| s.id.as_str()).collect();
    units.sort();
    assert_eq!(units, ["s1", "s2", "s3", "s5"]);
    assert!(view.scenes.iter().any(|s| s.id == "c1" && !s.unit), "a chapter is still a scene line (its tick)");
}

/// A cut chapter holding cut scenes is a container too: the timeline counts its scenes.
#[test]
fn a_cut_chapter_holding_scenes_is_not_a_unit() {
    let (mut p, _) = book();
    apply(&mut p, |p| binder::create(p, "s9", "S9", "c4", 0, NewNode::Section)).unwrap();
    apply(&mut p, |p| binder::set_role(p, "s9", Some("Scene"))).unwrap();
    let view = build("b", &p);
    let unit = |id: &str| view.scenes.iter().find(|s| s.id == id).map(|s| s.unit);
    assert_eq!((unit("c4"), unit("s9")), (Some(false), Some(true)));
}

/// Chips come from units only: a status or POV only a container holds could match
/// nothing, so it is not offered.
#[test]
fn a_status_or_pov_only_a_container_holds_offers_no_chip() {
    let (mut p, _) = book();
    // Tamsin is s2's POV; take it off there and give it to chapter c1, with a status
    // that is then removed from the list (so c1 alone holds the stray key).
    let patch = CardPatch { pov: Some(None), ..CardPatch::default() };
    apply(&mut p, |p| card::set(p, "s2", patch)).unwrap();
    let mut list = p.statuses();
    list.push(plotweb_common::tree::cards::Status { key: "outline".into(), label: "Outline".into() });
    apply(&mut p, |p| card::set_statuses(p, &list)).unwrap();
    let patch = CardPatch { status: Some(Some("outline".into())), pov: Some(Some("tamsin".into())), ..CardPatch::default() };
    apply(&mut p, |p| card::set(p, "c1", patch)).unwrap();
    list.pop();
    apply(&mut p, |p| card::set_statuses(p, &list)).unwrap();
    let chips: Vec<String> = scene_chips(&build("b", &p)).iter().map(ChipTerm::key).collect();
    assert!(!chips.iter().any(|k| k.contains("outline")), "{chips:?}");
    assert!(!chips.iter().any(|k| k.contains("tamsin")), "{chips:?}");
    assert!(chips.iter().any(|k| k.contains("ines")), "a unit's POV is still offered: {chips:?}");
    // And a filter left on such a term is not applied (it narrows by nothing offered).
    let r = rows(&p, &filter(&[(status("outline"), ChipState::Must)]));
    assert!(!r.active);
}

/// The words a filter is out of are the manuscript's included words, as its row counts
/// them unfiltered: a book whose text sits in its chapters' bodies never reads "0 of 0".
#[test]
fn the_word_total_is_the_manuscripts_included_words() {
    let (p, m) = book();
    let view = build("b", &p);
    let r = filter_rows(&view, &filter(&[(status("draft"), ChipState::Must)]));
    let mut total = r.total_bodies.clone();
    total.sort();
    let mut counted = view.row(&m).unwrap().counted.clone();
    counted.sort();
    assert_eq!(total, counted, "the root row's included bodies");
    assert!(total.contains(&"chapter:c1".to_string()), "a chapter's own text counts: {total:?}");
    assert!(!total.contains(&"node:s4".to_string()), "an excluded scene's does not");
    // Text only in the chapters: the scenes are empty.
    let counts: HashMap<String, u64> = [("chapter:c1".to_string(), 9)].into();
    assert_eq!((words_of(&r.matched_bodies, &counts), words_of(&r.total_bodies, &counts)), (0, 9));
}

#[test]
fn plurals_read_as_english() {
    for (one, many) in [("Chapter", "chapters"), ("story", "stories"), ("entry", "entries"), ("Day", "days"), ("Box", "boxes"), ("Beat", "beats"), ("Sketch", "sketches")] {
        assert_eq!(plural(one), many);
    }
}
