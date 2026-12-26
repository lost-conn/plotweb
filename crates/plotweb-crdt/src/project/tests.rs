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
    let m = project_from_book(BOOK, &book()).unwrap();
    assert!(m.fixes.is_empty());
    assert_eq!(m.book, book());
    m.project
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
    let m = project_from_book(BOOK, &b).unwrap();
    assert!(m.fixes.is_empty());
    assert_eq!(legacy_view(&m.project), b);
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
        legacy_view(&project_from_book(BOOK, &chapters_only).unwrap().project),
        chapters_only
    );

    let mut notes_only = book();
    notes_only.chapters.clear();
    assert_eq!(
        legacy_view(&project_from_book(BOOK, &notes_only).unwrap().project),
        notes_only
    );
}

#[test]
fn stray_metadata_is_dropped_and_reported() {
    let mut b = book();
    b.note_colors.insert("ghost".into(), "blue".into());
    b.collapsed.insert("c1".into());
    let m = project_from_book(BOOK, &b).unwrap();
    assert_eq!(
        m.fixes,
        vec![
            MigrationFix::DroppedStrayMetadata {
                field: "collapsed",
                id: "c1".into()
            },
            MigrationFix::DroppedStrayMetadata {
                field: "colors",
                id: "ghost".into()
            },
        ]
    );
    assert_eq!(m.book, book());
    assert_eq!(legacy_view(&m.project), book());
}

fn entry(parent: Option<&str>, id: &str, why: DropReason) -> MigrationFix {
    MigrationFix::DroppedEntry {
        parent: parent.map(str::to_string),
        id: id.into(),
        why,
    }
}

#[test]
fn a_damaged_book_is_repaired_and_every_repair_reported() {
    let mut b = book();
    // Unfiled: n9 is a titled note filed nowhere.
    b.note_titles.insert("n9".into(), "Lost".into());
    // A ghost reference, and a chapter's id filed as a note.
    b.root_order.push("ghost".into());
    b.children.get_mut("n1").unwrap().push("c2".into());
    // Filed twice: n2 again at the root, after its first filing under n1.
    b.root_order.push("n2".into());
    // A chapter listed twice.
    b.chapters.push(("c1".into(), "Opening (again)".into()));
    // A child list under a chapter, holding a note that is filed nowhere else.
    b.note_titles.insert("n8".into(), "Under a chapter".into());
    b.children.insert("c3".into(), vec!["n8".into()]);
    // A loop nobody reaches: n6 > n7 > n6.
    b.note_titles.insert("n6".into(), "Loop A".into());
    b.note_titles.insert("n7".into(), "Loop B".into());
    b.children.insert("n6".into(), vec!["n7".into()]);
    b.children.insert("n7".into(), vec!["n6".into()]);
    // An empty list.
    b.children.insert("n4".into(), vec![]);

    let m = project_from_book(BOOK, &b).unwrap();
    assert_eq!(
        m.fixes,
        vec![
            MigrationFix::DroppedDuplicateChapter("c1".into()),
            MigrationFix::DroppedEmptyChildList("n4".into()),
            entry(Some("n1"), "c2", DropReason::NotANote),
            entry(None, "ghost", DropReason::NotANote),
            entry(None, "n2", DropReason::AlreadyFiled),
            entry(Some("c3"), "n8", DropReason::ParentNotANote),
            MigrationFix::Refiled("n8".into()),
            MigrationFix::Refiled("n6".into()),
            entry(Some("n7"), "n6", DropReason::AlreadyFiled),
            MigrationFix::Refiled("n9".into()),
        ]
    );
    let fixed = &m.book;
    assert_eq!(fixed.chapters, book().chapters, "the first listing stays");
    assert_eq!(fixed.root_order, ["n1", "n3", "n8", "n6", "n9"]);
    assert_eq!(fixed.children["n1"], ["n2", "n4"]);
    assert_eq!(fixed.children["n6"], ["n7"]);
    assert!(!fixed.children.contains_key("n7") && !fixed.children.contains_key("c3"));
    assert_eq!(
        fixed.note_titles, b.note_titles,
        "every titled note survives"
    );
    assert!(legacy_anomalies(fixed, BOOK).is_empty());
    assert_eq!(legacy_view(&m.project), m.book);
    assert_eq!(check_legacy(&m.project), Ok(()));
}

#[test]
fn notes_nested_too_deep_are_refiled_at_the_root() {
    let mut b = BookStructure::default();
    let mut parent: Option<String> = None;
    for i in 0..(MAX_DEPTH + 3) {
        let id = format!("d{i}");
        b.note_titles.insert(id.clone(), id.clone());
        match &parent {
            None => b.root_order.push(id.clone()),
            Some(p) => {
                b.children.insert(p.clone(), vec![id.clone()]);
            }
        }
        parent = Some(id);
    }
    let m = project_from_book(BOOK, &b).unwrap();
    let cut = format!("d{MAX_DEPTH}");
    assert_eq!(
        m.fixes,
        vec![
            entry(
                Some(&format!("d{}", MAX_DEPTH - 1)),
                &cut,
                DropReason::TooDeep
            ),
            MigrationFix::Refiled(cut.clone()),
        ]
    );
    assert_eq!(m.book.root_order, ["d0".to_string(), cut]);
    assert_eq!(legacy_view(&m.project), m.book);
    assert!(m.project.tree().recovered().is_empty());
}

/// A named way to damage a book, and the anomaly it must be refused for.
type Damage = (&'static str, Box<dyn Fn(&mut BookStructure)>, LegacyAnomaly);

#[test]
fn a_book_no_repair_can_keep_whole_is_refused() {
    let cases: Vec<Damage> = vec![
        (
            "both",
            Box::new(|b| b.chapters.push(("n3".into(), "x".into()))),
            LegacyAnomaly::ChapterIsAlsoNote("n3".into()),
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
            "reserved note",
            Box::new(|b| {
                b.note_titles.insert("~trash".into(), "x".into());
            }),
            LegacyAnomaly::BadId("~trash".into()),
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

#[test]
fn migrating_one_book_twice_writes_the_identical_change() {
    let mut a = project();
    let mut b = project();
    assert_eq!(a.save(), b.save(), "byte-identical seeds");
    let seed = seed_actor(BOOK).to_hex_string();
    assert_ne!(a.actor(), seed, "later writes are a fresh actor's");
    assert_ne!(a.actor(), b.actor());
    {
        let changes = a.doc_mut().get_changes(&[]);
        assert_eq!(changes.len(), 1, "one change");
        assert_eq!(changes[0].actor_id().to_hex_string(), seed);
        assert_eq!(changes[0].timestamp(), 0);
        assert_eq!(changes[0].message().map(String::as_str), Some(SEED_MESSAGE));
    }

    // Two servers migrate the same book and each takes an edit; merging them is a
    // plain merge, not two concatenated projects (D8).
    edit(&mut a, |s| s.chapters[0].1 = "Edited on A".into()).unwrap();
    edit(&mut b, |s| s.add_note("n5", "Added on B", None, None)).unwrap();
    converge(&mut a, &mut b);
    let view = legacy_view(&a);
    assert_eq!(view.chapters.len(), 3, "not six");
    assert_eq!(view.chapters[0].1, "Edited on A");
    assert_eq!(
        view.note_titles.get("n5").map(String::as_str),
        Some("Added on B")
    );
    assert_eq!(view.note_titles.len(), 5);
    assert_eq!(
        a.doc_mut().get_changes(&[]).len(),
        3,
        "the seed once, and one edit from each"
    );
    assert_ne!(
        reload(&mut a).actor(),
        seed,
        "a loaded copy is another actor"
    );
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

/// Every node's loc, by id.
fn locs(p: &Project) -> BTreeMap<String, Option<Loc>> {
    p.records()
        .into_iter()
        .map(|r| (r.id.0.clone(), r.loc))
        .collect()
}

/// The ids whose loc differs between two snapshots.
fn moved(before: &BTreeMap<String, Option<Loc>>, p: &Project) -> Vec<String> {
    locs(p)
        .into_iter()
        .filter(|(id, l)| before.get(id) != Some(l))
        .map(|(id, _)| id)
        .collect()
}

#[test]
fn deleting_writes_only_the_deleted_node_and_keeps_everything() {
    let mut p = project();
    let before = locs(&p);
    let changes = p.doc_mut().get_changes(&[]).len();
    let gone = p.delete_subtree(&id("n1")).unwrap();
    assert_eq!(ids(&gone), ["n1", "n2", "n4"]);
    assert_eq!(moved(&before, &p), ["n1"], "one loc written");
    assert_eq!(
        p.doc_mut().get_changes(&[]).len(),
        changes + 1,
        "one change"
    );
    assert_eq!(p.node_ids().len(), 8, "no key removed");
    let tree = p.tree();
    assert!(tree.is_deleted("n2") && tree.is_deleted("n4"));
    assert_eq!(ids(tree.trash()), ["n1"]);
    let view = legacy_view(&p);
    assert_eq!(view.root_order, ["n3"]);
    assert!(!view.note_titles.contains_key("n2"));
    assert_eq!(
        p.delete_subtree(&id("n2")),
        Err(ProjectError::Deleted(id("n2")))
    );

    // Restoring puts it back where it was, subtree and all.
    assert_eq!(p.restore(&id("n1")), Ok(id(NOTES_ROOT)));
    assert_eq!(legacy_view(&p), book());
    assert_eq!(
        p.restore(&id("n1")),
        Err(ProjectError::NotInTrash(id("n1")))
    );
}

fn ids(list: &[NodeId]) -> Vec<&str> {
    list.iter().map(NodeId::as_str).collect()
}

#[test]
fn alice_survives_a_concurrent_delete_of_her_folder() {
    // A deletes "Characters" (n1: Alice n2, Bob n4) while B drags Alice to the notes
    // root. Alice was moved out on B, so she must survive; Bob goes with the folder.
    let (mut a, mut b) = replicas();
    a.delete_subtree(&id("n1")).unwrap();
    b.move_to(&id("n2"), &id(NOTES_ROOT), 0).unwrap();
    converge(&mut a, &mut b);

    let tree = a.tree();
    assert!(tree.is_live("n2"), "Alice survives");
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(a.tree().record("n2").unwrap().title, "Alice");
    assert!(tree.is_deleted("n1") && tree.is_deleted("n4"));
    assert!(tree.recovered().is_empty() && tree.undone().is_empty());
    let view = legacy_view(&a);
    assert_eq!(view.root_order, ["n2", "n3"]);
    assert!(!view.note_titles.contains_key("n4"));
    assert_eq!(check_legacy(&a), Ok(()));
}

#[test]
fn alice_survives_it_through_the_legacy_adapter_too() {
    // The same race, as P2 would see it: two legacy edits, a subtree removal and a
    // re-filing, made against the same view on two replicas.
    let (mut a, mut b) = replicas();
    edit(&mut a, |s| {
        s.remove_note_subtree("n1");
    })
    .unwrap();
    edit(&mut b, |s| s.move_note("n2", None, 0).unwrap()).unwrap();
    converge(&mut a, &mut b);
    let view = legacy_view(&a);
    assert_eq!(view.root_order, ["n2", "n3"]);
    assert_eq!(
        view.note_titles.get("n2").map(String::as_str),
        Some("Alice")
    );
    assert!(!view.note_titles.contains_key("n1") && !view.note_titles.contains_key("n4"));
}

#[test]
fn a_legacy_removal_trashes_only_the_removed_roots() {
    let mut p = project();
    let before = locs(&p);
    edit(&mut p, |s| {
        s.remove_note_subtree("n1");
        s.chapters.retain(|(c, _)| c != "c2");
    })
    .unwrap();
    assert_eq!(moved(&before, &p), ["c2", "n1"], "not n2 or n4");
    assert!(p.tree().is_deleted("n4"));
}

#[test]
fn a_restore_from_history_brings_trashed_nodes_back() {
    let mut p = project();
    let snapshot = legacy_view(&p);
    edit(&mut p, |s| {
        s.remove_note_subtree("n1");
        s.chapters.remove(0);
        s.note_titles.insert("n3".into(), "Places, renamed".into());
    })
    .unwrap();
    // Restoring the old version is an edit whose `after` is the snapshot: n1, n2, n4
    // and c1 come back out of the trash (same ids), not as new nodes.
    let nodes = p.node_ids().len();
    let before = legacy_view(&p);
    assert_eq!(apply_legacy_edit(&mut p, &before, &snapshot), Ok(true));
    assert_eq!(legacy_view(&p), snapshot);
    assert_eq!(p.node_ids().len(), nodes, "nothing re-created");
    assert!(p.tree().trash().is_empty());

    // A node only partly restored: n1 back without Bob, who stays in the trash.
    edit(&mut p, |s| {
        s.remove_note_subtree("n1");
    })
    .unwrap();
    let mut partial = snapshot.clone();
    partial.remove_note_subtree("n4");
    let before = legacy_view(&p);
    assert_eq!(apply_legacy_edit(&mut p, &before, &partial), Ok(true));
    assert_eq!(legacy_view(&p), partial);
    assert!(p.tree().is_deleted("n4"));
}

#[test]
fn a_trashed_node_cannot_come_back_as_the_other_kind() {
    let mut p = project();
    edit(&mut p, |s| {
        s.remove_note_subtree("n3");
    })
    .unwrap();
    assert_eq!(
        edit(&mut p, |s| s
            .chapters
            .push(("n3".into(), "Was a note".into()))),
        Err(LegacyRefusal::ChangesKind("n3".into()))
    );
}

#[test]
fn a_move_into_a_concurrently_deleted_subtree_reappears_at_notes() {
    let (mut a, mut b) = replicas();
    let gone = a.delete_subtree(&id("n1")).unwrap();
    assert_eq!(gone.len(), 3, "n1, n2, n4");
    b.move_to(&id("n3"), &id("n4"), 0).unwrap();
    converge(&mut a, &mut b);

    let tree = a.tree();
    assert!(tree.is_live("n3"), "never lost from view");
    assert_eq!(tree.parent("n3").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n3"), Some(&Recovery::ParentDeleted));
    assert!(tree.is_deleted("n1") && tree.is_deleted("n2") && tree.is_deleted("n4"));
    // Restoring the folder takes n3 back to where b put it — once, unflagged.
    a.restore(&id("n1")).unwrap();
    let tree = a.tree();
    assert_eq!(tree.parent("n3"), Some(&id("n4")));
    assert!(tree.recovered().is_empty());
    assert_eq!(ids(tree.top_notes()), ["n1"]);
}

#[test]
fn a_chapter_moved_into_a_deleted_note_never_counts() {
    let (mut a, mut b) = replicas();
    a.delete_subtree(&id("n3")).unwrap();
    b.move_to(&id("c2"), &id("n3"), 0).unwrap();
    converge(&mut a, &mut b);
    let tree = a.tree();
    assert!(tree.is_live("c2"));
    assert_eq!(tree.recovered().get("c2"), Some(&Recovery::ParentDeleted));
    assert!(!tree.included("c2"));
    let chapters: Vec<String> = legacy_view(&a).chapters.into_iter().map(|c| c.0).collect();
    assert_eq!(chapters, ["c1", "c3"]);
    // A chapter in the notes tree is not a shape the legacy adapter can write through.
    assert!(check_legacy(&a).is_err());
}

/// Three replicas of the project with two parts added to its manuscript: Part 2 (p2)
/// holding chapter 6 and Part 3 (p3) holding chapter 7.
fn with_parts() -> [Project; 3] {
    let mut p = project();
    let record = |node: &str, title: &str| {
        let mut r = NodeRecord::new(node, Kind::Node);
        r.title = title.into();
        r
    };
    p.create_at(record("p2", "Part 2"), &id(BOOK), 3).unwrap();
    p.create_at(record("p3", "Part 3"), &id(BOOK), 4).unwrap();
    p.create_at(record("c6", "Chapter 6"), &id("p2"), 0)
        .unwrap();
    p.create_at(record("c7", "Chapter 7"), &id("p3"), 0)
        .unwrap();
    let bytes = p.save();
    [(); 3].map(|_| Project::load(&bytes).unwrap())
}

#[test]
fn a_chapter_moved_into_a_concurrently_deleted_part_reappears_at_notes() {
    // A deletes Part 2 while B, not having seen that, moves chapter 7 from Part 3 into
    // Part 2. C hears of both in the other order.
    let [mut a, mut b, mut c] = with_parts();
    a.delete_subtree(&id("p2")).unwrap();
    b.move_to(&id("c7"), &id("p2"), 1).unwrap();
    c.merge(&mut b).unwrap();
    c.merge(&mut a).unwrap();
    converge(&mut a, &mut b);
    assert_eq!(c.tree(), a.tree(), "every replica agrees");

    for p in [&a, &b, &c] {
        let tree = p.tree();
        assert!(tree.is_live("c7"), "chapter 7 is never lost from view");
        assert_eq!(tree.parent("c7").map(NodeId::as_str), Some(NOTES_ROOT));
        assert_eq!(tree.recovered().get("c7"), Some(&Recovery::ParentDeleted));
        assert!(!tree.included("c7"), "recovered: excluded");
        assert!(tree.is_deleted("p2") && tree.is_deleted("c6"));
        assert!(tree.children("p3").is_empty());
    }

    // Restoring Part 2 brings chapter 7 back to where B put it, after chapter 6: once.
    a.restore(&id("p2")).unwrap();
    let tree = a.tree();
    assert_eq!(ids(tree.children("p2")), ["c6", "c7"]);
    assert!(tree.recovered().is_empty());
    assert!(tree.included("c7"));
    assert_eq!(tree.len(), a.node_ids().len());
}

#[test]
fn a_chapter_already_in_the_deleted_part_goes_with_it() {
    // Chapter 6 was in Part 2 before the delete; B renaming it meanwhile is not a move,
    // so it is deleted with the part — renamed, and restorable.
    let [mut a, mut b, _] = with_parts();
    a.delete_subtree(&id("p2")).unwrap();
    b.set_fields(&id("c6"), |r| r.title = "Chapter Six".into())
        .unwrap();
    converge(&mut a, &mut b);
    let tree = a.tree();
    assert!(tree.is_deleted("c6"));
    assert_eq!(tree.parent("c6"), Some(&id("p2")));
    assert!(tree.recovered().is_empty());
    assert_eq!(tree.record("c6").unwrap().title, "Chapter Six");
}

#[test]
fn a_delete_and_a_move_of_one_node_take_the_higher_stamp() {
    let (mut a, mut b) = replicas();
    a.delete_subtree(&id("n3")).unwrap();
    // b moves n3 twice, so its stamp is the higher one.
    b.move_to(&id("n3"), &id("n1"), 0).unwrap();
    b.move_to(&id("n3"), &id("n1"), 1).unwrap();
    converge(&mut a, &mut b);
    assert!(a.tree().is_live("n3"));
    assert_eq!(a.tree().parent("n3"), Some(&id("n1")));
}

#[test]
fn composite_writes_are_one_change_each() {
    let mut p = project();
    let count = |p: &mut Project| p.doc_mut().get_changes(&[]).len();
    let start = count(&mut p);
    p.create_at(NodeRecord::new("x", Kind::Node), &id("n1"), 0)
        .unwrap();
    p.move_to(&id("x"), &id(NOTES_ROOT), 0).unwrap();
    p.delete_subtree(&id("x")).unwrap();
    p.restore(&id("x")).unwrap();
    assert_eq!(count(&mut p), start + 4);
    // A refused one writes nothing at all.
    let bytes = p.save();
    assert!(p.move_to(&id("n1"), &id("n2"), 0).is_err());
    assert!(
        p.create_at(NodeRecord::new("x", Kind::Node), &id("n1"), 0)
            .is_err()
    );
    assert_eq!(p.save(), bytes);
}

#[test]
fn concurrent_inserts_at_one_spot_never_tie() {
    let (mut a, mut b) = replicas();
    a.create_at(NodeRecord::new("from-a", Kind::Node), &id(BOOK), 1)
        .unwrap();
    b.create_at(NodeRecord::new("from-b", Kind::Node), &id(BOOK), 1)
        .unwrap();
    converge(&mut a, &mut b);
    let tree = a.tree();
    let (ka, kb) = (
        tree.get("from-a").unwrap().pos.clone(),
        tree.get("from-b").unwrap().pos.clone(),
    );
    assert_ne!(ka, kb);
    let order: Vec<&str> = tree.children(BOOK).iter().map(NodeId::as_str).collect();
    assert_eq!(order[0], "c1");
    assert_eq!(order[3], "c2", "both land between c1 and c2");
}

#[test]
fn an_unreadable_winning_loc_is_flagged_left_alone_and_replaced_only_by_the_user() {
    let mut p = project();
    // A newer build moves n3 with a loc this build cannot read, and a stamp above
    // everything here.
    let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
    let n3 = get_obj(p.doc(), &nodes, "n3").unwrap();
    let newer = r#"{"parent":"n1","pos":{"v2":"V"},"stamp":{"counter":40,"actor":"ff"}}"#;
    p.doc_mut().put(&n3, "loc", newer).unwrap();
    let tree = p.tree();
    assert_eq!(
        tree.recovered().get("n3"),
        Some(&Recovery::UnreadableLocation)
    );
    assert_eq!(p.next_stamp().counter, 41, "its counter still counts");
    assert!(matches!(check_legacy(&p), Err(LegacyRefusal::Unreadable(n)) if n == "n3"));

    // Nothing rewrites it implicitly: other writes (which settle) leave it alone.
    p.move_to(&id("n4"), &id(NOTES_ROOT), 0).unwrap();
    assert_eq!(raw_locs(p.doc(), &n3), [newer]);

    // But the user may move it — or delete it — and that writes a fresh loc over it.
    let mut moved = reload(&mut p);
    moved.move_to(&id("n3"), &id("n1"), 0).unwrap();
    let tree = moved.tree();
    assert_eq!(tree.parent("n3"), Some(&id("n1")));
    assert!(!tree.record("n3").unwrap().loc_unreadable);
    assert!(tree.recovered().is_empty());
    let mut deleted = reload(&mut p);
    deleted.delete_subtree(&id("n3")).unwrap();
    assert!(deleted.tree().is_deleted("n3"));

    // A counter past the safe range is unreadable too, and does not poison the next
    // stamp. (A hostile peer can keep writing such values; they rank above every real
    // stamp, so its concurrent writes win — convergent, but only that peer's way.)
    let mut p = project();
    let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
    let n4 = get_obj(p.doc(), &nodes, "n4").unwrap();
    let huge = Loc {
        stamp: Stamp {
            counter: u64::MAX,
            actor: "ff".into(),
        },
        ..p.tree().record("n4").unwrap().loc.clone().unwrap()
    };
    p.doc_mut().put(&n4, "loc", huge.to_json()).unwrap();
    assert!(p.tree().record("n4").unwrap().loc_unreadable);
    assert_eq!(p.next_stamp().counter, 2);
    // A float counter likewise; and the user can still delete the node.
    p.doc_mut()
        .put(
            &n4,
            "loc",
            r#"{"parent":"n1","pos":"W","stamp":{"counter":1.5,"actor":"ff"}}"#,
        )
        .unwrap();
    assert!(p.tree().record("n4").unwrap().loc_unreadable);
    p.delete_subtree(&id("n4")).unwrap();
    assert!(p.tree().is_deleted("n4"));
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
        raw_locs(a.doc(), &n4).len(),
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

// ── Settling undone moves ────────────────────────────────────────────────────

/// Make n1's move undone on `a` and `b`: b moves n1 under n3 (with the higher
/// stamp: b writes twice) while a moves n3 under n2, inside n1's subtree. After
/// merging, n1 is back at the notes root, n3 under n2 under n1, and n1's winning loc
/// still names n3.
fn cross_n1_and_n3(a: &mut Project, b: &mut Project) {
    a.move_to(&id("n3"), &id("n2"), 0).unwrap();
    b.move_to(&id("n1"), &id(NOTES_ROOT), 1).unwrap();
    b.move_to(&id("n1"), &id("n3"), 0).unwrap();
    converge(a, b);
    let tree = a.tree();
    let undone: Vec<&str> = tree.undone().iter().map(|u| u.node.as_str()).collect();
    assert_eq!(undone, ["n1"]);
    assert_eq!(tree.parent("n1").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.parent("n3"), Some(&id("n2")));
    assert_eq!(
        tree.record("n1").unwrap().loc.as_ref().unwrap().parent,
        id("n3")
    );
}

fn with_an_undone_move() -> (Project, Project) {
    let (mut a, mut b) = replicas();
    cross_n1_and_n3(&mut a, &mut b);
    (a, b)
}

#[test]
fn moving_the_node_an_undone_move_named_lands_and_revives_nothing() {
    // The shape proptest found: n1's undone move names n3, n3 sits inside n1's
    // subtree, and n3 is moved under n4 (also in n1's subtree).
    let (mut a, _) = with_an_undone_move();
    let before = a.tree();

    // Without settling, n3's new loc revives n1's old move (n3 is no longer placed
    // when the replay reaches it), n3's own move becomes the cycle, and it is undone:
    // the move does not land, and the safety net says so.
    let mut raw = reload(&mut a);
    let pos = before.plan_insert("n4", 0, &id("n3"), &raw.salt()).unwrap();
    raw.move_node(&id("n3"), &id("n4"), pos).unwrap();
    assert_ne!(
        raw.tree().parent("n3"),
        Some(&id("n4")),
        "the old move revived"
    );
    assert_eq!(
        raw.check_landed(&before, &id("n3"), &id("n4")),
        Err(ProjectError::DidNotLand(id("n3")))
    );

    // move_to settles n1 first, in the same change, and the move lands.
    let locs_before = locs(&a);
    let changes = a.doc_mut().get_changes(&[]).len();
    a.move_to(&id("n3"), &id("n4"), 0).unwrap();
    let tree = a.tree();
    assert_eq!(tree.parent("n3"), Some(&id("n4")));
    assert_eq!(
        tree.parent("n1").map(NodeId::as_str),
        Some(NOTES_ROOT),
        "n1 stays"
    );
    assert!(tree.undone().is_empty() && tree.recovered().is_empty());
    assert_eq!(
        moved(&locs_before, &a),
        ["n1", "n3"],
        "n1 settled, n3 moved"
    );
    assert_eq!(
        a.doc_mut().get_changes(&[]).len(),
        changes + 1,
        "one change"
    );
    let settled = tree.record("n1").unwrap().loc.clone().unwrap();
    assert_eq!(settled.parent.as_str(), NOTES_ROOT);
    assert_eq!(
        settled.prev.as_ref().map(|p| p.parent.as_str()),
        Some(NOTES_ROOT)
    );

    // Nothing left to settle: the next move writes only its own node.
    let locs_before = locs(&a);
    a.move_to(&id("n3"), &id("n2"), 0).unwrap();
    assert_eq!(moved(&locs_before, &a), ["n3"], "no churn");
}

#[test]
fn deleting_the_node_an_undone_move_named_does_not_take_that_node_with_it() {
    // Without settling, n3's trash loc would revive n1's move under n3, and n1 (with
    // n2 and n4) would go to the trash too.
    let (mut a, _) = with_an_undone_move();
    let mut raw = reload(&mut a);
    let obj = raw.node_obj(&id("n3")).unwrap();
    let mut loc = raw.tree().record("n3").unwrap().loc.clone().unwrap();
    loc.parent = id(TRASH_ROOT);
    loc.stamp = raw.next_stamp();
    raw.doc_mut().put(&obj, "loc", loc.to_json()).unwrap();
    assert!(raw.tree().is_deleted("n1"), "the old move revived");

    a.delete_subtree(&id("n3")).unwrap();
    let tree = a.tree();
    assert!(tree.is_deleted("n3"));
    assert!(tree.is_live("n1") && tree.is_live("n2") && tree.is_live("n4"));
    assert_eq!(tree.parent("n1").map(NodeId::as_str), Some(NOTES_ROOT));
    assert!(tree.undone().is_empty());
}

#[test]
fn a_settle_never_outranks_a_later_real_move() {
    // Both replicas see n1's move (under n3, stamp M) undone. b then deliberately moves
    // n1 into the manuscript (a stamp above M); a, at the same time, makes an unrelated
    // write whose settle rewrites n1 where it is shown. b's move wins, whichever of the
    // two actors sorts higher.
    for a_sorts_higher in [false, true] {
        let (mut a, mut b) = with_an_undone_move();
        let (lo, hi) = (
            ActorId::from(&[0x01; 16][..]),
            ActorId::from(&[0xfe; 16][..]),
        );
        let (actor_a, actor_b) = if a_sorts_higher { (hi, lo) } else { (lo, hi) };
        a.doc_mut().set_actor(actor_a);
        b.doc_mut().set_actor(actor_b);
        let undone = a.tree().record("n1").unwrap().loc.clone().unwrap().stamp;

        b.move_to(&id("n1"), &id(BOOK), 0).unwrap();
        let mut x = NodeRecord::new("x", Kind::Node);
        x.title = "X".into();
        a.create_at(x, &id(NOTES_ROOT), 0).unwrap();
        let settled = a.tree().record("n1").unwrap().loc.clone().unwrap();
        assert_eq!(
            settled.parent.as_str(),
            NOTES_ROOT,
            "settled where it is shown"
        );
        assert_eq!(settled.stamp, undone, "with the undone move's stamp");
        let real = b.tree().record("n1").unwrap().loc.clone().unwrap().stamp;
        assert!(real.counter > undone.counter);
        converge(&mut a, &mut b);

        let tree = a.tree();
        assert_eq!(
            tree.parent("n1").map(NodeId::as_str),
            Some(BOOK),
            "the real move wins (a sorts higher: {a_sorts_higher})"
        );
        assert!(tree.undone().is_empty() && tree.recovered().is_empty());
        assert_eq!(tree.len(), a.node_ids().len(), "every node once");
        assert_eq!(tree.parent("n3"), Some(&id("n2")));
    }
}

#[test]
fn settling_leaves_rescued_nodes_pointing_home_and_restore_still_brings_them_back() {
    // Chapter 7 is rescued (moved into Part 2 while Part 2 was deleted), and n1's
    // move is undone. A write settles n1 but must not touch chapter 7's loc.
    let [mut a, mut b, _] = with_parts();
    a.delete_subtree(&id("p2")).unwrap();
    b.move_to(&id("c7"), &id("p2"), 1).unwrap();
    converge(&mut a, &mut b);
    cross_n1_and_n3(&mut a, &mut b);
    assert_eq!(
        a.tree().recovered().get("c7"),
        Some(&Recovery::ParentDeleted)
    );

    let rescued = a.tree().record("c7").unwrap().loc.clone();
    let mut x = NodeRecord::new("x", Kind::Node);
    x.title = "X".into();
    a.create_at(x, &id(NOTES_ROOT), 0).unwrap();
    let tree = a.tree();
    assert!(tree.undone().is_empty(), "n1 was settled");
    assert_eq!(tree.record("c7").unwrap().loc, rescued, "c7 was not");
    assert_eq!(tree.recovered().get("c7"), Some(&Recovery::ParentDeleted));

    a.restore(&id("p2")).unwrap();
    let tree = a.tree();
    assert_eq!(ids(tree.children("p2")), ["c6", "c7"]);
    assert!(tree.recovered().is_empty());
}

#[test]
fn restoring_a_part_under_the_chapter_rescued_from_it_lands() {
    // The second shape proptest found: c7 is rescued from deleted Part 2 and still
    // points into it; moving Part 2 out of the trash under c7 would be a cycle on
    // replay. c7 is settled where it is shown, and Part 2 lands under it.
    let [mut a, mut b, _] = with_parts();
    a.delete_subtree(&id("p2")).unwrap();
    b.move_to(&id("c7"), &id("p2"), 1).unwrap();
    converge(&mut a, &mut b);
    a.move_to(&id("p2"), &id("c7"), 0).unwrap();
    let tree = a.tree();
    assert_eq!(tree.parent("c7").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.parent("p2"), Some(&id("c7")));
    assert_eq!(ids(tree.children("p2")), ["c6"]);
    assert!(tree.is_live("p2") && tree.is_live("c6"));
    assert!(tree.recovered().is_empty() && tree.undone().is_empty());
}

#[test]
fn a_legacy_edit_settles_undone_moves_without_going_stale() {
    let (mut a, _) = with_an_undone_move();
    let view = legacy_view(&a);
    let mut after = view.clone();
    after
        .note_titles
        .insert("n3".into(), "Places, renamed".into());
    assert_eq!(apply_legacy_edit(&mut a, &view, &after), Ok(true));
    assert_eq!(legacy_view(&a), after, "settling changed nothing visible");
    assert!(a.tree().undone().is_empty());
    // A stale `before` is still refused.
    assert_eq!(
        apply_legacy_edit(&mut a, &view, &after),
        Err(LegacyRefusal::Stale)
    );
}

#[test]
fn settling_a_node_undone_back_into_the_trash_keeps_what_was_rescued_from_it() {
    // The third shape proptest found, written directly: n3's winning loc is a move
    // under n1 (counter 5) that is undone — n1 sits under n3 (counter 4) — so n3 is
    // back in the trash, its prev, with n1 and n1's children under it. Its delete took
    // n3, n1 and n4; n2 was moved under n4 concurrently: rescued to the notes root.
    let mut p = project();
    let at = |parent: &str, counter: u64, prev: &str| Loc {
        parent: id(parent),
        pos: PosKey::first(),
        stamp: Stamp {
            counter,
            actor: "raw".into(),
        },
        prev: Some(Prev {
            parent: id(prev),
            pos: PosKey::first(),
        }),
    };
    p.write_loc(&id("n1"), &at("n3", 4, NOTES_ROOT)).unwrap();
    p.write_loc(&id("n3"), &at("n1", 5, TRASH_ROOT)).unwrap();
    p.write_loc(&id("n2"), &at("n4", 7, "n1")).unwrap();
    let n3 = p.node_obj(&id("n3")).unwrap();
    write_took(p.doc_mut(), &n3, &[id("n1"), id("n3"), id("n4")].into()).unwrap();
    let before = p.tree();
    assert_eq!(ids(before.trash()), ["n3"]);
    assert_eq!(before.undone().len(), 1);
    assert_eq!(before.recovered().get("n2"), Some(&Recovery::ParentDeleted));
    let none = BTreeSet::new();

    // Settling n3 rewrites only its loc, with the undone move's stamp; its `took` is a
    // field of its own, so n2 stays rescued and nothing visible changes.
    let mut x = NodeRecord::new("x", Kind::Node);
    x.title = "X".into();
    p.create_at(x, &id(NOTES_ROOT), 0).unwrap();
    let after = p.tree();
    let settled = after.record("n3").unwrap().loc.clone().unwrap();
    assert_eq!(settled.parent.as_str(), TRASH_ROOT);
    assert_eq!(settled.stamp, at("n1", 5, TRASH_ROOT).stamp);
    assert_eq!(
        after.record("n3").unwrap().took,
        before.record("n3").unwrap().took
    );
    assert!(after.undone().is_empty());
    assert_eq!(after.recovered().get("n2"), Some(&Recovery::ParentDeleted));
    let skip: BTreeSet<NodeId> = [id("x")].into();
    assert_eq!(layout(&before, &none), layout(&after, &skip));
}

fn three_replicas() -> [Project; 3] {
    let bytes = project().save();
    [(); 3].map(|_| Project::load(&bytes).unwrap())
}

#[test]
fn a_delete_records_what_it_took() {
    let mut p = project();
    let took = p.delete_subtree(&id("n1")).unwrap();
    let want: BTreeSet<NodeId> = [id("n1"), id("n2"), id("n4")].into();
    assert_eq!(took.iter().cloned().collect::<BTreeSet<_>>(), want);
    assert_eq!(p.tree().record("n1").unwrap().took.as_ref(), Some(&want));
    // A restore, and any later write, keep it; a re-delete replaces it.
    p.restore(&id("n1")).unwrap();
    p.move_to(&id("n4"), &id(NOTES_ROOT), 0).unwrap();
    assert_eq!(p.tree().record("n1").unwrap().took.as_ref(), Some(&want));
    p.delete_subtree(&id("n1")).unwrap();
    let again: BTreeSet<NodeId> = [id("n1"), id("n2")].into();
    assert_eq!(p.tree().record("n1").unwrap().took.as_ref(), Some(&again));
}

#[test]
fn concurrent_deletes_of_one_node_take_the_union_of_what_each_saw() {
    // a deletes n1 after moving n3 into it; b deletes n1 after moving n4 out of it.
    // Every node either deleter saw in n1 goes to the trash with it; nothing rescued.
    let (mut a, mut b) = replicas();
    a.move_to(&id("n3"), &id("n1"), 0).unwrap();
    a.delete_subtree(&id("n1")).unwrap();
    b.move_to(&id("n4"), &id(NOTES_ROOT), 0).unwrap();
    b.delete_subtree(&id("n1")).unwrap();
    converge(&mut a, &mut b);
    let tree = a.tree();
    let took = tree.record("n1").unwrap().took.clone().unwrap();
    assert_eq!(took, [id("n1"), id("n2"), id("n3"), id("n4")].into());
    assert!(tree.is_deleted("n3") && tree.is_deleted("n2"));
    assert!(tree.is_live("n4"), "moved out by b");
    assert!(tree.recovered().is_empty());
}

#[test]
fn a_move_into_a_deleted_subtree_is_rescued_even_when_the_deleter_wrote_more() {
    // a makes many offline writes before deleting n1, so its delete's counter is far
    // above b's one move of n3 under n2 (inside n1). Counters do not decide: n3 was not
    // in n1 when a deleted it, so it is rescued.
    let (mut a, mut b) = replicas();
    for i in 0..12 {
        a.move_to(&id("c1"), &id(BOOK), if i % 2 == 0 { 2 } else { 0 })
            .unwrap();
    }
    a.delete_subtree(&id("n1")).unwrap();
    b.move_to(&id("n3"), &id("n2"), 0).unwrap();
    let deleted = a.tree().record("n1").unwrap().loc.clone().unwrap().stamp;
    let moved = b.tree().record("n3").unwrap().loc.clone().unwrap().stamp;
    assert!(deleted.counter > moved.counter + 5);
    converge(&mut a, &mut b);

    let tree = a.tree();
    assert!(tree.is_deleted("n1") && tree.is_deleted("n2") && tree.is_deleted("n4"));
    assert_eq!(tree.parent("n3").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n3"), Some(&Recovery::ParentDeleted));
    assert!(tree.is_live("n3") && !tree.included("n3"));
}

#[test]
fn a_restore_undone_back_into_the_trash_still_rescues_what_moved_in() {
    // c deletes n1 (taking n1, n2, n4). a, not having seen that, moves n3 under n4. b,
    // having seen the delete, restores n1 under n3. Merged, n1's restore is the later
    // move and would close a cycle (n1 > n4 > n3 > n1), so it is undone: n1 is shown
    // in the trash again. n3 was never in what n1's delete took, so it is still rescued.
    let [mut a, mut b, mut c] = three_replicas();
    c.delete_subtree(&id("n1")).unwrap();
    a.move_to(&id("n3"), &id("n4"), 0).unwrap();
    b.merge(&mut c).unwrap();
    b.move_to(&id("n1"), &id("n3"), 0).unwrap();
    assert_eq!(b.tree().parent("n1"), Some(&id("n3")), "b restored it");
    let mut merged: Vec<Project> = Vec::new();
    for order in [[0usize, 1, 2], [2, 1, 0], [1, 0, 2]] {
        let mut sources = [reload(&mut a), reload(&mut b), reload(&mut c)];
        let mut m = Project::load(&sources[order[0]].save()).unwrap();
        for &i in &order[1..] {
            m.merge(&mut sources[i]).unwrap();
        }
        merged.push(m);
    }
    let tree = merged[0].tree();
    for m in &merged[1..] {
        assert_eq!(m.tree(), tree, "every merge order agrees");
    }
    assert_eq!(ids(tree.trash()), ["n1"]);
    assert_eq!(
        tree.undone()
            .iter()
            .map(|u| u.node.as_str())
            .collect::<Vec<_>>(),
        ["n1"],
        "the restore is undone"
    );
    assert!(tree.is_deleted("n2") && tree.is_deleted("n4"));
    assert_eq!(tree.parent("n3").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n3"), Some(&Recovery::ParentDeleted));

    // A later write settles n1 back into the trash (its `took` untouched): n3 stays
    // rescued, and nothing visible changes.
    let mut p = Project::load(&merged[0].save()).unwrap();
    let mut x = NodeRecord::new("x", Kind::Node);
    x.title = "X".into();
    p.create_at(x, &id(NOTES_ROOT), 0).unwrap();
    let after = p.tree();
    assert!(after.undone().is_empty());
    assert_eq!(
        after
            .record("n1")
            .unwrap()
            .loc
            .as_ref()
            .unwrap()
            .parent
            .as_str(),
        TRASH_ROOT
    );
    assert_eq!(
        after.record("n1").unwrap().took,
        tree.record("n1").unwrap().took
    );
    assert_eq!(after.recovered().get("n3"), Some(&Recovery::ParentDeleted));
    let skip: BTreeSet<NodeId> = [id("x")].into();
    assert_eq!(layout(&tree, &BTreeSet::new()), layout(&after, &skip));

    // Restoring n1 now puts it back where it was deleted from; n3's loc still names
    // n4, so it goes back under n4 inside n1, unflagged.
    p.restore(&id("n1")).unwrap();
    let tree = p.tree();
    assert!(tree.recovered().is_empty() && tree.undone().is_empty());
    assert_eq!(tree.parent("n1").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.parent("n3"), Some(&id("n4")));
}

// ── What a device may push (P3) ─────────────────────────────────────────────

/// `edit` applied to a device's copy of `project()`, checked as the server checks a
/// push: the stored document before, and the device's (which descends from it) after.
fn pushed(edit: impl FnOnce(&mut Project)) -> Result<(), Vec<PushRefusal>> {
    pushed_with(edit, |_| false)
}

fn pushed_with(
    edit: impl FnOnce(&mut Project),
    foreign: impl Fn(&str) -> bool,
) -> Result<(), Vec<PushRefusal>> {
    let mut stored = project();
    let before = stored.doc().clone();
    let mut device = Project::load(&stored.save()).unwrap();
    edit(&mut device);
    check_push(&before, device.doc(), foreign)
}

fn node_obj_of(p: &Project, id: &str) -> ObjId {
    let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
    get_obj(p.doc(), &nodes, id).unwrap()
}

#[test]
fn every_write_a_correct_client_makes_is_accepted() {
    // Creates, moves, renames, deletes, restores and legacy edits — and nothing at all.
    pushed(|_| {}).unwrap();
    pushed(|p| {
        let mut r = NodeRecord::new("n9", Kind::Node);
        r.body = Some("note:n9".into());
        p.create_at(r, &NodeId::notes_root(), 0).unwrap();
    })
    .unwrap();
    pushed(|p| p.move_to(&id("n4"), &NodeId::notes_root(), 0).unwrap()).unwrap();
    pushed(|p| {
        p.delete_subtree(&id("n1")).unwrap();
    })
    .unwrap();
    pushed(|p| {
        p.delete_subtree(&id("c2")).unwrap();
        p.restore(&id("c2")).unwrap();
    })
    .unwrap();
    pushed(|p| {
        let before = legacy_view(p);
        let mut after = before.clone();
        after.chapters.reverse();
        after.chapters.push(("c9".into(), "New".into()));
        after.chapters.retain(|(c, _)| c != "c1");
        after.note_titles.insert("n2".into(), "Alicia".into());
        apply_legacy_edit(p, &before, &after).unwrap();
    })
    .unwrap();
}

#[test]
fn a_deleted_or_replaced_node_is_refused() {
    let r = pushed(|p| {
        let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
        p.doc_mut().delete(&nodes, "c2").unwrap();
    });
    assert_eq!(r, Err(vec![PushRefusal::NodeDeleted("c2".into())]));

    let r = pushed(|p| {
        let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
        let fresh = p.doc_mut().put_object(&nodes, "c2", ObjType::Map).unwrap();
        p.doc_mut().put(&fresh, "title", "Imposter").unwrap();
    });
    let refusals = r.unwrap_err();
    assert!(refusals.contains(&PushRefusal::NodeReplaced("c2".into())), "{refusals:?}");
}

#[test]
fn the_skeleton_cannot_be_replaced() {
    let r = pushed(|p| {
        p.doc_mut().put_object(ROOT, "nodes", ObjType::Map).unwrap();
    });
    let refusals = r.unwrap_err();
    assert!(refusals.contains(&PushRefusal::Skeleton("nodes".into())), "{refusals:?}");
    // Every node went with the old map.
    assert!(refusals.contains(&PushRefusal::NodeDeleted("c1".into())), "{refusals:?}");

    let r = pushed(|p| {
        p.doc_mut().put(ROOT, "schema", 99_u64).unwrap();
    });
    assert_eq!(r, Err(vec![PushRefusal::Skeleton("schema".into())]));
}

#[test]
fn a_fresh_loc_that_does_not_read_is_refused() {
    let write = |raw: String| {
        move |p: &mut Project| {
            let obj = node_obj_of(p, "c2");
            p.doc_mut().put(&obj, "loc", raw).unwrap();
        }
    };
    let base = project().tree().get("c2").unwrap().record.loc.clone().unwrap();

    // Not JSON.
    let r = pushed(write("{not json".into()));
    assert_eq!(r, Err(vec![PushRefusal::UnreadableLoc("c2".into())]));
    // A counter past the cap.
    let mut over = serde_json::to_value(&base).unwrap();
    over["stamp"]["counter"] = serde_json::json!(tree::MAX_COUNTER + 1);
    let r = pushed(write(over.to_string()));
    assert_eq!(r, Err(vec![PushRefusal::UnreadableLoc("c2".into())]));
    // A position key past the length cap.
    let mut long = serde_json::to_value(&base).unwrap();
    long["pos"] = serde_json::json!("V".repeat(tree::MAX_KEY_LEN + 1));
    let r = pushed(write(long.to_string()));
    assert_eq!(r, Err(vec![PushRefusal::UnreadableLoc("c2".into())]));
    // A position key outside the grammar.
    let mut bad = serde_json::to_value(&base).unwrap();
    bad["pos"] = serde_json::json!("not a key!");
    let r = pushed(write(bad.to_string()));
    assert_eq!(r, Err(vec![PushRefusal::UnreadableLoc("c2".into())]));
    // A parent nobody ever wrote.
    let mut lost = base.clone();
    lost.parent = id("never-written");
    lost.stamp.counter += 100;
    let r = pushed(write(lost.to_json()));
    assert_eq!(
        r,
        Err(vec![PushRefusal::MissingParent {
            node: "c2".into(),
            parent: "never-written".into()
        }])
    );
}

#[test]
fn an_old_unreadable_loc_is_not_held_against_a_later_push() {
    // Damage from before the checks existed: the server stores it, and pushes that do
    // not touch it go through.
    let mut stored = project();
    let obj = node_obj_of(&stored, "c3");
    stored.doc_mut().put(&obj, "loc", "{damaged").unwrap();
    stored.doc_mut().commit();
    let before = stored.doc().clone();
    let mut device = Project::load(&stored.save()).unwrap();
    device.doc_mut().put(&ROOT, "touched", true).unwrap();
    check_push(&before, device.doc(), |_| false).unwrap();
}

#[test]
fn took_is_written_only_by_a_delete() {
    // A took rewritten (or added) on a node this push does not delete: refused.
    let r = pushed(|p| {
        let obj = node_obj_of(p, "n1");
        p.doc_mut().put(&obj, "took", r#"["n1","n2"]"#).unwrap();
    });
    assert_eq!(r, Err(vec![PushRefusal::TookWithoutDelete("n1".into())]));
}

#[test]
fn a_delete_must_record_what_it_took() {
    let bare_trash = |p: &mut Project| {
        let loc = Loc {
            parent: NodeId::trash_root(),
            pos: tree::PosKey::first(),
            stamp: p.next_stamp(),
            prev: None,
        };
        let obj = node_obj_of(p, "n1");
        p.doc_mut().put(&obj, "loc", loc.to_json()).unwrap();
    };
    assert_eq!(
        pushed(bare_trash),
        Err(vec![PushRefusal::TrashWithoutTook("n1".into())])
    );
    // With a `took` that does not name the node itself, still refused.
    let r = pushed(|p| {
        bare_trash(p);
        let obj = node_obj_of(p, "n1");
        p.doc_mut().put(&obj, "took", r#"["n2"]"#).unwrap();
    });
    assert_eq!(r, Err(vec![PushRefusal::TrashWithoutTook("n1".into())]));
    // `delete_subtree` writes both: accepted.
    pushed(|p| {
        p.delete_subtree(&id("n1")).unwrap();
    })
    .unwrap();
}

#[test]
fn a_node_may_not_name_another_books_body_or_a_non_body() {
    let named = |body: &'static str| {
        move |p: &mut Project| {
            let mut r = NodeRecord::new("n9", Kind::Node);
            r.body = Some(body.into());
            p.create_at(r, &NodeId::notes_root(), 0).unwrap();
        }
    };
    let theirs = |b: &str| b == "chapter:victim";
    assert_eq!(
        pushed_with(named("chapter:victim"), theirs),
        Err(vec![PushRefusal::ForeignBody {
            node: "n9".into(),
            body: "chapter:victim".into()
        }])
    );
    pushed_with(named("note:n9"), theirs).unwrap();
    assert_eq!(
        pushed(named("project:other-book")),
        Err(vec![PushRefusal::NotABody {
            node: "n9".into(),
            body: "project:other-book".into()
        }])
    );
    // Re-pointing an existing node is checked the same way.
    let r = pushed_with(
        |p| {
            let obj = node_obj_of(p, "c2");
            p.doc_mut().put(&obj, "body", "chapter:victim").unwrap();
        },
        theirs,
    );
    assert_eq!(
        r,
        Err(vec![PushRefusal::ForeignBody {
            node: "c2".into(),
            body: "chapter:victim".into()
        }])
    );
    // A body the node already named before is not re-litigated.
    pushed_with(|p| p.move_to(&id("c2"), &id(BOOK), 0).unwrap(), |_| true).unwrap();
}

#[test]
fn a_body_is_named_once_after_its_node_and_never_changes() {
    // P7a (docs/phase-p7-binder.md §2.3). A new node named after itself, under any of
    // the three prefixes: accepted.
    for body in ["chapter:n9", "note:n9", "node:n9"] {
        pushed(move |p| {
            let mut r = NodeRecord::new("n9", Kind::Node);
            r.body = Some(body.into());
            p.create_at(r, &NodeId::notes_root(), 0).unwrap();
        })
        .unwrap();
    }
    // A new node naming some other node's body: refused.
    let r = pushed(|p| {
        let mut r = NodeRecord::new("n9", Kind::Node);
        r.body = Some("node:somewhere-else".into());
        p.create_at(r, &NodeId::notes_root(), 0).unwrap();
    });
    assert_eq!(
        r,
        Err(vec![PushRefusal::NotOwnBody {
            node: "n9".into(),
            body: "node:somewhere-else".into()
        }])
    );
    // A node without a body may be given its own later (a manuscript root getting front
    // matter, say).
    pushed(|p| p.set_fields(&id(BOOK), |r| r.body = Some(format!("node:{BOOK}"))).unwrap())
        .unwrap();
    // Renaming an existing body, even to the node's own other name: refused.
    let r = pushed(|p| p.set_fields(&id("c2"), |r| r.body = Some("node:c2".into())).unwrap());
    assert_eq!(
        r,
        Err(vec![PushRefusal::BodyRenamed {
            node: "c2".into(),
            from: "chapter:c2".into(),
            to: Some("node:c2".into())
        }])
    );
    // So is taking it away.
    let r = pushed(|p| p.set_fields(&id("c2"), |r| r.body = None).unwrap());
    assert_eq!(
        r,
        Err(vec![PushRefusal::BodyRenamed {
            node: "c2".into(),
            from: "chapter:c2".into(),
            to: None
        }])
    );
}

#[test]
fn a_node_left_with_two_bodies_is_refused() {
    // Two devices give the same body-less node a body each, concurrently: after the
    // merge the node holds both values, and one text would hide behind the loser.
    let mut stored = project();
    let before = stored.doc().clone();
    let mut one = Project::load(&stored.save()).unwrap();
    let mut two = Project::load(&stored.save()).unwrap();
    two.doc_mut().set_actor(automerge::ActorId::random());
    one.set_fields(&id(BOOK), |r| r.body = Some(format!("node:{BOOK}"))).unwrap();
    one.doc_mut().commit();
    two.set_fields(&id(BOOK), |r| r.body = Some(format!("chapter:{BOOK}"))).unwrap();
    two.doc_mut().commit();
    one.merge(&mut two).unwrap();
    let r = check_push(&before, one.doc(), |_| false);
    let mut bodies = vec![format!("chapter:{BOOK}"), format!("node:{BOOK}")];
    bodies.sort();
    assert_eq!(
        r,
        Err(vec![PushRefusal::BodyConflict {
            node: BOOK.into(),
            bodies
        }])
    );
    // Either side alone is fine.
    check_push(&before, two.doc(), |_| false).unwrap();
    let mut alone = Project::load(&stored.save()).unwrap();
    alone.set_fields(&id(BOOK), |r| r.body = Some(format!("node:{BOOK}"))).unwrap();
    check_push(&before, alone.doc(), |_| false).unwrap();
}

#[test]
fn project_change_is_all_or_nothing_and_nests() {
    let mut p = project();
    let heads = p.doc_mut().get_heads();
    // A compound change that fails half-way leaves nothing behind.
    let r: Result<(), ProjectError> = p.change(|p| {
        p.set_fields(&id("n1"), |r| r.title = "Renamed".into())?;
        p.move_to(&id("n1"), &NodeId::notes_root(), 0)?;
        p.move_to(&id("n1"), &id("n1"), 0)?;
        Ok(())
    });
    assert!(r.is_err());
    assert_eq!(p.doc_mut().get_heads(), heads);
    assert_ne!(p.tree().record("n1").unwrap().title, "Renamed");
    // A nested step that fails fails the whole change, even if the closure swallows it.
    let r: Result<(), ProjectError> = p.change(|p| {
        p.set_fields(&id("n1"), |r| r.title = "Renamed".into())?;
        let _ = p.move_to(&id("n1"), &id("n1"), 0);
        Ok(())
    });
    assert!(r.is_err());
    assert_eq!(p.doc_mut().get_heads(), heads);
    // And one that succeeds is one change.
    p.change(|p| {
        p.set_fields(&id("n1"), |r| r.title = "Renamed".into())?;
        p.move_to(&id("n1"), &NodeId::notes_root(), 0)?;
        Ok::<_, ProjectError>(())
    })
    .unwrap();
    assert_eq!(p.tree().record("n1").unwrap().title, "Renamed");
    assert_eq!(p.doc_mut().get_changes(&heads).len(), 1, "one change");
}

/// `apply_legacy_edit` (which compares heads to say whether it changed anything) nests
/// too: inside a change it never commits, so a later failing step still rolls back what
/// it wrote, and it still answers whether it changed anything.
#[test]
fn a_legacy_edit_nests_in_a_change() {
    let mut p = project();
    let heads = p.doc_mut().get_heads();
    let before = legacy_view(&p);
    let mut after = before.clone();
    after.note_titles.insert("n3".into(), "Places, renamed".into());

    let r: Result<(), ProjectError> = p.change(|p| {
        assert_eq!(apply_legacy_edit(p, &before, &after), Ok(true), "it says it changed");
        assert_eq!(apply_legacy_edit(p, &after, &after), Ok(false), "and then that nothing did");
        p.move_to(&id("n1"), &id("n1"), 0)?;
        Ok(())
    });
    assert!(r.is_err());
    assert_eq!(p.doc_mut().get_heads(), heads, "rolled back whole");
    assert_eq!(legacy_view(&p), before);

    p.change(|p| {
        assert_eq!(apply_legacy_edit(p, &before, &after), Ok(true));
        p.set_fields(&id("n1"), |r| r.title = "Renamed".into())?;
        Ok::<_, ProjectError>(())
    })
    .unwrap();
    assert_eq!(p.doc_mut().get_changes(&heads).len(), 1, "one change");
    assert_eq!(legacy_view(&p).note_titles["n3"], "Places, renamed");
}

#[test]
fn a_reserved_id_is_not_a_node() {
    let r = pushed(|p| {
        let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
        p.doc_mut().put_object(&nodes, "~trash", ObjType::Map).unwrap();
    });
    assert_eq!(r, Err(vec![PushRefusal::BadId("~trash".into())]));
}

// ── The legacy replay (P3) ──────────────────────────────────────────────────

/// The frozen `book:` document as the server holds it (with history).
fn frozen_book() -> Vec<u8> {
    project_book_structure(&input()).unwrap()
}

/// A device's copy: the frozen document plus `edit`, as an edit with history.
fn device_copy(frozen: &[u8], edit: impl FnOnce(&mut BookStructure)) -> Vec<u8> {
    crate::book::edit_book_structure(frozen, |s| {
        let before = note_ids_of(s);
        edit(s);
        let after = note_ids_of(s);
        let mut removable: Vec<String> = before.difference(&after).cloned().collect();
        removable.extend(
            book().chapters.iter().map(|(c, _)| c.clone()).filter(|c| !s.chapters.iter().any(|(x, _)| x == c)),
        );
        Ok::<_, ()>(removable)
    })
    .unwrap()
    .unwrap()
}

fn note_ids_of(s: &BookStructure) -> std::collections::BTreeSet<String> {
    let mut ids: std::collections::BTreeSet<String> = s.note_titles.keys().cloned().collect();
    ids.extend(s.root_order.iter().cloned());
    ids
}

fn doc(bytes: &[u8]) -> AutoCommit {
    AutoCommit::load(bytes).unwrap()
}

/// Replay `local` (against `frozen`) into `project`, returning the conflicts.
fn replay_into(project: &mut Project, local: &[u8], frozen: &[u8]) -> Vec<String> {
    let (base, ours) = local_work(&doc(local), &doc(frozen), None).unwrap().expect("local work");
    let theirs = legacy_view(project);
    let plan = replay_plan(&base, &ours, &theirs);
    apply_legacy_edit(project, &theirs, &plan.after).expect("a replay is a valid legacy edit");
    plan.conflicts
}

#[test]
fn a_device_with_nothing_beyond_the_frozen_book_has_no_work() {
    let frozen = frozen_book();
    assert_eq!(local_work(&doc(&frozen), &doc(&frozen), None).unwrap(), None);
    // Behind the frozen copy (it never pulled the last edits): still nothing of its own.
    let older = doc(&frozen).fork_at(&[]).unwrap();
    assert_eq!(local_work(&older, &doc(&frozen), None).unwrap(), None);
}

#[test]
fn a_copy_built_on_this_device_from_rest_is_not_replayed() {
    let frozen = frozen_book();
    // Same content, built here: its own history.
    let unrelated = doc(&crate::book::book_doc_from_structure(&book()).unwrap());
    assert!(local_work(&unrelated, &doc(&frozen), None).is_err());
}

#[test]
fn offline_work_lands_in_the_project_and_only_once() {
    let frozen = frozen_book();
    let local = device_copy(&frozen, |s| {
        s.chapters.push(("c-off".into(), "Written offline".into()));
        s.chapters.swap(0, 1);
        s.chapters[2].1 = "Aftermath, revised".into();
        s.add_note("n-off", "Offline note", Some("n1"), Some("blue"));
        s.note_titles.insert("n3".into(), "Locations".into());
        s.remove_note_subtree("n4");
    });
    let mut p = project();
    let conflicts = replay_into(&mut p, &local, &frozen);
    assert!(conflicts.is_empty(), "{conflicts:?}");
    let view = legacy_view(&p);
    let ours = materialize_book_structure(&local).unwrap();
    assert_eq!(view.chapters, ours.chapters);
    assert_eq!(view.children.get("n1"), ours.children.get("n1"));
    assert_eq!(view.note_titles.get("n3").map(String::as_str), Some("Locations"));
    assert_eq!(view.note_colors.get("n-off").map(String::as_str), Some("blue"));
    assert!(!view.note_titles.contains_key("n4"));
    // The new chapter's body is a chapter: document, like every legacy chapter.
    assert_eq!(p.tree().record("c-off").unwrap().body.as_deref(), Some("chapter:c-off"));

    // Replayed once: with the marker (the device copy's heads), nothing is left.
    let heads = doc(&local).get_heads();
    assert_eq!(local_work(&doc(&local), &doc(&frozen), Some(&heads)).unwrap(), None);
    // Work done after the replay (still in book:) is replayed on its own.
    let later = crate::book::edit_book_structure(&local, |s| {
        s.chapters.push(("c-later".into(), "Later".into()));
        Ok::<_, ()>(Vec::new())
    })
    .unwrap()
    .unwrap();
    let (base, ours) = local_work(&doc(&later), &doc(&frozen), Some(&heads)).unwrap().unwrap();
    let theirs = legacy_view(&p);
    let plan = replay_plan(&base, &ours, &theirs);
    assert!(plan.conflicts.is_empty());
    let added: Vec<&str> = plan.after.chapters.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(added.iter().filter(|c| **c == "c-off").count(), 1, "never twice: {added:?}");
    assert!(added.contains(&"c-later"));
}

/// A replay that runs again over its own result (a crash before the marker, an
/// unconfirmed session, a second tab) reports nothing: theirs already equals ours, for
/// every kind of change, and nothing moves.
#[test]
fn replaying_the_same_work_twice_reports_nothing_the_second_time() {
    let frozen = frozen_book();
    let local = device_copy(&frozen, |s| {
        s.chapters.reverse();
        s.chapters[0].1 = "Aftermath, first".into();
        s.move_note("n4", None, 0).unwrap();
        s.root_order.reverse();
        s.children.get_mut("n1").unwrap().reverse();
        s.note_titles.insert("n3".into(), "Locations".into());
        s.note_colors.insert("n3".into(), "green".into());
        s.add_note("n-new", "New", Some("n1"), None);
    });
    let mut p = project();
    let first = replay_into(&mut p, &local, &frozen);
    assert!(first.is_empty(), "{first:?}");
    let once = legacy_view(&p);
    // The same work again, against the project it already landed in.
    let (base, ours) = local_work(&doc(&local), &doc(&frozen), None).unwrap().unwrap();
    let plan = replay_plan(&base, &ours, &once);
    assert!(plan.conflicts.is_empty(), "a second replay reported {:?}", plan.conflicts);
    assert_eq!(plan.after, once, "and changes nothing");
}

#[test]
fn a_change_made_elsewhere_too_keeps_theirs_and_is_reported() {
    let frozen = frozen_book();
    let local = device_copy(&frozen, |s| {
        s.chapters[0].1 = "Opening (mine)".into();
        s.chapters.reverse();
        s.note_titles.insert("n2".into(), "Alicia".into());
        s.move_note("n4", None, 0).unwrap();
        // Untouched elsewhere: lands.
        s.chapters.push(("c-new".into(), "New".into()));
    });
    // Meanwhile the project moved on: a rename, a reorder, a note rename and move.
    let mut p = project();
    let before = legacy_view(&p);
    let mut theirs = before.clone();
    theirs.chapters[0].1 = "Opening (theirs)".into();
    theirs.chapters.swap(1, 2);
    theirs.note_titles.insert("n2".into(), "Alys".into());
    theirs.move_note("n4", Some("n3"), 0).unwrap();
    apply_legacy_edit(&mut p, &before, &theirs).unwrap();

    let conflicts = replay_into(&mut p, &local, &frozen);
    assert_eq!(conflicts.len(), 4, "{conflicts:?}");
    let view = legacy_view(&p);
    assert_eq!(view.chapters[0].1, "Opening (theirs)");
    assert_eq!(view.note_titles.get("n2").map(String::as_str), Some("Alys"));
    assert_eq!(view.children.get("n3").map(|k| k[0].as_str()), Some("n4"));
    assert!(view.chapters.iter().any(|(c, _)| c == "c-new"), "the rest still lands");
}

#[test]
fn deleting_a_note_never_takes_a_child_added_elsewhere() {
    let frozen = frozen_book();
    let local = device_copy(&frozen, |s| {
        s.remove_note_subtree("n1"); // and with it n2, n4
    });
    let mut p = project();
    let before = legacy_view(&p);
    let mut theirs = before.clone();
    theirs.add_note("n-theirs", "Added elsewhere", Some("n1"), None);
    apply_legacy_edit(&mut p, &before, &theirs).unwrap();

    let conflicts = replay_into(&mut p, &local, &frozen);
    assert!(conflicts.is_empty(), "{conflicts:?}");
    let view = legacy_view(&p);
    for gone in ["n1", "n2", "n4"] {
        assert!(!view.note_titles.contains_key(gone), "{gone}");
    }
    assert!(view.root_order.contains(&"n-theirs".to_string()), "{:?}", view.root_order);
}

// ── The reading view (P5) ───────────────────────────────────────────────────

fn section_list(view: &ManuscriptView) -> Vec<(String, usize, usize, Option<String>)> {
    view.sections()
        .into_iter()
        .map(|s| {
            let body = view.body(s.id.as_str()).map(str::to_string);
            (s.id.0, s.depth, s.heading, body)
        })
        .collect()
}

/// A `book:`-served book reads exactly as its project would: same tree, same sections.
#[test]
fn a_book_and_its_project_read_the_same() {
    let shapes: Vec<BookStructure> = vec![
        book(),
        BookStructure::default(),
        BookStructure {
            chapters: vec![("only".into(), "Only".into())],
            ..BookStructure::default()
        },
        {
            let mut b = book();
            b.chapters.clear();
            b
        },
        {
            // Damaged but repairable: a chapter listed twice keeps its first listing.
            let mut b = book();
            b.chapters.push(("c1".into(), "Opening".into()));
            b
        },
    ];
    for b in shapes {
        let from_book = ManuscriptView::of_book(BOOK, &b).unwrap();
        let mut project = project_from_book(BOOK, &b).unwrap().project;
        let project = reload(&mut project);
        let from_project = ManuscriptView::of_project(&project);
        assert_eq!(from_book.tree, from_project.tree, "{b:?}");
        assert_eq!(from_book.meta, from_project.meta);
        assert_eq!(from_book.levels, from_project.levels);
        assert_eq!(from_book.font_settings_json, from_project.font_settings_json);
        assert_eq!(section_list(&from_book), section_list(&from_project));
        assert!(from_book.is_flat() && from_project.is_flat());
        // A flat book's sections are its chapters, in order, at level 1, with their
        // own `chapter:` bodies: what the chapter list shows.
        let view = legacy_view(&project);
        let expected: Vec<(String, usize, usize, Option<String>)> = view
            .chapters
            .iter()
            .map(|(id, _)| (id.clone(), 1, 1, Some(format!("chapter:{id}"))))
            .collect();
        assert_eq!(section_list(&from_project), expected);
    }
}

#[test]
fn a_book_a_migration_refuses_is_read_by_its_chapters() {
    let mut b = book();
    b.chapters.push(("n3".into(), "Both a chapter and a note".into()));
    assert!(project_from_book(BOOK, &b).is_err());
    let view = ManuscriptView::of_book(BOOK, &b).unwrap();
    let ids: Vec<String> = view.sections().into_iter().map(|s| s.id.0).collect();
    assert_eq!(ids, ["c1", "c2", "c3", "n3"]);
    // And says so: its notes are not in the tree (P6's card counts them from the book).
    assert!(view.notes_left_out);
    assert!(!view.tree.live_nodes().any(|p| view.tree.root_of(p.record.id.as_str())
        .is_some_and(|r| r.as_str() == plotweb_common::tree::NOTES_ROOT)));
    assert!(!ManuscriptView::of_book(BOOK, &book()).unwrap().notes_left_out);
    // Nothing can hold a chapter with a reserved id.
    let mut b = book();
    b.chapters.push(("~trash".into(), "x".into()));
    assert!(ManuscriptView::of_book(BOOK, &b).is_err());
}

#[test]
fn a_nested_project_is_not_flat_and_reads_in_tree_order() {
    let mut p = project();
    let book_root = id(BOOK);
    let mut scene = NodeRecord::new(id("s1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:s1".into());
    scene.role = Some(plotweb_common::tree::Role("Scene".into()));
    p.create_at(scene, &id("c1"), 0).unwrap();
    let view = ManuscriptView::of_project(&p);
    assert!(!view.is_flat());
    assert_eq!(
        section_list(&view),
        [
            ("c1".to_string(), 1, 1, Some("chapter:c1".to_string())),
            // "Scene" is not in the migrated level stack: its depth decides.
            ("s1".to_string(), 2, 2, Some("node:s1".to_string())),
            ("c2".to_string(), 1, 1, Some("chapter:c2".to_string())),
            ("c3".to_string(), 1, 1, Some("chapter:c3".to_string())),
        ]
    );
    // Excluding c2 drops it (and anything under it) from the sections only.
    p.set_fields(&id("c2"), |r| r.excluded = true).unwrap();
    let view = ManuscriptView::of_project(&p);
    let ids: Vec<String> = view.sections().into_iter().map(|s| s.id.0).collect();
    assert_eq!(ids, ["c1", "s1", "c3"]);
    assert_eq!(
        view.manuscript_nodes().iter().map(|n| n.0.as_str()).collect::<Vec<_>>(),
        ["c1", "s1", "c2", "c3"],
        "a checkpoint still records the excluded chapter"
    );
    assert_eq!(view.manuscript.as_ref(), Some(&book_root));
}

// ── P5: restoring a recorded manuscript shape ────────────────────────────────

/// What a checkpoint would record of `p`'s manuscript, as restore input.
fn recorded(p: &Project) -> (Option<String>, Vec<super::RestoreNode>) {
    let view = ManuscriptView::of_project(p);
    let root = view.manuscript.clone().unwrap();
    let nodes = view
        .manuscript_nodes()
        .into_iter()
        .map(|n| {
            let r = view.record(n.as_str()).unwrap().clone();
            let parent = view.tree.parent(n.as_str()).filter(|p| **p != root).cloned();
            super::RestoreNode {
                id: n,
                parent,
                title: r.title,
                role: r.role,
                numbered: r.numbered,
                excluded: r.excluded,
                body: r.body,
            }
        })
        .collect();
    (view.body(root.as_str()).map(str::to_string), nodes)
}

fn nested() -> Project {
    let mut p = project();
    let mut scene = NodeRecord::new(id("s1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:s1".into());
    p.create_at(scene, &id("c1"), 0).unwrap();
    let mut part = NodeRecord::new(id("part"), Kind::Node);
    part.title = "Part One".into();
    p.create_at(part, &id(BOOK), 0).unwrap();
    p.move_to(&id("c2"), &id("part"), 0).unwrap();
    p.set_fields(&id("c3"), |r| r.excluded = true).unwrap();
    p.set_fields(&id(BOOK), |r| r.body = Some("node:front".into())).unwrap();
    p
}

#[test]
fn a_recorded_shape_comes_back_exactly() {
    let mut p = nested();
    let (root_body, version) = recorded(&p);
    // Reshape everything: flatten, rename, include, add a chapter, drop the root body.
    p.move_to(&id("c2"), &id(BOOK), 0).unwrap();
    p.move_to(&id("s1"), &id(BOOK), 0).unwrap();
    p.set_fields(&id("c1"), |r| r.title = "Renamed".into()).unwrap();
    p.set_fields(&id("c3"), |r| r.excluded = false).unwrap();
    p.set_fields(&id(BOOK), |r| r.body = None).unwrap();
    p.delete_subtree(&id("part")).unwrap();
    let mut extra = NodeRecord::new(id("new"), Kind::Node);
    extra.body = Some("node:new".into());
    p.create_at(extra, &id(BOOK), 1).unwrap();
    let notes_before = p.tree().top_notes().to_vec();

    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    assert!(report.changed);
    assert_eq!(ids(&report.removed), ["new"]);
    assert_eq!(recorded(&p), (root_body.clone(), version.clone()));
    assert_eq!(p.tree().top_notes(), notes_before.as_slice(), "notes untouched");
    assert!(p.tree().is_deleted("new"));

    // Again: nothing to do.
    let again =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    assert_eq!(again, super::RestoreReport::default());
}

#[test]
fn without_a_kept_copy_nothing_current_is_removed() {
    let mut p = nested();
    let (root_body, version) = recorded(&p);
    let mut extra = NodeRecord::new(id("new"), Kind::Node);
    extra.body = Some("node:new".into());
    p.create_at(extra, &id("part"), 0).unwrap();
    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, false, &Default::default()).unwrap();
    assert!(report.removed.is_empty());
    assert!(p.tree().is_live("new"));
    assert!(p.tree().included("new"));
}

#[test]
fn a_flat_version_flattens_a_nested_manuscript() {
    let flat = project();
    let (root_body, version) = recorded(&flat);
    let mut p = nested();
    super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    let view = ManuscriptView::of_project(&p);
    assert!(view.is_flat());
    assert_eq!(legacy_view(&p).chapters, legacy_view(&flat).chapters);
    // The nodes the flat version never had went to the trash, with their bodies named.
    assert!(p.tree().is_deleted("s1") && p.tree().is_deleted("part"));
}

#[test]
fn a_version_that_names_a_manuscript_or_an_unplaced_parent_is_refused() {
    let mut p = nested();
    let (root_body, mut version) = recorded(&p);
    let saved = p.save();
    version.reverse();
    assert!(super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).is_err());
    let mut bad = recorded(&p).1;
    bad[0].id = id(BOOK);
    assert!(super::restore_manuscript(&mut p, &id(BOOK), None, &bad, true, &Default::default()).is_err());
    assert_eq!(p.save(), saved, "a refused version writes nothing");
}

#[test]
fn a_view_derives_the_same_legacy_view_from_its_one_tree() {
    for p in [project(), nested()] {
        assert_eq!(ManuscriptView::of_project(&p).legacy_view(), legacy_view(&p));
    }
}

/// A note `research` (with a body) under `under`.
fn file_research(p: &mut Project, under: &str) {
    let mut note = NodeRecord::new(id("research"), Kind::Node);
    note.title = "Research".into();
    note.body = Some("note:research".into());
    p.create_at(note, &id(under), 0).unwrap();
}

#[test]
fn a_chapter_cut_to_the_notes_comes_back_alone() {
    for kept in [true, false] {
        let mut p = project();
        let (root_body, version) = recorded(&p);
        // The author cuts c1 to the notes and files a note under it.
        p.move_to(&id("c1"), &NodeId::notes_root(), 0).unwrap();
        file_research(&mut p, "c1");
        let report =
            super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, kept, &Default::default()).unwrap();
        assert_eq!(recorded(&p), (root_body.clone(), version.clone()), "kept={kept}");
        let tree = p.tree();
        assert_eq!(ids(&report.detached), ["research"], "kept={kept}");
        assert!(report.removed.is_empty(), "never trashed: kept={kept}");
        assert_eq!(tree.parent("research").map(|n| n.as_str()), Some(NOTES_ROOT));
        assert!(tree.is_live("research") && !tree.included("research"), "kept={kept}");
    }
}

#[test]
fn a_trashed_chapter_comes_back_without_what_it_took() {
    let mut p = project();
    let (root_body, version) = recorded(&p);
    file_research(&mut p, "c2");
    p.delete_subtree(&id("c2")).unwrap();
    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    assert_eq!(recorded(&p), (root_body, version));
    // What was in the trash with it stays in the trash.
    assert!(report.detached.is_empty());
    assert_eq!(ids(&report.left_in_trash), ["research"]);
    assert!(p.tree().is_deleted("research"));
}

#[test]
fn a_chapter_deep_in_the_trash_comes_back_and_what_it_held_stays_there() {
    let mut p = project();
    let (root_body, version) = recorded(&p);
    // c2 is filed under a note with a note of its own; the folder note is deleted.
    let mut folder = NodeRecord::new(id("folder"), Kind::Node);
    folder.title = "Folder".into();
    p.create_at(folder, &NodeId::notes_root(), 0).unwrap();
    p.move_to(&id("c2"), &id("folder"), 0).unwrap();
    file_research(&mut p, "c2");
    p.delete_subtree(&id("folder")).unwrap();
    assert!(p.tree().is_deleted("c2") && !p.tree().trash().contains(&id("c2")));
    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    assert_eq!(recorded(&p), (root_body, version));
    assert_eq!(ids(&report.left_in_trash), ["research"]);
    let tree = p.tree();
    assert!(tree.is_deleted("research") && tree.is_deleted("folder"), "nothing else came back");
}

#[test]
fn the_root_keeps_its_body_and_another_books_body_is_not_kept() {
    let mut p = project();
    let (_, version) = recorded(&p);
    // The root has a body now; the version names another.
    p.set_fields(&id(BOOK), |r| r.body = Some("node:preface".into())).unwrap();
    let report = super::restore_manuscript(&mut p, &id(BOOK), Some("node:old-preface"), &version, true, &Default::default())
        .unwrap();
    assert_eq!(report.kept_bodies, [(id(BOOK), "node:preface".to_string())]);
    assert_eq!(p.tree().record(BOOK).unwrap().body.as_deref(), Some("node:preface"));
    // A body another book owns is not kept: the version's name comes back.
    p.set_fields(&id("c1"), |r| r.body = Some("node:theirs".into())).unwrap();
    let foreign: std::collections::BTreeSet<String> = ["node:theirs".to_string()].into();
    let report = super::restore_manuscript(&mut p, &id(BOOK), Some("node:preface"), &version, true, &foreign).unwrap();
    assert!(report.kept_bodies.is_empty(), "{:?}", report.kept_bodies);
    assert_eq!(p.tree().record("c1").unwrap().body.as_deref(), Some("chapter:c1"));
}

#[test]
fn without_a_kept_copy_nothing_becomes_manuscript_text() {
    let mut p = project();
    let (root_body, version) = recorded(&p);
    // A chapter-local note under c3, which the author then excludes.
    file_research(&mut p, "c3");
    p.set_fields(&id("c3"), |r| r.excluded = true).unwrap();
    assert!(!p.tree().included("research"));
    // The version has c3 included: the note must not become included with it.
    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, false, &Default::default()).unwrap();
    assert_eq!(ids(&report.detached), ["research"]);
    let tree = p.tree();
    assert!(tree.included("c3") && !tree.included("research") && tree.is_live("research"));
    // An already included extra stays where it was (it was text before the restore).
    let mut q = project();
    let (root_body, version) = recorded(&q);
    file_research(&mut q, "c1");
    let report =
        super::restore_manuscript(&mut q, &id(BOOK), root_body.as_deref(), &version, false, &Default::default()).unwrap();
    assert!(report.detached.is_empty());
    assert!(q.tree().included("research"));
}

#[test]
fn nodes_stand_oldest_first_on_every_replica_whatever_is_done_to_them() {
    let mut a = project();
    let seeded = a.oldest_first();
    assert_eq!(seeded.iter().cloned().collect::<BTreeSet<_>>(), a.node_ids());
    let mut b = Project::load(&a.save()).unwrap();
    let make = |p: &mut Project, name: &str| {
        native::apply(p, |p| binder::create(p, name, name, "~notes", 0, binder::NewNode::Note)).unwrap();
    };
    make(&mut a, "new-z");
    make(&mut a, "new-a");
    make(&mut b, "other");
    a.merge(&mut b).unwrap();
    b.merge(&mut a).unwrap();
    let all = a.oldest_first();
    assert_eq!(all, b.oldest_first());
    assert_eq!(all[..seeded.len()], seeded[..], "what was there stands first");
    let place = |id: &str| all.iter().position(|n| n == id).unwrap();
    assert!(place("new-z") < place("new-a"));
    // A rename, a move and the trash leave it where it is.
    a.set_fields(&id("new-z"), |r| r.title = "Renamed".into()).unwrap();
    native::apply(&mut a, |p| binder::delete(p, "other")).unwrap();
    assert_eq!(a.oldest_first(), all);
}

#[test]
fn a_node_keeps_a_body_the_version_does_not_name() {
    let mut p = project();
    let (root_body, version) = recorded(&p);
    p.set_fields(&id("c1"), |r| r.body = Some("node:rewrite".into())).unwrap();
    let report =
        super::restore_manuscript(&mut p, &id(BOOK), root_body.as_deref(), &version, true, &Default::default()).unwrap();
    assert_eq!(report.kept_bodies, [(id("c1"), "node:rewrite".to_string())]);
    assert_eq!(p.tree().record("c1").unwrap().body.as_deref(), Some("node:rewrite"));
}
