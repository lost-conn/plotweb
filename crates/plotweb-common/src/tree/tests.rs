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

// ── Reading a manuscript, and the agent rule (P5) ────────────────────────────

fn levels(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn with_body(mut r: NodeRecord, body: &str) -> NodeRecord {
    r.body = Some(body.to_string());
    r
}

fn with_role(mut r: NodeRecord, role: &str) -> NodeRecord {
    r.role = Some(Role(role.into()));
    r
}

fn section_ids(tree: &Tree, root: &str, lv: &[String]) -> Vec<(String, usize, usize, bool)> {
    tree.sections(root, lv)
        .into_iter()
        .map(|s| (s.id.0, s.depth, s.heading, s.has_body))
        .collect()
}

/// A migrated book: chapters with `chapter:` bodies and role "Chapter", one level.
fn flat_book() -> Vec<NodeRecord> {
    vec![
        manuscript("m"),
        with_role(with_body(node("c1", loc("m", "V", 1, "seed")), "chapter:c1"), "Chapter"),
        with_role(with_body(node("c2", loc("m", "W", 1, "seed")), "chapter:c2"), "Chapter"),
        with_role(with_body(node("c3", loc("m", "X", 1, "seed")), "chapter:c3"), "Chapter"),
        with_body(node("n1", loc(NOTES_ROOT, "V", 1, "seed")), "note:n1"),
    ]
}

#[test]
fn a_flat_book_reads_as_its_chapters_in_order_at_level_one() {
    let tree = materialize(flat_book());
    let got = section_ids(&tree, "m", &levels(&["Chapter"]));
    assert_eq!(
        got,
        [
            ("c1".to_string(), 1, 1, true),
            ("c2".to_string(), 1, 1, true),
            ("c3".to_string(), 1, 1, true),
        ]
    );
    // Exactly the manuscript's children: what the chapter list always showed.
    let children: Vec<String> = tree.children("m").iter().map(|c| c.0.clone()).collect();
    let from_sections: Vec<String> = got.into_iter().map(|s| s.0).collect();
    assert_eq!(children, from_sections);
}

#[test]
fn sections_walk_title_body_children_and_take_headings_from_roles() {
    let lv = levels(&["Part", "Chapter", "Scene"]);
    let mut records = vec![
        manuscript("m"),
        // A part with no body, holding two chapters; the first has scenes.
        with_role(node("p1", loc("m", "V", 1, "s")), "Part"),
        with_role(with_body(node("c1", loc("p1", "V", 1, "s")), "chapter:c1"), "Chapter"),
        with_role(with_body(node("s1", loc("c1", "V", 1, "s")), "node:s1"), "Scene"),
        with_role(with_body(node("s2", loc("c1", "W", 1, "s")), "node:s2"), "Scene"),
        with_role(with_body(node("c2", loc("p1", "W", 1, "s")), "node:c2"), "Chapter"),
        // A chapter moved straight under the root keeps its role, so its heading.
        with_role(with_body(node("c3", loc("m", "W", 1, "s")), "chapter:c3"), "Chapter"),
        // No role at all: the depth decides.
        with_body(node("x", loc("c3", "V", 1, "s")), "node:x"),
    ];
    // The root has a body of its own: a section at depth 0, no heading.
    records[0].body = Some("node:front".into());
    let tree = materialize(records);
    assert_eq!(
        section_ids(&tree, "m", &lv),
        [
            ("m".to_string(), 0, 0, true),
            ("p1".to_string(), 1, 1, false),
            ("c1".to_string(), 2, 2, true),
            ("s1".to_string(), 3, 3, true),
            ("s2".to_string(), 3, 3, true),
            ("c2".to_string(), 2, 2, true),
            ("c3".to_string(), 1, 2, true),
            ("x".to_string(), 2, 2, true),
        ]
    );
}

#[test]
fn excluded_trashed_and_recovered_nodes_are_never_sections() {
    let lv = levels(&["Chapter", "Scene"]);
    let mut records = flat_book();
    // An excluded chapter-local note under c1, with a child of its own.
    let mut local = with_body(node("local", loc("c1", "V", 1, "s")), "note:local");
    local.excluded = true;
    records.push(local);
    records.push(with_body(node("under-local", loc("local", "V", 1, "s")), "node:ul"));
    // c2 excluded whole (parked), with a scene.
    records.iter_mut().find(|r| r.id.as_str() == "c2").unwrap().excluded = true;
    records.push(with_body(node("s2", loc("c2", "V", 1, "s")), "node:s2"));
    // c3 deleted, with its scene.
    records.push(with_body(node("s3", loc("c3", "V", 1, "s")), "node:s3"));
    delete(&mut records, "c3", 4, "x", &["c3", "s3"]);
    // An orphan whose parent was never written, and one rescued from the trash.
    records.push(with_body(node("orphan", loc("ghost", "V", 2, "y")), "node:o"));
    records.push(with_body(node("late", loc("c3", "W", 3, "y")), "node:late"));
    let tree = materialize(records);
    assert!(tree.is_recovered("orphan") && tree.is_recovered("late"));
    assert_eq!(section_ids(&tree, "m", &lv), [("c1".to_string(), 1, 1, true)]);
    // Notes and the trash are not manuscripts.
    assert!(tree.sections(NOTES_ROOT, &lv).is_empty());
    assert!(tree.sections("n1", &lv).is_empty());
    assert!(tree.sections("c3", &lv).is_empty());
}

#[test]
fn heading_levels_follow_the_role_then_the_depth() {
    let lv = levels(&["Part", "Chapter", "Scene"]);
    let role = |s: &str| Role(s.into());
    assert_eq!(heading_level(&lv, Some(&role("Part")), 3), 1);
    assert_eq!(heading_level(&lv, Some(&role("Scene")), 1), 3);
    assert_eq!(heading_level(&lv, Some(&role("Interlude")), 2), 2);
    assert_eq!(heading_level(&lv, None, 4), 4);
    assert_eq!(heading_level(&lv, Some(&role("Part")), 0), 0, "the root has no heading");
    assert_eq!(heading_level(&[], None, 1), 1);
}

fn agent_tree() -> Tree {
    let mut records = flat_book();
    records.push(with_body(node("n2", loc("n1", "V", 1, "s")), "note:n2"));
    let mut local = with_body(node("local", loc("c1", "V", 1, "s")), "note:local");
    local.excluded = true;
    records.push(local);
    records.push(with_body(node("in-local", loc("local", "V", 1, "s")), "note:il"));
    records.push(with_body(node("s1", loc("c2", "V", 1, "s")), "node:s1"));
    records.push(with_body(node("orphan", loc("ghost", "V", 2, "y")), "node:o"));
    // A scene cut to the notes, and one excluded where it stands.
    records.push(with_role(with_body(node("cut", loc(NOTES_ROOT, "X", 1, "s")), "node:cut"), "Scene"));
    let mut aside = with_role(with_body(node("aside", loc("c1", "W", 1, "s")), "node:aside"), "Scene");
    aside.excluded = true;
    records.push(aside);
    materialize(records)
}

#[test]
fn an_agent_may_organise_notes() {
    let tree = agent_tree();
    for edit in [
        AgentEdit::Create { parent: NOTES_ROOT },
        AgentEdit::Create { parent: "n1" },
        AgentEdit::Rename { node: "n1" },
        AgentEdit::WriteBody { node: "n2" },
        AgentEdit::Move { node: "n2", parent: NOTES_ROOT },
        AgentEdit::Move { node: "n1", parent: "orphan" },
        AgentEdit::SetFacets { node: "n2" },
        // Excluded nodes inside a manuscript are notes to a reader.
        AgentEdit::Rename { node: "local" },
        AgentEdit::WriteBody { node: "in-local" },
        AgentEdit::Create { parent: "local" },
        AgentEdit::Move { node: "n2", parent: "local" },
        AgentEdit::Move { node: "local", parent: NOTES_ROOT },
        AgentEdit::Move { node: "local", parent: "c2" },
        // A recovered orphan is not included.
        AgentEdit::Rename { node: "orphan" },
        // Facets are planning data even on an included node without a role.
        AgentEdit::SetFacets { node: "s1" },
        AgentEdit::SetFacets { node: "local" },
    ] {
        assert_eq!(agent_may(&tree, edit), Ok(()), "{edit:?}");
    }
}

#[test]
fn an_agent_may_not_touch_anything_a_reader_sees() {
    let tree = agent_tree();
    let included = |id: &str| AgentRefusal::Included(id.to_string());
    let changes = |id: &str| AgentRefusal::ChangesManuscript(id.to_string());
    for (edit, why) in [
        // Titles, bodies and places of included nodes.
        (AgentEdit::Rename { node: "c1" }, included("c1")),
        (AgentEdit::Rename { node: "s1" }, included("s1")),
        (AgentEdit::Rename { node: "m" }, included("m")),
        (AgentEdit::WriteBody { node: "c2" }, included("c2")),
        (AgentEdit::WriteBody { node: "s1" }, included("s1")),
        (AgentEdit::WriteBody { node: "m" }, included("m")),
        // A scene no reader sees is still prose; the root and unknown nodes fail closed.
        (AgentEdit::WriteBody { node: "cut" }, AgentRefusal::SceneText("cut".into())),
        (AgentEdit::WriteBody { node: "aside" }, AgentRefusal::SceneText("aside".into())),
        (AgentEdit::WriteBody { node: "nope" }, AgentRefusal::NoSuchNode("nope".into())),
        (AgentEdit::WriteBody { node: NOTES_ROOT }, AgentRefusal::NoSuchNode(NOTES_ROOT.into())),
        (AgentEdit::Move { node: "c1", parent: "m" }, included("c1")),
        (AgentEdit::Move { node: "s1", parent: "c1" }, included("s1")),
        (AgentEdit::Move { node: "c2", parent: NOTES_ROOT }, included("c2")),
        // Becoming included.
        (AgentEdit::Move { node: "n2", parent: "m" }, changes("n2")),
        (AgentEdit::Move { node: "n1", parent: "c1" }, changes("n1")),
        (AgentEdit::Move { node: "in-local", parent: "c1" }, changes("in-local")),
        (AgentEdit::Move { node: "orphan", parent: "s1" }, changes("orphan")),
        (AgentEdit::Create { parent: "m" }, changes("a new node")),
        (AgentEdit::Create { parent: "c1" }, changes("a new node")),
        // Excluding or including anything.
        (AgentEdit::SetExcluded { node: "n1" }, AgentRefusal::Exclusion("n1".into())),
        (AgentEdit::SetExcluded { node: "local" }, AgentRefusal::Exclusion("local".into())),
        (AgentEdit::SetExcluded { node: "c1" }, AgentRefusal::Exclusion("c1".into())),
        // Unknown nodes and the virtual manuscripts root fail closed.
        (AgentEdit::Rename { node: "nope" }, AgentRefusal::NoSuchNode("nope".into())),
        (AgentEdit::Move { node: "n1", parent: "nope" }, AgentRefusal::NoSuchNode("nope".into())),
        (AgentEdit::Move { node: "n1", parent: MANUSCRIPTS_ROOT }, changes("n1")),
        // An excluded node too: nothing but a manuscript root goes there.
        (AgentEdit::Move { node: "local", parent: MANUSCRIPTS_ROOT }, changes("local")),
        (
            AgentEdit::Create { parent: MANUSCRIPTS_ROOT },
            AgentRefusal::NoSuchNode(MANUSCRIPTS_ROOT.into()),
        ),
        // P8: a scene card is read only to the agent, on every node, and so are the
        // facets of a node with a role (its span and relative are the card's When).
        (AgentEdit::SetFacets { node: "c1" }, AgentRefusal::Card("c1".into())),
        (AgentEdit::SetCard { node: "c1" }, AgentRefusal::Card("c1".into())),
        (AgentEdit::SetCard { node: "s1" }, AgentRefusal::Card("s1".into())),
        (AgentEdit::SetCard { node: "n1" }, AgentRefusal::Card("n1".into())),
        (AgentEdit::SetCard { node: "local" }, AgentRefusal::Card("local".into())),
        (AgentEdit::SetCard { node: "m" }, AgentRefusal::Card("m".into())),
        (AgentEdit::SetCard { node: "nope" }, AgentRefusal::NoSuchNode("nope".into())),
    ] {
        assert_eq!(agent_may(&tree, edit), Err(why), "{edit:?}");
    }
}
