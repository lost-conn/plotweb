//! Duplicate as draft (P9e): what a copy holds, what it leaves, the source untouched,
//! and the `check_push` rule for `source`.

use super::*;
use crate::BookStructure;
use crate::project::native::apply;
use crate::project::{binder, check_push, project_from_book};
use automerge::{ROOT, ReadDoc as _, transaction::Transactable as _};
use plotweb_common::tree::{NOTES_ROOT, Role};
use plotweb_common::{RelativeTime, TimeRelation};

/// *The Salt Road*: chapters c1 (with a nested scene s1 and a chapter-local note l1),
/// c2, and an excluded c3; the notes *Ines Varga* (n1) and a scene cut to the notes (x1).
fn salt() -> Project {
    let mut b = BookStructure { title: "The Salt Road".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "Harbour".into()), ("c2".into(), "Inland".into()), ("c3".into(), "Cut".into())];
    b.add_note("n1", "Ines", None, None);
    let mut p = project_from_book("b", &b).unwrap().project;
    apply(&mut p, |p| {
        binder::set_levels(p, "b", &["Chapter".into(), "Scene".into()])?;
        binder::create(p, "s1", "Dawn", "c1", 0, binder::NewNode::Section)?;
        binder::create(p, "l1", "Gull notes", "c1", 1, binder::NewNode::Note)?;
        binder::create(p, "x1", "Cut scene", NOTES_ROOT, usize::MAX, binder::NewNode::Note)?;
        binder::set_excluded(p, "c3", true)?;
        binder::set_numbered(p, "c2", false)?;
        p.set_fields(&NodeId::from("s1"), |r| {
            r.card.pov = Some(NodeId::from("n1"));
            r.card.setting = Some(NodeId::from("l1"));
            r.card.cast.insert(NodeId::from("n1"), 3);
            r.card.status = Some("draft".into());
            r.card.synopsis = Some("Ines at the harbour.".into());
            r.facets.relative = Some(RelativeTime { relation: TimeRelation::After, note_id: "n1".into() });
            r.facets.collapsed = true;
        })?;
        Ok(())
    })
    .unwrap();
    p
}

fn fresh_ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("k{n}")
    }
}

#[test]
fn a_plan_copies_the_manuscript_as_it_stands_and_names_new_bodies() {
    let p = salt();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    let src: Vec<&str> = cp.nodes.iter().map(NodeId::as_str).collect();
    assert_eq!(src, ["c1", "s1", "l1", "c2", "c3"], "every live node, not the cut scene, depth first");
    assert_eq!(cp.ids[&NodeId::from("b")], NodeId::from("d"));
    let bodies: Vec<(&str, &str)> = cp.bodies.iter().map(|b| (b.from.as_str(), b.to.as_str())).collect();
    assert_eq!(
        bodies,
        [
            ("chapter:c1", "chapter:k1"),
            ("node:s1", "node:k2"),
            ("node:l1", "node:k3"),
            ("chapter:c2", "chapter:k4"),
            ("chapter:c3", "chapter:k5"),
        ]
    );
    assert_eq!(plan(&p.tree(), "c1", "d", fresh_ids()), Err(PlanRefusal::NotAManuscript));
    assert_eq!(plan(&p.tree(), "nobody", "d", fresh_ids()), Err(PlanRefusal::NotAManuscript));
    let mut trashed = salt();
    apply(&mut trashed, |p| binder::delete(p, "b")).unwrap();
    assert_eq!(plan(&trashed.tree(), "b", "d", fresh_ids()), Err(PlanRefusal::InTheTrash));
}

#[test]
fn a_copy_holds_every_field_in_scope_and_leaves_the_source_alone() {
    let mut p = salt();
    let before = p.save();
    let source_tree = p.tree();
    let cp = plan(&source_tree, "b", "d", fresh_ids()).unwrap();
    let texts: BTreeMap<String, String> =
        [("node:k3".to_string(), "Ask @Ines about the gulls.".to_string())].into_iter().collect();
    apply(&mut p, |p| duplicate(p, &cp, "The Salt Road \u{2014} draft 2", "2026-12-16T09:30:00Z", &texts)).unwrap();
    let t = p.tree();

    assert_eq!(t.manuscripts().iter().map(NodeId::as_str).collect::<Vec<_>>(), ["b", "d"], "at the end");
    let root = t.record("d").unwrap();
    assert_eq!(root.title, "The Salt Road \u{2014} draft 2");
    assert_eq!(
        root.manuscript_source(),
        Some(ManuscriptSource { manuscript: NodeId::from("b"), at: "2026-12-16T09:30:00Z".into() })
    );
    assert_eq!(p.manuscripts()[&NodeId::from("d")], p.manuscripts()[&NodeId::from("b")], "the settings");

    // The same shape, each copy carrying its source's fields under its own id and body.
    let shape = |root: &str| -> Vec<(usize, String)> {
        t.subtree(root).iter().skip(1).map(|n| (t.depth(n.as_str()).unwrap(), t.record(n.as_str()).unwrap().title.clone())).collect()
    };
    assert_eq!(shape("d"), shape("b"));
    for (from, to) in &cp.ids {
        if from.as_str() == "b" {
            continue;
        }
        let (a, c) = (t.record(from.as_str()).unwrap(), t.record(to.as_str()).unwrap());
        assert_eq!(c.copied_from().as_ref(), Some(from));
        assert_eq!((&c.title, &c.role, c.numbered, c.excluded), (&a.title, &a.role, a.numbered, a.excluded), "{from}");
        assert_eq!(c.facets.collapsed, a.facets.collapsed);
        assert_eq!((&c.card.status, &c.card.synopsis), (&a.card.status, &a.card.synopsis));
        assert_ne!(c.body, a.body, "{from}: a new body");
    }
    let (s, k2) = (t.record("s1").unwrap(), t.record("k2").unwrap());
    assert_eq!(k2.role, Some(Role("Scene".into())));
    assert_eq!(k2.card.pov, Some(NodeId::from("n1")), "a project note: the same Ines");
    assert_eq!(k2.card.cast.get(&NodeId::from("n1")), Some(&3));
    assert_eq!(k2.card.setting, Some(NodeId::from("k3")), "a note inside the manuscript: its copy");
    assert_eq!(s.card.setting, Some(NodeId::from("l1")));
    assert_eq!(k2.facets.relative.as_ref().map(|r| r.note_id.as_str()), Some("n1"));
    assert!(t.record("k5").unwrap().excluded && !t.included("k5"));
    assert!(!t.record("k4").unwrap().numbered);
    assert_eq!(t.record("k1").unwrap().body.as_deref(), Some("chapter:k1"));
    assert_eq!(k2.body.as_deref(), Some("node:k2"));
    // A copied note's edges, derived from its copied text.
    let links = t.record("k3").unwrap().facets.links.clone().unwrap();
    assert!(format!("{links:?}").contains("n1"), "{links:?}");
    // The cut scene and the trash stay where they were: shared, not copied.
    assert_eq!(t.nodes().filter(|n| n.record.title == "Cut scene").count(), 1);

    // The source reads exactly as before (its records; the document only grew).
    let old = Project::load(&before).unwrap().tree();
    for id in old.subtree("b") {
        assert_eq!(old.record(id.as_str()), t.record(id.as_str()), "{id}");
        assert_eq!(old.parent(id.as_str()), t.parent(id.as_str()));
    }
}

#[test]
fn references_inside_the_copy_point_at_the_copies_and_the_root_keeps_its_front_matter() {
    let mut p = salt();
    apply(&mut p, |p| {
        // Front matter on the root, and a time relative to a node inside.
        p.set_fields(&NodeId::from("b"), |r| {
            r.body = Some("node:b".into());
            r.facets.relative = Some(RelativeTime { relation: TimeRelation::Before, note_id: "l1".into() });
        })?;
        // A time inside, an event parent inside, and one outside (the project's note).
        p.set_fields(&NodeId::from("c2"), |r| {
            r.facets.relative = Some(RelativeTime { relation: TimeRelation::After, note_id: "l1".into() });
            r.facets.event_parent = Some("c1".into());
        })?;
        p.set_fields(&NodeId::from("c3"), |r| r.facets.event_parent = Some("n1".into()))?;
        Ok(())
    })
    .unwrap();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    assert_eq!(cp.bodies[0].from, "node:b");
    assert_eq!(cp.bodies[0].to, "node:d", "the root's front matter, under the new root's name");
    apply(&mut p, |p| duplicate(p, &cp, "Draft", "2026-12-16T09:30:00Z", &BTreeMap::new())).unwrap();
    let t = p.tree();
    let id = |src: &str| cp.ids[&NodeId::from(src)].as_str().to_string();
    let root = t.record("d").unwrap();
    assert_eq!(root.body.as_deref(), Some("node:d"));
    assert_eq!(root.facets.relative.as_ref().map(|r| r.note_id.clone()), Some(id("l1")), "the root's time too");
    let c2 = t.record(&id("c2")).unwrap();
    assert_eq!(c2.facets.relative.as_ref().map(|r| r.note_id.clone()), Some(id("l1")));
    assert_eq!(c2.facets.event_parent.as_deref(), Some(id("c1").as_str()));
    assert_eq!(t.record(&id("c3")).unwrap().facets.event_parent.as_deref(), Some("n1"), "outside: the same note");
    // The source's own references are untouched.
    assert_eq!(t.record("c2").unwrap().facets.event_parent.as_deref(), Some("c1"));
    assert_eq!(t.record("b").unwrap().facets.relative.as_ref().map(|r| r.note_id.as_str()), Some("l1"));
}

#[test]
fn a_source_changed_since_the_plan_refuses_and_writes_nothing() {
    let mut p = salt();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    apply(&mut p, |p| binder::create(p, "c4", "Late", "b", usize::MAX, binder::NewNode::Section)).unwrap();
    let heads = p.doc_mut().get_heads();
    let r = apply(&mut p, |p| duplicate(p, &cp, "Copy", "2026-12-16T09:30:00Z", &BTreeMap::new()));
    assert_eq!(r, Err(NativeError::Refused(SOURCE_MOVED.into())));
    assert_eq!(p.doc_mut().get_heads(), heads, "rolled back");
    assert!(!p.tree().contains("d"));
}

#[test]
fn a_device_may_not_write_a_source_but_keeps_the_servers() {
    let bytes = salt().save();
    let mut device = Project::load(&bytes).unwrap();
    let mut made = Project::load(&bytes).unwrap();
    let cp = plan(&made.tree(), "b", "d", fresh_ids()).unwrap();
    apply(&mut made, |p| duplicate(p, &cp, "Copy", "2026-12-16T09:30:00Z", &BTreeMap::new())).unwrap();

    // The server's copy merged into a device that then edits on: accepted.
    let stored = made.doc().clone();
    device.merge(&mut made).unwrap();
    apply(&mut device, |p| binder::rename(p, "k1", "Harbour, again")).unwrap();
    check_push(&stored, device.doc(), |_| false).unwrap();

    // Writing, rewriting or removing the source of a node that was there: refused.
    for edit in ["write", "rewrite", "remove"] {
        let mut d = Project::load(&stored.clone().save()).unwrap();
        let (id, value) = match edit {
            "write" => ("c1", Some("c2")),
            "rewrite" => ("k1", Some("c2")),
            _ => ("d", None),
        };
        let nodes = d.doc().get(&ROOT, "nodes").unwrap().unwrap().1;
        let obj = d.doc().get(&nodes, id).unwrap().unwrap().1;
        match value {
            Some(v) => d.doc_mut().put(&obj, "source", v).unwrap(),
            None => d.doc_mut().delete(&obj, "source").unwrap(),
        }
        d.doc_mut().commit();
        let r = check_push(&stored, d.doc(), |_| false);
        assert_eq!(r, Err(vec![PushRefusal::SourceWritten(id.into())]), "{edit}");
    }

    // A node the push itself made may carry one.
    let mut d = Project::load(&stored.clone().save()).unwrap();
    let mut n = NodeRecord::new("n9", Kind::Node);
    n.source = Some("c1".into());
    apply(&mut d, |p| Ok(p.create_at(n, &NodeId::notes_root(), usize::MAX)?)).unwrap();
    check_push(&stored, d.doc(), |_| false).unwrap();
    // And set_fields never changes one.
    assert_eq!(
        d.set_fields(&NodeId::from("k1"), |r| r.source = None),
        Err(crate::project::ProjectError::FixedField("source"))
    );
}

use crate::project::PushRefusal;

#[test]
fn a_draft_takes_the_word_goal_and_none_of_the_progress() {
    use crate::project::goal;
    use plotweb_common::word_goal::{Counting, Day, DayWords, WordGoal};
    let mut p = salt();
    let want = WordGoal { daily: Some(400), weekly: None, counting: Counting::Added };
    p.change(|p| goal::set(p, "b", &want)).unwrap();
    let mine = [((Day(20_808), "a".to_string()), DayWords { rev: 1, net: 9, added: 9 })].into();
    p.change(|p| goal::record(p, "b", &mine, Day(20_808))).unwrap();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    apply(&mut p, |p| duplicate(p, &cp, "Draft", "2026-12-21T09:30:00Z", &BTreeMap::new())).unwrap();
    assert_eq!(goal::goal(&p, "d"), want);
    assert!(goal::entries(&p, "d").is_empty());
    assert_eq!(goal::entries(&p, "b"), mine);
}

#[test]
fn a_draft_takes_what_new_links_start_from() {
    use crate::project::link_defaults;
    use plotweb_common::link_defaults::{LinkDefaults, StartLimit};
    let mut p = salt();
    let want = LinkDefaults { limit: StartLimit::First(2), pinned: true };
    p.change(|p| link_defaults::set(p, "b", &want)).unwrap();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    apply(&mut p, |p| duplicate(p, &cp, "Draft", "2026-12-21T09:30:00Z", &BTreeMap::new())).unwrap();
    assert_eq!(link_defaults::defaults(&p, "d"), want);
    p.change(|p| link_defaults::set(p, "d", &LinkDefaults::default())).unwrap();
    assert_eq!(link_defaults::defaults(&p, "b"), want, "each its own");
}

#[test]
fn a_drafts_new_links_stop_at_the_copy_of_the_node() {
    use crate::project::link_defaults;
    use plotweb_common::link_defaults::{LinkDefaults, StartLimit};
    let up_to = |node: &str| LinkDefaults { limit: StartLimit::UpTo { node: node.into(), beside: 1 }, pinned: false };
    let mut p = salt();
    let chapter = p.tree().children("b")[0].0.clone();
    p.change(|p| link_defaults::set(p, "b", &up_to(&chapter))).unwrap();
    let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
    apply(&mut p, |p| duplicate(p, &cp, "Draft", "2026-12-21T09:30:00Z", &BTreeMap::new())).unwrap();
    assert_eq!(link_defaults::defaults(&p, "d"), up_to(cp.ids[&NodeId::from(chapter.as_str())].as_str()));
    // One that is not in the manuscript names the same node, which is not in the draft either.
    p.change(|p| link_defaults::set(p, "b", &up_to("gone"))).unwrap();
    let mut ids = fresh_ids();
    let cp = plan(&p.tree(), "b", "e", || format!("e{}", ids())).unwrap();
    apply(&mut p, |p| duplicate(p, &cp, "Draft 2", "2026-12-21T09:30:00Z", &BTreeMap::new())).unwrap();
    assert_eq!(link_defaults::defaults(&p, "e"), up_to("gone"));
}

#[test]
fn a_draft_takes_the_spellcheck_switch() {
    use crate::project::spellcheck;
    for on in [false, true] {
        let mut p = salt();
        p.change(|p| spellcheck::set(p, "b", on)).unwrap();
        let cp = plan(&p.tree(), "b", "d", fresh_ids()).unwrap();
        apply(&mut p, |p| duplicate(p, &cp, "Draft", "2026-12-21T09:30:00Z", &BTreeMap::new())).unwrap();
        assert_eq!(spellcheck::on(&p, "d"), on);
        p.change(|p| spellcheck::set(p, "d", !on)).unwrap();
        assert_eq!(spellcheck::on(&p, "b"), on, "each its own");
    }
}
