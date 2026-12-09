//! Version history from checkpoints of the canonical store (phase F, slice F5).
//!
//! Before F5 a book's history was its git log: every REST save was a commit, and the
//! mirror committed what devices synced. Git is going away (F6), so history comes from
//! **checkpoints** instead.
//!
//! # What a checkpoint is
//!
//! A row in rhypedb (`Checkpoint {uuid, book_id, at, label, kind, snapshot}`) — the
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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use plotweb_common::{ChapterDiff, CommitDiff};
use rinch_storage::{FsStore, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::rhype::{quote, Fields};
use crate::AppState;

/// How long a book must be quiet before its checkpoint is recorded.
pub const IDLE: Duration = Duration::from_secs(30);
/// How long a continuously edited book may go without one.
pub const MAX_WAIT: Duration = Duration::from_secs(300);
/// How often the background pass looks for due books.
const TICK: Duration = Duration::from_secs(10);

const SNAPSHOT_VERSION: u32 = 1;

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
    /// In reading order.
    pub chapters: Vec<SnapChapter>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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
}

impl Snapshot {
    fn chapter(&self, id: &str) -> Option<&SnapChapter> {
        self.chapters.iter().find(|c| c.id == id)
    }

    /// Whether the two record the same manuscript: title, chapter order, titles and
    /// content. Heads are deliberately not compared — a document can move without its
    /// text changing.
    fn same_manuscript(&self, other: &Snapshot) -> bool {
        self.title == other.title
            && self.chapters.len() == other.chapters.len()
            && self
                .chapters
                .iter()
                .zip(&other.chapters)
                .all(|(a, b)| a.id == b.id && a.title == b.title && a.content == b.content)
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

/// Store `bytes` under their hash (once) and return the hash.
fn put_blob(crdt_dir: &Path, book_id: &str, bytes: &[u8]) -> Result<String, String> {
    let store = blob_store(crdt_dir, book_id)?;
    let sha = sha_hex(bytes);
    let path = history_dir(crdt_dir, book_id).unwrap().join(&sha);
    if !path.is_file() {
        block_on(store.put(&sha, bytes)).map_err(|e| format!("write blob: {e}"))?;
    }
    Ok(sha)
}

fn get_blob(crdt_dir: &Path, book_id: &str, sha: &str) -> Result<Option<Vec<u8>>, String> {
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let store = blob_store(crdt_dir, book_id)?;
    block_on(store.get(sha)).map_err(|e| format!("read blob: {e}"))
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
    /// The engine's insertion id: breaks ties between checkpoints in one second.
    seq: u64,
}

/// A book's checkpoints, newest first.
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
            seq: r.id,
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then(b.seq.cmp(&a.seq)));
    out
}

/// The snapshot a checkpoint points at, or `None` when its blob is gone — the
/// checkpoint is then listed but unavailable.
pub fn load_snapshot(state: &AppState, book_id: &str, cp: &Checkpoint) -> Option<Snapshot> {
    match get_blob(&state.crdt_dir, book_id, &cp.snapshot) {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes)
            .inspect_err(|e| eprintln!("[history] {}: unreadable snapshot: {e}", cp.id))
            .ok(),
        Ok(None) => None,
        Err(e) => {
            eprintln!("[history] {}: {e}", cp.id);
            None
        }
    }
}

/// One chapter's content at a checkpoint, or `None` when its blob is gone.
pub fn chapter_content(state: &AppState, book_id: &str, chapter: &SnapChapter) -> Option<String> {
    get_blob(&state.crdt_dir, book_id, &chapter.content)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
}

/// When version history began for this book: the earlier of the server-wide history
/// epoch (the first boot running F5) and the book's first checkpoint. The git log
/// listed below the divider is everything up to this. `None` when neither exists.
pub fn history_start(state: &AppState, checkpoints: &[Checkpoint]) -> Option<String> {
    let first = checkpoints.last().map(|c| c.at.clone());
    match (epoch(&state.crdt_dir), first) {
        (Some(e), Some(f)) => Some(e.min(f)),
        (e, f) => e.or(f),
    }
}

fn epoch_path(crdt_dir: &Path) -> PathBuf {
    crdt_dir.join("_history").join("epoch")
}

fn epoch(crdt_dir: &Path) -> Option<String> {
    std::fs::read_to_string(epoch_path(crdt_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Record the history epoch if this store has none. Idempotent.
pub fn ensure_epoch(crdt_dir: &Path) -> Result<String, String> {
    if let Some(e) = epoch(crdt_dir) {
        return Ok(e);
    }
    let now = crate::sync::now_stamp();
    let store = FsStore::open(crdt_dir.join("_history")).map_err(|e| e.to_string())?;
    block_on(store.put("epoch", now.as_bytes())).map_err(|e| e.to_string())?;
    Ok(now)
}

/// Unix seconds of an app timestamp (`"%Y-%m-%d %H:%M:%S"`, UTC).
pub fn stamp_secs(stamp: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|t| t.and_utc().timestamp())
}

/// Delete every checkpoint of a book and its history directory (book deletion).
pub async fn delete_book_history(state: &AppState, book_id: &str) {
    let _ = state
        .rhype
        .exec(format!("Checkpoint.filter(.book_id == {}).delete()", quote(book_id)))
        .await;
    if let Some(dir) = history_dir(&state.crdt_dir, book_id)
        && dir.is_dir()
        && let Err(e) = std::fs::remove_dir_all(&dir)
    {
        eprintln!("[history] book:{book_id}: could not remove {}: {e}", dir.display());
    }
}

// ── Recording ───────────────────────────────────────────────────────────────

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
}

/// The lock serializing history writes for one book (a pseudo document id in the
/// shared lock map), so the background pass and a restore never interleave.
fn history_lock(state: &AppState, book_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    state.doc_locks.for_doc(&format!("_history:{book_id}"))
}

/// Record a checkpoint of `book_id` now, if its manuscript changed since the last one.
/// Returns the new checkpoint's id, `None` when there was nothing to record (no
/// change, not cut over, no canonical copy).
pub async fn record(state: &AppState, book_id: &str, trigger: Trigger) -> Result<Option<String>, String> {
    let lock = history_lock(state, book_id);
    let _guard = lock.lock().await;
    record_locked(state, book_id, trigger).await
}

async fn record_locked(
    state: &AppState,
    book_id: &str,
    trigger: Trigger,
) -> Result<Option<String>, String> {
    if !state.cutover.is_cut_over(book_id) {
        return Ok(None);
    }
    let latest = list(state, book_id).await.into_iter().next();
    let prev = latest.as_ref().and_then(|cp| load_snapshot(state, book_id, cp));

    let Some(current) = capture(state, book_id, prev.as_ref()).await? else {
        return Ok(None);
    };
    if prev.as_ref().is_some_and(|p| p.same_manuscript(&current)) {
        return Ok(None);
    }
    // A first checkpoint of an empty book records nothing worth listing.
    if latest.is_none() && current.chapters.is_empty() {
        return Ok(None);
    }

    let (label, kind) = match &trigger {
        Trigger::Boot if latest.is_none() => (BASELINE_LABEL.to_string(), "baseline"),
        Trigger::Restored(what) => (format!("Restored to: {what}"), "restore"),
        _ => (describe(prev.as_ref(), &current), "edit"),
    };

    let encoded = serde_json::to_vec(&current).map_err(|e| format!("encode snapshot: {e}"))?;
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let snapshot = tokio::task::spawn_blocking(move || put_blob(&crdt_dir, &book, &encoded))
        .await
        .map_err(|e| format!("worker: {e}"))??;

    let uuid = uuid::Uuid::new_v4().to_string();
    let fields = Fields::new()
        .str("uuid", &uuid)
        .str("book_id", book_id)
        .str("at", &crate::sync::now_stamp())
        .str("label", &label)
        .str("kind", kind)
        .str("snapshot", &snapshot);
    state
        .rhype
        .create(format!("Checkpoint.create({})", fields.render()))
        .await
        .map_err(|e| format!("insert checkpoint: {e}"))?;
    Ok(Some(format!("cp-{uuid}")))
}

/// The manuscript as it is now. A chapter whose body document has not moved since
/// `prev` reuses `prev`'s content hash without being opened.
async fn capture(
    state: &AppState,
    book_id: &str,
    prev: Option<&Snapshot>,
) -> Result<Option<Snapshot>, String> {
    let book_doc = format!("book:{book_id}");
    let structure = {
        let lock = state.doc_locks.for_doc(&book_doc);
        let _guard = lock.lock().await;
        let crdt_dir = state.crdt_dir.clone();
        let doc = book_doc.clone();
        tokio::task::spawn_blocking(move || {
            match crate::sync::snapshot_with_heads(&crdt_dir, &doc) {
                Ok(Some((bytes, heads))) => plotweb_crdt::materialize_book_structure(&bytes)
                    .map(|s| Some((s, heads)))
                    .map_err(|e| format!("{doc}: unreadable: {e}")),
                Ok(None) => Ok(None),
                Err(e) => Err(format!("{doc}: {e}")),
            }
        })
        .await
        .map_err(|e| format!("worker: {e}"))??
    };
    let Some((structure, book_heads)) = structure else {
        return Ok(None);
    };

    let mut chapters = Vec::with_capacity(structure.chapters.len());
    for (id, title) in &structure.chapters {
        let doc_id = format!("chapter:{id}");
        let heads = crate::sync::doc_heads(&state.crdt_dir, &doc_id)
            .map_err(|e| format!("{doc_id}: {e}"))?
            .unwrap_or_default();
        if !heads.is_empty()
            && let Some(was) = prev.and_then(|p| p.chapter(id))
            && was.heads == heads
        {
            chapters.push(SnapChapter {
                title: title.clone(),
                ..was.clone()
            });
            continue;
        }
        chapters.push(capture_chapter(state, book_id, id, title).await?);
    }

    Ok(Some(Snapshot {
        version: SNAPSHOT_VERSION,
        book_heads,
        title: structure.title,
        chapters,
    }))
}

/// Read one chapter's content (canonical, or git when the canonical copy is missing
/// or unreadable — what the author is being served) and store it.
async fn capture_chapter(
    state: &AppState,
    book_id: &str,
    id: &str,
    title: &str,
) -> Result<SnapChapter, String> {
    let doc_id = format!("chapter:{id}");
    let canonical = {
        let lock = state.doc_locks.for_doc(&doc_id);
        let _guard = lock.lock().await;
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        tokio::task::spawn_blocking(move || match crate::sync::snapshot_with_heads(&crdt_dir, &doc) {
            Ok(Some((bytes, heads))) => plotweb_crdt::materialize_body(&bytes)
                .ok()
                .map(|content| (content, heads)),
            _ => None,
        })
        .await
        .map_err(|e| format!("worker: {e}"))?
    };
    let (content, heads) = match canonical {
        Some(found) => found,
        None => {
            let git = state
                .books
                .get_chapter(book_id, id)
                .await
                .map(|c| c.content)
                .unwrap_or_default();
            (git, Vec::new())
        }
    };
    let words = plotweb_git::chapter::count_words(&content);
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let sha = tokio::task::spawn_blocking(move || put_blob(&crdt_dir, &book, content.as_bytes()))
        .await
        .map_err(|e| format!("worker: {e}"))??;
    Ok(SnapChapter {
        id: id.to_string(),
        title: title.to_string(),
        heads,
        content: sha,
        words,
    })
}

// ── Describing and diffing ──────────────────────────────────────────────────

/// A one-line label for what changed from `prev` to `next`.
pub fn describe(prev: Option<&Snapshot>, next: &Snapshot) -> String {
    let mut phrases: Vec<String> = Vec::new();
    let empty = Snapshot {
        version: SNAPSHOT_VERSION,
        book_heads: Vec::new(),
        title: next.title.clone(),
        chapters: Vec::new(),
    };
    let prev = prev.unwrap_or(&empty);

    if prev.title != next.title {
        phrases.push(format!("Renamed the book to “{}”", next.title));
    }
    let mut edited = Vec::new();
    for ch in &next.chapters {
        match prev.chapter(&ch.id) {
            None => phrases.push(format!("Added “{}”", ch.title)),
            Some(was) => {
                if was.title != ch.title {
                    phrases.push(format!("Renamed “{}” to “{}”", was.title, ch.title));
                }
                if was.content != ch.content {
                    edited.push(ch.title.clone());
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
    if kept_prev != kept_next {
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
pub fn diff(state: &AppState, book_id: &str, older: Option<&Snapshot>, newer: &Snapshot) -> CommitDiff {
    let lines_of = |ch: &SnapChapter| {
        crate::line_diff::prose_lines(&chapter_content(state, book_id, ch).unwrap_or_default())
    };
    let mut changed = Vec::new();
    for ch in &newer.chapters {
        match older.and_then(|o| o.chapter(&ch.id)) {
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

/// One chapter of the manuscript a restore brings back.
#[derive(Debug, Clone)]
pub struct RestoreChapter {
    pub id: String,
    pub title: String,
    pub content: String,
}

/// Bring `chapters` back as the book's manuscript, written forward (see the module
/// docs). `label` names the version, for the checkpoint recorded afterwards.
pub async fn restore(
    state: &AppState,
    book_id: &str,
    chapters: Vec<RestoreChapter>,
    label: &str,
) -> Result<(), String> {
    let lock = history_lock(state, book_id);
    let _guard = lock.lock().await;

    // Keep the version being replaced, including edits the debounce has not yet
    // recorded: once restored over, yrs keeps no copy of that text.
    record_locked(state, book_id, Trigger::BeforeRestore).await?;

    let want: Vec<(String, String)> = chapters
        .iter()
        .map(|c| (c.id.clone(), c.title.clone()))
        .collect();
    let written = crate::routes::edit_cutover_structure(state, book_id, move |s| {
        let removed: Vec<String> = s
            .chapters
            .iter()
            .map(|(id, _)| id.clone())
            .filter(|id| !want.iter().any(|(w, _)| w == id))
            .collect();
        s.chapters = want;
        Ok(removed)
    })
    .await;
    match written {
        crate::routes::CanonicalWrite::Applied => {}
        crate::routes::CanonicalWrite::Refused(e) => return Err(format!("restore refused: {e}")),
        crate::routes::CanonicalWrite::Legacy => {
            return Err("the book has no canonical copy to restore into".into());
        }
    }

    let mut failed = Vec::new();
    for ch in &chapters {
        let doc_id = format!("chapter:{}", ch.id);
        let ok = crate::routes::apply_cutover_body(
            state,
            book_id,
            &doc_id,
            "chapter",
            &ch.content,
            plotweb_crdt::BodyKind::Chapter,
        )
        .await;
        if ok {
            // Git hears about it from the mirror, like any canonical change.
            state.mirror.mark(
                book_id,
                &doc_id,
                crate::mirror::Target::Body(plotweb_crdt::BodyKind::Chapter),
            );
        } else {
            failed.push(ch.title.clone());
        }
    }

    record_locked(state, book_id, Trigger::Restored(label.to_string())).await?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("could not restore: {}", failed.join(", ")))
    }
}

// ── Background passes ───────────────────────────────────────────────────────

/// Record a checkpoint for every due book. Returns how many were recorded. `idle` /
/// `max_wait` are parameters so a test can demand everything at once.
pub async fn flush(state: &AppState, idle: Duration, max_wait: Duration) -> usize {
    let mut recorded = 0;
    for book_id in state.checkpoints.take_due(idle, max_wait) {
        match record(state, &book_id, Trigger::Quiet).await {
            Ok(Some(id)) => {
                recorded += 1;
                println!("[history] book:{book_id}: checkpoint {id}");
            }
            Ok(None) => {}
            Err(e) => eprintln!("[history] book:{book_id}: checkpoint failed: {e}"),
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

/// Counts from one boot pass.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BootSummary {
    pub books: usize,
    pub baselines: usize,
    pub recorded: usize,
    pub unchanged: usize,
    pub errors: usize,
}

/// Set the history epoch, then checkpoint every cut-over book whose manuscript moved
/// since its last checkpoint (a baseline for one with none). Idempotent.
pub async fn boot_pass(state: &AppState) -> BootSummary {
    let mut s = BootSummary::default();
    if let Err(e) = ensure_epoch(&state.crdt_dir) {
        eprintln!("[history] could not record the history epoch: {e}");
    }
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
        let had_any = !list(state, &book_id).await.is_empty();
        match record(state, &book_id, Trigger::Boot).await {
            Ok(Some(_)) if had_any => s.recorded += 1,
            Ok(Some(_)) => s.baselines += 1,
            Ok(None) => s.unchanged += 1,
            Err(e) => {
                s.errors += 1;
                eprintln!("[history] book:{book_id}: boot checkpoint failed: {e}");
            }
        }
    }
    s
}

/// The boot hook: run [`boot_pass`] in the background and log it.
pub async fn run_boot(state: AppState) {
    let s = boot_pass(&state).await;
    println!(
        "[history] {} cut-over book(s): {} baseline(s), {} catch-up checkpoint(s), {} unchanged, {} error(s)",
        s.books, s.baselines, s.recorded, s.unchanged, s.errors
    );
}
