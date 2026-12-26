//! Canonical Automerge sync — the server half of the sync engine
//! (Phase 2 · sync engine slice 1; see `docs/sync-engine-design.md`).
//!
//! The server owns **one canonical Automerge document per doc-id**, living in the
//! same blob store the phase-C migration backfill wrote (`PLOTWEB_CRDT_DIR`). A
//! client runs Automerge's sync protocol against it, one message per HTTP request.
//!
//! This is deliberately still **additive**: git remains authoritative and every REST
//! route is untouched. Sync only moves Automerge bytes between a client's local store
//! and this one. Deleting `PLOTWEB_CRDT_DIR` returns the system to git-only.
//!
//! # Statelessness — and the rule it forces on clients
//!
//! The server keeps **no per-peer `sync::State` between requests**; it builds a fresh
//! one each time. That is always *correct* (the protocol re-negotiates from the
//! `have`/`heads` the client's message carries) and costs at most an extra round trip.
//! Two consequences, both load-bearing:
//!
//! 1. With a fresh state `have_responded` is false, so the server's
//!    `generate_sync_message` **always** returns a message — the server can never
//!    signal "we're done". The **client** ends an exchange, when its own
//!    `generate_sync_message` returns `None`.
//! 2. **A client must start each poll with a fresh `SyncState` too.** Automerge's
//!    protocol assumes a live connection where the peer *pushes*; a client that keeps
//!    its state across polls believes it is still converged (its heads haven't moved
//!    and the last message said the server agreed) and generates nothing — so it would
//!    never learn about a change another device pushed in the meantime, and the two
//!    devices would silently stop converging. A `SyncState` is a per-exchange
//!    optimization here, not durable state; it is scoped to one poll cycle and thrown
//!    away. (This is what the paired `sync` engine on the client does, and what the
//!    tests below exercise.)
//!
//! # Durability
//!
//! A canonical doc is the one thing here a client may no longer hold, so it is never
//! written in place. Each save stages `{doc_id}/{generation}/snapshot` and then
//! publishes it with a single atomic `manifest` put (the same generation +
//! pointer-flip recipe [`crate::backfill`] and the client's `DocStore` use), sweeping
//! the previous generation only afterwards. A crash before the flip leaves the old
//! generation live; a crash after it leaves the new one complete.
//!
//! Docs written by the backfill have no generation — their snapshot is the flat
//! `{doc_id}/snapshot` key. Readers here fall back to that, so the first sync of a
//! migrated doc reads the backfilled blob and the first save moves it onto a
//! generation.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use automerge::AutoCommit;
use rinch_storage::{FsStore, Store};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// Default location of the canonical Automerge blob store (mirrors the backfill's
/// `PLOTWEB_CRDT_DIR` default).
pub const DEFAULT_CRDT_DIR: &str = "data/crdt";

/// The `projection` marker stamped into the manifest of a `book:` / `user:` document,
/// which really is an Automerge snapshot.
const PROJECTION_V1: &str = "automerge-snapshot-v1";

/// The marker for a `chapter:` / `note:` body.
///
/// Bodies stopped being Automerge documents when the editor's collab seam moved to
/// yrs, but every manifest went on claiming `automerge-snapshot-v1`. Nothing could
/// then tell a body this build can open from one it cannot without trying the open —
/// so a projection change looked exactly like a healthy store until authors' writing
/// quietly stopped being saved. The tag names the format the bytes are actually in,
/// and it must change whenever that format does.
const BODY_PROJECTION_V1: &str = "rinch-editor-collab/yrs-1";

/// The projection this build writes for `doc_id`.
pub fn projection_for(doc_id: &str) -> &'static str {
    if is_body_doc(doc_id) {
        BODY_PROJECTION_V1
    } else {
        PROJECTION_V1
    }
}

/// Whether a stored document was written in the projection this build speaks.
///
/// `false` for every body written before the yrs move — which is the point: it is the
/// cheap, no-load way to find documents that need rebuilding, and the check a write
/// path can afford on every save.
pub fn projection_is_current(doc_id: &str, manifest: &DocManifest) -> bool {
    // An empty tag is a manifest from before the field existed; treat it as foreign
    // rather than assume it matches.
    manifest.projection == projection_for(doc_id)
}

/// Whether the canonical copy of `doc_id` claims the projection this build writes.
///
/// `None` when there is no manifest to ask — no canonical copy, or one a backfill
/// wrote without one.
pub fn canonical_projection_is_current(
    crdt_dir: &Path,
    doc_id: &str,
) -> Result<Option<bool>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    Ok(read_manifest(&store, doc_id)?.map(|m| projection_is_current(doc_id, &m)))
}

/// Per-document serialization for the canonical store.
///
/// Automerge merges commute, but the *read-modify-write of a blob* does not: two
/// devices syncing one doc at once would otherwise race and one's changes would be
/// dropped on the floor. Keyed exactly like [`plotweb_git::BookStore`]'s per-book
/// locks — a std mutex guarding a map of async mutexes, so the map is never held
/// across an await.
#[derive(Clone, Default)]
pub struct DocLocks {
    locks: Arc<StdMutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl DocLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// The lock for one doc-id, creating it on first use.
    pub fn for_doc(&self, doc_id: &str) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(doc_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

/// What went wrong in a sync exchange.
#[derive(Debug)]
pub enum SyncError {
    /// The client's bytes were not a decodable Automerge sync message.
    BadMessage(String),
    /// The blob store could not be read or written.
    Store(String),
    /// The stored canonical document could not be loaded, or the protocol rejected
    /// the message.
    Automerge(String),
    /// The client's document shares no origin with the canonical one, so merging would
    /// concatenate rather than converge (§D8). Nothing was written.
    UnrelatedHistory,
    /// The merge did something a correct client never does (phase P, P3: a pushed
    /// `project:` write — see `plotweb_crdt::project::check_push`). Nothing was written.
    Refused(String),
    /// The stored copy of a body cannot be read, and what was asked would have needed it or
    /// replaced it (`crate::stored_body`). Nothing was written.
    Damaged(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::BadMessage(m) => write!(f, "malformed sync message: {m}"),
            SyncError::Store(m) => write!(f, "crdt store: {m}"),
            SyncError::Automerge(m) => write!(f, "automerge: {m}"),
            SyncError::UnrelatedHistory => {
                write!(f, "document shares no history with the canonical one")
            }
            SyncError::Refused(why) => write!(f, "write refused: {why}"),
            SyncError::Damaged(why) => write!(f, "the stored copy could not be read: {why}"),
        }
    }
}

/// The manifest stored beside each canonical doc.
///
/// Shape-compatible with what [`crate::backfill`] writes (`doc_id` / `type` /
/// `src_sha` / `projection`); sync adds `generation`, `heads` and `synced_at`. The
/// `synced_at` field is also the backfill's **stop sign**: a doc that has been synced
/// must never be re-projected from git, or the server would grow a second,
/// history-disjoint copy of the same content (see `docs/sync-engine-design.md` §D8).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DocManifest {
    #[serde(default)]
    pub doc_id: String,
    #[serde(rename = "type", default)]
    pub doc_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src_sha: Option<String>,
    #[serde(default)]
    pub projection: String,
    /// Live generation directory (`"g1"`), absent for a backfill-written flat blob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    /// Hex change hashes of the canonical doc as of the last save.
    #[serde(default)]
    pub heads: Vec<String>,
    /// Set the first time a client syncs this doc. Presence means "client-owned now".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<String>,
    /// Stable identity of *this chapter's document*, minted once and carried across
    /// every rebuild. It answers the question a state vector cannot: two documents
    /// that share no history may still be the same chapter, rebuilt — which is
    /// reconcilable — or genuinely different documents, which is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<String>,
    /// Bumped every time the canonical document is rebuilt rather than merged into.
    /// A client at a lower epoch is **forked**, not stale: it holds a history the
    /// server deliberately abandoned, and may hold text nothing else has.
    #[serde(default)]
    pub epoch: u64,
    /// When this document first existed (phase F, F3). Stamped on a document's first
    /// save; a document that predates the field gets git's value from
    /// [`backfill_doc_times`] while git still holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// When its content last changed: stamped by every save whose heads differ from
    /// the previous ones, and carried untouched by a save that changes nothing. This is
    /// what replaces git's file mtimes once git is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// A body's yrs state vector (v1, hex), as stored: what a damaged copy is known to have
    /// held, so the device that replaces it can be told whether anything is missing
    /// (`crate::stored_body`). Absent on structure documents and on what older servers wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_vector: Option<String>,
}

impl DocManifest {
    /// The timestamps a save carries forward: `created_at` minted only for a document
    /// with no manifest at all (an old one without the field is left for the backfill),
    /// `updated_at` moved only when the content did.
    fn times_after_save(prev: Option<&DocManifest>, heads: &[String]) -> (Option<String>, Option<String>) {
        match prev {
            None => (Some(now_stamp()), Some(now_stamp())),
            Some(m) => {
                let updated = if m.heads.as_slice() == heads {
                    m.updated_at.clone()
                } else {
                    Some(now_stamp())
                };
                (m.created_at.clone(), updated)
            }
        }
    }
}

/// Carry a document's identity across a save, minting it the first time.
///
/// In the manifest rather than beside it on purpose: the manifest put is the atomic
/// commit point for a generation, so identity and content can never disagree. Written
/// as two files they could, and the unsafe direction — content newer than epoch — is
/// exactly a silent merge of disjoint histories.
fn carry_lineage(prev: Option<&DocManifest>) -> String {
    prev.and_then(|m| m.lineage.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

/// Read a doc's manifest, if it has one.
///
/// Also the backfill's guard: `Some(m)` with `m.synced_at.is_some()` means hands off.
pub fn read_manifest(store: &FsStore, doc_id: &str) -> Result<Option<DocManifest>, SyncError> {
    let key = format!("{doc_id}/manifest");
    let bytes = block_on(store.get(&key)).map_err(|e| SyncError::Store(e.to_string()))?;
    Ok(bytes.and_then(|b| serde_json::from_slice::<DocManifest>(&b).ok()))
}

/// Load a doc's canonical snapshot bytes: the live generation's, or the flat blob a
/// backfill wrote, or `None` when the server has never held this doc.
pub(crate) fn load_snapshot(
    store: &FsStore,
    doc_id: &str,
    manifest: Option<&DocManifest>,
) -> Result<Option<Vec<u8>>, SyncError> {
    let key = match manifest.and_then(|m| m.generation.as_deref()) {
        Some(generation) => format!("{doc_id}/{generation}/snapshot"),
        None => format!("{doc_id}/snapshot"),
    };
    block_on(store.get(&key)).map_err(|e| SyncError::Store(e.to_string()))
}

/// Publish `doc`'s snapshot as a fresh generation and make it live with one atomic
/// manifest put, then sweep everything the new generation replaced.
/// `synced_at` is passed in rather than stamped here, because who owns a document is
/// not a property of saving it. A client exchange takes ownership; a server-applied
/// REST edit must leave ownership exactly as it found it, or an ordinary save would
/// silently take a document away from the backfill that maintains it.
fn save_snapshot(
    store: &FsStore,
    doc_id: &str,
    doc_type: &str,
    prev: Option<&DocManifest>,
    snapshot: &[u8],
    heads: Vec<String>,
    synced_at: Option<String>,
) -> Result<(), SyncError> {
    save_snapshot_dated(store, doc_id, doc_type, prev, snapshot, heads, synced_at, true)
}

/// [`save_snapshot`]; `edited`: whether a change of content moves `updated_at` (all but
/// bookkeeping: [`SyncRoundResult::only_bookkeeping`]).
#[allow(clippy::too_many_arguments)]
fn save_snapshot_dated(
    store: &FsStore,
    doc_id: &str,
    doc_type: &str,
    prev: Option<&DocManifest>,
    snapshot: &[u8],
    heads: Vec<String>,
    synced_at: Option<String>,
    edited: bool,
) -> Result<(), SyncError> {
    let generation = next_gen(prev.and_then(|m| m.generation.as_deref()));
    let snap_key = format!("{doc_id}/{generation}/snapshot");
    block_on(store.put(&snap_key, snapshot)).map_err(|e| SyncError::Store(e.to_string()))?;

    let (created_at, updated_at) = match prev {
        Some(m) if !edited => (m.created_at.clone(), m.updated_at.clone()),
        _ => DocManifest::times_after_save(prev, &heads),
    };
    let manifest = DocManifest {
        doc_id: doc_id.to_string(),
        doc_type: prev
            .map(|m| m.doc_type.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| doc_type.to_string()),
        src_sha: prev.and_then(|m| m.src_sha.clone()),
        projection: projection_for(doc_id).to_string(),
        generation: Some(generation.clone()),
        heads,
        synced_at,
        lineage: Some(carry_lineage(prev)),
        // An ordinary save continues the document; only a rebuild forks it.
        epoch: prev.map(|m| m.epoch).unwrap_or(0),
        created_at,
        updated_at,
        state_vector: is_body_doc(doc_id).then(|| crate::stored_body::state_of(snapshot)).flatten(),
    };
    let encoded =
        serde_json::to_vec(&manifest).map_err(|e| SyncError::Store(format!("encode: {e}")))?;

    // Atomic commit point: this single put publishes the new generation.
    put_manifest(&store, doc_id, &encoded)
        .map_err(|e| SyncError::Store(e.to_string()))?;

    sweep_except(store, doc_id, &generation)?;
    Ok(())
}

/// Delete every key for this doc except the manifest, the `src-sha` (the backfill's
/// idempotency record) and the live generation. Best-effort: a failed sweep leaves
/// garbage, never an unreadable doc, so it is not fatal.
fn sweep_except(store: &FsStore, doc_id: &str, keep_gen: &str) -> Result<(), SyncError> {
    let keep = format!("{doc_id}/{keep_gen}/");
    let manifest = format!("{doc_id}/manifest");
    let src_sha = format!("{doc_id}/src-sha");
    let keys = block_on(store.list(&format!("{doc_id}/")))
        .map_err(|e| SyncError::Store(e.to_string()))?;
    for key in keys {
        if key == manifest || key == src_sha || key.starts_with(&keep) {
            continue;
        }
        let _ = block_on(store.delete(&key));
    }
    Ok(())
}

/// `"g3"` → `"g4"`; no previous generation → `"g0"`.
fn next_gen(prev: Option<&str>) -> String {
    let n = prev
        .and_then(|g| g.strip_prefix('g'))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| n + 1)
        .unwrap_or(0);
    format!("g{n}")
}

pub fn now_stamp() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Run one round of the sync protocol for `doc_id` against the canonical store.
///
/// Blocking (the `FsStore` futures resolve on first poll and the Automerge work is
/// CPU-bound), so callers run it on a blocking thread. Returns the reply message's
/// bytes — empty only if the protocol genuinely had nothing to say.
///
/// A doc the server has never seen is created from the client's message: that is the
/// "client pushes local as canonical" case (a doc created offline, or one the
/// migration flagged and left git-only). Route-level authorization decides *whether*
/// this doc-id is allowed to exist at all — this function never sees an unvetted id.
/// The heads (change frontier) the server holds for each of `doc_ids` that it has a
/// canonical copy of. Ids with no canonical document are simply absent.
///
/// Lets a client skip documents it is already level with instead of paying a round
/// trip per document per poll — the difference between a constant trickle and a burst
/// of requests for a book with many chapters. Read from the manifests; no document is
/// loaded.
///
/// `unclaimed`: list bodies no device has synced yet too. Only where the canonical copy is
/// the live text whoever wrote it (a project-backed book's: an import, a draft, a note of
/// the agent's), never one a backfill left behind while git moved on. Whoever fetches one
/// claims it ([`claim_as_is`]).
pub fn canonical_heads(
    crdt_dir: &Path,
    doc_ids: &[String],
    unclaimed: bool,
) -> Result<HashMap<String, Vec<String>>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let mut out = HashMap::new();
    for doc_id in doc_ids {
        if let Some(manifest) = read_manifest(&store, doc_id)? {
            // Only **client-owned** documents are listed. A pristine backfill blob is
            // frozen at backfill time while git kept moving, so a client that cached
            // it would show backfill-era text — and, because a local body doc wins
            // over the REST copy when a chapter is opened, would then autosave that
            // stale text over the current content. Such a document becomes safe to
            // share only once a device claims it (`adopt`), which republishes it from
            // git-current content.
            if manifest.synced_at.is_none() && !(unclaimed && is_body_doc(doc_id)) {
                continue;
            }
            out.insert(doc_id.clone(), manifest.heads);
        }
    }
    Ok(out)
}

/// The canonical document's full snapshot bytes, or `None` when the server has never
/// held this document. Read-only. The bytes as they are: whoever reads a body asks
/// [`canonical_body`], which knows a damaged copy from none.
pub fn canonical_snapshot(crdt_dir: &Path, doc_id: &str) -> Result<Option<Vec<u8>>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, doc_id)?;
    load_snapshot(&store, doc_id, manifest.as_ref())
}

/// A body's stored bytes with the heads recorded for them; `None` when nothing was ever
/// stored, [`SyncError::Damaged`] when something was and it cannot be read
/// (`crate::stored_body`). With or without the document's lock.
pub fn canonical_body(crdt_dir: &Path, doc_id: &str) -> Result<Option<(Vec<u8>, Vec<String>)>, SyncError> {
    use crate::stored_body::{read, Stored};
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    match read(&store, doc_id)? {
        Stored::Absent => Ok(None),
        Stored::Whole { bytes, manifest } => Ok(Some((bytes, manifest.map(|m| m.heads).unwrap_or_default()))),
        Stored::Damaged(d) => Err(SyncError::Damaged(format!("{doc_id}: {}", d.why))),
    }
}

/// A document's heads as its manifest records them (Automerge change hashes for a
/// `book:` document, [`body_fingerprint`] for a body), or `None` when the store holds
/// no manifest for it. Read-only, and no document is loaded: what a checkpoint compares
/// to decide whether a document moved since the last one (phase F, F5).
pub fn doc_heads(crdt_dir: &Path, doc_id: &str) -> Result<Option<Vec<String>>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    Ok(read_manifest(&store, doc_id)?.map(|m| m.heads))
}

/// What a document's manifest says of it. As [`doc_heads`], nothing else is read.
pub fn doc_manifest(crdt_dir: &Path, doc_id: &str) -> Result<Option<DocManifest>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    read_manifest(&store, doc_id)
}

/// Every manifest write in this process, counted per document (phase P, P7c review): the
/// binder guard's cache key (`binder::Binder`), so asking whether a book is a binder book
/// never opens the store while its project has not moved, and what `text_marks` knows of a
/// body's. A count only grows; two stores in one process (tests) share it, which only costs
/// a re-check.
static DOC_WRITES: std::sync::LazyLock<StdMutex<HashMap<String, u64>>> =
    std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// How many times this process has written (or deleted) `doc_id`'s manifest; 0 if never.
pub fn doc_writes(doc_id: &str) -> u64 {
    DOC_WRITES
        .lock()
        .map(|m| m.get(doc_id).copied().unwrap_or(0))
        .unwrap_or(0)
}

/// [`doc_writes`] of a `project:` document.
pub fn project_writes(doc_id: &str) -> u64 {
    doc_writes(doc_id)
}

fn count_write(doc_id: &str) {
    if let Ok(mut m) = DOC_WRITES.lock() {
        *m.entry(doc_id.to_string()).or_insert(0) += 1;
    }
}

/// Publish a manifest (the commit point of a generation), counting it ([`doc_writes`]).
fn put_manifest(store: &FsStore, doc_id: &str, encoded: &[u8]) -> Result<(), rinch_storage::StorageError> {
    let done = block_on(store.put(&format!("{doc_id}/manifest"), encoded));
    count_write(doc_id);
    done
}

/// A document's snapshot bytes together with the heads of that same generation, read
/// from one manifest so the two cannot disagree. `None` when the store has no copy.
/// The caller holds the document's lock, so no save sweeps the generation mid-read.
pub fn snapshot_with_heads(
    crdt_dir: &Path,
    doc_id: &str,
) -> Result<Option<(Vec<u8>, Vec<String>)>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, doc_id)?;
    let heads = manifest.as_ref().map(|m| m.heads.clone()).unwrap_or_default();
    Ok(load_snapshot(&store, doc_id, manifest.as_ref())?.map(|bytes| (bytes, heads)))
}

/// Raw key/value access to the canonical store, for data that is not a sync document
/// (F4's frozen beta copies). Keys under `_`-prefixed roots are never doc ids, so no
/// sync, sweep or backfill path touches them.
pub fn store_get(crdt_dir: &Path, key: &str) -> Result<Option<Vec<u8>>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    block_on(store.get(key)).map_err(|e| SyncError::Store(e.to_string()))
}

/// See [`store_get`].
/// Every key under `prefix` in the store at `crdt_dir`.
pub fn store_list(crdt_dir: &Path, prefix: &str) -> Result<Vec<String>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    block_on(store.list(prefix)).map_err(|e| SyncError::Store(e.to_string()))
}

pub fn store_put(crdt_dir: &Path, key: &str, bytes: &[u8]) -> Result<(), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    block_on(store.put(key, bytes)).map_err(|e| SyncError::Store(e.to_string()))
}

/// See [`store_get`].
pub fn store_delete(crdt_dir: &Path, key: &str) -> Result<(), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    block_on(store.delete(key)).map_err(|e| SyncError::Store(e.to_string()))
}

/// Remove every key of a canonical document — its manifest, generations, flat blob,
/// `src-sha` and word-count cache. For deleting a whole book once git is no longer a
/// copy of it (phase F, F6); nothing else deletes documents. Returns how many keys
/// went. The caller holds the document's lock.
pub fn delete_doc(crdt_dir: &Path, doc_id: &str) -> Result<usize, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let keys = block_on(store.list(&format!("{doc_id}/")))
        .map_err(|e| SyncError::Store(e.to_string()))?;
    // The manifest first: it is what publishes a generation, so once it is gone the
    // document reads as absent even if the sweep below is interrupted.
    let (manifest, rest): (Vec<String>, Vec<String>) = keys
        .into_iter()
        .partition(|k| *k == format!("{doc_id}/manifest"));
    let mut removed = 0;
    for key in manifest.iter().chain(rest.iter()) {
        block_on(store.delete(key)).map_err(|e| SyncError::Store(e.to_string()))?;
        removed += 1;
        count_write(doc_id);
    }
    Ok(removed)
}

/// A document's timestamps as the manifest records them, `(created_at, updated_at)`.
/// Either is `None` for a document that predates F3 and has not been backfilled, and
/// both are for a document the store has never held.
pub fn doc_times(crdt_dir: &Path, doc_id: &str) -> Result<(Option<String>, Option<String>), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    Ok(read_manifest(&store, doc_id)?
        .map(|m| (m.created_at, m.updated_at))
        .unwrap_or((None, None)))
}

/// Fill in timestamps a manifest is missing, from the values git has been serving.
/// Never overwrites one the manifest already has, and never touches anything else.
/// Returns whether it wrote.
///
/// The caller holds the document's lock: this is a read-modify-write of the manifest,
/// the same commit point every save goes through.
pub fn backfill_doc_times(
    crdt_dir: &Path,
    doc_id: &str,
    created_at: &str,
    updated_at: &str,
) -> Result<bool, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let Some(m) = read_manifest(&store, doc_id)? else {
        return Ok(false);
    };
    let fill = |have: &Option<String>, git: &str| match have {
        Some(v) => Some(v.clone()),
        None if !git.is_empty() => Some(git.to_string()),
        None => None,
    };
    let filled = DocManifest {
        created_at: fill(&m.created_at, created_at),
        updated_at: fill(&m.updated_at, updated_at),
        ..m.clone()
    };
    if filled.created_at == m.created_at && filled.updated_at == m.updated_at {
        return Ok(false);
    }
    let encoded =
        serde_json::to_vec(&filled).map_err(|e| SyncError::Store(format!("encode: {e}")))?;
    put_manifest(&store, doc_id, &encoded)
        .map_err(|e| SyncError::Store(e.to_string()))?;
    Ok(true)
}

/// A body document's word count, counted the way every count in the product is
/// (`plotweb_git::chapter::count_words`) and cached per generation.
///
/// The cache lives inside the live generation's directory, so every save — which
/// publishes a new generation and sweeps the old one — invalidates it with no extra
/// bookkeeping, and a list of chapters only opens the bodies that changed. A racing
/// save at worst leaves one orphaned cache file under a generation it has already
/// replaced, which the next save sweeps. `None` when the store has no such document or
/// it cannot be read: a damaged body has the count last taken of it, or none, never 0.
pub fn body_word_count(crdt_dir: &Path, doc_id: &str) -> Result<Option<u64>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, doc_id)?;
    // A backfill-written flat blob has no generation, and the backfill rewrites it in
    // place when git's source changes, so its cache is keyed by that source's sha
    // instead. Either way the directory is swept by the first real save.
    let generation = match manifest.as_ref() {
        Some(DocManifest { generation: Some(g), .. }) => g.clone(),
        Some(DocManifest { src_sha: Some(sha), .. }) => format!("flat-{sha}"),
        _ => "flat".to_string(),
    };
    let key = format!("{doc_id}/{generation}/wordcount");
    if let Some(bytes) = block_on(store.get(&key)).map_err(|e| SyncError::Store(e.to_string()))?
        && let Some(count) = std::str::from_utf8(&bytes).ok().and_then(|s| s.trim().parse().ok())
    {
        return Ok(Some(count));
    }
    let bytes = match canonical_body(crdt_dir, doc_id) {
        Ok(Some((bytes, _))) => bytes,
        Ok(None) | Err(SyncError::Damaged(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let Ok(content) = plotweb_crdt::materialize_body(&bytes) else {
        return Ok(None);
    };
    let count = plotweb_git::chapter::count_words(&content);
    // Best-effort: an unwritable cache only costs the next read a recount.
    let _ = block_on(store.put(&key, count.to_string().as_bytes()));
    Ok(Some(count))
}

/// Clear a document's ownership without touching its bytes, making it provisional
/// again so the next client to sync *claims* it rather than merging into it.
///
/// The lighter half of [`replace_canonical_from_git`], for the case where the server
/// has just discovered it cannot read this document at all. It cannot project a
/// replacement from git in the middle of somebody's save, but it can stop the document
/// claiming to be under a sync engine's care — which is what makes a REST write stand
/// down. Leaving that claim in place is how both writers defer to each other and the
/// edit reaches neither.
pub fn disown_canonical(crdt_dir: &Path, doc_id: &str) -> Result<bool, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let Some(mut manifest) = read_manifest(&store, doc_id)? else {
        return Ok(false);
    };
    if manifest.synced_at.is_none() {
        return Ok(false);
    }
    manifest.synced_at = None;
    let encoded =
        serde_json::to_vec(&manifest).map_err(|e| SyncError::Store(format!("encode: {e}")))?;
    put_manifest(&store, doc_id, &encoded)
        .map_err(|e| SyncError::Store(e.to_string()))?;
    Ok(true)
}

/// Replace a canonical document with a fresh projection of git, and **clear its
/// ownership** so it is provisional again.
///
/// The escape hatch for a document a client owns that git disagrees with, used by
/// [`crate::reconcile`] once a human has decided git is right. Clearing `synced_at` is
/// the load-bearing half: it puts the document back in the state where the next client
/// to sync *claims* it (§D8) rather than merging into it, which is what stops the new
/// canonical history and a client's old one being concatenated.
pub fn replace_canonical_from_git(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    bytes: &[u8],
) -> Result<(), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let prev = read_manifest(&store, doc_id)?;
    let heads = if is_body_doc(doc_id) {
        vec![body_fingerprint(bytes)]
    } else {
        AutoCommit::load(bytes)
            .map_err(|e| SyncError::Automerge(format!("projection did not load: {e}")))?
            .get_heads()
            .iter()
            .map(|h| h.to_string())
            .collect()
    };

    // Keep what is about to be replaced. The rebuild is the moment a device's history
    // is orphaned, and the copy being discarded here is the only server-side record of
    // what those devices were syncing against — on 2026-08-29 nothing kept it, and the
    // only surviving copy was in one browser's IndexedDB.
    let epoch = prev.as_ref().map(|m| m.epoch).unwrap_or(0) + 1;
    // If it cannot be kept, nothing is replaced.
    let unreadable = if is_body_doc(doc_id) {
        matches!(crate::stored_body::read(&store, doc_id)?, crate::stored_body::Stored::Damaged(_))
    } else {
        let raw = block_on(store.get(&format!("{doc_id}/manifest"))).map_err(|e| SyncError::Store(e.to_string()))?;
        prev.is_none() && raw.is_some()
    };
    if unreadable {
        // Which of its files was the live one may be unknown: all of them.
        crate::stored_body::set_aside(&store, doc_id)?;
    } else if let Some(existing) = load_snapshot(&store, doc_id, prev.as_ref())? {
        let key = format!("_quarantine/{doc_id}/e{epoch}/snapshot");
        block_on(store.put(&key, &existing)).map_err(|e| {
            SyncError::Store(format!("{doc_id}: not replaced, the copy it holds could not be kept aside: {e}"))
        })?;
    }

    let generation = next_gen(prev.as_ref().and_then(|m| m.generation.as_deref()));
    block_on(store.put(&format!("{doc_id}/{generation}/snapshot"), bytes))
        .map_err(|e| SyncError::Store(e.to_string()))?;
    let manifest = DocManifest {
        doc_id: doc_id.to_string(),
        doc_type: doc_type.to_string(),
        src_sha: prev.as_ref().and_then(|m| m.src_sha.clone()),
        projection: projection_for(doc_id).to_string(),
        generation: Some(generation.clone()),
        heads,
        // Deliberately None: the document is provisional again.
        synced_at: None,
        // Same chapter, new history — that distinction is the whole point.
        lineage: Some(carry_lineage(prev.as_ref())),
        epoch,
        // The same chapter, so the same birth; a rebuild is a content change.
        created_at: prev.as_ref().and_then(|m| m.created_at.clone()),
        updated_at: Some(now_stamp()),
        state_vector: is_body_doc(doc_id).then(|| crate::stored_body::state_of(bytes)).flatten(),
    };
    let encoded =
        serde_json::to_vec(&manifest).map_err(|e| SyncError::Store(format!("encode: {e}")))?;
    put_manifest(&store, doc_id, &encoded)
        .map_err(|e| SyncError::Store(e.to_string()))?;
    sweep_except(&store, doc_id, &generation)?;
    Ok(())
}

/// Outcome of a client's bid to take ownership of a document (see [`adopt_doc`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Adoption {
    /// The canonical doc was replaced by the client's; it now owns this document.
    Adopted,
    /// A client already owns this document — use the sync protocol, not adoption.
    AlreadyOwned,
}

/// Let a client replace a **pristine** canonical document with its own.
///
/// Needed only for the migration era, and only for bodies. The phase-C backfill
/// projected each git document into an Automerge doc, but git keeps moving: every
/// REST save since is in git and *not* in that blob, so the canonical copy of a body
/// is frozen at backfill time. Neither of the obvious moves is safe:
///
/// - **Merging** the client's doc with the backfilled one concatenates rather than
///   deduplicates — they share no history (`docs/sync-engine-design.md` §D8), so the
///   author would see their chapter twice.
/// - **Adopting the server's** could hand back backfill-era text, older than git, and
///   the client's autosave would then write that over the current content.
///
/// So the backfill blob is treated as **provisional**: the first client to sync a
/// document replaces it with its own git-current doc and takes ownership. Afterwards
/// (`synced_at` present) this returns [`Adoption::AlreadyOwned`] and callers must use
/// the sync protocol — adoption would discard a peer's changes.
pub fn adopt_doc(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    full_doc: &[u8],
) -> Result<Adoption, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;

    let mut manifest = read_manifest(&store, doc_id)?;
    if manifest.as_ref().is_some_and(|m| m.synced_at.is_some()) {
        return Ok(Adoption::AlreadyOwned);
    }
    // Over a body that cannot be read, only a copy with its text in it, and only once what
    // is there has been set aside.
    if is_body_doc(doc_id)
        && let crate::stored_body::Stored::Damaged(damage) = crate::stored_body::read(&store, doc_id)?
    {
        crate::stored_body::accept(doc_id, &damage, full_doc)?;
        crate::stored_body::set_aside(&store, doc_id)?;
        manifest = Some(damage.succeeded());
    }

    // Validate before writing: a doc we can't load is not a doc we should canonicalize.
    // Bodies are yrs (rinch #190), structure docs are Automerge — validate as whichever
    // this is, and record the matching fingerprint.
    let heads: Vec<String> = if is_body_doc(doc_id) {
        use yrs::updates::decoder::Decode;
        use yrs::Transact;
        let doc = yrs::Doc::new();
        let update = yrs::Update::decode_v1(full_doc)
            .map_err(|e| SyncError::BadMessage(format!("not a yrs update: {e}")))?;
        doc.transact_mut()
            .apply_update(update)
            .map_err(|e| SyncError::BadMessage(format!("unusable yrs document: {e}")))?;
        crate::text_marks::check(None, full_doc)?;
        vec![body_fingerprint(full_doc)]
    } else {
        let mut doc = AutoCommit::load(full_doc).map_err(|e| {
            SyncError::BadMessage(format!("not a loadable Automerge document: {e}"))
        })?;
        doc.get_heads().iter().map(|h| h.to_string()).collect()
    };

    save_snapshot(
        &store,
        doc_id,
        doc_type,
        manifest.as_ref(),
        full_doc,
        heads,
        Some(now_stamp()),
    )?;
    Ok(Adoption::Adopted)
}

/// The outcome of one sync round: what to send back, and whether the client's message
/// actually moved the canonical document. The caller needs the second part to know
/// whether git is now owed a mirror write.
#[derive(Debug)]
pub struct SyncRoundResult {
    pub reply: Vec<u8>,
    pub changed: bool,
    /// Whether it did only bookkeeping (a word goal, or the words written toward one:
    /// [`plotweb_crdt::project::goal`]; what a manuscript's new beta links start from:
    /// [`plotweb_crdt::project::link_defaults`]; its spellcheck switch:
    /// [`plotweb_crdt::project::spellcheck`]). Stored and synced as any change,
    /// but no edit of the project: its `updated_at` stays, and no version is recorded.
    pub only_bookkeeping: bool,
}

pub fn sync_round(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    incoming: &[u8],
) -> Result<SyncRoundResult, SyncError> {
    sync_round_inner(
        crdt_dir,
        doc_id,
        doc_type,
        incoming,
        None::<fn(&AutoCommit, &AutoCommit) -> Result<(), SyncError>>,
    )
}

/// [`sync_round`], with `check` asked about the merge before anything is saved: it gets
/// the stored document and the merged one (in memory), and an `Err` ends the whole
/// round with nothing written ([`SyncError::Refused`] for a refusal, any other error
/// for a check that could not be made) — the canonical copy stays
/// exactly as it was. Phase P, P3: how a pushed `project:` write is validated.
pub fn sync_round_checked(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    incoming: &[u8],
    check: impl FnOnce(&AutoCommit, &AutoCommit) -> Result<(), SyncError>,
) -> Result<SyncRoundResult, SyncError> {
    sync_round_inner(crdt_dir, doc_id, doc_type, incoming, Some(check))
}

/// The round itself. `check`, when there is one, costs a fork of the stored state, and
/// only when the round moved the heads: every other round (every `book:`/`user:`
/// round, every pull) copies nothing.
fn sync_round_inner(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    incoming: &[u8],
    check: Option<impl FnOnce(&AutoCommit, &AutoCommit) -> Result<(), SyncError>>,
) -> Result<SyncRoundResult, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;

    let manifest = read_manifest(&store, doc_id)?;
    let snapshot = load_snapshot(&store, doc_id, manifest.as_ref())?;
    let mut doc = match snapshot {
        Some(bytes) => AutoCommit::load(&bytes)
            .map_err(|e| SyncError::Automerge(format!("load canonical {doc_id}: {e}")))?,
        None => AutoCommit::new(),
    };

    let before = doc.get_heads();
    let roots_before = root_changes(&mut doc);

    let message =
        SyncMessage::decode(incoming).map_err(|e| SyncError::BadMessage(e.to_string()))?;
    let mut state = SyncState::new();
    doc.sync()
        .receive_sync_message(&mut state, message)
        .map_err(|e| SyncError::Automerge(e.to_string()))?;

    // §D8, for structure documents. The merge above has happened in memory only; if it
    // brought in a history that shares no origin with the canonical one, nothing of it
    // is saved.
    if merge_adds_an_origin(&roots_before, &root_changes(&mut doc)) {
        return Err(SyncError::UnrelatedHistory);
    }
    if let Some(check) = check
        && doc.get_heads() != before
    {
        // The stored state, rebuilt from the merged history at the old heads (a fork,
        // not a clone of the whole document before every round).
        let stored = doc
            .fork_at(&before)
            .map_err(|e| SyncError::Automerge(format!("fork at the stored heads: {e}")))?;
        check(&stored, &doc)?;
    }

    let reply = doc
        .sync()
        .generate_sync_message(&mut state)
        .map(SyncMessage::encode)
        .unwrap_or_default();

    let changed = doc.get_heads() != before;
    let only_bookkeeping = changed
        && doc_type == PROJECT_DOC_TYPE
        && manifest.is_some()
        && plotweb_crdt::project::goal::moved_only_bookkeeping(&mut doc, &before);
    if changed {
        // The client moved the canonical doc: republish it.
        let heads = doc.get_heads().iter().map(|h| h.to_string()).collect();
        let snapshot = doc.save();
        save_snapshot_dated(
            &store,
            doc_id,
            doc_type,
            manifest.as_ref(),
            &snapshot,
            heads,
            Some(now_stamp()),
            !only_bookkeeping,
        )?;
    } else {
        // A pure *pull* — no snapshot rewrite, but the doc still becomes client-owned.
        stamp_owned(&store, doc_id, manifest.as_ref())?;
    }

    Ok(SyncRoundResult { reply, changed, only_bookkeeping })
}

/// Record that a client holds this document's history, if it is not recorded: re-projecting
/// it from git, or letting another device put its own document in its place ([`adopt_doc`]),
/// would fork a second, disjoint history that merges by concatenation (§D8).
fn stamp_owned(store: &FsStore, doc_id: &str, manifest: Option<&DocManifest>) -> Result<(), SyncError> {
    let Some(m) = manifest.filter(|m| m.synced_at.is_none()) else { return Ok(()) };
    let stamped = DocManifest { synced_at: Some(now_stamp()), ..m.clone() };
    let encoded = serde_json::to_vec(&stamped).map_err(|e| SyncError::Store(format!("encode: {e}")))?;
    put_manifest(store, doc_id, &encoded).map_err(|e| SyncError::Store(e.to_string()))
}

/// A device is about to be given `doc_id` whole, as it is, or something kept elsewhere
/// points into it (`crate::beta_anchors`): from here on it is the history
/// every device joins ([`stamp_owned`]). The caller holds the document's lock.
pub fn claim_as_is(crdt_dir: &Path, doc_id: &str) -> Result<(), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    stamp_owned(&store, doc_id, read_manifest(&store, doc_id)?.as_ref())
}

/// The document's origins: every change with no dependencies.
///
/// A document grown from one seed has exactly one. Two or more means two seeds were
/// joined at some point, which no amount of further syncing will ever reconcile.
fn root_changes(doc: &mut AutoCommit) -> std::collections::BTreeSet<automerge::ChangeHash> {
    doc.get_changes(&[])
        .iter()
        .filter(|change| change.deps().is_empty())
        .map(|change| change.hash())
        .collect()
}

/// Whether a merge joined the canonical document to a history that shares no origin
/// with it.
///
/// The Automerge counterpart of the yrs [`histories_are_unrelated`] check, and it exists
/// for the same reason (§D8): a client whose `book:` document was seeded from REST
/// rather than pulled from the server shares no ancestry with the canonical one, and
/// Automerge merges the two by *concatenation* — the book comes back with every chapter
/// twice, in an order neither device asked for.
///
/// Concurrent heads do not indicate this; two devices editing at once produce those
/// routinely. What does is an origin the canonical document did not already have.
///
/// It asks what the merge **added**, not how many origins the result has. A canonical
/// document already holding two (joined before this check existed — production had a
/// `user:` index like that) is something no device can fix by syncing. Counting
/// origins refused every device's every round on it, and each device then replaced its
/// copy with the canonical one, added the same change again, and was refused again:
/// a loop that also left a rescued copy on disk each time. A device that installed the
/// canonical copy builds on the origins it already has, and that is now accepted.
///
/// With no canonical document yet, the first push establishes it, and still must not
/// bring two origins with it.
fn merge_adds_an_origin(
    before: &std::collections::BTreeSet<automerge::ChangeHash>,
    after: &std::collections::BTreeSet<automerge::ChangeHash>,
) -> bool {
    if before.is_empty() {
        after.len() > 1
    } else {
        !after.is_subset(before)
    }
}

/// Single-poll drive of a `!Send` [`FsStore`] future — the native backend does its
/// blocking work on first poll and resolves immediately (same pattern as
/// [`crate::backfill`] and the client's `local_store`). `Pending` is unreachable here.
pub(crate) fn block_on<F: Future>(fut: F) -> F::Output {
    fn noop(_: *const ()) {}
    fn clone_raw(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone_raw, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = Box::pin(fut);
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("fs-backed storage future unexpectedly pended"),
    }
}

// ── Body documents: yrs (rinch #190) ─────────────────────────────────────────
//
// The editor's CRDT moved from Automerge to yrs, so `chapter:` / `note:` documents
// are yrs updates while `book:` / `user:` — which PlotWeb builds itself — stay
// Automerge. The canonical store holds both; the doc-id prefix says which.
//
// yrs reconciles with a state vector and a diff rather than a multi-round protocol,
// which suits a stateless HTTP server better than Automerge's did: no per-peer state
// to fake, and an exchange is a fixed two steps (ask with a state vector, answer with
// the update the asker lacks; then send back what the answerer lacks).

/// Whether `doc_id` names a body document (editor-owned, therefore yrs).
///
/// `node:` is the body of a node created in a project (phase P): a project names each
/// node's body document explicitly, and new ones get that prefix. Which book a body
/// belongs to, and whether it reads as a chapter or a note, comes from the project, not
/// from the prefix (see `routes::sync`); this only says what format the bytes are in.
pub fn is_body_doc(doc_id: &str) -> bool {
    doc_id.starts_with("chapter:") || doc_id.starts_with("note:") || doc_id.starts_with("node:")
}

/// The canonical yrs document for `doc_id`, as an exchange or an update meets it.
enum BodyDoc {
    /// Stored and readable; or nothing stored yet (`existed` false, the document empty).
    Usable { doc: yrs::Doc, existed: bool },
    /// Stored, and it cannot be read.
    Damaged(crate::stored_body::Damage),
}

/// Load the canonical yrs document for `doc_id`.
///
/// A copy that does not decode (an Automerge blob from before the yrs move is one) is
/// damage, never absence: it is replaced only by a copy with its text in it, and set aside
/// first (`crate::stored_body`).
fn load_body_doc(store: &FsStore, doc_id: &str) -> Result<BodyDoc, SyncError> {
    use crate::stored_body::{decode, read, Damage, Stored};
    Ok(match read(store, doc_id)? {
        Stored::Absent => BodyDoc::Usable { doc: yrs::Doc::new(), existed: false },
        Stored::Whole { bytes, manifest } => match decode(&bytes) {
            Ok(doc) => BodyDoc::Usable { doc, existed: true },
            Err(e) => BodyDoc::Damaged(Damage::undecodable(e, manifest)),
        },
        Stored::Damaged(damage) => BodyDoc::Damaged(damage),
    })
}

/// The whole document as one update — how a body is stored and handed out.
fn body_bytes(doc: &yrs::Doc) -> Vec<u8> {
    use yrs::{ReadTxn, StateVector, Transact};
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// The answer to a client's state vector.
pub enum BodyExchange {
    /// The update the client is missing, plus our state vector so it can work out what
    /// *we* are missing.
    Diff { diff: Vec<u8>, state_vector: Vec<u8> },
    /// The client's document and ours share no history at all. Merging them would
    /// concatenate rather than deduplicate, so the client must replace its copy.
    Unrelated,
}

/// Do these two documents share any history?
///
/// A yrs document's state vector is keyed by the client id that made each change, so
/// two documents built independently — the classic case being one seeded from REST on
/// a device and one projected from git on the server — carry entirely disjoint id
/// sets. Any shared id means one descends from the other (or both from a common
/// ancestor), which is exactly the condition under which merging is meaningful.
///
/// Empty on either side is *not* disjoint: a client with no document yet, or a server
/// that has never held one, has nothing to conflict with and takes the ordinary path.
pub(crate) fn histories_are_unrelated(client_sv: &yrs::StateVector, server_sv: &yrs::StateVector) -> bool {
    if client_sv.is_empty() || server_sv.is_empty() {
        return false;
    }
    !client_sv
        .iter()
        .any(|(client_id, _)| server_sv.contains_client(client_id))
}

/// Answer a client's state vector. Purely a read — the canonical document is
/// untouched, so any number of devices can ask concurrently.
pub fn body_exchange(
    crdt_dir: &Path,
    doc_id: &str,
    client_state_vector: &[u8],
) -> Result<BodyExchange, SyncError> {
    use yrs::updates::decoder::Decode;
    use yrs::updates::encoder::Encode;
    use yrs::{ReadTxn, StateVector, Transact};

    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    // A damaged copy answers as one holding nothing, so the device sends all of its own;
    // whether that may take its place is `body_apply_told`'s to say.
    let doc = match load_body_doc(&store, doc_id)? {
        BodyDoc::Usable { doc, .. } => doc,
        BodyDoc::Damaged(_) => yrs::Doc::new(),
    };

    let client_sv = StateVector::decode_v1(client_state_vector)
        .map_err(|e| SyncError::BadMessage(format!("not a state vector: {e}")))?;
    let txn = doc.transact();
    let server_sv = txn.state_vector();

    // Detecting this here, from the documents themselves, is what makes §D8 a fact
    // rather than a guess: the client's own record of whether it has "synced before"
    // can be wrong after the canonical document is replaced (a reconcile resolving in
    // git's favour does exactly that), and merging on a wrong guess duplicates the
    // author's prose.
    if histories_are_unrelated(&client_sv, &server_sv) {
        return Ok(BodyExchange::Unrelated);
    }

    Ok(BodyExchange::Diff {
        diff: txn.encode_diff_v1(&client_sv),
        state_vector: server_sv.encode_v1(),
    })
}

/// What a client's update did to a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyApplied {
    /// Whether the document moved. yrs is idempotent about updates it already has, so a
    /// repeat delivery is a no-op rather than a duplication.
    pub changed: bool,
    /// It took the place of a copy that could not be read (`crate::stored_body`).
    pub restored: Option<crate::stored_body::Restored>,
}

/// [`body_apply_told`], for a caller that only asks whether the document moved.
pub fn body_apply(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    update: &[u8],
) -> Result<bool, SyncError> {
    Ok(body_apply_told(crdt_dir, doc_id, doc_type, update)?.changed)
}

/// Apply a client's update to the canonical body document and republish it. Over a copy that
/// cannot be read it is refused ([`SyncError::Damaged`]) unless it stands by itself, and
/// what was there is set aside first. The caller holds the document's lock.
pub fn body_apply_told(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    update: &[u8],
) -> Result<BodyApplied, SyncError> {
    use yrs::updates::decoder::Decode;
    use yrs::Transact;

    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let (doc, existed, damage) = match load_body_doc(&store, doc_id)? {
        BodyDoc::Usable { doc, existed } => (doc, existed, None),
        BodyDoc::Damaged(damage) => (yrs::Doc::new(), false, Some(damage)),
    };

    // Rebuilt since this device asked what the server lacks (a version restored over a copy
    // that could not be read, say): what it sends is then the whole of another document.
    if existed
        && read_manifest(&store, doc_id)?.is_some_and(|m| m.epoch > 0)
        && crate::stored_body::stands_apart(&doc, update)
    {
        return Err(SyncError::UnrelatedHistory);
    }

    let update = yrs::Update::decode_v1(update)
        .map_err(|e| SyncError::BadMessage(format!("not a yrs update: {e}")))?;
    let before = body_bytes(&doc);
    {
        let mut txn = doc.transact_mut();
        txn.apply_update(update)
            .map_err(|e| SyncError::Automerge(format!("apply update: {e}")))?;
    }
    let after = body_bytes(&doc);
    if existed && after == before {
        return Ok(BodyApplied { changed: false, restored: None });
    }
    crate::text_marks::check(existed.then_some(&before), &after)?;

    let (manifest, restored) = match damage {
        None => (read_manifest(&store, doc_id)?, None),
        Some(damage) => {
            let restored = crate::stored_body::accept(doc_id, &damage, &after)?;
            crate::stored_body::set_aside(&store, doc_id)?;
            println!("[damaged] {doc_id}: replaced by a device's copy ({})", restored.word());
            (Some(damage.succeeded()), Some(restored))
        }
    };
    save_snapshot(
        &store,
        doc_id,
        doc_type,
        manifest.as_ref(),
        &after,
        // yrs has no head hashes; the fingerprint below is what a sweep compares.
        vec![body_fingerprint(&after)],
        Some(now_stamp()),
    )?;
    Ok(BodyApplied { changed: true, restored })
}

/// Apply REST-shaped `content` to a body document as an **edit**, preserving both its
/// history and its ownership.
///
/// The server-side write path cutover needs: once the canonical document is the source
/// of truth, a save arriving over REST — from any client not syncing that document —
/// has to land inside it. [`plotweb_crdt::apply_content`] derives the change from
/// before/after models, so the result descends from what every synced device already
/// holds and merges as an ordinary edit. Replacing the bytes instead would orphan them.
///
/// Ownership is carried through untouched: applying a REST write is not a client taking
/// the document, and marking it so would quietly remove it from the backfill's care.
///
/// Wired to the write path for cut-over books only (`routes::apply_cutover_body`).
/// Which writes land here is the cutover flag's business, and getting it wrong
/// double-applies: a client that both saves over REST *and* syncs would contribute the
/// same edit twice, once as its own change and once as the server's. The rule that
/// avoids it — a syncing client stops REST-writing the bodies it syncs — belongs with
/// the flag.
pub fn apply_body_content(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    content: &str,
    kind: plotweb_crdt::BodyKind,
) -> Result<bool, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    // A copy that cannot be read is an error, never "nothing stored yet".
    let existing = canonical_body(crdt_dir, doc_id)?;
    let manifest = read_manifest(&store, doc_id)?;

    let Some((existing, _)) = existing else {
        // Nothing stored yet: a fresh projection *is* the whole history, so there is
        // nothing to orphan.
        let bytes = plotweb_crdt::project_body(content, kind).map_err(SyncError::Automerge)?;
        save_snapshot(
            &store,
            doc_id,
            doc_type,
            manifest.as_ref(),
            &bytes,
            vec![body_fingerprint(&bytes)],
            manifest.as_ref().and_then(|m| m.synced_at.clone()),
        )?;
        return Ok(true);
    };

    let updated = plotweb_crdt::apply_content(&existing, content, kind)
        .map_err(SyncError::Automerge)?;
    if updated == existing {
        return Ok(false);
    }

    save_snapshot(
        &store,
        doc_id,
        doc_type,
        manifest.as_ref(),
        &updated,
        vec![body_fingerprint(&updated)],
        manifest.as_ref().and_then(|m| m.synced_at.clone()),
    )?;
    Ok(true)
}

/// What [`edit_note_body`] wrote.
pub(crate) struct NoteBodyEdited {
    /// The body had no document until now.
    pub created: bool,
    /// See [`plotweb_crdt::NoteTextEdited::paragraph`].
    pub paragraph: Option<String>,
}

/// Make one edit of a note's text ([`plotweb_crdt::edit_note_text`]) on its stored document,
/// as [`apply_body_content`] does for a whole body: the result continues the same history
/// and ownership is carried through. The inner `Err` is a refusal: nothing was written. A
/// copy that cannot be read is [`SyncError::Damaged`]. Blocking; the caller holds the
/// document's lock.
pub(crate) fn edit_note_body(
    crdt_dir: &Path,
    doc_id: &str,
    edit: &plotweb_crdt::NoteTextEdit,
    max_chars: usize,
) -> Result<Result<NoteBodyEdited, plotweb_crdt::NoteTextRefusal>, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let (existing, manifest) = match crate::stored_body::read(&store, doc_id)? {
        crate::stored_body::Stored::Absent => (None, None),
        crate::stored_body::Stored::Whole { bytes, manifest } => (Some(bytes), manifest),
        crate::stored_body::Stored::Damaged(d) => {
            return Err(SyncError::Damaged(format!("{doc_id}: {}", d.why)));
        }
    };
    let edited = match plotweb_crdt::edit_note_text(existing.as_deref(), edit, max_chars) {
        Ok(edited) => edited,
        Err(refusal) => return Ok(Err(refusal)),
    };
    save_snapshot(
        &store,
        doc_id,
        "note",
        manifest.as_ref(),
        &edited.bytes,
        vec![body_fingerprint(&edited.bytes)],
        manifest.as_ref().and_then(|m| m.synced_at.clone()),
    )?;
    Ok(Ok(NoteBodyEdited { created: existing.is_none(), paragraph: edited.paragraph }))
}

/// [`apply_body_content`] for a version the author restores from the history, and nothing
/// else: it may also take the place of a copy that cannot be read (`crate::stored_body`),
/// which is set aside first; if that fails nothing is written. The caller holds the
/// document's lock.
///
/// Over such a copy the version is a **new document**, one epoch on and owned: a device that
/// still holds the lost text shares no history with it, is refused by the ordinary exchange
/// (§D8, 409) and carries its work over, and can never put its copy in this one's place by
/// adoption. A version with nothing in this body does not replace it: the damaged bytes may
/// still be all there is, and an empty chapter that reads would hide that.
pub fn restore_body_content(
    crdt_dir: &Path,
    doc_id: &str,
    doc_type: &str,
    content: &str,
    kind: plotweb_crdt::BodyKind,
) -> Result<bool, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let crate::stored_body::Stored::Damaged(damage) = crate::stored_body::read(&store, doc_id)? else {
        return apply_body_content(crdt_dir, doc_id, doc_type, content, kind);
    };
    let bytes = plotweb_crdt::project_body(content, kind).map_err(SyncError::Automerge)?;
    if !crate::stored_body::holds_something(&bytes) {
        return Err(SyncError::Damaged(format!(
            "{doc_id}: {}; not replaced: the version has no text for it",
            damage.why
        )));
    }
    crate::stored_body::set_aside(&store, doc_id)?;
    let mut prev = damage.succeeded();
    prev.epoch += 1;
    save_snapshot(
        &store,
        doc_id,
        doc_type,
        Some(&prev),
        &bytes,
        vec![body_fingerprint(&bytes)],
        Some(now_stamp()),
    )?;
    println!("[damaged] {doc_id}: replaced by a version restored from the history");
    Ok(true)
}

/// Record a book's git-side structure into its canonical `book:` document as an edit.
///
/// The structure counterpart of [`apply_body_content`]. Callers hand over the whole
/// structure rather than a delta on purpose: [`plotweb_crdt::apply_book_structure`]
/// works out what actually differs, so every structure-changing route — create, rename,
/// reorder, delete, move, retitle — is one call with no per-route diffing to get wrong.
///
/// The one thing a route *must* state is what it deleted (`removable`), because `input`
/// comes from git and git lags the canonical copy — see
/// [`plotweb_crdt::apply_book_structure`].
///
/// Returns whether anything changed. Ownership is carried through untouched: applying a
/// REST write is not a client taking the document.
pub fn apply_structure(
    crdt_dir: &Path,
    book_id: &str,
    input: &plotweb_crdt::BookStructureInput,
    removable: &[String],
) -> Result<bool, SyncError> {
    let doc_id = format!("book:{book_id}");
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, &doc_id)?;

    let Some(existing) = load_snapshot(&store, &doc_id, manifest.as_ref())? else {
        // Nothing stored yet: a fresh projection is the whole history, so there is
        // nothing to orphan.
        let bytes = plotweb_crdt::project_book_structure(input).map_err(SyncError::Automerge)?;
        let heads = automerge_heads(&bytes)?;
        save_snapshot(
            &store,
            &doc_id,
            "book",
            manifest.as_ref(),
            &bytes,
            heads,
            manifest.as_ref().and_then(|m| m.synced_at.clone()),
        )?;
        return Ok(true);
    };

    let updated =
        plotweb_crdt::apply_book_structure(&existing, input, removable)
            .map_err(SyncError::Automerge)?;
    if updated == existing {
        return Ok(false);
    }

    let heads = automerge_heads(&updated)?;
    save_snapshot(
        &store,
        &doc_id,
        "book",
        manifest.as_ref(),
        &updated,
        heads,
        manifest.as_ref().and_then(|m| m.synced_at.clone()),
    )?;
    Ok(true)
}

/// What [`edit_structure`] did.
#[derive(Debug, PartialEq)]
pub enum StructureEdit<E> {
    /// No canonical `book:` document is stored, so there was nothing to edit. The
    /// caller decides what that means (the REST routes fall back to git-first).
    NoCanonical,
    /// The edit refused; nothing was written.
    Refused(E),
    /// Applied. `false` when the edit turned out to change nothing.
    Applied(bool),
}

/// Make one edit to a book's canonical structure document, computed from the document
/// itself — see [`plotweb_crdt::edit_book_structure`] for why that matters.
///
/// The caller must hold the `book:` document's lock (`AppState::doc_locks`), as for
/// every other write to it.
pub fn edit_structure<E>(
    crdt_dir: &Path,
    book_id: &str,
    edit: impl FnOnce(&mut plotweb_crdt::BookStructure) -> Result<Vec<String>, E>,
) -> Result<StructureEdit<E>, SyncError> {
    let doc_id = format!("book:{book_id}");
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, &doc_id)?;
    let Some(existing) = load_snapshot(&store, &doc_id, manifest.as_ref())? else {
        return Ok(StructureEdit::NoCanonical);
    };
    let updated = match plotweb_crdt::edit_book_structure(&existing, edit)
        .map_err(SyncError::Automerge)?
    {
        Ok(updated) => updated,
        Err(e) => return Ok(StructureEdit::Refused(e)),
    };
    if updated == existing {
        return Ok(StructureEdit::Applied(false));
    }
    let heads = automerge_heads(&updated)?;
    save_snapshot(
        &store,
        &doc_id,
        "book",
        manifest.as_ref(),
        &updated,
        heads,
        manifest.as_ref().and_then(|m| m.synced_at.clone()),
    )?;
    Ok(StructureEdit::Applied(true))
}

/// The manifest `type` of a `project:` document.
pub const PROJECT_DOC_TYPE: &str = "project";

/// Whether the store holds any trace of `doc_id`: any key under it (a manifest,
/// readable or not, a generation, a flat snapshot).
///
/// The question a project's creation asks (phase P, P2): a project document is created
/// once and never projected again over an existing one, **even an unreadable one**,
/// since a second seed from a book that has changed would fork its history. Asking
/// [`read_manifest`] would not do: it reads an unparseable manifest as no manifest.
pub fn doc_exists(crdt_dir: &Path, doc_id: &str) -> Result<bool, SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let keys = block_on(store.list(&format!("{doc_id}/")))
        .map_err(|e| SyncError::Store(e.to_string()))?;
    Ok(!keys.is_empty())
}

/// Store a newly built `project:` document, **only if the store holds none** (phase P,
/// P2). Returns whether it was written.
///
/// The document is server-owned from its first moment (`synced_at` set): it is never a
/// provisional copy a device may replace by adoption, and `/sync/heads` lists it. The
/// caller holds the document's lock.
pub fn create_project_doc(crdt_dir: &Path, doc_id: &str, bytes: &[u8]) -> Result<bool, SyncError> {
    if doc_exists(crdt_dir, doc_id)? {
        return Ok(false);
    }
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let heads = automerge_heads(bytes)?;
    save_snapshot(&store, doc_id, PROJECT_DOC_TYPE, None, bytes, heads, Some(now_stamp()))?;
    Ok(true)
}

/// Publish an edited `project:` document (the bytes descend from the stored ones). The
/// caller holds the document's lock. Ownership stays server-owned.
pub fn save_project_doc(crdt_dir: &Path, doc_id: &str, bytes: &[u8]) -> Result<(), SyncError> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| SyncError::Store(format!("open {}: {e}", crdt_dir.display())))?;
    let manifest = read_manifest(&store, doc_id)?;
    let heads = automerge_heads(bytes)?;
    let synced_at = manifest
        .as_ref()
        .and_then(|m| m.synced_at.clone())
        .or_else(|| Some(now_stamp()));
    save_snapshot(
        &store,
        doc_id,
        PROJECT_DOC_TYPE,
        manifest.as_ref(),
        bytes,
        heads,
        synced_at,
    )
}

fn automerge_heads(bytes: &[u8]) -> Result<Vec<String>, SyncError> {
    let mut doc = AutoCommit::load(bytes)
        .map_err(|e| SyncError::Automerge(format!("reload for heads: {e}")))?;
    Ok(doc.get_heads().iter().map(|h| h.to_string()).collect())
}

/// A content fingerprint for a body document, used where Automerge would use heads.
///
/// A yrs **state vector deliberately is not** one: it counts insertions, so a
/// delete-only change (or a mark removal, which the engine implements by deleting
/// format markers) leaves it untouched. Hashing the encoded document catches those.
pub fn body_fingerprint(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use automerge::transaction::Transactable;
    use automerge::{ReadDoc, ROOT};

    /// One poll cycle, exactly as the real client runs it: a **fresh** `SyncState`,
    /// then round-trip until *our* `generate_sync_message` returns `None`.
    ///
    /// Structure documents (`book:` / `user:`) — bodies moved to yrs with rinch #190
    /// and are covered by `tests/sync.rs`'s `BodyDevice`, which speaks that protocol.
    fn converge(dir: &Path, doc_id: &str, doc: &mut AutoCommit) -> usize {
        let state = &mut SyncState::new();
        let mut rounds = 0;
        // The generated message is taken in its own statement: `doc.sync()` borrows
        // the doc mutably, and we need that borrow released before integrating.
        loop {
            let outgoing = doc.sync().generate_sync_message(state);
            let Some(msg) = outgoing else { break };
            let reply = sync_round(dir, doc_id, "book", &msg.encode())
                .expect("sync round")
                .reply;
            rounds += 1;
            assert!(rounds < 20, "sync did not converge");
            if reply.is_empty() {
                break;
            }
            let reply = SyncMessage::decode(&reply).expect("decode reply");
            doc.sync()
                .receive_sync_message(state, reply)
                .expect("integrate reply");
        }
        rounds
    }

    #[test]
    fn a_new_doc_pushed_by_a_client_becomes_canonical_and_reaches_a_second_client() {
        let dir = tempfile::tempdir().unwrap();

        let mut a = AutoCommit::new();
        a.put(ROOT, "title", "The Lantern").unwrap();
        converge(dir.path(), "book:x", &mut a);

        // A second, empty client pulls it down.
        let mut b = AutoCommit::new();
        converge(dir.path(), "book:x", &mut b);

        assert_eq!(
            b.get(ROOT, "title").unwrap().unwrap().0.to_str(),
            Some("The Lantern"),
            "the second client must see the first client's document"
        );
    }

    #[test]
    fn two_clients_editing_the_same_doc_converge_through_the_server() {
        let dir = tempfile::tempdir().unwrap();

        let mut a = AutoCommit::new();
        a.put(ROOT, "a", "from A").unwrap();
        converge(dir.path(), "book:y", &mut a);

        let mut b = AutoCommit::new();
        converge(dir.path(), "book:y", &mut b);
        b.put(ROOT, "b", "from B").unwrap();
        converge(dir.path(), "book:y", &mut b);

        // A pulls B's edit back down.
        converge(dir.path(), "book:y", &mut a);

        for doc in [&a, &b] {
            assert_eq!(doc.get(ROOT, "a").unwrap().unwrap().0.to_str(), Some("from A"));
            assert_eq!(doc.get(ROOT, "b").unwrap().unwrap().0.to_str(), Some("from B"));
        }
    }

    #[test]
    fn a_converged_client_syncing_again_writes_nothing_new() {
        let dir = tempfile::tempdir().unwrap();

        let mut a = AutoCommit::new();
        a.put(ROOT, "k", "v").unwrap();
        converge(dir.path(), "book:z", &mut a);

        let store = FsStore::open(dir.path().to_path_buf()).unwrap();
        let after_first = read_manifest(&store, "book:z").unwrap().unwrap();

        // A fresh peer that already holds the same doc: it must not move the canonical
        // generation (a pure catch-up is a read).
        let mut b = AutoCommit::load(&a.save()).unwrap();
        converge(dir.path(), "book:z", &mut b);

        let after_second = read_manifest(&store, "book:z").unwrap().unwrap();
        assert_eq!(
            after_first.generation, after_second.generation,
            "an up-to-date client must not cause a canonical rewrite"
        );
    }

    #[test]
    fn the_canonical_doc_survives_a_generation_flip_and_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = AutoCommit::new();

        for i in 0..3 {
            a.put(ROOT, format!("k{i}"), i).unwrap();
            converge(dir.path(), "book:g", &mut a);
        }

        let store = FsStore::open(dir.path().to_path_buf()).unwrap();
        let manifest = read_manifest(&store, "book:g").unwrap().unwrap();
        assert!(manifest.synced_at.is_some(), "sync stamps synced_at");
        assert_eq!(manifest.heads.len(), 1);

        // Exactly one generation survives (plus the manifest).
        let keys = block_on(store.list("book:g/")).unwrap();
        let live = format!("book:g/{}/", manifest.generation.as_deref().unwrap());
        assert!(
            keys.iter()
                .all(|k| k.ends_with("/manifest") || k.starts_with(&live)),
            "stale generations must be swept: {keys:?}"
        );

        // And it still loads.
        let bytes = load_snapshot(&store, "book:g", Some(&manifest))
            .unwrap()
            .unwrap();
        let reloaded = AutoCommit::load(&bytes).unwrap();
        assert_eq!(reloaded.get(ROOT, "k2").unwrap().unwrap().0.to_i64(), Some(2));
    }

    #[test]
    fn pulling_a_backfilled_doc_marks_it_client_owned() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::open(dir.path().to_path_buf()).unwrap();

        // A backfilled doc, never yet synced.
        let mut canonical = AutoCommit::new();
        canonical.put(ROOT, "from", "git").unwrap();
        block_on(store.put("book:p/snapshot", &canonical.save())).unwrap();
        block_on(store.put(
            "book:p/manifest",
            br#"{"doc_id":"book:p","type":"book","src_sha":"abc","projection":"automerge-snapshot-v1"}"#,
        ))
        .unwrap();

        // A device only *reads* it — no local edits at all.
        let mut client = AutoCommit::new();
        converge(dir.path(), "book:p", &mut client);

        let manifest = read_manifest(&store, "book:p").unwrap().unwrap();
        assert!(
            manifest.synced_at.is_some(),
            "a pull hands this doc's history to a client, so the backfill must be locked \
             out from re-projecting it even though nothing was written"
        );
        assert!(
            manifest.generation.is_none(),
            "a pure pull must not rewrite the snapshot"
        );
        assert_eq!(manifest.src_sha.as_deref(), Some("abc"));
    }

    #[test]
    fn a_backfilled_flat_snapshot_is_adopted_onto_a_generation_on_first_sync() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::open(dir.path().to_path_buf()).unwrap();

        // Simulate exactly what the phase-C backfill leaves behind: a flat snapshot,
        // a manifest with no generation, and a src-sha.
        let mut canonical = AutoCommit::new();
        canonical.put(ROOT, "from", "git").unwrap();
        block_on(store.put("book:m/snapshot", &canonical.save())).unwrap();
        block_on(store.put(
            "book:m/manifest",
            br#"{"doc_id":"book:m","type":"book","src_sha":"abc","projection":"automerge-snapshot-v1"}"#,
        ))
        .unwrap();
        block_on(store.put("book:m/src-sha", b"abc")).unwrap();

        // A fresh client syncs: it must receive the backfilled content.
        let mut client = AutoCommit::new();
        converge(dir.path(), "book:m", &mut client);
        assert_eq!(
            client.get(ROOT, "from").unwrap().unwrap().0.to_str(),
            Some("git"),
            "the client must receive the migrated content"
        );

        // Then it edits, which moves the canonical doc onto a generation.
        client.put(ROOT, "edited", true).unwrap();
        converge(dir.path(), "book:m", &mut client);

        let manifest = read_manifest(&store, "book:m").unwrap().unwrap();
        assert!(manifest.generation.is_some(), "first save assigns a generation");
        assert_eq!(
            manifest.src_sha.as_deref(),
            Some("abc"),
            "the backfill's source fingerprint is preserved"
        );
        assert!(manifest.synced_at.is_some());
        assert!(
            block_on(store.get("book:m/src-sha")).unwrap().is_some(),
            "the backfill's src-sha key must survive the sweep"
        );
    }

    /// A canonical document built from two origins, as production's `user:` index was
    /// (each origin created its own `books` map).
    fn seed_two_origin_canonical(dir: &Path, doc_id: &str) -> Vec<u8> {
        let mut a = AutoCommit::new();
        let books = a.put_object(ROOT, "books", automerge::ObjType::Map).unwrap();
        a.put(&books, "b1", "One").unwrap();
        let mut b = AutoCommit::new();
        let books = b.put_object(ROOT, "books", automerge::ObjType::Map).unwrap();
        b.put(&books, "b2", "Two").unwrap();
        a.merge(&mut b).unwrap();
        assert_eq!(root_changes(&mut a).len(), 2, "precondition: two origins");

        let store = FsStore::open(dir.to_path_buf()).unwrap();
        let snapshot = a.save();
        let heads = a.get_heads().iter().map(|h| h.to_string()).collect();
        save_snapshot(&store, doc_id, "user", None, &snapshot, heads, None).unwrap();
        snapshot
    }

    /// The production loop: a device that installed a two-origin canonical copy and
    /// adds a book on top of it must be accepted, not refused forever.
    #[test]
    fn a_device_building_on_a_canonical_copy_with_two_origins_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = seed_two_origin_canonical(dir.path(), "user:u");

        // The device installs the canonical copy, then folds in a book it lacks.
        let mut device = AutoCommit::load(&snapshot).unwrap();
        let books = device.get(ROOT, "books").unwrap().unwrap().1;
        device.put(&books, "b3", "Three").unwrap();
        converge(dir.path(), "user:u", &mut device);

        // A second device pulls the canonical copy and sees the new book.
        let mut other = AutoCommit::new();
        converge(dir.path(), "user:u", &mut other);
        let books = other.get(ROOT, "books").unwrap().unwrap().1;
        assert_eq!(
            other.get(&books, "b3").unwrap().unwrap().0.to_str(),
            Some("Three"),
            "the device's change must reach the canonical document"
        );
    }

    /// A third, unrelated seed is still refused even when the canonical copy already
    /// has two: what matters is what the merge would add.
    #[test]
    fn an_unrelated_seed_is_refused_even_against_a_canonical_copy_with_two_origins() {
        let dir = tempfile::tempdir().unwrap();
        seed_two_origin_canonical(dir.path(), "user:u");

        let mut stranger = AutoCommit::new();
        let books = stranger.put_object(ROOT, "books", automerge::ObjType::Map).unwrap();
        stranger.put(&books, "b9", "Nine").unwrap();
        let msg = stranger
            .sync()
            .generate_sync_message(&mut SyncState::new())
            .expect("a message");
        // The first round only exchanges heads; the stranger's changes arrive once the
        // server has said what it has, so drive the exchange until it is refused.
        let mut state = SyncState::new();
        let mut outgoing = Some(msg);
        let mut refused = false;
        for _ in 0..10 {
            let Some(m) = outgoing.take() else { break };
            match sync_round(dir.path(), "user:u", "user", &m.encode()) {
                Err(SyncError::UnrelatedHistory) => {
                    refused = true;
                    break;
                }
                Err(e) => panic!("unexpected error: {e:?}"),
                Ok(r) => {
                    if !r.reply.is_empty() {
                        let reply = SyncMessage::decode(&r.reply).unwrap();
                        stranger.sync().receive_sync_message(&mut state, reply).unwrap();
                    }
                    outgoing = stranger.sync().generate_sync_message(&mut state);
                }
            }
        }
        assert!(refused, "an unrelated seed must be refused");
    }

    /// The first push establishes the canonical document, but may not bring two
    /// origins with it.
    #[test]
    fn a_first_push_carrying_two_origins_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = AutoCommit::new();
        a.put(ROOT, "x", 1).unwrap();
        let mut b = AutoCommit::new();
        b.put(ROOT, "y", 2).unwrap();
        a.merge(&mut b).unwrap();

        let msg = a.sync().generate_sync_message(&mut SyncState::new()).unwrap();
        let mut state = SyncState::new();
        let mut outgoing = Some(msg);
        let mut refused = false;
        for _ in 0..10 {
            let Some(m) = outgoing.take() else { break };
            match sync_round(dir.path(), "user:v", "user", &m.encode()) {
                Err(SyncError::UnrelatedHistory) => {
                    refused = true;
                    break;
                }
                Err(e) => panic!("unexpected error: {e:?}"),
                Ok(r) => {
                    if !r.reply.is_empty() {
                        let reply = SyncMessage::decode(&r.reply).unwrap();
                        a.sync().receive_sync_message(&mut state, reply).unwrap();
                    }
                    outgoing = a.sync().generate_sync_message(&mut state);
                }
            }
        }
        assert!(refused, "a two-origin first push must be refused");
    }

    #[test]
    fn a_malformed_message_is_rejected_without_touching_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let err = sync_round(dir.path(), "book:bad", "chapter", b"not a sync message");
        assert!(matches!(err, Err(SyncError::BadMessage(_))), "{err:?}");

        let store = FsStore::open(dir.path().to_path_buf()).unwrap();
        assert!(
            block_on(store.list("book:bad/")).unwrap().is_empty(),
            "a rejected message must not create a canonical doc"
        );
    }
}

