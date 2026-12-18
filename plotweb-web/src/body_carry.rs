//! Carrying this device's edits of a body onto the server's copy (§D8, first contact).
//!
//! A device opening a chapter it has never held seeds its editor from the server's text
//! (REST) as a document of its own. That document shares no history with the server's, so
//! its first exchange is refused (409) and the server's copy is installed in its place.
//! Anything the author typed before then is in the seeded document only. Merging the two
//! documents would concatenate them, and keeping ours aside (a rescued copy) leaves the
//! typing off the server, out of the editor, and its unsent marker cleared by the next
//! exchange, which is what a second device saw when it typed straight away.
//!
//! What is carried is the difference between what the editor was seeded with (`seed`) and
//! what it holds now (`ours`), made again on the server's own document (`theirs`), so the
//! result descends from the server's copy and the next exchange sends it like any edit.
//! When the server's copy moved on since the seed, the three are merged block by block; a
//! block both sides changed differently is a genuine conflict and nothing is carried (the
//! caller keeps ours as a rescued copy, as before).
//!
//! Pure: no store, no editor. [`crate::local_store::install_server_body`] decides with it.

use std::rc::Rc;

use rinch_editor_collab::CollabSession;
use rinch_editor_core::{Fragment, Node, Schema};

/// What [`carry`] found.
#[derive(Debug)]
pub(crate) enum Carry {
    /// Ours holds no change of its own since the seed (or nothing the server's lacks):
    /// the server's copy can take its place as it is.
    Nothing,
    /// The server's copy with ours' changes made on it: one whole document, descending
    /// from the server's.
    Carried(Vec<u8>),
    /// Nothing can be carried: a block both sides changed, or a document that does not
    /// read. The caller keeps ours aside.
    Cannot(&'static str),
}

/// Middles longer than this (blocks × blocks) are not compared: the table would be large,
/// and such a copy is kept aside as before rather than merged.
const MAX_CELLS: usize = 4_000_000;

/// Carry `ours` (a whole body document, this device's) onto `theirs` (the server's copy),
/// given `seed`, the document ours was seeded with.
pub(crate) fn carry(seed: &[u8], ours: &[u8], theirs: &[u8]) -> Carry {
    let schema = Rc::new(Schema::starter_kit());
    let read = |bytes: &[u8]| -> Option<Node> {
        CollabSession::from_bytes(bytes).ok()?.projected_doc(&schema).ok()
    };
    let (Some(seed), Some(ours)) = (read(seed), read(ours)) else {
        return Carry::Cannot("this device's copy does not read");
    };
    let Ok(mut session) = CollabSession::from_bytes(theirs) else {
        return Carry::Cannot("the server's copy does not read");
    };
    let Ok(theirs) = session.projected_doc(&schema) else {
        return Carry::Cannot("the server's copy does not read");
    };
    if ours == seed || ours == theirs {
        return Carry::Nothing;
    }
    let Some(blocks) = merge3(
        seed.content().children(),
        ours.content().children(),
        theirs.content().children(),
    ) else {
        return Carry::Cannot("a paragraph changed on both sides");
    };
    if blocks.is_empty() {
        return Carry::Cannot("the merge leaves no paragraph");
    }
    let target = theirs.copy_with_content(Fragment::from_children(blocks));
    if target == theirs {
        return Carry::Nothing;
    }
    if session.record_local(&schema, &theirs, &target).is_err() {
        return Carry::Cannot("the server's copy does not take the change");
    }
    let bytes = session.snapshot();
    // Read back as it will be shown, or not carried at all.
    if read(&bytes).as_ref() != Some(&target) {
        return Carry::Cannot("the carried copy does not read back as merged");
    }
    Carry::Carried(bytes)
}

/// A three-way merge of block lists: what changed between `base` and `ours` and between
/// `base` and `theirs`, both applied. `None` when a stretch of `base` was changed on both
/// sides, differently (two insertions at one place included).
pub(crate) fn merge3(base: &[Node], ours: &[Node], theirs: &[Node]) -> Option<Vec<Node>> {
    if ours == base || ours == theirs {
        return Some(theirs.to_vec());
    }
    if theirs == base {
        return Some(ours.to_vec());
    }
    let in_ours = matched(base, ours)?;
    let in_theirs = matched(base, theirs)?;
    let (mut b, mut o, mut t) = (0, 0, 0);
    let mut out = Vec::with_capacity(ours.len().max(theirs.len()));
    loop {
        // The next block of `base` both sides kept: the end of a stretch either may have
        // changed.
        let next = (b..base.len()).find_map(|i| Some((i, in_ours[i]?, in_theirs[i]?)));
        let (bi, oi, ti) = next.unwrap_or((base.len(), ours.len(), theirs.len()));
        let (bc, oc, tc) = (&base[b..bi], &ours[o..oi], &theirs[t..ti]);
        if oc == bc || oc == tc {
            out.extend_from_slice(tc);
        } else if tc == bc {
            out.extend_from_slice(oc);
        } else {
            return None;
        }
        let Some((bi, oi, ti)) = next else { break };
        out.push(theirs[ti].clone());
        (b, o, t) = (bi + 1, oi + 1, ti + 1);
    }
    Some(out)
}

/// For each block of `a`, the block of `b` it is matched with in a longest common
/// subsequence of the two. `None` when the changed middle is too long to compare.
fn matched(a: &[Node], b: &[Node]) -> Option<Vec<Option<usize>>> {
    let mut out = vec![None; a.len()];
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        out[pre] = Some(pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        out[a.len() - 1 - suf] = Some(b.len() - 1 - suf);
        suf += 1;
    }
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    if am.is_empty() || bm.is_empty() {
        return Some(out);
    }
    if am.len().saturating_mul(bm.len()) > MAX_CELLS {
        return None;
    }
    // `len[i][j]`: the longest common subsequence of `am[i..]` and `bm[j..]`.
    let w = bm.len() + 1;
    let mut len = vec![0u32; (am.len() + 1) * w];
    for i in (0..am.len()).rev() {
        for j in (0..bm.len()).rev() {
            len[i * w + j] = if am[i] == bm[j] {
                len[(i + 1) * w + j + 1] + 1
            } else {
                len[(i + 1) * w + j].max(len[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < am.len() && j < bm.len() {
        if am[i] == bm[j] {
            out[pre + i] = Some(pre + j);
            i += 1;
            j += 1;
        } else if len[(i + 1) * w + j] >= len[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rinch_editor_core::EditorState;
    use rinch_editor_core::serialize::DocNode;

    struct Bodies {
        schema: Rc<Schema>,
    }

    impl Bodies {
        fn new() -> Self {
            Self { schema: Rc::new(Schema::starter_kit()) }
        }
        /// A document of the given paragraphs.
        fn doc(&self, paragraphs: &[&str]) -> Node {
            let content: Vec<serde_json::Value> = paragraphs
                .iter()
                .map(|text| {
                    if text.is_empty() {
                        serde_json::json!({"type": "paragraph"})
                    } else {
                        serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
                    }
                })
                .collect();
            let doc: DocNode = serde_json::from_value(serde_json::json!({"type": "doc", "content": content})).unwrap();
            self.schema.node_from_doc(&doc).unwrap()
        }
        /// A document of its own holding `node`: what an editor seeded with it hosts.
        fn hosted(&self, node: &Node) -> Vec<u8> {
            let state = EditorState::create(self.schema.clone(), node.clone(), rinch_editor_core::default_plugins());
            CollabSession::new(&state).unwrap().snapshot()
        }
        /// `snapshot` after the edit `from` → `to`.
        fn edited(&self, snapshot: &[u8], from: &Node, to: &Node) -> Vec<u8> {
            let mut session = CollabSession::from_bytes(snapshot).unwrap();
            session.record_local(&self.schema, from, to).unwrap();
            session.snapshot()
        }
        fn read(&self, bytes: &[u8]) -> Node {
            CollabSession::from_bytes(bytes).unwrap().projected_doc(&self.schema).unwrap()
        }
    }

    /// Whether `later` descends from `earlier`: it holds every change `earlier` does.
    fn descends(later: &[u8], earlier: &[u8]) -> bool {
        use yrs::updates::decoder::Decode;
        use yrs::{ReadTxn, Transact};
        let load = |bytes: &[u8]| {
            let doc = yrs::Doc::new();
            doc.transact_mut().apply_update(yrs::Update::decode_v1(bytes).unwrap()).unwrap();
            doc
        };
        let (l, e) = (load(later), load(earlier));
        let (l, e) = (l.transact().state_vector(), e.transact().state_vector());
        e.iter().all(|(client, clock)| l.get(client) >= *clock)
    }

    /// The bug: a second device types into a chapter it has just opened, before its first
    /// exchange. Its copy (seeded from the server's text) shares no history with the
    /// server's; carried, the typing lands on the server's document, once, and the result
    /// descends from the server's copy (so an exchange sends it rather than refusing it).
    #[test]
    fn typing_on_a_seeded_copy_is_carried_onto_the_servers() {
        let b = Bodies::new();
        let written = b.doc(&["Herons waited by the sluice."]);
        let theirs = b.hosted(&written);
        let seed = b.hosted(&written);
        let typed = b.doc(&["Herons waited by the sluice. The tide turned at noon."]);
        let ours = b.edited(&seed, &written, &typed);

        let Carry::Carried(carried) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(b.read(&carried), typed);
        assert!(descends(&carried, &theirs), "the server's history is kept");
        assert!(!descends(&carried, &seed), "the seeded document is not merged in");
    }

    /// A copy only opened (or typed in and put back) carries nothing, and nor does one
    /// that already reads as the server's.
    #[test]
    fn a_copy_with_no_change_of_its_own_carries_nothing() {
        let b = Bodies::new();
        let written = b.doc(&["One.", "Two."]);
        let seed = b.hosted(&written);
        let theirs = b.hosted(&written);
        assert!(matches!(carry(&seed, &seed, &theirs), Carry::Nothing));
        // The server moved on since; ours did not: still nothing of ours to carry.
        let later = b.edited(&theirs, &written, &b.doc(&["One.", "Two, changed on A."]));
        assert!(matches!(carry(&seed, &seed, &later), Carry::Nothing));
        // Typed and undone.
        let typed = b.edited(&seed, &written, &b.doc(&["One. Typed.", "Two."]));
        let undone = b.edited(&typed, &b.doc(&["One. Typed.", "Two."]), &written);
        assert!(matches!(carry(&seed, &undone, &theirs), Carry::Nothing));
    }

    /// The server's copy moved on since the seed: both sides' changes land when they are in
    /// different paragraphs; a paragraph both changed is a conflict, and nothing is carried.
    #[test]
    fn changes_on_both_sides_merge_by_paragraph() {
        let b = Bodies::new();
        let written = b.doc(&["One.", "Two.", "Three."]);
        let seed = b.hosted(&written);
        let ours = b.edited(&seed, &written, &b.doc(&["One.", "Two.", "Three. And B."]));
        let theirs = b.edited(&b.hosted(&written), &written, &b.doc(&["One, by A.", "Two.", "Three."]));
        let Carry::Carried(carried) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(b.read(&carried), b.doc(&["One, by A.", "Two.", "Three. And B."]));
        assert!(descends(&carried, &theirs));

        let clash = b.edited(&b.hosted(&written), &written, &b.doc(&["One.", "Two.", "Three. And A."]));
        assert!(matches!(carry(&seed, &ours, &clash), Carry::Cannot(_)));
    }

    /// Deleting is a change too: a paragraph removed here is removed from the server's copy,
    /// and an emptied chapter is carried as emptied.
    #[test]
    fn deletions_are_carried() {
        let b = Bodies::new();
        let written = b.doc(&["One.", "Two.", "Three."]);
        let seed = b.hosted(&written);
        let theirs = b.hosted(&written);
        let ours = b.edited(&seed, &written, &b.doc(&["One.", "Three."]));
        let Carry::Carried(carried) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(b.read(&carried), b.doc(&["One.", "Three."]));

        let emptied = b.edited(&seed, &written, &b.doc(&[""]));
        let Carry::Carried(carried) = carry(&seed, &emptied, &theirs) else { panic!("carried") };
        assert_eq!(b.read(&carried), b.doc(&[""]));
    }

    /// A copy that does not read is never carried (it is kept aside by the caller).
    #[test]
    fn an_unreadable_copy_is_not_carried() {
        let b = Bodies::new();
        let written = b.doc(&["One."]);
        let seed = b.hosted(&written);
        assert!(matches!(carry(&seed, b"garbage", &seed), Carry::Cannot(_)));
        assert!(matches!(carry(b"garbage", &seed, &seed), Carry::Cannot(_)));
        assert!(matches!(carry(&seed, &seed, b"garbage"), Carry::Cannot(_)));
    }

    #[test]
    fn merge3_takes_each_sides_changes_and_refuses_a_clash() {
        let b = Bodies::new();
        let blocks = |texts: &[&str]| b.doc(texts).content().children().to_vec();
        // Disjoint edits: an edit and an addition here, an insertion and a deletion there.
        assert_eq!(
            merge3(
                &blocks(&["a", "b", "c", "d", "e"]),
                &blocks(&["a", "B", "c", "d", "e", "f"]),
                &blocks(&["x", "a", "b", "c", "e"])
            ),
            Some(blocks(&["x", "a", "B", "c", "e", "f"]))
        );
        let base = blocks(&["a", "b", "c", "d"]);
        // Changes on both sides in one stretch with no kept paragraph between them (an edit
        // of `b`, a deletion of `c`) are not taken apart: a conflict.
        assert_eq!(merge3(&base, &blocks(&["a", "B", "c", "d"]), &blocks(&["a", "b", "d"])), None);
        // Both made the same change.
        assert_eq!(merge3(&base, &blocks(&["a", "B", "c", "d"]), &blocks(&["a", "B", "c", "d"])), Some(blocks(&["a", "B", "c", "d"])));
        // One block changed differently on each side.
        assert_eq!(merge3(&base, &blocks(&["a", "B", "c", "d"]), &blocks(&["a", "b2", "c", "d"])), None);
        // Two different insertions at one place.
        assert_eq!(merge3(&base, &blocks(&["a", "x", "b", "c", "d"]), &blocks(&["a", "y", "b", "c", "d"])), None);
        // A deletion on one side, an edit of the same block on the other.
        assert_eq!(merge3(&base, &blocks(&["a", "c", "d"]), &blocks(&["a", "B", "c", "d"])), None);
    }
}
