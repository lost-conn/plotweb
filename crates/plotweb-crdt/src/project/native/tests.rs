//! Flat parity: every op run natively and through the legacy adapter
//! (`prepare_book_edit` + `apply_legacy_edit`, what `projects::edit_blocking` runs)
//! on the same flat project, and the two legacy views compared.

use super::*;
use crate::BookStructure;
use crate::project::{apply_legacy_edit, project_from_book};

fn flat_book() -> BookStructure {
    let mut b = BookStructure {
        title: "Book".into(),
        created_at: "2026-01-01 00:00:00".into(),
        ..Default::default()
    };
    b.chapters = vec![
        ("c1".into(), "One".into()),
        ("c2".into(), "Two".into()),
        ("c3".into(), "Three".into()),
    ];
    b.add_note("n1", "Alicia", None, Some("#f00"));
    b.add_note("n2", "Bob", Some("n1"), None);
    b.add_note("n3", "Castle", None, None);
    b.add_note("n4", "Dawn", Some("n1"), None);
    // An edge naming a chapter title and one naming nothing yet.
    b.note_links.insert(
        "n3".into(),
        plotweb_common::extract_note_links_in(
            "<p>@Two and @Eve</p>",
            &b.link_index(),
        ),
    );
    b
}

fn flat_project() -> Project {
    project_from_book("book-1", &flat_book()).unwrap().project
}

fn adapter(
    p: &mut Project,
    edit: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
) -> Result<(), String> {
    let before = legacy_view(p);
    let after = crate::prepare_book_edit(&before, edit)?;
    apply_legacy_edit(p, &before, &after).map(|_| ()).map_err(|e| e.to_string())
}

fn native(
    p: &mut Project,
    edit: impl FnOnce(&mut Project) -> Result<(), NativeError>,
) -> Result<(), String> {
    apply(p, edit).map_err(|e| format!("{e:?}"))
}

/// Run the same request both ways on fresh flat projects; both must succeed (or
/// both refuse) and read back the same.
#[track_caller]
fn same(
    legacy: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
    tree_op: impl FnOnce(&mut Project) -> Result<(), NativeError>,
) {
    same_up_to(legacy, tree_op, |_| {});
}

/// [`same`], with `fix` applied to the adapter's result first (for the one known,
/// deliberate difference: see `a_partial_reorder_no_longer_unresolves_links`).
#[track_caller]
fn same_up_to(
    legacy: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
    tree_op: impl FnOnce(&mut Project) -> Result<(), NativeError>,
    fix: impl FnOnce(&mut BookStructure),
) {
    let mut a = flat_project();
    let mut b = flat_project();
    let ra = adapter(&mut a, legacy);
    let rb = native(&mut b, tree_op);
    assert_eq!(ra.is_ok(), rb.is_ok(), "adapter {ra:?}, native {rb:?}");
    let mut want = legacy_view(&a);
    fix(&mut want);
    assert_eq!(want, legacy_view(&b));
    crate::project::check_legacy(&b).expect("a native op keeps a flat book flat");
}

fn legacy_reorder(order: Vec<String>) -> impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String> {
    move |s| {
        let titles: HashMap<String, String> = s.chapters.iter().cloned().collect();
        let mut seen = std::collections::HashSet::new();
        s.chapters = order
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .filter_map(|id| titles.get(&id).cloned().map(|t| (id, t)))
            .collect();
        Ok(vec![])
    }
}

/// The one difference from the adapter, and on purpose. The adapter relinked note
/// edges *before* putting back the chapters a partial reorder left out
/// (`prepare_book_edit`: edit, relink, then keep-unmentioned), so an edge naming
/// such a chapter came out unresolved until the next write relinked it. The native
/// reorder relinks against the chapters as they end up. Only an order from a client
/// a sync behind is partial, and no P3+ client sends one for a project book.
#[test]
fn a_partial_reorder_no_longer_unresolves_links() {
    let order: Vec<String> = vec!["c3".into(), "c1".into()];
    let mut a = flat_project();
    adapter(&mut a, legacy_reorder(order.clone())).unwrap();
    let mention = |v: &BookStructure| v.note_links["n3"].mentions[0].id.clone();
    assert_eq!(mention(&legacy_view(&a)), None, "the adapter's quirk");
    let mut b = flat_project();
    native(&mut b, move |p| reorder_chapters(p, order)).unwrap();
    assert_eq!(mention(&legacy_view(&b)), Some("c2".to_string()));
}

#[test]
fn notes_create_update_move_delete_read_the_same() {
    same(
        |s| {
            s.add_note("n9", "Eve", None, Some("#0f0"));
            Ok(vec![])
        },
        |p| create_note(p, "n9", "Eve", None, Some("#0f0"), None),
    );
    same(
        |s| {
            s.add_note("n9", "Eve", Some("n1"), None);
            let links = plotweb_common::extract_note_links_in("<p>@Alicia $Castle</p>", &s.link_index());
            s.note_links.insert("n9".into(), links);
            Ok(vec![])
        },
        |p| create_note(p, "n9", "Eve", Some("n1"), None, Some("<p>@Alicia $Castle</p>")),
    );
    // Renaming a note relinks the edges that name it.
    same(
        |s| {
            s.note_titles.insert("n2".into(), "Eve".into());
            s.note_colors.insert("n2".into(), "#00f".into());
            s.note_entities.insert("n2".into());
            s.note_pinned.insert("n2".into());
            Ok(vec![])
        },
        |p| {
            update_note(
                p,
                "n2",
                NoteEdit {
                    title: Some("Eve".into()),
                    color: Some("#00f".into()),
                    facets: FacetPatch {
                        is_entity: Some(true),
                        pinned: Some(true),
                        ..Default::default()
                    },
                    body: None,
                },
            )
        },
    );
    for (parent, index) in [(None, 0), (None, 2), (None, 9), (Some("n1"), 0), (Some("n1"), 2), (Some("n3"), 0)] {
        for id in ["n2", "n3", "n4"] {
            let pid = parent.map(str::to_string);
            same(
                move |s| {
                    if let Some(pp) = &pid
                        && !s.has_note(pp)
                    {
                        return Err(NO_PARENT.into());
                    }
                    s.move_note(id, pid.as_deref(), index)
                        .map(|()| Vec::new())
                        .map_err(|e| format!("{e:?}"))
                },
                move |p| move_note(p, id, parent, index),
            );
        }
    }
    same(|s| Ok(s.remove_note_subtree("n1")), |p| delete_note(p, "n1"));
    same(|s| Ok(s.remove_note_subtree("nope")), |p| delete_note(p, "nope"));
    same(
        |s| {
            s.replace_note_tree(
                vec!["n3".into(), "n2".into()],
                [("n2".to_string(), vec!["n1".to_string()])],
                vec!["n2".into()],
            );
            Ok(vec![])
        },
        |p| {
            replace_note_tree(
                p,
                vec!["n3".into(), "n2".into()],
                [("n2".to_string(), vec!["n1".to_string()])].into_iter().collect(),
                vec!["n2".into()],
            )
        },
    );
}

#[test]
fn chapters_and_metadata_read_the_same() {
    same(
        |s| {
            s.chapters.push(("c9".into(), "Nine".into()));
            Ok(vec![])
        },
        |p| add_chapter(p, "c9", "Nine"),
    );
    // A chapter rename relinks the note edges that name it ("@Two").
    same(
        |s| {
            s.chapters[1].1 = "Deux".into();
            Ok(vec![])
        },
        |p| rename_chapter(p, "c2", "Deux"),
    );
    same(
        |s| {
            s.chapters.retain(|(c, _)| c != "c2");
            Ok(vec!["c2".into()])
        },
        |p| delete_chapter(p, "c2"),
    );
    for order in [
        vec!["c3", "c1", "c2"],
        vec!["c2"],
        vec!["c3", "gone", "c3", "c1"],
        vec![],
    ] {
        let order: Vec<String> = order.into_iter().map(String::from).collect();
        same_up_to(
            legacy_reorder(order.clone()),
            move |p| reorder_chapters(p, order),
            BookStructure::relink_notes,
        );
    }
    same(
        |s| {
            s.title = "Renamed".into();
            s.description = "About".into();
            s.font_settings_json = crate::font_settings_json(&Some(Default::default()));
            s.cover_ref = Some("cover.png".into());
            s.span_rule = Some("clip".into());
            Ok(vec![])
        },
        |p| {
            set_book_meta(
                p,
                MetaEdit {
                    title: Some("Renamed".into()),
                    description: Some("About".into()),
                    font_settings_json: Some(crate::font_settings_json(&Some(
                        Default::default(),
                    ))),
                    cover_ref: Some(Some("cover.png".into())),
                    calendar_json: None,
                    span_rule: Some(Some("clip".into())),
                    manuscript: None,
                },
            )
        },
    );
}

#[test]
fn reorder_keeps_what_the_order_leaves_out() {
    let cur: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
    let o = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(reorder_target(&cur, o(&["d", "c", "b", "a"])), o(&["d", "c", "b", "a"]));
    assert_eq!(reorder_target(&cur, o(&["c"])), o(&["a", "b", "c", "d"]));
    assert_eq!(reorder_target(&cur, o(&["d", "x", "d"])), o(&["a", "b", "c", "d"]));
}

// ── Hidden invariants (P7a review) ──────────────────────────────────────

/// What the client never sees but the tree's rules require, after one native op on
/// a flat project (`before` is the project as it was):
///
/// - every node is placed exactly once (each id reached once walking down from the
///   virtual roots, and every stored id reached), nothing recovered, no move undone,
///   no unreadable loc;
/// - `took` changes only on a node the op deleted;
/// - a node whose loc the op did not write keeps its key (no neighbour re-keyed);
/// - every key the op wrote ends in this writer's salt (from its actor id) and is
///   unique among its siblings (trash locs aside: see below).
#[track_caller]
fn invariants_hold(before: &Project, after: &mut Project, deleted: &[&str]) {
    use plotweb_common::tree::{MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT};
    let tree = after.tree();
    let mut seen: Vec<String> = Vec::new();
    let mut stack: Vec<String> =
        [MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT].iter().map(|r| r.to_string()).collect();
    while let Some(at) = stack.pop() {
        for kid in tree.children(&at) {
            seen.push(kid.0.clone());
            stack.push(kid.0.clone());
        }
    }
    let unique: BTreeSet<String> = seen.iter().cloned().collect();
    assert_eq!(unique.len(), seen.len(), "a node placed twice: {seen:?}");
    assert_eq!(unique, after.node_ids(), "every stored node placed once");
    assert!(tree.recovered().is_empty(), "{:?}", tree.recovered());
    assert!(tree.undone().is_empty(), "{:?}", tree.undone());

    let was: HashMap<String, NodeRecord> =
        before.records().into_iter().map(|r| (r.id.0.clone(), r)).collect();
    let salt: String = {
        let mut s: String = after.actor().chars().filter(char::is_ascii_alphanumeric).take(12).collect();
        while s.ends_with('0') {
            s.pop();
        }
        if s.is_empty() { "1".into() } else { s }
    };
    for r in after.records() {
        assert!(!r.loc_unreadable, "{} has an unreadable loc", r.id);
        let old = was.get(r.id.as_str());
        if !deleted.contains(&r.id.as_str()) {
            assert_eq!(old.and_then(|o| o.took.clone()), r.took, "took of {} moved", r.id);
        }
        let (Some(loc), old_loc) = (r.loc.as_ref(), old.and_then(|o| o.loc.as_ref())) else {
            continue;
        };
        if old_loc.map(|o| &o.pos) == Some(&loc.pos) && old_loc.map(|o| &o.parent) == Some(&loc.parent) {
            continue;
        }
        // Written by this op: salted, and unique where it sits. (Not a trash loc:
        // P1's `delete_subtree` files every deleted node at `PosKey::first()` and
        // lets the tie-break order the trash; not a native-path write, unchanged.)
        if loc.parent.as_str() == TRASH_ROOT {
            continue;
        }
        assert!(
            loc.pos.as_str().ends_with(&salt),
            "{}'s new key {} does not end in the writer's salt {salt}",
            r.id,
            loc.pos
        );
        let clash = tree
            .children(loc.parent.as_str())
            .iter()
            .filter(|k| k.as_str() != r.id.as_str())
            .filter_map(|k| tree.get(k.as_str()).and_then(|p| p.pos.clone()))
            .any(|k| k == loc.pos);
        assert!(!clash, "{}'s key {} is a sibling's too", r.id, loc.pos);
    }
}

/// Every native op on a flat project, each checked with [`invariants_hold`].
#[test]
fn native_ops_keep_the_trees_hidden_invariants() {
    type Op = (&'static str, Vec<&'static str>, Box<dyn FnOnce(&mut Project) -> Result<(), NativeError>>);
    let ops: Vec<Op> = vec![
        ("create note", vec![], Box::new(|p| create_note(p, "n9", "New", Some("n1"), None, Some("<p>@Castle</p>")))),
        ("create top note", vec![], Box::new(|p| create_note(p, "n9", "New", None, None, None))),
        ("update note", vec![], Box::new(|p| update_note(p, "n2", NoteEdit { title: Some("Robert".into()), ..Default::default() }))),
        ("move note", vec![], Box::new(|p| move_note(p, "n4", None, 0))),
        ("move note within", vec![], Box::new(|p| move_note(p, "n4", Some("n1"), 0))),
        ("delete note", vec!["n1", "n2", "n4"], Box::new(|p| delete_note(p, "n1"))),
        ("add chapter", vec![], Box::new(|p| add_chapter(p, "c9", "Nine"))),
        ("rename chapter", vec![], Box::new(|p| rename_chapter(p, "c2", "Deux"))),
        ("reorder chapters", vec![], Box::new(|p| reorder_chapters(p, vec!["c3".into(), "c1".into(), "c2".into()]))),
        ("delete chapter", vec!["c2"], Box::new(|p| delete_chapter(p, "c2"))),
        ("move chapter", vec![], Box::new(|p| move_chapter(p, "c1", 2))),
        ("collapse note", vec![], Box::new(|p| set_collapsed(p, "n1", true))),
        ("note links", vec![], Box::new(|p| set_note_links(p, "n2", "<p>@Castle and @Three</p>"))),
    ];
    for (name, deleted, op) in ops {
        // A loaded copy writes as a device actor would, not the seed's.
        let mut p = Project::load(&flat_project().save()).unwrap();
        let before = Project::load(&p.save()).unwrap();
        native(&mut p, op).unwrap_or_else(|e| panic!("{name}: {e}"));
        let deleted: Vec<&str> = deleted.to_vec();
        invariants_hold(&before, &mut p, &deleted);
        assert!(p.tree().trash().iter().all(|t| deleted.contains(&t.as_str())), "{name}: trash");
    }
}


// ── The client's ops (P7b) ──────────────────────────────────────────────────

/// The client's chapter drag is one move of the dragged chapter (index counted without
/// it), the same book as the adapter's reorder of the whole list, and it writes only
/// that chapter's place.
#[test]
fn a_chapter_drag_reads_the_same_and_moves_only_the_dragged_chapter() {
    for (id, to) in [("c1", 2usize), ("c3", 0), ("c2", 0), ("c2", 9), ("c1", 0)] {
        same(
            move |s| {
                let from = s.chapters.iter().position(|(c, _)| c == id).unwrap();
                let c = s.chapters.remove(from);
                s.chapters.insert(to.min(s.chapters.len()), c);
                Ok(vec![])
            },
            move |p| move_chapter(p, id, to),
        );
    }
    let mut p = Project::load(&flat_project().save()).unwrap();
    let before = p.records();
    native(&mut p, |p| move_chapter(p, "c1", 2)).unwrap();
    let moved: Vec<String> = p
        .records()
        .into_iter()
        .filter(|r| before.iter().find(|b| b.id == r.id).map(|b| &b.loc) != Some(&r.loc))
        .map(|r| r.id.0)
        .collect();
    assert_eq!(moved, vec!["c1".to_string()]);
    assert!(matches!(native(&mut p, |p| move_chapter(p, "n1", 0)), Err(e) if e.contains(NO_CHAPTER)));
}

#[test]
fn collapse_and_links_read_the_same() {
    same(
        |s| {
            s.collapsed.insert("n1".into());
            Ok(vec![])
        },
        |p| set_collapsed(p, "n1", true),
    );
    same(
        |s| {
            let links = plotweb_common::extract_note_links_in("<p>@Castle and @Three</p>", &s.link_index());
            s.note_links.insert("n2".into(), links);
            Ok(vec![])
        },
        |p| set_note_links(p, "n2", "<p>@Castle and @Three</p>"),
    );
    // An empty index removes the stored one.
    same(
        |s| {
            s.note_links.remove("n3");
            Ok(vec![])
        },
        |p| set_note_links(p, "n3", "<p>no sigils left</p>"),
    );
    // A note the project does not hold: nothing to do, and no refusal.
    let mut p = flat_project();
    native(&mut p, |p| set_note_links(p, "gone", "<p>@Castle</p>")).unwrap();
    assert!(matches!(native(&mut p, |p| set_collapsed(p, "c1", true)), Err(e) if e.contains(NO_NOTE)));
}

/// A note made with its entity mark in the same change (the sigil menu's `$` create):
/// one change, the same book as the adapter's.
#[test]
fn a_compound_create_is_one_change() {
    same(
        |s| {
            s.add_note("n9", "Eve", None, None);
            s.note_entities.insert("n9".into());
            Ok(vec![])
        },
        |p| {
            create_note(p, "n9", "Eve", None, None, None)?;
            update_note(
                p,
                "n9",
                NoteEdit {
                    facets: FacetPatch { is_entity: Some(true), ..Default::default() },
                    ..Default::default()
                },
            )
        },
    );
    // A failing second step takes the first with it.
    let mut p = flat_project();
    let before = legacy_view(&p);
    let r = native(&mut p, |p| {
        create_note(p, "n9", "Eve", None, None, None)?;
        update_note(p, "missing", NoteEdit::default())
    });
    assert!(r.is_err());
    assert_eq!(legacy_view(&p), before);
    assert!(!p.node_ids().contains("n9"));
}

/// The body a node names, or `note:{id}` named on a node that has none: the name the
/// server's REST text write gives it too, so the two never conflict.
#[test]
fn a_bodiless_node_is_given_its_note_name() {
    let mut p = flat_project();
    assert_eq!(native_value(&mut p, |p| ensure_body(p, "c2")).unwrap(), "chapter:c2");
    assert_eq!(native_value(&mut p, |p| ensure_body(p, "n2")).unwrap(), "note:n2");
    // A container with no text of its own (a part the binder made).
    let m = primary_manuscript(&p.meta(), &p.tree()).unwrap();
    native(&mut p, |p| {
        let mut part = NodeRecord::new("part", Kind::Node);
        part.title = "Part One".into();
        p.create_at(part, &m, 0)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(p.tree().record("part").unwrap().body, None);
    assert_eq!(native_value(&mut p, |p| ensure_body(p, "part")).unwrap(), "note:part");
    assert_eq!(p.tree().record("part").unwrap().body.as_deref(), Some("note:part"));
    // The server names the same body on the same node concurrently: one value.
    let mut device = Project::load(&p.save()).unwrap();
    let mut server = Project::load(&p.save()).unwrap();
    native(&mut server, |p| {
        let mut bare = NodeRecord::new("bare", Kind::Node);
        bare.title = "Bare".into();
        p.create_at(bare, &NodeId::notes_root(), usize::MAX)?;
        Ok(())
    })
    .unwrap();
    device.merge(&mut Project::load(&server.save()).unwrap()).unwrap();
    native(&mut server, |p| update_note(p, "bare", NoteEdit { body: Some("<p>x</p>".into()), ..Default::default() })).unwrap();
    assert_eq!(native_value(&mut device, |p| ensure_body(p, "bare")).unwrap(), "note:bare");
    let stored = server.doc().clone();
    server.merge(&mut Project::load(&device.save()).unwrap()).unwrap();
    crate::project::check_push(&stored, server.doc(), |_| false).expect("one body value");
    assert!(matches!(native_value(&mut p, |p| ensure_body(p, "book-1")), Err(NativeError::Refused(_))));
    assert!(matches!(native_value(&mut p, |p| ensure_body(p, "nobody")), Err(NativeError::Refused(_))));
}

fn native_value<T>(
    p: &mut Project,
    op: impl FnOnce(&mut Project) -> Result<T, NativeError>,
) -> Result<T, NativeError> {
    apply(p, op)
}

/// The server's re-derivation of a note's link index from its body text: the very index
/// a device's save writes, on notes only, written only where it differs.
#[test]
fn reindex_body_derives_a_notes_index_exactly_as_a_save_does() {
    let text = "<p>@Castle and @Three</p>";
    let mut saved = flat_project();
    native(&mut saved, |p| set_note_links(p, "n2", text)).unwrap();

    let mut p = flat_project();
    let body = p.tree().record("n2").unwrap().body.clone().expect("n2 has a body");
    let mut seen = Vec::new();
    native(&mut p, |p| {
        seen = reindex_body(p, &body, text)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, vec!["n2".to_string()]);
    let links = |p: &Project, id: &str| p.tree().record(id).unwrap().facets.links.clone();
    assert_eq!(links(&p, "n2"), links(&saved, "n2"));
    let edges = links(&p, "n2").expect("an index");
    assert!(edges.mentions.iter().any(|e| e.points_at(plotweb_common::LinkTarget::Chapter, "c3")), "{edges:?}");
    assert_eq!(legacy_view(&p), legacy_view(&saved));

    // In step already: nothing is written.
    let heads = p.doc_mut().get_heads();
    native(&mut p, |p| reindex_body(p, &body, text).map(|_| ())).unwrap();
    assert_eq!(p.doc_mut().get_heads(), heads, "an index in step is not written again");

    // A chapter's prose is never scanned: an included node has no index to derive.
    let chapter = p.tree().record("c1").unwrap().body.clone().expect("c1 has a body");
    native(&mut p, |p| {
        assert!(reindex_body(p, &chapter, "<p>@Castle</p>")?.is_empty());
        Ok(())
    })
    .unwrap();
    assert_eq!(links(&p, "c1"), None);
    assert!(!note_bodies(&p.tree()).contains(&chapter));
    assert!(note_bodies(&p.tree()).contains(&body));

    // Nor is a node with a role, which opens in the chapter editor even where it does
    // not count; and only `links` ever moves.
    native(&mut p, |p| {
        p.set_fields(&NodeId::from("n4"), |r| r.role = Some(plotweb_common::tree::Role("Scene".into())))?;
        Ok(())
    })
    .unwrap();
    let n4 = p.tree().record("n4").unwrap().clone();
    assert!(!edits_as_note(&p.tree(), "n4"));
    native(&mut p, |p| {
        assert!(reindex_body(p, n4.body.as_deref().unwrap(), "<p>@Castle</p>")?.is_empty());
        Ok(())
    })
    .unwrap();
    assert_eq!(p.tree().record("n4").unwrap(), &n4);

    // An emptied body clears the index, as a save does.
    native(&mut p, |p| reindex_body(p, &body, "<p>no sigils left</p>").map(|_| ())).unwrap();
    assert_eq!(links(&p, "n2"), None);
}

/// The server's pass runs `reindex_body` in a change of its own, never through `apply`:
/// its relink would re-resolve every node's edges against the server's copy. And an edge
/// the stored index resolves and the server's copy cannot (a node made on a device whose
/// structure has not arrived) keeps its id, while the rest of the index is written.
#[test]
fn reindex_body_writes_only_its_notes_and_never_unresolves_what_a_device_resolved() {
    use plotweb_common::{LinkTarget, NoteLink, NoteLinks};
    let resolved = |text: &str, id: &str| NoteLinks {
        mentions: vec![NoteLink { text: text.into(), target: LinkTarget::Chapter, id: Some(id.into()) }],
        ..Default::default()
    };
    let mut p = flat_project();
    let body = p.tree().record("n2").unwrap().body.clone().expect("n2 has a body");
    // n2 names "Ghost", a chapter a device made and resolved; n3's index names another
    // such chapter. Neither is in this copy yet.
    p.change(|p| {
        p.set_fields(&NodeId::from("n2"), |r| r.facets.links = Some(resolved("Ghost", "c-new")))?;
        p.set_fields(&NodeId::from("n3"), |r| r.facets.links = Some(resolved("Elsewhere", "c-other")))?;
        Ok::<(), NativeError>(())
    })
    .unwrap();
    let n3 = p.tree().record("n3").unwrap().clone();

    let heads = p.doc_mut().get_heads();
    let seen = p.change(|p| reindex_body(p, &body, "<p>@Ghost</p>")).unwrap();
    assert!(seen.is_empty(), "a device's resolution is not undone: {seen:?}");
    assert_eq!(p.doc_mut().get_heads(), heads, "nothing written");

    // More text beside it: the rest is written (Castle resolving here, to n3), and only
    // Ghost keeps the device's id (one edge this copy cannot resolve does not hold back
    // the note's index).
    let seen = p.change(|p| reindex_body(p, &body, "<p>@Ghost and @Castle #war</p>")).unwrap();
    assert_eq!(seen, vec!["n2".to_string()]);
    let n2 = p.tree().record("n2").unwrap().facets.links.clone().expect("an index");
    let mentions: Vec<(String, Option<String>)> = n2.mentions.iter().map(|l| (l.text.clone(), l.id.clone())).collect();
    assert_eq!(mentions, vec![("Ghost".into(), Some("c-new".into())), ("Castle".into(), Some("n3".into()))]);
    assert_eq!(n2.tags, vec!["war".to_string()]);

    // A real change of text is written, and only n2's index moves: n3's stays resolved.
    let seen = p.change(|p| reindex_body(p, &body, "<p>@Castle</p>")).unwrap();
    assert_eq!(seen, vec!["n2".to_string()]);
    assert_eq!(p.tree().record("n3").unwrap(), &n3);
    let n2 = p.tree().record("n2").unwrap().facets.links.clone().expect("an index");
    assert_eq!(n2.mentions.len(), 1);
    assert_eq!(n2.mentions[0].text, "Castle");
}

// ── Several manuscripts (P9a) ───────────────────────────────────────────────

/// [`flat_project`] with a second manuscript, "Tidewater" (`ms2`), stack Chapter ›
/// Scene, one chapter `t1`.
fn two_manuscripts() -> Project {
    use plotweb_common::tree::{ManuscriptMeta, PosKey, after};
    let mut p = flat_project();
    let meta = ManuscriptMeta {
        levels: vec!["Chapter".into(), "Scene".into()],
        font_settings_json: "{\"body\":\"Lora\"}".into(),
        ..Default::default()
    };
    p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, after(&PosKey::first())).unwrap();
    add_chapter_to(&mut p, "ms2", "t1", "Low water").unwrap();
    p
}

#[test]
fn add_chapter_to_takes_the_role_of_that_manuscripts_stack() {
    let mut p = two_manuscripts();
    let tree = p.tree();
    assert_eq!(tree.children("ms2").iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["t1"]);
    let t1 = tree.record("t1").unwrap();
    assert_eq!(t1.body.as_deref(), Some("chapter:t1"));
    assert_eq!(t1.role.as_ref().map(|r| r.0.as_str()), Some("Chapter"));
    // The primary's chapters are untouched.
    assert_eq!(chapter_ids(&p), ["c1", "c2", "c3"]);
    // A manuscript that is not live is a conflict, nothing written.
    p.delete_subtree(&NodeId::new("ms2")).unwrap();
    assert!(matches!(add_chapter_to(&mut p, "ms2", "t2", "No"), Err(NativeError::Conflict(_))));
    assert!(matches!(add_chapter_to(&mut p, "nope", "t2", "No"), Err(NativeError::Conflict(_))));
    assert!(matches!(add_chapter_to(&mut p, "c1", "t2", "No"), Err(NativeError::Conflict(_))));
    assert!(p.tree().record("t2").is_none());
}

#[test]
fn renaming_the_project_renames_the_primary_only_while_their_titles_were_equal() {
    // Equal (a migrated project): renamed with it, as before.
    let mut p = two_manuscripts();
    set_book_meta(&mut p, MetaEdit { title: Some("Salt".into()), ..Default::default() }).unwrap();
    assert_eq!(p.tree().record("book-1").unwrap().title, "Salt");
    assert_eq!(p.tree().record("ms2").unwrap().title, "Tidewater");
    // Named apart: the project's rename leaves it alone.
    p.set_fields(&NodeId::new("book-1"), |r| r.title = "The Salt Road".into()).unwrap();
    set_book_meta(&mut p, MetaEdit { title: Some("Series".into()), ..Default::default() }).unwrap();
    assert_eq!(p.meta().title, "Series");
    assert_eq!(p.tree().record("book-1").unwrap().title, "The Salt Road");
    assert_eq!(p.tree().record("ms2").unwrap().title, "Tidewater");
}

#[test]
fn typography_is_written_to_the_manuscript_named() {
    let mut p = two_manuscripts();
    let fonts = "{\"body\":\"Garamond\"}".to_string();
    let edit = MetaEdit {
        font_settings_json: Some(fonts.clone()),
        manuscript: Some(NodeId::new("ms2")),
        ..Default::default()
    };
    set_book_meta(&mut p, edit).unwrap();
    let all = p.manuscripts();
    assert_eq!(all[&NodeId::new("ms2")].font_settings_json, fonts);
    assert_ne!(all[&NodeId::new("book-1")].font_settings_json, fonts, "the primary is untouched");
    // None: the primary, as an older client's PUT.
    set_book_meta(&mut p, MetaEdit { font_settings_json: Some("{}".into()), ..Default::default() }).unwrap();
    assert_eq!(p.manuscripts()[&NodeId::new("book-1")].font_settings_json, "{}");
    assert_eq!(p.manuscripts()[&NodeId::new("ms2")].font_settings_json, fonts);
    // A manuscript that is not live refuses the whole edit.
    let edit = MetaEdit {
        title: Some("Never".into()),
        font_settings_json: Some("{}".into()),
        manuscript: Some(NodeId::new("c1")),
        ..Default::default()
    };
    assert!(matches!(set_book_meta(&mut p, edit), Err(NativeError::Conflict(_))));
    assert_eq!(p.meta().title, "Book");
}
