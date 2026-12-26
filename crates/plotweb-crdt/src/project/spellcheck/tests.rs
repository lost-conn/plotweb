//! The spellcheck switch on real documents: two devices' changes merge, every write
//! passes `check_push`, bad shapes do not.

use super::*;
use crate::BookStructure;
use crate::project::goal::moved_only_bookkeeping;
use crate::project::{PushRefusal, binder, check_legacy, check_push, legacy_view, native, project_from_book};

fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    project_from_book("b", &b).unwrap().project
}

fn copy(p: &mut Project) -> Project {
    Project::load(&p.save()).unwrap()
}

/// Merge `device` into `server` as a push the server checks.
fn push(server: &mut Project, device: &mut Project) -> Result<(), Vec<PushRefusal>> {
    let stored = server.doc().clone();
    server.merge(device).unwrap();
    check_push(&stored, server.doc(), |_| false)
}

fn put(p: &mut Project, want: bool) {
    p.change(|p| set(p, "b", want)).unwrap();
}

fn keys(p: &Project) -> usize {
    let obj = manuscript_obj(p.doc(), "b").unwrap();
    p.doc().keys(&obj).filter(|k| is_key(k)).count()
}

#[test]
fn it_is_on_until_turned_off_and_only_off_is_stored() {
    let mut p = book();
    assert!(on(&p, "b"), "never asked");
    let heads = p.doc_mut().get_heads();
    put(&mut p, true);
    assert_eq!(p.doc_mut().get_heads(), heads, "on is written as nothing");
    put(&mut p, false);
    assert!(!on(&p, "b"));
    assert_eq!(keys(&p), 1);
    let heads = p.doc_mut().get_heads();
    put(&mut p, false);
    assert_eq!(p.doc_mut().get_heads(), heads, "the same again writes nothing");
    put(&mut p, true);
    assert!(on(&p, "b"));
    assert_eq!(keys(&p), 0);
    assert!(p.change(|p| set(p, "nowhere", false)).is_err());
    assert!(on(&p, "nowhere"));
}

#[test]
fn a_device_that_touched_something_else_leaves_it_off() {
    let mut server = book();
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    put(&mut a, false);
    // What an older build writes to a manuscript: its settings, not this key.
    let mut meta = b.manuscripts().remove(&NodeId::from("b")).unwrap();
    meta.show_titles = true;
    b.set_manuscript_meta(&NodeId::from("b"), &meta).unwrap();
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    assert!(!on(&server, "b"));
}

#[test]
fn a_rescue_carries_what_this_device_changed() {
    for (was, ours_to, theirs_to, want) in [
        (true, false, true, false),
        (false, true, false, true),
        (true, true, false, false),
        (false, false, true, true),
        (true, false, false, false),
    ] {
        let mut base = book();
        put(&mut base, was);
        let (mut ours, mut fresh) = (copy(&mut base), copy(&mut base));
        put(&mut ours, ours_to);
        put(&mut fresh, theirs_to);
        carry(&base, &ours, &mut fresh).unwrap();
        assert_eq!(on(&fresh, "b"), want, "{was} {ours_to} {theirs_to}");
    }
}

/// `check_push`'s verdict on one raw write to manuscript b's map.
fn raw(value: impl Into<ScalarValue>) -> Result<(), Vec<PushRefusal>> {
    let mut server = book();
    let mut device = copy(&mut server);
    let obj = manuscript_obj(device.doc(), "b").unwrap();
    device.doc_mut().put(&obj, KEY, value).unwrap();
    push(&mut server, &mut device)
}

#[test]
fn a_push_of_the_wrong_shape_is_refused() {
    raw(false).unwrap();
    raw(true).unwrap();
    let refused = Err(vec![PushRefusal::Spellcheck { manuscript: "b".into() }]);
    assert_eq!(raw("off"), refused);
    assert_eq!(raw(0u64), refused);
}

#[test]
fn a_bad_value_already_stored_reads_as_on_and_holds_nothing_up() {
    let mut server = book();
    let obj = manuscript_obj(server.doc(), "b").unwrap();
    server.doc_mut().put(&obj, KEY, "no").unwrap();
    assert!(on(&server, "b"));
    let mut device = copy(&mut server);
    put(&mut device, false);
    push(&mut server, &mut device).unwrap();
    assert!(!on(&server, "b"));
}

#[test]
fn it_is_no_part_of_the_book_nor_an_edit_of_it() {
    let mut p = book();
    let (view, tree, metas) = (legacy_view(&p), p.tree(), p.manuscripts());
    let before = p.doc_mut().get_heads();
    put(&mut p, false);
    assert!(moved_only_bookkeeping(p.doc_mut(), &before));
    assert_eq!((legacy_view(&p), p.tree(), p.manuscripts()), (view, tree, metas));
    check_legacy(&p).unwrap();
    native::apply(&mut p, |p| binder::delete(p, "b")).unwrap();
    native::apply(&mut p, |p| binder::restore(p, "b").map(|_| ())).unwrap();
    assert!(!on(&p, "b"), "trashed and restored with it");
}
