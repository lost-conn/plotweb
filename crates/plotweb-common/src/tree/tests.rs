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

#[test]
fn a_move_into_a_deleted_subtree_is_recovered_to_notes() {
    // n2 moved under s1 while another device deleted c2 and s1.
    let mut records: Vec<NodeRecord> = sample()
        .into_iter()
        .filter(|r| r.id.as_str() != "c2" && r.id.as_str() != "s1")
        .collect();
    records
        .iter_mut()
        .find(|r| r.id.as_str() == "n2")
        .unwrap()
        .loc = Some(loc("s1", "V", 4, "x"));
    let tree = materialize(records);
    assert_eq!(tree.parent("n2").map(NodeId::as_str), Some(NOTES_ROOT));
    assert_eq!(tree.recovered().get("n2"), Some(&Recovery::ParentMissing));
    assert!(!tree.included("n2"));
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
}

#[test]
fn plan_insert_places_a_node_at_an_index() {
    let tree = materialize(sample());
    let plan = tree.plan_insert("m", 1, &NodeId::from("new"));
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].0.as_str(), "new");
    assert!(key("V") < plan[0].1 && plan[0].1 < key("W"));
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
    let a = loc("x", "V", 3, "b");
    let b = loc("y", "V", 3, "c");
    let c = loc("z", "V", 2, "z");
    assert_eq!(
        Loc::latest([a.clone(), b.clone(), c.clone()]),
        Some(b.clone())
    );
    assert_eq!(Loc::latest([c, b.clone(), a]), Some(b));
}

#[test]
fn stamps_count_past_everything_seen() {
    let seen = [stamp(3, "a"), stamp(7, "b")];
    assert_eq!(Stamp::next(&seen, "me"), stamp(8, "me"));
    assert_eq!(Stamp::next(&[], "me"), stamp(1, "me"));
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
