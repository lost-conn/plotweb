//! Whether the stored copy of a body (`chapter:` / `note:` / `node:`) is whole, and what may
//! replace one that is not.
//!
//! A body that is **not there** and one that is there and **cannot be read** are different
//! answers. The first is a chapter nobody has written in yet; the second is somebody's text.
//! Everything that reads a body's document goes through [`read`], which tells them apart, so
//! no reader serves the second as an empty page and no write takes it for a fresh start.
//!
//! What counts as damaged: a manifest that does not parse; a manifest whose snapshot is
//! missing; a snapshot no manifest names; bytes that are not a document; and bytes that are
//! not the ones the manifest was written for ([`crate::sync::body_fingerprint`]) and are
//! empty, do not read, or hold less than was stored (`DocManifest::state_vector`). Zeros of
//! the right length, which a power cut can leave, decode as a document with nothing in it,
//! so decoding alone proves nothing.
//!
//! # What may replace a damaged body
//!
//! Only a device's own copy, sent as an ordinary sync update ([`crate::sync::body_apply_told`])
//! or adoption, and only one that stands by itself ([`accept`]): it reads, leans on nothing
//! that is missing, and has text in it, unless it provably descends from everything the lost
//! copy held (an author may have emptied the chapter). Every key of the damaged document is
//! first copied under `_quarantine/` ([`set_aside`]); if that fails, nothing is written.
//!
//! It is taken even when it shares no history with the lost copy: there is nothing left to
//! merge it with, and refusing would leave the body unreadable for good. Another device that
//! still holds the old line then meets the usual §D8 refusal, and carries its own work over.
//!
//! One thing on the server may take its place too, for when no device has a copy: a version
//! the author restores from the history ([`crate::sync::restore_body_content`]). It is always
//! a new document, so every device that still holds the lost text is refused the same way.
//! No other write does: a REST save or an import meets an error. (The operator's own
//! `reconcile --prefer git`, on a server not frozen, sets the files aside first too.)

use std::cmp::Ordering;

use rinch_storage::{FsStore, Store};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, StateVector, Transact};

use crate::sync::{block_on, body_fingerprint, load_snapshot, DocManifest, SyncError};

/// What the store holds for one body.
pub(crate) enum Stored {
    /// Nothing: no body was ever stored under this name.
    Absent,
    Whole {
        bytes: Vec<u8>,
        manifest: Option<DocManifest>,
    },
    Damaged(Damage),
}

/// A stored body that cannot be read.
pub(crate) struct Damage {
    pub why: String,
    /// Its manifest, when that still reads.
    pub manifest: Option<DocManifest>,
    /// Pieces are missing: also what a reader without the document's lock sees for a moment
    /// while a save replaces them.
    missing: bool,
}

/// The lineage of a body whose own was lost with its manifest. Never sent
/// (`routes::sync::identity_headers`): to a device that knows the old one, a new one would
/// say this is another chapter, and it would keep its copy and stop.
pub(crate) const LOST_LINEAGE: &str = "lost";

impl Damage {
    /// The manifest what takes its place continues from.
    pub(crate) fn succeeded(self) -> DocManifest {
        self.manifest.unwrap_or_else(|| DocManifest {
            lineage: Some(LOST_LINEAGE.to_string()),
            created_at: Some(crate::sync::now_stamp()),
            ..DocManifest::default()
        })
    }

    /// The bytes the manifest names, which are no document.
    pub(crate) fn undecodable(why: String, manifest: Option<DocManifest>) -> Damage {
        Damage { why: format!("its copy is no document: {why}"), manifest, missing: false }
    }
}

/// Read `doc_id`'s stored body.
///
/// Callers may or may not hold the document's lock. A save sweeps the generation it
/// replaced, so a reader without the lock can find a manifest whose snapshot has just gone;
/// it looks again before calling that damage.
pub(crate) fn read(store: &FsStore, doc_id: &str) -> Result<Stored, SyncError> {
    let mut found = read_once(store, doc_id)?;
    for _ in 0..3 {
        if !matches!(&found, Stored::Damaged(d) if d.missing) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        found = read_once(store, doc_id)?;
    }
    if let Stored::Damaged(d) = &found {
        eprintln!("[damaged] {doc_id}: {}", d.why);
    }
    Ok(found)
}

fn read_once(store: &FsStore, doc_id: &str) -> Result<Stored, SyncError> {
    let failed = |e: rinch_storage::StorageError| SyncError::Store(e.to_string());
    let damaged = |why: &str, manifest, missing| {
        Ok(Stored::Damaged(Damage { why: why.to_string(), manifest, missing }))
    };
    let manifest = match block_on(store.get(&format!("{doc_id}/manifest"))).map_err(failed)? {
        None => None,
        Some(raw) => match serde_json::from_slice::<DocManifest>(&raw) {
            Ok(m) => Some(m),
            Err(e) => return damaged(&format!("its manifest does not read: {e}"), None, false),
        },
    };
    let Some(bytes) = load_snapshot(store, doc_id, manifest.as_ref())? else {
        if manifest.is_some() {
            return damaged("its manifest names a copy that is not there", manifest, true);
        }
        let keys = block_on(store.list(&format!("{doc_id}/"))).map_err(failed)?;
        if keys.iter().any(|k| k.ends_with("/snapshot")) {
            return damaged("a copy is there and its manifest is not", None, true);
        }
        return Ok(Stored::Absent);
    };
    match fault(&bytes, manifest.as_ref()) {
        None => Ok(Stored::Whole { bytes, manifest }),
        Some(why) => damaged(&why, manifest, false),
    }
}

/// What is wrong with a stored copy, given what its manifest says it was.
fn fault(bytes: &[u8], manifest: Option<&DocManifest>) -> Option<String> {
    let recorded = manifest.and_then(|m| m.heads.first());
    // The bytes the manifest was written for: whole, and nothing more to ask.
    if recorded.is_some_and(|h| *h == body_fingerprint(bytes)) {
        return None;
    }
    let doc = match decode(bytes) {
        Ok(doc) => doc,
        Err(e) => return Some(format!("its copy is no document: {e}")),
    };
    let held = doc.transact().state_vector();
    if held.is_empty() && bytes != [0, 0] {
        return Some("its copy holds nothing".to_string());
    }
    // Not the bytes that were stored. A copy that still reads, and holds all it did, is
    // served as it is.
    recorded?;
    if held.is_empty() || guarded(|| plotweb_crdt::materialize_body(bytes)).is_err() {
        return Some("its copy is not the one stored, and does not read".to_string());
    }
    let lost = recorded_state(manifest).is_some_and(|was| !covers(&held, &was));
    lost.then(|| "its copy holds less than was stored".to_string())
}

/// The document `bytes` are.
pub(crate) fn decode(bytes: &[u8]) -> Result<yrs::Doc, String> {
    guarded(|| {
        let update = yrs::Update::decode_v1(bytes).map_err(|e| e.to_string())?;
        let doc = yrs::Doc::new();
        doc.transact_mut().apply_update(update).map_err(|e| e.to_string())?;
        Ok(doc)
    })
}

/// Bytes nothing vouches for can make a decoder panic; that is an answer too.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("it could not be decoded".into()))
}

/// What the manifest of a copy of `bytes` records of it, beside its fingerprint.
pub(crate) fn state_of(bytes: &[u8]) -> Option<String> {
    decode(bytes).ok().map(|doc| hex::encode(doc.transact().state_vector().encode_v1()))
}

fn recorded_state(manifest: Option<&DocManifest>) -> Option<StateVector> {
    let raw = hex::decode(manifest?.state_vector.as_ref()?).ok()?;
    StateVector::decode_v1(&raw).ok()
}

/// Whether `ours` holds every insertion `theirs` counts. (Deletions are in no state vector:
/// a copy that covers another may still show words the other had deleted.)
fn covers(ours: &StateVector, theirs: &StateVector) -> bool {
    matches!(ours.partial_cmp(theirs), Some(Ordering::Equal | Ordering::Greater))
}

/// How a copy that replaced a damaged body compares with what was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// It holds everything the lost copy held.
    Whole,
    /// The lost copy held something it does not.
    Older,
    /// The manifest does not say what the lost copy held (an older server wrote it, or it
    /// is lost too).
    Unknown,
}

impl Restored {
    /// As `POST …/sync/{doc}/update` says it.
    pub fn word(self) -> &'static str {
        match self {
            Restored::Whole => "whole",
            Restored::Older => "older",
            Restored::Unknown => "unknown",
        }
    }
}

/// Whether `offered` may replace the damaged body (see the module docs).
/// [`SyncError::Damaged`] when it may not.
pub(crate) fn accept(doc_id: &str, damage: &Damage, offered: &[u8]) -> Result<Restored, SyncError> {
    let refused = |why: &str| Err(SyncError::Damaged(format!("{doc_id}: {}; not replaced: {why}", damage.why)));
    let doc = match decode(offered) {
        Ok(doc) => doc,
        Err(e) => return refused(&format!("what was sent is no document: {e}")),
    };
    if doc.transact().has_missing_updates() {
        return refused("what was sent leans on what is lost");
    }
    let content = match guarded(|| plotweb_crdt::materialize_body(offered)) {
        Ok(content) => content,
        Err(e) => return refused(&format!("what was sent does not read: {e}")),
    };
    let manifest = damage.manifest.as_ref();
    let restored = if manifest.is_some_and(|m| m.heads.first() == Some(&body_fingerprint(offered))) {
        Restored::Whole
    } else {
        match recorded_state(manifest) {
            None => Restored::Unknown,
            Some(was) if covers(&doc.transact().state_vector(), &was) => Restored::Whole,
            Some(_) => Restored::Older,
        }
    };
    if restored != Restored::Whole && !has_content(&content) {
        return refused("what was sent is empty");
    }
    Ok(restored)
}

/// Whether the body `bytes` hold reads as a text.
pub(crate) fn reads(bytes: &[u8]) -> Result<(), String> {
    guarded(|| plotweb_crdt::materialize_body(bytes)).map(drop)
}

/// Whether the body `bytes` hold has anything in it ([`has_content`]).
pub(crate) fn holds_something(bytes: &[u8]) -> bool {
    guarded(|| plotweb_crdt::materialize_body(bytes)).is_ok_and(|content| has_content(&content))
}

/// Whether `update` is a document of its own beside `stored`: whole without it, and sharing
/// no history with it. Merged, the two would say everything twice.
pub(crate) fn stands_apart(stored: &yrs::Doc, update: &[u8]) -> bool {
    let Ok(sent) = decode(update) else { return false };
    let txn = sent.transact();
    !txn.has_missing_updates()
        && crate::sync::histories_are_unrelated(&txn.state_vector(), &stored.transact().state_vector())
}

/// Whether a body (its `DocNode` JSON) holds anything: text, or a node that is more than a
/// place for text (a scene break, an image).
fn has_content(content: &str) -> bool {
    fn holds(node: &serde_json::Value) -> bool {
        let children = || node["content"].as_array().is_some_and(|c| c.iter().any(holds));
        match node["type"].as_str() {
            Some("text") => node["text"].as_str().is_some_and(|t| !t.trim().is_empty()),
            Some("doc" | "paragraph" | "heading") => children(),
            Some(_) => node["content"].as_array().is_none_or(|c| c.is_empty()) || children(),
            None => false,
        }
    }
    serde_json::from_str(content).is_ok_and(|doc| holds(&doc))
}

/// Copy everything the store holds under `doc_id` to `_quarantine/{doc_id}/damaged-{when}/`,
/// byte for byte. The caller holds the document's lock, and writes nothing if this fails.
pub(crate) fn set_aside(store: &FsStore, doc_id: &str) -> Result<(), SyncError> {
    let failed = |e: rinch_storage::StorageError| SyncError::Store(format!("{doc_id}: setting it aside: {e}"));
    let prefix = format!("{doc_id}/");
    let base = format!(
        "_quarantine/{doc_id}/{}{}",
        crate::quarantine::DAMAGED,
        chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ")
    );
    for key in block_on(store.list(&prefix)).map_err(failed)? {
        let Some(bytes) = block_on(store.get(&key)).map_err(failed)? else { continue };
        let rest = key.strip_prefix(&prefix).unwrap_or(&key);
        block_on(store.put(&format!("{base}/{rest}"), &bytes)).map_err(failed)?;
    }
    println!("[damaged] {doc_id}: its unreadable copy is kept under {base}/");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_text_or_something_that_is_not_a_place_for_text() {
        let doc = |inner: &str| format!(r#"{{"type":"doc","content":[{inner}]}}"#);
        assert!(!has_content(""));
        assert!(!has_content(&doc("")));
        assert!(!has_content(&doc(r#"{"type":"paragraph"}"#)));
        assert!(!has_content(&doc(r#"{"type":"paragraph","content":[{"type":"text","text":"  "}]}"#)));
        assert!(!has_content(&doc(
            r#"{"type":"blockquote","content":[{"type":"paragraph"}]}"#
        )));
        assert!(has_content(&doc(r#"{"type":"paragraph","content":[{"type":"text","text":"a"}]}"#)));
        assert!(has_content(&doc(r#"{"type":"horizontal_rule"}"#)));
    }

    #[test]
    fn a_state_covers_another_only_if_it_holds_all_of_it() {
        let sv = |of: &[(u64, u32)]| {
            let mut s = StateVector::default();
            for (client, clock) in of {
                s.set_max(yrs::block::ClientID::new(*client), *clock);
            }
            s
        };
        assert!(covers(&sv(&[(1, 5), (2, 1)]), &sv(&[(1, 5)])));
        assert!(covers(&sv(&[(1, 5)]), &sv(&[(1, 5)])));
        assert!(!covers(&sv(&[(1, 4), (2, 9)]), &sv(&[(1, 5)])));
        assert!(!covers(&sv(&[(2, 9)]), &sv(&[(1, 5)])));
        assert!(covers(&sv(&[]), &sv(&[])));
    }
}
