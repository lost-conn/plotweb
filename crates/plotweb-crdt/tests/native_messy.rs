//! Every client write of P7b (`plotweb_crdt::project::native`) on a tree that has been
//! through the concurrency the tree core resolves: a note recovered from under a note
//! deleted elsewhere (`Recovery::ParentDeleted`), an undone cycle move, and two
//! concurrent drags of one chapter (one undone). Each op must land, keep the book flat,
//! and leave the old build's adapter able to write (P7b review round 1).

use plotweb_crdt::BookStructure;
use plotweb_crdt::project::native::{self, NoteEdit};
use plotweb_crdt::project::{Project, apply_legacy_edit, check_legacy, legacy_view, project_from_book};

fn flat_book() -> BookStructure {
    let mut b = BookStructure {
        title: "Book".into(),
        created_at: "2026-01-01 00:00:00".into(),
        ..Default::default()
    };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into()), ("c3".into(), "Three".into())];
    b.add_note("n1", "Alicia", None, Some("#f00"));
    b.add_note("n2", "Bob", Some("n1"), None);
    b.add_note("n3", "Castle", None, None);
    b.add_note("n4", "Dawn", None, None);
    b.add_note("n5", "Eve", None, None);
    b
}

fn merge(a: &mut Project, b: &mut Project) {
    a.merge(&mut Project::load(&b.save()).unwrap()).unwrap();
    b.merge(&mut Project::load(&a.save()).unwrap()).unwrap();
}

/// A tree with a recovered note (created under a note deleted elsewhere), an undone
/// move (two notes moved under each other concurrently) and two concurrent drags of
/// one chapter (one undone).
fn messy() -> Project {
    let mut seed = project_from_book("book-1", &flat_book()).unwrap().project;
    let mut a = Project::load(&seed.save()).unwrap();
    let mut b = Project::load(&seed.save()).unwrap();
    native::apply(&mut a, |p| native::delete_note(p, "n1")).unwrap();
    native::apply(&mut b, |p| native::create_note(p, "n7", "Orphan", Some("n1"), None, None)).unwrap();
    native::apply(&mut a, |p| native::move_note(p, "n4", Some("n5"), 0)).unwrap();
    native::apply(&mut b, |p| native::move_note(p, "n5", Some("n4"), 0)).unwrap();
    native::apply(&mut a, |p| native::move_chapter(p, "c1", 2)).unwrap();
    native::apply(&mut b, |p| native::move_chapter(p, "c1", 1)).unwrap();
    merge(&mut a, &mut b);
    let t = a.tree();
    assert!(!t.recovered().is_empty(), "a recovered node");
    assert!(!t.undone().is_empty(), "an undone move");
    assert!(check_legacy(&a).is_ok(), "still flat: {:?}", check_legacy(&a));
    a
}

type Op = (&'static str, Box<dyn Fn(&mut Project) -> Result<(), native::NativeError>>);

#[test]
fn client_ops_land_on_a_messy_but_flat_tree() {
    let mut base = messy();
    let ops: Vec<Op> = vec![
        ("create root note", Box::new(|p| native::create_note(p, "n9", "New", None, None, None))),
        ("create under recovered", Box::new(|p| native::create_note(p, "n9", "New", Some("n7"), None, None))),
        ("move recovered to 0", Box::new(|p| native::move_note(p, "n7", None, 0))),
        ("move into recovered", Box::new(|p| native::move_note(p, "n3", Some("n7"), 0))),
        ("move undone n4 to root", Box::new(|p| native::move_note(p, "n4", None, 0))),
        ("move undone n5 to root end", Box::new(|p| native::move_note(p, "n5", None, 99))),
        ("delete recovered", Box::new(|p| native::delete_note(p, "n7"))),
        ("collapse", Box::new(|p| native::set_collapsed(p, "n5", true))),
        (
            "rename recovered",
            Box::new(|p| native::update_note(p, "n7", NoteEdit { title: Some("X".into()), ..Default::default() })),
        ),
        ("add chapter", Box::new(|p| native::add_chapter(p, "c9", "Nine"))),
        ("drag c1 to 0", Box::new(|p| native::move_chapter(p, "c1", 0))),
        ("drag c2 to end", Box::new(|p| native::move_chapter(p, "c2", 2))),
        ("drag c3 to 1", Box::new(|p| native::move_chapter(p, "c3", 1))),
        ("delete c1", Box::new(|p| native::delete_chapter(p, "c1"))),
    ];
    let mut failures = vec![];
    for (name, op) in ops {
        let mut p = Project::load(&base.save()).unwrap();
        match native::apply(&mut p, |p| op(p)) {
            Ok(()) => {
                if let Err(e) = check_legacy(&p) {
                    failures.push(format!("{name}: not flat after: {e}"));
                }
                // The old device can still edit.
                let before = legacy_view(&p);
                let mut after = before.clone();
                after.title.push('!');
                if let Err(e) = apply_legacy_edit(&mut p, &before, &after) {
                    failures.push(format!("{name}: adapter refuses after: {e}"));
                }
            }
            Err(e) => failures.push(format!("{name}: {e:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
