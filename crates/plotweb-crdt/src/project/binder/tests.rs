//! The binder's ops on a migrated (flat) project: body names, roles on entry, the
//! excluded toggle, numbering after a cut, the trash, and that every write passes
//! `check_push` as a device's push would.

use super::*;
use crate::BookStructure;
use crate::project::native::apply;
use crate::project::{check_legacy, check_push, project_from_book};
use plotweb_common::tree::{MoveRefusal, NOTES_ROOT};

fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![
        ("c1".into(), "One".into()),
        ("c2".into(), "Two".into()),
        ("c3".into(), "Three".into()),
    ];
    b.add_note("n1", "Cast", None, None);
    project_from_book("b", &b).unwrap().project
}

fn root(p: &Project) -> String {
    p.tree().manuscripts()[0].0.clone()
}

/// Run `op` as one native change on a device's copy and check the push the server
/// would see.
fn on_device<T>(p: &mut Project, op: impl FnOnce(&mut Project) -> Result<T, NativeError>) -> Result<T, NativeError> {
    let before = p.doc().clone();
    let out = apply(p, op);
    let after = p.doc().clone();
    check_push(&before, &after, |_| false).unwrap_or_else(|r| panic!("push refused: {r:?}"));
    out
}

#[test]
fn new_nodes_are_named_by_where_they_are_made() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| create(p, "c4", "Four", &m, usize::MAX, NewNode::Section)).unwrap();
    on_device(&mut p, |p| create(p, "s1", "Scene", "c1", usize::MAX, NewNode::Section)).unwrap();
    on_device(&mut p, |p| create(p, "n2", "Idea", NOTES_ROOT, usize::MAX, NewNode::Note)).unwrap();
    on_device(&mut p, |p| create(p, "l1", "Local", "c2", usize::MAX, NewNode::Note)).unwrap();
    let t = p.tree();
    assert_eq!(t.record("c4").unwrap().body.as_deref(), Some("chapter:c4"));
    assert_eq!(t.record("s1").unwrap().body.as_deref(), Some("node:s1"));
    assert_eq!(t.record("n2").unwrap().body.as_deref(), Some("note:n2"));
    assert_eq!(t.record("l1").unwrap().body.as_deref(), Some("node:l1"));
    // Roles from the stack (migrated: ["Chapter"]; deeper takes the last, Q1 (a)).
    assert_eq!(t.record("c4").unwrap().role, Some(Role("Chapter".into())));
    assert_eq!(t.record("s1").unwrap().role, Some(Role("Chapter".into())));
    assert_eq!(t.record("n2").unwrap().role, None);
    // A note made inside a chapter is role-less and excluded (decision 4).
    assert!(t.record("l1").unwrap().excluded && t.record("l1").unwrap().role.is_none());
    assert!(!t.included("l1") && t.included("s1"));
    // A new chapter at the top level keeps the book flat; a nested scene does not.
    let mut flat = book();
    let m = root(&flat);
    on_device(&mut flat, |p| create(p, "c4", "Four", &m, usize::MAX, NewNode::Section)).unwrap();
    assert!(check_legacy(&flat).is_ok());
    assert!(check_legacy(&p).is_err());
}

#[test]
fn the_level_stack_names_new_depths_and_changing_it_re_roles_nothing() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &[" Chapter ".into(), "Scene".into(), "".into(), "Scene".into()])).unwrap();
    assert_eq!(p.manuscripts()[&NodeId::from(m.as_str())].levels, vec!["Chapter", "Scene"]);
    on_device(&mut p, |p| create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
    assert_eq!(p.tree().record("s1").unwrap().role, Some(Role("Scene".into())));
    on_device(&mut p, |p| set_levels(p, &m, &["Part".into(), "Chapter".into(), "Scene".into()])).unwrap();
    assert_eq!(p.tree().record("c1").unwrap().role, Some(Role("Chapter".into())), "never re-roled");
    assert!(on_device(&mut p, |p| set_levels(p, &m, &[" ".into()])).is_err(), "at least one level");
}

#[test]
fn a_move_keeps_its_role_and_a_note_takes_one_on_entry() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
    // A chapter nested under another keeps "Chapter".
    let moved = on_device(&mut p, |p| move_node(p, "c3", "c2", 0)).unwrap();
    assert!(moved.was_included && moved.now_included && moved.role_taken.is_none());
    assert_eq!(p.tree().record("c3").unwrap().role, Some(Role("Chapter".into())));
    // A note moved under a chapter takes the role of its depth, in the same change.
    let heads = p.doc().clone().get_heads();
    let moved = on_device(&mut p, |p| move_node(p, "n1", "c1", 0)).unwrap();
    assert_eq!(moved.role_taken, Some(Role("Scene".into())));
    assert!(!moved.was_included && moved.now_included);
    assert_eq!(p.tree().record("n1").unwrap().role, Some(Role("Scene".into())));
    let changes = p.doc().clone().get_changes(&heads).len();
    assert_eq!(changes, 1, "move and role in one change");
    // Cut it back out: it keeps the role, and stops counting.
    let cut = on_device(&mut p, |p| cut_to_notes(p, "n1")).unwrap();
    assert!(cut.was_included && !cut.now_included);
    assert_eq!(p.tree().parent("n1").map(|n| n.as_str()), Some(NOTES_ROOT));
    assert_eq!(p.tree().record("n1").unwrap().role, Some(Role("Scene".into())));
}

#[test]
fn moves_the_tree_refuses_are_refused_with_their_reason() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
    let refusal = |r: Result<Moved, NativeError>| match r {
        Err(NativeError::Project(crate::project::ProjectError::Move(why))) => why,
        other => panic!("expected a move refusal, got {other:?}"),
    };
    assert_eq!(refusal(on_device(&mut p, |p| move_node(p, "c1", "s1", 0))), MoveRefusal::IntoOwnSubtree);
    assert_eq!(refusal(on_device(&mut p, |p| move_node(p, &m, NOTES_ROOT, 0))), MoveRefusal::ManuscriptRootsDoNotMove);
    assert_eq!(
        refusal(on_device(&mut p, |p| move_node(p, "c1", plotweb_common::tree::MANUSCRIPTS_ROOT, 0))),
        MoveRefusal::NotAManuscript
    );
}

#[test]
fn numbering_counts_included_numbered_nodes_and_closes_up_after_a_cut() {
    let mut p = book();
    let m = root(&p);
    let meta = |p: &Project| p.manuscripts()[&NodeId::from(m.as_str())].clone();
    let nums = |p: &Project| {
        let n = numerals(&p.tree(), &m, &meta(p));
        ["c1", "c2", "c3"].map(|id| n.get(&NodeId::from(id)).copied())
    };
    assert_eq!(nums(&p), [Some(1), Some(2), Some(3)]);
    on_device(&mut p, |p| cut_to_notes(p, "c2")).unwrap();
    assert_eq!(nums(&p), [Some(1), None, Some(2)]);
    on_device(&mut p, |p| move_node(p, "c2", &m, 1)).unwrap();
    assert_eq!(nums(&p), [Some(1), Some(2), Some(3)], "the number returns");
    on_device(&mut p, |p| set_numbered(p, "c1", false)).unwrap();
    assert_eq!(nums(&p), [None, Some(1), Some(2)]);
    on_device(&mut p, |p| set_excluded(p, "c2", true)).unwrap();
    assert_eq!(nums(&p), [None, None, Some(1)]);
    // Per parent: scenes restart under each chapter.
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
    on_device(&mut p, |p| set_numbering(p, &m, Numbering::PerParent)).unwrap();
    for (s, c) in [("sa", "c3"), ("sb", "c3"), ("sx", "c1")] {
        on_device(&mut p, |p| create(p, s, s, c, usize::MAX, NewNode::Section)).unwrap();
    }
    let n = numerals(&p.tree(), &m, &meta(&p));
    assert_eq!(n.get(&NodeId::from("sa")), Some(&1));
    assert_eq!(n.get(&NodeId::from("sb")), Some(&2));
    assert_eq!(n.get(&NodeId::from("sx")), Some(&1));
    assert_eq!(role_counts(&p.tree(), &m, &meta(&p)), vec![("Chapter".into(), 2), ("Scene".into(), 3)]);
}

#[test]
fn exclusion_is_for_manuscript_nodes_and_keeps_the_place() {
    let mut p = book();
    on_device(&mut p, |p| set_excluded(p, "c2", true)).unwrap();
    let t = p.tree();
    assert!(!t.included("c2") && t.record("c2").unwrap().excluded);
    assert_eq!(t.children(&root(&p))[1].as_str(), "c2", "stays where it is");
    assert!(on_device(&mut p, |p| set_excluded(p, "n1", true)).is_err(), "a note has nothing to toggle");
    on_device(&mut p, |p| set_excluded(p, "c2", false)).unwrap();
    assert!(p.tree().included("c2"));
}

#[test]
fn delete_goes_to_the_trash_and_restore_brings_it_back_in_place() {
    let mut p = book();
    on_device(&mut p, |p| create(p, "s1", "Scene", "c2", 0, NewNode::Section)).unwrap();
    on_device(&mut p, |p| delete(p, "c2")).unwrap();
    let t = p.tree();
    assert!(t.trash().iter().any(|n| n.as_str() == "c2"));
    assert!(t.is_deleted("s1"), "its subtree goes with it");
    let back = on_device(&mut p, |p| restore(p, "c2")).unwrap();
    assert_eq!(back.to.as_str(), root(&p));
    let t = p.tree();
    assert_eq!(t.children(&root(&p))[1].as_str(), "c2");
    assert!(t.included("s1"));
    // Dragging a trashed row out restores it where it is dropped.
    on_device(&mut p, |p| delete(p, "c3")).unwrap();
    let moved = on_device(&mut p, |p| move_node(p, "c3", NOTES_ROOT, 0)).unwrap();
    assert!(moved.restored && !moved.now_included);
}

#[test]
fn keep_here_clears_a_recovered_badge() {
    // Two replicas: one deletes c2 while the other moves n1 into it.
    let mut a = book();
    let mut b = Project::load(&a.save()).unwrap();
    b.doc_mut().set_actor(automerge::ActorId::random());
    apply(&mut a, |p| delete(p, "c2")).unwrap();
    apply(&mut b, |p| move_node(p, "n1", "c2", 0)).unwrap();
    a.merge(&mut b).unwrap();
    let t = a.tree();
    assert!(t.is_recovered("n1"), "orphan recovered to the notes");
    assert_eq!(t.parent("n1").map(|n| n.as_str()), Some(NOTES_ROOT));
    on_device(&mut a, |p| keep_here(p, "n1")).unwrap();
    assert!(!a.tree().is_recovered("n1"));
    assert_eq!(a.tree().parent("n1").map(|n| n.as_str()), Some(NOTES_ROOT));
}

/// Changes made since `heads`.
fn changes_since(p: &Project, heads: &[automerge::ChangeHash]) -> usize {
    p.doc().clone().get_changes(heads).len()
}

#[test]
fn a_note_made_anywhere_in_the_notes_tree_is_a_note_document_and_stays_legacy() {
    let mut p = book();
    on_device(&mut p, |p| create(p, "n2", "Under", "n1", usize::MAX, NewNode::Note)).unwrap();
    on_device(&mut p, |p| create(p, "n3", "Deeper", "n2", usize::MAX, NewNode::Section)).unwrap();
    let t = p.tree();
    assert_eq!(t.record("n2").unwrap().body.as_deref(), Some("note:n2"));
    assert_eq!(t.record("n3").unwrap().body.as_deref(), Some("note:n3"));
    assert!(t.record("n3").unwrap().role.is_none(), "a section made in the notes is a note");
    assert!(check_legacy(&p).is_ok(), "a nested note is what the legacy notes tree holds");
}

#[test]
fn including_gives_every_role_less_node_that_now_counts_its_role_in_the_same_change() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
    // "New note here" + Include: the chapter-local note takes the role of its depth.
    on_device(&mut p, |p| create(p, "l1", "Local", "c1", usize::MAX, NewNode::Note)).unwrap();
    let heads = p.doc().clone().get_heads();
    on_device(&mut p, |p| set_excluded(p, "l1", false)).unwrap();
    assert_eq!(changes_since(&p, &heads), 1, "include and role in one change");
    let t = p.tree();
    assert!(t.included("l1"));
    assert_eq!(t.record("l1").unwrap().role, Some(Role("Scene".into())));
    // A note under an excluded chapter: including the note alone counts nothing (no role);
    // including the chapter makes it count, and it takes its role then.
    on_device(&mut p, |p| set_excluded(p, "c2", true)).unwrap();
    on_device(&mut p, |p| create(p, "l2", "Aside", "c2", usize::MAX, NewNode::Note)).unwrap();
    on_device(&mut p, |p| set_excluded(p, "l2", false)).unwrap();
    assert!(!p.tree().included("l2") && p.tree().record("l2").unwrap().role.is_none());
    on_device(&mut p, |p| set_excluded(p, "c2", false)).unwrap();
    let t = p.tree();
    assert!(t.included("l2"));
    assert_eq!(t.record("l2").unwrap().role, Some(Role("Scene".into())));
    assert_eq!(t.record("c2").unwrap().role, Some(Role("Chapter".into())), "a role is never replaced");
}

#[test]
fn an_included_node_cannot_lose_its_role_but_an_excluded_one_can() {
    let mut p = book();
    match on_device(&mut p, |p| set_role(p, "c1", None)) {
        Err(NativeError::Refused(why)) => assert_eq!(why, INCLUDED_NEEDS_ROLE),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(p.tree().record("c1").unwrap().role, Some(Role("Chapter".into())));
    on_device(&mut p, |p| set_excluded(p, "c1", true)).unwrap();
    on_device(&mut p, |p| set_role(p, "c1", None)).unwrap();
    assert!(p.tree().record("c1").unwrap().role.is_none());
    // Including it again gives it the role of its depth back.
    on_device(&mut p, |p| set_excluded(p, "c1", false)).unwrap();
    assert_eq!(p.tree().record("c1").unwrap().role, Some(Role("Chapter".into())));
}

#[test]
fn a_moved_subtree_takes_roles_and_undo_takes_them_back_with_the_move() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into(), "Beat".into()])).unwrap();
    on_device(&mut p, |p| create(p, "n2", "Under", "n1", usize::MAX, NewNode::Note)).unwrap();
    let moved = on_device(&mut p, |p| move_node(p, "n1", "c1", 0)).unwrap();
    assert_eq!(moved.role_taken, Some(Role("Scene".into())));
    assert_eq!(
        moved.roles_given,
        vec![(NodeId::from("n1"), Role("Scene".into())), (NodeId::from("n2"), Role("Beat".into()))]
    );
    assert_eq!(p.tree().record("n2").unwrap().role, Some(Role("Beat".into())));
    let heads = p.doc().clone().get_heads();
    on_device(&mut p, |p| move_back(p, "n1", NOTES_ROOT, 0, &moved.roles_given)).unwrap();
    assert_eq!(changes_since(&p, &heads), 1, "the move back and the roles in one change");
    let t = p.tree();
    assert_eq!(t.parent("n1").map(|n| n.as_str()), Some(NOTES_ROOT));
    assert!(t.record("n1").unwrap().role.is_none() && t.record("n2").unwrap().role.is_none());
    // A move that kept a role gives nothing back to take.
    let moved = on_device(&mut p, |p| cut_to_notes(p, "c3")).unwrap();
    assert!(moved.roles_given.is_empty());
    on_device(&mut p, |p| move_back(p, "c3", &m, 2, &moved.roles_given)).unwrap();
    assert_eq!(p.tree().record("c3").unwrap().role, Some(Role("Chapter".into())));
}

#[test]
fn undo_keeps_a_role_the_author_changed_after_the_move() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into(), "Beat".into()])).unwrap();
    on_device(&mut p, |p| create(p, "n2", "Under", "n1", usize::MAX, NewNode::Note)).unwrap();
    let moved = on_device(&mut p, |p| move_node(p, "n1", "c1", 0)).unwrap();
    // Within the Undo window the author makes the moved note an Interlude.
    on_device(&mut p, |p| set_role(p, "n1", Some("Interlude"))).unwrap();
    on_device(&mut p, |p| move_back(p, "n1", NOTES_ROOT, 0, &moved.roles_given)).unwrap();
    let t = p.tree();
    assert_eq!(t.record("n1").unwrap().role, Some(Role("Interlude".into())), "changed since: kept");
    assert!(t.record("n2").unwrap().role.is_none(), "still the role given: taken back");
}

#[test]
fn undoing_a_restore_takes_back_the_roles_it_gave_in_the_same_change() {
    let mut p = book();
    let m = root(&p);
    on_device(&mut p, |p| set_levels(p, &m, &["Chapter".into(), "Scene".into(), "Beat".into()])).unwrap();
    on_device(&mut p, |p| create(p, "n2", "Under", "n1", usize::MAX, NewNode::Note)).unwrap();
    // n1 (and n2) into an excluded chapter: nothing counts, so no roles.
    on_device(&mut p, |p| set_excluded(p, "c1", true)).unwrap();
    let moved = on_device(&mut p, |p| move_node(p, "n1", "c1", 0)).unwrap();
    assert!(moved.roles_given.is_empty());
    // Deleted from there, and the chapter included again while n1 is in the trash.
    on_device(&mut p, |p| delete(p, "n1")).unwrap();
    on_device(&mut p, |p| set_excluded(p, "c1", false)).unwrap();
    // Restore (the Trash's Restore) puts it back where it now counts: roles on entry.
    let restored = on_device(&mut p, |p| restore(p, "n1")).unwrap();
    assert_eq!(restored.to.as_str(), "c1");
    let given = vec![(NodeId::from("n1"), Role("Scene".into())), (NodeId::from("n2"), Role("Beat".into()))];
    assert_eq!(restored.roles_given, given);
    let heads = p.doc().clone().get_heads();
    on_device(&mut p, |p| delete_back(p, "n1", &restored.roles_given)).unwrap();
    assert_eq!(changes_since(&p, &heads), 1, "back to the trash and the roles in one change");
    let t = p.tree();
    assert!(t.is_deleted("n1"));
    assert!(t.record("n1").unwrap().role.is_none() && t.record("n2").unwrap().role.is_none());
    // Restore by a drag out of the trash: the same take-back.
    let moved = on_device(&mut p, |p| move_node(p, "n1", "c1", 0)).unwrap();
    assert!(moved.restored);
    assert_eq!(moved.roles_given, given);
    on_device(&mut p, |p| delete_back(p, "n1", &moved.roles_given)).unwrap();
    let t = p.tree();
    assert!(t.is_deleted("n1") && t.record("n1").unwrap().role.is_none());
}
