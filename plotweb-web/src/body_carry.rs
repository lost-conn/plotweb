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
use rinch_editor_core::{Fragment, Node};

/// What [`carry`] found.
#[derive(Debug)]
pub(crate) enum Carry {
    /// Ours holds no change of its own since the seed (or nothing the server's lacks):
    /// the server's copy can take its place as it is.
    Nothing,
    /// The server's copy with ours' changes made on it: one whole document, descending
    /// from the server's.
    Carried(Vec<u8>),
    /// Ours already shares history with the server's copy (it holds a change the server's
    /// copy also holds, as a copy this or another tab already carried does): an ordinary
    /// exchange merges the two. Carrying it again would make its typing a second time, with
    /// a new client, so the server would show it twice. The seed is stale.
    Related,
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
    match related(ours, theirs) {
        Some(false) => {}
        Some(true) => return Carry::Related,
        None => return Carry::Cannot("a copy does not read"),
    }
    carry_unrelated(seed, ours, theirs)
}

/// [`carry`] for two copies already known to share no history.
fn carry_unrelated(seed: &[u8], ours: &[u8], theirs: &[u8]) -> Carry {
    let schema = Rc::new(plotweb_text::schema());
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
    let blocks = match merge3(
        seed.content().children(),
        ours.content().children(),
        theirs.content().children(),
    ) {
        Ok(blocks) => blocks,
        Err(why) => return Carry::Cannot(why),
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

/// Whether two whole body documents share history: a yrs client id in both state vectors,
/// the server's own test (`histories_are_unrelated` in plotweb-server's sync), turned
/// round. An empty document shares nothing. `None` when either does not load.
pub(crate) fn related(a: &[u8], b: &[u8]) -> Option<bool> {
    let (a, b) = (state_vector(a)?, state_vector(b)?);
    Some(a.iter().any(|(client, _)| b.contains_client(client)))
}

fn load(bytes: &[u8]) -> Option<yrs::Doc> {
    use yrs::updates::decoder::Decode;
    use yrs::Transact;
    let doc = yrs::Doc::new();
    let update = yrs::Update::decode_v1(bytes).ok()?;
    doc.transact_mut().apply_update(update).ok()?;
    Some(doc)
}

fn state_vector(bytes: &[u8]) -> Option<yrs::StateVector> {
    use yrs::{ReadTxn, Transact};
    Some(load(bytes)?.transact().state_vector())
}

/// Two whole body documents merged, as an exchange merges them (both histories kept).
/// `None` when either does not load.
pub(crate) fn union(a: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    use yrs::updates::decoder::Decode;
    use yrs::{ReadTxn, Transact};
    let doc = load(a)?;
    doc.transact_mut().apply_update(yrs::Update::decode_v1(b).ok()?).ok()?;
    let merged = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
    Some(merged)
}

/// What `later` holds that `earlier` does not, as one update (`later` descends from
/// `earlier`, as a [`Carry::Carried`] copy does from the server's).
pub(crate) fn update_since(later: &[u8], earlier: &[u8]) -> Option<Vec<u8>> {
    use yrs::{ReadTxn, Transact};
    let earlier = state_vector(earlier)?;
    Some(load(later)?.transact().encode_state_as_update_v1(&earlier))
}

/// Why [`merge3`] merged nothing.
const CLASH: &str = "a paragraph changed on both sides";
const TOO_LONG: &str = "the changed stretch is too long to compare";

/// A three-way merge of block lists: what changed between `base` and `ours` and between
/// `base` and `theirs`, both applied. Refused when a stretch of `base` was changed on both
/// sides, differently (two insertions at one place included), or when the changed middle is
/// too long to compare.
pub(crate) fn merge3(base: &[Node], ours: &[Node], theirs: &[Node]) -> Result<Vec<Node>, &'static str> {
    if ours == base || ours == theirs {
        return Ok(theirs.to_vec());
    }
    if theirs == base {
        return Ok(ours.to_vec());
    }
    let in_ours = matched(base, ours).ok_or(TOO_LONG)?;
    let in_theirs = matched(base, theirs).ok_or(TOO_LONG)?;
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
            return Err(CLASH);
        }
        let Some((bi, oi, ti)) = next else { break };
        out.push(theirs[ti].clone());
        (b, o, t) = (bi + 1, oi + 1, ti + 1);
    }
    Ok(out)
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
        schema: Rc<rinch_editor_core::Schema>,
    }

    impl Bodies {
        fn new() -> Self {
            Self { schema: Rc::new(plotweb_text::schema()) }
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
        let theirs = b.hosted(&written);
        assert!(matches!(carry(&seed, b"garbage", &theirs), Carry::Cannot(_)));
        assert!(matches!(carry(b"garbage", &seed, &theirs), Carry::Cannot(_)));
        assert!(matches!(carry(&seed, &seed, b"garbage"), Carry::Cannot(_)));
    }

    #[test]
    fn merge3_takes_each_sides_changes_and_refuses_a_clash() {
        let b = Bodies::new();
        let blocks = |texts: &[&str]| b.doc(texts).content().children().to_vec();
        let merge3 = |base: &[Node], ours: &[Node], theirs: &[Node]| merge3(base, ours, theirs).ok();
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

    /// Two documents' updates merged into one, as the server merges what it is sent.
    fn merged(a: &[u8], b: &[u8]) -> Vec<u8> {
        use yrs::updates::decoder::Decode;
        use yrs::{ReadTxn, Transact};
        let doc = yrs::Doc::new();
        for bytes in [a, b] {
            doc.transact_mut().apply_update(yrs::Update::decode_v1(bytes).unwrap()).unwrap();
        }
        let out = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
        out
    }

    /// Review M1: a copy already carried (it descends from the server's) met with a seed
    /// that is still there (another tab's courier racing the seed's removal, a removal that
    /// failed, a late 409) is not carried again. Carried again, the typing is made a second
    /// time by a new client, and the server, merging both, shows it twice.
    #[test]
    fn a_copy_already_sharing_the_servers_history_is_not_carried_again() {
        let b = Bodies::new();
        let written = b.doc(&["Herons waited by the sluice."]);
        let theirs = b.hosted(&written);
        let seed = b.hosted(&written);
        let typed = b.doc(&["Herons waited by the sluice. The tide turned."]);
        let ours = b.edited(&seed, &written, &typed);
        let Carry::Carried(once) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(related(&once, &theirs), Some(true));
        assert_eq!(related(&ours, &theirs), Some(false));

        assert!(matches!(carry(&seed, &once, &theirs), Carry::Related));

        // What the guard prevents.
        let Carry::Carried(twice) = carry_unrelated(&seed, &once, &theirs) else { panic!("unguarded") };
        let server = b.read(&merged(&once, &twice));
        let text = format!("{server:?}");
        assert_eq!(text.matches("The tide turned.").count(), 2, "{text}");

        // An update from the carried copy onto the server's is exactly the carried typing.
        let update = update_since(&once, &theirs).unwrap();
        assert_eq!(b.read(&merged(&theirs, &update)), typed);
    }

    /// A document read from the editor's own JSON.
    fn rich(b: &Bodies, content: serde_json::Value) -> Node {
        let doc: DocNode = serde_json::from_value(serde_json::json!({"type": "doc", "content": content})).unwrap();
        b.schema.node_from_doc(&doc).unwrap()
    }

    fn italic_para(lead: &str) -> serde_json::Value {
        serde_json::json!({"type": "paragraph", "content": [
            {"type": "text", "text": lead},
            {"type": "text", "text": "slowly", "marks": [{"type": "italic"}]},
            {"type": "hard_break"},
            {"type": "text", "text": "and on."},
        ]})
    }

    fn link_para(text: &str) -> serde_json::Value {
        serde_json::json!({"type": "paragraph", "content": [
            {"type": "text", "text": text, "marks": [{"type": "link", "attrs": {"href": "https://example.com/map"}}]},
        ]})
    }

    fn image_para(alt: &str) -> serde_json::Value {
        serde_json::json!({"type": "paragraph", "content": [
            {"type": "text", "text": "Here: "},
            {"type": "image", "attrs": {"src": "/api/images/heron.png", "alt": alt}},
        ]})
    }

    /// Marks, a scene break, an inline image and a hard break survive the carry and read
    /// back as merged; a paragraph holding an image changed on both sides is a conflict.
    #[test]
    fn rich_paragraphs_carry_and_clash_like_plain_ones() {
        let b = Bodies::new();
        let hr = serde_json::json!({"type": "horizontal_rule"});
        let written = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The map"), image_para("a heron")]));
        let seed = b.hosted(&written);
        let theirs_base = b.hosted(&written);

        // Ours edits the italic paragraph (before its hard break); theirs the link.
        let ours_doc = rich(&b, serde_json::json!([italic_para("It moved very "), hr, link_para("The map"), image_para("a heron")]));
        let ours = b.edited(&seed, &written, &ours_doc);
        let theirs_doc = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The old map"), image_para("a heron")]));
        let theirs = b.edited(&theirs_base, &written, &theirs_doc);
        let Carry::Carried(carried) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(
            b.read(&carried),
            rich(&b, serde_json::json!([italic_para("It moved very "), hr, link_para("The old map"), image_para("a heron")]))
        );

        // A scene break and a paragraph added at the end, apart from theirs' link edit.
        let end = serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": "The end."}]});
        let ours_doc = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The map"), image_para("a heron"), hr, end]));
        let ours = b.edited(&seed, &written, &ours_doc);
        let Carry::Carried(carried) = carry(&seed, &ours, &theirs) else { panic!("carried") };
        assert_eq!(
            b.read(&carried),
            rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The old map"), image_para("a heron"), hr, end]))
        );
        // A scene break inserted right beside the paragraph theirs changed is one stretch
        // changed on both sides: a conflict, never a guess.
        let ours_doc = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The map"), hr, image_para("a heron")]));
        let ours = b.edited(&seed, &written, &ours_doc);
        assert!(matches!(carry(&seed, &ours, &theirs), Carry::Cannot(_)));

        // Both changed the image's paragraph: its alt here, its text there.
        let ours_doc = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The map"), image_para("a grey heron")]));
        let ours = b.edited(&seed, &written, &ours_doc);
        let theirs_doc = rich(&b, serde_json::json!([italic_para("It moved "), hr, link_para("The map"), {"type": "paragraph", "content": [
            {"type": "text", "text": "There: "},
            {"type": "image", "attrs": {"src": "/api/images/heron.png", "alt": "a heron"}},
        ]}]));
        let theirs = b.edited(&theirs_base, &written, &theirs_doc);
        assert!(matches!(carry(&seed, &ours, &theirs), Carry::Cannot(_)));
    }

    /// The server's copy of an empty chapter holds no block at all (its CRDT's content is
    /// empty, and it reads as the starter paragraph); the device, seeded with that
    /// paragraph, types into it.
    #[test]
    fn typing_into_an_empty_chapter_is_carried() {
        use yrs::{Array, ReadTxn, Transact};
        let b = Bodies::new();
        let empty = {
            let doc = load(&b.hosted(&b.doc(&["Gone."]))).unwrap();
            let content = doc.get_or_insert_array("content");
            {
                let mut txn = doc.transact_mut();
                let len = content.len(&txn);
                content.remove_range(&mut txn, 0, len);
            }
            let bytes = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
            bytes
        };
        let shown = b.read(&empty);
        assert_eq!(shown, b.doc(&[""]), "no block reads as the starter paragraph");
        let seed = b.hosted(&shown);
        let typed = b.doc(&["First words."]);
        let ours = b.edited(&seed, &shown, &typed);
        let Carry::Carried(carried) = carry(&seed, &ours, &empty) else { panic!("carried") };
        assert_eq!(b.read(&carried), typed);
        assert_eq!(b.read(&merged(&empty, &update_since(&carried, &empty).unwrap())), typed);
        // Only opened: nothing.
        assert!(matches!(carry(&seed, &seed, &empty), Carry::Nothing));
    }
}
