//! Version history from checkpoints of the canonical store (phase F, slice F5).
//!
//! Before F5 a book's history was its git log: every REST save was a commit, and the
//! mirror committed what devices synced. Git is going away (F6), so history comes from
//! **checkpoints** instead.
//!
//! # What a checkpoint is
//!
//! A row in rhypedb (`Checkpoint {uuid, book_id, at, label, kind, snapshot,
//! manuscript_id}`) — the
//! list the history panel shows — pointing at a **snapshot**: the book's title and
//! every chapter's id, title, document heads and content hash, in reading order.
//! Snapshots and the content they point at are content-addressed blobs (SHA-256 file
//! names) under `{PLOTWEB_CRDT_DIR}/_history/{book_id}/`, so an unchanged chapter costs
//! nothing in the next checkpoint and two checkpoints of the same text share one copy.
//!
//! # Why content and not heads alone
//!
//! The decision was to record `{doc_id, heads, at, label}` and rebuild content at
//! those heads. That holds for `book:` structure documents (Automerge keeps every
//! change), but **not for bodies**: since rinch #190 a `chapter:` body is a yrs
//! document, and the editor's collab seam opens every yrs document with garbage
//! collection on (yrs's default; `skip_gc` is never set), so deleted text is dropped
//! from the document as soon as the deletion is integrated. A yrs body cannot be
//! rebuilt at an older state — the characters are gone. Heads are also lost outright
//! when a document is rebuilt (`sync::replace_canonical_from_git`: a fresh projection,
//! a new epoch, no shared history). So each checkpoint stores the materialized content
//! of every chapter that changed, beside the heads. Heads are kept as the cheap
//! "has this document moved since the last checkpoint?" test (read from the manifest,
//! no document loaded), and a rebuild only means the next checkpoint re-reads that
//! chapter — old checkpoints never depended on the document's history.
//!
//! # When one is recorded
//!
//! Every canonical write to a cut-over book marks the book in [`CheckpointQueue`]: a
//! sync write (`routes::sync`), and the REST paths that land canonically
//! (`apply_cutover_body`, `edit_cutover_structure`, `apply_cutover_structure`). The
//! background pass ([`run`]) records a checkpoint once the book has been quiet for
//! [`IDLE`], or within [`MAX_WAIT`] of the first change during a long session — the
//! same debounce the git mirror used, so a burst of edits is one version, not one per
//! keystroke. A checkpoint that would record no change to the manuscript (a note edit,
//! a sync round that changed nothing) is skipped.
//!
//! The queue is in memory, so [`run_boot`] records a checkpoint at startup for any
//! book whose manuscript moved since its last one — and a **baseline** for a book with
//! none yet, so the first edit after F5 shows as a change rather than as a whole book
//! appearing. A restore records one before (the version being replaced) and after.
//!
//! # Restore
//!
//! A restore writes the old manuscript **forward**: the chapter list through one
//! canonical structure edit, each body through the same canonical write a REST save
//! takes, so devices merge it as an ordinary edit and the mirror carries it to git.
//! Nothing is rewound. Book settings (title, fonts, cover) are not part of a restore.
//!
//! The whole restore — the checkpoint of the version being replaced, the structure
//! edit, every body write, the checkpoint after — runs holding the per-document locks
//! of the book's structure and of every chapter involved, the same locks every sync
//! round and REST save takes. So no device change can land in the middle and be
//! overwritten without being in either checkpoint.
//!
//! # Snapshot versions (phase P, P5)
//!
//! A version 1 snapshot is a flat chapter list. Version 2 records the manuscript
//! **tree**: every node below the manuscript root, depth first, excluded ones included,
//! each with its parent, exclusion, role, numbering and body document (fields left out
//! when they are a flat chapter's: no parent, included, numbered, body `chapter:{id}`),
//! and the root's own body as an entry named by the snapshot's `root`. A flat book's
//! version 2 snapshot holds exactly what version 1 held, so a version 1 snapshot is read
//! as a flat version 2 one and moving to version 2 records no spurious checkpoint.
//!
//! Restoring a flat version (any version 1 snapshot, a git commit, or a flat version 2
//! one) onto a book whose current shape is flat takes the path it always took (the
//! chapter list through the legacy adapter or `book:`). A version with nesting,
//! exclusion or other body documents onto a project-backed book, or any version onto a
//! project that is no longer flat, is written as tree operations
//! ([`plotweb_crdt::project::restore_manuscript`], checked, saved once). A version with
//! a shape a `book:`-served book cannot hold is refused ([`RestoreError::Unexpressible`],
//! 409): nothing is written and no node is dropped.
//!
//! # Per manuscript (phase P, P9b)
//!
//! History is per manuscript (`docs/phase-p9-manuscripts.md` §2.7): every row names the
//! root of the manuscript it records (`Checkpoint.manuscript_id`; empty on a row from
//! before P9b, which is the stored primary's, [`Checkpoint::of`]), and every snapshot
//! is of one manuscript (its `root`, its nodes, its title: the project's for the
//! primary, as before). The queue is keyed by book, since a write does not say which
//! manuscript it touched; once the book is due, [`record_all`] reads its structure once
//! and records each **live** manuscript that changed since **its own** last checkpoint,
//! so an edit in one records that one only and a one-manuscript book records exactly
//! what it did before. The boot pass does the same per book. A manuscript in the trash
//! records nothing; its history stays, read-only.
//!
//! A restore is of one manuscript ([`restore_in`]). A node the version holds that is
//! now in another manuscript is taken back (a version is a version): its current text
//! is kept aside in the restored manuscript's `BeforeRestore` checkpoint like any node
//! from outside it, the other manuscript records a checkpoint before and after (the
//! one after labelled with what was taken back), and the result lists it
//! ([`Restored::taken_back`]). So that manuscript's own history can undo the take-back;
//! undoing from the restored manuscript's history moves the node to the trash instead,
//! as for any node a version does not hold.
//!
//! # Storage
//!
//! Blobs are gzip-compressed on disk and named by the SHA-256 of their *uncompressed*
//! bytes. A blob written before compression (plain JSON or text, which can never
//! start with the gzip magic `1f 8b`: `8b` is a UTF-8 continuation byte and cannot follow
//! `1f`) is read as it is.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use plotweb_common::{ChapterDiff, CommitDiff};
use rinch_storage::{FsStore, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::manuscript::Which;
use crate::rhype::{quote, Fields};
use crate::AppState;

/// How long a book must be quiet before its checkpoint is recorded.
pub const IDLE: Duration = Duration::from_secs(30);
/// How long a continuously edited book may go without one.
pub const MAX_WAIT: Duration = Duration::from_secs(300);
/// How often the background pass looks for due books.
const TICK: Duration = Duration::from_secs(10);

const SNAPSHOT_VERSION: u32 = 2;

/// Label of a book's first checkpoint when it already had content.
pub const BASELINE_LABEL: &str = "Version history begins";

// ── The debounce ────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct Pending {
    first: Instant,
    last: Instant,
}

/// Books whose canonical documents moved since their last checkpoint.
#[derive(Clone, Default)]
pub struct CheckpointQueue {
    pending: Arc<StdMutex<HashMap<String, Pending>>>,
}

impl CheckpointQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Note that something in `book_id` changed.
    pub fn mark(&self, book_id: &str) {
        let now = Instant::now();
        self.pending
            .lock()
            .unwrap()
            .entry(book_id.to_string())
            .and_modify(|p| p.last = now)
            .or_insert(Pending { first: now, last: now });
    }

    pub fn len(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop anything pending for `book_id` (the book is being deleted).
    pub fn forget(&self, book_id: &str) {
        self.pending.lock().unwrap().remove(book_id);
    }

    fn take_due(&self, idle: Duration, max_wait: Duration) -> Vec<String> {
        let now = Instant::now();
        let mut pending = self.pending.lock().unwrap();
        let due: Vec<String> = pending
            .iter()
            .filter(|(_, p)| {
                now.duration_since(p.last) >= idle || now.duration_since(p.first) >= max_wait
            })
            .map(|(book, _)| book.clone())
            .collect();
        for book in &due {
            pending.remove(book);
        }
        due
    }
}

// ── Snapshots and blobs ─────────────────────────────────────────────────────

/// The manuscript as it stood at a checkpoint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    #[serde(default)]
    pub version: u32,
    /// The `book:` document's Automerge heads.
    #[serde(default)]
    pub book_heads: Vec<String>,
    pub title: String,
    /// The manuscript's root (version 2); an entry with this id is the root's own body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Every node of the manuscript, depth first in sibling order (version 1: the
    /// chapters, in reading order).
    pub chapters: Vec<SnapChapter>,
    /// Text kept from outside the manuscript (phase P, P5): every body document a
    /// restore was about to write that no manuscript entry holds (a node brought back
    /// from the notes or the trash, a version body the node no longer names), recorded
    /// in the checkpoint taken just before it so no text it overwrites is lost. Not
    /// part of the manuscript: never restored, never compared, not in the version's
    /// chapter list; read through `GET …/history/{cp}/aside`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<SnapChapter>,
    /// Recorded while its manuscript was in the trash (phase P, P9b): the one checkpoint
    /// a manuscript records once deleted (its edits not yet recorded, or "Moved to the
    /// trash"; its row's kind is [`TRASH_KIND`]). Once its latest checkpoint is one,
    /// nothing more is recorded, or even read, until it is restored, which records one
    /// again ("Restored from the trash"). Not compared by [`Self::same_manuscript`]: a
    /// change of it alone counts only in [`record_one`], so a manuscript never trashed
    /// records exactly what it did before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub in_trash: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapChapter {
    pub id: String,
    pub title: String,
    /// The body document's heads (its [`crate::sync::body_fingerprint`]) when the
    /// content was read from it; empty when it came from git.
    #[serde(default)]
    pub heads: Vec<String>,
    /// SHA-256 of the content blob.
    pub content: String,
    #[serde(default)]
    pub words: u64,
    /// Version 2: the parent node, `None` directly under the manuscript root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Version 2: parked (it and its subtree are not read).
    #[serde(default, skip_serializing_if = "is_false")]
    pub excluded: bool,
    /// Version 2: the body document when it is not `chapter:{id}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Version 2: the node has no body document (a part holding chapters).
    #[serde(default, skip_serializing_if = "is_false")]
    pub container: bool,
    /// Version 2: the node's role. `None` with [`Self::no_role`] unset: not recorded
    /// (version 1), so whatever role the node has is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Version 2: the node had no role (as opposed to a role not recorded).
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_role: bool,
    /// Version 2: left out of the manuscript's numbering.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unnumbered: bool,
    /// Its text could not be read when this was recorded (`crate::stored_body`); only in a
    /// checkpoint taken just before a restore. [`Self::content`] and [`Self::heads`] are
    /// then empty: no hash of a blob, so nothing (an older build either) can take it for
    /// an empty text, and it is never reused as a later checkpoint's.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreadable: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl SnapChapter {
    /// The body document it records, `None` for a node without one.
    pub fn body_doc(&self) -> Option<String> {
        if self.container {
            None
        } else {
            Some(self.body.clone().unwrap_or_else(|| format!("chapter:{}", self.id)))
        }
    }

    /// Whether it records the same node as `other` (heads and word counts aside). A
    /// role recorded on one side only (a version 1 snapshot records none) is not a
    /// difference; two recorded roles (none being one) must match.
    fn same_node(&self, other: &SnapChapter) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.content == other.content
            && self.unreadable == other.unreadable
            && self.parent == other.parent
            && self.excluded == other.excluded
            && self.body_doc() == other.body_doc()
            && self.unnumbered == other.unnumbered
            && (!self.role_recorded() || !other.role_recorded() || self.role == other.role)
    }

    /// Whether the entry records the node's role (version 2), with or without one.
    pub fn role_recorded(&self) -> bool {
        self.role.is_some() || self.no_role
    }
}

impl Snapshot {
    pub fn chapter(&self, id: &str) -> Option<&SnapChapter> {
        self.chapters.iter().find(|c| c.id == id)
    }

    /// Whether the two record the same manuscript: title, node order, places, titles,
    /// fields and content. Heads are deliberately not compared — a document can move
    /// without its text changing. [`Self::aside`] is not compared: it is never state a
    /// restore brings back.
    fn same_manuscript(&self, other: &Snapshot) -> bool {
        self.title == other.title
            && self.chapters.len() == other.chapters.len()
            && self.chapters.iter().zip(&other.chapters).all(|(a, b)| a.same_node(b))
    }

    /// Whether `self` keeps aside nothing `prev` did not already keep.
    fn aside_kept_by(&self, prev: &Snapshot) -> bool {
        self.aside
            .iter()
            .all(|a| prev.aside.iter().any(|b| b.same_node(a) && b.content == a.content))
    }

    /// Whether `entry` is the manuscript root's own body.
    pub fn is_root(&self, entry: &SnapChapter) -> bool {
        self.root.as_deref() == Some(entry.id.as_str())
    }

    /// The entries a reader sees, in reading order: neither excluded nor under an
    /// excluded node (a version 1 snapshot: every chapter).
    pub fn included(&self) -> Vec<&SnapChapter> {
        let mut out: Vec<&SnapChapter> = Vec::new();
        let mut parked: BTreeSet<&str> = BTreeSet::new();
        for ch in &self.chapters {
            let under_parked = ch.parent.as_deref().is_some_and(|p| parked.contains(p));
            if ch.excluded || under_parked {
                parked.insert(ch.id.as_str());
                continue;
            }
            out.push(ch);
        }
        out
    }

    /// Whether it records exactly a flat chapter list: what today's chapter list (and a
    /// `book:` document) can hold.
    pub fn is_flat(&self) -> bool {
        self.chapters.iter().all(|c| {
            !self.is_root(c)
                && c.parent.is_none()
                && !c.excluded
                && c.body_doc() == Some(format!("chapter:{}", c.id))
        })
    }
}

/// `{crdt_dir}/_history/{book_id}`, or `None` for an id that is not a UUID (every
/// book id is one; anything else must never become a path).
fn history_dir(crdt_dir: &Path, book_id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(book_id).ok()?;
    Some(crdt_dir.join("_history").join(book_id))
}

fn blob_store(crdt_dir: &Path, book_id: &str) -> Result<FsStore, String> {
    let dir = history_dir(crdt_dir, book_id).ok_or_else(|| format!("bad book id {book_id}"))?;
    FsStore::open(dir).map_err(|e| format!("open history store: {e}"))
}

fn sha_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

fn compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(bytes).map_err(|e| format!("compress: {e}"))?;
    enc.finish().map_err(|e| format!("compress: {e}"))
}

/// A blob as stored → its bytes: gzip is unpacked, anything else (a blob written
/// before compression) is already plain.
fn decompress(stored: Vec<u8>) -> Result<Vec<u8>, String> {
    if !stored.starts_with(&GZIP_MAGIC) {
        return Ok(stored);
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(stored.as_slice())
        .read_to_end(&mut out)
        .map_err(|e| format!("decompress: {e}"))?;
    Ok(out)
}

/// Store `bytes` under their hash (once, compressed) and return the hash.
fn put_blob(crdt_dir: &Path, book_id: &str, bytes: &[u8]) -> Result<String, String> {
    let store = blob_store(crdt_dir, book_id)?;
    let sha = sha_hex(bytes);
    let path = history_dir(crdt_dir, book_id).unwrap().join(&sha);
    if !path.is_file() {
        let packed = compress(bytes)?;
        block_on(store.put(&sha, &packed)).map_err(|e| format!("write blob: {e}"))?;
    }
    Ok(sha)
}

fn get_blob(crdt_dir: &Path, book_id: &str, sha: &str) -> Result<Option<Vec<u8>>, String> {
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let store = blob_store(crdt_dir, book_id)?;
    match block_on(store.get(sha)).map_err(|e| format!("read blob: {e}"))? {
        Some(stored) => decompress(stored).map(Some),
        None => Ok(None),
    }
}

/// The `FsStore` futures resolve on first poll.
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

// ── Rows ────────────────────────────────────────────────────────────────────

/// One checkpoint as listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    /// `cp-<uuid>`, the id the history API uses.
    pub id: String,
    pub at: String,
    pub label: String,
    pub kind: String,
    pub snapshot: String,
    /// The root of the manuscript it records (phase P, P9b); empty for a checkpoint
    /// recorded before P9b, which is the stored primary's ([`Checkpoint::of`]).
    pub manuscript: String,
    /// The engine's insertion id: breaks ties between checkpoints in one second.
    seq: u64,
}

impl Checkpoint {
    /// Whether it is one of manuscript `root`'s checkpoints, `stored_primary` being the
    /// project's primary manuscript as stored (`meta.primary`; a book with no project:
    /// its own id), whose history the checkpoints recorded before P9b are.
    pub fn of(&self, root: &str, stored_primary: &str) -> bool {
        if self.manuscript.is_empty() {
            root == stored_primary
        } else {
            self.manuscript == root
        }
    }
}

/// Manuscript `root`'s checkpoints among `all` (in `all`'s order). See [`Checkpoint::of`].
pub fn of_manuscript(all: &[Checkpoint], root: &str, stored_primary: &str) -> Vec<Checkpoint> {
    all.iter().filter(|c| c.of(root, stored_primary)).cloned().collect()
}

/// A book's checkpoints, every manuscript's, newest first.
pub async fn list(state: &AppState, book_id: &str) -> Vec<Checkpoint> {
    let rows = state
        .rhype
        .find(format!("Checkpoint.filter(.book_id == {})", quote(book_id)))
        .await
        .unwrap_or_else(|e| {
            eprintln!("[history] book:{book_id}: could not list checkpoints: {e}");
            Vec::new()
        });
    let mut out: Vec<Checkpoint> = rows
        .into_iter()
        .map(|r| Checkpoint {
            id: format!("cp-{}", r.str("uuid").unwrap_or_default()),
            at: r.string("at").unwrap_or_default(),
            label: r.string("label").unwrap_or_default(),
            kind: r.string("kind").unwrap_or_default(),
            snapshot: r.string("snapshot").unwrap_or_default(),
            manuscript: r.string("manuscript_id").unwrap_or_default(),
            seq: r.id,
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then(b.seq.cmp(&a.seq)));
    out
}

fn read_snapshot(crdt_dir: &Path, book_id: &str, cp_id: &str, sha: &str) -> Option<Snapshot> {
    match get_blob(crdt_dir, book_id, sha) {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes)
            .inspect_err(|e| eprintln!("[history] {cp_id}: unreadable snapshot: {e}"))
            .ok(),
        Ok(None) => None,
        Err(e) => {
            eprintln!("[history] {cp_id}: {e}");
            None
        }
    }
}

fn read_content(crdt_dir: &Path, book_id: &str, sha: &str) -> Option<String> {
    match get_blob(crdt_dir, book_id, sha) {
        Ok(found) => found.and_then(|b| String::from_utf8(b).ok()),
        Err(e) => {
            eprintln!("[history] book:{book_id}: content {sha}: {e}");
            None
        }
    }
}

/// The snapshot a checkpoint points at, or `None` when its blob is gone — the
/// checkpoint is then listed but unavailable. Read off the async runtime.
pub async fn load_snapshot(state: &AppState, book_id: &str, cp: &Checkpoint) -> Option<Snapshot> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let id = cp.id.clone();
    let sha = cp.snapshot.clone();
    tokio::task::spawn_blocking(move || read_snapshot(&crdt_dir, &book, &id, &sha))
        .await
        .unwrap_or(None)
}

/// One chapter's content at a checkpoint, or `None` when its blob is gone.
pub async fn chapter_content(state: &AppState, book_id: &str, chapter: &SnapChapter) -> Option<String> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let sha = chapter.content.clone();
    tokio::task::spawn_blocking(move || read_content(&crdt_dir, &book, &sha))
        .await
        .unwrap_or(None)
}

/// When this book's version history began: its first checkpoint. The git log listed
/// below the divider is everything up to then. `None` for a book with no checkpoints,
/// whose whole git log is still its history (not cut over, no canonical copy yet, or a
/// capture that keeps failing).
pub fn history_start(checkpoints: &[Checkpoint]) -> Option<String> {
    checkpoints.last().map(|c| c.at.clone())
}

/// Unix seconds of an app timestamp (`"%Y-%m-%d %H:%M:%S"`, UTC).
pub fn stamp_secs(stamp: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|t| t.and_utc().timestamp())
}

/// Delete every checkpoint of a book and its history directory (book deletion).
///
/// Call it **after** the book's row is gone. It takes the history lock, so a checkpoint
/// being recorded finishes first and is deleted with the rest, and one waiting for the
/// lock then finds no book and records nothing (see [`record_all`]); and it drops
/// the book's pending entry. The canonical documents outlive the book, so without all
/// three a pending checkpoint would recreate the history of a deleted book.
pub async fn delete_book_history(state: &AppState, book_id: &str) {
    let lock = history_lock(state, book_id);
    let _guard = lock.lock().await;
    state.checkpoints.forget(book_id);
    if let Err(e) = state
        .rhype
        .exec(format!("Checkpoint.filter(.book_id == {}).delete()", quote(book_id)))
        .await
    {
        eprintln!("[history] book:{book_id}: could not delete checkpoints: {e}");
    }
    let Some(dir) = history_dir(&state.crdt_dir, book_id) else {
        return;
    };
    let removed = tokio::task::spawn_blocking(move || {
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))
        } else {
            Ok(())
        }
    })
    .await;
    match removed {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("[history] book:{book_id}: could not remove {e}"),
        Err(e) => eprintln!("[history] book:{book_id}: remove worker failed: {e}"),
    }
}

async fn book_exists(state: &AppState, book_id: &str) -> Result<bool, String> {
    state
        .rhype
        .exists(format!("Book.filter(.uuid == {}).limit(1)", quote(book_id)))
        .await
        .map_err(|e| format!("look up book: {e}"))
}

// ── Recording ───────────────────────────────────────────────────────────────

/// The kind of a checkpoint recorded while its manuscript was in the trash
/// ([`Snapshot::in_trash`]); read from the row, so a trashed manuscript already marked
/// costs no snapshot load.
pub const TRASH_KIND: &str = "trash";

/// Why a checkpoint is being recorded; decides its label and kind.
#[derive(Debug, Clone)]
pub enum Trigger {
    /// The book went quiet after a change.
    Quiet,
    /// Startup: catch up on a change the in-memory queue lost, or set a baseline.
    Boot,
    /// Just before a restore, so the version being replaced is kept.
    BeforeRestore,
    /// A restore finished; the label names what was restored.
    Restored(String),
    /// A restore of another manuscript took nodes of this one back (phase P, P9b); the
    /// label says so.
    TakenBack(String),
    /// A manuscript made as a copy of another (phase P, P9e): its first checkpoint, a
    /// baseline labelled with where it came from.
    Copied(String),
}

/// The lock serializing history writes for one book (a pseudo document id in the
/// shared lock map), so the background pass and a restore never interleave.
fn history_lock(state: &AppState, book_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    state.doc_locks.for_doc(&format!("_history:{book_id}"))
}


/// Whether the caller already holds the per-document locks of the book's structure
/// and chapters (a restore does, for its whole run) or the capture must take each body's.
///
/// A holder also holds its decision (phase P, P4): a capture under it reads the
/// structure that decision named ([`record_held`]) and never decides again, which would
/// deadlock (a create or catch-up takes the `book:` lock the holder has) or fold back
/// under a restore that then writes the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Locks {
    Take,
    Held,
}

/// Which structure document a decision named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Live {
    Project,
    Book,
}

/// Record a checkpoint of each of `book_id`'s live manuscripts whose text or shape
/// changed since its last one ([`record_all`]). Returns the id of one checkpoint it
/// recorded (the primary's, if it recorded one), `None` when there was nothing to
/// record (no change, not cut over, no canonical copy, the book is gone); `Err` when
/// any manuscript's capture failed (the others are still recorded).
pub async fn record(state: &AppState, book_id: &str, trigger: Trigger) -> Result<Option<String>, String> {
    let mut first = None;
    let mut failed = None;
    for r in record_all(state, book_id, trigger).await? {
        match r.result {
            Ok(Some(id)) => {
                first.get_or_insert(id);
            }
            Ok(None) => {}
            Err(e) => {
                failed.get_or_insert(format!("manuscript {}: {e}", r.manuscript));
            }
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(first),
    }
}

/// What [`record_all`] did for one manuscript.
#[derive(Debug)]
pub struct Recorded {
    /// The manuscript's root.
    pub manuscript: String,
    /// It had checkpoints before this one.
    pub had_any: bool,
    /// The checkpoint recorded, `None` when it had not changed; `Err` when it could not
    /// be captured.
    pub result: Result<Option<String>, String>,
}

/// Record a checkpoint of every live manuscript of `book_id` that changed since its
/// own last checkpoint (phase P, P9b: history is per manuscript), the primary first.
/// An edit in one manuscript records that one only. The structure is read once, under
/// one decision; `Err` when it cannot be (nothing recorded). A manuscript in the trash
/// records at most one more checkpoint, of what it held when it was deleted if that was
/// not yet recorded ([`Snapshot::in_trash`]), and then nothing while it stays there (its
/// history stays, read-only).
pub async fn record_all(state: &AppState, book_id: &str, trigger: Trigger) -> Result<Vec<Recorded>, String> {
    let lock = history_lock(state, book_id);
    let _guard = lock.lock().await;
    if !state.cutover.is_cut_over(book_id) {
        return Ok(Vec::new());
    }
    // A deleted book's canonical documents outlive it; its history must not.
    if !book_exists(state, book_id).await? {
        return Ok(Vec::new());
    }
    // One decision, held for the read only.
    let decision = crate::projects::decide(state, book_id).await;
    let live = live_of(&decision.mode)?;
    let Some(base) = decision.scope(read_structure(state, book_id, live)).await? else {
        return Ok(Vec::new());
    };
    let all = list(state, book_id).await;
    let trashed = base.trashed();
    let mut out = Vec::new();
    for current in base.manuscripts() {
        let Some(root) = current.root() else {
            continue;
        };
        let rows = of_manuscript(&all, &root, current.stored_primary(book_id));
        let result = record_one(state, book_id, &current, &rows, &trigger, Locks::Take, &[]).await;
        out.push(Recorded { manuscript: root, had_any: !rows.is_empty(), result });
    }
    // Manuscripts in the trash: one with a history whose latest checkpoint was taken
    // while it was live records one more, in the trash (it may hold edits made inside
    // the debounce before it was deleted; else it is marked "Moved to the trash"). Once
    // marked, it is skipped by its row alone until it is restored.
    for current in trashed {
        let Some(root) = current.root() else {
            continue;
        };
        let rows = of_manuscript(&all, &root, current.stored_primary(book_id));
        match rows.first() {
            Some(latest) if latest.kind != TRASH_KIND => {}
            _ => continue,
        }
        let result = record_one(state, book_id, &current, &rows, &trigger, Locks::Take, &[]).await;
        out.push(Recorded { manuscript: root, had_any: true, result });
    }
    Ok(out)
}

/// A book's history lock, held across a write whose first checkpoint must be its own
/// ([`record_baseline`]): no debounced checkpoint can be recorded while it is held. Take
/// it **before** the project's decision (the order a restore takes them in).
pub struct HistoryHeld(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>);

/// See [`HistoryHeld`].
pub async fn hold_history(state: &AppState, book_id: &str) -> HistoryHeld {
    HistoryHeld(history_lock(state, book_id).lock_owned().await)
}

/// Record manuscript `root`'s first checkpoint, a baseline labelled `label` (phase P,
/// P9e: a manuscript made by *Duplicate as draft* starts its own history at once, rather
/// than at the next debounce). Nothing when it has a checkpoint already and is unchanged,
/// when it is not a live manuscript of the book, or when it holds no text at all. The
/// caller holds the history lock (taken before the write that made the manuscript, so the
/// debounce, which the write marked, cannot record the copy first as an edit) and no
/// decision: this takes its own.
pub async fn record_baseline(
    state: &AppState,
    _held: &HistoryHeld,
    book_id: &str,
    root: &str,
    label: String,
) -> Result<Option<String>, String> {
    if !state.cutover.is_cut_over(book_id) || !book_exists(state, book_id).await? {
        return Ok(None);
    }
    let decision = crate::projects::decide(state, book_id).await;
    let live = live_of(&decision.mode)?;
    let Some(base) = decision.scope(read_structure(state, book_id, live)).await? else {
        return Ok(None);
    };
    let Some(current) = base.select(Which::Named(root)) else {
        return Ok(None);
    };
    let rows = of_manuscript(&list(state, book_id).await, root, current.stored_primary(book_id));
    record_one(state, book_id, &current, &rows, &Trigger::Copied(label), Locks::Take, &[]).await
}

/// A body outside the manuscript a checkpoint keeps ([`Snapshot::aside`]).
#[derive(Debug, Clone)]
struct Aside {
    id: String,
    title: String,
    doc: String,
}

/// Record a checkpoint of manuscript `which` under a decision the caller holds (a
/// restore), if it changed since its own last one; `None` when it did not, or when it
/// is no longer a live manuscript. The caller holds the history lock.
async fn record_held(
    state: &AppState,
    book_id: &str,
    live: Live,
    which: Which<'_>,
    trigger: Trigger,
    aside: &[Aside],
) -> Result<Option<String>, String> {
    if !state.cutover.is_cut_over(book_id) {
        return Ok(None);
    }
    if !book_exists(state, book_id).await? {
        return Ok(None);
    }
    let Some(current) = read_structure(state, book_id, live).await?.and_then(|c| c.select(which)) else {
        return Ok(None);
    };
    let rows = match current.root() {
        Some(root) => of_manuscript(&list(state, book_id).await, &root, current.stored_primary(book_id)),
        None => Vec::new(),
    };
    record_one(state, book_id, &current, &rows, &trigger, Locks::Held, aside).await
}

/// Record a checkpoint of the manuscript `current` reads, if it changed since `rows`'
/// newest (its own checkpoints, newest first).
async fn record_one(
    state: &AppState,
    book_id: &str,
    current: &Current,
    rows: &[Checkpoint],
    trigger: &Trigger,
    locks: Locks,
    aside: &[Aside],
) -> Result<Option<String>, String> {
    let latest = rows.first();
    let prev = match latest {
        Some(cp) => load_snapshot(state, book_id, cp).await,
        None => None,
    };

    let on_damage = match trigger {
        Trigger::BeforeRestore => OnDamage::Mark,
        _ => OnDamage::Fail,
    };
    let snapshot = capture(state, book_id, current, prev.as_ref(), locks, aside, on_damage).await?;
    // Unchanged, unless it keeps text aside the previous checkpoint did not (a
    // BeforeRestore record must hold it even when the manuscript itself is the same),
    // or it went into or came out of the trash since (P9b: the marker must follow it,
    // or a second trashing would be skipped with its last edits).
    let moved_trash = prev.as_ref().is_some_and(|p| p.in_trash != snapshot.in_trash);
    let same = prev.as_ref().is_some_and(|p| p.same_manuscript(&snapshot));
    if same && !moved_trash && prev.as_ref().is_some_and(|p| snapshot.aside_kept_by(p)) {
        return Ok(None);
    }
    // A first checkpoint of an empty manuscript records nothing worth listing.
    if latest.is_none() && snapshot.chapters.is_empty() && snapshot.aside.is_empty() {
        return Ok(None);
    }

    let (label, kind) = match trigger {
        Trigger::Boot if latest.is_none() => (BASELINE_LABEL.to_string(), "baseline"),
        Trigger::Restored(what) => (format!("Restored to: {what}"), "restore"),
        Trigger::TakenBack(what) => (what.clone(), "edit"),
        Trigger::Copied(what) if latest.is_none() => (what.clone(), "baseline"),
        _ if same && snapshot.in_trash => ("Moved to the trash".to_string(), "edit"),
        _ if same && moved_trash => ("Restored from the trash".to_string(), "edit"),
        _ => (describe(prev.as_ref(), &snapshot), "edit"),
    };
    let kind = if snapshot.in_trash { TRASH_KIND } else { kind };

    let encoded = serde_json::to_vec(&snapshot).map_err(|e| format!("encode snapshot: {e}"))?;
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let sha = tokio::task::spawn_blocking(move || put_blob(&crdt_dir, &book, &encoded))
        .await
        .map_err(|e| format!("worker: {e}"))??;

    let uuid = uuid::Uuid::new_v4().to_string();
    let fields = Fields::new()
        .str("uuid", &uuid)
        .str("book_id", book_id)
        .str("at", &crate::sync::now_stamp())
        .str("label", &label)
        .str("kind", kind)
        .str("snapshot", &sha)
        .opt_str("manuscript_id", current.root().as_deref());
    state
        .rhype
        .create(format!("Checkpoint.create({})", fields.render()))
        .await
        .map_err(|e| format!("insert checkpoint: {e}"))?;
    Ok(Some(format!("cp-{uuid}")))
}

/// A book's structure as a capture or restore reads it, turned to one manuscript.
#[derive(Clone)]
struct Current {
    /// The structure and tree ([`crate::manuscript::Read`]): `read.structure` is today's
    /// chapter-list shape (the project's legacy view, or `book:` itself), `read.view`
    /// the manuscript this is about (the primary, as read).
    read: crate::manuscript::Read,
    /// The heads of the structure document read.
    heads: Vec<String>,
}

impl Current {
    fn view(&self) -> &plotweb_crdt::project::ManuscriptView {
        &self.read.view
    }

    /// The root of the manuscript it reads.
    fn root(&self) -> Option<String> {
        self.read.view.manuscript.as_ref().map(|m| m.0.clone())
    }

    /// The primary manuscript as stored, whose history the checkpoints recorded before
    /// P9b are.
    fn stored_primary<'a>(&'a self, book_id: &'a str) -> &'a str {
        self.read.stored_primary.as_ref().map_or(book_id, |p| p.as_str())
    }

    /// This read turned to manuscript `which`; `None` unless it is a live one.
    fn select(self, which: Which<'_>) -> Option<Current> {
        let Current { read, heads } = self;
        Some(Current { read: read.select(which)?, heads })
    }

    /// Every manuscript in the trash, each as a read of it.
    fn trashed(&self) -> Vec<Current> {
        self.read
            .trashed_manuscripts()
            .iter()
            .filter_map(|root| {
                let Current { read, heads } = self.clone();
                Some(Current { read: read.select_trashed(root)?, heads })
            })
            .collect()
    }

    /// Whether the manuscript it reads is live (not in the trash).
    fn is_live(&self) -> bool {
        let view = self.view();
        view.manuscript.as_ref().is_some_and(|m| view.tree.manuscripts().contains(m))
    }

    /// The title a snapshot records: the project's for the **stored** primary (as
    /// before P9b), the manuscript's own for any other. Never the effective primary's
    /// (`manuscript::Read::title`), which moves to another manuscript while the stored
    /// primary is in the trash and would record a rename in it, and back, each time.
    fn snapshot_title(&self, book_id: &str) -> String {
        if self.root().as_deref() == Some(self.stored_primary(book_id)) {
            return self.read.structure.title.clone();
        }
        crate::manuscript::title_of(self.view(), &self.read.structure)
    }

    /// Every live manuscript, the primary first, then the others in the project's order.
    fn manuscripts(self) -> Vec<Current> {
        let primary = self.read.view.primary.clone();
        let mut roots: Vec<String> = self.read.view.tree.manuscripts().iter().map(|m| m.0.clone()).collect();
        roots.sort_by_key(|r| primary.as_ref().is_none_or(|p| p.as_str() != r));
        roots.iter().filter_map(|r| self.clone().select(Which::Named(r))).collect()
    }
}

/// The canonical structure of a book, with the heads of the generation it was read
/// from and its manuscript tree (the primary manuscript's view); `None` when the store
/// holds no structure for it. **The caller holds a [`crate::projects::Decision`]** and
/// passes what it named (phase P, P4): nothing here decides, and the locks it needs are
/// already held.
///
/// For a project-backed book (phase P, P2) the heads are the project's (recorded as
/// `book_heads`; comparisons ignore heads).
async fn read_structure(state: &AppState, book_id: &str, live: Live) -> Result<Option<Current>, String> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || {
        Ok(crate::manuscript::read_blocking_with_heads(&crdt_dir, &book, live == Live::Project)?
            .map(|(read, heads)| Current { read, heads }))
    })
    .await
    .map_err(|e| format!("worker: {e}"))?
}

/// What a decision named, for [`read_structure`]; `Err` when it could not decide.
fn live_of(mode: &crate::projects::Mode) -> Result<Live, String> {
    match mode {
        crate::projects::Mode::Project => Ok(Live::Project),
        crate::projects::Mode::Book => Ok(Live::Book),
        crate::projects::Mode::Unavailable(e) => Err(e.clone()),
    }
}

/// Every node of the manuscript as a snapshot entry without its content: the root's
/// own body first (if it has one), then every node below the root, depth first,
/// excluded ones included. A flat book's entries are exactly its chapters, each
/// recorded as version 1 recorded it.
fn shape(view: &plotweb_crdt::project::ManuscriptView) -> Vec<SnapChapter> {
    let Some(root) = &view.manuscript else {
        return Vec::new();
    };
    let entry = |id: &str, parent: Option<String>| {
        let r = view.record(id);
        let body = r.and_then(|r| r.body.clone());
        SnapChapter {
            id: id.to_string(),
            title: view.title(id).to_string(),
            parent,
            excluded: r.is_some_and(|r| r.excluded),
            container: body.is_none(),
            body: body.filter(|b| *b != format!("chapter:{id}")),
            role: r.and_then(|r| r.role.as_ref()).map(|role| role.0.clone()),
            no_role: r.is_some_and(|r| r.role.is_none()),
            unnumbered: r.is_some_and(|r| !r.numbered),
            ..SnapChapter::default()
        }
    };
    let mut out = Vec::new();
    if view.body(root.as_str()).is_some() {
        out.push(entry(root.as_str(), None));
    }
    for id in view.manuscript_nodes() {
        let parent = view.tree.parent(id.as_str()).filter(|p| *p != root).map(|p| p.0.clone());
        out.push(entry(id.as_str(), parent));
    }
    out
}

/// What a capture does with a body that is there and cannot be read
/// (`crate::stored_body`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnDamage {
    /// It fails, to be tried again: an ordinary version has every text in it.
    Fail,
    /// It says so ([`SnapChapter::unreadable`]). Just before a restore only: there is no
    /// later, and failing would keep nothing of the texts that do read.
    Mark,
}

/// A body's text as a capture stored it.
struct Kept {
    /// Its blob's hash; empty when it could not be read.
    content: String,
    heads: Vec<String>,
    words: u64,
    unreadable: bool,
}

/// The manuscript `current` reads, as it is now. A body document that has not moved
/// since `prev` reuses `prev`'s content hash without being opened (true of a damaged one
/// too: that is the text it held). Any other document that cannot be read fails the
/// capture, or is marked where `on_damage` says so: a checkpoint never holds text that was
/// not really there.
async fn capture(
    state: &AppState,
    book_id: &str,
    current: &Current,
    prev: Option<&Snapshot>,
    locks: Locks,
    aside: &[Aside],
    on_damage: OnDamage,
) -> Result<Snapshot, String> {
    let entries = shape(current.view());
    let mut chapters = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(doc_id) = entry.body_doc() else {
            // No body: nothing to read, the empty text recorded.
            let Kept { content, words, .. } = store_content(state, book_id, String::new(), Vec::new()).await?;
            chapters.push(SnapChapter { content, words, ..entry });
            continue;
        };
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        let book = book_id.to_string();
        // Another book's body (`owners`) is not this book's text: it reads as absent.
        let heads = tokio::task::spawn_blocking(move || match crate::owners::ownership(&crdt_dir, &doc, &book) {
            crate::owners::Ownership::Foreign => Ok(None),
            // Unknown owner: the capture fails (retried later), never records `""`.
            crate::owners::Ownership::Unreadable(e) => Err(format!("its owner cannot be read: {e}")),
            crate::owners::Ownership::Mine => crate::sync::doc_heads(&crdt_dir, &doc).map_err(|e| e.to_string()),
        })
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| format!("{doc_id}: {e}"))?
        .unwrap_or_default();
        if !heads.is_empty()
            && let Some(was) = prev.and_then(|p| p.chapter(&entry.id))
            && was.heads == heads
            && was.body_doc().as_deref() == Some(doc_id.as_str())
        {
            chapters.push(SnapChapter {
                heads: was.heads.clone(),
                content: was.content.clone(),
                words: was.words,
                ..entry
            });
            continue;
        }
        let Kept { content, heads, words, unreadable } =
            capture_chapter(state, book_id, &entry.id, &doc_id, locks, on_damage).await?;
        chapters.push(SnapChapter { content, heads, words, unreadable, ..entry });
    }

    // Bodies outside the manuscript a restore is about to overwrite: read whole (no
    // reuse), and only those the store holds.
    let mut kept = Vec::new();
    for a in aside {
        let crdt_dir = state.crdt_dir.clone();
        let doc = a.doc.clone();
        let book = book_id.to_string();
        // Only this book's documents (another book's is never written by a restore of
        // this one), and only those the store holds.
        let keep = tokio::task::spawn_blocking(move || match crate::owners::ownership(&crdt_dir, &doc, &book) {
            crate::owners::Ownership::Foreign => Ok(false),
            crate::owners::Ownership::Unreadable(e) => Err(format!("its owner cannot be read: {e}")),
            crate::owners::Ownership::Mine => crate::sync::doc_exists(&crdt_dir, &doc).map_err(|e| e.to_string()),
        })
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| format!("{}: {e}", a.doc))?;
        if !keep {
            continue;
        }
        // Damaged, it is not kept, whatever `on_damage`: the restore is refused.
        let Kept { content, heads, words, .. } =
            capture_chapter(state, book_id, &a.id, &a.doc, locks, OnDamage::Fail).await?;
        kept.push(SnapChapter {
            id: a.id.clone(),
            title: a.title.clone(),
            heads,
            content,
            words,
            body: Some(a.doc.clone()).filter(|d| *d != format!("chapter:{}", a.id)),
            ..SnapChapter::default()
        });
    }

    Ok(Snapshot {
        version: SNAPSHOT_VERSION,
        book_heads: current.heads.clone(),
        title: current.snapshot_title(book_id),
        root: current.root(),
        chapters,
        aside: kept,
        in_trash: !current.is_live(),
    })
}

/// Read one body's content and store it. The canonical
/// body is the text; a chapter's own body (`chapter:{id}`) with no canonical copy yet
/// is served from git, so git's text is what it holds, and a body in neither (created,
/// never written) is empty. An unreadable canonical body, or a git read that fails for
/// any other reason, fails the capture — it is retried on the next change or boot
/// rather than recorded as stale or empty text a restore would then write back. A damaged
/// canonical body is `on_damage`'s; a store that cannot be read now always fails it.
async fn capture_chapter(
    state: &AppState,
    book_id: &str,
    id: &str,
    doc_id: &str,
    locks: Locks,
    on_damage: OnDamage,
) -> Result<Kept, String> {
    /// The canonical text (`None`: there is none), or that it is damaged.
    enum Read {
        Text(Option<(String, Vec<String>)>),
        Damaged,
    }
    let read = || {
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.to_string();
        let book = book_id.to_string();
        tokio::task::spawn_blocking(move || match crate::owners::ownership(&crdt_dir, &doc, &book) {
            // Another book's body (`owners`): this book has no canonical text for it.
            crate::owners::Ownership::Foreign => Ok(Read::Text(None)),
            crate::owners::Ownership::Unreadable(e) => Err(format!("{doc}: its owner cannot be read: {e}")),
            crate::owners::Ownership::Mine => match crate::sync::canonical_body(&crdt_dir, &doc) {
            Ok(Some((bytes, heads))) => plotweb_crdt::materialize_body(&bytes)
                .map(|content| Read::Text(Some((content, heads))))
                .map_err(|e| format!("{doc}: unreadable: {e}")),
            Ok(None) => Ok(Read::Text(None)),
            Err(crate::sync::SyncError::Damaged(_)) if on_damage == OnDamage::Mark => Ok(Read::Damaged),
            Err(e) => Err(format!("{doc}: {e}")),
            },
        })
    };
    let canonical = match locks {
        Locks::Held => read().await,
        Locks::Take => {
            let lock = state.doc_locks.for_doc(doc_id);
            let _guard = lock.lock().await;
            read().await
        }
    }
    .map_err(|e| format!("worker: {e}"))??;
    let canonical = match canonical {
        Read::Text(found) => found,
        Read::Damaged => {
            return Ok(Kept { content: String::new(), heads: Vec::new(), words: 0, unreadable: true });
        }
    };
    let own_chapter = doc_id == format!("chapter:{id}");
    let (content, heads) = match canonical {
        Some(found) => found,
        // Any other body has no git copy.
        None if !own_chapter => (String::new(), Vec::new()),
        // No canonical body: git's copy while git is live. Once it is frozen (F6) git
        // is no copy of the chapter, and a body no store holds is empty.
        None => match state.live_git().map(|git| git.get_chapter(book_id, id)) {
            None => (String::new(), Vec::new()),
            Some(read) => match read.await {
            Ok(c) => (c.content, Vec::new()),
            Err(
                plotweb_git::error::GitStoreError::ChapterNotFound(_)
                | plotweb_git::error::GitStoreError::BookNotFound(_),
            ) => (String::new(), Vec::new()),
            Err(e) => return Err(format!("{doc_id}: git read failed: {e}")),
            },
        },
    };
    store_content(state, book_id, content, heads).await
}

/// Store `content` as a blob.
async fn store_content(
    state: &AppState,
    book_id: &str,
    content: String,
    heads: Vec<String>,
) -> Result<Kept, String> {
    let words = plotweb_git::chapter::count_words(&content);
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let sha = tokio::task::spawn_blocking(move || put_blob(&crdt_dir, &book, content.as_bytes()))
        .await
        .map_err(|e| format!("worker: {e}"))??;
    Ok(Kept { content: sha, heads, words, unreadable: false })
}

// ── Describing and diffing ──────────────────────────────────────────────────

/// A one-line label for what changed from `prev` to `next`.
pub fn describe(prev: Option<&Snapshot>, next: &Snapshot) -> String {
    let mut phrases: Vec<String> = Vec::new();
    let empty = Snapshot {
        version: SNAPSHOT_VERSION,
        book_heads: Vec::new(),
        title: next.title.clone(),
        root: None,
        chapters: Vec::new(),
        aside: Vec::new(),
        in_trash: false,
    };
    let prev = prev.unwrap_or(&empty);

    if prev.title != next.title {
        phrases.push(format!("Renamed the book to “{}”", next.title));
    }
    let mut edited = Vec::new();
    let mut moved = false;
    for ch in &next.chapters {
        match prev.chapter(&ch.id) {
            None if ch.unreadable => phrases.push(format!("“{}” could not be read", ch.title)),
            None => phrases.push(format!("Added “{}”", ch.title)),
            Some(was) => {
                if ch.unreadable && !was.unreadable {
                    phrases.push(format!("“{}” could not be read", ch.title));
                }
                if was.title != ch.title {
                    phrases.push(format!("Renamed “{}” to “{}”", was.title, ch.title));
                }
                if was.content != ch.content && !ch.unreadable {
                    edited.push(ch.title.clone());
                }
                if was.parent != ch.parent {
                    moved = true;
                }
                match (was.excluded, ch.excluded) {
                    (false, true) => phrases.push(format!("Excluded “{}”", ch.title)),
                    (true, false) => phrases.push(format!("Included “{}”", ch.title)),
                    _ => {}
                }
            }
        }
    }
    match edited.len() {
        0 => {}
        1 | 2 => phrases.extend(edited.iter().map(|t| format!("Edited “{t}”"))),
        n => phrases.push(format!("Edited {n} chapters")),
    }
    for ch in &prev.chapters {
        if next.chapter(&ch.id).is_none() {
            phrases.push(format!("Deleted “{}”", ch.title));
        }
    }
    let kept_prev: Vec<&str> = prev
        .chapters
        .iter()
        .filter(|c| next.chapter(&c.id).is_some())
        .map(|c| c.id.as_str())
        .collect();
    let kept_next: Vec<&str> = next
        .chapters
        .iter()
        .filter(|c| prev.chapter(&c.id).is_some())
        .map(|c| c.id.as_str())
        .collect();
    for ch in &next.aside {
        if !prev.aside.iter().any(|was| was.same_node(ch) && was.content == ch.content) {
            phrases.push(format!("Kept “{}” from outside the manuscript", ch.title));
        }
    }
    if moved {
        phrases.push("Reorganised the manuscript".to_string());
    } else if kept_prev != kept_next {
        phrases.push("Reordered chapters".to_string());
    }

    match phrases.len() {
        0 => "No changes to the manuscript".to_string(),
        1..=3 => phrases.join("; "),
        n => format!("{}; {}; and {} more changes", phrases[0], phrases[1], n - 2),
    }
}

/// The chapters that differ between `older` (`None` = an empty book) and `newer`, as
/// prose line diffs: changed and renamed chapters in `newer`'s order, then deleted ones.
/// Reads every blob it needs off the async runtime.
pub async fn diff(
    state: &AppState,
    book_id: &str,
    older: Option<Snapshot>,
    newer: Snapshot,
) -> CommitDiff {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || diff_blocking(&crdt_dir, &book, older.as_ref(), &newer))
        .await
        .unwrap_or_else(|e| {
            eprintln!("[history] book:{book_id}: diff worker failed: {e}");
            CommitDiff {
                changed_chapters: Vec::new(),
            }
        })
}

fn diff_blocking(
    crdt_dir: &Path,
    book_id: &str,
    older: Option<&Snapshot>,
    newer: &Snapshot,
) -> CommitDiff {
    let lines_of = |ch: &SnapChapter| {
        crate::line_diff::prose_lines(&read_content(crdt_dir, book_id, &ch.content).unwrap_or_default())
    };
    let mut changed = Vec::new();
    for ch in &newer.chapters {
        match older.and_then(|o| o.chapter(&ch.id)) {
            // Never drawn as a text deleted whole.
            was if ch.unreadable => {
                if !was.is_some_and(|w| w.unreadable) {
                    changed.push(ChapterDiff {
                        chapter_id: ch.id.clone(),
                        chapter_title: ch.title.clone(),
                        change_type: "could not be read".into(),
                        hunks: Vec::new(),
                    });
                }
            }
            None => changed.push(ChapterDiff {
                chapter_id: ch.id.clone(),
                chapter_title: ch.title.clone(),
                change_type: "added".into(),
                hunks: crate::line_diff::whole(&lines_of(ch), '+'),
            }),
            Some(was) if was.content != ch.content => changed.push(ChapterDiff {
                chapter_id: ch.id.clone(),
                chapter_title: ch.title.clone(),
                change_type: "modified".into(),
                hunks: crate::line_diff::line_hunks(&lines_of(was), &lines_of(ch)),
            }),
            Some(was) if was.title != ch.title => changed.push(ChapterDiff {
                chapter_id: ch.id.clone(),
                chapter_title: ch.title.clone(),
                change_type: "renamed".into(),
                hunks: Vec::new(),
            }),
            Some(_) => {}
        }
    }
    if let Some(older) = older {
        for ch in &older.chapters {
            if newer.chapter(&ch.id).is_none() {
                changed.push(ChapterDiff {
                    chapter_id: ch.id.clone(),
                    chapter_title: ch.title.clone(),
                    change_type: "deleted".into(),
                    hunks: crate::line_diff::whole(&lines_of(ch), '-'),
                });
            }
        }
    }
    CommitDiff {
        changed_chapters: changed,
    }
}

// ── Restore ─────────────────────────────────────────────────────────────────

/// One node of the manuscript a restore brings back (a chapter, for a flat version).
#[derive(Debug, Clone)]
pub struct RestoreChapter {
    pub id: String,
    pub title: String,
    /// Its body's text ("" for a node without a body, and for one the version could not
    /// read).
    pub content: String,
    /// The version does not know its text ([`SnapChapter::unreadable`]): whatever text it
    /// has now is left as it is, and the restore says so ([`RestoreError::Partial`]).
    pub unreadable: bool,
    /// Its parent, `None` directly under the manuscript root.
    pub parent: Option<String>,
    /// Its body document, `None` for a node without one.
    pub body: Option<String>,
    pub excluded: bool,
    /// The role the version recorded (`None`: no role), if [`Self::role_recorded`].
    pub role: Option<String>,
    /// The version recorded the node's role (version 2). A version 1 snapshot or a git
    /// commit did not: the node keeps the role it has.
    pub role_recorded: bool,
    pub numbered: bool,
    /// The manuscript root's own body, not a node below it.
    pub root: bool,
}

impl RestoreChapter {
    /// A top-level chapter with its own `chapter:{id}` body: every node of a flat
    /// version (a version 1 snapshot, a git commit).
    pub fn chapter(id: String, title: String, content: String) -> Self {
        RestoreChapter {
            body: Some(format!("chapter:{id}")),
            id,
            title,
            content,
            unreadable: false,
            parent: None,
            excluded: false,
            role: None,
            role_recorded: false,
            numbered: true,
            root: false,
        }
    }

    /// The entry `entry` of `snapshot`, with its text.
    pub fn of_snapshot(snapshot: &Snapshot, entry: &SnapChapter, content: String) -> Self {
        RestoreChapter {
            id: entry.id.clone(),
            title: entry.title.clone(),
            content,
            unreadable: entry.unreadable,
            parent: entry.parent.clone(),
            body: entry.body_doc(),
            excluded: entry.excluded,
            role: entry.role.clone(),
            role_recorded: entry.role_recorded(),
            numbered: !entry.unnumbered,
            root: snapshot.is_root(entry),
        }
    }

    fn is_flat_chapter(&self) -> bool {
        !self.root
            && self.parent.is_none()
            && !self.excluded
            && self.body.as_deref() == Some(format!("chapter:{}", self.id).as_str())
    }
}

/// What a restore answers when a `book:`-served book is asked to take a version it
/// cannot hold.
pub const UNEXPRESSIBLE_ON_BOOK: &str = "this version has parts, scenes or excluded \
    chapters, which this book cannot hold until it is served as a project; nothing was \
    restored";

/// Why a restore did not (fully) happen.
#[derive(Debug)]
pub enum RestoreError {
    /// The book has no canonical copy to write into; the caller restores through git.
    NoCanonical,
    /// Nothing was written.
    Failed(String),
    /// A project-backed book (phase P, P2) could not take the restore exactly (a
    /// change from another device, or a shape the old structure cannot express).
    /// Nothing was written; the route answers 409.
    Conflict(String),
    /// The version has a shape this book cannot hold (phase P, P5: nesting, exclusion
    /// or other body documents, onto a book served from `book:`; or a version of
    /// another manuscript). Nothing was written and nothing dropped; the route answers
    /// 409 with this message.
    Unexpressible(String),
    /// The chapter list was written but these chapters' text was not. The state
    /// reached is recorded as an ordinary checkpoint, not as the restore. The nodes it
    /// took back from other manuscripts (P9b) were taken back all the same.
    Partial(Vec<String>, Vec<TakenBack>),
    /// The manuscript the version is of is not a live manuscript of the book (phase P,
    /// P9b: in the trash, or gone). Nothing was written; the route answers 409 with
    /// [`MANUSCRIPT_NOT_LIVE`].
    ManuscriptGone,
}

/// What a restore onto a manuscript in the trash answers (P9b): its history reads, but
/// is not restored until the manuscript is.
pub const MANUSCRIPT_NOT_LIVE: &str = "this manuscript is in the trash; restore the \
    manuscript before restoring one of its versions. Nothing was restored";

/// A node a restore took back from another manuscript (P9b): a version is a version,
/// so a node it holds is put back where it had it, wherever the node is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TakenBack {
    /// The node's id.
    pub node: String,
    /// Its title before the restore.
    pub title: String,
    /// The root of the manuscript it was in.
    pub from_manuscript: String,
    /// That manuscript's title.
    pub from_manuscript_title: String,
    /// Its children there the version does not hold: they stay in the project, moved
    /// to the notes root (each with its subtree). Absent when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved_to_notes: Vec<NodeRef>,
}

/// A node, by id and title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeRef {
    pub node: String,
    pub title: String,
}

/// What a restore did beyond bringing the version back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restored {
    /// Nodes taken back from other manuscripts, in the version's order. Each of those
    /// manuscripts recorded a checkpoint before (`BeforeRestore`) and after, so its own
    /// history can undo it.
    pub taken_back: Vec<TakenBack>,
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreError::NoCanonical => write!(f, "the book has no canonical copy"),
            RestoreError::Failed(e) => write!(f, "{e}"),
            RestoreError::Conflict(e) => write!(f, "{e}"),
            RestoreError::Unexpressible(e) => write!(f, "{e}"),
            RestoreError::ManuscriptGone => write!(f, "{MANUSCRIPT_NOT_LIVE}"),
            RestoreError::Partial(titles, _) => {
                write!(f, "could not restore the text of: {}", titles.join(", "))
            }
        }
    }
}

/// Bring `chapters` back as the book's manuscript, written forward (see the module
/// docs). `label` names the version, for the checkpoint recorded afterwards.
///
/// Holds the `project:{id}` lock (and the `book:` lock, for a book served from it) and
/// the lock of every body document in the current manuscript or the target for the
/// whole run. Every other path takes at most those two structure locks, in that order,
/// and never a body lock while holding one, so taking several here cannot deadlock
/// with them; two restores of one book are serialized by the history lock, taken first.
pub async fn restore(
    state: &AppState,
    book_id: &str,
    chapters: Vec<RestoreChapter>,
    label: &str,
) -> Result<(), RestoreError> {
    restore_in(state, book_id, Which::Primary, chapters, label).await.map(|_| ())
}

/// [`restore`] onto manuscript `which` (phase P, P9b): its nodes are brought back to
/// `chapters` under that manuscript's root; a node the version holds that is now in
/// another manuscript is taken back ([`Restored::taken_back`]), its text kept aside in
/// this manuscript's `BeforeRestore` checkpoint as for any node from outside it, and
/// that manuscript records a checkpoint before and after. A manuscript that is not live
/// is refused ([`RestoreError::ManuscriptGone`]), nothing written.
pub async fn restore_in(
    state: &AppState,
    book_id: &str,
    which: Which<'_>,
    chapters: Vec<RestoreChapter>,
    label: &str,
) -> Result<Restored, RestoreError> {
    let history = history_lock(state, book_id);
    let _history = history.lock().await;

    // Which structure is live, decided under the project's lock held for the whole run
    // (phase P, P4): a project-backed book's restore is written to the project (through
    // the legacy adapter when both shapes are flat, P2; as tree operations otherwise,
    // P5); any other book's goes to `book:`, under its lock too.
    // Made once: everything below (both captures included) works on this decision and
    // never decides again, so a flag change mid-restore waits for the restore to finish.
    let decision = crate::projects::decide(state, book_id).await;
    let live = live_of(&decision.mode).map_err(RestoreError::Failed)?;
    decision.scope(restore_decided(state, book_id, which, chapters, label, live)).await
}

/// [`restore`] once the structure document is decided and its locks are held.
async fn restore_decided(
    state: &AppState,
    book_id: &str,
    which: Which<'_>,
    chapters: Vec<RestoreChapter>,
    label: &str,
    live: Live,
) -> Result<Restored, RestoreError> {
    let is_project = live == Live::Project;
    let book_doc = if is_project {
        crate::projects::doc_id(book_id)
    } else {
        format!("book:{book_id}")
    };
    let current = match read_structure(state, book_id, live).await {
        Ok(Some(current)) => current,
        Ok(None) => return Err(RestoreError::NoCanonical),
        Err(e) => return Err(RestoreError::Failed(e)),
    };
    // The manuscript restored (P9b), decided under the lock: one in the trash is not.
    let Some(current) = current.select(which) else {
        return Err(RestoreError::ManuscriptGone);
    };
    let target = current.root();
    let target_which = match &target {
        Some(root) => Which::Named(root.as_str()),
        None => Which::Primary,
    };
    let flat = chapters.iter().all(RestoreChapter::is_flat_chapter);
    // `book:` holds a chapter list and nothing else: refused before anything is
    // written (or even kept), so the book is exactly as it was.
    if !is_project && !flat {
        return Err(RestoreError::Unexpressible(UNEXPRESSIBLE_ON_BOOK.to_string()));
    }

    // The nodes of the manuscript now (what the kept checkpoint records).
    let recorded: BTreeSet<String> = shape(current.view()).into_iter().map(|c| c.id).collect();

    // Version nodes now in another manuscript (P9b): taken back. That manuscript's
    // checkpoints around the restore let its own history undo it.
    let tree = &current.view().tree;
    let version_ids: BTreeSet<&str> = chapters.iter().map(|c| c.id.as_str()).collect();
    let taken_back: Vec<TakenBack> = chapters
        .iter()
        .filter(|c| !c.root)
        .filter_map(|c| {
            let from = plotweb_crdt::project::binder::manuscript_of(tree, &c.id)?;
            if Some(from.as_str()) == target.as_deref() {
                return None;
            }
            // Its title as readers see it (the project's for the primary, §2.3).
            let other = current.clone().select(Which::Named(from.as_str()));
            // Its live children the version does not hold: a node brought back from
            // outside the manuscript comes alone (`restore_manuscript`), they go to the
            // notes root.
            let moved_to_notes = tree
                .children(&c.id)
                .iter()
                .filter(|k| tree.is_live(k.as_str()) && !version_ids.contains(k.as_str()))
                .map(|k| NodeRef { node: k.0.clone(), title: tree.record(k.as_str()).map(|r| r.title.clone()).unwrap_or_default() })
                .collect();
            Some(TakenBack {
                moved_to_notes,
                node: c.id.clone(),
                title: current.view().title(&c.id).to_string(),
                from_manuscript_title: other.map(|o| o.read.title()).unwrap_or_default(),
                from_manuscript: from.0,
            })
        })
        .collect();
    let version_has: BTreeSet<String> = version_ids.iter().map(|id| id.to_string()).collect();
    let mut others: Vec<String> = Vec::new();
    for t in &taken_back {
        if !others.contains(&t.from_manuscript) {
            others.push(t.from_manuscript.clone());
        }
    }
    // Version nodes the restore brings back from outside the manuscript (the notes, the
    // trash, a deleted chapter's body): their current text is kept aside first, since
    // the restore writes over it and no manuscript checkpoint holds it.
    let mut aside: Vec<Aside> = chapters
        .iter()
        .filter(|c| !c.root && !recorded.contains(&c.id))
        .filter_map(|c| {
            let doc = match current.view().record(&c.id) {
                Some(r) => r.body.clone(),
                None => c.body.clone(),
            }?;
            Some(Aside {
                id: c.id.clone(),
                title: current.view().record(&c.id).map_or_else(|| c.title.clone(), |r| r.title.clone()),
                doc,
            })
        })
        .collect();

    // Every other body document the version names and the restore may write (a node
    // that has no body now or a different one, a container, the root): kept too.
    let mut captured: BTreeSet<String> = shape(current.view())
        .iter()
        .filter_map(SnapChapter::body_doc)
        .chain(aside.iter().map(|a| a.doc.clone()))
        .collect();
    for c in &chapters {
        if let Some(doc) = &c.body
            && captured.insert(doc.clone())
        {
            aside.push(Aside { id: c.id.clone(), title: c.title.clone(), doc: doc.clone() });
        }
    }

    // Every body the current manuscript, the version or the nodes it names hold now,
    // locked in one order.
    let mut involved: BTreeSet<String> = current
        .read
        .structure
        .chapters
        .iter()
        .map(|(id, _)| format!("chapter:{id}"))
        .collect();
    involved.extend(shape(current.view()).iter().filter_map(SnapChapter::body_doc));
    // And every body of a manuscript it takes nodes back from: its checkpoints around
    // the restore are taken under the same locks.
    for other in &others {
        if let Some(o) = current.clone().select(Which::Named(other)) {
            involved.extend(shape(o.view()).iter().filter_map(SnapChapter::body_doc));
        }
    }
    involved.extend(chapters.iter().filter_map(|c| c.body.clone()));
    involved.extend(aside.iter().map(|a| a.doc.clone()));
    let mut _body_guards = Vec::with_capacity(involved.len());
    for doc in &involved {
        _body_guards.push(state.doc_locks.for_doc(doc).lock_owned().await);
    }

    // Keep the version being replaced, including edits the debounce has not yet
    // recorded: once restored over, yrs keeps no copy of that text. A text that is
    // damaged is marked as one that could not be read, and the bytes are set aside before
    // the version's text takes their place (`sync::restore_body_content`). If it cannot be
    // captured at all the restore still goes ahead — but then no
    // current chapter is removed, since its text would be kept nowhere. Text from
    // outside the manuscript the restore writes over has no other copy: if it cannot
    // be kept, nothing is restored.
    let kept = match record_held(state, book_id, live, target_which, Trigger::BeforeRestore, &aside).await {
        Ok(_) => true,
        Err(e) if !aside.is_empty() => {
            return Err(RestoreError::Failed(format!(
                "could not keep the current text of what the version brings back ({e}); \
                 nothing was restored"
            )));
        }
        Err(e) => {
            eprintln!(
                "[history] book:{book_id}: could not keep the version being restored over \
                 ({e}); keeping every current chapter"
            );
            false
        }
    };
    // Nor is a chapter the version does not have removed when its text is damaged: the
    // checkpoint could only say that it was there.
    let left_out = shape(current.view()).iter().filter(|c| !version_has.contains(&c.id)).filter_map(SnapChapter::body_doc).collect();
    let kept = kept && !any_damaged(state, left_out).await;

    // Each manuscript it takes nodes back from keeps its version too (nothing of it
    // is lost if this fails: the nodes taken back are in the checkpoint just kept, and
    // nothing else of it is written over).
    for other in &others {
        if let Err(e) = record_held(state, book_id, live, Which::Named(other), Trigger::BeforeRestore, &[]).await {
            eprintln!("[history] book:{book_id}: could not keep manuscript {other} before a restore took nodes back from it: {e}");
        }
    }

    // The chapter-list path (P2/P4) only where it is exact: a flat version onto a flat
    // book, bringing nothing back from outside the manuscript but childless chapters
    // from the trash. Only for the primary manuscript: the chapter list is its.
    let legacy = flat
        && current.view().is_primary()
        && current.view().is_flat()
        && chapters.iter().all(|c| {
            let tree = &current.view().tree;
            recorded.contains(&c.id)
                || !tree.contains(&c.id)
                || (tree.trash().iter().any(|t| t.as_str() == c.id) && tree.children(&c.id).is_empty())
        });
    let after = After { which: target_which, title: current.read.title(), others: &others, taken_back };
    if is_project && !legacy {
        let chapters = restore_tree(state, book_id, &current, chapters, kept).await?;
        return finish_restore(state, book_id, &chapters, label, live, after).await;
    }

    let want: Vec<(String, String)> = chapters
        .iter()
        .map(|c| (c.id.clone(), c.title.clone()))
        .collect();
    // Only a chapter the kept checkpoint recorded is ever removed: one the tree cannot
    // hold (a damaged `book:`: a reserved or empty id) stays, at the end.
    let replace = move |s: &mut plotweb_crdt::BookStructure| {
        let mut next = want;
        let mut removed = Vec::new();
        for (id, title) in &s.chapters {
            if next.iter().any(|(w, _)| w == id) {
                continue;
            }
            if kept && recorded.contains(id) {
                removed.push(id.clone());
            } else {
                next.push((id.clone(), title.clone()));
            }
        }
        s.chapters = next;
        Ok::<_, String>(removed)
    };
    if is_project {
        // `read_structure` above made sure the project exists, under this lock.
        use crate::projects::Outcome;
        match crate::projects::edit_held(state, book_id, replace).await {
            Outcome::Applied(changed) => {
                if changed {
                    state.mirror.mark(book_id, &book_doc, crate::mirror::Target::Structure);
                }
            }
            Outcome::Refused(e) => return Err(RestoreError::Failed(format!("restore refused: {e}"))),
            Outcome::Conflict(e) => return Err(RestoreError::Conflict(format!("{book_doc}: {e}"))),
            Outcome::Failed(e) => return Err(RestoreError::Failed(e)),
        }
        return finish_restore(state, book_id, &chapters, label, live, after).await;
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let edited = tokio::task::spawn_blocking(move || {
        crate::sync::edit_structure(&crdt_dir, &book, replace)
    })
    .await;
    match edited {
        Ok(Ok(crate::sync::StructureEdit::Applied(changed))) => {
            if changed {
                state.mirror.mark(book_id, &book_doc, crate::mirror::Target::Structure);
            }
        }
        Ok(Ok(crate::sync::StructureEdit::Refused(e))) => {
            return Err(RestoreError::Failed(format!("restore refused: {e}")));
        }
        Ok(Ok(crate::sync::StructureEdit::NoCanonical)) => return Err(RestoreError::NoCanonical),
        Ok(Err(e)) => return Err(RestoreError::Failed(format!("{book_doc}: {e}"))),
        Err(e) => return Err(RestoreError::Failed(format!("worker: {e}"))),
    }
    finish_restore(state, book_id, &chapters, label, live, after).await
}

/// Whether any of `docs` is stored and cannot be read (now, or at all).
async fn any_damaged(state: &AppState, docs: Vec<String>) -> bool {
    let crdt_dir = state.crdt_dir.clone();
    tokio::task::spawn_blocking(move || docs.iter().any(|doc| crate::sync::canonical_body(&crdt_dir, doc).is_err()))
        .await
        .unwrap_or(true)
}

/// What [`finish_restore`] records after the restore, beside the restored manuscript.
struct After<'a> {
    /// The manuscript restored.
    which: Which<'a>,
    /// Its title, for the other manuscripts' labels.
    title: String,
    /// The manuscripts it took nodes back from.
    others: &'a [String],
    taken_back: Vec<TakenBack>,
}

/// A project-backed book's restore as tree operations (phase P, P5): the version's
/// nodes put back where it had them ([`plotweb_crdt::project::restore_manuscript`]) on
/// a copy of the project, checked, and saved once. The caller holds the project's lock.
async fn restore_tree(
    state: &AppState,
    book_id: &str,
    current: &Current,
    mut chapters: Vec<RestoreChapter>,
    kept: bool,
) -> Result<Vec<RestoreChapter>, RestoreError> {
    use plotweb_common::tree::{NodeId, Role, default_role};
    let doc = crate::projects::doc_id(book_id);
    let Some(manuscript) = current.view().manuscript.clone() else {
        return Err(RestoreError::Unexpressible(
            "this book has no manuscript to restore the version into; nothing was restored".into(),
        ));
    };
    if chapters.iter().any(|c| c.root && c.id != manuscript.as_str()) {
        return Err(RestoreError::Unexpressible(
            "this version is of another manuscript; nothing was restored".into(),
        ));
    }
    let root_body = chapters.iter().find(|c| c.root).and_then(|c| c.body.clone());
    // A version that recorded no role (version 1) keeps the role a node has, and gives
    // a node it brings back the one its depth has in the manuscript's levels; a
    // version 2 role (none included) is restored exactly.
    let mut depth: HashMap<&str, usize> = HashMap::new();
    let mut nodes = Vec::new();
    for c in chapters.iter().filter(|c| !c.root) {
        let d = c.parent.as_deref().and_then(|p| depth.get(p)).map_or(1, |d| d + 1);
        depth.insert(c.id.as_str(), d);
        let role = if c.role_recorded {
            c.role.clone().map(Role)
        } else {
            match current.view().record(&c.id) {
                Some(r) => r.role.clone(),
                None => default_role(&current.view().levels, d),
            }
        };
        nodes.push(plotweb_crdt::project::RestoreNode {
            id: NodeId::from(c.id.as_str()),
            parent: c.parent.as_deref().map(NodeId::from),
            title: c.title.clone(),
            role,
            numbered: c.numbered,
            excluded: c.excluded,
            body: c.body.clone(),
        });
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let written = tokio::task::spawn_blocking(move || {
        let Some((mut project, _)) =
            crate::projects::load_blocking(&crdt_dir, &book).map_err(RestoreError::Failed)?
        else {
            return Err(RestoreError::Failed(format!("{}: no project document", crate::projects::doc_id(&book))));
        };
        // A body document a node may keep only if it is this book's (or nobody's):
        // the version's text could not be written into another book's.
        let tree = project.tree();
        let mut foreign = BTreeSet::new();
        for id in nodes.iter().map(|n| &n.id).chain(std::iter::once(&manuscript)) {
            let Some(doc) = tree.record(id.as_str()).and_then(|r| r.body.clone()) else {
                continue;
            };
            match crate::owners::ownership(&crdt_dir, &doc, &book) {
                crate::owners::Ownership::Mine => {}
                crate::owners::Ownership::Foreign => {
                    foreign.insert(doc);
                }
                crate::owners::Ownership::Unreadable(e) => {
                    return Err(RestoreError::Failed(format!("{doc}: its owner cannot be read: {e}")));
                }
            }
        }
        let report = plotweb_crdt::project::restore_manuscript(
            &mut project,
            &manuscript,
            root_body.as_deref(),
            &nodes,
            kept,
            &foreign,
        )
        .map_err(|e| match e {
            plotweb_crdt::project::ProjectError::Automerge(e) => RestoreError::Failed(e),
            refusal => RestoreError::Conflict(refusal.to_string()),
        })?;
        if report.changed {
            crate::sync::save_project_doc(&crdt_dir, &crate::projects::doc_id(&book), &project.save())
                .map_err(|e| RestoreError::Failed(e.to_string()))?;
        }
        if !report.detached.is_empty() || !report.left_in_trash.is_empty() {
            eprintln!(
                "[history] book:{book}: restore detached to the notes: {:?}; left in the trash: {:?}",
                report.detached, report.left_in_trash
            );
        }
        Ok(report)
    })
    .await
    .map_err(|e| RestoreError::Failed(format!("worker: {e}")))?
    .map_err(|e| match e {
        RestoreError::Conflict(e) => RestoreError::Conflict(format!("{doc}: {e}")),
        RestoreError::Failed(e) => RestoreError::Failed(format!("{doc}: {e}")),
        other => other,
    })?;
    if written.changed {
        state.mirror.mark(book_id, &doc, crate::mirror::Target::Structure);
    }
    // A node that kept a body the version does not name: the version's text goes into
    // the body it kept (its current text is in the checkpoint just taken), and a node
    // the version had without a body keeps its text as it is.
    for (id, body) in written.kept_bodies {
        if let Some(c) = chapters.iter_mut().find(|c| c.id == id.as_str()) {
            if c.body.is_some() {
                c.body = Some(body);
            }
        }
    }
    Ok(chapters)
}

/// The rest of [`restore`] once the structure is written: every body's text, then
/// the checkpoint naming the restored version. The caller still holds every lock.
async fn finish_restore(
    state: &AppState,
    book_id: &str,
    chapters: &[RestoreChapter],
    label: &str,
    live: Live,
    after: After<'_>,
) -> Result<Restored, RestoreError> {
    let mut failed = Vec::new();
    for ch in chapters {
        let Some(doc_id) = ch.body.clone() else {
            continue;
        };
        if ch.unreadable {
            failed.push(ch.title.clone());
            continue;
        }
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        let content = ch.content.clone();
        let book = book_id.to_string();
        let applied = tokio::task::spawn_blocking(move || {
            // Only this book's bodies (`owners`): a restore never writes another book's.
            if !crate::owners::claim(&crdt_dir, &doc, &book, "restore")
                .map_err(crate::sync::SyncError::Store)?
            {
                return Err(crate::sync::SyncError::Store(format!(
                    "{doc} is owned by another book; not restored"
                )));
            }
            crate::sync::restore_body_content(
                &crdt_dir,
                &doc,
                "chapter",
                &content,
                plotweb_crdt::BodyKind::Chapter,
            )
        })
        .await;
        match applied {
            // Marked even when the text did not change: a chapter brought back may have
            // no git file yet, and the mirror's body pass is what fills it. Only a
            // `chapter:` body has a git file.
            Ok(Ok(changed)) => {
                // A note's text brought back carries no link index: derive it again, as
                // for a synced body update (`note_index`; a chapter's costs nothing).
                if changed {
                    state.note_index.mark(book_id, &doc_id);
                }
                if crate::mirror::target_of_doc(&doc_id).is_some() {
                    state.mirror.mark(
                        book_id,
                        &doc_id,
                        crate::mirror::Target::Body(plotweb_crdt::BodyKind::Chapter),
                    )
                }
            }
            Ok(Err(e)) => {
                eprintln!("[history] {doc_id}: restore write failed: {e}");
                failed.push(ch.title.clone());
            }
            Err(e) => {
                eprintln!("[history] {doc_id}: restore worker failed: {e}");
                failed.push(ch.title.clone());
            }
        }
    }

    // A restore that stopped partway is not the version it names: record what the
    // book now is as an ordinary change, and say what failed.
    let trigger = if failed.is_empty() {
        Trigger::Restored(label.to_string())
    } else {
        Trigger::Quiet
    };
    if let Err(e) = record_held(state, book_id, live, after.which, trigger, &[]).await {
        eprintln!("[history] book:{book_id}: could not record the restored version: {e}");
        // The background pass tries again once the book is quiet.
        state.checkpoints.mark(book_id);
    }
    // Each manuscript it took nodes back from: what it is now, saying why.
    for other in after.others {
        let mine: Vec<&TakenBack> = after.taken_back.iter().filter(|t| t.from_manuscript == *other).collect();
        let titles: Vec<String> = mine.iter().map(|t| format!("“{}”", t.title)).collect();
        let moved: Vec<String> =
            mine.iter().flat_map(|t| &t.moved_to_notes).map(|n| format!("“{}”", n.title)).collect();
        let mut what = format!("Restoring “{}” took back {}", after.title, titles.join(", "));
        if !moved.is_empty() {
            what.push_str(&format!(" ({} moved to the notes)", moved.join(", ")));
        }
        if let Err(e) = record_held(state, book_id, live, Which::Named(other), Trigger::TakenBack(what), &[]).await {
            eprintln!("[history] book:{book_id}: could not record manuscript {other} after a restore: {e}");
            state.checkpoints.mark(book_id);
        }
    }
    if failed.is_empty() {
        Ok(Restored { taken_back: after.taken_back })
    } else {
        Err(RestoreError::Partial(failed, after.taken_back))
    }
}

// ── Background passes ───────────────────────────────────────────────────────

/// Record a checkpoint for every due book. Returns how many were recorded. `idle` /
/// `max_wait` are parameters so a test can demand everything at once. A book whose
/// checkpoint fails goes back in the queue, to be tried again once it is next due.
///
/// The queue is keyed by book (a write does not say which manuscript it touched); a
/// due book records each of its live manuscripts that changed since its own last
/// checkpoint (phase P, P9b), so the count is of checkpoints, not books.
pub async fn flush(state: &AppState, idle: Duration, max_wait: Duration) -> usize {
    let mut recorded = 0;
    for book_id in state.checkpoints.take_due(idle, max_wait) {
        let results = match record_all(state, &book_id, Trigger::Quiet).await {
            Ok(results) => results,
            Err(e) => {
                eprintln!("[history] book:{book_id}: checkpoint failed, will retry: {e}");
                state.checkpoints.mark(&book_id);
                continue;
            }
        };
        let mut retry = false;
        for r in results {
            match r.result {
                Ok(Some(id)) => {
                    recorded += 1;
                    println!("[history] book:{book_id}: checkpoint {id} (manuscript {})", r.manuscript);
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!(
                        "[history] book:{book_id}: manuscript {}: checkpoint failed, will retry: {e}",
                        r.manuscript
                    );
                    retry = true;
                }
            }
        }
        if retry {
            state.checkpoints.mark(&book_id);
        }
    }
    recorded
}

/// The background pass. Idle books cost nothing.
pub async fn run(state: AppState) {
    loop {
        tokio::time::sleep(TICK).await;
        flush(&state, IDLE, MAX_WAIT).await;
    }
}

/// Counts from one boot pass: books, then checkpoints per manuscript (P9b).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BootSummary {
    pub books: usize,
    /// Manuscripts looked at (live ones, and trashed ones owed a last checkpoint).
    /// `baselines`, `recorded`, `unchanged` and manuscript `errors` count these.
    pub manuscripts: usize,
    /// Books with no structure to record (no canonical copy yet, or gone).
    pub without_structure: usize,
    pub baselines: usize,
    pub recorded: usize,
    pub unchanged: usize,
    pub errors: usize,
}

/// Checkpoint every live manuscript of every cut-over book that moved since its own
/// last checkpoint (a baseline for one with none). Idempotent.
pub async fn boot_pass(state: &AppState) -> BootSummary {
    let mut s = BootSummary::default();
    let mut books: Vec<String> = state
        .rhype
        .find("Book")
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| r.string("uuid"))
        .filter(|id| state.cutover.is_cut_over(id))
        .collect();
    books.sort();
    for book_id in books {
        s.books += 1;
        let results = match record_all(state, &book_id, Trigger::Boot).await {
            Ok(results) => results,
            Err(e) => {
                s.errors += 1;
                eprintln!("[history] book:{book_id}: boot checkpoint failed: {e}");
                continue;
            }
        };
        // No structure (or the book is gone): nothing to record.
        if results.is_empty() {
            s.without_structure += 1;
        }
        for r in results {
            s.manuscripts += 1;
            match r.result {
                Ok(Some(_)) if r.had_any => s.recorded += 1,
                Ok(Some(_)) => s.baselines += 1,
                Ok(None) => s.unchanged += 1,
                Err(e) => {
                    s.errors += 1;
                    eprintln!("[history] book:{book_id}: manuscript {}: boot checkpoint failed: {e}", r.manuscript);
                }
            }
        }
    }
    s
}

/// The boot hook: run [`boot_pass`] in the background and log it.
pub async fn run_boot(state: AppState) {
    let s = boot_pass(&state).await;
    println!(
        "[history] {} cut-over book(s) ({} without a structure yet), {} manuscript(s): {} baseline(s), {} catch-up checkpoint(s), {} unchanged, {} error(s)",
        s.books, s.without_structure, s.manuscripts, s.baselines, s.recorded, s.unchanged, s.errors
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 1 snapshot exactly as F5 wrote it.
    const V1: &str = r#"{"version":1,"book_heads":["aa"],"title":"Book","chapters":[
        {"id":"c1","title":"One","heads":["h1"],"content":"s1","words":3},
        {"id":"c2","title":"Two","heads":[],"content":"s2","words":0}]}"#;

    fn v2_of_the_same_flat_book() -> Snapshot {
        let mut s: Snapshot = serde_json::from_str(V1).unwrap();
        s.version = SNAPSHOT_VERSION;
        s.root = Some("book".into());
        for c in &mut s.chapters {
            c.role = Some("Chapter".into());
            c.heads = vec!["moved".into()];
        }
        s
    }

    #[test]
    fn a_version_1_snapshot_reads_as_a_flat_tree() {
        let v1: Snapshot = serde_json::from_str(V1).unwrap();
        assert!(v1.is_flat());
        assert_eq!(v1.included().len(), 2);
        assert_eq!(v1.chapters[0].body_doc().as_deref(), Some("chapter:c1"));
        // Moving to version 2 records no spurious change for a flat book.
        let v2 = v2_of_the_same_flat_book();
        assert!(v1.same_manuscript(&v2) && v2.same_manuscript(&v1));
        assert_eq!(describe(Some(&v1), &v2), "No changes to the manuscript");
        // And a flat version 2 snapshot writes nothing a version 1 reader lacks.
        let json = serde_json::to_value(&v2).unwrap();
        let entry = json["chapters"][0].as_object().unwrap();
        let keys: BTreeSet<&str> = entry.keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["id", "title", "heads", "content", "words", "role"]));
    }

    #[test]
    fn a_tree_snapshot_records_shape_changes() {
        let flat = v2_of_the_same_flat_book();
        let mut nested = flat.clone();
        nested.chapters[1].parent = Some("c1".into());
        assert!(!nested.is_flat());
        assert!(!flat.same_manuscript(&nested));
        assert_eq!(describe(Some(&flat), &nested), "Reorganised the manuscript");
        let mut parked = flat.clone();
        parked.chapters[0].excluded = true;
        parked.chapters[1].parent = Some("c1".into());
        assert_eq!(parked.included().len(), 0, "under an excluded node is excluded too");
        let mut container = flat.clone();
        container.chapters[1].container = true;
        assert_eq!(container.chapters[1].body_doc(), None);
        assert!(!flat.same_manuscript(&container));
        let mut root = flat.clone();
        root.chapters.insert(0, SnapChapter { id: "book".into(), ..flat.chapters[0].clone() });
        assert!(!root.is_flat(), "a body on the root is not a chapter list");
        // A role on one side only is not a change; two different roles are.
        let mut v1: Snapshot = serde_json::from_str(V1).unwrap();
        assert!(v1.same_manuscript(&flat));
        v1.chapters[0].role = Some("Scene".into());
        assert!(!v1.same_manuscript(&flat));
        // Version 2 against version 2: losing a role is a change, and "no role" is
        // recorded as such (a restore gives the node no role, not its old one).
        let mut roleless = flat.clone();
        roleless.chapters[0].role = None;
        roleless.chapters[0].no_role = true;
        assert!(roleless.chapters[0].role_recorded());
        assert!(!flat.same_manuscript(&roleless) && !roleless.same_manuscript(&flat));
        let v1: Snapshot = serde_json::from_str(V1).unwrap();
        assert!(!v1.chapters[0].role_recorded());
        assert!(v1.same_manuscript(&roleless), "version 1 records no role to differ by");
        // Text kept aside is never restorable state: not a difference in the
        // manuscript, not in the version's chapters, but recorded when it is new.
        let mut aside = flat.clone();
        aside.aside.push(SnapChapter { id: "n1".into(), title: "Cut".into(), ..SnapChapter::default() });
        assert!(flat.same_manuscript(&aside) && aside.same_manuscript(&flat));
        assert_eq!(aside.included().len(), 2);
        assert!(!aside.aside_kept_by(&flat) && aside.aside_kept_by(&aside) && flat.aside_kept_by(&aside));
        assert_eq!(describe(Some(&flat), &aside), "Kept “Cut” from outside the manuscript");
    }

    #[test]
    fn blobs_are_compressed_and_old_plain_blobs_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let book = uuid::Uuid::new_v4().to_string();
        let text = "{\"type\":\"doc\",\"content\":[{\"type\":\"paragraph\",\"content\":[{\"type\":\"text\",\"text\":\"The keeper climbed the stairs.\"}]}]}".repeat(40);

        let sha = put_blob(dir.path(), &book, text.as_bytes()).unwrap();
        assert_eq!(sha, sha_hex(text.as_bytes()), "named by the uncompressed hash");
        let on_disk = std::fs::read(history_dir(dir.path(), &book).unwrap().join(&sha)).unwrap();
        assert!(on_disk.starts_with(&GZIP_MAGIC));
        assert!(on_disk.len() < text.len() / 4, "{} vs {}", on_disk.len(), text.len());
        assert_eq!(read_content(dir.path(), &book, &sha).as_deref(), Some(text.as_str()));

        // A blob written before compression.
        let plain = "Rain hammered the glass.";
        let plain_sha = sha_hex(plain.as_bytes());
        std::fs::write(history_dir(dir.path(), &book).unwrap().join(&plain_sha), plain).unwrap();
        assert_eq!(read_content(dir.path(), &book, &plain_sha).as_deref(), Some(plain));
    }
}
