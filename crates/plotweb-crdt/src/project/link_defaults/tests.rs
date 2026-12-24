//! New links' defaults on real documents: two devices' changes merge, every write passes
//! `check_push`, bad shapes do not.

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

fn to(limit: Option<u64>, pinned: bool) -> LinkDefaults {
    LinkDefaults { limit, pinned }
}

fn put(p: &mut Project, want: LinkDefaults) {
    p.change(|p| set(p, "b", &want)).unwrap();
}

#[test]
fn they_are_set_changed_and_put_back() {
    let mut p = book();
    assert_eq!(defaults(&p, "b"), LinkDefaults::default());
    let heads = p.doc_mut().get_heads();
    put(&mut p, LinkDefaults::default());
    assert_eq!(p.doc_mut().get_heads(), heads, "the plain start is written as nothing");
    for want in [to(Some(3), false), to(Some(3), true), to(None, true), to(Some(1), false)] {
        put(&mut p, want);
        assert_eq!(defaults(&p, "b"), want);
        let heads = p.doc_mut().get_heads();
        put(&mut p, want);
        assert_eq!(p.doc_mut().get_heads(), heads, "the same again writes nothing");
    }
    put(&mut p, LinkDefaults::default());
    let obj = manuscript_obj(p.doc(), "b").unwrap();
    assert_eq!(p.doc().keys(&obj).filter(|k| is_key(k)).count(), 0);
    for bad in [0, 10_001] {
        assert!(p.change(|p| set(p, "b", &to(Some(bad), false))).is_err());
    }
    assert!(p.change(|p| set(p, "nowhere", &to(Some(1), false))).is_err());
    assert_eq!(defaults(&p, "nowhere"), LinkDefaults::default());
}

#[test]
fn two_devices_changes_merge() {
    let mut server = book();
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    // One each: both land.
    put(&mut a, to(Some(3), false));
    put(&mut b, to(None, true));
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    assert_eq!(defaults(&server, "b"), to(Some(3), true));
    // The same one: every copy settles on one of the two, and the next write ends it.
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    put(&mut a, to(Some(5), true));
    put(&mut b, to(Some(8), true));
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    a.merge(&mut server).unwrap();
    b.merge(&mut server).unwrap();
    let won = defaults(&server, "b");
    assert!([Some(5), Some(8)].contains(&won.limit));
    assert_eq!((defaults(&a, "b"), defaults(&b, "b")), (won, won));
    put(&mut a, to(Some(2), true));
    push(&mut server, &mut a).unwrap();
    assert_eq!(defaults(&server, "b"), to(Some(2), true));
}

#[test]
fn a_rescue_carries_each_on_its_own_and_keeps_the_servers_on_both_sides() {
    let mut base = book();
    put(&mut base, to(Some(3), false));
    let (mut ours, mut fresh) = (copy(&mut base), copy(&mut base));
    put(&mut ours, to(Some(4), true));
    put(&mut fresh, to(Some(9), false));
    carry(&base, &ours, &mut fresh).unwrap();
    assert_eq!(defaults(&fresh, "b"), to(Some(9), true));
    let heads = fresh.doc_mut().get_heads();
    carry(&base, &ours, &mut fresh).unwrap();
    assert_eq!(fresh.doc_mut().get_heads(), heads, "again: nothing");
}

/// `check_push`'s verdict on one raw write to manuscript b's map.
fn raw(key: &str, value: impl Into<ScalarValue>) -> Result<(), Vec<PushRefusal>> {
    let mut server = book();
    let mut device = copy(&mut server);
    let obj = manuscript_obj(device.doc(), "b").unwrap();
    device.doc_mut().put(&obj, key, value).unwrap();
    push(&mut server, &mut device)
}

#[test]
fn a_push_of_the_wrong_shape_is_refused() {
    raw(LIMIT, 3u64).unwrap();
    raw(LIMIT, 10_000i64).unwrap();
    raw(PINNED, true).unwrap();
    raw(PINNED, false).unwrap();
    let refused = |key: &str, r: Result<(), Vec<PushRefusal>>| {
        assert_eq!(r, Err(vec![PushRefusal::LinkDefaults { manuscript: "b".into(), key: key.into() }]), "{key}");
    };
    refused(LIMIT, raw(LIMIT, 0u64));
    refused(LIMIT, raw(LIMIT, 10_001u64));
    refused(LIMIT, raw(LIMIT, -1i64));
    refused(LIMIT, raw(LIMIT, "3"));
    refused(PINNED, raw(PINNED, "yes"));
    refused(PINNED, raw(PINNED, 1u64));
}

#[test]
fn a_bad_value_already_stored_reads_as_the_plain_start_and_holds_nothing_up() {
    let mut server = book();
    let obj = manuscript_obj(server.doc(), "b").unwrap();
    server.doc_mut().put(&obj, LIMIT, "lots").unwrap();
    server.doc_mut().put(&obj, PINNED, 7u64).unwrap();
    assert_eq!(defaults(&server, "b"), LinkDefaults::default());
    let mut device = copy(&mut server);
    put(&mut device, to(None, true));
    push(&mut server, &mut device).unwrap();
    assert_eq!(defaults(&server, "b"), to(None, true));
}

#[test]
fn they_are_no_part_of_the_book_nor_an_edit_of_it() {
    let mut p = book();
    let (view, tree, metas) = (legacy_view(&p), p.tree(), p.manuscripts());
    let before = p.doc_mut().get_heads();
    put(&mut p, to(Some(2), true));
    assert!(moved_only_bookkeeping(p.doc_mut(), &before));
    assert_eq!((legacy_view(&p), p.tree(), p.manuscripts()), (view, tree, metas));
    check_legacy(&p).unwrap();
    native::apply(&mut p, |p| binder::set_levels(p, "b", &["Chapter".into(), "Scene".into()])).unwrap();
    native::apply(&mut p, |p| binder::delete(p, "b")).unwrap();
    native::apply(&mut p, |p| binder::restore(p, "b").map(|_| ())).unwrap();
    assert_eq!(defaults(&p, "b"), to(Some(2), true), "trashed and restored with it");
}
