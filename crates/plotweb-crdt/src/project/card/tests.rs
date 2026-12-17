//! `card::set` on every kind of node, its refusals, what older writes leave alone, and
//! that every write passes `check_push` as a device's push would.

use super::*;
use crate::BookStructure;
use crate::project::binder::{self, NewNode};
use crate::project::native::apply;
use crate::project::{PushRefusal, check_legacy, check_push, get_obj, legacy_view, project_from_book};
use automerge::{ObjId, ROOT, ReadDoc as _, transaction::Transactable as _};
use plotweb_common::tree::{NOTES_ROOT, Tree};
use plotweb_common::{TimePoint, TimeRelation};

/// A migrated book "b" (chapters c1 c2 c3, notes ines, flats, tamsin), reshaped by the
/// binder: c1 holds a scene s1 and a chapter-local note l1; c3 is cut to the notes; c2 is
/// in the trash; "gone" is a note in the trash.
fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into()), ("c3".into(), "Three".into())];
    for (id, title) in [("ines", "Ines Varga"), ("flats", "The Salt Flats"), ("tamsin", "Tamsin Holt"), ("gone", "Gone")] {
        b.add_note(id, title, None, None);
    }
    let mut p = project_from_book("b", &b).unwrap().project;
    on_device(&mut p, |p| binder::create(p, "s1", "Dawn", "c1", 0, NewNode::Section)).unwrap();
    on_device(&mut p, |p| binder::create(p, "l1", "Local", "c1", 1, NewNode::Note)).unwrap();
    on_device(&mut p, |p| binder::cut_to_notes(p, "c3")).unwrap();
    on_device(&mut p, |p| binder::delete(p, "c2")).unwrap();
    on_device(&mut p, |p| binder::delete(p, "gone")).unwrap();
    p
}

/// Run `op` as one native change on a device's copy and check the push the server would
/// see.
fn on_device<T>(p: &mut Project, op: impl FnOnce(&mut Project) -> Result<T, NativeError>) -> Result<T, NativeError> {
    let before = p.doc().clone();
    let out = apply(p, op);
    check_push(&before, p.doc(), |_| false).unwrap_or_else(|r| panic!("push refused: {r:?}"));
    out
}

fn set_card(p: &mut Project, id: &str, patch: CardPatch) -> Result<(), NativeError> {
    on_device(p, |p| set(p, id, patch))
}

fn card(p: &Project, id: &str) -> plotweb_common::tree::Card {
    p.tree().record(id).unwrap().card.clone()
}

fn refused(why: &str) -> Result<(), NativeError> {
    Err(NativeError::Refused(why.to_string()))
}

fn full() -> CardPatch {
    CardPatch {
        pov: Some(Some("ines".into())),
        setting: Some(Some("flats".into())),
        cast_add: vec!["tamsin".into()],
        status: Some(Some("revised".into())),
        synopsis: Some(Some("Ines recounts the marker stones and finds two missing.".into())),
        span: Some(Some(TimeSpan::at(TimePoint::base_unit(14)))),
        ..CardPatch::default()
    }
}

fn node_obj(p: &Project, id: &str) -> ObjId {
    let nodes = get_obj(p.doc(), &ROOT, "nodes").unwrap();
    get_obj(p.doc(), &nodes, id).unwrap()
}

/// Every card key of `id`, with every value's op id (what a rewrite would change).
fn card_keys(p: &Project, id: &str) -> Vec<(String, Vec<automerge::ObjId>)> {
    let obj = node_obj(p, id);
    p.doc()
        .keys(&obj)
        .filter(|k| k.starts_with("cast:") || ["pov", "setting", "status", "synopsis"].contains(&k.as_str()))
        .map(|k| {
            let ops = p.doc().get_all(&obj, k.as_str()).unwrap().into_iter().map(|(_, op)| op).collect();
            (k, ops)
        })
        .collect()
}

#[test]
fn every_node_with_a_role_has_a_card_and_nothing_else_does() {
    let mut p = book();
    // A chapter (here a container holding a scene), a nested scene, a cut scene.
    for id in ["c1", "s1", "c3"] {
        set_card(&mut p, id, full()).unwrap();
        let c = card(&p, id);
        assert_eq!(c.pov.as_ref().map(|n| n.as_str()), Some("ines"), "{id}");
        assert_eq!(c.setting.as_ref().map(|n| n.as_str()), Some("flats"));
        assert_eq!(c.cast.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["tamsin"]);
        assert_eq!(c.status.as_deref(), Some("revised"));
        assert!(c.synopsis.as_deref().unwrap().starts_with("Ines recounts"));
        assert!(p.tree().record(id).unwrap().facets.span.is_some(), "the When is the span");
    }
    // A role-less note (chapter-local or in the notes), a manuscript root, a trashed
    // scene and an unknown id have none.
    for id in ["l1", "ines", "b", "c2", "nope"] {
        assert_eq!(set_card(&mut p, id, full()), refused(NO_CARD), "{id}");
    }
    // A card survives a reload, read back exactly.
    let reloaded = Project::load(&p.save()).unwrap();
    assert_eq!(reloaded.tree(), p.tree());
}

#[test]
fn a_card_names_only_notes() {
    let mut p = book();
    let pov = |id: &str| CardPatch { pov: Some(Some(id.into())), ..CardPatch::default() };
    // Not a note: an included scene or chapter, the scene itself, a manuscript root, a
    // trashed note, an unknown id, a virtual root.
    for target in ["c1", "s1", "b", "gone", "nope", NOTES_ROOT] {
        assert_eq!(set_card(&mut p, "s1", pov(target)), refused(NOT_A_NOTE), "{target}");
    }
    let cast = |id: &str| CardPatch { cast_add: vec![id.into()], ..CardPatch::default() };
    assert_eq!(set_card(&mut p, "s1", cast("c1")), refused(NOT_A_NOTE));
    let setting = CardPatch { setting: Some(Some("s1".into())), ..CardPatch::default() };
    assert_eq!(set_card(&mut p, "s1", setting), refused(NOT_A_NOTE));
    // Not a scene either, though the tools reach it as a note: a cut one (c3) or an
    // excluded one (x1) has a card of its own.
    on_device(&mut p, |p| binder::create(p, "x1", "Alternate", "c1", 2, NewNode::Section)).unwrap();
    on_device(&mut p, |p| binder::set_excluded(p, "x1", true)).unwrap();
    for target in ["c3", "x1"] {
        assert_eq!(set_card(&mut p, "s1", pov(target)), refused(NOT_A_NOTE), "{target}");
        assert_eq!(set_card(&mut p, "s1", cast(target)), refused(NOT_A_NOTE), "{target}");
    }
    // A note wherever it is filed: in the notes, chapter-local (excluded).
    for target in ["ines", "l1"] {
        set_card(&mut p, "s1", pov(target)).unwrap();
    }
    assert!(card(&p, "s1").pov.is_some_and(|n| n.as_str() == "l1"));
}

#[test]
fn values_out_of_shape_are_refused_and_nothing_is_written() {
    let mut p = book();
    set_card(&mut p, "s1", full()).unwrap();
    let before = card(&p, "s1");
    let long: String = "é".repeat(MAX_SYNOPSIS_CHARS + 1);
    let cases = [
        (CardPatch { synopsis: Some(Some(long)), ..full() }, SYNOPSIS_TOO_LONG),
        (CardPatch { status: Some(Some("final".into())), ..full() }, UNKNOWN_STATUS),
        (CardPatch { status: Some(Some("x".repeat(33))), ..full() }, UNKNOWN_STATUS),
        (
            CardPatch {
                relative: Some(Some(RelativeTime { relation: TimeRelation::After, note_id: "s1".into() })),
                ..full()
            },
            BAD_RELATIVE,
        ),
        (
            CardPatch {
                relative: Some(Some(RelativeTime { relation: TimeRelation::After, note_id: "nope".into() })),
                ..full()
            },
            BAD_RELATIVE,
        ),
    ];
    for (patch, why) in cases {
        assert_eq!(set_card(&mut p, "s1", patch), refused(why));
    }
    assert_eq!(card(&p, "s1"), before, "a refused write writes nothing");
    // 2,000 characters exactly is fine, and so is a scene placed after another scene.
    let patch = CardPatch {
        synopsis: Some(Some("é".repeat(MAX_SYNOPSIS_CHARS))),
        relative: Some(Some(RelativeTime { relation: TimeRelation::After, note_id: "c1".into() })),
        ..CardPatch::default()
    };
    set_card(&mut p, "s1", patch).unwrap();
}

#[test]
fn clearing_and_removing_never_check_what_was_named() {
    let mut p = book();
    let patch = CardPatch { pov: Some(Some("tamsin".into())), cast_add: vec!["tamsin".into(), "ines".into()], ..CardPatch::default() };
    set_card(&mut p, "s1", patch).unwrap();
    on_device(&mut p, |p| binder::delete(p, "tamsin")).unwrap();
    // A trashed note stays named until the author takes it off.
    assert!(card(&p, "s1").cast.contains_key("tamsin"));
    let clear = CardPatch { pov: Some(None), cast_remove: vec!["tamsin".into(), "never".into()], ..CardPatch::default() };
    set_card(&mut p, "s1", clear).unwrap();
    let c = card(&p, "s1");
    assert!(c.pov.is_none());
    assert_eq!(c.cast.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["ines"]);
    // An empty synopsis clears it; clearing everything leaves no card key behind.
    set_card(&mut p, "s1", CardPatch { synopsis: Some(Some("x".into())), ..CardPatch::default() }).unwrap();
    set_card(&mut p, "s1", CardPatch { synopsis: Some(Some(String::new())), cast_remove: vec!["ines".into()], ..CardPatch::default() }).unwrap();
    assert!(card(&p, "s1").is_empty());
    assert!(card_keys(&p, "s1").is_empty());
}

#[test]
fn cast_keeps_the_order_it_was_added_in() {
    let mut p = book();
    let add = |ids: &[&str]| CardPatch { cast_add: ids.iter().map(|s| s.to_string()).collect(), ..CardPatch::default() };
    set_card(&mut p, "s1", add(&["tamsin"])).unwrap();
    set_card(&mut p, "s1", add(&["ines", "flats"])).unwrap();
    // Added again: keeps its place.
    set_card(&mut p, "s1", add(&["tamsin"])).unwrap();
    let order = |p: &Project| -> Vec<String> {
        let t = p.tree();
        t.record("s1").unwrap().card.cast_in_order(&t).into_iter().map(|n| n.0).collect()
    };
    assert_eq!(order(&p), ["tamsin", "ines", "flats"]);
    // Every order is a stamp counter no higher than MAX_COUNTER, and newer than the last.
    let c = card(&p, "s1");
    assert!(c.cast["tamsin"] < c.cast["ines"] && c.cast["ines"] < c.cast["flats"]);
    assert!(c.cast.values().all(|o| *o <= plotweb_common::tree::MAX_COUNTER));
}

#[test]
fn a_status_must_be_in_the_projects_list() {
    let mut p = book();
    let status = |k: &str| CardPatch { status: Some(Some(k.into())), ..CardPatch::default() };
    for key in ["idea", "draft", "revised"] {
        set_card(&mut p, "s1", status(key)).unwrap();
    }
    // A project that stores its own list (P8d edits it): its keys, not the starting ones.
    let meta = get_obj(p.doc(), &ROOT, "meta").unwrap();
    p.doc_mut()
        .put(&meta, "statuses", r#"[{"key":"outline","label":"Outline"},{"key":"final","label":"Final"}]"#)
        .unwrap();
    assert_eq!(p.statuses().iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["outline", "final"]);
    set_card(&mut p, "s1", status("final")).unwrap();
    assert_eq!(set_card(&mut p, "s1", status("draft")), refused(UNKNOWN_STATUS));
    // A scene keeps a key the list no longer has, and it can be cleared.
    assert_eq!(card(&p, "s1").status.as_deref(), Some("final"));
    set_card(&mut p, "s1", CardPatch { status: Some(None), ..CardPatch::default() }).unwrap();
}

#[test]
fn writes_that_know_nothing_of_cards_leave_every_card_key_alone() {
    let mut p = book();
    set_card(&mut p, "c1", full()).unwrap();
    set_card(&mut p, "c3", full()).unwrap();
    let keys = |p: &Project| (card_keys(p, "c1"), card_keys(p, "c3"));
    let before = keys(&p);
    assert_eq!(before.0.len(), 5, "pov, setting, status, synopsis, one cast key");
    // The P7 ops: rename, role, numbering, exclude and include, move, delete and restore,
    // notes' facets (a cut scene is a note to `update_note`), collapse, relink.
    on_device(&mut p, |p| binder::rename(p, "c1", "Uno")).unwrap();
    on_device(&mut p, |p| binder::set_numbered(p, "c1", false)).unwrap();
    on_device(&mut p, |p| binder::set_excluded(p, "c1", true)).unwrap();
    on_device(&mut p, |p| binder::set_excluded(p, "c1", false)).unwrap();
    on_device(&mut p, |p| binder::set_role(p, "c1", Some("Part"))).unwrap();
    let root = p.tree().manuscripts()[0].0.clone();
    on_device(&mut p, |p| binder::move_node(p, "c3", &root, 0)).unwrap();
    on_device(&mut p, |p| binder::cut_to_notes(p, "c3")).unwrap();
    on_device(&mut p, |p| binder::delete(p, "c1")).unwrap();
    on_device(&mut p, |p| binder::restore(p, "c1")).unwrap();
    let note = crate::project::native::NoteEdit { title: Some("Cut".into()), color: Some("teal".into()), ..Default::default() };
    on_device(&mut p, |p| crate::project::native::update_note(p, "c3", note)).unwrap();
    on_device(&mut p, |p| crate::project::native::set_collapsed(p, "c3", true)).unwrap();
    assert_eq!(keys(&p), before, "no card key was written by a write that does not edit the card");
    // Reading them back after a reload gives the same cards.
    let reloaded = Project::load(&p.save()).unwrap();
    assert_eq!(reloaded.tree().record("c1").unwrap().card, card(&p, "c1"));
}

#[test]
fn a_legacy_edit_on_a_flat_book_keeps_its_cards_and_a_card_never_makes_a_book_non_flat() {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    b.add_note("ines", "Ines", None, None);
    let mut p = project_from_book("b", &b).unwrap().project;
    let view = legacy_view(&p);
    let patch = CardPatch {
        pov: Some(Some("ines".into())),
        cast_add: vec!["ines".into()],
        status: Some(Some("draft".into())),
        synopsis: Some(Some("A line.".into())),
        span: Some(Some(TimeSpan::at(TimePoint::base_unit(3)))),
        ..CardPatch::default()
    };
    set_card(&mut p, "c1", patch).unwrap();
    set_card(&mut p, "c2", CardPatch { pov: Some(Some("ines".into())), ..CardPatch::default() }).unwrap();
    check_legacy(&p).expect("still flat");
    assert_eq!(legacy_view(&p), view, "today's book reads exactly as before");
    // A P3-P6 device's legacy edit (a rename, a reorder) keeps the cards.
    let keys = card_keys(&p, "c1");
    let before = legacy_view(&p);
    let mut after = before.clone();
    after.chapters.reverse();
    after.chapters[0].1 = "Deux".into();
    crate::project::apply_legacy_edit(&mut p, &before, &after).unwrap();
    assert_eq!(card_keys(&p, "c1"), keys);
    assert_eq!(card(&p, "c2").pov.map(|n| n.0), Some("ines".to_string()));
}

#[test]
fn a_synopsis_written_on_two_devices_shows_both_until_one_is_kept() {
    let mut p = book();
    set_card(&mut p, "s1", CardPatch { synopsis: Some(Some("First.".into())), ..CardPatch::default() }).unwrap();
    let mut a = Project::load(&p.save()).unwrap();
    let mut b = Project::load(&p.save()).unwrap();
    set_card(&mut a, "s1", CardPatch { synopsis: Some(Some("From A.".into())), ..CardPatch::default() }).unwrap();
    set_card(&mut b, "s1", CardPatch { synopsis: Some(Some("From B.".into())), ..CardPatch::default() }).unwrap();
    a.merge(&mut b).unwrap();
    b.merge(&mut a).unwrap();
    let (ca, cb) = (card(&a, "s1"), card(&b, "s1"));
    assert_eq!(ca, cb, "every replica reads the same card");
    let mut both = vec![ca.synopsis.clone().unwrap()];
    both.extend(ca.synopsis_also.clone());
    both.sort();
    assert_eq!(both, ["From A.", "From B."], "the loser is not hidden");
    // Keeping the winner (writing its own text) settles it.
    let winner = ca.synopsis.clone().unwrap();
    set_card(&mut a, "s1", CardPatch { synopsis: Some(Some(winner.clone())), ..CardPatch::default() }).unwrap();
    let c = card(&a, "s1");
    assert_eq!((c.synopsis.as_deref(), c.synopsis_also.len()), (Some(winner.as_str()), 0));
    // A write of another field does not settle it.
    let mut c2 = Project::load(&b.save()).unwrap();
    set_card(&mut c2, "s1", CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() }).unwrap();
    assert_eq!(card(&c2, "s1").synopsis_also.len(), 1);
}

#[test]
fn cast_members_added_and_removed_on_two_devices_all_land_and_a_re_add_wins() {
    let mut p = book();
    let add = |ids: &[&str]| CardPatch { cast_add: ids.iter().map(|s| s.to_string()).collect(), ..CardPatch::default() };
    let remove = |ids: &[&str]| CardPatch { cast_remove: ids.iter().map(|s| s.to_string()).collect(), ..CardPatch::default() };
    set_card(&mut p, "s1", add(&["tamsin"])).unwrap();
    let mut a = Project::load(&p.save()).unwrap();
    let mut b = Project::load(&p.save()).unwrap();
    // A adds Ines and removes Tamsin; B adds The Flats, and takes Tamsin off and back on.
    set_card(&mut a, "s1", add(&["ines"])).unwrap();
    set_card(&mut a, "s1", remove(&["tamsin"])).unwrap();
    set_card(&mut b, "s1", add(&["flats"])).unwrap();
    set_card(&mut b, "s1", remove(&["tamsin"])).unwrap();
    set_card(&mut b, "s1", add(&["tamsin"])).unwrap();
    let mut server = Project::load(&p.save()).unwrap();
    for device in [&mut a, &mut b] {
        let stored = server.doc().clone();
        server.merge(device).unwrap();
        check_push(&stored, server.doc(), |_| false).unwrap();
    }
    a.merge(&mut server).unwrap();
    b.merge(&mut server).unwrap();
    for replica in [&a, &b, &server] {
        let c = card(replica, "s1");
        assert_eq!(c.cast.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["flats", "ines", "tamsin"]);
    }
    assert_eq!(card(&a, "s1"), card(&b, "s1"));
}

// ── check_push ───────────────────────────────────────────────────────────────

/// A device's raw write onto `book()`'s stored copy, as the server checks it.
fn pushed(edit: impl FnOnce(&mut Project, &ObjId)) -> Result<(), Vec<PushRefusal>> {
    let mut stored = book();
    let before = stored.doc().clone();
    let mut device = Project::load(&stored.save()).unwrap();
    let obj = node_obj(&device, "s1");
    edit(&mut device, &obj);
    check_push(&before, device.doc(), |_| false)
}

fn target(field: &str, to: &str) -> PushRefusal {
    PushRefusal::CardTarget { node: "s1".into(), field: field.into(), target: to.into() }
}

fn value(field: &str) -> PushRefusal {
    PushRefusal::CardValue { node: "s1".into(), field: field.into() }
}

#[test]
fn a_push_naming_no_node_or_out_of_shape_is_refused() {
    let put = |key: &'static str, v: automerge::ScalarValue| {
        move |p: &mut Project, obj: &ObjId| {
            p.doc_mut().put(obj, key, v).unwrap();
        }
    };
    use automerge::ScalarValue as V;
    assert_eq!(pushed(put("pov", V::Str("nobody".into()))), Err(vec![target("pov", "nobody")]));
    assert_eq!(pushed(put("setting", V::Str("~notes".into()))), Err(vec![target("setting", "~notes")]));
    assert_eq!(pushed(put("pov", V::Int(3))), Err(vec![value("pov")]));
    assert_eq!(pushed(put("cast:nobody", V::Uint(3))), Err(vec![target("cast:nobody", "nobody")]));
    assert_eq!(pushed(put("cast:~trash", V::Uint(3))), Err(vec![target("cast:~trash", "~trash")]));
    assert_eq!(pushed(put("cast:ines", V::Str("3".into()))), Err(vec![value("cast:ines")]));
    assert_eq!(pushed(put("cast:ines", V::Int(-1))), Err(vec![value("cast:ines")]));
    assert_eq!(pushed(put("cast:ines", V::F64(1.5))), Err(vec![value("cast:ines")]));
    let long = "x".repeat(MAX_SYNOPSIS_CHARS + 1);
    assert_eq!(pushed(put("synopsis", V::Str(long.into()))), Err(vec![value("synopsis")]));
    assert_eq!(pushed(put("synopsis", V::Boolean(true))), Err(vec![value("synopsis")]));
    assert_eq!(pushed(put("status", V::Str("x".repeat(33).into()))), Err(vec![value("status")]));
    // A brand-new node carrying a bad card is checked the same way.
    let r = pushed(|p, _| {
        let mut r = plotweb_common::tree::NodeRecord::new("s9", plotweb_common::tree::Kind::Node);
        r.body = Some("node:s9".into());
        r.card.pov = Some("nobody".into());
        p.create_at(r, &NodeId::from("c1"), 0).unwrap();
    });
    assert_eq!(
        r,
        Err(vec![PushRefusal::CardTarget { node: "s9".into(), field: "pov".into(), target: "nobody".into() }])
    );
}

#[test]
fn a_push_naming_a_scene_it_knew_is_refused_but_not_one_made_a_scene_concurrently() {
    use automerge::ScalarValue as V;
    // c3 is a cut scene: it has a card of its own, and the device knew it.
    let put = |key: &'static str, v: V| move |p: &mut Project, obj: &ObjId| {
        p.doc_mut().put(obj, key, v).unwrap();
    };
    assert_eq!(pushed(put("pov", V::Str("c3".into()))), Err(vec![target("pov", "c3")]));
    assert_eq!(pushed(put("setting", V::Str("c1".into()))), Err(vec![target("setting", "c1")]));
    assert_eq!(pushed(put("cast:c3", V::Uint(2))), Err(vec![target("cast:c3", "c3")]));

    // One device names Ines while another files her into a chapter (she takes a role
    // there, so she has a card): the namer never saw it, and is not refused.
    let mut server = book();
    let mut namer = Project::load(&server.save()).unwrap();
    let mut filer = Project::load(&server.save()).unwrap();
    on_device(&mut filer, |p| binder::move_node(p, "ines", "c1", 0)).unwrap();
    assert!(plotweb_common::tree::cards::has_card(&filer.tree(), "ines"));
    set_card(&mut namer, "s1", CardPatch { pov: Some(Some("ines".into())), ..CardPatch::default() }).unwrap();
    let before = server.doc().clone();
    server.doc_mut().merge(filer.doc_mut()).unwrap();
    check_push(&before, server.doc(), |_| false).unwrap();
    let before = server.doc().clone();
    server.doc_mut().merge(namer.doc_mut()).unwrap();
    check_push(&before, server.doc(), |_| false).expect("a concurrent role is not the namer's fault");
    // Once it has seen her role, naming her is refused.
    let mut synced = Project::load(&server.save()).unwrap();
    let obj = node_obj(&synced, "s1");
    synced.doc_mut().put(&obj, "cast:ines", 9u64).unwrap();
    synced.doc_mut().commit();
    let before = server.doc().clone();
    let mut after = server.doc().clone();
    after.merge(synced.doc_mut()).unwrap();
    assert_eq!(check_push(&before, &after, |_| false), Err(vec![target("cast:ines", "ines")]));
}

#[test]
fn a_good_card_push_is_accepted_even_on_a_node_without_a_role() {
    use automerge::ScalarValue as V;
    // Everything `card::set` writes, on a scene.
    pushed(|p, _| set(p, "s1", full()).unwrap()).unwrap();
    // A card on a role-less note (a role can change concurrently): not refused.
    pushed(|p, _| {
        let obj = node_obj(p, "ines");
        p.doc_mut().put(&obj, "pov", "tamsin").unwrap();
        p.doc_mut().put(&obj, "cast:flats", 7u64).unwrap();
    })
    .unwrap();
    // A trashed note may be named (keys are never deleted); a removal is fine; a status
    // the list lacks is the list's business, not the push check's.
    pushed(|p, obj| {
        p.doc_mut().put(obj, "pov", "gone").unwrap();
        p.doc_mut().put(obj, "cast:gone", V::Int(4)).unwrap();
        p.doc_mut().put(obj, "status", "someday").unwrap();
    })
    .unwrap();
    pushed(|p, obj| {
        p.doc_mut().put(obj, "cast:ines", 1u64).unwrap();
        p.doc_mut().delete(obj, "cast:ines").unwrap();
    })
    .unwrap();
}

#[test]
fn a_bad_value_already_stored_is_not_held_against_a_later_push() {
    // A document damaged before the check existed: a later push that leaves the key
    // alone is accepted.
    let mut stored = book();
    let obj = node_obj(&stored, "s1");
    stored.doc_mut().put(&obj, "pov", "nobody").unwrap();
    stored.doc_mut().put(&obj, "cast:ines", "x").unwrap();
    let before = stored.doc().clone();
    let mut device = Project::load(&stored.save()).unwrap();
    // The unreadable cast order reads as last, and the bad pov as a node that is not
    // there: the card still reads, and a write of another field rewrites neither.
    assert_eq!(card(&device, "s1").cast.get("ines"), Some(&u64::MAX));
    set(&mut device, "s1", CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() }).unwrap();
    check_push(&before, device.doc(), |_| false).unwrap();
}

#[test]
fn trees_read_cards_on_every_replica_alike() {
    // The card is part of the record the tree holds, so `Tree` equality (what the
    // property tests compare) covers it.
    let mut p = book();
    set_card(&mut p, "s1", full()).unwrap();
    let t: Tree = Project::load(&p.save()).unwrap().tree();
    assert_eq!(t.record("s1").unwrap().card, card(&p, "s1"));
}

// ── The status list (P8d) ────────────────────────────────────────────────────

fn st(key: &str, label: &str) -> cards::Status {
    cards::Status { key: key.into(), label: label.into() }
}

fn status_keys(p: &Project) -> Vec<String> {
    p.statuses().into_iter().map(|s| s.key).collect()
}

fn set_list(p: &mut Project, list: &[cards::Status]) -> Result<(), NativeError> {
    on_device(p, |p| set_statuses(p, list))
}

#[test]
fn the_status_list_is_written_whole_and_a_renamed_status_shows_on_every_scene() {
    let mut p = book();
    let status = |k: &str| CardPatch { status: Some(Some(k.into())), ..CardPatch::default() };
    set_card(&mut p, "s1", status("draft")).unwrap();
    set_card(&mut p, "c1", status("draft")).unwrap();
    let list = vec![st("idea", "Idea"), st("draft", "First draft"), st("revised", "revised"), st("final", "Final")];
    set_list(&mut p, &list).unwrap();
    assert_eq!(p.statuses(), list);
    // The scenes hold the key; the label is the list's, so both read the new one.
    let view = crate::project::ManuscriptView::of_project(&p);
    for id in ["s1", "c1"] {
        let key = card(&p, id).status.unwrap();
        assert_eq!(view.statuses.iter().find(|s| s.key == key).unwrap().label, "First draft");
    }
    // A removed status leaves its key on the scenes, which the list no longer labels.
    set_list(&mut p, &[st("idea", "Idea"), st("final", "Final")]).unwrap();
    assert_eq!(card(&p, "s1").status.as_deref(), Some("draft"));
    assert!(p.statuses().iter().all(|s| s.key != "draft"));
    // And it can be set only to what the list has now.
    assert_eq!(set_card(&mut p, "s1", status("draft")), refused(UNKNOWN_STATUS));
    set_card(&mut p, "s1", status("final")).unwrap();
}

#[test]
fn a_bad_status_list_is_refused_and_nothing_is_written() {
    let mut p = book();
    let heads = p.doc_mut().get_heads();
    for bad in [
        vec![st("", "Empty")],
        vec![st(&"k".repeat(33), "Too long")],
        vec![st("draft", "a"), st("draft", "b")],
    ] {
        assert!(matches!(set_list(&mut p, &bad), Err(NativeError::Refused(_))), "{bad:?}");
    }
    assert_eq!(p.doc_mut().get_heads(), heads, "a refused list writes nothing");
    // Labels are free; a 32-byte key is in.
    set_list(&mut p, &[st(&"k".repeat(32), ""), st("x", "\u{1f4dd} anything at all")]).unwrap();
}

#[test]
fn writing_the_list_it_already_reads_as_writes_nothing() {
    let mut p = book();
    let heads = p.doc_mut().get_heads();
    set_list(&mut p, &cards::starting_statuses()).unwrap();
    assert_eq!(p.doc_mut().get_heads(), heads, "no list stored and the starting one asked: nothing");
    let list = vec![st("a", "A")];
    set_list(&mut p, &list).unwrap();
    let heads = p.doc_mut().get_heads();
    set_list(&mut p, &list).unwrap();
    assert_eq!(p.doc_mut().get_heads(), heads);
}

/// Two devices edit the list offline: one adds a status, the other renames one and adds
/// another. Every replica reads all three edits' entries, and the next write settles it.
#[test]
fn concurrent_edits_of_the_list_lose_no_entry() {
    let mut p = book();
    let mut a = Project::load(&p.save()).unwrap();
    let mut b = Project::load(&p.save()).unwrap();
    set_list(&mut a, &[st("idea", "idea"), st("draft", "draft"), st("beta", "With betas"), st("revised", "revised")]).unwrap();
    set_list(&mut b, &[st("idea", "Sketch"), st("draft", "draft"), st("revised", "revised"), st("final", "Final")]).unwrap();
    let mut server = Project::load(&p.save()).unwrap();
    for device in [&mut a, &mut b] {
        let stored = server.doc().clone();
        server.merge(device).unwrap();
        check_push(&stored, server.doc(), |_| false).expect("a good list is accepted");
    }
    a.merge(&mut server).unwrap();
    b.merge(&mut server).unwrap();
    p.merge(&mut server).unwrap();
    for replica in [&a, &b, &server, &p] {
        let keys = status_keys(replica);
        for want in ["idea", "draft", "beta", "revised", "final"] {
            assert!(keys.iter().any(|k| k == want), "{want} lost: {keys:?}");
        }
    }
    assert_eq!(a.statuses(), b.statuses());
    assert_eq!(a.statuses(), server.statuses());
    // Writing what the author now sees settles it to one value.
    let seen = a.statuses();
    set_list(&mut a, &seen).unwrap();
    let meta = get_obj(a.doc(), &ROOT, "meta").unwrap();
    assert_eq!(a.doc().get_all(&meta, "statuses").unwrap().len(), 1);
    assert_eq!(a.statuses(), seen);
}

#[test]
fn a_push_of_a_bad_status_list_is_refused_and_a_good_one_is_not() {
    let push = |json: &str| {
        let mut stored = book();
        let before = stored.doc().clone();
        let mut device = Project::load(&stored.save()).unwrap();
        let meta = get_obj(device.doc(), &ROOT, "meta").unwrap();
        device.doc_mut().put(&meta, "statuses", json).unwrap();
        check_push(&before, device.doc(), |_| false)
    };
    let refused_list = |r: Result<(), Vec<PushRefusal>>| matches!(r, Err(v) if matches!(v.as_slice(), [PushRefusal::StatusList(_)]));
    assert!(push(r#"[{"key":"outline","label":"Outline"},{"key":"final","label":""}]"#).is_ok());
    assert!(refused_list(push("not json")));
    assert!(refused_list(push(r#"[{"key":"","label":"x"}]"#)));
    assert!(refused_list(push(&format!(r#"[{{"key":"{}","label":"x"}}]"#, "k".repeat(33)))));
    assert!(refused_list(push(r#"[{"key":"a","label":"x"},{"key":"a","label":"y"}]"#)));
    // A bad list already stored is not held against a later push that leaves it alone.
    let mut stored = book();
    let meta = get_obj(stored.doc(), &ROOT, "meta").unwrap();
    stored.doc_mut().put(&meta, "statuses", "not json").unwrap();
    let before = stored.doc().clone();
    let mut device = Project::load(&stored.save()).unwrap();
    set(&mut device, "s1", CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() }).unwrap();
    check_push(&before, device.doc(), |_| false).unwrap();
}

/// Two devices rename the same status at once: every replica shows the label of the
/// value Automerge picks as the register's winner (never the one it beat), whichever
/// device wrote it.
#[test]
fn a_concurrent_rename_shows_the_winners_label() {
    let mut p = book();
    let mut a = Project::load(&p.save()).unwrap();
    let mut b = Project::load(&p.save()).unwrap();
    set_list(&mut a, &[st("idea", "idea"), st("draft", "Rough"), st("revised", "revised")]).unwrap();
    set_list(&mut b, &[st("idea", "idea"), st("draft", "First pass"), st("revised", "revised")]).unwrap();
    a.merge(&mut b).unwrap();
    b.merge(&mut a).unwrap();
    let meta = get_obj(a.doc(), &ROOT, "meta").unwrap();
    let all = a.doc().get_all(&meta, "statuses").unwrap();
    assert_eq!(all.len(), 2, "both values are kept until the next write");
    let (winner, _) = a.doc().get(&meta, "statuses").unwrap().unwrap();
    let winner = winner.to_str().unwrap().to_string();
    // The case that matters: the stored order does not put the winner first.
    assert_ne!(all[0].0.to_str().unwrap(), winner, "the winner is not get_all's first value here");
    let want = plotweb_common::tree::cards::statuses_from_values(&[winner.as_str()]);
    let label = |p: &Project| p.statuses().into_iter().find(|s| s.key == "draft").unwrap().label;
    assert_eq!(label(&a), want.iter().find(|s| s.key == "draft").unwrap().label);
    assert_eq!(label(&a), label(&b), "every replica reads the same label");
}
