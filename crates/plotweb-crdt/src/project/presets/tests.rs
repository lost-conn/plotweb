//! The list on real documents: edits on two devices all land, nothing an older build does
//! takes any of it away, a push of the wrong shape is refused.

use super::*;
use crate::BookStructure;
use crate::project::{
    PushRefusal, apply_legacy_edit, binder, check_legacy, check_push, legacy_view, native, project_from_book,
};
use automerge::ScalarValue;
use plotweb_common::text_preset::Look;

fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    project_from_book("b", &b).unwrap().project
}

fn copy(p: &mut Project) -> Project {
    Project::load(&p.save()).unwrap()
}

fn push(server: &mut Project, device: &mut Project) -> Result<(), Vec<PushRefusal>> {
    let stored = server.doc().clone();
    server.merge(device).unwrap();
    check_push(&stored, server.doc(), |_| false)
}

fn preset(id: &str, font: &str, order: u64) -> Preset {
    let look = Look { font: Some(font.into()), size: Some("large".into()) };
    Preset { id: id.into(), name: id.to_uppercase(), look, order }
}

fn put(p: &mut Project, preset: &Preset) {
    p.change(|p| set(p, preset)).unwrap();
}

fn delete(p: &mut Project, id: &str) {
    let meta = get_obj(p.doc(), &ROOT, "meta").unwrap();
    p.doc_mut().delete(&meta, format!("{KEY_PREFIX}{id}")).unwrap();
}

fn listed(p: &Project) -> Vec<(String, Option<String>)> {
    list(p).into_iter().map(|p| (p.id, p.look.font)).collect()
}

fn all(of: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    of.iter().map(|(id, font)| (id.to_string(), Some(font.to_string()))).collect()
}

#[test]
fn a_preset_is_made_changed_and_listed_in_its_place() {
    let mut p = book();
    assert!(list(&p).is_empty());
    put(&mut p, &preset("log", "Lora", 2));
    put(&mut p, &preset("letter", "Caveat", 1));
    put(&mut p, &preset("note", "Lato", 2));
    assert_eq!(listed(&p), all(&[("letter", "Caveat"), ("log", "Lora"), ("note", "Lato")]));
    let heads = p.doc_mut().get_heads();
    put(&mut p, &preset("log", "Lora", 2));
    assert_eq!(p.doc_mut().get_heads(), heads, "the same again writes nothing");
    put(&mut p, &preset("log", "Karla", 0));
    assert_eq!(list(&p)[0], preset("log", "Karla", 0));
    assert_eq!(looks(&p)["log"].font.as_deref(), Some("Karla"));
    assert!(p.change(|p| set(p, &preset("Log", "Lora", 0))).is_err());
    assert!(p.change(|p| set(p, &preset("log", "x;y", 0))).is_err());
    assert_eq!(listed(&copy(&mut p)), listed(&p));
}

#[test]
fn what_two_devices_do_to_different_presets_all_lands() {
    let mut server = book();
    put(&mut server, &preset("letter", "Caveat", 1));
    put(&mut server, &preset("log", "Lora", 2));
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    put(&mut a, &preset("letter", "Karla", 1));
    put(&mut a, &preset("new-a", "Lato", 3));
    delete(&mut b, "log");
    put(&mut b, &preset("new-b", "Arvo", 4));
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    a.merge(&mut server).unwrap();
    b.merge(&mut server).unwrap();
    let want = all(&[("letter", "Karla"), ("new-a", "Lato"), ("new-b", "Arvo")]);
    assert_eq!((listed(&server), listed(&a), listed(&b)), (want.clone(), want.clone(), want));
}

#[test]
fn one_preset_edited_on_two_devices_settles_and_an_edit_outlives_a_delete() {
    let mut server = book();
    put(&mut server, &preset("letter", "Caveat", 1));
    let (mut a, mut b, mut c) = (copy(&mut server), copy(&mut server), copy(&mut server));
    put(&mut a, &preset("letter", "Karla", 1));
    put(&mut b, &preset("letter", "Lato", 1));
    delete(&mut c, "letter");
    for device in [&mut a, &mut b, &mut c] {
        push(&mut server, device).unwrap();
    }
    for device in [&mut a, &mut b, &mut c] {
        device.merge(&mut server).unwrap();
    }
    let won = listed(&server);
    assert!([all(&[("letter", "Karla")]), all(&[("letter", "Lato")])].contains(&won), "{won:?}");
    assert_eq!((listed(&a), listed(&b), listed(&c)), (won.clone(), won.clone(), won));
    // The next write ends it, also when it says what already shows.
    let shown = list(&a).remove(0);
    put(&mut a, &shown);
    let meta = get_obj(a.doc(), &ROOT, "meta").unwrap();
    assert_eq!(a.doc().get_all(&meta, "preset:letter").unwrap().len(), 1);
}

/// Everything that rewrites a project's settings or structure, old paths included.
#[test]
fn no_other_write_takes_a_preset_away() {
    let mut p = book();
    put(&mut p, &preset("letter", "Caveat", 1));
    put(&mut p, &preset("log", "Lora", 2));
    let meta = get_obj(p.doc(), &ROOT, "meta").unwrap();
    // One of a later build, which this one cannot read.
    p.doc_mut().put(&meta, "preset:later", r#"["v2"]"#).unwrap();
    let raw = |p: &Project| p.doc().get(&meta, "preset:later").unwrap().and_then(|(v, _)| v.to_str().map(str::to_string));
    let (want, was) = (listed(&p), raw(&p));
    assert_eq!(want.len(), 2);

    let mut settings = p.meta();
    settings.title = "Brine".into();
    settings.calendar_json = Some("{}".into());
    p.change(|p| p.set_meta(&settings)).unwrap();
    let before = legacy_view(&p);
    let mut after = before.clone();
    after.title = "Salt again".into();
    after.chapters.push(("c3".into(), "Three".into()));
    apply_legacy_edit(&mut p, &before, &after).unwrap();
    check_legacy(&p).unwrap();
    native::apply(&mut p, |p| binder::set_levels(p, "b", &["Part".into(), "Chapter".into()])).unwrap();
    native::apply(&mut p, |p| binder::delete(p, "c1")).unwrap();
    native::apply(&mut p, |p| binder::restore(p, "c1").map(|_| ())).unwrap();
    assert_eq!((listed(&p), raw(&p)), (want, was));
}

/// `check_push`'s verdict on one raw write to the project's settings.
fn raw(key: &str, value: impl Into<ScalarValue>) -> Result<(), Vec<PushRefusal>> {
    let mut server = book();
    let mut device = copy(&mut server);
    let meta = get_obj(device.doc(), &ROOT, "meta").unwrap();
    device.doc_mut().put(&meta, key, value).unwrap();
    push(&mut server, &mut device)
}

#[test]
fn a_push_of_the_wrong_shape_is_refused() {
    raw("preset:a", r#"{"name":"A","order":0}"#).unwrap();
    for (key, value) in [
        ("preset:a", ScalarValue::from("no")),
        ("preset:a", ScalarValue::from(7u64)),
        ("preset:a", ScalarValue::from(r#"{"name":"A","order":0,"font":"a;b"}"#)),
        ("preset:a", ScalarValue::from(r#"{"name":"A","order":0,"color":"red"}"#)),
        ("preset:A b", ScalarValue::from(r#"{"name":"A","order":0}"#)),
        ("preset:", ScalarValue::from(r#"{"name":"A","order":0}"#)),
    ] {
        let refused = raw(key, value.clone()).unwrap_err();
        assert!(matches!(refused.as_slice(), [PushRefusal::Preset { id, .. }] if id == &key[7..]), "{key} {value}: {refused:?}");
    }
}

#[test]
fn a_bad_one_already_stored_holds_nothing_up() {
    let mut server = book();
    let meta = get_obj(server.doc(), &ROOT, "meta").unwrap();
    server.doc_mut().put(&meta, "preset:bad", "no").unwrap();
    let mut device = copy(&mut server);
    put(&mut device, &preset("letter", "Caveat", 1));
    push(&mut server, &mut device).unwrap();
    assert_eq!(listed(&server), all(&[("letter", "Caveat")]));
}

#[test]
fn there_is_an_end_to_them() {
    let mut server = book();
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    for n in 0..MOST as u64 {
        put(&mut a, &preset(&format!("a{n}"), "Lora", n));
        put(&mut b, &preset(&format!("b{n}"), "Lora", n));
    }
    assert!(a.change(|p| set(p, &preset("more", "Lora", 0))).is_err());
    put(&mut a, &preset("a0", "Karla", 0));
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    // Both were full: one more, from a device that does not count, is refused.
    let mut c = copy(&mut server);
    let meta = get_obj(c.doc(), &ROOT, "meta").unwrap();
    c.doc_mut().put(&meta, "preset:more", preset("more", "Lora", 0).write()).unwrap();
    let mut stored = copy(&mut server);
    assert!(matches!(push(&mut stored, &mut c).unwrap_err().as_slice(), [PushRefusal::Preset { .. }]));
    // An edit of one there is taken.
    let mut d = copy(&mut server);
    put(&mut d, &preset("b1", "Arvo", 1));
    push(&mut server, &mut d).unwrap();
}
