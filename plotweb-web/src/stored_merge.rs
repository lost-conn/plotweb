//! Before a tab stores a structure document (`project:` or `book:`), what is stored is
//! merged into what it holds (`local_book::Persister`, under [`crate::doc_lock`]).
//!
//! Every tab of a browser shares one store. A tab that publishes its whole in-memory copy
//! without reading what is stored drops whatever another tab stored meanwhile and this one
//! never read: a note made in a tab that closed before its push was gone from the device
//! once a second tab saved any structure edit, and with it from everywhere. Both copies
//! are Automerge documents of one history, so the stored one is merged in first and the
//! tab publishes (and shows, and sends) the union.
//!
//! Merged only when that is what it is: a stored copy is **never** merged into this one
//! when
//!
//! - it shares no history with it (a change of the stored copy that this one lacks has no
//!   parents: an independently seeded document, a different lineage; merging would
//!   concatenate, not converge — the §D8 rule), or
//! - it holds a change this tab set aside (`refused`): a 409's rescue or a set-aside copy
//!   left those out on purpose, and merging another tab's stale copy would bring them
//!   back behind the server's refusal. Its other changes are merged; the refused ones
//!   and every change that descends from one are left out here. That is usually most of
//!   another tab's later work (a tab that merged the refused change builds everything
//!   after on it), so for a project the caller then carries that work over by content,
//!   leaving out only the refused nodes (`local_book::carry_stored`).
//!
//! The caller keeps such a stored copy as a rescued copy before publishing over it, and
//! announces it (nothing is dropped silently). Pure: no store, no tab state.

use std::collections::HashSet;

use automerge::{AutoCommit, Change, ChangeHash};

use crate::local_store::PersistedDoc;

/// What [`merge_stored`] did to `ours`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Merge {
    /// The stored copy holds nothing `ours` lacks. Unchanged.
    Nothing,
    /// The stored copy's changes that `ours` lacked are in it now.
    Added,
    /// The stored copy shares no history with `ours`. Unchanged.
    Unrelated,
    /// The stored copy holds a change this tab set aside, and nothing else `ours` lacks
    /// that does not build on one. Unchanged.
    SetAside,
    /// The stored copy holds a change this tab set aside: its changes that do not descend
    /// from one are in `ours` now, the rest left out (by history; see the module docs).
    Partly,
    /// The stored copy's changes would not apply. Unchanged.
    Unreadable,
}

/// The stored document, loaded (snapshot, then its deltas). `None`: it does not load.
pub(crate) fn load_stored(stored: &PersistedDoc) -> Option<AutoCommit> {
    let mut doc = AutoCommit::load(&stored.snapshot).ok()?;
    for delta in &stored.deltas {
        doc.load_incremental(delta).ok()?;
    }
    Some(doc)
}

/// Whether `ours` already has every change `theirs` has.
pub(crate) fn holds_all(ours: &mut AutoCommit, theirs: &mut AutoCommit) -> bool {
    theirs.get_heads().iter().all(|h| ours.get_change_by_hash(h).is_some())
}

/// The changes `theirs` has and `ours` lacks.
fn missing(ours: &mut AutoCommit, theirs: &mut AutoCommit) -> Vec<Change> {
    let all: Vec<Change> = theirs.get_changes(&[]).into_iter().cloned().collect();
    all.into_iter().filter(|c| ours.get_change_by_hash(&c.hash()).is_none()).collect()
}

/// Merge `theirs` (what is stored) into `ours` (what this tab holds), unless it must not
/// be merged (see the module docs). `refused`: changes this tab set aside.
pub(crate) fn merge_stored(ours: &mut AutoCommit, theirs: &mut AutoCommit, refused: &HashSet<ChangeHash>) -> Merge {
    // The common case, one tab: what is stored is what this tab last published.
    if holds_all(ours, theirs) {
        return Merge::Nothing;
    }
    let missing = missing(ours, theirs);
    if missing.is_empty() {
        return Merge::Nothing;
    }
    // Every change but a document's first has parents. A parentless one that `ours` lacks
    // starts a history `ours` does not share.
    if missing.iter().any(|c| c.deps().is_empty()) {
        return Merge::Unrelated;
    }
    // A refused change, and every change built on one, stays out. `missing` is in causal
    // order (each change after its dependencies), so one pass finds them all.
    let mut out: HashSet<ChangeHash> = HashSet::new();
    for c in &missing {
        if refused.contains(&c.hash()) || c.deps().iter().any(|d| out.contains(d)) {
            out.insert(c.hash());
        }
    }
    let partly = !out.is_empty();
    let apply: Vec<Change> = missing.into_iter().filter(|c| !out.contains(&c.hash())).collect();
    if apply.is_empty() {
        return Merge::SetAside;
    }
    match ours.apply_changes(apply) {
        Ok(()) if partly => Merge::Partly,
        Ok(()) => Merge::Added,
        Err(e) => {
            log::warn!("local-first: a stored copy's changes would not apply: {e}");
            Merge::Unreadable
        }
    }
}

/// The changes of `before` that `after` does not have: what a replacement (a 409's
/// rescue, a set-aside copy) left out, so that [`merge_stored`] never brings them back.
pub(crate) fn left_out(before: &mut AutoCommit, after: &mut AutoCommit) -> HashSet<ChangeHash> {
    missing(after, before).into_iter().map(|c| c.hash()).collect()
}

/// Whether the server, holding `confirmed` (heads of this tab's copy `ours` when an
/// exchange ended with nothing left to send), holds everything `stored` has: each of its
/// heads is a change of `ours` at or before `confirmed`.
pub(crate) fn confirmed_holds(ours: &mut AutoCommit, confirmed: &[ChangeHash], stored: &mut AutoCommit) -> bool {
    let heads = stored.get_heads();
    if heads.iter().any(|h| ours.get_change_by_hash(h).is_none()) {
        return false;
    }
    // What `ours` gained since the confirmation; usually nothing.
    let after: HashSet<ChangeHash> = ours.get_changes(confirmed).into_iter().map(|c| c.hash()).collect();
    heads.iter().all(|h| !after.contains(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use automerge::transaction::Transactable;
    use automerge::{ROOT, ReadDoc};

    fn doc_with(key: &str) -> AutoCommit {
        let mut doc = AutoCommit::new();
        doc.put(ROOT, key, "seed").unwrap();
        doc.commit();
        doc
    }

    fn keys(doc: &AutoCommit) -> Vec<String> {
        doc.keys(ROOT).collect()
    }

    /// Tab A and tab B both opened the same project; A added a note and stored it, B never
    /// read it. B's publish takes A's note in.
    #[test]
    fn another_tabs_stored_change_is_merged_in() {
        let mut stored = doc_with("seed");
        let mut ours = stored.fork();
        stored.put(ROOT, "note_from_a", "x").unwrap();
        stored.commit();
        ours.put(ROOT, "edit_from_b", "y").unwrap();
        ours.commit();

        assert_eq!(merge_stored(&mut ours, &mut stored, &HashSet::new()), Merge::Added);
        assert_eq!(keys(&ours), vec!["edit_from_b", "note_from_a", "seed"]);
        // Again: nothing more to take.
        assert_eq!(merge_stored(&mut ours, &mut stored, &HashSet::new()), Merge::Nothing);
    }

    #[test]
    fn what_this_tab_published_itself_merges_as_nothing() {
        let mut ours = doc_with("seed");
        let mut stored = AutoCommit::load(&ours.save()).unwrap();
        ours.put(ROOT, "newer", "z").unwrap();
        ours.commit();
        assert_eq!(merge_stored(&mut ours, &mut stored, &HashSet::new()), Merge::Nothing);
    }

    /// Two documents seeded apart (a different lineage) are never merged: that would
    /// concatenate them.
    #[test]
    fn a_stored_copy_with_another_history_is_not_merged() {
        let mut ours = doc_with("seed");
        let mut stored = doc_with("seed");
        let before = ours.save();
        assert_eq!(merge_stored(&mut ours, &mut stored, &HashSet::new()), Merge::Unrelated);
        assert_eq!(ours.save(), before, "nothing was written into ours");
    }

    /// A 409's rescue left a change out; another tab's copy that still has it is not
    /// merged back in, nor anything built on it.
    #[test]
    fn a_change_a_rescue_left_out_is_not_merged_back() {
        let mut server = doc_with("seed");
        let mut before_rescue = server.fork();
        before_rescue.put(ROOT, "refused_by_the_server", "r").unwrap();
        before_rescue.commit();
        // Another tab stored the refused change, and built on it.
        let mut stored = before_rescue.fork();
        stored.put(ROOT, "on_top", "t").unwrap();
        stored.commit();

        let mut ours = server.fork(); // the rescue: the server's copy
        let refused = left_out(&mut before_rescue, &mut ours);
        assert_eq!(refused.len(), 1);
        assert_eq!(merge_stored(&mut ours, &mut stored, &refused), Merge::SetAside);
        assert_eq!(keys(&ours), vec!["seed"]);
        // Without the record it would have come back.
        assert_eq!(merge_stored(&mut ours, &mut stored, &HashSet::new()), Merge::Added);
        let _ = &mut server;
    }

    /// Another tab's own work stored beside a change this tab's rescue left out is merged;
    /// the refused change, and what was built on it, are not.
    #[test]
    fn another_tabs_own_work_beside_a_refused_change_is_merged() {
        let mut server = doc_with("seed");
        let mut before_rescue = server.fork();
        before_rescue.put(ROOT, "refused_by_the_server", "r").unwrap();
        before_rescue.commit();
        let mut stored = before_rescue.fork();
        stored.put(ROOT, "on_top", "t").unwrap();
        stored.commit();
        // Tab B's own edit, from the server's copy, merged into the same stored copy.
        let mut b = server.fork();
        b.put(ROOT, "own_work_of_b", "b").unwrap();
        b.commit();
        stored.merge(&mut b).unwrap();

        let mut ours = server.fork();
        let refused = left_out(&mut before_rescue, &mut ours);
        assert_eq!(merge_stored(&mut ours, &mut stored, &refused), Merge::Partly);
        assert_eq!(keys(&ours), vec!["own_work_of_b", "seed"]);
        // Nothing more to take, and still not the refused part.
        assert_eq!(merge_stored(&mut ours, &mut stored, &refused), Merge::SetAside);
    }

    #[test]
    fn the_server_holds_the_stored_copy_only_up_to_what_was_confirmed() {
        let mut ours = doc_with("seed");
        let confirmed = ours.get_heads();
        let mut stored = ours.fork();
        assert!(confirmed_holds(&mut ours, &confirmed, &mut stored));

        // Another tab stored a change this one has not got.
        stored.put(ROOT, "from_a", "a").unwrap();
        stored.commit();
        assert!(!confirmed_holds(&mut ours, &confirmed, &mut stored));

        // Merged in after the confirmation: still not on the server.
        merge_stored(&mut ours, &mut stored, &HashSet::new());
        assert!(!confirmed_holds(&mut ours, &confirmed, &mut stored));
        // Confirmed by the next exchange.
        let confirmed = ours.get_heads();
        assert!(confirmed_holds(&mut ours, &confirmed, &mut stored));
    }

    #[test]
    fn a_stored_snapshot_and_its_deltas_load_as_one_document() {
        let mut doc = doc_with("seed");
        let snapshot = doc.save();
        doc.put(ROOT, "later", "l").unwrap();
        let delta = doc.save_incremental();
        let stored = PersistedDoc { snapshot, deltas: vec![delta] };
        let loaded = load_stored(&stored).expect("loads");
        assert_eq!(keys(&loaded), vec!["later", "seed"]);
        assert!(load_stored(&PersistedDoc { snapshot: b"junk".to_vec(), deltas: vec![] }).is_none());
    }
}
