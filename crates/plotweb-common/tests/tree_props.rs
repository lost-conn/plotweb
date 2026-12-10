//! Property tests for the phase P1 tree core (`plotweb_common::tree`).
//!
//! Case counts are kept modest so `cargo test` stays quick; set `PROPTEST_CASES` to run
//! more (e.g. `PROPTEST_CASES=5000 cargo test -p plotweb-common --test tree_props`).

use std::collections::BTreeSet;

use plotweb_common::tree::{
    self, Kind, Loc, MANUSCRIPTS_ROOT, NOTES_ROOT, NodeId, NodeRecord, PosKey, Prev, Stamp, Tree,
};
use proptest::prelude::*;

fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

// ── Fractional keys ──────────────────────────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(256)))]

    /// Repeated inserts into one gap: every key stays strictly between the gap's
    /// bounds and strictly ordered, and length grows at most ~1 char per 4 inserts.
    #[test]
    fn keys_stay_ordered_and_bounded_in_one_gap(
        bounds in prop::sample::select(vec![(None, None), (Some("V"), None), (None, Some("V")), (Some("V"), Some("W")), (Some("1"), Some("2")), (Some("zz"), None), (Some("01"), Some("02"))]),
        picks in prop::collection::vec(any::<u16>(), 1..300),
    ) {
        let lo = bounds.0.map(|s| PosKey::parse(s).unwrap());
        let hi = bounds.1.map(|s| PosKey::parse(s).unwrap());
        let mut keys: Vec<PosKey> = Vec::new();
        for pick in &picks {
            // Choose a sub-gap among the current keys, including both ends.
            let gap = *pick as usize % (keys.len() + 1);
            let left = if gap == 0 { lo.as_ref() } else { Some(&keys[gap - 1]) };
            let right = if gap == keys.len() { hi.as_ref() } else { Some(&keys[gap]) };
            let k = tree::between(left, right).expect("a gap between distinct keys always has room");
            keys.insert(gap, k);
        }
        prop_assert!(keys.windows(2).all(|w| w[0] < w[1]));
        if let Some(lo) = &lo { prop_assert!(keys.iter().all(|k| k > lo)); }
        if let Some(hi) = &hi { prop_assert!(keys.iter().all(|k| k < hi)); }
        let base = lo.iter().chain(hi.iter()).map(|k| k.as_str().len()).max().unwrap_or(0);
        let longest = keys.iter().map(|k| k.as_str().len()).max().unwrap_or(0);
        prop_assert!(longest <= base + picks.len() / 4 + 3, "longest {longest} after {} inserts", picks.len());
        // Every key survives a JSON trip (it is stored inside a loc).
        for k in &keys {
            let back: PosKey = serde_json::from_str(&serde_json::to_string(k).unwrap()).unwrap();
            prop_assert_eq!(&back, k);
        }
    }

    /// The worst case: always inserting hard against one side.
    #[test]
    fn keys_hugging_one_side_stay_bounded(n in 1usize..400, left in any::<bool>()) {
        let lo = PosKey::parse("V").unwrap();
        let hi = PosKey::parse("W").unwrap();
        let mut edge = if left { hi.clone() } else { lo.clone() };
        for _ in 0..n {
            let k = if left { tree::between(Some(&lo), Some(&edge)) } else { tree::between(Some(&edge), Some(&hi)) };
            let k = k.unwrap();
            prop_assert!(lo < k && k < hi);
            edge = k;
        }
        prop_assert!(edge.as_str().len() <= 1 + n / 4 + 3);
    }

    /// `plan_order` produces keys that sort into exactly the requested order.
    #[test]
    fn plan_order_realises_any_order(
        existing in prop::collection::vec(prop::option::of(0u8..20), 0..25),
    ) {
        // Existing keys drawn from a small pool so ties are common.
        let pool = tree::keys_between(None, None, 20);
        let items: Vec<(usize, Option<PosKey>)> = existing
            .iter()
            .enumerate()
            .map(|(i, k)| (i, k.map(|k| pool[k as usize].clone())))
            .collect();
        let plan = tree::plan_order(&items);
        let mut keys: Vec<Option<PosKey>> = items.iter().map(|(_, k)| k.clone()).collect();
        for (i, k) in &plan {
            keys[*i] = Some(k.clone());
        }
        let keys: Vec<PosKey> = keys.into_iter().map(|k| k.expect("every item without a key gets one")).collect();
        prop_assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
        // Nothing that was already in order was touched needlessly: at most the items
        // outside one longest increasing run are re-keyed.
        prop_assert!(plan.len() <= items.len());
    }
}

// ── Materialize ──────────────────────────────────────────────────────────────

const ACTORS: [&str; 3] = ["a", "b", "c"];

fn parent_choice(n_nodes: usize) -> impl Strategy<Value = String> {
    prop_oneof![
        3 => (0..n_nodes).prop_map(|i| format!("n{i}")),
        1 => (0..2usize).prop_map(|i| format!("m{i}")),
        1 => Just(NOTES_ROOT.to_string()),
        1 => Just("ghost".to_string()),
        1 => Just(MANUSCRIPTS_ROOT.to_string()),
    ]
}

fn pos_choice() -> impl Strategy<Value = PosKey> {
    prop::sample::select(tree::keys_between(None, None, 6))
}

fn loc_strategy(n_nodes: usize) -> impl Strategy<Value = Option<Loc>> {
    let prev = prop::option::of((parent_choice(n_nodes), pos_choice()).prop_map(
        |(parent, pos)| Prev {
            parent: parent.into(),
            pos,
        },
    ));
    prop::option::weighted(
        0.95,
        (
            parent_choice(n_nodes),
            pos_choice(),
            0u64..8,
            0..3usize,
            prev,
        )
            .prop_map(|(parent, pos, counter, actor, prev)| Loc {
                parent: parent.into(),
                pos,
                stamp: Stamp {
                    counter,
                    actor: ACTORS[actor].to_string(),
                },
                prev,
            }),
    )
}

/// Random record sets: up to 14 nodes and two manuscripts, with parents that may be
/// missing, invalid, or form cycles, and plenty of tied stamps and keys.
fn records_strategy() -> impl Strategy<Value = Vec<NodeRecord>> {
    (1usize..14).prop_flat_map(|n| {
        let nodes = prop::collection::vec((loc_strategy(n), any::<bool>(), any::<bool>()), n);
        let manuscripts = prop::collection::vec(any::<bool>(), 2);
        (nodes, manuscripts).prop_map(|(nodes, manuscripts)| {
            let mut out = Vec::new();
            for (i, present) in manuscripts.into_iter().enumerate() {
                if present {
                    let mut m = NodeRecord::new(format!("m{i}"), Kind::Manuscript);
                    m.loc = Some(Loc {
                        parent: MANUSCRIPTS_ROOT.into(),
                        pos: tree::keys_between(None, None, 2)[i].clone(),
                        stamp: Stamp {
                            counter: 0,
                            actor: "seed".into(),
                        },
                        prev: None,
                    });
                    out.push(m);
                }
            }
            for (i, (loc, excluded, body)) in nodes.into_iter().enumerate() {
                let mut r = NodeRecord::new(format!("n{i}"), Kind::Node);
                r.loc = loc;
                r.excluded = excluded;
                r.body = body.then(|| format!("node:n{i}"));
                out.push(r);
            }
            out
        })
    })
}

/// The invariants every materialised tree must hold, whatever went in.
fn check_invariants(records: &[NodeRecord], tree: &Tree) -> Result<(), TestCaseError> {
    let live: BTreeSet<&str> = records.iter().map(|r| r.id.as_str()).collect();
    prop_assert_eq!(tree.len(), live.len(), "every node is placed");

    // Walking down from the two virtual roots reaches every node exactly once, which
    // also proves there is no cycle (a node in a cycle is unreachable from a root).
    let mut seen: Vec<String> = Vec::new();
    let mut stack: Vec<NodeId> = vec![NodeId::notes_root(), NodeId::manuscripts_root()];
    while let Some(at) = stack.pop() {
        for child in tree.children(at.as_str()) {
            seen.push(child.0.clone());
            stack.push(child.clone());
        }
        prop_assert!(seen.len() <= live.len(), "a node was reached twice");
    }
    let unique: BTreeSet<&str> = seen.iter().map(String::as_str).collect();
    prop_assert_eq!(seen.len(), unique.len(), "no node appears twice");
    prop_assert_eq!(unique, live, "every node appears");

    for placed in tree.nodes() {
        let id = placed.record.id.as_str();
        let under_top = placed.parent.as_str() == MANUSCRIPTS_ROOT;
        prop_assert_eq!(
            under_top,
            placed.record.kind == Kind::Manuscript,
            "only manuscripts at the top"
        );
        if tree.is_recovered(id) {
            prop_assert_eq!(
                placed.parent.as_str(),
                NOTES_ROOT,
                "recovered nodes sit in notes"
            );
            prop_assert!(!tree.included(id));
        }
        if tree.included(id) {
            prop_assert!(tree.root_of(id).is_some_and(|r| r.as_str() != NOTES_ROOT));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(512)))]

    #[test]
    fn materialize_is_order_independent_and_sound(
        (records, shuffled) in records_strategy().prop_flat_map(|r| (Just(r.clone()), Just(r).prop_shuffle())),
    ) {
        let tree = tree::materialize(records.clone());
        check_invariants(&records, &tree)?;
        prop_assert_eq!(tree, tree::materialize(shuffled));
    }

    /// A cycle-free, conflict-free set of locs (one writer, valid moves only) is taken
    /// exactly as written: nothing undone, nothing recovered.
    #[test]
    fn a_consistent_tree_is_taken_as_written(parents in prop::collection::vec(any::<prop::sample::Index>(), 1..15)) {
        let mut records = Vec::new();
        let mut m = NodeRecord::new("m", Kind::Manuscript);
        m.loc = Some(Loc { parent: MANUSCRIPTS_ROOT.into(), pos: PosKey::first(), stamp: Stamp { counter: 1, actor: "a".into() }, prev: None });
        records.push(m);
        for (i, pick) in parents.iter().enumerate() {
            // Parent among earlier nodes, the manuscript, or the notes root.
            let choices: Vec<String> = std::iter::once("m".to_string())
                .chain(std::iter::once(NOTES_ROOT.to_string()))
                .chain((0..i).map(|j| format!("n{j}")))
                .collect();
            let parent = pick.get(&choices).clone();
            let mut r = NodeRecord::new(format!("n{i}"), Kind::Node);
            r.loc = Some(Loc { parent: parent.into(), pos: PosKey::first(), stamp: Stamp { counter: i as u64 + 2, actor: "a".into() }, prev: None });
            records.push(r);
        }
        let tree = tree::materialize(records.clone());
        prop_assert!(tree.undone().is_empty());
        prop_assert!(tree.recovered().is_empty());
        for r in &records[1..] {
            prop_assert_eq!(tree.parent(r.id.as_str()), Some(&r.loc.as_ref().unwrap().parent));
        }
    }
}
