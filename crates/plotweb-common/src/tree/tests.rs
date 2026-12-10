use super::*;

fn key(s: &str) -> PosKey {
    PosKey::parse(s).unwrap()
}

fn stamp(counter: u64, actor: &str) -> Stamp {
    Stamp {
        counter,
        actor: actor.into(),
    }
}

fn loc(parent: &str, pos: &str, counter: u64, actor: &str) -> Loc {
    Loc {
        parent: parent.into(),
        pos: key(pos),
        stamp: stamp(counter, actor),
        prev: None,
    }
}

fn node(id: &str, l: Loc) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Node);
    r.title = id.to_uppercase();
    r.loc = Some(l);
    r
}

fn manuscript(id: &str) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Manuscript);
    r.loc = Some(loc(MANUSCRIPTS_ROOT, "V", 1, "seed"));
    r
}

/// A manuscript `m` with chapters c1, c2 (c2 has a scene s1), and notes n1 > n2.
fn sample() -> Vec<NodeRecord> {
    vec![
        manuscript("m"),
        node("c1", loc("m", "V", 1, "seed")),
        node("c2", loc("m", "W", 1, "seed")),
        node("s1", loc("c2", "V", 1, "seed")),
        node("n1", loc(NOTES_ROOT, "V", 1, "seed")),
        node("n2", loc("n1", "V", 1, "seed")),
    ]
}

fn ids(list: &[NodeId]) -> Vec<&str> {
    list.iter().map(NodeId::as_str).collect()
}

#[test]
fn a_plain_tree_materializes_as_written() {
    let tree = materialize(sample());
    assert_eq!(ids(tree.manuscripts()), ["m"]);
    assert_eq!(ids(tree.children("m")), ["c1", "c2"]);
    assert_eq!(ids(tree.children("c2")), ["s1"]);
    assert_eq!(ids(tree.top_notes()), ["n1"]);
    assert!(tree.undone().is_empty() && tree.recovered().is_empty());
}

#[test]
fn the_result_does_not_depend_on_input_order() {
    let mut reversed = sample();
    reversed.reverse();
    assert_eq!(materialize(sample()), materialize(reversed));
}

#[test]
fn siblings_with_the_same_key_order_by_id() {
    let tree = materialize(vec![
        manuscript("m"),
        node("b", loc("m", "V", 1, "x")),
        node("a", loc("m", "V", 1, "y")),
    ]);
    assert_eq!(ids(tree.children("m")), ["a", "b"]);
}

#[test]
fn queries_answer_from_the_tree() {
    let mut records = sample();
    records.push(node("c3", loc("m", "X", 1, "seed")));
    records.last_mut().unwrap().excluded = true;
    records.push(node("s2", loc("c3", "V", 1, "seed")));
    records[1].body = Some("chapter:c1".into());
    let tree = materialize(records);

    assert_eq!(tree.depth("m"), Some(0));
    assert_eq!(tree.depth("c2"), Some(1));
    assert_eq!(tree.depth("s1"), Some(2));
    assert_eq!(tree.depth("n1"), Some(1));
    assert_eq!(tree.depth("n2"), Some(2));
    assert_eq!(
        tree.ancestry("s1"),
        vec![NodeId::from("c2"), NodeId::from("m")]
    );
    assert!(tree.ancestry("n1").is_empty());
    assert_eq!(tree.root_of("s1"), Some(NodeId::from("m")));
    assert_eq!(tree.root_of("n2"), Some(NodeId::notes_root()));

    assert!(tree.included("m") && tree.included("c1") && tree.included("s1"));
    assert!(!tree.included("c3"), "excluded itself");
    assert!(!tree.included("s2"), "under an excluded node");
    assert!(
        !tree.included("n1") && !tree.included("n2"),
        "notes never count"
    );

    assert_eq!(
        tree.reading_order("m"),
        vec![
            ReadingStep::Title("m".into()),
            ReadingStep::Title("c1".into()),
            ReadingStep::Body("c1".into()),
            ReadingStep::Title("c2".into()),
            ReadingStep::Title("s1".into()),
            ReadingStep::Title("c3".into()),
            ReadingStep::Title("s2".into()),
        ]
    );
    assert_eq!(
        tree.included_reading_order("m").len(),
        5,
        "c3 and s2 drop out"
    );
    assert_eq!(ids(&tree.subtree("c2")), ["c2", "s1"]);
}

#[test]
fn concurrent_cross_moves_undo_the_later_one() {
    // Device X moves c1 under c2 (stamp 5); device Y moves c2 under c1 (stamp 6).
    let mut records = sample();
    records[1].loc = Some(Loc {
        prev: Some(Prev {
            parent: "m".into(),
            pos: key("V"),
        }),
        ..loc("c2", "X", 5, "x")
    });
    records[2].loc = Some(Loc {
        prev: Some(Prev {
            parent: "m".into(),
            pos: key("W"),
        }),
        ..loc("c1", "V", 6, "y")
    });
    let tree = materialize(records);
    assert_eq!(
        tree.parent("c1").map(NodeId::as_str),
        Some("c2"),
        "the earlier move stands"
    );
    assert_eq!(
        tree.parent("c2").map(NodeId::as_str),
        Some("m"),
        "the later one is undone"
    );
    assert_eq!(
        tree.get("c2").unwrap().pos,
        Some(key("W")),
        "back exactly where it was"
    );
    assert_eq!(tree.undone().len(), 1);
    assert_eq!(tree.undone()[0].node.as_str(), "c2");
    assert!(tree.recovered().is_empty());
}

fn set_loc(records: &mut [NodeRecord], id: &str, l: Loc) {
    records
        .iter_mut()
        .find(|r| r.id.as_str() == id)
        .unwrap()
        .loc = Some(l);
}

#[test]
fn a_move_to_a_parent_that_was_never_written_is_recovered_to_notes() {
    let mut records = sample();
    set_loc(&mut records, "n2", loc("ghost", "V", 4, "x"));
    let tree = materialize(records);
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n2"), Some(&Recovery::ParentMissing));
    assert!(!tree.included("n2"));
}

#[test]
fn deleting_moves_only_the_deleted_node_and_its_subtree_follows() {
    // c2 deleted (stamp 3): s1 under it is deleted too, without a write of its own.
    let mut records = sample();
    set_loc(&mut records, "c2", loc(TRASH_ROOT, "V", 3, "x"));
    let tree = materialize(records);
    assert_eq!(ids(tree.trash()), ["c2"]);
    assert!(tree.is_deleted("c2") && tree.is_deleted("s1"));
    assert!(!tree.included("c2") && !tree.included("s1"));
    assert_eq!(tree.root_of("s1"), Some(NodeId::trash_root()));
    assert_eq!(ids(tree.children("m")), ["c1"]);
    assert_eq!(tree.len(), 6, "nothing is gone");
    assert_eq!(tree.live_nodes().count(), 4);
    assert!(tree.recovered().is_empty());
}

#[test]
fn a_child_moved_out_while_its_parent_was_deleted_survives() {
    // Device X deletes n1 (stamp 3); device Y, not having seen that, drags n2 out of
    // n1 to the notes root (stamp 3 too: they are concurrent).
    let mut records = sample();
    set_loc(&mut records, "n1", loc(TRASH_ROOT, "V", 3, "x"));
    set_loc(&mut records, "n2", loc(NOTES_ROOT, "W", 3, "y"));
    let tree = materialize(records);
    assert!(tree.is_deleted("n1"));
    assert!(tree.is_live("n2"));
    assert_eq!(ids(tree.top_notes()), ["n2"]);
}

/// Delete `id` (move it to the trash at `counter`), recording what the delete `took`.
fn delete(records: &mut [NodeRecord], id: &str, counter: u64, actor: &str, took: &[&str]) {
    let r = records.iter_mut().find(|r| r.id.as_str() == id).unwrap();
    r.loc = Some(loc(TRASH_ROOT, "V", counter, actor));
    r.took = Some(took.iter().map(|t| NodeId::from(*t)).collect());
}

#[test]
fn a_move_into_a_concurrently_deleted_subtree_is_rescued_to_notes() {
    // n2 (with a child n3) moved under s1 while another device deleted c2, s1's
    // parent: the delete took c2 and s1 only. Counters and actors do not matter.
    for (deleter, mover) in [("x", "y"), ("y", "x")] {
        for (deleted_at, moved_at) in [(3, 3), (9, 2), (2, 9)] {
            let mut records = sample();
            records.push(node("n3", loc("n2", "V", 1, "seed")));
            delete(&mut records, "c2", deleted_at, deleter, &["c2", "s1"]);
            set_loc(&mut records, "n2", loc("s1", "V", moved_at, mover));
            let tree = materialize(records.clone());
            assert!(
                tree.is_live("n2") && tree.is_live("n3"),
                "never lost from view"
            );
            assert_eq!(tree.parent("n2").map(NodeId::as_str), Some(NOTES_ROOT));
            assert_eq!(
                tree.parent("n3").map(NodeId::as_str),
                Some("n2"),
                "its subtree comes with it"
            );
            assert_eq!(tree.recovered().get("n2"), Some(&Recovery::ParentDeleted));
            assert_eq!(tree.recovered().len(), 1);
            assert!(!tree.included("n2"));
            assert!(
                tree.is_deleted("c2") && tree.is_deleted("s1"),
                "s1 was in c2 when it was deleted"
            );
            records.reverse();
            assert_eq!(materialize(records), tree);
        }
    }
}

#[test]
fn a_node_the_delete_took_goes_with_it_whatever_its_counter() {
    // n2 was under s1 when c2 was deleted (the delete took it), even though its own
    // loc has a higher counter than the delete's.
    let mut records = sample();
    set_loc(&mut records, "n2", loc("s1", "V", 7, "y"));
    delete(&mut records, "c2", 3, "x", &["c2", "s1", "n2"]);
    let tree = materialize(records);
    assert!(tree.is_deleted("n2"), "in the trash with s1, not lost");
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some("s1"));
    assert!(tree.recovered().is_empty());
}

#[test]
fn a_delete_with_no_record_of_what_it_took_rescues_nothing() {
    // A damaged or hostile document: c2 in the trash with no readable `took`.
    let mut records = sample();
    set_loc(&mut records, "n2", loc("s1", "V", 7, "y"));
    set_loc(&mut records, "c2", loc(TRASH_ROOT, "V", 3, "x"));
    let tree = materialize(records);
    assert!(tree.is_deleted("n2") && tree.recovered().is_empty());
}

#[test]
fn a_node_created_inside_a_concurrently_deleted_subtree_is_rescued() {
    // c2 deleted (took c2, s1); concurrently s2 was created under s1, and s1 reordered.
    let mut records = sample();
    let mut stay = loc("c2", "X", 3, "y");
    stay.prev = Some(Prev {
        parent: "c2".into(),
        pos: key("V"),
    });
    set_loc(&mut records, "s1", stay);
    records.push(node("s2", loc("s1", "V", 3, "y")));
    delete(&mut records, "c2", 3, "x", &["c2", "s1"]);
    let tree = materialize(records);
    assert!(tree.is_deleted("s1"), "a reorder stays deleted");
    assert_eq!(tree.parent("s2").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("s2"), Some(&Recovery::ParentDeleted));
}

#[test]
fn rescue_stops_at_the_first_node_the_delete_did_not_take() {
    // c2 deleted, taking c2, s1, s4. Under it: s2 placed under s1 concurrently
    // (rescued), s3 under s2 (comes with s2, though the delete never saw it).
    let mut records = sample();
    records.push(node("s2", loc("s1", "V", 6, "y")));
    records.push(node("s3", loc("s2", "V", 2, "y")));
    records.push(node("s4", loc("s1", "W", 4, "y")));
    delete(&mut records, "c2", 5, "x", &["c2", "s1", "s4"]);
    let tree = materialize(records);
    assert_eq!(ids(tree.trash()), ["c2"]);
    assert!(tree.is_deleted("s1") && tree.is_deleted("s4"));
    assert_eq!(tree.parent("s2").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.parent("s3").map(NodeId::as_str), Some("s2"));
    assert!(tree.is_live("s3"));
    assert_eq!(
        tree.recovered()
            .keys()
            .map(NodeId::as_str)
            .collect::<Vec<_>>(),
        ["s2"]
    );
}

#[test]
fn took_is_read_only_while_the_node_is_in_the_trash() {
    // c2 was deleted once (took c2, s1) and restored; its stale `took` changes
    // nothing while it is live: n2 moved under s1 later is simply there.
    let mut records = sample();
    delete(&mut records, "c2", 3, "x", &["c2", "s1"]);
    set_loc(&mut records, "c2", loc("m", "W", 4, "x"));
    set_loc(&mut records, "n2", loc("s1", "V", 5, "y"));
    let tree = materialize(records);
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some("s1"));
    assert!(tree.recovered().is_empty() && tree.trash().is_empty());
}

#[test]
fn restoring_the_deleted_node_takes_a_rescued_node_back_without_duplicating_it() {
    let mut records = sample();
    delete(&mut records, "c2", 3, "x", &["c2", "s1"]);
    set_loc(&mut records, "n2", loc("s1", "V", 3, "y"));
    assert!(materialize(records.clone()).is_recovered("n2"));
    // c2 restored (counter 4): n2's loc still names s1, so it is back there, once.
    set_loc(&mut records, "c2", loc("m", "W", 4, "x"));
    let tree = materialize(records);
    assert!(tree.recovered().is_empty());
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some("s1"));
    assert_eq!(ids(tree.top_notes()), ["n1"]);
    assert_eq!(
        tree.nodes()
            .filter(|p| p.record.id.as_str() == "n2")
            .count(),
        1
    );
}

#[test]
fn a_chapter_moved_into_a_concurrently_deleted_manuscript_is_rescued() {
    let mut records = sample();
    records.push(manuscript("m2"));
    delete(&mut records, "m2", 3, "x", &["m2"]);
    set_loc(&mut records, "c1", loc("m2", "V", 3, "y"));
    let tree = materialize(records);
    assert_eq!(tree.parent("c1").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("c1"), Some(&Recovery::ParentDeleted));
    assert!(!tree.included("c1"));
}

#[test]
fn a_deleted_manuscript_root_is_in_the_trash() {
    let mut records = sample();
    set_loc(&mut records, "m", loc(TRASH_ROOT, "V", 2, "x"));
    let tree = materialize(records);
    assert!(tree.manuscripts().is_empty());
    assert!(tree.is_deleted("m") && tree.is_deleted("c1") && tree.is_deleted("s1"));
    assert!(!tree.included("c1"));
}

#[test]
fn an_unreadable_winning_loc_is_flagged_not_replaced() {
    let mut r = NodeRecord::new("n9", Kind::Node);
    // A newer build wrote stamp 9 in a shape this one cannot read; an older readable
    // value (stamp 2) is still stored beside it.
    let readable = loc("n1", "V", 2, "a").to_json();
    let newer = r#"{"parent":"c1","pos":["V",3],"stamp":{"counter":9,"actor":"b"}}"#.to_string();
    r.set_loc(Loc::read([readable.as_str(), newer.as_str()]));
    assert!(r.loc.is_none() && r.loc_unreadable);
    let mut records = sample();
    records.push(r);
    let tree = materialize(records);
    assert_eq!(
        tree.recovered().get("n9"),
        Some(&Recovery::UnreadableLocation)
    );
    assert_eq!(tree.parent("n9").map(NodeId::as_str), Some(NOTES_ROOT));
    // The user may still place it: that writes a fresh, readable loc over it.
    assert_eq!(validate_move(&tree, "n9", "n1"), Ok(()));
    // The same values with the readable one on top read normally.
    let newer_low = newer.replace("\"counter\":9", "\"counter\":1");
    assert_eq!(
        Loc::read([readable.as_str(), newer_low.as_str()]),
        LocRead::Readable(loc("n1", "V", 2, "a"))
    );
    assert_eq!(Loc::read(std::iter::empty()), LocRead::Missing);
}

#[test]
fn counters_past_the_safe_integer_range_are_unreadable() {
    let huge = loc("n1", "V", MAX_COUNTER + 1, "a").to_json();
    let fine = loc("n1", "V", 5, "b").to_json();
    assert_eq!(Loc::from_json(&huge), None);
    assert_eq!(Loc::raw_counter(&huge), None, "never feeds the next stamp");
    assert_eq!(Loc::raw_counter(&fine), Some(5));
    assert_eq!(
        Loc::read([fine.as_str(), huge.as_str()]),
        LocRead::Unreadable,
        "it still outranks, so it is flagged rather than ignored"
    );
    let beyond_u64 = r#"{"parent":"n1","pos":"V","stamp":{"counter":1e30,"actor":"a"}}"#;
    assert_eq!(Loc::read([fine.as_str(), beyond_u64]), LocRead::Unreadable);
}

#[test]
fn a_hostile_chain_is_cut_at_the_depth_cap_quickly() {
    // 5000 nodes in one chain, each placed under the previous, in the stamp order that
    // makes a naive replay walk the whole chain every time.
    let n = 5000;
    let mut records = vec![node("k0", loc(NOTES_ROOT, "V", 1, "x"))];
    for i in 1..n {
        records.push(node(
            &format!("k{i}"),
            loc(&format!("k{}", i - 1), "V", i as u64 + 1, "x"),
        ));
    }
    let started = std::time::Instant::now();
    let tree = materialize(records);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    assert_eq!(tree.len(), n);
    for p in tree.nodes() {
        let level = tree.level(p.record.id.as_str()).unwrap();
        assert!(level <= MAX_DEPTH, "{} at {level}", p.record.id);
    }
    assert!(!tree.recovered().is_empty());
    // Every node is still reachable exactly once.
    let mut seen = 0;
    for top in tree.top_notes() {
        seen += tree.subtree(top.as_str()).len();
    }
    assert_eq!(seen, n);
}

#[test]
fn a_deep_chain_written_bottom_up_is_cut_too() {
    // Stamp order the other way round: every replay step is short, the final chain is
    // not. The depth pass catches it.
    let n = 300;
    let mut records = vec![node("k0", loc(NOTES_ROOT, "V", n as u64 + 1, "x"))];
    for i in 1..n {
        records.push(node(
            &format!("k{i}"),
            loc(&format!("k{}", i - 1), "V", (n - i) as u64, "x"),
        ));
    }
    let tree = materialize(records);
    assert!(
        tree.nodes()
            .all(|p| tree.level(p.record.id.as_str()).unwrap() <= MAX_DEPTH)
    );
    assert!(tree.recovered().values().all(|r| *r == Recovery::TooDeep));
}

#[test]
fn an_orphaned_chapter_never_counts_even_with_children() {
    let records = vec![
        manuscript("m"),
        node("c1", loc("gone", "V", 2, "x")),
        node("s1", loc("c1", "V", 1, "x")),
    ];
    let tree = materialize(records);
    assert_eq!(tree.root_of("s1"), Some(NodeId::notes_root()));
    assert!(!tree.included("c1") && !tree.included("s1"));
    assert!(
        tree.is_recovered("c1") && !tree.is_recovered("s1"),
        "the subtree comes along"
    );
}

#[test]
fn a_cycle_with_no_usable_prev_goes_to_notes() {
    // a under b and b under a, with no prev on the later one.
    let records = vec![
        node("a", loc("b", "V", 1, "x")),
        node("b", loc("a", "V", 2, "y")),
    ];
    let tree = materialize(records);
    assert_eq!(tree.parent("a").map(NodeId::as_str), Some("b"));
    assert_eq!(tree.parent("b").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("b"), Some(&Recovery::NoFallback));
    assert_eq!(tree.undone()[0].placed_under.as_str(), NOTES_ROOT);
}

#[test]
fn a_node_that_names_itself_as_parent_is_undone() {
    let mut records = sample();
    records[1].loc = Some(Loc {
        prev: Some(Prev {
            parent: "m".into(),
            pos: key("V"),
        }),
        ..loc("c1", "V", 9, "x")
    });
    let tree = materialize(records);
    assert_eq!(tree.parent("c1").map(NodeId::as_str), Some("m"));
    assert_eq!(tree.undone().len(), 1);
}

#[test]
fn invalid_and_missing_locations_recover() {
    let mut lost = NodeRecord::new("lost", Kind::Node);
    lost.loc = None;
    let records = vec![
        manuscript("m"),
        lost,
        node("top", loc(MANUSCRIPTS_ROOT, "V", 1, "x")),
    ];
    let tree = materialize(records);
    assert_eq!(tree.recovered().get("lost"), Some(&Recovery::NoLocation));
    assert_eq!(tree.recovered().get("top"), Some(&Recovery::InvalidParent));
    assert_eq!(ids(tree.manuscripts()), ["m"]);
}

#[test]
fn a_manuscript_root_stays_at_the_top_whatever_its_loc_says() {
    let mut m = manuscript("m");
    m.loc = Some(loc("n1", "V", 9, "x"));
    let mut records = sample();
    records[0] = m;
    let tree = materialize(records);
    assert_eq!(ids(tree.manuscripts()), ["m"]);
    assert_eq!(tree.depth("m"), Some(0));
}

#[test]
fn reserved_ids_are_never_nodes() {
    let tree = materialize(vec![
        node("~notes", loc(NOTES_ROOT, "V", 1, "x")),
        node("", loc(NOTES_ROOT, "V", 1, "x")),
    ]);
    assert!(tree.is_empty());
}

#[test]
fn validate_move_refuses_what_materialize_would_have_to_undo() {
    let tree = materialize(sample());
    assert_eq!(
        validate_move(&tree, "c2", "s1"),
        Err(MoveRefusal::IntoOwnSubtree)
    );
    assert_eq!(
        validate_move(&tree, "c2", "c2"),
        Err(MoveRefusal::IntoItself)
    );
    assert_eq!(
        validate_move(&tree, "m", NOTES_ROOT),
        Err(MoveRefusal::ManuscriptRootsDoNotMove)
    );
    assert_eq!(
        validate_move(&tree, "c1", MANUSCRIPTS_ROOT),
        Err(MoveRefusal::NotAManuscript)
    );
    assert_eq!(
        validate_move(&tree, "c1", "ghost"),
        Err(MoveRefusal::NoSuchParent)
    );
    assert_eq!(
        validate_move(&tree, "ghost", "m"),
        Err(MoveRefusal::NoSuchNode)
    );
    assert_eq!(
        validate_move(&tree, "n2", "c1"),
        Ok(()),
        "a note may move into a manuscript"
    );
    assert_eq!(
        validate_move(&tree, "s1", NOTES_ROOT),
        Ok(()),
        "and a scene out of one"
    );
    assert_eq!(
        validate_move(&tree, "s1", TRASH_ROOT),
        Err(MoveRefusal::IntoTrash)
    );

    let mut records = sample();
    set_loc(&mut records, "c2", loc(TRASH_ROOT, "V", 3, "x"));
    let tree = materialize(records);
    assert_eq!(
        validate_move(&tree, "n2", "s1"),
        Err(MoveRefusal::ParentDeleted)
    );
    assert_eq!(
        validate_move(&tree, "s1", "c1"),
        Ok(()),
        "moving a deleted node out restores it"
    );
}

#[test]
fn validate_move_refuses_a_tree_deeper_than_the_cap() {
    let mut records = vec![node("k1", loc(NOTES_ROOT, "V", 1, "x"))];
    for i in 2..=MAX_DEPTH {
        records.push(node(
            &format!("k{i}"),
            loc(&format!("k{}", i - 1), "V", 1, "x"),
        ));
    }
    records.push(node("leaf", loc(NOTES_ROOT, "W", 1, "x")));
    records.push(node("twig", loc(NOTES_ROOT, "X", 1, "x")));
    records.push(node("twig2", loc("twig", "V", 1, "x")));
    let tree = materialize(records);
    let bottom = format!("k{MAX_DEPTH}");
    assert_eq!(tree.level(&bottom), Some(MAX_DEPTH));
    assert_eq!(
        validate_move(&tree, "leaf", &bottom),
        Err(MoveRefusal::TooDeep)
    );
    let above = format!("k{}", MAX_DEPTH - 1);
    assert_eq!(validate_move(&tree, "leaf", &above), Ok(()));
    assert_eq!(
        validate_move(&tree, "twig", &above),
        Err(MoveRefusal::TooDeep),
        "its subtree counts"
    );
}

#[test]
fn plan_insert_places_a_node_at_an_index_without_touching_neighbours() {
    let tree = materialize(sample());
    let salt = Salt::from_actor("abc123");
    let k = tree
        .plan_insert("m", 1, &NodeId::from("new"), &salt)
        .unwrap();
    assert!(key("V") < k && k < key("W"));
    assert!(k.as_str().ends_with("abc123"));
    // Two writers at the same index never produce the same key.
    let other = tree
        .plan_insert("m", 1, &NodeId::from("new2"), &Salt::from_actor("def456"))
        .unwrap();
    assert_ne!(k, other);
}

#[test]
fn plan_insert_between_tied_keys_goes_after_the_tie() {
    let tree = materialize(vec![
        manuscript("m"),
        node("a", loc("m", "V", 1, "x")),
        node("b", loc("m", "V", 1, "y")),
        node("c", loc("m", "X", 1, "y")),
    ]);
    let k = tree
        .plan_insert("m", 1, &NodeId::from("new"), &Salt::from_actor("abc"))
        .unwrap();
    assert!(key("V") < k && k < key("X"), "{k}");
}

#[test]
fn loc_json_round_trips_and_tolerates_unknown_fields() {
    let l = Loc {
        prev: Some(Prev {
            parent: "m".into(),
            pos: key("W"),
        }),
        ..loc("c2", "X", 5, "x")
    };
    let json = l.to_json();
    assert_eq!(
        json,
        r#"{"parent":"c2","pos":"X","stamp":{"counter":5,"actor":"x"},"prev":{"parent":"m","pos":"W"}}"#
    );
    assert_eq!(Loc::from_json(&json), Some(l));
    let first = r#"{"parent":"m","pos":"V","stamp":{"counter":1,"actor":"a"},"later":true}"#;
    assert_eq!(Loc::from_json(first).unwrap().prev, None);
    assert_eq!(
        Loc::from_json(r#"{"parent":"m","pos":"V0","stamp":{"counter":1,"actor":"a"}}"#),
        None
    );
}

#[test]
fn the_latest_loc_is_the_highest_stamp() {
    let a = loc("x", "V", 3, "b").to_json();
    let b = loc("y", "V", 3, "c").to_json();
    let c = loc("z", "V", 2, "z").to_json();
    let want = LocRead::Readable(loc("y", "V", 3, "c"));
    assert_eq!(Loc::read([a.as_str(), b.as_str(), c.as_str()]), want);
    assert_eq!(Loc::read([c.as_str(), b.as_str(), a.as_str()]), want);
}

#[test]
fn stamps_count_past_everything_seen() {
    let seen = [stamp(3, "a"), stamp(7, "b")];
    assert_eq!(Stamp::next(&seen, "me"), stamp(8, "me"));
    assert_eq!(Stamp::next(&[], "me"), stamp(1, "me"));
    assert_eq!(
        Stamp::next(&[stamp(u64::MAX, "x")], "me").counter,
        MAX_COUNTER,
        "saturates instead of overflowing"
    );
    assert_eq!(next_counter(MAX_COUNTER), MAX_COUNTER);
}

#[test]
fn roles_come_from_the_level_stack() {
    let levels = vec![
        "Part".to_string(),
        "Chapter".to_string(),
        "Scene".to_string(),
    ];
    assert_eq!(default_role(&levels, 0), None);
    assert_eq!(default_role(&levels, 1), Some(Role("Part".into())));
    assert_eq!(default_role(&levels, 3), Some(Role("Scene".into())));
    assert_eq!(default_role(&levels, 7), Some(Role("Scene".into())));
    assert_eq!(default_role(&[], 1), None);
}
