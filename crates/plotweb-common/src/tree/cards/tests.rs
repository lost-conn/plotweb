use super::*;
use crate::tree::{
    AgentEdit, AgentRefusal, Loc, MANUSCRIPTS_ROOT, NOTES_ROOT, NodeRecord, PosKey, Role, Stamp,
    TRASH_ROOT, agent_may, materialize,
};
use crate::{RelativeTime, TimePoint, TimeSpan};

fn loc(parent: &str, pos: &str) -> Loc {
    Loc {
        parent: parent.into(),
        pos: PosKey::parse(pos).unwrap(),
        stamp: Stamp { counter: 1, actor: "seed".into() },
        prev: None,
    }
}

fn manuscript(id: &str, pos: &str) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Manuscript);
    r.title = id.to_uppercase();
    r.loc = Some(loc(MANUSCRIPTS_ROOT, pos));
    r
}

fn note(id: &str, parent: &str, pos: &str) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Node);
    r.title = id.to_uppercase();
    r.loc = Some(loc(parent, pos));
    r
}

fn scene(id: &str, parent: &str, pos: &str) -> NodeRecord {
    let mut r = note(id, parent, pos);
    r.role = Some(Role("Scene".into()));
    r
}

fn with_pov(mut r: NodeRecord, pov: &str) -> NodeRecord {
    r.card.pov = Some(pov.into());
    r
}

fn with_cast(mut r: NodeRecord, member: &str, order: u64) -> NodeRecord {
    r.card.cast.insert(member.into(), order);
    r
}

fn ids(list: &[NodeId]) -> Vec<&str> {
    list.iter().map(NodeId::as_str).collect()
}

/// Two manuscripts and the notes "ines" (a character) and "flats" (a place):
///
/// ```text
/// road            manuscript (first)
///   ch1           chapter, POV ines
///     s1          scene, ines in the cast
///     s2          scene, excluded, POV ines
///   ch2           chapter, setting flats, ines in the cast
/// tide            manuscript (second)
///   t1            chapter, POV ines
/// notes:  ines, flats, cut (a cut scene, POV ines), plain (a note naming nobody)
/// trash:  gone (a scene, POV ines)
/// ```
fn book() -> Tree {
    let mut ch1 = with_pov(scene("ch1", "road", "V"), "ines");
    ch1.role = Some(Role("Chapter".into()));
    let mut s2 = with_pov(scene("s2", "ch1", "W"), "ines");
    s2.excluded = true;
    let mut ch2 = with_cast(scene("ch2", "road", "W"), "ines", 9);
    ch2.card.setting = Some("flats".into());
    let mut gone = with_pov(scene("gone", TRASH_ROOT, "V"), "ines");
    gone.took = Some([NodeId::from("gone")].into());
    materialize(vec![
        manuscript("road", "V"),
        manuscript("tide", "W"),
        ch1,
        with_cast(scene("s1", "ch1", "V"), "ines", 4),
        s2,
        ch2,
        with_pov(scene("t1", "tide", "V"), "ines"),
        note("ines", NOTES_ROOT, "V"),
        note("flats", NOTES_ROOT, "W"),
        with_pov(scene("cut", NOTES_ROOT, "X"), "ines"),
        note("plain", NOTES_ROOT, "Y"),
        gone,
    ])
}

#[test]
fn appears_in_groups_by_manuscript_in_reading_order_then_cut_scenes() {
    let tree = book();
    let found = appears_in(&tree, "ines");
    let got: Vec<(&str, Option<&str>, Appearance, bool)> = found
        .entries
        .iter()
        .map(|a| (a.scene.as_str(), a.manuscript.as_ref().map(NodeId::as_str), a.how, a.unread))
        .collect();
    assert_eq!(
        got,
        [
            ("ch1", Some("road"), Appearance::Pov, false),
            ("s1", Some("road"), Appearance::With, false),
            ("s2", Some("road"), Appearance::Pov, true),
            ("ch2", Some("road"), Appearance::With, false),
            ("t1", Some("tide"), Appearance::Pov, false),
            ("cut", None, Appearance::Pov, true),
        ],
        "never the trash; excluded in place, cut scenes last"
    );
    // Counted: what a reader of a manuscript meets.
    assert_eq!((found.scenes, found.pov), (4, 2));

    let flats = appears_in(&tree, "flats");
    assert_eq!(flats.entries.len(), 1);
    assert_eq!(flats.entries[0].how, Appearance::Setting);
    assert_eq!(appears_in(&tree, "plain"), AppearsIn::default());
}

#[test]
fn appearances_answers_appears_in_for_every_node_at_once() {
    let mut s = with_cast(with_pov(scene("s", "road", "X"), "x"), "x", 1);
    s.card.setting = Some("flats".into());
    s.card.cast.insert("ghost".into(), 2); // a member the tree does not have
    let mut nodes = vec![s, note("x", NOTES_ROOT, "Z")];
    nodes.extend(book().nodes().map(|n| n.record.clone()));
    let tree = materialize(nodes);
    let all = appearances(&tree);
    for id in ["ines", "flats", "x", "ghost", "plain", "ch1", "road", "nope"] {
        assert_eq!(
            all.get(id).cloned().unwrap_or_default(),
            appears_in(&tree, id),
            "{id}"
        );
    }
    // Only nodes some live card names have an entry.
    let named: Vec<&str> = all.keys().map(NodeId::as_str).collect();
    assert_eq!(named, ["flats", "ghost", "ines", "x"]);
}

#[test]
fn a_note_named_twice_on_a_card_is_listed_once_as_the_first_of_pov_setting_with() {
    let mut s = with_cast(with_pov(scene("s", "m", "V"), "x"), "x", 1);
    s.card.setting = Some("x".into());
    let tree = materialize(vec![manuscript("m", "V"), s, note("x", NOTES_ROOT, "V")]);
    let found = appears_in(&tree, "x");
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].how, Appearance::Pov);
    assert_eq!((found.scenes, found.pov), (1, 1));
    // A role-less node's stored card is not a card (Q1): it is listed nowhere.
    let mut plain = with_pov(note("n", "m", "W"), "x");
    plain.excluded = true;
    let tree = materialize(vec![manuscript("m", "V"), plain, note("x", NOTES_ROOT, "V")]);
    assert!(appears_in(&tree, "x").entries.is_empty());
}

#[test]
fn cast_is_listed_in_the_order_it_was_added_then_by_title_then_id() {
    let mut s = scene("s", "m", "V");
    for (member, order) in [("zed", 3), ("amy", 7), ("bob", 3), ("old", u64::MAX)] {
        s.card.cast.insert(member.into(), order);
    }
    let mut zed = note("zed", NOTES_ROOT, "V");
    zed.title = "Able".into();
    let tree = materialize(vec![manuscript("m", "V"), s, zed, note("bob", NOTES_ROOT, "W")]);
    let card = &tree.record("s").unwrap().card;
    // zed and bob tie on 3: by title ("Able" < "BOB"); an unreadable order sorts last.
    assert_eq!(ids(&card.cast_in_order(&tree)), ["zed", "bob", "amy", "old"]);
    assert!(!card.is_empty() && Card::default().is_empty());
}

#[test]
fn which_nodes_have_a_card() {
    let tree = book();
    for id in ["ch1", "s1", "s2", "ch2", "t1", "cut", "gone"] {
        assert!(has_card(&tree, id), "{id}");
    }
    for id in ["road", "ines", "plain", "nope"] {
        assert!(!has_card(&tree, id), "{id}");
    }
}

#[test]
fn the_agent_may_not_write_a_card_nor_a_scenes_time() {
    let tree = book();
    for id in ["ch1", "s2", "cut", "gone"] {
        assert_eq!(agent_may(&tree, AgentEdit::SetFacets { node: id }), Err(AgentRefusal::Card(id.into())));
    }
    for id in ["ch1", "ines", "plain"] {
        assert_eq!(agent_may(&tree, AgentEdit::SetCard { node: id }), Err(AgentRefusal::Card(id.into())));
    }
    assert_eq!(agent_may(&tree, AgentEdit::SetFacets { node: "ines" }), Ok(()));
}

fn dated(mut r: NodeRecord, tick: i64) -> NodeRecord {
    r.facets.span = Some(TimeSpan::at(TimePoint { tick, precision: 0 }));
    r
}

#[test]
fn scenes_during_an_event_are_listed_by_date_then_the_ones_placed_during_it() {
    let during = |mut r: NodeRecord, event: &str| {
        r.facets.relative = Some(RelativeTime { relation: TimeRelation::During, note_id: event.into() });
        r
    };
    let mut excluded = dated(scene("ex", "m", "X"), 15);
    excluded.excluded = true;
    let tree = materialize(vec![
        manuscript("m", "V"),
        dated(scene("late", "m", "V"), 20),
        dated(scene("early", "m", "W"), 10),
        excluded,
        dated(scene("outside", "m", "Y"), 99),
        during(scene("vague", "m", "Z"), "siege"),
        dated(note("siege", NOTES_ROOT, "V"), 10),
        dated(scene("cut", NOTES_ROOT, "W"), 12),
    ]);
    assert_eq!(ids(&during_event(&tree, "siege", Some((10, 30)))), ["early", "late", "vague"]);
    // Not drawn: only the scenes placed during it.
    assert_eq!(ids(&during_event(&tree, "siege", None)), ["vague"]);
}

#[test]
fn the_status_list_is_the_stored_one_or_the_starting_one() {
    let keys = |l: Vec<Status>| l.into_iter().map(|s| s.key).collect::<Vec<_>>();
    assert_eq!(keys(statuses_from_json(None)), ["idea", "draft", "revised"]);
    assert_eq!(keys(statuses_from_json(Some("not json"))), ["idea", "draft", "revised"]);
    let stored = r#"[{"key":"outline","label":"Outline"},{"key":"final","label":"Final"}]"#;
    assert_eq!(keys(statuses_from_json(Some(stored))), ["outline", "final"]);
}

// ── The status list (P8d) ────────────────────────────────────────────────────

fn st(key: &str, label: &str) -> Status {
    Status { key: key.into(), label: label.into() }
}

fn json(list: &[Status]) -> String {
    serde_json::to_string(list).unwrap()
}

fn keys_of(l: &[Status]) -> Vec<&str> {
    l.iter().map(|s| s.key.as_str()).collect()
}

#[test]
fn one_stored_value_reads_as_itself_and_none_as_the_starting_list() {
    let list = vec![st("outline", "Outline"), st("final", "Final")];
    assert_eq!(statuses_from_values(&[json(&list)]), list);
    assert_eq!(keys_of(&statuses_from_values::<&str>(&[])), ["idea", "draft", "revised"]);
    assert_eq!(keys_of(&statuses_from_values(&["not json"])), ["idea", "draft", "revised"]);
    // A value that does not read is skipped, the next one read.
    assert_eq!(statuses_from_values(&["not json".to_string(), json(&list)]), list);
}

/// Two devices each add a status to the list offline: the register keeps one value,
/// but the list read from both values has both entries, each where its device put it.
#[test]
fn concurrent_additions_both_land_in_place() {
    let winner = vec![st("idea", "idea"), st("draft", "draft"), st("beta", "With betas"), st("revised", "revised")];
    let loser = vec![st("idea", "idea"), st("draft", "draft"), st("revised", "revised"), st("final", "Final")];
    let read = statuses_from_values(&[json(&winner), json(&loser)]);
    assert_eq!(keys_of(&read), ["idea", "draft", "beta", "revised", "final"]);
    // Read in the other order (the other device winning) both are there too.
    let other = statuses_from_values(&[json(&loser), json(&winner)]);
    assert_eq!(keys_of(&other), ["idea", "draft", "beta", "revised", "final"]);
}

#[test]
fn a_concurrent_label_change_reads_as_the_winners_and_a_removal_comes_back() {
    let winner = vec![st("idea", "Sketch"), st("draft", "draft")];
    let loser = vec![st("idea", "Idea!"), st("draft", "draft"), st("revised", "revised")];
    let read = statuses_from_values(&[json(&winner), json(&loser)]);
    assert_eq!(read, vec![st("idea", "Sketch"), st("draft", "draft"), st("revised", "revised")]);
    // An entry before every shared one goes first.
    let read = statuses_from_values(&[json(&[st("b", "b")]), json(&[st("a", "a"), st("b", "b")])]);
    assert_eq!(keys_of(&read), ["a", "b"]);
}

#[test]
fn a_status_list_is_checked_for_key_length_emptiness_and_duplicates() {
    assert!(check_status_list(&[st("idea", ""), st("draft", "draft")]).is_ok(), "labels are free");
    assert!(check_status_list(&[]).is_ok());
    assert!(check_status_list(&[st("", "x")]).is_err());
    assert!(check_status_list(&[st(&"k".repeat(32), "x")]).is_ok());
    assert!(check_status_list(&[st(&"k".repeat(33), "x")]).is_err());
    assert!(check_status_list(&[st("a", "x"), st("a", "y")]).is_err());
}

#[test]
fn a_new_status_key_is_the_label_made_a_short_word_and_never_one_the_list_has() {
    assert_eq!(status_key("With beta readers", &[]), "with-beta-readers");
    assert_eq!(status_key("  Draft #2!  ", &[]), "draft-2");
    assert_eq!(status_key("Révisé", &[]), "révisé");
    assert_eq!(status_key("!!!", &[]), "status");
    let long = status_key(&"word ".repeat(20), &[]);
    assert!(long.len() <= MAX_STATUS_LEN && !long.ends_with('-'), "{long}");
    // Multi-byte letters are never cut in half.
    let wide = status_key(&"é".repeat(40), &[]);
    assert!(wide.len() <= MAX_STATUS_LEN && wide.chars().all(|c| c == 'é'));
    let taken = vec![st("draft", "Draft"), st("draft-2", "Draft again")];
    assert_eq!(status_key("Draft", &taken), "draft-3");
    let full = vec![st(&"x".repeat(32), "x")];
    let next = status_key(&"x".repeat(40), &full);
    assert!(next.len() <= MAX_STATUS_LEN && next.ends_with("-2"), "{next}");
    assert!(check_status_list(&[full[0].clone(), st(&next, "y")]).is_ok());
}

#[test]
fn a_rescue_carries_this_devices_list_edits_onto_the_servers() {
    let base = vec![st("idea", "idea"), st("draft", "draft"), st("revised", "revised")];
    // Here: renamed draft, removed revised, added final after draft.
    let ours = vec![st("idea", "idea"), st("draft", "First draft"), st("final", "Final")];
    // There: added beta at the end, renamed idea.
    let theirs = vec![st("idea", "Sketch"), st("draft", "draft"), st("revised", "revised"), st("beta", "Beta")];
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert_eq!(out, vec![st("idea", "Sketch"), st("draft", "First draft"), st("final", "Final"), st("beta", "Beta")]);
    assert!(conflicts.is_empty());
    // Both renamed one status: theirs is kept, and said.
    let theirs = vec![st("idea", "idea"), st("draft", "Rough"), st("revised", "revised")];
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert_eq!(out[1], st("draft", "Rough"));
    assert_eq!(conflicts, [ListConflict::Renamed { ours: "First draft".into() }]);
    // A status removed here that they renamed meanwhile stays, and is said.
    let theirs = vec![st("idea", "idea"), st("draft", "draft"), st("revised", "Polished")];
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert!(out.iter().any(|s| s.key == "revised"));
    assert_eq!(conflicts, [ListConflict::RemovedHereRenamedThere { theirs: "Polished".into() }]);
    // A status renamed here that they removed stays removed, and is said.
    let theirs = vec![st("idea", "idea"), st("revised", "revised")];
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert!(!out.iter().any(|s| s.key == "draft"));
    assert_eq!(conflicts, [ListConflict::RenamedHereRemovedThere { ours: "First draft".into() }]);
}

#[test]
fn a_rescue_carries_a_reorder_made_here_and_names_one_it_cannot() {
    let base = vec![st("a", "A"), st("b", "B"), st("c", "C")];
    // Reordered here; untouched there: our order.
    let ours = vec![st("c", "C"), st("a", "A"), st("b", "B")];
    let (out, conflicts) = carry_status_list(&base, &ours, &base);
    assert_eq!(out, ours);
    assert!(conflicts.is_empty());
    // With an entry added there: it keeps its place after its neighbour.
    let theirs = vec![st("a", "A"), st("x", "X"), st("b", "B"), st("c", "C")];
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert_eq!(out, vec![st("c", "C"), st("a", "A"), st("x", "X"), st("b", "B")]);
    assert!(conflicts.is_empty());
    // Reordered there only: theirs, as it is.
    let theirs = vec![st("b", "B"), st("a", "A"), st("c", "C")];
    let (out, conflicts) = carry_status_list(&base, &base, &theirs);
    assert_eq!((out, conflicts), (theirs.clone(), vec![]));
    // Both reordered, differently: theirs is kept, and said.
    let (out, conflicts) = carry_status_list(&base, &ours, &theirs);
    assert_eq!(out, theirs);
    assert_eq!(conflicts, [ListConflict::Order]);
    // Both made the same reorder: nothing to say.
    let (out, conflicts) = carry_status_list(&base, &ours, &ours);
    assert_eq!((out, conflicts), (ours.clone(), vec![]));
}
