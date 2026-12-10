use std::collections::HashMap;

use plotweb_common::tree::Recovery;
use plotweb_common::{FontSettings, NoteLinks, RelativeTime, TimePoint, TimeRelation, TimeSpan};

use super::*;
use crate::book::{
    BookStructureInput, NoteEntry, materialize_book_structure, project_book_structure,
};

const BOOK: &str = "book-1";

fn input() -> BookStructureInput {
    BookStructureInput {
        title: "The Book".into(),
        description: "desc".into(),
        font_settings: Some(FontSettings {
            h1: Some("Playfair".into()),
            ..Default::default()
        }),
        cover_ref: Some("cover-hash".into()),
        created_at: "2026-01-01 00:00:00".into(),
        calendar: None,
        span_rule: Some(plotweb_common::SpanRule::Clamp),
        chapters: vec![
            ("c1".into(), "Opening".into()),
            ("c2".into(), "The Storm".into()),
            ("c3".into(), "Aftermath".into()),
        ],
        root_order: vec!["n1".into(), "n3".into()],
        children: HashMap::from([("n1".to_string(), vec!["n2".to_string(), "n4".to_string()])]),
        collapsed: vec!["n1".into()],
        notes: vec![
            NoteEntry::lore("n1", "Characters", Some("teal".into())),
            NoteEntry {
                span: Some(TimeSpan {
                    start: TimePoint::base_unit(1204),
                    end: Some(TimePoint::base_unit(1261)),
                    approximate: true,
                    open_ended: false,
                }),
                is_entity: true,
                pinned: true,
                event_parent: Some("n3".into()),
                links: NoteLinks {
                    tags: vec!["cast".into()],
                    ..Default::default()
                },
                ..NoteEntry::lore("n2", "Alice", Some("red".into()))
            },
            NoteEntry {
                relative: Some(RelativeTime {
                    relation: TimeRelation::After,
                    note_id: "n2".into(),
                }),
                ..NoteEntry::lore("n3", "Places", None)
            },
            NoteEntry::lore("n4", "Bob", None),
        ],
    }
}

/// The book as production reads it back: projected to a `book:` doc and materialised.
fn book() -> BookStructure {
    materialize_book_structure(&project_book_structure(&input()).unwrap()).unwrap()
}

fn project() -> Project {
    let (project, dropped) = project_from_book(BOOK, &book()).unwrap();
    assert!(dropped.is_empty());
    project
}

fn id(s: &str) -> NodeId {
    NodeId::from(s)
}

fn reload(project: &mut Project) -> Project {
    Project::load(&project.save()).unwrap()
}

// ── project_from_book / legacy_view ──────────────────────────────────────────

#[test]
fn a_book_round_trips_through_the_project() {
    let mut p = project();
    assert_eq!(legacy_view(&p), book());
    assert_eq!(
        legacy_view(&reload(&mut p)),
        book(),
        "and through save/load"
    );
    assert_eq!(check_legacy(&p), Ok(()));
}

#[test]
fn the_migrated_layout_is_one_manuscript_with_the_book_id() {
    let p = project();
    let tree = p.tree();
    assert_eq!(tree.manuscripts(), &[id(BOOK)]);
    assert_eq!(p.meta().primary, Some(id(BOOK)));
    let root = tree.record(BOOK).unwrap();
    assert_eq!(
        (root.kind, root.title.as_str(), root.body.as_deref()),
        (Kind::Manuscript, "The Book", None)
    );
    let ms = &p.manuscripts()[&id(BOOK)];
    assert_eq!(ms.levels, vec!["Chapter".to_string()]);
    assert_eq!(ms.numbering, Numbering::Continuous);
    assert!(ms.font_settings_json.contains("Playfair"));

    let c2 = tree.record("c2").unwrap();
    assert_eq!(c2.body.as_deref(), Some("chapter:c2"));
    assert_eq!(c2.role, Some(Role("Chapter".into())));
    assert!(tree.included("c2"));
    let n2 = tree.record("n2").unwrap();
    assert_eq!(n2.body.as_deref(), Some("note:n2"));
    assert_eq!(n2.role, None);
    assert!(!tree.included("n2"));
    assert_eq!(tree.parent("n2"), Some(&id("n1")));
    assert!(tree.undone().is_empty() && tree.recovered().is_empty());
}

#[test]
fn an_empty_book_round_trips() {
    let b = BookStructure::default();
    let (p, dropped) = project_from_book(BOOK, &b).unwrap();
    assert!(dropped.is_empty());
    assert_eq!(legacy_view(&p), b);
}

#[test]
fn chapters_only_and_notes_only_round_trip() {
    let mut chapters_only = book();
    chapters_only.root_order.clear();
    chapters_only.children.clear();
    chapters_only.collapsed.clear();
    chapters_only.note_titles.clear();
    chapters_only.note_colors.clear();
    chapters_only.note_spans.clear();
    chapters_only.note_relatives.clear();
    chapters_only.note_entities.clear();
    chapters_only.note_pinned.clear();
    chapters_only.note_event_parents.clear();
    chapters_only.note_links.clear();
    assert_eq!(
        legacy_view(&project_from_book(BOOK, &chapters_only).unwrap().0),
        chapters_only
    );

    let mut notes_only = book();
    notes_only.chapters.clear();
    assert_eq!(
        legacy_view(&project_from_book(BOOK, &notes_only).unwrap().0),
        notes_only
    );
}

#[test]
fn stray_metadata_is_dropped_and_reported() {
    let mut b = book();
    b.note_colors.insert("ghost".into(), "blue".into());
    b.collapsed.insert("c1".into());
    let (p, dropped) = project_from_book(BOOK, &b).unwrap();
    assert_eq!(dropped.len(), 2);
    assert!(dropped.iter().all(|a| !a.is_structural()));
    assert_eq!(legacy_view(&p), book());
}

/// A named way to damage a book, and the anomaly it must be refused for.
type Damage = (&'static str, Box<dyn Fn(&mut BookStructure)>, LegacyAnomaly);

#[test]
fn a_book_a_tree_cannot_hold_is_refused() {
    let cases: Vec<Damage> = vec![
        (
            "unfiled",
            Box::new(|b| {
                b.note_titles.insert("n9".into(), "Lost".into());
            }),
            LegacyAnomaly::UnfiledNote("n9".into()),
        ),
        (
            "ghost",
            Box::new(|b| b.root_order.push("n9".into())),
            LegacyAnomaly::GhostNote("n9".into()),
        ),
        (
            "twice",
            Box::new(|b| b.root_order.push("n2".into())),
            LegacyAnomaly::FiledTwice("n2".into()),
        ),
        (
            "both",
            Box::new(|b| b.chapters.push(("n3".into(), "x".into()))),
            LegacyAnomaly::ChapterIsAlsoNote("n3".into()),
        ),
        (
            "dup",
            Box::new(|b| b.chapters.push(("c1".into(), "x".into()))),
            LegacyAnomaly::DuplicateChapter("c1".into()),
        ),
        (
            "root id",
            Box::new(|b| b.chapters.push((BOOK.into(), "x".into()))),
            LegacyAnomaly::ClashesWithManuscript(BOOK.into()),
        ),
        (
            "reserved",
            Box::new(|b| b.chapters.push(("~notes".into(), "x".into()))),
            LegacyAnomaly::BadId("~notes".into()),
        ),
        (
            "chapter parent",
            Box::new(|b| {
                b.children.insert("c1".into(), vec!["n3".into()]);
                b.root_order.retain(|n| n != "n3");
            }),
            LegacyAnomaly::ParentNotANote("c1".into()),
        ),
    ];
    for (name, damage, expected) in cases {
        let mut b = book();
        damage(&mut b);
        let refused = project_from_book(BOOK, &b)
            .err()
            .unwrap_or_else(|| panic!("{name} accepted"));
        assert!(
            refused.anomalies.contains(&expected),
            "{name}: {:?}",
            refused.anomalies
        );
    }
}

// ── Concurrency ──────────────────────────────────────────────────────────────

/// Two replicas of one project, as two devices would hold it.
fn replicas() -> (Project, Project) {
    let bytes = project().save();
    (
        Project::load(&bytes).unwrap(),
        Project::load(&bytes).unwrap(),
    )
}

fn converge(a: &mut Project, b: &mut Project) {
    a.merge(b).unwrap();
    b.merge(a).unwrap();
    assert_eq!(a.tree(), b.tree(), "replicas must agree");
}

#[test]
fn crossed_moves_undo_the_later_one_on_every_replica() {
    let (mut a, mut b) = replicas();
    // a: n3 under n2 (in n1's subtree). b: n1 under n3.
    a.move_to(&id("n3"), &id("n2"), 0).unwrap();
    b.move_to(&id("n1"), &id("n3"), 0).unwrap();
    let stamp_a = a.tree().record("n3").unwrap().loc.clone().unwrap().stamp;
    let stamp_b = b.tree().record("n1").unwrap().loc.clone().unwrap().stamp;
    converge(&mut a, &mut b);

    let tree = a.tree();
    assert_eq!(tree.undone().len(), 1);
    let later = if stamp_a > stamp_b { "n3" } else { "n1" };
    assert_eq!(
        tree.undone()[0].node.as_str(),
        later,
        "the later stamp is the one undone"
    );
    assert!(
        tree.recovered().is_empty(),
        "it went back to prev, not to the notes root"
    );
    if later == "n1" {
        assert_eq!(tree.parent("n1").map(NodeId::as_str), Some(NOTES_ROOT));
        assert_eq!(tree.parent("n3"), Some(&id("n2")));
    } else {
        assert_eq!(tree.parent("n3").map(NodeId::as_str), Some(NOTES_ROOT));
        assert_eq!(tree.parent("n1"), Some(&id("n3")), "b's move stands");
        assert_eq!(tree.parent("n2"), Some(&id("n1")));
    }
    // Still exactly one of everything.
    assert_eq!(tree.len(), a.node_ids().len());
}

#[test]
fn a_move_into_a_concurrently_deleted_subtree_is_recovered() {
    let (mut a, mut b) = replicas();
    let gone = a.delete_subtree(&id("n1")).unwrap();
    assert_eq!(gone.len(), 3, "n1, n2, n4");
    b.move_to(&id("n3"), &id("n4"), 0).unwrap();
    converge(&mut a, &mut b);

    let tree = a.tree();
    assert_eq!(tree.parent("n3").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n3"), Some(&Recovery::ParentMissing));
    assert!(!tree.contains("n1") && !tree.contains("n4"));
}

#[test]
fn a_chapter_moved_into_a_deleted_note_never_counts() {
    let (mut a, mut b) = replicas();
    a.delete_subtree(&id("n3")).unwrap();
    b.move_to(&id("c2"), &id("n3"), 0).unwrap();
    converge(&mut a, &mut b);
    let tree = a.tree();
    assert!(tree.is_recovered("c2"));
    assert!(!tree.included("c2"));
    assert!(
        matches!(check_legacy(&a), Err(LegacyRefusal::NotFlat(_))),
        "a chapter body in notes is not legacy-safe"
    );
}

#[test]
fn concurrent_moves_of_one_node_take_the_highest_stamp_not_automerges_pick() {
    let (mut a, mut b) = replicas();
    // a makes many Automerge ops but only one placement: its op ids run high.
    for i in 0..40 {
        a.set_fields(&id("n1"), |r| r.title = format!("Characters {i}"))
            .unwrap();
    }
    a.move_node(&id("n4"), &id("n3"), PosKey::first()).unwrap();
    // b makes three placements first, so its stamp counter runs higher.
    for _ in 0..3 {
        b.move_to(&id("c1"), &id(BOOK), 2).unwrap();
        b.move_to(&id("c1"), &id(BOOK), 0).unwrap();
    }
    b.move_node(&id("n4"), &id(NOTES_ROOT), PosKey::first())
        .unwrap();
    converge(&mut a, &mut b);

    // Automerge's own winner is a's value…
    let nodes = get_obj(a.doc(), &ROOT, "nodes").unwrap();
    let n4 = get_obj(a.doc(), &nodes, "n4").unwrap();
    let automerge_pick = Loc::from_json(&get_str(a.doc(), &n4, "loc").unwrap()).unwrap();
    assert_eq!(
        automerge_pick.parent,
        id("n3"),
        "the test needs Automerge to prefer the other value"
    );
    assert_eq!(
        all_locs(a.doc(), &n4).len(),
        2,
        "both values are still there"
    );
    // …but the tree uses the highest stamp, on both replicas.
    for replica in [&a, &b] {
        assert_eq!(
            replica.tree().parent("n4").map(NodeId::as_str),
            Some(NOTES_ROOT)
        );
    }
}

#[test]
fn local_moves_refuse_cycles_before_writing() {
    let mut p = project();
    let mut before = p.save();
    assert_eq!(
        p.move_node(&id("n1"), &id("n2"), PosKey::first()),
        Err(ProjectError::Move(MoveRefusal::IntoOwnSubtree))
    );
    assert_eq!(
        p.move_node(&id(BOOK), &id(NOTES_ROOT), PosKey::first()),
        Err(ProjectError::Move(MoveRefusal::ManuscriptRootsDoNotMove))
    );
    assert_eq!(p.save(), std::mem::take(&mut before), "nothing written");
    assert_eq!(
        p.set_fields(&id("n1"), |r| r.kind = Kind::Manuscript),
        Err(ProjectError::FixedField("kind"))
    );
}

#[test]
fn creating_nodes_validates_ids_and_parents() {
    let mut p = project();
    let scene = NodeRecord::new("s1", Kind::Node);
    p.create_at(scene.clone(), &id("c2"), 0).unwrap();
    assert_eq!(p.tree().parent("s1"), Some(&id("c2")));
    assert_eq!(p.tree().depth("s1"), Some(2));
    assert_eq!(
        p.create_at(scene, &id("c2"), 0),
        Err(ProjectError::IdInUse(id("s1")))
    );
    assert_eq!(
        p.create_node(
            NodeRecord::new("x", Kind::Node),
            &id("ghost"),
            PosKey::first()
        )
        .map(|_| ()),
        Err(ProjectError::Move(MoveRefusal::NoSuchParent))
    );
    assert_eq!(
        p.create_node(
            NodeRecord::new("~x", Kind::Node),
            &id(NOTES_ROOT),
            PosKey::first()
        )
        .map(|_| ()),
        Err(ProjectError::BadId(id("~x")))
    );
    p.create_manuscript(
        &id("draft2"),
        "Draft two",
        &ManuscriptMeta::default(),
        PosKey::parse("W").unwrap(),
    )
    .unwrap();
    assert_eq!(p.tree().manuscripts(), &[id(BOOK), id("draft2")]);
}

// ── apply_legacy_edit ────────────────────────────────────────────────────────

fn edit(p: &mut Project, f: impl FnOnce(&mut BookStructure)) -> Result<bool, LegacyRefusal> {
    let before = legacy_view(p);
    let mut after = before.clone();
    f(&mut after);
    let r = apply_legacy_edit(p, &before, &after);
    if r.is_ok() {
        assert_eq!(legacy_view(p), after);
    }
    r
}

#[test]
fn legacy_edits_land_as_tree_operations() {
    let mut p = project();
    assert_eq!(
        edit(&mut p, |b| b.chapters[1].1 = "The Calm".into()),
        Ok(true)
    );
    assert_eq!(edit(&mut p, |b| b.chapters.swap(0, 2)), Ok(true));
    assert_eq!(
        edit(&mut p, |b| b
            .chapters
            .insert(1, ("c9".into(), "Interlude".into()))),
        Ok(true)
    );
    assert_eq!(
        p.tree().record("c9").unwrap().body.as_deref(),
        Some("chapter:c9")
    );
    assert_eq!(
        edit(&mut p, |b| {
            b.chapters.retain(|(c, _)| c != "c2");
        }),
        Ok(true)
    );
    assert_eq!(
        edit(&mut p, |b| b.add_note(
            "n5",
            "Weather",
            Some("n3"),
            Some("grey")
        )),
        Ok(true)
    );
    assert_eq!(
        edit(&mut p, |b| b.move_note("n2", None, 0).unwrap()),
        Ok(true)
    );
    assert_eq!(
        edit(&mut p, |b| {
            b.remove_note_subtree("n1");
        }),
        Ok(true)
    );
    assert_eq!(
        edit(&mut p, |b| {
            b.note_entities.insert("n5".into());
        }),
        Ok(true)
    );
    assert_eq!(edit(&mut p, |b| b.title = "Renamed".into()), Ok(true));
    assert_eq!(
        p.tree().record(BOOK).unwrap().title,
        "Renamed",
        "the manuscript root follows the book title"
    );
    assert_eq!(
        edit(&mut p, |b| b.font_settings_json = "{}".into()),
        Ok(true)
    );
    assert!(p.tree().undone().is_empty() && p.tree().recovered().is_empty());
}

#[test]
fn a_reorder_rewrites_only_what_moved() {
    let mut p = project();
    let before: BTreeMap<String, Option<Loc>> = p
        .records()
        .into_iter()
        .map(|r| (r.id.0.clone(), r.loc))
        .collect();
    // c3 to the front: c1 and c2 keep their keys.
    edit(&mut p, |b| {
        let c3 = b.chapters.pop().unwrap();
        b.chapters.insert(0, c3);
    })
    .unwrap();
    let changed: Vec<String> = p
        .records()
        .into_iter()
        .filter(|r| before.get(&r.id.0) != Some(&r.loc))
        .map(|r| r.id.0)
        .collect();
    assert_eq!(changed, vec!["c3".to_string()]);
}

#[test]
fn swapping_parent_and_child_replays_in_order() {
    // n2 out from under n1 to the root, then n1 under n2: one edit, two moves that
    // only work in that order.
    let mut p = project();
    edit(&mut p, |b| {
        b.move_note("n2", None, 0).unwrap();
        b.move_note("n1", Some("n2"), 0).unwrap();
    })
    .unwrap();
    assert!(p.tree().undone().is_empty());
}

#[test]
fn an_unchanged_edit_writes_nothing() {
    let mut p = project();
    let bytes = p.save();
    assert_eq!(edit(&mut p, |_| {}), Ok(false));
    assert_eq!(p.save(), bytes);
}

#[test]
fn a_stale_before_is_refused() {
    let mut p = project();
    let stale = legacy_view(&p);
    edit(&mut p, |b| b.chapters[0].1 = "Moved on".into()).unwrap();
    let mut after = stale.clone();
    after.chapters[1].1 = "x".into();
    assert_eq!(
        apply_legacy_edit(&mut p, &stale, &after),
        Err(LegacyRefusal::Stale)
    );
}

#[test]
fn a_nested_manuscript_is_refused_and_left_untouched() {
    let mut p = project();
    p.create_at(NodeRecord::new("s1", Kind::Node), &id("c2"), 0)
        .unwrap();
    let bytes = p.save();
    assert!(matches!(
        edit(&mut p, |b| b.title = "x".into()),
        Err(LegacyRefusal::NotFlat(_))
    ));
    assert_eq!(p.save(), bytes);

    let mut p = project();
    p.set_fields(&id("c1"), |r| r.excluded = true).unwrap();
    assert!(matches!(
        edit(&mut p, |b| b.title = "x".into()),
        Err(LegacyRefusal::NotFlat(_))
    ));
}

#[test]
fn malformed_kind_changing_and_reused_ids_are_refused() {
    let mut p = project();
    assert!(matches!(
        edit(&mut p, |b| {
            b.note_titles.insert("n9".into(), "Unfiled".into());
        }),
        Err(LegacyRefusal::Malformed(_))
    ));
    assert_eq!(
        edit(&mut p, |b| {
            b.remove_note_subtree("n3");
            b.chapters.push(("n3".into(), "Was a note".into()));
        }),
        Err(LegacyRefusal::ChangesKind("n3".into()))
    );
    // A node the legacy view cannot see (in a second manuscript) keeps its id.
    p.create_manuscript(
        &id("draft2"),
        "Draft two",
        &ManuscriptMeta::default(),
        PosKey::parse("W").unwrap(),
    )
    .unwrap();
    p.create_at(NodeRecord::new("hidden", Kind::Node), &id("draft2"), 0)
        .unwrap();
    assert_eq!(
        edit(&mut p, |b| b
            .chapters
            .push(("hidden".into(), "Clash".into()))),
        Err(LegacyRefusal::IdInUse("hidden".into()))
    );
    assert_eq!(
        edit(&mut p, |b| b.chapters[0].1 = "Fine".into()),
        Ok(true),
        "a second manuscript is not a refusal"
    );
}

#[test]
fn a_legacy_edit_merges_with_a_concurrent_one() {
    let (mut a, mut b) = replicas();
    edit(&mut a, |s| s.chapters[0].1 = "Opening, revised".into()).unwrap();
    edit(&mut b, |s| s.chapters.reverse()).unwrap();
    converge(&mut a, &mut b);
    let chapters = legacy_view(&a).chapters;
    assert_eq!(
        chapters,
        vec![
            ("c3".to_string(), "Aftermath".to_string()),
            ("c2".to_string(), "The Storm".to_string()),
            ("c1".to_string(), "Opening, revised".to_string()),
        ]
    );
}
