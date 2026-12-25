//! Local-first persistence for chapter bodies (Phase 2, Slice 1, deliverable 1).
//!
//! A chapter body is a `rinch-editor-collab` Automerge document. This module makes
//! that document **durable on the client**, independent of the server, via
//! [`rinch_storage`] (native filesystem / web IndexedDB). The editor edits the CRDT
//! directly (through the [`EditorHandle`] collaboration seam); every local edit's
//! change delta lands in local storage immediately, and a reopened chapter
//! reconstructs byte-identically from what was persisted.
//!
//! The existing REST autosave in `book.rs` is left fully intact — this layer is
//! **additive** (dual-write during the offline-first transition).
//!
//! # Persistence recipe: generation + manifest pointer-flip
//!
//! Per document (`chapter:{id}`), keyed under the `{doc_id}/` prefix:
//!
//! - `{doc_id}/manifest` — the id of the **live generation** (e.g. `"g3"`).
//! - `{doc_id}/{generation}/snapshot` — a full Automerge snapshot (the base for `generation`).
//! - `{doc_id}/{generation}/delta/{seq:010}` — the append-only log of incremental change
//!   deltas since that base, in order.
//!
//! This is the multi-key recipe [`rinch_storage`] documents (and pins in its
//! `manifest_pointer_flip_gives_multi_key_atomicity` test): stage the new blobs
//! under a **fresh** generation, then the single atomic `put` of `manifest`
//! publishes the whole set. A crash before that flip leaves the previous
//! generation intact; a crash after it leaves the new one complete. Opening a
//! chapter reconstructs the live generation (snapshot + replayed deltas) and then
//! **compacts** it into a brand-new generation (one fresh snapshot, empty log),
//! which both bounds log growth to a single editing session and sidesteps any
//! delta-sequence reuse (the new session's deltas live under a new prefix; the old
//! generation is swept only after the flip).
//!
//! # Async / main-thread model
//!
//! [`rinch_storage`] ops are `!Send`, `'static` futures. Everything here stays on
//! the main thread: [`EditorHandle`] and rinch `Signal`s are `!Send`, and the
//! collab session must be driven where it lives. We schedule with [`spawn`] —
//! `wasm_bindgen_futures::spawn_local` on web; a single-poll drive on native (the
//! native `FsStore` futures do their blocking work on first poll and resolve
//! immediately, per rinch-storage's native backend docs), so no runtime and
//! nothing `Send` is ever required.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use rinch_storage::{StorageResult, Store};

#[cfg(target_arch = "wasm32")]
use rinch_storage::IdbStore;
#[cfg(not(target_arch = "wasm32"))]
use rinch_storage::FsStore;
use rinch_core::Signal;

use crate::rinch_backend::EditorHandle;
use crate::unstored::{Onto, Typed};

/// IndexedDB database / object-store names for the web backend.
#[cfg(target_arch = "wasm32")]
const IDB_DB_NAME: &str = "plotweb";
#[cfg(target_arch = "wasm32")]
const IDB_STORE_NAME: &str = "docs";

// ── Backend singleton ────────────────────────────────────────────────────────

thread_local! {
    /// The process-wide storage backend, opened lazily once. `Rc<dyn Store>` so
    /// both platforms' concrete stores share one type behind the object-safe
    /// [`Store`] trait, and clones are cheap (the backend handle is itself an
    /// `Arc`/`Rc`).
    static BACKEND: RefCell<Option<Rc<dyn Store>>> = const { RefCell::new(None) };
}

/// The shared storage backend, opening (and caching) it on first use.
///
/// Single-threaded: two concurrent first-callers could both open, but opening is
/// idempotent (same directory / same IndexedDB database), so the cost is at worst
/// a redundant open, never divergent state.
pub async fn backend() -> StorageResult<Rc<dyn Store>> {
    if let Some(b) = BACKEND.with(|c| c.borrow().clone()) {
        return Ok(b);
    }
    let store = open_backend().await?;
    BACKEND.with(|c| *c.borrow_mut() = Some(store.clone()));
    Ok(store)
}

#[cfg(target_arch = "wasm32")]
async fn open_backend() -> StorageResult<Rc<dyn Store>> {
    let store = IdbStore::open(IDB_DB_NAME, IDB_STORE_NAME).await?;
    Ok(Rc::new(AccountGate { inner: Rc::new(store) }))
}

/// The browser's store, which every tab and every account of the browser shares, writable
/// by a tab only while the account it holds work for is still the browser's
/// ([`crate::account::writes_allowed`]): once another tab signs out, or in as someone else,
/// every write this tab tries is refused (and the tab lets go), so nothing is stored for
/// the previous account after that moment. Reads go through.
pub(crate) struct AccountGate {
    pub(crate) inner: Rc<dyn Store>,
}

impl AccountGate {
    fn refused<T: 'static>() -> rinch_storage::StorageFuture<T> {
        Box::pin(async {
            Err(rinch_storage::StorageError::Backend(
                "another tab signed out or in as someone else; nothing is stored for this tab's account"
                    .to_string(),
            ))
        })
    }
}

impl Store for AccountGate {
    fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
        self.inner.get(key)
    }
    fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
        if !crate::account::writes_allowed() {
            return Self::refused();
        }
        self.inner.put(key, value)
    }
    fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
        if !crate::account::writes_allowed() {
            return Self::refused();
        }
        self.inner.delete(key)
    }
    fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
        self.inner.list(prefix)
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn open_backend() -> StorageResult<Rc<dyn Store>> {
    let store = FsStore::open(native_data_dir())?;
    Ok(Rc::new(store))
}

/// The native per-user directory holding local documents.
///
/// Overridable by `PLOTWEB_LOCAL_DATA` (used by the durability repro). Otherwise
/// `docs/` under [`crate::platform::native_data_dir`] (`$XDG_DATA_HOME/plotweb`,
/// `%LOCALAPPDATA%\PlotWeb`, `$HOME/.local/share/plotweb`), then a temp-dir fallback.
#[cfg(not(target_arch = "wasm32"))]
fn native_data_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    if let Ok(p) = std::env::var("PLOTWEB_LOCAL_DATA") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    // Same root as fonts and assets (`platform::native_data_dir`, which also knows
    // Windows' `%LOCALAPPDATA%`); the temp dir is a last resort only.
    crate::platform::native_data_dir()
        .map(|d| d.join("docs"))
        .unwrap_or_else(|| std::env::temp_dir().join("plotweb").join("docs"))
}

// ── Cross-platform main-thread task scheduling ───────────────────────────────

/// Schedule a `!Send`, `'static` future on the main thread.
#[cfg(target_arch = "wasm32")]
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(fut);
}

/// Native: the `FsStore` futures do their (blocking) work on first poll and
/// resolve immediately, so a composed chain of them reaches `Ready` in one poll of
/// the outer future — no runtime needed, and nothing leaves the main thread. If a
/// future somehow pended (it won't for `FsStore`), the op is dropped rather than
/// spun on; that is non-fatal here because the REST autosave still persists.
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone_raw(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone_raw, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = Box::pin(fut);
    if let Poll::Pending = fut.as_mut().poll(&mut cx) {
        // Unreachable for FsStore (single-poll completion); guarded so a stray
        // pend drops the op instead of hanging the UI thread.
    }
}

/// Use `store` as this thread's backend: what a test that drives the store through the
/// rest of the client needs, and the only way one may ([`open_backend`] would open this
/// machine's real data directory).
#[cfg(test)]
pub(crate) fn use_test_backend(store: Rc<dyn Store>) {
    BACKEND.with(|c| *c.borrow_mut() = Some(store));
}

/// Whether [`use_test_backend`] gave this thread a store.
#[cfg(test)]
pub(crate) fn has_test_backend() -> bool {
    BACKEND.with(|c| c.borrow().is_some())
}

// ── Per-document store ───────────────────────────────────────────────────────

/// A base snapshot plus the ordered deltas recorded since it — everything needed
/// to reconstruct a document's live generation.
pub struct PersistedDoc {
    pub snapshot: Vec<u8>,
    pub deltas: Vec<Vec<u8>>,
}

/// What [`DocStore::load_whole`] found.
pub(crate) enum Stored {
    /// Nothing was ever stored.
    Absent,
    Whole(PersistedDoc),
    /// Something is stored, but no read of it was whole: another tab kept replacing the
    /// generation underneath, or its manifest names a snapshot that is gone.
    Torn,
}

thread_local! {
    /// Content writes this tab has begun and not finished, by document ([`Storing`]).
    static STORING: RefCell<std::collections::HashMap<String, u32>> =
        RefCell::new(std::collections::HashMap::new());
}

/// A content write in progress. Counted by a guard, so one that fails ends it too.
struct Storing(String);

impl Storing {
    fn begin(doc_id: &str) -> Self {
        STORING.with(|s| *s.borrow_mut().entry(doc_id.to_string()).or_insert(0) += 1);
        Storing(doc_id.to_string())
    }
}

impl Drop for Storing {
    fn drop(&mut self) {
        STORING.with(|s| {
            let mut map = s.borrow_mut();
            if let Some(n) = map.get_mut(&self.0) {
                *n -= 1;
                if *n == 0 {
                    map.remove(&self.0);
                }
            }
        });
    }
}

/// Whether this tab is still writing `doc_id`'s content: its newest edits may not be in
/// the store yet, so what is read now is not everything it has.
pub(crate) fn is_storing(doc_id: &str) -> bool {
    STORING.with(|s| s.borrow().contains_key(doc_id))
}

/// Local-first persistence for one document id (`chapter:{id}`).
#[derive(Clone)]
pub struct DocStore {
    backend: Rc<dyn Store>,
    doc_id: String,
}

impl DocStore {
    /// The document this store is for (`chapter:…` / `note:…` / `book:…`).
    pub fn doc_id(&self) -> &str {
        &self.doc_id
    }

    /// Open a per-document store over the shared backend.
    pub async fn open(doc_id: &str) -> StorageResult<Self> {
        Ok(Self {
            backend: backend().await?,
            doc_id: doc_id.to_string(),
        })
    }

    /// Construct over an explicit backend — the injection seam the native
    /// durability test uses to point at a tempdir `FsStore`.
    pub fn with_backend(backend: Rc<dyn Store>, doc_id: impl Into<String>) -> Self {
        Self {
            backend,
            doc_id: doc_id.into(),
        }
    }

    pub(crate) fn backend(&self) -> &Rc<dyn Store> {
        &self.backend
    }

    fn manifest_key(&self) -> String {
        format!("{}/manifest", self.doc_id)
    }
    fn doc_prefix(&self) -> String {
        format!("{}/", self.doc_id)
    }
    fn gen_prefix(&self, generation: &str) -> String {
        format!("{}/{}/", self.doc_id, generation)
    }
    fn snap_key(&self, generation: &str) -> String {
        format!("{}/{}/snapshot", self.doc_id, generation)
    }
    fn delta_prefix(&self, generation: &str) -> String {
        format!("{}/{}/delta/", self.doc_id, generation)
    }
    /// A delta's key: its sequence number in this tab's log, then the tab. Two tabs append
    /// to one generation (whichever is live), each numbering its own deltas from its own
    /// start, so a key names the tab too: one tab's delta never takes another's key. Read
    /// back in key order, which keeps each tab's own order; the documents themselves do not
    /// need more (a delta waiting on another's change is held until it arrives).
    fn delta_key(&self, generation: &str, seq: u64) -> String {
        format!("{}/{}/delta/{:010}-{}", self.doc_id, generation, seq, tab_tag())
    }
    fn line_key(&self) -> String {
        format!("{}/line", self.doc_id)
    }

    pub(crate) async fn read_manifest(&self) -> StorageResult<Option<String>> {
        match self.backend.get(&self.manifest_key()).await? {
            Some(bytes) => Ok(String::from_utf8(bytes).ok()),
            None => Ok(None),
        }
    }

    /// Load the live generation's base snapshot + ordered delta log.
    ///
    /// `Ok(None)` means nothing durable exists yet (fresh chapter, or a
    /// manifest that points at a snapshot no longer present — treated as absent so
    /// the caller re-seeds and republishes cleanly).
    pub async fn load(&self) -> StorageResult<Option<PersistedDoc>> {
        match self.read_manifest().await? {
            Some(generation) => self.load_generation(&generation).await,
            None => Ok(None),
        }
    }

    /// [`load`](Self::load) for a reader that is not the document's owner and will act on
    /// its absence: the keys are read one by one, so another tab publishing meanwhile can
    /// sweep the snapshot or the deltas from under the read. The manifest flips before
    /// anything is swept, so a read is whole exactly when it still names the generation
    /// read; otherwise read the new one.
    pub(crate) async fn load_whole(&self) -> StorageResult<Stored> {
        for _ in 0..4 {
            let Some(manifest) = self.backend.get(&self.manifest_key()).await? else {
                return Ok(Stored::Absent);
            };
            // One that names nothing is damage, not absence.
            let Ok(generation) = String::from_utf8(manifest) else {
                return Ok(Stored::Torn);
            };
            let found = self.load_generation(&generation).await?;
            if self.read_manifest().await?.as_ref() == Some(&generation) {
                return Ok(found.map_or(Stored::Torn, Stored::Whole));
            }
        }
        Ok(Stored::Torn)
    }

    /// Whatever is left of a document that does not read whole ([`Stored::Torn`]), nothing
    /// judged: the live generation's snapshot, else the newest there is (empty if none), then
    /// every other snapshot and delta of any generation, oldest first. `None`: not a byte.
    async fn load_remains(&self) -> StorageResult<Option<PersistedDoc>> {
        let live = self.read_manifest().await?;
        let mut keys = self.generation_keys().await?;
        keys.sort();
        let newest = |live: Option<&str>| {
            let of = |generation: u64| live.is_none_or(|live| live == format!("g{generation}"));
            keys.iter().rfind(|(generation, key)| of(*generation) && key.ends_with("/snapshot")).map(|(_, key)| key.clone())
        };
        let base = live.as_deref().and_then(|live| newest(Some(live))).or_else(|| newest(None));
        let mut found = PersistedDoc { snapshot: Vec::new(), deltas: Vec::new() };
        let mut any = false;
        for (_, key) in &keys {
            let Some(bytes) = self.backend.get(key).await? else { continue };
            any = true;
            if Some(key) == base.as_ref() {
                found.snapshot = bytes;
            } else {
                found.deltas.push(bytes);
            }
        }
        Ok(any.then_some(found))
    }

    /// Every key of every generation stored, with the generation's number.
    async fn generation_keys(&self) -> StorageResult<Vec<(u64, String)>> {
        let doc_prefix = self.doc_prefix();
        let keys = self.backend.list(&doc_prefix).await?;
        Ok(keys
            .into_iter()
            .filter_map(|key| {
                let (generation, _) = key.strip_prefix(&doc_prefix)?.split_once('/')?;
                Some((generation_number(generation)?, key))
            })
            .collect())
    }

    async fn load_generation(&self, generation: &str) -> StorageResult<Option<PersistedDoc>> {
        let Some(snapshot) = self.backend.get(&self.snap_key(generation)).await? else {
            return Ok(None);
        };
        let mut keys = self.backend.list(&self.delta_prefix(generation)).await?;
        keys.sort(); // zero-padded seq → lexicographic order == append order
        let mut deltas = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(bytes) = self.backend.get(&key).await? {
                deltas.push(bytes);
            }
        }
        Ok(Some(PersistedDoc { snapshot, deltas }))
    }

    /// Publish `snapshot` as a brand-new generation and make it live with the single
    /// atomic `manifest` flip, then sweep every key that isn't part of it. Returns
    /// the new generation id — the caller keys subsequent [`append_delta`] calls to
    /// it.
    ///
    /// [`append_delta`]: DocStore::append_delta
    pub async fn publish_snapshot(&self, snapshot: &[u8]) -> StorageResult<String> {
        let _storing = Storing::begin(&self.doc_id);
        let generation = match self.backend.get(&self.manifest_key()).await? {
            None => next_gen(None),
            Some(manifest) => match std::str::from_utf8(&manifest).ok().filter(|g| generation_number(g).is_some()) {
                Some(prev) => next_gen(Some(prev)),
                // It names no generation: past every one there is, or the new snapshot would
                // have an old one's deltas.
                None => {
                    let newest = self.generation_keys().await?.into_iter().map(|(generation, _)| generation).max();
                    next_gen(newest.map(|n| format!("g{n}")).as_deref())
                }
            },
        };
        // Stage the snapshot under the fresh generation (nothing references it yet).
        self.backend.put(&self.snap_key(&generation), snapshot).await?;
        // Atomic commit point: this single put publishes the whole generation.
        self.backend
            .put(&self.manifest_key(), generation.as_bytes())
            .await?;
        // Before the sweep: from here a reader finds the new content.
        crate::sync::content_stored(&self.doc_id);
        // Sweep the now-unreferenced predecessor (and any crash-left garbage).
        self.sweep_except(&generation).await?;
        Ok(generation)
    }

    /// Append one incremental change `delta` to `generation`'s log at `seq`.
    pub async fn append_delta(&self, generation: &str, seq: u64, delta: &[u8]) -> StorageResult<()> {
        let _storing = Storing::begin(&self.doc_id);
        self.backend.put(&self.delta_key(generation, seq), delta).await?;
        crate::sync::content_stored(&self.doc_id);
        Ok(())
    }

    // ── Writes that keep what other tabs stored ──────────────────────────────
    //
    // The primitives above write one generation over another and sweep the old one, and
    // know nothing of other tabs. Everything a tab writes while it holds a document goes
    // through the methods below instead: each runs under the document's lock
    // ([`crate::doc_lock`]) and reads what is stored before it writes, so what another tab
    // stored is merged in or kept, never swept. They take the lock themselves: never call
    // one from inside another (`_unlocked` variants are for steps that already hold it).

    /// What is stored, read under the lock: whole, never torn by another tab's publish.
    pub(crate) async fn load_locked(&self) -> StorageResult<Stored> {
        crate::doc_lock::locked(&self.doc_id, self.load_whole()).await
    }

    /// Publish a structure document: under the lock, `decide` is shown what is stored and
    /// answers what to publish (`bytes`, normally this tab's copy with the stored one
    /// merged in) and what to keep aside first (`keep`: copies that cannot be merged,
    /// kept as rescued copies rather than swept).
    ///
    /// `unchanged`: the generation this writer last published. While the manifest still
    /// names it, nothing else has written the document since (generations only count up,
    /// under this lock), so nothing is read and `decide` is shown `None`.
    pub(crate) async fn publish_with(
        &self,
        unchanged: Option<&str>,
        decide: impl FnOnce(Option<Stored>) -> Publish,
    ) -> StorageResult<Published> {
        crate::doc_lock::locked(&self.doc_id, async {
            let current = self.read_manifest().await?;
            let stored = match (unchanged, current.as_deref()) {
                (Some(ours), Some(now)) if ours == now => None,
                _ => Some(self.load_whole().await?),
            };
            let publish = decide(stored);
            let mut kept = 0;
            for keep in &publish.keep {
                // Kept already by a try whose publish then failed: not once a try.
                if rescue_holds(&self.backend, &self.doc_id, keep).await?
                    || preserve_local_bytes_in(&self.backend, &self.doc_id, keep).await?
                {
                    kept += 1;
                }
            }
            // It fails before anything is replaced ([`keep_unopened`]).
            if publish.keep_stored && keep_unopened(self, &[]).await? {
                kept += 1;
            }
            let generation = match publish.bytes {
                Some(bytes) => Some(self.publish_snapshot(&bytes).await?),
                None => None,
            };
            Ok(Published { generation, kept })
        })
        .await
    }

    /// The document's line ([`Compacted`]), as stored.
    pub(crate) async fn read_line(&self) -> StorageResult<Option<String>> {
        Ok(self
            .backend
            .get(&self.line_key())
            .await?
            .and_then(|b| String::from_utf8(b).ok()))
    }

    /// Compact a body this tab holds open: merge what is stored into it (`receive`, each
    /// stored blob in order: what other tabs appended since it last read the store), then
    /// publish its snapshot (`snapshot`) as the new generation. The caller holds the lock.
    ///
    /// Not if another tab has since put a different document in its place (its line moved:
    /// the server's copy after a §D8 conflict, see [`Self::replace_unlocked`]): two body
    /// documents of different lines merge by concatenation, so nothing is merged or written
    /// and the caller adopts the stored one.
    ///
    /// A stored piece that does not read (it is not in this tab's copy then, and the new
    /// generation sweeps it) is kept first, with all it was stored with ([`keep_unopened`]);
    /// if that fails nothing is written.
    pub(crate) async fn compact_unlocked(
        &self,
        ours: Option<&str>,
        mut receive: impl FnMut(&[u8]),
        snapshot: impl FnOnce() -> Option<Vec<u8>>,
    ) -> StorageResult<Compacted> {
        let _storing = Storing::begin(&self.doc_id);
        let stored_line = self.read_line().await?;
        if line_moved(stored_line.as_deref(), ours) {
            return Ok(Compacted::LineMoved);
        }
        let mut unread = false;
        match self.load_whole().await? {
            Stored::Whole(doc) => {
                for blob in std::iter::once(&doc.snapshot).chain(doc.deltas.iter()) {
                    receive(blob);
                }
                // (A lone snapshot is what an editor opened, or this tab wrote.)
                unread = !doc.deltas.is_empty() && crate::sync::body_whole(&doc).is_none();
            }
            Stored::Absent => {}
            Stored::Torn => unread = true,
        }
        if unread {
            log::warn!("local-first: {}: the stored copy did not all read", self.doc_id);
            if keep_unopened(self, &[]).await? {
                announce_rescues().await;
            }
        }
        // Taken last: what is typed while a copy is kept is in it.
        let Some(snapshot) = snapshot() else {
            return Ok(Compacted::Nothing);
        };
        let line = match stored_line {
            Some(line) => line,
            None => {
                let line = ours.map(str::to_string).unwrap_or_else(new_line);
                self.backend.put(&self.line_key(), line.as_bytes()).await?;
                line
            }
        };
        let generation = self.publish_snapshot(&snapshot).await?;
        Ok(Compacted::Published { generation, line })
    }

    /// [`Self::compact_unlocked`], taking the lock.
    pub(crate) async fn compact(
        &self,
        ours: Option<&str>,
        receive: impl FnMut(&[u8]),
        snapshot: impl FnOnce() -> Option<Vec<u8>>,
    ) -> StorageResult<Compacted> {
        crate::doc_lock::locked(&self.doc_id, self.compact_unlocked(ours, receive, snapshot)).await
    }

    /// Put `bytes` in place of whatever is stored, as a new line: a document that is not a
    /// continuation of the stored one (a fresh seed, the server's copy after a §D8
    /// conflict). Every tab still holding the old one finds its line moved at its next
    /// write and adopts this one rather than merging into it. The caller holds the lock
    /// (and has kept what was stored, if it must be kept). Returns the generation and line.
    pub(crate) async fn replace_unlocked(&self, bytes: &[u8]) -> StorageResult<(String, String)> {
        let line = new_line();
        // Before the content: a line that moved with old content under it only makes a
        // tab adopt what it already had, while new content under the old line would be
        // merged into the old document.
        self.backend.put(&self.line_key(), line.as_bytes()).await?;
        let generation = self.publish_snapshot(bytes).await?;
        Ok((generation, line))
    }

    /// Append a body tab's delta to the live generation, under the lock: whichever
    /// generation is live now (another tab may have compacted since this one did:
    /// appending to the old one would put it where no read looks and the next sweep
    /// deletes), else `fallback`. Not if the line moved ([`Self::compact_unlocked`]).
    pub(crate) async fn append_live(
        &self,
        ours: Option<&str>,
        fallback: &str,
        seq: u64,
        delta: &[u8],
    ) -> StorageResult<Appended> {
        crate::doc_lock::locked(&self.doc_id, self.append_unlocked(ours, fallback, seq, delta)).await
    }

    /// [`Self::append_live`] for a step that holds the lock already.
    async fn append_unlocked(
        &self,
        ours: Option<&str>,
        fallback: &str,
        seq: u64,
        delta: &[u8],
    ) -> StorageResult<Appended> {
        let _storing = Storing::begin(&self.doc_id);
        if line_moved(self.read_line().await?.as_deref(), ours) {
            return Ok(Appended::LineMoved);
        }
        let generation = self.read_manifest().await?.unwrap_or_else(|| fallback.to_string());
        self.backend.put(&self.delta_key(&generation, seq), delta).await?;
        crate::sync::content_stored(&self.doc_id);
        Ok(Appended::Stored)
    }

    /// Append `deltas`, typed on a page that has gone ([`crate::unstored`]), to the live
    /// generation, in order. The caller holds the lock and has checked that they continue
    /// what is stored. Keyed as nobody's in this tab: if it holds the document open, its
    /// editor has not seen them ([`Self::only_ours`]).
    pub(crate) async fn append_kept(&self, deltas: &[Vec<u8>]) -> StorageResult<()> {
        let _storing = Storing::begin(&self.doc_id);
        let Some(generation) = self.read_manifest().await? else { return Ok(()) };
        let whose = new_line();
        for delta in deltas {
            let key = format!("{}{:010}-{}", self.delta_prefix(&generation), next_delta_seq(), &whose[..12]);
            self.backend.put(&key, delta).await?;
        }
        Ok(())
    }

    /// Whether everything stored is this tab's own, by key alone: one generation, `ours`,
    /// whose deltas this tab appended. What the store holds is then what this tab holds
    /// (a cheap answer to "did another tab store anything?").
    pub(crate) async fn only_ours(&self, ours: &str) -> StorageResult<bool> {
        if self.read_manifest().await?.as_deref() != Some(ours) {
            return Ok(false);
        }
        let tag = format!("-{}", tab_tag());
        Ok(self
            .backend
            .list(&self.delta_prefix(ours))
            .await?
            .iter()
            .all(|key| key.ends_with(&tag)))
    }

    /// Delete the generations this document no longer needs.
    ///
    /// Only **generation** keys (`{doc_id}/g7/…`). The sweep used to take everything
    /// under the doc prefix that was not the manifest or the live generation, which
    /// included the metadata stored beside the document: `origin` — §D8's provenance
    /// flag — and `server-fingerprint`. Since opening a chapter compacts it, and
    /// compaction publishes a generation, both were destroyed every time an author
    /// opened a chapter: the client forgot it shared history with the server, and the
    /// headless sweep forgot what it had already seen. The state-vector check on the
    /// server is what kept that from corrupting anything.
    async fn sweep_except(&self, keep_gen: &str) -> StorageResult<()> {
        let keep = self.gen_prefix(keep_gen);
        let doc_prefix = self.doc_prefix();
        for key in self.backend.list(&doc_prefix).await? {
            if key.starts_with(&keep) {
                continue;
            }
            let Some(rest) = key.strip_prefix(&doc_prefix) else {
                continue;
            };
            // `g<digits>/…` is a generation; anything else is metadata that belongs to
            // the document rather than to one of its generations.
            let is_generation = rest
                .split_once('/')
                .and_then(|(seg, _)| seg.strip_prefix('g'))
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            if is_generation {
                self.backend.delete(&key).await?;
            }
        }
        Ok(())
    }
}

/// What a structure publish writes ([`DocStore::publish_with`]).
pub(crate) struct Publish {
    /// The document to publish; `None`: publish nothing.
    pub bytes: Option<Vec<u8>>,
    /// Copies to keep as rescued copies first (the caller announces them: see
    /// [`Published::kept`]).
    pub keep: Vec<Vec<u8>>,
    /// What is stored does not open here: keep it as it is first ([`keep_unopened`]).
    pub keep_stored: bool,
}

/// What [`DocStore::publish_with`] did.
pub(crate) struct Published {
    /// The generation published, if anything was.
    pub generation: Option<String>,
    /// How many rescued copies were kept. The caller announces them
    /// ([`announce_rescues`]), outside the lock: a copy nobody is told about is lost work.
    pub kept: usize,
}

/// What [`DocStore::compact_unlocked`] did.
pub(crate) enum Compacted {
    /// Published as `generation`, on `line`.
    Published { generation: String, line: String },
    /// Another tab put a different document in its place: nothing written.
    LineMoved,
    /// This tab's copy gave no snapshot: nothing written.
    Nothing,
}

/// What [`DocStore::append_live`] did.
pub(crate) enum Appended {
    /// Appended to the live generation.
    Stored,
    /// Another tab put a different document in its place: nothing written.
    LineMoved,
}

/// A body document's **line**: which document its generations continue, stored beside it
/// (`{doc_id}/line`, metadata the sweep keeps). Compactions and appends continue it;
/// only a replacement starts a new one. A tab remembers the line it holds, and a write
/// that finds another one stored knows another tab replaced the document. No line stored
/// (written before lines) or none held matches anything.
fn line_moved(stored: Option<&str>, ours: Option<&str>) -> bool {
    matches!((stored, ours), (Some(stored), Some(ours)) if stored != ours)
}

fn new_line() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

thread_local! {
    /// This tab's mark on the delta keys it writes ([`DocStore::delta_key`]).
    static TAB: String = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
}

pub(crate) fn tab_tag() -> String {
    TAB.with(Clone::clone)
}

thread_local! {
    /// The next delta number this tab writes, any document, any session of it: with the
    /// tab's mark, a key this tab never wrote before (an adopted document's generation may
    /// already hold this tab's deltas).
    static NEXT_DELTA: Cell<u64> = const { Cell::new(0) };
}

fn next_delta_seq() -> u64 {
    NEXT_DELTA.with(|n| {
        let seq = n.get();
        n.set(seq + 1);
        seq
    })
}

/// The number of generation `g7`; `None` for anything else.
fn generation_number(generation: &str) -> Option<u64> {
    let digits = generation.strip_prefix('g')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Next generation id after `prev` (`"g3"` → `"g4"`), or `"g0"` when there is none.
/// Monotonic across opens, so a delta key is never reused within a doc's lifetime.
fn next_gen(prev: Option<&str>) -> String {
    let n = prev
        .and_then(|g| g.strip_prefix('g'))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| n + 1)
        .unwrap_or(0);
    format!("g{n}")
}

// ── Outbound (per-edit persistence) sink ─────────────────────────────────────

/// Shared state behind the collab `outbound` closure: it buffers deltas produced
/// before the generation is published, then appends every delta (buffered and
/// live) under the live generation in order.
///
/// The buffering matters because the collab session is attached (so local edits
/// can fire `outbound`) *before* [`DocStore::publish_snapshot`] has assigned the
/// generation. Both the published base snapshot and every delta are taken from the
/// same session, so buffered deltas are genuinely incremental-after-base and flush
/// without duplication.
struct OutboundSink {
    store: DocStore,
    book_id: String,
    /// This session's number ([`Typed`]).
    no: u64,
    /// The document this session started from, until that is stored itself (on `line`).
    base: RefCell<Option<Rc<[u8]>>>,
    generation: RefCell<Option<String>>,
    /// The line ([`Compacted`]) this session's document continues, once known.
    line: RefCell<Option<String>>,
    pending: RefCell<Vec<Typed>>,
    /// Something was typed while nothing counted it: the sync engine holds a body from its
    /// registration on, which comes after this sink's document is stored. Whoever
    /// registers the session (or finds its pane gone) counts it ([`register_body_session`]).
    typed: Cell<bool>,
}

impl OutboundSink {
    fn new(store: DocStore, book_id: &str) -> Rc<Self> {
        Rc::new(Self {
            store,
            book_id: book_id.to_string(),
            no: crate::unstored::next_sink(),
            base: RefCell::new(None),
            generation: RefCell::new(None),
            line: RefCell::new(None),
            pending: RefCell::new(Vec::new()),
            typed: Cell::new(false),
        })
    }

    /// Record one local-edit delta: persist it under the live generation, or buffer
    /// it until the generation is known. Listed until then as typed and not stored
    /// ([`crate::unstored`]), so a page that goes first can keep it.
    fn record(&self, delta: Vec<u8>) {
        let onto = match (self.line.borrow().clone(), self.base.borrow().clone()) {
            (Some(line), _) => Some(Onto::Line(line)),
            (None, base) => base.map(Onto::Base),
        };
        let delta = Typed::begin(self.store.doc_id(), &self.book_id, self.no, onto, delta);
        match self.generation.borrow().clone() {
            Some(generation) => self.persist(generation, delta),
            None => {
                self.pending.borrow_mut().push(delta);
                self.typed.set(true);
            }
        }
        // A bodiless note's first text: give the body its name now (phase P, P7b).
        let doc_id = self.store.doc_id();
        note_text_written(&doc_id);
        // Tell the sync engine there is something to send. Structure and the user index
        // have always done this; bodies did not, so a chapter edit waited out the poll.
        crate::sync::nudge_body(&doc_id);
    }

    /// The document is stored as `generation` on `line`, and the caller still holds its
    /// lock: store every buffered delta, then record each new one as it comes.
    ///
    /// Stored here, not after the lock is let go: the pane may have moved on, or moved on
    /// and come back, and the attach that brings the document back waits for this lock. It
    /// must read what was typed, and no other tab may replace the document in between.
    ///
    /// `false` if the document is on another line by now (only possible where nothing
    /// takes the lock: a browser without Web Locks): what is left stays buffered, never
    /// appended to a document it was not typed into.
    async fn settle(&self, generation: String, line: Option<String>) -> bool {
        if line.is_some() {
            *self.line.borrow_mut() = line;
        }
        loop {
            let pending = std::mem::take(&mut *self.pending.borrow_mut());
            if pending.is_empty() {
                // Nothing awaited since the last look: the next delta finds the generation.
                *self.generation.borrow_mut() = Some(generation);
                return true;
            }
            let line = self.line.borrow().clone();
            self.base.borrow_mut().take();
            pending.iter().for_each(|typed| typed.on_line(line.as_deref()));
            let mut pending = std::collections::VecDeque::from(pending);
            while let Some(typed) = pending.pop_front() {
                match self.store.append_unlocked(line.as_deref(), &generation, next_delta_seq(), &typed.delta).await {
                    Ok(Appended::Stored) => typed.stored(),
                    Ok(Appended::LineMoved) => {
                        // In front of what was typed since: deltas stay in order.
                        self.pending.borrow_mut().splice(0..0, std::iter::once(typed).chain(pending));
                        *self.generation.borrow_mut() = Some(generation);
                        return false;
                    }
                    Err(e) => {
                        log::warn!("local-first: {}: append delta failed: {e}", self.store.doc_id());
                        refused(Rc::new(self.edit(generation.clone(), typed)));
                    }
                }
            }
        }
    }

    /// The document is stored as `generation` on `line`: flush any buffered deltas to it
    /// in order.
    fn publish(&self, generation: String, line: Option<String>) {
        *self.generation.borrow_mut() = Some(generation.clone());
        if line.is_some() {
            *self.line.borrow_mut() = line;
        }
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        let line = self.line.borrow().clone();
        self.base.borrow_mut().take();
        for typed in pending {
            typed.on_line(line.as_deref());
            self.persist(generation.clone(), typed);
        }
    }

    /// Store one delta: in whichever generation is live by then (another tab may have
    /// compacted the document since this one did, [`DocStore::append_live`]). If another
    /// tab put a different document in its place, this tab adopts that one instead
    /// ([`adopt_moved_line`]), keeping its own copy, this delta included, aside; or, once the
    /// pane has let go of it, the copy it left is kept ([`crate::unstored::place_left`]).
    fn persist(&self, generation: String, typed: Typed) {
        let edit = Rc::new(self.edit(generation, typed));
        spawn(async move {
            if !append_edit(&edit).await {
                refused(edit);
            }
        });
    }

    fn edit(&self, generation: String, typed: Typed) -> Edit {
        let line = self.line.borrow().clone();
        Edit { store: self.store.clone(), book_id: self.book_id.clone(), line, generation, typed }
    }
}

// ── Edits the store refused ──────────────────────────────────────────────────

/// One edit on its way into its document's stored log. If the store refuses it (it is full,
/// say) it is tried again: with it missing, the log has a gap that what was typed after it
/// waits on. It stays listed as not stored ([`Typed`]) too, so a page that goes keeps it.
struct Edit {
    store: DocStore,
    book_id: String,
    line: Option<String>,
    generation: String,
    typed: Typed,
}

thread_local! {
    /// The edits the store has refused and not taken since, in the order they were refused.
    static REFUSED: RefCell<Vec<Rc<Edit>>> = const { RefCell::new(Vec::new()) };
    /// The timer of the next try, the tries so far, and whether one is running.
    static REFUSED_AGAIN: Cell<Option<rinch_core::TimeoutHandle>> = const { Cell::new(None) };
    static REFUSED_TRIES: Cell<u32> = const { Cell::new(0) };
    static REFUSED_TRYING: Cell<bool> = const { Cell::new(false) };
}

/// Append `edit` to its document's log. `false`: the store refused it.
async fn append_edit(edit: &Rc<Edit>) -> bool {
    let Edit { store, book_id, line, generation, typed } = edit.as_ref();
    match store.append_live(line.as_deref(), generation, next_delta_seq(), &typed.delta).await {
        Ok(Appended::Stored) => typed.stored(),
        Ok(Appended::LineMoved) => {
            let doc_id = store.doc_id();
            if let Err(e) = adopt_moved_line(doc_id).await {
                log::warn!("local-first: {doc_id}: could not take the stored document: {e}");
            }
            // Taken in with the editor's copy, unless the pane moved on first.
            if typed.is_listed()
                && let Err(e) = crate::unstored::place_left(store, book_id, typed).await
            {
                log::warn!("local-first: {doc_id}: could not keep what was typed as it closed: {e}");
            }
        }
        Err(e) => {
            log::warn!("local-first: {}: append delta failed: {e}", store.doc_id());
            return false;
        }
    }
    true
}

/// The store refused `edit`: keep it, and see to it that it is tried again.
fn refused(edit: Rc<Edit>) {
    // Its account is gone from this tab: nothing more is stored for it.
    if !edit.typed.is_listed() {
        return;
    }
    REFUSED.with(|r| r.borrow_mut().push(edit));
    refused_again_later();
    crate::unstored::publish_not_stored();
}

fn refused_again_later() {
    if REFUSED_AGAIN.with(Cell::get).is_some() || REFUSED_TRYING.with(Cell::get) {
        return;
    }
    let tries = REFUSED_TRIES.with(|t| t.replace(t.get().saturating_add(1)));
    // A test tries again itself: its timers would fire on another thread.
    #[cfg(test)]
    let _ = tries;
    #[cfg(not(test))]
    REFUSED_AGAIN.with(|a| {
        a.set(Some(rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(crate::open_page::delay_ms(tries), || {
                REFUSED_AGAIN.with(|a| a.set(None));
                retry_refused();
            })
        })))
    });
}

/// Drop from [`REFUSED`] what is stored by now (appended, or with the rest of its document),
/// or was let go of with its account.
fn settle_refused() {
    REFUSED.with(|r| r.borrow_mut().retain(|edit| edit.typed.is_listed()));
}

/// Append every refused edit again, in order, now.
pub(crate) fn retry_refused() {
    settle_refused();
    let edits = REFUSED.with(|r| r.borrow().clone());
    if edits.is_empty() || REFUSED_TRYING.with(|t| t.replace(true)) {
        return;
    }
    if let Some(timer) = REFUSED_AGAIN.with(Cell::take) {
        rinch_core::clear_timeout(timer);
    }
    spawn(async move {
        for edit in edits.iter().filter(|edit| edit.typed.is_listed()) {
            append_edit(edit).await;
        }
        REFUSED_TRYING.with(|t| t.set(false));
        settle_refused();
        if REFUSED.with(|r| r.borrow().is_empty()) {
            REFUSED_TRIES.with(|t| t.set(0));
        } else {
            refused_again_later();
        }
        crate::unstored::publish_not_stored();
        // Sent by now, most likely, without waiting for this. If not, a closed one goes now.
        let docs: std::collections::BTreeMap<&str, &str> = edits
            .iter()
            .filter(|edit| !edit.typed.is_listed() && !body_is_bound(edit.store.doc_id()))
            .map(|edit| (edit.store.doc_id(), edit.book_id.as_str()))
            .collect();
        for (doc_id, book_id) in docs {
            crate::sync::closed_body_left(doc_id, book_id);
        }
    });
}

/// The bodies holding an edit the store refused.
pub(crate) fn refused_docs() -> Vec<String> {
    settle_refused();
    REFUSED.with(|r| r.borrow().iter().map(|edit| edit.store.doc_id().to_string()).collect())
}

/// The account was let go of: nothing more is stored for it.
pub(crate) fn forget_refused() {
    REFUSED.with(|r| r.borrow_mut().clear());
    REFUSED_TRIES.with(|t| t.set(0));
    if let Some(timer) = REFUSED_AGAIN.with(Cell::take) {
        rinch_core::clear_timeout(timer);
    }
}

/// The edits to body `doc_id`, on `line`, that the store has refused so far.
fn refused_on(doc_id: &str, line: Option<&str>) -> Vec<Rc<Edit>> {
    settle_refused();
    REFUSED.with(|r| {
        let refused = r.borrow();
        refused.iter().filter(|e| e.store.doc_id() == doc_id && e.line.as_deref() == line).cloned().collect()
    })
}

/// `stored`, `store`'s document, with the edits to it that the store has refused so far: what
/// this tab holds of the body once no editor does. For a reader that only sends it.
pub(crate) async fn with_refused(store: &DocStore, mut stored: PersistedDoc) -> StorageResult<PersistedDoc> {
    if refused_docs().iter().any(|doc_id| doc_id == store.doc_id()) {
        let line = store.read_line().await?;
        let refused = refused_on(store.doc_id(), line.as_deref());
        stored.deltas.extend(refused.iter().map(|edit| edit.typed.delta.to_vec()));
    }
    Ok(stored)
}

/// `edits` are stored, with the whole of their document.
fn refused_are_stored(edits: &[Rc<Edit>]) {
    if edits.is_empty() {
        return;
    }
    edits.iter().for_each(|edit| edit.typed.stored());
    settle_refused();
    crate::unstored::publish_not_stored();
}

/// Another tab put a different document in place of the body this tab holds open (the
/// server's copy, after a §D8 conflict there): keep this tab's copy as a rescued copy and
/// open the stored one in the editor, as that tab did. Nothing is merged across the two
/// (they would concatenate). A no-op once this tab holds the stored line, and when no pane
/// holds the body any more: what was typed into it is then still listed as not stored
/// ([`crate::unstored`]), which is how the caller knows.
async fn adopt_moved_line(doc_id: &str) -> StorageResult<()> {
    let Some((handle, book_id, kind, claim, store, line, was)) = with_body_session(doc_id, |s| {
        let sink = &s.sink;
        (s.handle.clone(), s.book_id.clone(), s.kind, s.claim, sink.store.clone(), sink.line.borrow().clone(), sink.no)
    }) else {
        return Ok(());
    };
    let adopted = crate::doc_lock::locked(doc_id, async {
        let stored_line = store.read_line().await?;
        if !line_moved(stored_line.as_deref(), line.as_deref()) {
            return Ok(None);
        }
        let Stored::Whole(stored) = store.load_whole().await? else {
            return Ok(None);
        };
        // This tab's copy, unless it holds nothing the stored one lacks. Its stored unsent
        // marker is read first: from the snapshot on, nothing is awaited before the stored
        // copy is opened in the editor unless this copy is kept.
        let unsent = body_unsent(doc_id).await;
        // The pane moved on during these reads: its editor shows another document now.
        if !claim.stands() {
            return Ok(None);
        }
        let ours = handle.collab_snapshot();
        let had_copy = ours.is_some();
        match tab_copy_to_keep(ours, &stored, unsent || crate::sync::label_has_unsent(doc_id)) {
            Some(ours) => {
                // What is typed from here on would be in neither the copy nor the document
                // that takes its place.
                shut_for_typing(claim, &handle);
                let kept = async {
                    Ok::<_, rinch_storage::StorageError>(
                        rescue_holds(&store.backend, doc_id, &ours).await?
                            || preserve_local_bytes_in(&store.backend, doc_id, &ours).await?,
                    )
                }
                .await;
                open_for_typing(claim, &handle, &book_id);
                kept?;
            }
            None if had_copy => {
                log::info!("local-first: {doc_id}: this tab's copy holds nothing the stored one lacks; not kept")
            }
            None => {}
        }
        if had_copy {
            // All of it is in the copy just looked at: kept, or in the stored document.
            crate::unstored::taken_in(was);
        }
        // Again after keeping a copy, which awaits.
        if !claim.stands() {
            return Ok(None);
        }
        let sink = OutboundSink::new(store.clone(), &book_id);
        *sink.line.borrow_mut() = stored_line.clone();
        let out = sink.clone();
        if handle
            .start_collaboration_guest(&stored.snapshot, move |delta| out.record(delta))
            .is_err()
        {
            // This tab goes on showing its own copy (kept, if it holds anything the stored one
            // lacks), and nothing typed into it would be stored any more.
            log::warn!("local-first: {doc_id}: the stored document does not open here");
            handle.set_read_only(true);
            set_seed_stall(claim.surface, Some(NotAttached::NotEditable));
            announce_rescues().await;
            return Ok(None);
        }
        for delta in &stored.deltas {
            handle.collab_receive(delta);
        }
        check_editable(claim, &handle, &book_id);
        let generation = store.read_manifest().await?.unwrap_or_default();
        sink.settle(generation, stored_line).await;
        Ok::<_, rinch_storage::StorageError>(Some(sink))
    })
    .await?;
    let Some(sink) = adopted else { return Ok(()) };
    log::warn!("local-first: {doc_id}: another tab replaced this document; took it");
    register_body_session(BodySession {
        doc_id: doc_id.to_string(),
        book_id,
        kind,
        claim,
        handle,
        sink,
    });
    announce_rescues().await;
    Ok(())
}

// ── Which document each editor surface is bound to ───────────────────────────
//
// Attaching is asynchronous — opening the backend, reading the manifest, listing
// deltas — and on web those awaits are *real* (IndexedDB), unlike native where the
// `FsStore` futures resolve on first poll. An author who switches chapters during
// that window would otherwise have the earlier chapter's continuation resume against
// the editor now showing the *later* chapter, and every path here writes to the
// editor: the adopt path calls `start_collaboration_guest`, which replaces the
// document, and the seed path loads `seed_content` into it. The editor would then
// display chapter A while the page believes it holds chapter B — and the REST
// autosave, which only checks that the page's own load finished, would persist A's
// text over chapter B. (The stale `OutboundSink` would likewise record B's keystrokes
// into A's local doc.)
//
// So each surface records the doc-id it is currently bound to, set **synchronously**
// when the attach is requested. Every continuation re-checks it before touching the
// editor and abandons itself if it has been superseded.
//
// What it re-checks is its **claim** ([`Claim::stands`]), not the doc-id: an author who
// opens another document and comes back has the surface bound to the first one again, by a
// second claim with its own attach. The first one's continuation finds the right doc-id
// there and an editor that is no longer its own.
//
// A surface is one editor: since phase P, P10b, the editor of one pane of the book page
// (`docs/phase-p10-panes.md` §7.1), keyed by the pane's id, whatever it shows (a scene or
// a note: the `BodyKind` travels with the attach, it no longer picks a slot). Surfaces do
// not supersede each other: opening something in one pane never abandons another pane's
// attach. And a document is never bound to two surfaces (§8, Q3 = (c)): the page never
// opens one document in two panes, and [`claim_surface`] refuses it if anything tries, so
// each open body has one editor, one session and one stored writer.

/// One editor surface: the id of the book page's pane that holds it.
pub type SurfaceId = u32;

/// What a surface is bound to.
struct Bound {
    /// The document (`""`: held read-only, bound to nothing).
    doc_id: String,
    /// Which claim bound it ([`Claim`]).
    no: u64,
    /// Its attach is still running ([`Claim::attach_ended`]).
    opening: bool,
}

thread_local! {
    static BOUND: RefCell<HashMap<SurfaceId, Bound>> = RefCell::new(HashMap::new());
    static NEXT_CLAIM: Cell<u64> = const { Cell::new(0) };
}

/// One binding of one surface: it stands until the surface is bound again, to whatever
/// document, or released. What a step that took the surface's editor and then awaited asks
/// before it reads or writes that editor ([`Claim::stands`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Claim {
    surface: SurfaceId,
    no: u64,
}

impl Claim {
    fn stands(self) -> bool {
        BOUND.with(|b| b.borrow().get(&self.surface).is_some_and(|bound| bound.no == self.no))
    }

    /// Its attach is over, whether or not it left a session.
    fn attach_ended(self) {
        BOUND.with(|b| {
            if let Some(bound) = b.borrow_mut().get_mut(&self.surface)
                && bound.no == self.no
            {
                bound.opening = false;
            }
        });
    }
}

/// The claim by which `surface` holds `doc_id`, if it does.
fn claim_on(surface: SurfaceId, doc_id: &str) -> Option<Claim> {
    BOUND.with(|b| {
        b.borrow().get(&surface).filter(|bound| bound.doc_id == doc_id).map(|bound| Claim { surface, no: bound.no })
    })
}

/// Bind `surface` to `doc_id`, superseding whatever it held. Call **synchronously** with
/// the request, before any await. What the surface showed is a closed body from here on:
/// the sync engine lets go of it and delivers what it holds unsent
/// ([`crate::sync::drop_closed_bodies`]), whatever comes next on the surface, a document
/// or nothing.
///
/// Refused, binding nothing, if another surface holds `doc_id` (§7.3 rule 5): two
/// surfaces on one document would be two writers of one stored document. The page opens
/// what is already open by focusing its pane, so this catches only what the layout cannot
/// see (two nodes naming one body, a callback that raced a close); the caller then shows
/// the text read-only. `false` when refused.
fn claim_surface(surface: SurfaceId, doc_id: &str) -> bool {
    if let Some(other) = bound_elsewhere(surface, doc_id) {
        log::error!(
            "local-first: {doc_id} is open in pane {other} already; pane {surface} shows it read-only"
        );
        return false;
    }
    pane_leaves(surface);
    let no = NEXT_CLAIM.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let bound = Bound { doc_id: doc_id.to_string(), no, opening: !doc_id.is_empty() };
    BOUND.with(|b| b.borrow_mut().insert(surface, bound));
    // A new document on this surface is a new question: whatever the last one's seed
    // did, this one has not been refused yet. Cleared here — synchronously, with the
    // claim — so the indicator can never carry the previous chapter's verdict.
    set_seed_stall(surface, None);
    crate::sync::drop_closed_bodies();
    true
}

/// [`claim_surface`] as the page's tests see it: `surface` is opening `doc_id`.
#[cfg(test)]
pub(crate) fn bind_for_test(surface: SurfaceId, doc_id: &str) -> bool {
    claim_surface(surface, doc_id)
}

/// The surface other than `surface` that holds `doc_id`, if one does.
fn bound_elsewhere(surface: SurfaceId, doc_id: &str) -> Option<SurfaceId> {
    if doc_id.is_empty() {
        return None;
    }
    BOUND.with(|b| b.borrow().iter().find(|(s, d)| **s != surface && d.doc_id == doc_id).map(|(s, _)| *s))
}

/// `surface`'s editor is about to let go of its document: what was typed there and is not
/// stored yet keeps the document it is part of ([`crate::unstored::pane_leaves`]). Nothing
/// once the editor is detached, so a caller that detaches it first uses [`detach`].
fn pane_leaves(surface: SurfaceId) {
    let session = SESSIONS.with(|s| {
        s.borrow().get(&surface).filter(|s| s.claim.stands()).map(|s| (s.doc_id.clone(), s.handle.clone()))
    });
    if let Some((doc_id, handle)) = session {
        crate::unstored::pane_leaves(&doc_id, || handle.collab_snapshot());
    }
}

/// End `surface`'s session and let go of its document ([`release_surface`]).
pub(crate) fn detach(surface: SurfaceId, handle: &EditorHandle) {
    pane_leaves(surface);
    handle.stop_collaboration();
    release_surface(surface);
}

/// Bind `surface` to no document and make its editor read-only: a node with no text of
/// its own (phase P, P7b), or a document another surface holds. The previous document's
/// session is detached and dropped, so nothing typed or delivered reaches it; the next
/// attach undoes this.
///
/// Also what a book whose structure is not open here shows ([`structure_is_open`]): the
/// text the server sent, with no document behind it.
fn hold_read_only(surface: SurfaceId, handle: &EditorHandle) {
    claim_surface(surface, "");
    wait_over(surface);
    handle.stop_collaboration();
    SESSIONS.with(|s| s.borrow_mut().remove(&surface));
    handle.set_read_only(true);
}

/// The tab changed hands ([`crate::account`]): no editor surface holds a document any
/// more, and no session stays attached. Each body becomes a closed one: what it holds
/// unsent stays stored and marked, and goes by its book's courier once its owner is signed
/// in (an open body would wait for an editor exchange nothing runs any more).
pub(crate) fn release_surfaces() {
    BOUND.with(|b| b.borrow_mut().clear());
    SESSIONS.with(|s| s.borrow_mut().clear());
    let stalled: Vec<SurfaceId> = SEED_STALL.with(|s| s.borrow().keys().copied().collect());
    stalled.into_iter().for_each(|surface| set_seed_stall(surface, None));
    let waiting: Vec<SurfaceId> = WAITS.with(|w| w.borrow().keys().copied().collect());
    waiting.into_iter().for_each(wait_over);
}

/// `surface` is gone (its pane closed, or the page that held it left): its document is
/// no longer open there, its session is dropped, and a continuation still running for it
/// abandons itself (it finds the surface holding nothing). The page flushes the pane
/// first (§7.3 rule 4).
pub(crate) fn release_surface(surface: SurfaceId) {
    pane_leaves(surface);
    BOUND.with(|b| b.borrow_mut().remove(&surface));
    SESSIONS.with(|s| s.borrow_mut().remove(&surface));
    set_seed_stall(surface, None);
    wait_over(surface);
    crate::sync::drop_closed_bodies();
}

/// The project page opens or leaves (`docs/phase-p10-panes.md` §19): the surfaces of its
/// panes beyond the first are its own, and no later page rebinds them, so a document left
/// bound to one would count as open for good. With `all`, the first pane's too: the next
/// page may show that document in another pane. The page flushed every pane first.
pub(crate) fn release_page_surfaces(all: bool) {
    let bound: Vec<SurfaceId> = BOUND.with(|b| b.borrow().keys().copied().filter(|s| all || *s != 1).collect());
    bound.into_iter().for_each(release_surface);
}

/// Whether `doc_id` is what `surface` is bound to (by whichever claim: a step that awaited
/// asks [`Claim::stands`] instead).
#[cfg(test)]
fn surface_holds(surface: SurfaceId, doc_id: &str) -> bool {
    claim_on(surface, doc_id).is_some()
}

/// Whether `surface`'s editor is attached to the document it was last bound to, or is still
/// being attached. `false`: the attach failed, its text could not start a session, or the
/// surface is held read-only, so opening the same thing again may do better.
pub(crate) fn surface_is_open(surface: SurfaceId) -> bool {
    BOUND.with(|b| b.borrow().get(&surface).is_some_and(|bound| bound.opening))
        || SESSIONS.with(|s| s.borrow().get(&surface).is_some_and(|session| session.claim.stands()))
}

/// The document `surface` is bound to, if any.
pub(crate) fn doc_on(surface: SurfaceId) -> Option<String> {
    BOUND.with(|b| b.borrow().get(&surface).map(|bound| bound.doc_id.clone())).filter(|d| !d.is_empty())
}

/// Whether some surface is bound to `doc_id` (its attach may still be running).
fn bound_anywhere(doc_id: &str) -> bool {
    !doc_id.is_empty() && BOUND.with(|b| b.borrow().values().any(|d| d.doc_id == doc_id))
}

// ── An editor waiting for its text ───────────────────────────────────────────
//
// Opening a scene or a note puts its text in the editor twice, each time after a wait: the
// server's copy once it is fetched ([`hold_for_text`]), then the document stored here, once
// its lock and the store's reads are done ([`attach_body`]). Each replaces whatever the
// editor holds. Until the second is in, a keystroke has no document to go into: it used to
// show, and be gone a moment later, the footer saying "Saved" all along.
//
// So the editor refuses edits until then, at rinch's own gate (`set_read_only`: keys, IME,
// paste, drop, commands, undo, whoever calls), and takes them from the moment its document
// is in ([`open_for_typing`]): what is typed while that document is still being stored is
// kept ([`OutboundSink::settle`]). Focus and the caret stay where the author put them.
//
// However an attach ends, its editor is opened to what the book allows, unless the pane
// moved on: the editor is another attach's then, and that one opens it.

/// How long an editor may wait before its save line says it is still opening.
const SLOW_TO_OPEN_MS: u32 = 1000;

/// A surface's editor is waiting for its text.
struct Wait {
    no: u64,
    /// For the server's copy: nothing attaches what the surface is to show next yet, and an
    /// attach that ends meanwhile (of what it showed before) does not open the editor.
    /// Stays so if that fetch fails ([`text_did_not_come`]).
    fetching: bool,
}

/// [`Wait::no`] of a surface whose text did not come: nothing is on its way.
const NOT_WAITING: u64 = 0;

thread_local! {
    static WAITS: RefCell<HashMap<SurfaceId, Wait>> = RefCell::new(HashMap::new());
    /// The surfaces that have waited longer than [`SLOW_TO_OPEN_MS`]. App lifetime, so
    /// created outside whatever page touches it first (as `fonts::FONT_CATALOG`).
    static SLOW: Signal<Vec<SurfaceId>> = rinch_core::reactive::unowned(|| Signal::new(Vec::new()));
}

/// `surface` waits for its text from now on, or goes on waiting for it.
fn wait_for_text(surface: SurfaceId, fetching: bool) {
    let no = WAITS.with(|w| {
        let mut waits = w.borrow_mut();
        if let Some(wait) = waits.get_mut(&surface).filter(|wait| wait.no != NOT_WAITING) {
            wait.fetching = fetching;
            return None;
        }
        let no = NEXT_CLAIM.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        waits.insert(surface, Wait { no, fetching });
        Some(no)
    });
    if let Some(no) = no {
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(SLOW_TO_OPEN_MS, move || say_if_still_waiting(surface, no));
        });
    }
}

/// `surface`'s wait `no` has lasted [`SLOW_TO_OPEN_MS`]: say so, if it is not over.
fn say_if_still_waiting(surface: SurfaceId, no: u64) {
    if WAITS.with(|w| w.borrow().get(&surface).is_some_and(|wait| wait.no == no)) {
        SLOW.with(|s| *s).update(|slow| slow.push(surface));
    }
}

/// `surface`'s wait is over, however it ended.
fn wait_over(surface: SurfaceId) {
    WAITS.with(|w| w.borrow_mut().remove(&surface));
    let slow = SLOW.with(|s| *s);
    if rinch_core::untracked(|| slow.with(|slow| slow.contains(&surface))) {
        slow.update(|slow| slow.retain(|s| *s != surface));
    }
}

/// The page is fetching what `surface` is to show next: `handle` takes no typing until that
/// is there and attached. What it shows meanwhile is the last node's text, or nothing.
pub(crate) fn hold_for_text(surface: SurfaceId, handle: &EditorHandle) {
    handle.set_read_only(true);
    wait_for_text(surface, true);
}

/// The fetch [`hold_for_text`] waited for failed. The editor stays as it is: it holds
/// nothing of what the page shows, so there is nothing to type into until the author opens
/// that again, or something else.
///
/// Nor may an attach of what the surface showed before open it, should it end only now.
pub(crate) fn text_did_not_come(surface: SurfaceId) {
    wait_over(surface);
    WAITS.with(|w| w.borrow_mut().insert(surface, Wait { no: NOT_WAITING, fetching: true }));
}

/// Whether `surface`'s text is still on its way (from the server, or the device's store).
pub(crate) fn waits_for_text(surface: SurfaceId) -> bool {
    WAITS.with(|w| w.borrow().get(&surface).is_some_and(|wait| wait.no != NOT_WAITING))
}

/// Whether `surface`'s editor has waited for its text long enough to say so. Reactive.
pub(crate) fn slow_to_open(surface: SurfaceId) -> bool {
    SLOW.with(|s| *s).with(|slow| slow.contains(&surface))
}

/// The attach `claim` was made for has put its document in the editor, or ended without
/// one: let the author type, if the book can be edited here. Not if the pane moved on or is
/// about to show something else.
fn open_for_typing(claim: Claim, handle: &EditorHandle, book_id: &str) {
    let fetching = WAITS.with(|w| w.borrow().get(&claim.surface).is_some_and(|wait| wait.fetching));
    if !claim.stands() || fetching {
        return;
    }
    let shut = seed_stall(claim.surface) == Some(NotAttached::NotEditable);
    handle.set_read_only(shut || !may_edit(book_id));
    wait_over(claim.surface);
}

/// The editor `claim` was made for is about to be given another document, and the caller
/// has to wait first: no typing until [`open_for_typing`]. Not if the pane moved on.
fn shut_for_typing(claim: Claim, handle: &EditorHandle) {
    if !claim.stands() {
        return;
    }
    handle.set_read_only(true);
    if !WAITS.with(|w| w.borrow().contains_key(&claim.surface)) {
        wait_for_text(claim.surface, false);
    }
}

/// [`crate::local_book::can_edit`], or what a test said of the book.
fn may_edit(book_id: &str) -> bool {
    #[cfg(test)]
    if EDITABLE.with(|e| e.borrow().contains(book_id)) {
        return true;
    }
    crate::local_book::can_edit(book_id)
}

#[cfg(test)]
thread_local! {
    static EDITABLE: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
}

/// The book `book_id` can be edited, as if it were open with its binder.
#[cfg(test)]
fn editable_for_test(book_id: &str) {
    EDITABLE.with(|e| e.borrow_mut().insert(book_id.to_string()));
}

// ── Seed-time refusal, per surface ───────────────────────────────────────────
//
// `seed_and_host_kind` falls back to REST-only when the editor's content cannot be
// projected onto a CRDT at all. That fallback is harmless where git is authoritative
// — the REST PUT still carries the body. In a **cut-over** book it is not: the REST
// write deliberately withholds `content` (see `book_page::sends_body_content`), so
// with no collab session the body is persisted nowhere but this tab, while the PUT
// still returns a durable receipt and the footer still says "Saved". That is the
// invisible-write bug class, and the page has to be able to see it.
//
// Recorded per surface rather than returned, because the attach is spawned: the
// caller that would read a return value has long since finished rendering. The page
// reads it after each edit, the same moment it consults `collab_outbound_stall`.

thread_local! {
    /// Why the seed-time host start refused each surface's document, if it did. Written by
    /// [`set_seed_stall`] alone.
    static SEED_STALL: RefCell<HashMap<SurfaceId, NotAttached>> = RefCell::new(HashMap::new());
    /// The surfaces whose stored document could not be opened, for the page to say so
    /// before anything is typed. App lifetime, as [`SLOW`].
    static NOT_OPENED: Signal<Vec<SurfaceId>> = rinch_core::reactive::unowned(|| Signal::new(Vec::new()));
    /// The surfaces with no text to show ([`NotAttached::Unreadable`]). App lifetime.
    static UNREADABLE: Signal<Vec<SurfaceId>> = rinch_core::reactive::unowned(|| Signal::new(Vec::new()));
    /// The surfaces that take no typing ([`NotAttached::NotEditable`]). App lifetime.
    static NOT_EDITABLE: Signal<Vec<SurfaceId>> = rinch_core::reactive::unowned(|| Signal::new(Vec::new()));
}

/// Record why `surface`'s body reaches no document, or (`None`) that nothing is known
/// against it.
fn set_seed_stall(surface: SurfaceId, why: Option<NotAttached>) {
    let failed = matches!(why, Some(NotAttached::NotOpened(_)));
    let unreadable = matches!(why, Some(NotAttached::Unreadable));
    let not_editable = matches!(why, Some(NotAttached::NotEditable));
    SEED_STALL.with(|s| match why {
        Some(why) => s.borrow_mut().insert(surface, why),
        None => s.borrow_mut().remove(&surface),
    });
    list_surface(NOT_OPENED.with(|s| *s), surface, failed);
    list_surface(UNREADABLE.with(|s| *s), surface, unreadable);
    list_surface(NOT_EDITABLE.with(|s| *s), surface, not_editable);
}

fn list_surface(list: Signal<Vec<SurfaceId>>, surface: SurfaceId, on: bool) {
    if rinch_core::untracked(|| list.with(|n| n.contains(&surface))) != on {
        list.update(|n| {
            n.retain(|s| *s != surface);
            if on {
                n.push(surface);
            }
        });
    }
}

/// As if `surface`'s stored document could not be opened: for the page's host tests.
#[cfg(test)]
pub(crate) fn not_opened_for_test(surface: SurfaceId) {
    set_seed_stall(surface, Some(NotAttached::NotOpened("test".into())));
}

/// Whether the document stored for what `surface` shows could not be opened
/// ([`NotAttached::NotOpened`]). Reactive.
pub(crate) fn could_not_open(surface: SurfaceId) -> bool {
    NOT_OPENED.with(|s| *s).with(|n| n.contains(&surface))
}

/// Whether there is no text to show for what `surface` shows
/// ([`NotAttached::Unreadable`]). Reactive.
pub(crate) fn no_text(surface: SurfaceId) -> bool {
    UNREADABLE.with(|s| *s).with(|n| n.contains(&surface))
}

/// Whether what `surface` shows can be read but not written
/// ([`NotAttached::NotEditable`]). Reactive.
pub(crate) fn cannot_edit(surface: SurfaceId) -> bool {
    NOT_EDITABLE.with(|s| *s).with(|n| n.contains(&surface))
}

/// `claim`'s editor has just taken in a change from elsewhere (the server, another tab). If
/// it cannot show its document with it (a build newer than this one wrote it), rinch's
/// session is *poisoned*: the change is in the document, the editor shows the text without
/// it, and nothing typed from here on goes into any document. So nothing is: the editor is
/// shut, and says why. What was typed before is in the document, and stored. A later change
/// can cure it, and the editor opens again.
fn check_editable(claim: Claim, handle: &EditorHandle, book_id: &str) {
    if !claim.stands() {
        return;
    }
    let poisoned = handle.is_collaboration_poisoned();
    let shut = seed_stall(claim.surface) == Some(NotAttached::NotEditable);
    if poisoned && !shut {
        log::warn!("local-first: a change to this text does not read here; the editor takes no typing");
        handle.set_read_only(true);
        set_seed_stall(claim.surface, Some(NotAttached::NotEditable));
    } else if shut && !poisoned {
        set_seed_stall(claim.surface, None);
        open_for_typing(claim, handle, book_id);
    }
}

/// [`check_editable`] for the open body `doc_id`, whose editor the sync engine gave a change.
pub(crate) fn change_received(doc_id: &str) {
    let open = with_body_session(doc_id, |s| (s.claim, s.handle.clone(), s.book_id.clone()));
    if let Some((claim, handle, book_id)) = open {
        check_editable(claim, &handle, &book_id);
    }
}

/// Why what is typed into a surface goes nowhere but its editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotAttached {
    /// The text could not start a collaboration session (a task list).
    Unsupported(String),
    /// The document stored on this device could not be opened (its storage failed): the
    /// text is fine, and opening it again may do (P10c: it used to be called unsupported).
    NotOpened(String),
    /// The server's copy cannot be read, or the server not reached, and this device has none
    /// (`crate::unreadable::missing`): the editor is empty, takes no typing, and is not what
    /// the page shows.
    Unreadable,
    /// The document holds a change this build cannot show ([`check_editable`]): the text up
    /// to it is shown, and the editor takes no typing.
    NotEditable,
}

/// Why this surface's body reaches no CRDT at all — the seed-time collaboration
/// start refused the document. `None` once another document is opened on that
/// surface (every attach clears it before it begins).
///
/// Only meaningful for a cut-over book with sync on; elsewhere REST carries the body
/// and the fallback is exactly what it has always been. The caller makes that
/// judgement — see `pages::book::stall`.
pub fn seed_stall(surface: SurfaceId) -> Option<NotAttached> {
    SEED_STALL.with(|s| s.borrow().get(&surface).cloned())
}

// ── One-time recovery sweep ──────────────────────────────────────────────────

/// Bumped when locally-stored body documents must be discarded and re-seeded.
///
/// `2` discards every body doc written before the chapter-crosstalk fixes. Until
/// those landed, switching chapters recorded the *next* chapter's content into the
/// *previous* chapter's document (a load is a document change, and the previous
/// chapter's session was still attached — see `editor_utils::detach_before_load`),
/// and a stale attach could do the same asynchronously. Devices that hit either one
/// are carrying documents holding the wrong chapter's text, and because a local body
/// doc is adopted in preference to the server copy on reopen, they would keep showing
/// it even once the causes were fixed.
///
/// Dropping the body docs once is safe and is the recovery path: they are a
/// dual-write cache, git remains authoritative, and the next open re-seeds each body
/// from the server.
/// `3` additionally discards every body doc written while the editor's CRDT was
/// Automerge: rinch #190 moved it to yrs, so those bytes are no longer loadable as a
/// collaboration session at all. Re-seeding from the server is the whole recovery.
const BODY_STORE_VERSION: &[u8] = b"3";
const BODY_STORE_VERSION_KEY: &str = "local-store/body-version";

/// Progress of the one-time sweep, so a second attach neither adopts a document the
/// sweep is about to delete nor seeds one over what is stored while it looks.
#[derive(Clone, Copy, PartialEq)]
enum Recovery {
    NotStarted,
    Running,
    Done,
}

thread_local! {
    static BODY_RECOVERY: Cell<Recovery> = const { Cell::new(Recovery::NotStarted) };
    /// Attaches waiting for the sweep another of them is running.
    static RECOVERY_WAITERS: RefCell<Vec<std::task::Waker>> = const { RefCell::new(Vec::new()) };
}

/// The sweep being run. However it ends (a storage error included), those waiting for it
/// go on: if it did not finish, the next of them runs it.
struct Sweep {
    ends: Recovery,
}

impl Drop for Sweep {
    fn drop(&mut self) {
        BODY_RECOVERY.with(|r| r.set(self.ends));
        RECOVERY_WAITERS.with(|w| w.take()).into_iter().for_each(std::task::Waker::wake);
    }
}

/// Wait until no sweep is running.
async fn sweep_over() {
    std::future::poll_fn(|cx| {
        if BODY_RECOVERY.with(|r| r.get()) != Recovery::Running {
            return std::task::Poll::Ready(());
        }
        RECOVERY_WAITERS.with(|w| w.borrow_mut().push(cx.waker().clone()));
        std::task::Poll::Pending
    })
    .await
}

/// Ensure the one-time body-doc sweep has happened: from then on a stored body document
/// may be **adopted**, and is.
///
/// The first caller performs the sweep (the state flips synchronously, before any
/// await, so a second caller can't start a second one). A caller arriving while it is in
/// flight **waits for it**. It must not go on without: adopting would race the deletion,
/// and seeding from REST (what it did while a page had one pane) would put a new document
/// in the place of the stored one, with every edit that one holds and the server does not.
/// A page that opens with two panes attaches two bodies at once, every time it is loaded.
///
/// Structure docs (`book:` / `user:`) are untouched: they were never written by the
/// affected path, since their mutations are already guarded by book/user id.
async fn body_docs_swept(backend: &Rc<dyn Store>) -> StorageResult<()> {
    let mut sweep = loop {
        match BODY_RECOVERY.with(|r| r.get()) {
            Recovery::Done => return Ok(()),
            Recovery::Running => sweep_over().await,
            Recovery::NotStarted => {
                BODY_RECOVERY.with(|r| r.set(Recovery::Running));
                break Sweep { ends: Recovery::NotStarted };
            }
        }
    };

    let version = backend.get(BODY_STORE_VERSION_KEY).await?;
    let number = |v: &[u8]| std::str::from_utf8(v).ok()?.parse::<u32>().ok();
    let newer = version.as_deref().and_then(number) > number(BODY_STORE_VERSION);
    if newer {
        // A newer build's store: nothing in it is from before what the sweep is about. A
        // body that does not open here is kept when it is opened ([`keep_unopened`]).
        log::warn!("local-first: a newer PlotWeb has written this store; its bodies are left alone");
    } else if version.as_deref() != Some(BODY_STORE_VERSION) {
        let mut keys = backend.list("chapter:").await?;
        keys.extend(backend.list("note:").await?);
        // Text the server may not have is kept first; if it cannot be, nothing is deleted.
        let docs: std::collections::BTreeSet<&str> =
            keys.iter().filter_map(|key| key.split_once('/')).map(|(doc_id, _)| doc_id).collect();
        let mut kept = false;
        for doc_id in docs {
            kept |= keep_unopened(&DocStore::with_backend(backend.clone(), doc_id), &[]).await?;
        }
        if kept {
            announce_rescues().await;
        }
        for key in keys {
            backend.delete(&key).await?;
        }
        // Written last: an interrupted sweep simply runs again next time.
        backend
            .put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)
            .await?;
        log::info!("local-first: discarded local body docs once (recovery sweep)");
    }

    sweep.ends = Recovery::Done;
    Ok(())
}

/// Before a body is fetched that nobody has opened: run the one-time sweep first. On a device
/// that has never opened a body it would otherwise run at the first one opened, and delete
/// all that was fetched until then.
pub(crate) async fn ready_for_bodies() -> StorageResult<()> {
    body_docs_swept(&backend().await?).await
}

// ── Public entry point wired from book.rs ────────────────────────────────────

/// Whether this device knows which body document each of `book_id`'s nodes names: its
/// `book:` document or its project is open. While it is opening, or when the project
/// could not be fetched, the id-derived guess can be wrong (a nested scene, a chapter
/// cut to the notes), and an attach would keep this text under another node's document.
fn structure_is_open(book_id: &str) -> bool {
    use crate::local_book::Structure;
    matches!(crate::local_book::structure_of(book_id), Some(Structure::Book | Structure::Project))
}

/// Attach local-first persistence to `handle` for chapter `chapter_id` (its body
/// document as the book's structure names it: `crate::local_project::body_to_open`), seeding
/// from `seed_content` (the REST-fetched chapter body) when no local document
/// exists yet. Schedules its async work on the main thread and returns immediately.
///
/// Idempotent per open: any collaboration session from a previously-open chapter is
/// detached first so seeding / guest-load can never record onto the wrong doc's
/// CRDT or fire the wrong `outbound`. Superseded by the next call for this surface —
/// see the surface-binding note above.
pub fn attach_chapter(
    surface: SurfaceId,
    handle: EditorHandle,
    book_id: String,
    chapter_id: String,
    seed_content: Option<String>,
) {
    // The body the node names (phase P, P7b): never built from the id for a project
    // book, whose tree is the authority (a chapter cut to the notes keeps `chapter:X`, a
    // nested scene has `node:X`). Opening never writes the structure: a top-level node
    // with no text of its own opens read-only, nothing persisted (the server refuses its
    // text too).
    use crate::local_project::BodyOpen;
    if !structure_is_open(&book_id) {
        hold_read_only(surface, &handle);
        if seed_content.is_none() {
            set_seed_stall(surface, Some(NotAttached::Unreadable));
        }
        return;
    }
    let doc_id = match crate::local_project::body_to_open(&book_id, &chapter_id, BodyKind::Chapter) {
        BodyOpen::Named(doc) | BodyOpen::NameOnSave(doc) => doc,
        BodyOpen::NoText => {
            hold_read_only(surface, &handle);
            // The binder says so in the editor, with an "Add text" (P7c).
            if !crate::local_book::can_edit(&book_id) {
                crate::local_book::notice(crate::local_project::NO_TEXT_NOTICE);
            }
            return;
        }
    };
    // The author opened something with text: the no-text line is about something else.
    crate::local_book::clear_notice(crate::local_project::NO_TEXT_NOTICE);
    attach_chapter_doc(surface, handle, book_id, doc_id, seed_content);
}

/// Attach `handle` on `surface` to chapter body `doc_id` of `book_id` (the document its
/// node names, already resolved), seeding from `seed_content` if nothing is stored (never
/// with `None`: the server cannot read the text, or could not be asked for it).
///
/// Also how the P10a harness attaches its panes (`pages::book::perf_panes`): one surface
/// each, through exactly this path.
pub(crate) fn attach_chapter_doc(
    surface: SurfaceId,
    handle: EditorHandle,
    book_id: String,
    doc_id: String,
    seed_content: Option<String>,
) {
    attach_body(surface, handle, book_id, doc_id, seed_content, BodyKind::Chapter);
}

/// Bind `surface` to body `doc_id` and attach its editor to the stored document, seeding
/// from `seed_content` if nothing is stored. Returns at once; the work is spawned.
fn attach_body(
    surface: SurfaceId,
    handle: EditorHandle,
    book_id: String,
    doc_id: String,
    seed_content: Option<String>,
    kind: BodyKind,
) {
    let claimed = claim_surface(surface, &doc_id);
    let Some(claim) = claim_on(surface, &doc_id).filter(|_| claimed) else {
        hold_read_only(surface, &handle);
        return;
    };
    // Nothing typed until the document is in the editor: it would be replaced with the text
    // under it. The attach opens the editor then ([`open_for_typing`]), and for good only
    // in a book that can be edited here. One without a binder (P7d) is read, not written:
    // its body document is attached all the same, so what this device holds is what is
    // shown, and text typed here in an earlier session is still delivered.
    handle.set_read_only(true);
    wait_for_text(surface, false);
    spawn(async move {
        let attached = attach_claimed(claim, &handle, &book_id, &doc_id, seed_content.as_deref(), kind).await;
        claim.attach_ended();
        // Also when it failed or attached nothing: the text on screen can be typed into, as
        // it always could, and the page says that it is not saved.
        open_for_typing(claim, &handle, &book_id);
        match attached {
            Ok(Some(sink)) => register_body_session(BodySession { doc_id, book_id, kind, claim, handle, sink }),
            Ok(None) if claim.stands() => {}
            Ok(None) => left_unattached(&doc_id, &book_id, false),
            Err(e) => {
                log::warn!("local-first: {doc_id}: {e}");
                if claim.stands() {
                    // No document behind this editor: what is typed into it goes nowhere,
                    // and the page must not call it saved.
                    set_seed_stall(surface, Some(NotAttached::NotOpened(e.to_string())));
                } else {
                    left_unattached(&doc_id, &book_id, false);
                }
            }
        }
    });
}

/// The pane of body `doc_id` moved on before its attach could register a session: it is a
/// closed body nobody registered, so nothing was told it closed. `typed`: text was typed
/// into it meanwhile, which is stored but counted nowhere. Count it, and deliver what the
/// body holds unsent (whether this attach's typing or an earlier delivery's that gave way
/// to it, [`ClosedCarry::Open`]).
fn left_unattached(doc_id: &str, book_id: &str, typed: bool) {
    // Not named by its note yet: the naming counts it and delivers it ([`body_now_named`]).
    if name_is_pending(doc_id) {
        return;
    }
    if typed {
        crate::sync::typed_uncounted(doc_id, book_id);
    }
    crate::sync::closed_body_left(doc_id, book_id);
}

// ── The open body document, for the sync engine ──────────────────────────────

/// Everything sync needs for the body document an editor currently holds: the live
/// editor (which owns the CRDT), and the sink whose generation must be re-pointed
/// after a remote change is merged in.
pub(crate) struct BodySession {
    pub doc_id: String,
    /// Body sync endpoints are book-scoped, so the attach carries the book through.
    pub book_id: String,
    kind: BodyKind,
    /// The surface (pane) whose editor this is, as it was bound for this session.
    claim: Claim,
    pub handle: EditorHandle,
    sink: Rc<OutboundSink>,
}

impl BodySession {
    /// The generation this session last stored its document as.
    pub(crate) fn generation(&self) -> Option<String> {
        self.sink.generation.borrow().clone()
    }
}

thread_local! {
    /// Each surface's session, one per surface exactly as there was one per kind.
    static SESSIONS: RefCell<HashMap<SurfaceId, BodySession>> = RefCell::new(HashMap::new());
}

/// Publish a freshly-attached body session, and offer it to the sync engine if the
/// book's structure names it (else [`name_pending`] does, once text is written into it).
fn register_body_session(session: BodySession) {
    let (claim, doc_id, book_id) = (session.claim, session.doc_id.clone(), session.book_id.clone());
    let typed = session.sink.typed.take();
    // Superseded while the attach (or an install) finished in the store: drop it rather
    // than overwrite the surface's current session, and see that what it stored is sent.
    if !claim.stands() {
        left_unattached(&doc_id, &book_id, typed);
        return;
    }
    SESSIONS.with(|s| s.borrow_mut().insert(claim.surface, session));
    // A body its node does not name yet syncs once it is named (`name_pending`); one
    // named meanwhile (its first text, or another device) has no entry left.
    if !name_is_pending(&doc_id) {
        // Typed before the engine held it: counted now, so it is sent even if this session
        // ends before its first exchange does.
        if typed {
            crate::sync::typed_uncounted(&doc_id, &book_id);
        }
        crate::sync::register_body(&doc_id, &book_id);
    }
}

// ── Bodiless notes: naming the body at the first text (phase P, P7b) ─────────
//
// A note whose node names no body opens on `note:{id}` without writing the project
// (opening never writes). The name is written when text is: at the first local edit
// (`OutboundSink::record`, deferred out of the editor's callback), or at the save if
// that has not happened. Until then nothing about the document is counted unsent,
// so naming it also marks it unsent (and born here, if this device named it), open or closed, and the closed-body
// delivery carries it if the editor has gone. Another writer naming it first (seen
// after a project merge, `recheck_pending_names`) marks it unsent too, but not born
// here: the two copies share no history, so the server refuses this one and the
// provenance path keeps its text as a rescued copy (see `body_now_named`). If it can no
// longer be named (the note was deleted, moved into a manuscript, or given another
// body before its text was named), the text is kept as a rescued copy and the editor
// held read-only: never left unmarked.

/// A body opened under the name its node will be given, waiting for its first text.
struct PendingName {
    book_id: String,
    node_id: String,
    /// Text has been written into it (a naming is scheduled or due).
    edited: bool,
}

thread_local! {
    /// By body document id.
    static PENDING_NAMES: RefCell<HashMap<String, PendingName>> = RefCell::new(HashMap::new());
}

pub(crate) fn name_is_pending(doc_id: &str) -> bool {
    PENDING_NAMES.with(|p| p.borrow().contains_key(doc_id))
}

/// Whether a waiting entry may still be written into: text is in it already, or an editor
/// holds its document (several notes can be open at once, one to a pane: P10c).
fn name_still_wanted(doc_id: &str, pending: &PendingName) -> bool {
    pending.edited || bound_anywhere(doc_id)
}

/// `doc_id` was opened for `node_id`, which does not name it yet. Drops waiting entries
/// nothing was written into whose note no pane shows any more.
fn expect_name(doc_id: &str, book_id: &str, node_id: &str) {
    PENDING_NAMES.with(|p| {
        let mut map = p.borrow_mut();
        map.retain(|doc, pending| doc == doc_id || name_still_wanted(doc, pending));
        // Reopened before a scheduled naming ran: keep what it knows.
        map.entry(doc_id.to_string()).or_insert_with(|| PendingName {
            book_id: book_id.to_string(),
            node_id: node_id.to_string(),
            edited: false,
        });
    });
}

/// Forget waiting entries nothing was written into (another document was opened where
/// theirs was).
fn drop_unwritten_names() {
    PENDING_NAMES.with(|p| p.borrow_mut().retain(|doc, pending| name_still_wanted(doc, pending)));
}

/// A local edit landed in `doc_id`: if it is waiting for its name, schedule the naming
/// (once), outside the editor's callback.
fn note_text_written(doc_id: &str) {
    let first = PENDING_NAMES.with(|p| {
        p.borrow_mut().get_mut(doc_id).is_some_and(|pending| !std::mem::replace(&mut pending.edited, true))
    });
    if first {
        let doc_id = doc_id.to_string();
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(0, move || name_pending(&doc_id));
        });
    }
}

/// The note save path: name `note_id`'s waiting body now if its first edit has not
/// (the save is about to write its link index, so there is text). `true` if its text
/// is stranded (kept as a rescued copy, not in the note), now or earlier this session.
pub(crate) fn name_pending_note(book_id: &str, note_id: &str) -> bool {
    let doc_id = format!("note:{note_id}");
    let waiting = PENDING_NAMES.with(|p| {
        p.borrow_mut().get_mut(&doc_id).is_some_and(|pending| {
            pending.edited = true;
            pending.book_id == book_id
        })
    });
    if waiting {
        name_pending(&doc_id);
    }
    is_stranded(&doc_id)
}

thread_local! {
    /// Bodies whose text was kept aside because it could not be named
    /// ([`strand_text`]); forgotten when the document is opened again.
    static STRANDED: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

fn is_stranded(doc_id: &str) -> bool {
    STRANDED.with(|s| s.borrow().contains(doc_id))
}

/// Give waiting `doc_id` its name on the open project, then sync it or keep it aside.
fn name_pending(doc_id: &str) {
    let Some(pending) = PENDING_NAMES.with(|p| p.borrow_mut().remove(doc_id)) else {
        return;
    };
    use crate::local_project::Naming;
    match crate::local_project::name_note_body(&pending.book_id, &pending.node_id, doc_id) {
        Naming::Named => body_now_named(doc_id, &pending.book_id, true, true),
        Naming::AlreadyNamed => body_now_named(doc_id, &pending.book_id, true, false),
        Naming::Stranded(why) => strand_text(doc_id, &why),
        // The project has not loaded here yet: wait again, for the next edit or save.
        Naming::NotYet => PENDING_NAMES.with(|p| {
            p.borrow_mut().insert(doc_id.to_string(), PendingName { edited: false, ..pending });
        }),
    }
}

/// What to do once a waiting body is named (by this device, or found named).
#[derive(Debug, PartialEq, Eq)]
enum AfterNaming {
    /// Mark it unsent/born here (`edited`), and register its open session.
    RegisterOpen,
    /// Mark it; its attach is still running and registers it when it lands.
    AttachRegisters,
    /// Mark it and deliver it headless: the editor has gone.
    DeliverClosed,
    /// Nothing written and nothing open: nothing to do.
    Nothing,
}

fn after_naming(open: bool, attaching: bool, edited: bool) -> AfterNaming {
    match (open, attaching, edited) {
        (true, _, _) => AfterNaming::RegisterOpen,
        (false, true, _) => AfterNaming::AttachRegisters,
        (false, false, true) => AfterNaming::DeliverClosed,
        (false, false, false) => AfterNaming::Nothing,
    }
}

/// `doc_id` is named on its node in `book_id`'s project now. Text written before the
/// name was counted nowhere, so mark it unsent (durable), then sync it: through the
/// open session, or headless if the editor has gone.
///
/// `named_here`: this device's change named it, so no other copy of the document can
/// exist yet and the server's copy will be built from this one: born here. Not when
/// another writer named it first (`AlreadyNamed`, or found by
/// [`recheck_pending_names`]): this device seeded its copy on its own (`<p></p>` under
/// its own client id), so it shares no history with a copy the other writer made. The
/// server refuses ours then (409), and the usual provenance path keeps this device's
/// text as a rescued copy when the note is next opened; never merged into theirs.
fn body_now_named(doc_id: &str, book_id: &str, edited: bool, named_here: bool) {
    if edited && named_here {
        BORN_HERE.with(|b| b.borrow_mut().insert(doc_id.to_string()));
        let born = doc_id.to_string();
        spawn(async move {
            if let Err(e) = mark_body_born_here(&born).await {
                log::warn!("local-first: {born}: could not record its origin: {e}");
            }
        });
    }
    if edited {
        crate::sync::mark_unsent(doc_id, book_id);
    }
    let open = with_body_session(doc_id, |_| ()).is_some();
    let attaching = !open && bound_anywhere(doc_id);
    match after_naming(open, attaching, edited) {
        AfterNaming::RegisterOpen => crate::sync::register_body(doc_id, book_id),
        AfterNaming::DeliverClosed => crate::sync::deliver_closed(doc_id, book_id),
        AfterNaming::AttachRegisters | AfterNaming::Nothing => {}
    }
}

/// `doc_id`'s text cannot be given its name: keep it as a rescued copy (the live
/// editor's state if it is open, else the stored one), hold the editor read-only so
/// nothing more is typed where it cannot be saved, and say so.
fn strand_text(doc_id: &str, why: &str) {
    log::warn!("local-first: {doc_id}: its text cannot be named ({why}); keeping it as a rescued copy");
    STRANDED.with(|s| s.borrow_mut().insert(doc_id.to_string()));
    let live = with_body_session(doc_id, |s| (s.claim.surface, s.handle.clone()));
    let snapshot = live.as_ref().and_then(|(_, handle)| handle.collab_snapshot());
    if let Some((surface, handle)) = &live {
        hold_read_only(*surface, handle);
    }
    let doc = doc_id.to_string();
    spawn(async move {
        let kept = match snapshot {
            Some(bytes) => preserve_local_bytes(&doc, &bytes).await,
            None => preserve_local_copy(&doc).await,
        };
        if let Err(e) = kept {
            log::warn!("local-first: {doc}: could not keep its text aside: {e}");
        }
    });
    crate::local_book::notice(crate::local_project::STRANDED_NOTICE);
}

thread_local! {
    /// Where [`announce_rescues`] lists them: `AppStore::rescued`, from startup on.
    static RESCUED: Cell<Option<Signal<Vec<(String, String)>>>> = const { Cell::new(None) };
}

/// The banner's list is `rescued`.
pub(crate) fn announce_rescues_in(rescued: Signal<Vec<(String, String)>>) {
    RESCUED.with(|r| r.set(Some(rescued)));
}

/// Re-list the rescued copies into the app's banner: at startup, and whenever one is kept
/// or dropped. A copy nothing announces is one the author does not know about.
///
/// Only the copies of the account signed in now, and those no account was recorded for
/// (kept by a build before P7d's review): a browser can be shared, and another account's
/// stored work is never shown ([`rescued_copies_of`]).
pub(crate) async fn announce_rescues() {
    let Some(rescued) = RESCUED.with(|r| r.get()) else { return };
    let account = crate::account::current();
    match rescued_copies_of(account.as_deref()).await {
        Ok(found) => rescued.set(found),
        Err(e) => log::warn!("local-first: could not re-list rescued copies: {e}"),
    }
}

/// After a project merge: a waiting body another device has named meanwhile is named.
/// Deferred, so it runs outside the sync engine's and the open book's borrows.
pub(crate) fn recheck_pending_names() {
    if PENDING_NAMES.with(|p| p.borrow().is_empty()) {
        return;
    }
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, || {
            let waiting: Vec<(String, String, String)> = PENDING_NAMES.with(|p| {
                p.borrow()
                    .iter()
                    .map(|(doc, w)| (doc.clone(), w.book_id.clone(), w.node_id.clone()))
                    .collect()
            });
            for (doc_id, book_id, node_id) in waiting {
                let named = crate::local_book::with_open_project(&book_id, |p| {
                    p.tree().record(&node_id).and_then(|r| r.body.clone())
                })
                .flatten();
                if named.as_deref() == Some(doc_id.as_str())
                    && let Some(pending) = PENDING_NAMES.with(|p| p.borrow_mut().remove(&doc_id))
                {
                    log::info!("local-first: {doc_id}: named on another device; syncing it");
                    body_now_named(&doc_id, &book_id, pending.edited, false);
                }
            }
        });
    });
}

/// Run `f` against the open body session for `doc_id`, or `None` if that document is
/// no longer the one its surface holds (the author moved on).
pub(crate) fn with_body_session<R>(doc_id: &str, f: impl FnOnce(&BodySession) -> R) -> Option<R> {
    // The one surface holding this document (one at most: `claim_surface`), and only while
    // the claim its session was made under stands: a session stays listed until its
    // surface's next one replaces it, its editor long detached from it.
    SESSIONS.with(|s| {
        s.borrow()
            .values()
            .find(|session| session.doc_id == doc_id && session.claim.stands())
            .map(f)
    })
}

// ── Provenance (design §D8) ──────────────────────────────────────────────────
//
// A body doc seeded locally from REST and the server's canonical copy of the same
// chapter share **no history** — both were built independently from the same git
// content. Automerge merges them by concatenation, not deduplication, so the author
// would see their chapter twice. A doc is therefore marked once it provably shares
// history with the server's (we adopted theirs, or they adopted ours), and only then
// may the sync protocol run against it.

fn origin_key(doc_id: &str) -> String {
    format!("{doc_id}/origin")
}

/// Whether this body doc shares history with the server's canonical copy.
pub(crate) async fn body_shares_server_history(doc_id: &str) -> StorageResult<bool> {
    if BORN_HERE.with(|b| b.borrow().contains(doc_id)) {
        return Ok(true);
    }
    let backend = backend().await?;
    Ok(backend.get(&origin_key(doc_id)).await?.as_deref() == Some(b"synced"))
}

thread_local! {
    /// Bodies whose ids were minted on this device this session ([`mark_body_born_here`]).
    static BORN_HERE: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// A body whose id was just minted on this device (a chapter or note made locally in a
/// project-backed book, phase P): no copy exists anywhere else, so the server's copy,
/// whenever there is one, is built from this device's pushes and shares its history by
/// construction. Recorded in memory at once and in the store once the one-time body
/// recovery sweep has run (that sweep deletes every `chapter:`/`note:` key, this marker
/// included, so writing it earlier would not survive the session's first body open).
pub(crate) async fn mark_body_born_here(doc_id: &str) -> StorageResult<()> {
    BORN_HERE.with(|b| b.borrow_mut().insert(doc_id.to_string()));
    let backend = backend().await?;
    body_docs_swept(&backend).await?;
    backend.put(&origin_key(doc_id), b"synced").await
}

/// Record that this body doc now shares history with the server's.
pub(crate) async fn mark_body_shares_server_history(doc_id: &str) -> StorageResult<()> {
    let backend = backend().await?;
    backend.put(&origin_key(doc_id), b"synced").await
}

// ── The seed (design §D8) ────────────────────────────────────────────────────
//
// A body seeded here from the server's text (REST) keeps the document it was seeded with,
// `{doc_id}/seed`, until it is known to share history with the server's: its first exchange
// answered, or the server's copy installed in its place. What the author typed in between
// is the difference between the seed and the document, and that difference is what is
// carried onto the server's copy when it replaces ours (`crate::body_carry`), rather than
// keeping the typing aside where it never reaches the server. Metadata, not a generation,
// so compaction leaves it alone.

fn seed_key(doc_id: &str) -> String {
    format!("{doc_id}/seed")
}

thread_local! {
    /// Bodies whose seed this tab has already let go of, so an exchange does not delete it
    /// again every time. Only that: a seed is always read from the store
    /// ([`read_seed_in`]), since another tab may have seeded the body again since.
    ///
    /// Where the copy is replaced (an install, a closed body's carry) the seed is deleted
    /// inside that locked step ([`drop_seed_in`]). Elsewhere ([`forget_seed`]: an exchange
    /// answered, a delivery accepted, a body the server holds no copy of) the delete is
    /// spawned, outside any lock, and may come late, fail, or lose to another tab's seeding.
    /// That is harmless: every copy those paths leave already shares the server's history,
    /// and such a copy is never carried ([`crate::body_carry::Carry::Related`]); a seed left
    /// behind only waits for the next delete.
    static SEED_GONE: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// The document body `doc_id` was seeded with here, if it has not yet been let go of.
async fn read_seed_in(backend: &Rc<dyn Store>, doc_id: &str) -> StorageResult<Option<Vec<u8>>> {
    backend.get(&seed_key(doc_id)).await
}

/// Let go of `doc_id`'s seed now, inside the step that installed the server's copy (or
/// found ours already shares its history), so no other tab reads it after that step. A
/// failure is logged and left: a stale seed carries nothing (see [`SEED_GONE`]).
async fn drop_seed_in(backend: &Rc<dyn Store>, doc_id: &str) {
    SEED_GONE.with(|s| s.borrow_mut().insert(doc_id.to_string()));
    if let Err(e) = backend.delete(&seed_key(doc_id)).await {
        log::warn!("local-first: {doc_id}: could not let go of its seed: {e}");
    }
}

/// Whether body `doc_id` still has the document it was seeded with here (an unreadable
/// store counts as none).
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn has_seed(doc_id: &str) -> bool {
    match backend().await {
        Ok(backend) => read_seed_in(&backend, doc_id).await.ok().flatten().is_some(),
        Err(_) => false,
    }
}

/// Record the document body `doc_id` was seeded with from the server's text. Not for a
/// body made on this device: no other copy exists, so there is nothing to carry onto.
pub(crate) async fn record_seed_in(backend: &Rc<dyn Store>, doc_id: &str, snapshot: &[u8]) -> StorageResult<()> {
    if BORN_HERE.with(|b| b.borrow().contains(doc_id)) {
        return Ok(());
    }
    SEED_GONE.with(|s| s.borrow_mut().remove(doc_id));
    backend.put(&seed_key(doc_id), snapshot).await
}

/// Body `doc_id` now shares history with the server's copy (an exchange of it was answered,
/// or the server's copy was installed): its seed has nothing more to say. Once a session.
pub(crate) fn forget_seed(doc_id: &str) {
    if !SEED_GONE.with(|s| s.borrow_mut().insert(doc_id.to_string())) {
        return;
    }
    let doc_id = doc_id.to_string();
    spawn(async move {
        let result = async { backend().await?.delete(&seed_key(&doc_id)).await }.await;
        if let Err(e) = result {
            log::warn!("local-first: {doc_id}: could not let go of its seed: {e}");
        }
    });
}

/// What to install in place of this device's copy of a body when the server's copy
/// (`canonical`) replaces it, decided with the document it was seeded with.
#[derive(Debug)]
enum Planned {
    /// The server's copy with this device's edits carried onto it.
    Carried(Vec<u8>),
    /// The server's copy as it is: this device's copy holds no edit of its own.
    Canonical,
    /// This device's copy already shares the server's history: nothing to carry, and
    /// nothing to replace; an exchange merges them.
    Related,
}

/// The copy of this device's to carry: the editor's (only if it holds all the stored one
/// does), else the stored one.
fn ours_of(stored: Option<&PersistedDoc>, live: Option<&[u8]>, doc_id: &str) -> Option<Vec<u8>> {
    Some(match (live, stored) {
        (Some(live), Some(stored)) => {
            // Another tab's work in the stored copy and not in this editor would be lost.
            let shown = PersistedDoc { snapshot: live.to_vec(), deltas: Vec::new() };
            if crate::sync::body_covers(&shown, stored) != Some(true) {
                log::info!("local-first: {doc_id}: the stored copy holds work the editor's lacks; not carried");
                return None;
            }
            live.to_vec()
        }
        (Some(live), None) => live.to_vec(),
        (None, Some(stored)) => crate::sync::body_whole(stored)?,
        (None, None) => return None,
    })
}

/// [`Planned`] for `ours` against `canonical`, given `seed`.
fn plan(seed: &[u8], ours: &[u8], canonical: &[u8], doc_id: &str) -> Option<Planned> {
    match crate::body_carry::carry(seed, ours, canonical) {
        crate::body_carry::Carry::Carried(bytes) => Some(Planned::Carried(bytes)),
        crate::body_carry::Carry::Nothing => Some(Planned::Canonical),
        crate::body_carry::Carry::Related => Some(Planned::Related),
        crate::body_carry::Carry::Cannot(why) => {
            log::info!("local-first: {doc_id}: not carried onto the server's copy: {why}");
            None
        }
    }
}

// ── Document identity (lineage + epoch) ──────────────────────────────────────
//
// What the server reports beside a canonical document. Stored beside ours so the next
// conflict can be classified rather than guessed at: same lineage means the same
// chapter rebuilt (reconcilable), a different lineage means a different document
// (not reconcilable by anything but a person). Safe to keep here now that the
// generation sweep leaves a document's metadata alone.

fn lineage_key(doc_id: &str) -> String {
    format!("{doc_id}/lineage")
}
fn epoch_key(doc_id: &str) -> String {
    format!("{doc_id}/epoch")
}

/// The identity this device last learned for `doc_id`.
pub(crate) async fn local_identity(doc_id: &str) -> StorageResult<(Option<String>, u64)> {
    let backend = backend().await?;
    let lineage = backend
        .get(&lineage_key(doc_id))
        .await?
        .and_then(|b| String::from_utf8(b).ok());
    let epoch = backend
        .get(&epoch_key(doc_id))
        .await?
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((lineage, epoch))
}

/// Record the identity of the canonical document this device has just adopted.
pub(crate) async fn record_identity(
    doc_id: &str,
    lineage: Option<&str>,
    epoch: u64,
) -> StorageResult<()> {
    let backend = backend().await?;
    if let Some(lineage) = lineage {
        backend.put(&lineage_key(doc_id), lineage.as_bytes()).await?;
    }
    backend
        .put(&epoch_key(doc_id), epoch.to_string().as_bytes())
        .await
}

// ── Rescue copies ────────────────────────────────────────────────────────────
//
// Installing the server's document over ours is the §D8 resolution, and it was
// justified by an assumption that stopped holding at cutover: that everything we
// hold also reached git, so replacing our copy costs history and not content. Under
// cutover, sync is the *only* path an edit takes to the server, so a device that has
// been writing holds text no other copy has — and on 2026-08-29 that text was
// discarded to resolve a lineage conflict, silently.
//
// Until lineage reconciliation lands (`docs/one-writer-and-lineage.md` §4), the rule
// here is simply: never overwrite a local document without keeping what it held.
// Rescue keys live *outside* the doc prefix, so `DocStore::sweep_except` cannot
// collect them, and they are numbered rather than timestamped because there is no
// cross-platform clock on this side (`Date::now()` panics off-wasm).

const RESCUE_PREFIX: &str = "_rescue/";

fn rescue_prefix(doc_id: &str) -> String {
    format!("{RESCUE_PREFIX}{doc_id}/")
}

/// The next unused `rNNNN` slot for this doc, so repeated rescues accumulate rather
/// than overwrite each other.
async fn next_rescue_slot(backend: &Rc<dyn Store>, doc_id: &str) -> StorageResult<String> {
    let prefix = rescue_prefix(doc_id);
    let mut highest = 0u32;
    for key in backend.list(&prefix).await? {
        let Some(rest) = key.strip_prefix(&prefix) else {
            continue;
        };
        let slot = rest.split('/').next().unwrap_or_default();
        if let Some(n) = slot.strip_prefix('r').and_then(|n| n.parse::<u32>().ok()) {
            highest = highest.max(n);
        }
    }
    Ok(format!("r{:04}", highest + 1))
}

/// Copy the stored document aside before something replaces it.
///
/// Preserves the live generation exactly as persisted — base snapshot plus every
/// delta in order — rather than a materialization, so nothing depends on the text
/// projection being correct at rescue time. `Ok(false)` means there was nothing
/// durable to keep. The banner says so at once.
pub(crate) async fn preserve_local_copy(doc_id: &str) -> StorageResult<bool> {
    let backend = backend().await?;
    let kept = preserve_local_copy_in(&backend, doc_id).await?;
    if kept {
        announce_rescues().await;
    }
    Ok(kept)
}

/// [`preserve_local_copy`] against an explicit backend.
pub(crate) async fn preserve_local_copy_in(
    backend: &Rc<dyn Store>,
    doc_id: &str,
) -> StorageResult<bool> {
    rescue_locked(doc_id, preserve_local_copy_unlocked(backend, doc_id)).await
}

/// Run a rescue of `doc_id` while no other tab rescues it: a slot is picked by listing
/// the taken ones ([`next_rescue_slot`]), so two tabs picking at once would pick the same
/// one and one copy would be written over. Its own lock, never the document's: a rescue
/// runs inside a publish that holds that one (and takes no other lock itself).
async fn rescue_locked<T>(doc_id: &str, step: impl Future<Output = T>) -> T {
    crate::doc_lock::locked(&format!("_rescue/{doc_id}"), step).await
}

async fn preserve_local_copy_unlocked(backend: &Rc<dyn Store>, doc_id: &str) -> StorageResult<bool> {
    let store = DocStore::with_backend(backend.clone(), doc_id);
    match store.load_whole().await? {
        Stored::Whole(doc) => keep_stored_copy(backend, doc_id, &doc).await,
        Stored::Absent => Ok(false),
        Stored::Torn => match store.load_remains().await? {
            Some(doc) => write_rescue(backend, doc_id, &doc, &beside(&store).await?).await,
            None => Ok(false),
        },
    }
}

/// Keep what is stored of `store`'s document as it is, byte for byte, because it does not
/// open here (a build newer than this one wrote it, or it is damaged) and is about to be
/// written over: a rescued copy, which a build that can read it shows. Beside the snapshot
/// and the deltas it holds what the document was stored with ([`beside`]), and the banner
/// says it cannot be shown ([`rescue_does_not_open`]). `refused`: edits to it that the store
/// has not taken.
///
/// `Ok(false)`: nothing to keep. Nothing in it is unsent and it shares the server's history,
/// so the server has it all; or not a byte of it is there. A copy kept before is not kept
/// twice. An error means it is not kept, and **the caller must leave what is stored alone**.
///
/// The caller holds the document's lock, and announces what was kept.
pub(crate) async fn keep_unopened(store: &DocStore, refused: &[Vec<u8>]) -> StorageResult<bool> {
    let (backend, doc_id) = (&store.backend, store.doc_id());
    if refused.is_empty() && server_has_all(store).await? {
        log::warn!("local-first: {doc_id}: the stored copy does not open here; the server has all of it");
        return Ok(false);
    }
    let found = match store.load_whole().await? {
        Stored::Whole(doc) => Some(doc),
        Stored::Absent => None,
        Stored::Torn => store.load_remains().await?,
    };
    let Some(mut doc) = found else { return Ok(false) };
    doc.deltas.extend(refused.iter().cloned());
    let with = beside(store).await?;
    rescue_locked(doc_id, write_rescue(backend, doc_id, &doc, &with)).await
}

/// Whether the server holds all of what is stored for `store`'s document, as far as can be
/// told without reading it: it shares the server's history, and nothing in it is marked
/// unsent. (A project is never made on a device, so it always shares it.)
async fn server_has_all(store: &DocStore) -> StorageResult<bool> {
    let (backend, doc_id) = (&store.backend, store.doc_id());
    let shares =
        doc_id.starts_with("project:") || backend.get(&origin_key(doc_id)).await?.as_deref() == Some(b"synced");
    let unsent = crate::sync::label_has_unsent(doc_id)
        || name_is_pending(doc_id)
        || backend.get(&unsent_key(doc_id)).await?.is_some();
    Ok(shares && !unsent)
}

/// What a rescue of a document that does not open here records beside its bytes, each under
/// its own name: which generation and line it was, what it was seeded with, whose history it
/// shares and the book its unsent edits are for. Read by nothing yet: for a build that can
/// open it, or a person.
async fn beside(store: &DocStore) -> StorageResult<Vec<(&'static str, Vec<u8>)>> {
    let doc_id = store.doc_id();
    let mut found = vec![(UNOPENED, b"1".to_vec())];
    for (name, key) in [
        ("generation", store.manifest_key()),
        ("line", store.line_key()),
        ("seed", seed_key(doc_id)),
        ("origin", origin_key(doc_id)),
        ("lineage", lineage_key(doc_id)),
        ("epoch", epoch_key(doc_id)),
        ("unsent", unsent_key(doc_id)),
    ] {
        if let Some(bytes) = store.backend.get(&key).await? {
            found.push((name, bytes));
        }
    }
    Ok(found)
}

/// Beside a rescue whose document did not open in the build that kept it.
const UNOPENED: &str = "unopened";

/// [`keep_unopened`] for edits whose document is not here at all (`doc` holds what there is).
pub(crate) async fn keep_homeless(backend: &Rc<dyn Store>, doc_id: &str, doc: &PersistedDoc) -> StorageResult<bool> {
    rescue_locked(doc_id, write_rescue(backend, doc_id, doc, &[(UNOPENED, b"1".to_vec())])).await
}

/// What [`keep_beside`] did with this device's copies of a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeptBeside {
    /// At least one copy was kept as a rescued copy.
    Kept,
    /// There was a copy, and it held nothing the server's lacks: nothing kept.
    NothingNew,
    /// There was no copy to keep.
    NoCopy,
}

/// Keep this device's copies of body `doc_id`, the stored one and the editor's, before the
/// server's `canonical` copy takes their place. A copy is kept only if it holds something
/// the server's lacks ([`body_adds_nothing`]); `unsent` is whether the body carried an edit
/// the server has not confirmed when the caller looked (its stored marker included).
///
/// The editor's copy is taken by `live` **after** the stored copy has been read and decided,
/// and decided at once, with this session's unsent mark read again: when it is not kept,
/// nothing is awaited between that snapshot and this function's return, so a caller that
/// installs the server's copy right after (`install_server_body`) loses no keystroke typed
/// while the store was being read. The editor's copy is left out too when the stored one
/// holds all of it. A kept copy logs itself; the caller says when a copy was left out
/// ([`KeptBeside::NothingNew`]).
pub(crate) async fn keep_beside(
    backend: &Rc<dyn Store>,
    doc_id: &str,
    live: impl FnOnce() -> Option<Vec<u8>>,
    canonical: &[u8],
    unsent: bool,
) -> StorageResult<KeptBeside> {
    let canonical = PersistedDoc { snapshot: canonical.to_vec(), deltas: Vec::new() };
    let mut kept = false;
    let mut nothing_new = false;
    let mut torn = false;
    let stored = rescue_locked(doc_id, async {
        let store = DocStore::with_backend(backend.clone(), doc_id);
        let stored = match store.load_whole().await? {
            Stored::Whole(doc) => Some(doc),
            Stored::Absent => None,
            Stored::Torn => {
                torn = true;
                None
            }
        };
        if let Some(doc) = &stored {
            let unsent = unsent || crate::sync::label_has_unsent(doc_id);
            // A copy the one installed holds whole (another tab's, which it was built on)
            // has nothing to lose.
            if crate::sync::body_covers(&canonical, doc) == Some(true) || body_adds_nothing(doc, &canonical, unsent) {
                nothing_new = true;
            } else {
                kept |= keep_stored_copy(backend, doc_id, doc).await?;
            }
        }
        Ok::<_, rinch_storage::StorageError>(stored)
    })
    .await?;
    if torn {
        kept |= keep_unopened(&DocStore::with_backend(backend.clone(), doc_id), &[]).await?;
    }
    // From here to the return, nothing is awaited unless the editor's copy is kept. The
    // unsent mark is read with the snapshot: an edit in it was counted by then.
    let live = live();
    let unsent = unsent || crate::sync::label_has_unsent(doc_id);
    if let Some(live) = live {
        let live = PersistedDoc { snapshot: live, deltas: Vec::new() };
        let held = stored.as_ref().is_some_and(|s| crate::sync::body_covers(s, &live) == Some(true))
            || crate::sync::body_covers(&canonical, &live) == Some(true);
        if !held {
            if body_adds_nothing(&live, &canonical, unsent) {
                nothing_new = true;
            } else {
                kept |= rescue_holds(backend, doc_id, &live.snapshot).await?
                    || preserve_local_bytes_in(backend, doc_id, &live.snapshot).await?;
            }
        }
    }
    Ok(if kept {
        KeptBeside::Kept
    } else if nothing_new {
        KeptBeside::NothingNew
    } else {
        KeptBeside::NoCopy
    })
}

/// The copy a tab holds open (`ours`) that another tab has replaced with `stored`, if it is
/// to be kept: only when it holds something the stored one lacks ([`body_adds_nothing`],
/// read strictly, kept on any doubt). For [`adopt_moved_line`].
fn tab_copy_to_keep(ours: Option<Vec<u8>>, stored: &PersistedDoc, unsent: bool) -> Option<Vec<u8>> {
    let ours = ours?;
    let copy = PersistedDoc { snapshot: ours, deltas: Vec::new() };
    (!body_adds_nothing(&copy, stored, unsent)).then_some(copy.snapshot)
}

/// Whether body `doc_id` carries an edit the server has not confirmed, this session's or
/// one stored from an earlier one. An unreadable marker counts as one.
async fn body_unsent(doc_id: &str) -> bool {
    crate::sync::label_has_unsent(doc_id) || is_unsent(doc_id).await.unwrap_or(true)
}

/// Write `doc`, the stored generation of `doc_id`, into the next rescue slot.
async fn keep_stored_copy(backend: &Rc<dyn Store>, doc_id: &str, doc: &PersistedDoc) -> StorageResult<bool> {
    write_rescue(backend, doc_id, doc, &[]).await
}

/// Write `doc`, and `beside` it whatever else is to be kept (name, bytes), into the next
/// rescue slot; not again if this account has a copy of exactly that (a replacement tried
/// again after it failed). All or nothing: what a failed write left is taken away, so trying
/// again on a full store does not fill it further. Under the rescue lock.
async fn write_rescue(
    backend: &Rc<dyn Store>,
    doc_id: &str,
    doc: &PersistedDoc,
    beside: &[(&str, Vec<u8>)],
) -> StorageResult<bool> {
    if rescue_is(backend, doc_id, doc).await? {
        log::info!("local-first: {doc_id}: this copy is kept already");
        return Ok(true);
    }
    let slot = next_rescue_slot(backend, doc_id).await?;
    let base = format!("{}{slot}", rescue_prefix(doc_id));
    let written = async {
        for (seq, delta) in doc.deltas.iter().enumerate() {
            backend
                .put(&format!("{base}/delta/{seq:010}"), delta)
                .await?;
        }
        for (name, bytes) in beside {
            backend.put(&format!("{base}/{name}"), bytes).await?;
        }
        tag_rescue(backend, doc_id, &base).await?;
        // Written last: the snapshot's presence is what marks the rescue complete.
        backend.put(&format!("{base}/snapshot"), &doc.snapshot).await
    };
    if let Err(e) = written.await {
        for key in backend.list(&format!("{base}/")).await.unwrap_or_default() {
            let _ = backend.delete(&key).await;
        }
        return Err(e);
    }
    log::warn!(
        "local-first: {doc_id}: kept a copy of this device's document as {slot} \
         ({} delta(s)) before replacing it",
        doc.deltas.len()
    );
    Ok(true)
}

/// Whether this device's copy of a body (`ours`) holds nothing that the server's
/// `canonical` copy lacks, judged by content, as [`adds_nothing`] is for the structure
/// documents: it reads back exactly as the server's (marks included), or it has no content
/// at all (empty paragraphs only) and carries no unsent edit (`unsent`: an author who
/// deleted everything here wrote something).
///
/// A device that opens a body it has never held seeds its editor from the server's text
/// (REST) as a document of its own, which shares no history with the server's, so the first
/// exchange is answered 409 and the server's copy is installed in its place. A copy that was
/// only opened, never written, is the server's own text (or nothing): keeping it would
/// announce "work that never reached the server" that is not there.
///
/// Our copy is read strictly ([`read_body_strictly`]): a piece that does not decode or
/// apply, or one waiting on a missing dependency, means it does not read back, and it is
/// kept. The server's is read as an editor opening it would show it ([`read_body_as_shown`]). Anything else that differs (an edit, a paragraph the server lacks, a change of
/// mark) is kept too: the test errs towards keeping.
pub(crate) fn body_adds_nothing(ours: &PersistedDoc, canonical: &PersistedDoc, unsent: bool) -> bool {
    let Some(ours) = read_body_strictly(ours) else {
        return false;
    };
    if !unsent && !has_content(&ours) {
        return true;
    }
    read_body_as_shown(canonical).is_some_and(|theirs| theirs == ours)
}

/// The server's (or the other tab's) copy as an editor opening it would show it: read as
/// the install reads it, so a piece of it waiting on a missing update does not make every
/// copy of ours differ from it (strictness is for our copy, which is what could be lost).
fn read_body_as_shown(doc: &PersistedDoc) -> Option<serde_json::Value> {
    serde_json::from_str(&project_rescue(doc)?).ok()
}

/// A body (snapshot and deltas) as its `DocNode` JSON, or `None` unless every piece reads:
/// unlike [`project_rescue`], which hands back the text up to the first piece that does not
/// integrate, nothing is skipped.
fn read_body_strictly(doc: &PersistedDoc) -> Option<serde_json::Value> {
    let whole = crate::sync::body_whole(doc)?;
    let json = project_rescue(&PersistedDoc { snapshot: whole, deltas: Vec::new() })?;
    serde_json::from_str(&json).ok()
}

/// Whether a projected body (`DocNode` JSON) holds anything but empty paragraphs: text
/// other than whitespace, or any other node (a heading, an image, a rule…).
fn has_content(doc: &serde_json::Value) -> bool {
    let blocks = doc.get("content").and_then(|c| c.as_array()).map(Vec::as_slice).unwrap_or(&[]);
    blocks.iter().any(|block| {
        if block.get("type").and_then(|t| t.as_str()) != Some("paragraph") {
            return true;
        }
        let inline = block.get("content").and_then(|c| c.as_array()).map(Vec::as_slice).unwrap_or(&[]);
        inline.iter().any(|node| {
            node.get("type").and_then(|t| t.as_str()) != Some("text")
                || node.get("text").and_then(|t| t.as_str()).is_some_and(|t| !t.trim().is_empty())
        })
    })
}

/// Whether `ours` holds nothing that `canonical` lacks, judged by content: the two
/// documents read back as the same value.
///
/// A structure document is built locally from the REST lists the first time a book is
/// opened on a device, so before its first sync it descends from nothing the server
/// holds — and the server's 409 replaces it. When what this device built reads back
/// identically to what the server holds, the replacement loses nothing and there is no
/// unsent work to announce. Anything else — an edit, a chapter the server has never
/// heard of, even a stray field — keeps the copy: the test errs towards keeping.
pub(crate) fn adds_nothing(ours: &automerge::AutoCommit, canonical: &automerge::AutoCommit) -> bool {
    use automerge::{ROOT, ReadDoc};
    match (ours.hydrate(ROOT, None), canonical.hydrate(ROOT, None)) {
        (Ok(a), Ok(b)) => plain(&a) == plain(&b),
        _ => false,
    }
}

/// A document's visible content as plain JSON, without the CRDT bookkeeping
/// (`conflict` flags, marks) that differs between two independently built copies of
/// the same content.
fn plain(value: &automerge::hydrate::Value) -> serde_json::Value {
    use automerge::hydrate::Value;
    match value {
        Value::Map(map) => serde_json::Value::Object(
            map.iter().map(|(k, v)| (k.clone(), plain(&v.value))).collect(),
        ),
        Value::List(list) => serde_json::Value::Array(list.iter().map(|v| plain(&v.value)).collect()),
        // Scalars (and text) compare by their debug form: exact, and tagged by type.
        other => serde_json::Value::String(format!("{other:?}")),
    }
}

/// Keep `bytes` — an already-materialized document a caller holds in memory — aside
/// under the same scheme. Used by the structure documents, which replace an in-memory
/// `AutoCommit` rather than a stored generation. The banner says so at once.
pub(crate) async fn preserve_local_bytes(doc_id: &str, bytes: &[u8]) -> StorageResult<bool> {
    let backend = backend().await?;
    let kept = preserve_local_bytes_in(&backend, doc_id, bytes).await?;
    if kept {
        announce_rescues().await;
    }
    Ok(kept)
}

/// [`preserve_local_bytes`] against an explicit backend.
pub(crate) async fn preserve_local_bytes_in(
    backend: &Rc<dyn Store>,
    doc_id: &str,
    bytes: &[u8],
) -> StorageResult<bool> {
    if bytes.is_empty() {
        return Ok(false);
    }
    rescue_locked(doc_id, async {
        let slot = next_rescue_slot(backend, doc_id).await?;
        let base = format!("{}{slot}", rescue_prefix(doc_id));
        tag_rescue(backend, doc_id, &base).await?;
        backend.put(&format!("{base}/snapshot"), bytes).await?;
        log::warn!("local-first: {doc_id}: kept a copy of this device's document as {slot}");
        Ok(true)
    })
    .await
}

/// Whether a rescued copy of `doc_id` kept for this account is exactly `bytes`.
async fn rescue_holds(backend: &Rc<dyn Store>, doc_id: &str, bytes: &[u8]) -> StorageResult<bool> {
    rescue_is(backend, doc_id, &PersistedDoc { snapshot: bytes.to_vec(), deltas: Vec::new() }).await
}

/// Whether a rescued copy of `doc_id` kept for this account is exactly `doc`.
async fn rescue_is(backend: &Rc<dyn Store>, doc_id: &str, doc: &PersistedDoc) -> StorageResult<bool> {
    let account = crate::account::current();
    for (of, slot) in rescued_copies_in(backend).await? {
        if of != doc_id {
            continue;
        }
        let whose = backend.get(&rescue_account_key(&format!("{}{slot}", rescue_prefix(doc_id)))).await?;
        if whose.as_deref() == account.as_deref().map(str::as_bytes)
            && let Some(copy) = read_rescued_copy_in(backend, doc_id, &slot).await?
            && copy.deltas == doc.deltas
            && copy.snapshot == doc.snapshot
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where a rescue records the account it was kept for (signed in when it was kept).
fn rescue_account_key(base: &str) -> String {
    format!("{base}/account")
}

/// Where a rescued body records the title its chapter or note had when it was kept.
fn rescue_title_key(base: &str) -> String {
    format!("{base}/title")
}

/// Record, beside the rescue of `doc_id` at `base`, the account signed in now, and the
/// title of the chapter or note the body is (the banner names it after a reload too). Before
/// the snapshot that completes the rescue, so a complete one always says whose it is (when
/// anyone's).
async fn tag_rescue(backend: &Rc<dyn Store>, doc_id: &str, base: &str) -> StorageResult<()> {
    if let Some(account) = crate::account::current() {
        backend.put(&rescue_account_key(base), account.as_bytes()).await?;
    }
    if let Some(title) = crate::local_book::title_of_body(doc_id) {
        backend.put(&rescue_title_key(base), title.as_bytes()).await?;
    }
    Ok(())
}

thread_local! {
    /// The titles the listed rescues recorded, by `(doc_id, slot)` ([`rescue_title`]).
    static RESCUE_TITLES: RefCell<HashMap<(String, String), String>> = RefCell::new(HashMap::new());
    /// The listed rescues that do not open in this build either ([`rescue_does_not_open`]).
    static RESCUES_UNOPENED: RefCell<std::collections::HashSet<(String, String)>> = RefCell::default();
}

/// Whether this rescued copy was kept because its document did not open here
/// ([`keep_unopened`]), and still does not, or not to its end: the banner and the viewer say
/// that, not that it is work to copy out (it is listed: [`announce_rescues`]).
pub(crate) fn rescue_does_not_open(doc_id: &str, slot: &str) -> bool {
    RESCUES_UNOPENED.with(|r| r.borrow().contains(&(doc_id.to_string(), slot.to_string())))
}

/// Whether rescued `doc` of `doc_id` reads here to its last byte.
fn rescue_reads(doc_id: &str, doc: &PersistedDoc) -> bool {
    if doc_id.starts_with("project:") || doc_id.starts_with("book:") {
        return crate::stored_merge::load_stored(doc).is_some() && structure_listing(doc).is_some();
    }
    read_body_strictly(doc).is_some()
}

/// The title the chapter or note had when this rescued copy of its body was kept, if it
/// recorded one (it is listed: [`announce_rescues`]).
pub(crate) fn rescue_title(doc_id: &str, slot: &str) -> Option<String> {
    RESCUE_TITLES.with(|t| t.borrow().get(&(doc_id.to_string(), slot.to_string())).cloned())
}

/// The rescued copies `account` may see (`None`: nobody is signed in): its own, and those
/// no account was recorded for. A copy of another account's book list (`user:{id}`) is that
/// account's whatever was recorded.
pub(crate) async fn rescued_copies_of(account: Option<&str>) -> StorageResult<Vec<(String, String)>> {
    let backend = backend().await?;
    rescued_copies_of_in(&backend, account).await
}

/// [`rescued_copies_of`] against an explicit backend.
pub(crate) async fn rescued_copies_of_in(
    backend: &Rc<dyn Store>,
    account: Option<&str>,
) -> StorageResult<Vec<(String, String)>> {
    let mut shown = Vec::new();
    for (doc_id, slot) in rescued_copies_in(backend).await? {
        if let Some(owner) = doc_id.strip_prefix("user:")
            && Some(owner) != account
        {
            continue;
        }
        let base = format!("{}{slot}", rescue_prefix(&doc_id));
        let kept_for = backend.get(&rescue_account_key(&base)).await?;
        if let Some(owner) = kept_for
            && Some(String::from_utf8_lossy(&owner).as_ref()) != account
        {
            continue;
        }
        if let Some(title) = backend.get(&rescue_title_key(&base)).await? {
            let title = String::from_utf8_lossy(&title).into_owned();
            RESCUE_TITLES.with(|t| t.borrow_mut().insert((doc_id.clone(), slot.clone()), title));
        }
        let unopened = backend.get(&format!("{base}/{UNOPENED}")).await?.is_some()
            && !read_rescued_copy_in(backend, &doc_id, &slot).await?.is_some_and(|doc| rescue_reads(&doc_id, &doc));
        RESCUES_UNOPENED.with(|r| {
            let entry = (doc_id.clone(), slot.clone());
            if unopened { r.borrow_mut().insert(entry) } else { r.borrow_mut().remove(&entry) }
        });
        shown.push((doc_id, slot));
    }
    Ok(shown)
}

/// Every rescued copy on this device, as `(doc_id, slot)` pairs, whoever kept it.
///
/// The surface a "this device held work the server never saw" indicator reads; also
/// the thing that makes a rescue recoverable rather than merely stored.
pub async fn rescued_copies() -> StorageResult<Vec<(String, String)>> {
    let backend = backend().await?;
    rescued_copies_in(&backend).await
}

/// [`rescued_copies`] against an explicit backend.
pub(crate) async fn rescued_copies_in(
    backend: &Rc<dyn Store>,
) -> StorageResult<Vec<(String, String)>> {
    let mut found = Vec::new();
    for key in backend.list(RESCUE_PREFIX).await? {
        let Some(rest) = key.strip_prefix(RESCUE_PREFIX) else {
            continue;
        };
        // `{doc_id}/{slot}/snapshot` — only a complete rescue carries a snapshot.
        let Some(base) = rest.strip_suffix("/snapshot") else {
            continue;
        };
        if let Some((doc_id, slot)) = base.rsplit_once('/') {
            found.push((doc_id.to_string(), slot.to_string()));
        }
    }
    found.sort();
    Ok(found)
}

/// Materialize a rescued **body** copy into its `DocNode` JSON — the same shape a
/// chapter's content has everywhere else, so the surface that shows it can reuse the
/// ordinary rendering path.
///
/// A rescue that cannot be projected returns `Ok(None)` rather than an error: the bytes
/// are still on disk either way, and a viewer that cannot render one should say so
/// rather than lose it.
pub async fn materialize_rescued_copy(doc_id: &str, slot: &str) -> StorageResult<Option<String>> {
    let backend = backend().await?;
    let Some(doc) = read_rescued_copy_in(&backend, doc_id, slot).await? else {
        return Ok(None);
    };
    // A structure copy (a `project:` or `book:` document set aside after a refusal) is
    // shown as the chapters and notes it held, so the author can see what to redo.
    if doc_id.starts_with("project:") || doc_id.starts_with("book:") {
        return Ok(structure_listing(&doc));
    }
    if doc_id.starts_with("user:") {
        return Ok(crate::local_user::rescued_list_lines(&doc).and_then(paragraphs));
    }
    // Whole if it all reads (an edit kept without its document may hold everything itself).
    let whole = read_body_strictly(&doc).map(|json| json.to_string());
    Ok(whole.or_else(|| replay_rescue(&doc).map(|(json, _)| json)))
}

/// A rescued **structure** copy (`project:` or `book:`), as the same `DocNode` JSON a
/// body rescue is shown as: one paragraph per line, the chapters in order, then the
/// notes tree (depth shown by leading dashes). `None` if it does not load.
pub(crate) fn structure_listing(doc: &PersistedDoc) -> Option<String> {
    let mut am = automerge::AutoCommit::load(&doc.snapshot).ok()?;
    for delta in &doc.deltas {
        // As for bodies: a delta that will not load stops there; the rest still shows.
        if am.load_incremental(delta).is_err() {
            break;
        }
    }
    let bytes = am.save();
    let view = match plotweb_crdt::project::Project::load(&bytes) {
        Ok(project) => plotweb_crdt::project::legacy_view(&project),
        Err(_) => plotweb_crdt::materialize_book_structure(&bytes).ok()?,
    };
    let mut lines = vec!["Chapters, as this device had them:".to_string()];
    for (i, (_, title)) in view.chapters.iter().enumerate() {
        lines.push(format!("{}. {}", i + 1, if title.is_empty() { "untitled" } else { title }));
    }
    lines.push("Notes, as this device had them:".to_string());
    fn walk(view: &plotweb_crdt::BookStructure, list: &[String], depth: usize, lines: &mut Vec<String>) {
        for id in list {
            let title = view.note_titles.get(id).map(String::as_str).filter(|t| !t.is_empty());
            lines.push(format!("{}{}", "\u{2014} ".repeat(depth), title.unwrap_or("untitled")));
            if let Some(kids) = view.children.get(id) {
                walk(view, kids, depth + 1, lines);
            }
        }
    }
    walk(&view, &view.root_order, 0, &mut lines);
    paragraphs(lines)
}

/// `lines` as the `DocNode` JSON of a document with one paragraph each.
fn paragraphs(lines: Vec<String>) -> Option<String> {
    let content: Vec<serde_json::Value> = lines
        .into_iter()
        .map(|text| {
            serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
        })
        .collect();
    serde_json::to_string(&serde_json::json!({"type": "doc", "content": content})).ok()
}

/// Replay a rescued generation — base snapshot, then each delta in order — and
/// serialize the result. Pure, so the tests drive it directly.
pub(crate) fn project_rescue(doc: &PersistedDoc) -> Option<String> {
    replay_rescue(doc).filter(|(_, shows)| *shows).map(|(json, _)| json)
}

/// [`project_rescue`], or, where a delta leaves a document this build cannot show, the text
/// up to it (and `false`).
fn replay_rescue(doc: &PersistedDoc) -> Option<(String, bool)> {
    use rinch_editor_collab::CollabSession;
    use rinch_editor_core::serialize::DocNode;
    use rinch_editor_core::{EditorState, Schema};

    let schema = Rc::new(Schema::starter_kit());
    let mut session = CollabSession::from_bytes(&doc.snapshot).ok()?;
    let mut projected = session.projected_doc(&schema).ok()?;
    let mut shows = true;
    for delta in &doc.deltas {
        let base = EditorState::create(
            schema.clone(),
            projected.clone(),
            rinch_editor_core::default_plugins(),
        );
        // A delta that will not integrate stops the replay rather than failing it: the
        // text up to that point is still worth handing back.
        let integrated = session.integrate_incremental(&base, delta).is_ok();
        match session.projected_doc(&schema) {
            Ok(now) => projected = now,
            Err(_) => shows = false,
        }
        if !integrated || !shows {
            break;
        }
    }
    let node: DocNode = projected.to_doc().ok()?;
    Some((serde_json::to_string(&node).ok()?, shows))
}

/// Forget a rescued copy, once its author has taken what they need from it.
pub async fn discard_rescued_copy(doc_id: &str, slot: &str) -> StorageResult<()> {
    let backend = backend().await?;
    let base = format!("{}{slot}/", rescue_prefix(doc_id));
    for key in backend.list(&base).await? {
        backend.delete(&key).await?;
    }
    Ok(())
}

/// Read one rescued copy back: its base snapshot and the deltas that followed.
pub async fn read_rescued_copy(doc_id: &str, slot: &str) -> StorageResult<Option<PersistedDoc>> {
    let backend = backend().await?;
    read_rescued_copy_in(&backend, doc_id, slot).await
}

/// [`read_rescued_copy`] against an explicit backend.
pub(crate) async fn read_rescued_copy_in(
    backend: &Rc<dyn Store>,
    doc_id: &str,
    slot: &str,
) -> StorageResult<Option<PersistedDoc>> {
    let base = format!("{}{slot}", rescue_prefix(doc_id));
    let Some(snapshot) = backend.get(&format!("{base}/snapshot")).await? else {
        return Ok(None);
    };
    let mut keys = backend.list(&format!("{base}/delta/")).await?;
    keys.sort();
    let mut deltas = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(bytes) = backend.get(&key).await? {
            deltas.push(bytes);
        }
    }
    Ok(Some(PersistedDoc { snapshot, deltas }))
}

/// Replace the open body document with the server's canonical one.
///
/// The §D8 resolution when the server's copy is owned by another device: our
/// independently-seeded doc can never be merged into it, so we take theirs wholesale.
///
/// **What this device wrote is carried onto it** when the document was seeded here from
/// the server's text (its seed is stored, [`record_seed_in`]): the author's typing before
/// the first exchange is made again on the server's copy ([`crate::body_carry`]), counted
/// unsent, and sent by the exchange that follows. Nothing is kept aside then.
///
/// **Another tab got there first** when the stored copy is no longer this tab's and already
/// holds all of the server's (that tab installed it, its own typing perhaps carried onto
/// it): this tab takes the stored copy, on its line, rather than writing the bare server's
/// copy over it, and carries its own typing onto that.
///
/// **Already sharing the server's history** (a seed left behind, an answer that came late):
/// nothing is installed, and `true` asks the caller to exchange again.
///
/// **Otherwise** (no seed, as for a copy from before seeds were stored; a paragraph both
/// sides changed; a copy that does not read) **this device's copy is kept first**
/// ([`keep_beside`]), unless it holds nothing the server's lacks. A failure to preserve
/// aborts the install: losing the ability to sync is recoverable, losing the author's
/// text is not.
///
/// The seed is let go of inside the same locked step as the install, so no other tab can
/// read it once this copy shares the server's history.
///
/// Installing goes through `start_collaboration_guest`, which loads the document and
/// *then* attaches, so the load is never recorded into the session we are replacing.
///
/// `closed_book` is the book of a body no editor holds here (its session names its own).
/// `Ok(true)`: the editor's session now shares the server's history; exchange again.
pub(crate) async fn install_server_body(doc_id: &str, closed_book: &str, bytes: &[u8]) -> StorageResult<bool> {
    let Some((handle, book_id, kind, claim, store, line)) = with_body_session(doc_id, |s| {
        (
            s.handle.clone(),
            s.book_id.clone(),
            s.kind,
            s.claim,
            s.sink.store.clone(),
            s.sink.line.borrow().clone(),
        )
    }) else {
        let backend = backend().await?;
        install_closed_body(&backend, doc_id, closed_book, bytes).await?;
        return Ok(false);
    };

    /// What the locked step did.
    enum Outcome {
        /// The editor's copy already shares the server's history: nothing installed.
        Related,
        /// The server's document is outside the collab scope: nothing installed.
        Refused { kept: bool },
        /// The pane shows another document by now: nothing installed, the stored copy (and
        /// its seed) left as it was.
        Left { kept: bool },
        Installed { kept: bool, carried: bool },
    }

    // Kept or carried, replaced and published as one step: another tab's delta landing in
    // between would be in neither the kept copy nor the new one. A new line: every other tab
    // holding this body adopts the server's copy at its next write rather than merging
    // its own (unrelated) one into it.
    let sink = OutboundSink::new(store.clone(), &book_id);
    let unsent = body_unsent(doc_id).await;
    // A document this build cannot show replaces nothing: asked before anything is kept
    // aside for it, or every try would.
    let shows = || project_rescue(&PersistedDoc { snapshot: bytes.to_vec(), deltas: Vec::new() }).is_some();
    let mut unopened_kept = false;
    let outcome = crate::doc_lock::locked(doc_id, async {
        crate::unstored::restore_unlocked(&store).await;
        let seed = read_seed_in(&store.backend, doc_id).await?;
        let stored_line = store.read_line().await?;
        let (stored, opens) = match store.load_whole().await? {
            Stored::Whole(doc) => {
                let whole = crate::sync::body_whole(&doc).is_some();
                (Some(doc), whole)
            }
            Stored::Absent => (None, true),
            Stored::Torn => (None, false),
        };
        // Stored pieces that do not read, in the editor's copy or not, are in neither what is
        // carried nor what is compared below. Not when nothing will be replaced.
        let related = |ours: Vec<u8>| crate::body_carry::related(&ours, bytes) == Some(true);
        if !opens && claim.stands() && !handle.collab_snapshot().is_some_and(related) && shows() {
            unopened_kept = keep_unopened(&store, &[]).await?;
        }
        // Read now, so that once the editor's copy is taken nothing is awaited before the
        // install and the carried change are stored (unless the copies have to be kept).
        let generation = store.read_manifest().await?.unwrap_or_default();
        let moved = line_moved(stored_line.as_deref(), line.as_deref());
        // The pane moved on while this waited for the lock and the reads: its editor holds
        // another document. A closed body now, left as it is, its seed with it: its delivery
        // carries what it holds ([`carry_closed_body`]), or its next opening does.
        if !claim.stands() {
            return Ok::<_, rinch_storage::StorageError>(Outcome::Left { kept: false });
        }
        // The editor's copy is taken after the stored one is read: no keystroke typed
        // meanwhile falls between the snapshot and the copy installed.
        let live = handle.collab_snapshot();
        let (install, adopt, kept, carried) =
            match plan_install(seed.as_deref(), stored.as_ref(), moved, live.as_deref(), bytes, doc_id) {
                InstallPlan::Related => {
                    drop_seed_in(&store.backend, doc_id).await;
                    return Ok(Outcome::Related);
                }
                InstallPlan::Install { install, base, adopt, keep, carried } => {
                    let mut kept = false;
                    if keep && !shows() {
                        log::warn!("local-first: {doc_id}: server document is outside the collab scope");
                        return Ok(Outcome::Refused { kept: false });
                    }
                    if keep {
                        // The stored copy and the editor's, each only if it holds something
                        // the copy installed lacks: a body this device only opened (seeded
                        // from the server's own text) is not unsent work.
                        //
                        // What is typed after the editor's is taken would be in neither it nor
                        // the copy installed; what is typed before, while the stored one is read
                        // and kept, is in it. So the editor is shut as it is taken, no earlier,
                        // and opened again however this ends.
                        let live = || {
                            if !claim.stands() {
                                return None;
                            }
                            shut_for_typing(claim, &handle);
                            handle.collab_snapshot()
                        };
                        let did = keep_beside(&store.backend, doc_id, live, &base, unsent).await;
                        open_for_typing(claim, &handle, &book_id);
                        let did = did?;
                        if did == KeptBeside::NothingNew {
                            log::info!(
                                "local-first: {doc_id}: this device's copy holds nothing the server's lacks; \
                                 replaced without keeping it"
                            );
                        }
                        kept = did == KeptBeside::Kept;
                        // Asked again: keeping them awaits.
                        if !claim.stands() {
                            return Ok(Outcome::Left { kept });
                        }
                    } else if !carried {
                        log::info!(
                            "local-first: {doc_id}: this device's copy holds no edit of its own; replaced \
                             without keeping it"
                        );
                    }
                    (install, adopt, kept, carried)
                }
            };
        match adopt {
            Some(_) => *sink.line.borrow_mut() = stored_line.clone(),
            None => *sink.base.borrow_mut() = Some(install.as_slice().into()),
        }
        let out = sink.clone();
        if handle
            .start_collaboration_guest(&install, move |delta| out.record(delta))
            .is_err()
        {
            log::warn!("local-first: {doc_id}: server document is outside the collab scope");
            return Ok(Outcome::Refused { kept });
        }
        match adopt {
            // On the stored line: what it lacks of the copy installed (the server's newer
            // edits, this tab's carried typing) goes onto it as one more delta, stored before
            // any keystroke typed into the copy installed.
            Some(onto_stored) => {
                if let Some(update) = onto_stored {
                    sink.record(update);
                }
                sink.settle(generation, stored_line).await;
                log::info!("local-first: {doc_id}: another tab installed the server's copy; took it");
            }
            None => {
                let (generation, line) = store.replace_unlocked(&install).await?;
                sink.settle(generation, Some(line)).await;
            }
        }
        // The session this replaces stays registered until the new one is, a few waits after the
        // lock is let go. A key typed before the install may be waiting for that lock to be
        // stored, and will find the line moved: this tab is on the new one already, so
        // [`adopt_moved_line`] has nothing to take. (It took the stored document a second
        // time, with what had been typed since set aside.)
        with_body_session(doc_id, |s| {
            *s.sink.line.borrow_mut() = sink.line.borrow().clone();
            // Carried onto the copy installed, or kept beside it.
            crate::unstored::taken_in(s.sink.no);
        });
        drop_seed_in(&store.backend, doc_id).await;
        check_editable(claim, &handle, &book_id);
        Ok(Outcome::Installed { kept, carried })
    })
    .await;
    if unopened_kept {
        announce_rescues().await;
    }
    let outcome = outcome?;
    let (kept, carried) = match outcome {
        Outcome::Related => {
            log::info!("local-first: {doc_id}: this copy already shares the server's history; exchanging again");
            mark_body_shares_server_history(doc_id).await?;
            return Ok(true);
        }
        Outcome::Refused { kept } | Outcome::Left { kept } => {
            if kept {
                announce_rescues().await;
            }
            return Ok(false);
        }
        Outcome::Installed { kept, carried } => (kept, carried),
    };
    if kept {
        announce_rescues().await;
    }
    if carried {
        // Made on the server's copy, which the server does not hold yet: unsent, as typing
        // is, so the exchange that follows sends it and a closed tab's courier would.
        crate::sync::mark_unsent(doc_id, &book_id);
        log::info!("local-first: {doc_id}: this device's edits were carried onto the server's copy");
    }
    mark_body_shares_server_history(doc_id).await?;

    // The server's copy: a document it holds, so one to sync.
    register_body_session(BodySession {
        doc_id: doc_id.to_string(),
        book_id,
        kind,
        claim,
        handle,
        sink,
    });
    Ok(true)
}

/// What [`install_server_body`] does with the copies it read, decided before anything is
/// installed ([`plan_install`]).
#[derive(Debug)]
enum InstallPlan {
    /// This device's copy already shares the server's history: install nothing, exchange
    /// again.
    Related,
    Install {
        /// What the editor takes.
        install: Vec<u8>,
        /// What this device's copies are compared with, should they have to be kept.
        base: Vec<u8>,
        /// `Some`: on the stored line, which another tab already moved to the server's
        /// copy, with what the stored copy lacks of `install` (if anything) as one delta.
        /// `None`: a new line holding `install`.
        adopt: Option<Option<Vec<u8>>>,
        /// This device's copies are kept aside first ([`keep_beside`] against `base`).
        keep: bool,
        /// This device's edits were carried onto `install`.
        carried: bool,
    },
}

/// [`InstallPlan`] for an open body, from its seed, the stored copy (`moved`: on a line
/// another tab put there, not this editor's), the editor's copy (`live`) and the server's.
///
/// - Ours (the editor's, or with no editor copy the stored one) already shares the server's
///   history: [`InstallPlan::Related`].
/// - The stored copy is another tab's and shares the server's history (it installed the
///   server's copy, perhaps with its own typing carried onto it): that copy, merged with the
///   server's as an exchange would, is the base, on its line. Never the bare server copy
///   over it, which would drop that tab's work into a rescued copy.
/// - Else the server's copy is the base, on a new line.
///
/// This tab's typing since its seed is carried onto the base; when it cannot be, its copies
/// are kept aside first.
fn plan_install(
    seed: Option<&[u8]>,
    stored: Option<&PersistedDoc>,
    moved: bool,
    live: Option<&[u8]>,
    server: &[u8],
    doc_id: &str,
) -> InstallPlan {
    use crate::body_carry::{related, union, update_since};
    let stored_whole = stored.and_then(crate::sync::body_whole);
    let ours = live.or(stored_whole.as_deref());
    if ours.and_then(|ours| related(ours, server)) == Some(true) {
        return InstallPlan::Related;
    }
    let adopted = stored_whole
        .as_deref()
        .filter(|stored| moved && related(stored, server) == Some(true))
        .and_then(|stored| Some((stored.to_vec(), union(stored, server)?)));
    let base = adopted.as_ref().map_or_else(|| server.to_vec(), |(_, base)| base.clone());
    let ours = match adopted {
        // The stored copy is the base here, not this tab's work.
        Some(_) => live.map(<[u8]>::to_vec),
        None => ours_of(stored, live, doc_id),
    };
    let planned = match (seed, &ours) {
        (Some(seed), Some(ours)) => plan(seed, ours, &base, doc_id),
        _ => None,
    };
    let (install, keep, carried) = match planned {
        Some(Planned::Carried(merged)) => (merged, false, true),
        Some(Planned::Canonical) => (base.clone(), false, false),
        Some(Planned::Related) | None => (base.clone(), true, false),
    };
    let adopt = adopted.map(|(stored, _)| {
        let behind = carried
            || crate::sync::body_covers(&PersistedDoc { snapshot: stored.clone(), deltas: Vec::new() }, &PersistedDoc {
                snapshot: server.to_vec(),
                deltas: Vec::new(),
            }) != Some(true);
        behind.then(|| update_since(&install, &stored)).flatten()
    });
    InstallPlan::Install { install, base, adopt, keep, carried }
}

/// [`install_server_body`] for a body no editor holds. What this device wrote is carried
/// onto the server's copy, which then takes the stored copy's place, unsent, for the next
/// delivery to send ([`carry_closed_body`]); a copy with no edit of its own is replaced by
/// the server's; or, when nothing can be carried, the stored copy is kept aside unless it
/// holds nothing the server's lacks, and is not replaced (it is reconciled when next
/// opened).
async fn install_closed_body(backend: &Rc<dyn Store>, doc_id: &str, book_id: &str, canonical: &[u8]) -> StorageResult<()> {
    let unsent = body_unsent(doc_id).await;
    match carry_closed_body_in(backend, doc_id, book_id, canonical).await? {
        ClosedCarry::Cannot => match keep_beside(backend, doc_id, || None, canonical, unsent).await? {
            KeptBeside::Kept => announce_rescues().await,
            KeptBeside::NothingNew => log::info!(
                "local-first: {doc_id}: this device's copy holds nothing the server's lacks; not kept"
            ),
            KeptBeside::NoCopy => {}
        },
        ClosedCarry::Carried | ClosedCarry::Replaced | ClosedCarry::Related | ClosedCarry::Open => {}
    }
    Ok(())
}

/// What [`carry_closed_body`] did.
#[cfg_attr(test, allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClosedCarry {
    /// This device's edits were carried onto the server's copy, which took the stored
    /// copy's place, counted unsent: deliver it.
    Carried,
    /// The stored copy held no edit of its own: the server's copy took its place, and the
    /// server holds all of it.
    Replaced,
    /// The stored copy already shares the server's history (a seed left behind): nothing
    /// written; deliver it as it is.
    Related,
    /// A pane holds the body now, or is opening it: its own exchange settles it.
    Open,
    /// Nothing decided this way (no seed, a paragraph both sides changed, a copy that does
    /// not read): nothing written.
    Cannot,
}

/// Carry what this device wrote into closed body `doc_id`, seeded here and never yet
/// answered by the server, onto the server's copy (`canonical`). Keeps nothing aside: that
/// is the caller's to decide ([`ClosedCarry::Cannot`]).
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn carry_closed_body(doc_id: &str, book_id: &str, canonical: &[u8]) -> StorageResult<ClosedCarry> {
    if bound_anywhere(doc_id) {
        return Ok(ClosedCarry::Open);
    }
    let backend = backend().await?;
    carry_closed_body_in(&backend, doc_id, book_id, canonical).await
}

async fn carry_closed_body_in(
    backend: &Rc<dyn Store>,
    doc_id: &str,
    book_id: &str,
    canonical: &[u8],
) -> StorageResult<ClosedCarry> {
    let store = DocStore::with_backend(backend.clone(), doc_id);
    let done = crate::doc_lock::locked(doc_id, async {
        // Asked under the lock, and of the binding rather than the session: an attach binds
        // its pane before it asks for this lock and has a session only after it lets go of
        // it. One that ran while this waited holds the copy about to be replaced, and what
        // the author typed into it next would be kept aside, its seed gone.
        if bound_anywhere(doc_id) {
            return Ok(ClosedCarry::Open);
        }
        crate::unstored::restore_unlocked(&store).await;
        let Some(seed) = read_seed_in(backend, doc_id).await? else {
            return Ok::<_, rinch_storage::StorageError>(ClosedCarry::Cannot);
        };
        let Stored::Whole(stored) = store.load_whole().await? else {
            return Ok(ClosedCarry::Cannot);
        };
        let Some(ours) = crate::sync::body_whole(&stored) else {
            return Ok(ClosedCarry::Cannot);
        };
        let done = match plan(&seed, &ours, canonical, doc_id) {
            Some(Planned::Carried(merged)) => {
                store.replace_unlocked(&merged).await?;
                ClosedCarry::Carried
            }
            Some(Planned::Canonical) => {
                store.replace_unlocked(canonical).await?;
                ClosedCarry::Replaced
            }
            Some(Planned::Related) => ClosedCarry::Related,
            None => return Ok(ClosedCarry::Cannot),
        };
        drop_seed_in(backend, doc_id).await;
        Ok(done)
    })
    .await?;
    match done {
        ClosedCarry::Carried => {
            crate::sync::mark_unsent(doc_id, book_id);
            log::info!("local-first: {doc_id}: this device's edits were carried onto the server's copy");
        }
        ClosedCarry::Replaced => {
            log::info!("local-first: {doc_id}: this device's copy holds no edit of its own; took the server's")
        }
        ClosedCarry::Related => {
            log::info!("local-first: {doc_id}: this copy already shares the server's history; not carried again")
        }
        ClosedCarry::Open | ClosedCarry::Cannot => return Ok(done),
    }
    mark_body_shares_server_history(doc_id).await?;
    Ok(done)
}

// ── Headless bodies (sync engine slice 5) ────────────────────────────────────
//
// A body only has an editor session while it is open, but the *other* chapters of an
// open book still need to converge — otherwise a device only ever learns about the
// one chapter its author happens to be looking at. Those are synced "headless": the
// stored document is loaded as a plain `AutoCommit`, the protocol runs against it,
// and the result is published back. No editor is involved, so nothing can be
// projected into the wrong surface.

/// What [`install_headless_body`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeadlessInstall {
    /// The server's copy replaced ours, which held nothing it lacked.
    Installed,
    /// An editor holds the body; it syncs itself.
    Open,
    /// Ours holds something the server's copy lacks. Nothing was written.
    LocalAhead,
    /// Ours does not load as a document, and the server may not have all of it. Nothing was
    /// written.
    Unreadable,
}

/// Store the server's copy of a body no editor holds, with the fingerprint it came
/// with so the next sweep can tell whether anything moved — but only if this device's
/// copy holds nothing the server's lacks.
///
/// That is checked on the content, not on bookkeeping: the unsent set only knows about
/// edits made while the body was registered, and a closed body can be ahead of the
/// server without being in it (edits from a build older than the set, or made before
/// the body was registered). Anything else is left exactly as it is for the caller to
/// deliver (`sync::local_copy_is_ahead`).
pub(crate) async fn install_headless_body(
    doc_id: &str,
    bytes: &[u8],
    fingerprint: &str,
) -> StorageResult<HeadlessInstall> {
    // Refuse to overwrite a document an editor is driving.
    if body_is_open(doc_id) {
        return Ok(HeadlessInstall::Open);
    }
    let store = DocStore::open(doc_id).await?;
    // Read, checked and replaced as one step: what another tab appends in between would
    // otherwise be swept unchecked. The server's copy holds all of ours, so it continues
    // the same document (its line is kept).
    let checked = crate::doc_lock::locked(doc_id, async {
        let opens = match store.load_whole().await? {
            Stored::Whole(local) => {
                match crate::sync::local_within_server(&local.snapshot, &local.deltas, bytes) {
                    Some(false) => return Ok(HeadlessInstall::LocalAhead),
                    within => within.is_some(),
                }
            }
            Stored::Absent => true,
            Stored::Torn => false,
        };
        // Replaced only if the server has all of it. Else it is left for its next opening,
        // which keeps it, and tells the author who is there to be told.
        if !opens && !server_has_all(&store).await? {
            return Ok(HeadlessInstall::Unreadable);
        }
        // Checked again after the awaits: an editor that opened meanwhile owns it now.
        if body_is_open(doc_id) {
            return Ok(HeadlessInstall::Open);
        }
        store.publish_snapshot(bytes).await?;
        Ok::<_, rinch_storage::StorageError>(HeadlessInstall::Installed)
    })
    .await?;
    if checked != HeadlessInstall::Installed {
        return Ok(checked);
    }
    let backend = backend().await?;
    backend
        .put(&fingerprint_key(doc_id), fingerprint.as_bytes())
        .await?;
    mark_body_shares_server_history(doc_id).await?;
    Ok(HeadlessInstall::Installed)
}

fn fingerprint_key(doc_id: &str) -> String {
    format!("{doc_id}/server-fingerprint")
}

/// The server fingerprint this device last stored for `doc_id`, if any.
pub(crate) async fn body_fingerprint(doc_id: &str) -> StorageResult<Option<String>> {
    let backend = backend().await?;
    Ok(backend
        .get(&fingerprint_key(doc_id))
        .await?
        .and_then(|b| String::from_utf8(b).ok()))
}

// ── Which books are cut over (device-local cache) ────────────────────────────
//
// Cutover is the server's fact, and it arrives with a book's REST payload. But it is
// also the fact that decides *whether writing on this device can reach the server at
// all*: under cutover, sync is the only path a body edit takes. A device that starts
// offline therefore cannot afford to wait for a fetch to learn it — with no answer it
// would treat the book as git-backed, take the REST path, and report a plain "Saved"
// for text that is going nowhere.
//
// So each answer is cached here as it arrives, and read back at startup. Keys live
// outside any doc prefix (like the rescues above), so `DocStore::sweep_except` cannot
// collect them when a chapter is compacted.

const CUTOVER_PREFIX: &str = "_cutover/";

fn cutover_key(book_id: &str) -> String {
    format!("{CUTOVER_PREFIX}{book_id}")
}

/// Remember what the server just said about `book_id`, so the next cold start knows
/// before it can ask.
pub async fn remember_cutover(book_id: &str, cut_over: bool) -> StorageResult<()> {
    let backend = backend().await?;
    remember_cutover_in(&backend, book_id, cut_over).await
}

/// [`remember_cutover`] against an explicit backend.
pub(crate) async fn remember_cutover_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
    cut_over: bool,
) -> StorageResult<()> {
    let key = cutover_key(book_id);
    if cut_over {
        backend.put(&key, b"1").await
    } else {
        // A book can be moved back (the flag is reversible to current content), and a
        // stale "1" would keep this device sending body edits through sync only.
        backend.delete(&key).await
    }
}

/// Every book this device has been told is cut over.
pub async fn cut_over_books() -> StorageResult<Vec<String>> {
    let backend = backend().await?;
    cut_over_books_in(&backend).await
}

/// [`cut_over_books`] against an explicit backend.
pub(crate) async fn cut_over_books_in(backend: &Rc<dyn Store>) -> StorageResult<Vec<String>> {
    let mut found = Vec::new();
    for key in backend.list(CUTOVER_PREFIX).await? {
        if let Some(book_id) = key.strip_prefix(CUTOVER_PREFIX) {
            found.push(book_id.to_string());
        }
    }
    found.sort();
    Ok(found)
}

// Which books the server last said are project-backed (phase P, P3), so a list built
// offline from the user index says so too instead of defaulting to `book:`. One key per
// book, like the cutover flags; absent = served from `book:`.

const MODEL_PREFIX: &str = "_model/";

/// Remember whether `book_id` is project-backed, as REST just said.
pub async fn remember_model(book_id: &str, project: bool) -> StorageResult<()> {
    let backend = backend().await?;
    let key = format!("{MODEL_PREFIX}{book_id}");
    if project { backend.put(&key, b"project").await } else { backend.delete(&key).await }
}

// The server's record of each project opened here, with the account it was given to: what
// the page needs beside the project's document to open it with no server to ask
// (`local_book::open_stored`), and only for that account.

const BOOK_PREFIX: &str = "_book/";

#[derive(serde::Serialize, serde::Deserialize)]
struct RememberedBook {
    account: String,
    book: plotweb_common::Book,
}

/// Remember `book` as the server just gave it to `account`.
pub(crate) async fn remember_book(account: &str, book: &plotweb_common::Book) -> StorageResult<()> {
    let backend = backend().await?;
    let record = RememberedBook { account: account.to_string(), book: book.clone() };
    let bytes = serde_json::to_vec(&record).map_err(|e| rinch_storage::StorageError::Backend(e.to_string()))?;
    backend.put(&format!("{BOOK_PREFIX}{}", book.id), &bytes).await
}

/// `book_id` as the server last gave it to `account`, if this device was told.
pub(crate) async fn remembered_book(account: &str, book_id: &str) -> StorageResult<Option<plotweb_common::Book>> {
    let backend = backend().await?;
    let Some(bytes) = backend.get(&format!("{BOOK_PREFIX}{book_id}")).await? else { return Ok(None) };
    let record: Option<RememberedBook> = serde_json::from_slice(&bytes).ok();
    Ok(record.filter(|r| r.account == account).map(|r| r.book))
}

/// The server says `book_id` is not the account's (any more), or it was deleted here.
pub(crate) async fn forget_book(book_id: &str) -> StorageResult<()> {
    let backend = backend().await?;
    backend.delete(&format!("{WORDS_PREFIX}{book_id}")).await?;
    backend.delete(&format!("{BOOK_PREFIX}{book_id}")).await
}

/// Beside a [`remember_book`] record: the word count of each of its texts, by document.
const WORDS_PREFIX: &str = "_book_words/";

pub(crate) async fn remember_words(book_id: &str, counts: &HashMap<String, u64>) -> StorageResult<()> {
    let bytes = serde_json::to_vec(counts).map_err(|e| rinch_storage::StorageError::Backend(e.to_string()))?;
    backend().await?.put(&format!("{WORDS_PREFIX}{book_id}"), &bytes).await
}

pub(crate) async fn remembered_words(book_id: &str) -> StorageResult<HashMap<String, u64>> {
    let bytes = backend().await?.get(&format!("{WORDS_PREFIX}{book_id}")).await?;
    Ok(bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

/// Every book this device was last told is project-backed.
pub async fn project_books() -> StorageResult<Vec<String>> {
    let backend = backend().await?;
    let mut found = Vec::new();
    for key in backend.list(MODEL_PREFIX).await? {
        if let Some(book_id) = key.strip_prefix(MODEL_PREFIX) {
            found.push(book_id.to_string());
        }
    }
    found.sort();
    Ok(found)
}

/// Whether `label` is in the persisted unsent set (read straight from storage, for a
/// check that cannot wait for `sync::hydrate_unsent`).
pub async fn is_unsent(label: &str) -> StorageResult<bool> {
    let backend = backend().await?;
    Ok(backend.get(&unsent_key(label)).await?.is_some())
}

// The unsent set (phase P, P0): which documents hold local edits the server has not
// confirmed, each mapped to its book. Kept by the sync engine (`sync::PENDING`) so a
// book held for an upgrade can say how much this device is keeping for it — and kept
// here so that count survives a restart. One key per document, outside any doc prefix
// like the cutover flags, so a compaction cannot collect it and no write has to read
// another's first.

// ── Note saves waiting for their project (phase P, P7b) ─────────────────────
//
// A note saved while its project-backed book has not loaded on this device
// (`Structure::Waiting`, which lasts the session) cannot write its title, colour or
// link index anywhere: the project is not here. The save is kept under
// `_note_saves/{book}/{note}` (the latest one per note) and made when the book is next
// opened with its project (`local_project::apply_queued_note_saves`). The body itself
// is in its own document already. Like `_unsent/`, outside every document's keys.

const NOTE_SAVES_PREFIX: &str = "_note_saves/";

fn note_save_key(book_id: &str, note_id: &str) -> String {
    format!("{NOTE_SAVES_PREFIX}{book_id}/{note_id}")
}

/// Keep `save` (encoded by `local_project`) as `note_id`'s latest save waiting for
/// `book_id`'s project.
pub(crate) async fn queue_note_save(book_id: &str, note_id: &str, save: &[u8]) -> StorageResult<()> {
    let backend = backend().await?;
    queue_note_save_in(&backend, book_id, note_id, save).await
}

pub(crate) async fn queue_note_save_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
    note_id: &str,
    save: &[u8],
) -> StorageResult<()> {
    backend.put(&note_save_key(book_id, note_id), save).await
}

/// Every note save waiting for `book_id`'s project, as `(note_id, save)`.
pub(crate) async fn queued_note_saves(book_id: &str) -> StorageResult<Vec<(String, Vec<u8>)>> {
    let backend = backend().await?;
    queued_note_saves_in(&backend, book_id).await
}

pub(crate) async fn queued_note_saves_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
) -> StorageResult<Vec<(String, Vec<u8>)>> {
    let prefix = format!("{NOTE_SAVES_PREFIX}{book_id}/");
    let mut found = Vec::new();
    for key in backend.list(&prefix).await? {
        let Some(note_id) = key.strip_prefix(&prefix) else { continue };
        if let Some(bytes) = backend.get(&key).await? {
            found.push((note_id.to_string(), bytes));
        }
    }
    found.sort();
    Ok(found)
}

/// Forget `note_id`'s kept save if it is still `save` (a later save keeps its own record
/// until its own project is stored).
pub(crate) async fn forget_queued_note_save_if(book_id: &str, note_id: &str, save: &[u8]) -> StorageResult<()> {
    let backend = backend().await?;
    forget_queued_note_save_if_in(&backend, book_id, note_id, save).await
}

pub(crate) async fn forget_queued_note_save_if_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
    note_id: &str,
    save: &[u8],
) -> StorageResult<()> {
    let key = note_save_key(book_id, note_id);
    if backend.get(&key).await?.as_deref() == Some(save) {
        backend.delete(&key).await?;
    }
    Ok(())
}

// ── Note saves kept until their project is stored (in `localStorage`) ────────
//
// A note save made on the open project is stored with the project, a snapshot published
// in several IndexedDB round trips. A page that goes before they finish (a reload, a
// closed tab) takes them with it: an IndexedDB write the page has issued, even one it
// asked to commit at once, does not survive the page going in the same moment (seen in
// Chrome). `localStorage` does: a write there is made before `setItem` returns. So the
// save is kept there (`plotweb_note_save/{book}/{note}`, the latest per note) until the
// project holding it is stored, and made again when the book next opens if it is still
// there (`local_project::keep_until_stored`, `apply_queued_note_saves`). It holds no text
// (the index is derived again from the note's stored body), only the heading, what the
// note held before the save and when it was made, so it is small, and it is capped
// ([`KEPT_MAX_BYTES`]); where it cannot be written (larger, no `localStorage`, full, or
// another tab has switched account) the save is kept in the store as above instead.
// Nothing else cleans `localStorage`, so entries that can no longer be made are swept
// ([`sweep_kept_note_saves`]): every one past its age when an account signs in, and the
// signed-in account's for books the server says it has no more, asked from the dashboard
// (`local_project::sweep_kept_saves_of_missing`).

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const KEPT_PREFIX: &str = "plotweb_note_save/";

/// The largest kept save written to `localStorage` (a heading, a few hashes, a time).
/// One larger goes to the store's queue only, so `localStorage`, which other things of
/// this browser's need (the account key, `account.rs`), is never filled by these.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const KEPT_MAX_BYTES: usize = 2048;

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn kept_key(book_id: &str, note_id: &str) -> String {
    format!("{KEPT_PREFIX}{book_id}/{note_id}")
}

#[cfg(target_arch = "wasm32")]
fn kept_storage() -> Option<web_sys::Storage> {
    crate::platform::window().and_then(|w| w.local_storage().ok().flatten())
}

/// Keep `save` as `note_id`'s latest save until its project is stored, synchronously.
/// `false`: not kept (off the web, no `localStorage`, full, or refused by the account
/// gate, like every write of this tab's after another tab switched account).
pub(crate) fn keep_note_save_now(book_id: &str, note_id: &str, save: &[u8]) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        if save.len() > KEPT_MAX_BYTES {
            return false;
        }
        let (Some(storage), Ok(text)) = (kept_storage(), std::str::from_utf8(save)) else {
            return false;
        };
        crate::account::writes_allowed() && storage.set_item(&kept_key(book_id, note_id), text).is_ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (book_id, note_id, save);
        false
    }
}

/// Forget `note_id`'s kept save if it is still `save` (a later save keeps its own until
/// its own project is stored).
pub(crate) fn forget_kept_note_save_if(book_id: &str, note_id: &str, save: &[u8]) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = kept_storage() {
        let key = kept_key(book_id, note_id);
        if storage.get_item(&key).ok().flatten().as_deref().map(str::as_bytes) == Some(save) {
            let _ = storage.remove_item(&key);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (book_id, note_id, save);
}

/// Every save kept for `book_id` in `localStorage`, as `(note_id, save)`.
pub(crate) fn kept_note_saves(book_id: &str) -> Vec<(String, Vec<u8>)> {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) = kept_storage() else { return Vec::new() };
        let prefix = format!("{KEPT_PREFIX}{book_id}/");
        let mut found = Vec::new();
        for i in 0..storage.length().unwrap_or(0) {
            let Some(key) = storage.key(i).ok().flatten() else { continue };
            let Some(note_id) = key.strip_prefix(&prefix) else { continue };
            if let Some(save) = storage.get_item(&key).ok().flatten() {
                found.push((note_id.to_string(), save.into_bytes()));
            }
        }
        found.sort();
        found
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = book_id;
        Vec::new()
    }
}

/// `note_id`'s save kept in `localStorage`, if any.
pub(crate) fn kept_note_save(book_id: &str, note_id: &str) -> Option<Vec<u8>> {
    #[cfg(target_arch = "wasm32")]
    {
        kept_storage()?.get_item(&kept_key(book_id, note_id)).ok().flatten().map(String::into_bytes)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (book_id, note_id);
        None
    }
}

/// Every save kept in `localStorage`, for any book, as `(book_id, note_id, save)`.
pub(crate) fn all_kept_note_saves() -> Vec<(String, String, String)> {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) = kept_storage() else { return Vec::new() };
        let mut found = Vec::new();
        for i in 0..storage.length().unwrap_or(0) {
            let Some(key) = storage.key(i).ok().flatten() else { continue };
            let Some((book, note)) = key.strip_prefix(KEPT_PREFIX).and_then(|rest| rest.split_once('/')) else {
                continue;
            };
            let save = storage.get_item(&key).ok().flatten().unwrap_or_default();
            found.push((book.to_string(), note.to_string(), save));
        }
        found
    }
    #[cfg(not(target_arch = "wasm32"))]
    Vec::new()
}

/// Remove the kept saves `drop` picks (`(book_id, note_id, save)` → remove it): see this
/// section's header. Returns how many went.
pub(crate) fn sweep_kept_note_saves(drop: impl Fn(&str, &str, &str) -> bool) -> usize {
    let gone: Vec<(String, String)> = all_kept_note_saves()
        .into_iter()
        .filter(|(book, note, save)| drop(book, note, save))
        .map(|(book, note, _)| (book, note))
        .collect();
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = kept_storage() {
        for (book, note) in &gone {
            let _ = storage.remove_item(&kept_key(book, note));
        }
    }
    gone.len()
}

/// The content of the body document `doc_id` as this device stores it (the `DocNode`
/// JSON the editor saves), or `None` when there is none to read whole (not stored here,
/// or being replaced by another tab) or it does not load.
pub(crate) async fn stored_body_content(doc_id: &str) -> StorageResult<Option<String>> {
    let store = DocStore::open(doc_id).await?;
    crate::unstored::restore(&store).await;
    match store.load_whole().await? {
        Stored::Whole(doc) => Ok(project_rescue(&doc)),
        _ => Ok(None),
    }
}


/// Whether this device's stored copy of closed body `doc_id` may be sent to take the place
/// of a server copy that cannot be read, though nothing in it is unsent
/// (`crate::unreadable`): it is one the server's own history was exchanged with (marked
/// shared, and the document it may have been seeded with let go of, which an answered
/// exchange does), it reads to the last byte, and there is text in it. A copy this device
/// made for itself from the server's text is not sent unasked: opening it does that, as ever.
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn may_put_back(doc_id: &str) -> StorageResult<bool> {
    if !body_shares_server_history(doc_id).await? || has_seed(doc_id).await {
        return Ok(false);
    }
    let store = DocStore::open(doc_id).await?;
    crate::unstored::restore(&store).await;
    Ok(match store.load_whole().await? {
        Stored::Whole(doc) => read_body_strictly(&doc).is_some_and(|text| has_content(&text)),
        _ => false,
    })
}

const UNSENT_PREFIX: &str = "_unsent/";

fn unsent_key(label: &str) -> String {
    format!("{UNSENT_PREFIX}{label}")
}

/// Record that `label` (`book:…` / `chapter:…` / `note:…`) holds unsent edits.
pub async fn remember_unsent(label: &str, book_id: &str) -> StorageResult<()> {
    let backend = backend().await?;
    remember_unsent_in(&backend, label, book_id).await
}

pub(crate) async fn remember_unsent_in(
    backend: &Rc<dyn Store>,
    label: &str,
    book_id: &str,
) -> StorageResult<()> {
    backend.put(&unsent_key(label), book_id.as_bytes()).await
}

/// Record that the server has confirmed everything `label` holds.
pub async fn forget_unsent(label: &str) -> StorageResult<()> {
    let backend = backend().await?;
    backend.delete(&unsent_key(label)).await
}

/// Every document this device last knew to hold unsent edits, as `(label, book_id)`.
pub async fn unsent_docs() -> StorageResult<Vec<(String, String)>> {
    let backend = backend().await?;
    unsent_docs_in(&backend).await
}

pub(crate) async fn unsent_docs_in(backend: &Rc<dyn Store>) -> StorageResult<Vec<(String, String)>> {
    let mut found = Vec::new();
    for key in backend.list(UNSENT_PREFIX).await? {
        let Some(label) = key.strip_prefix(UNSENT_PREFIX) else {
            continue;
        };
        let book_id = backend
            .get(&key)
            .await?
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        found.push((label.to_string(), book_id));
    }
    found.sort();
    Ok(found)
}

// The legacy replay marker (phase P, P3): which state of a book's old `book:` document
// this device has already replayed into the book's project, as the document's heads.
// Outside any doc prefix, like the markers above. The `book:` document is kept while the
// book is a project, as this device's record of what it wrote before the update. If the
// book is moved back to `book:` (a P4 rollback) and that copy holds nothing beyond what
// was replayed, it is replaced by the server's and the marker cleared
// (`local_book::legacy_copy_after_replay`).

const REPLAYED_PREFIX: &str = "_replayed/";

fn replayed_key(book_id: &str) -> String {
    format!("{REPLAYED_PREFIX}book:{book_id}")
}

/// The heads of `book:{book_id}` this device last replayed, if it ever did.
pub async fn replayed_heads(book_id: &str) -> StorageResult<Option<Vec<String>>> {
    let backend = backend().await?;
    replayed_heads_in(&backend, book_id).await
}

pub(crate) async fn replayed_heads_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
) -> StorageResult<Option<Vec<String>>> {
    Ok(backend
        .get(&replayed_key(book_id))
        .await?
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok()))
}

/// Record that `book:{book_id}` at `heads` has been replayed (never again).
pub async fn remember_replayed(book_id: &str, heads: &[String]) -> StorageResult<()> {
    let backend = backend().await?;
    remember_replayed_in(&backend, book_id, heads).await
}

/// Forget the replay marker (the `book:` copy it describes was replaced).
pub async fn forget_replayed(book_id: &str) -> StorageResult<()> {
    let backend = backend().await?;
    forget_replayed_in(&backend, book_id).await
}

pub(crate) async fn forget_replayed_in(backend: &Rc<dyn Store>, book_id: &str) -> StorageResult<()> {
    backend.delete(&replayed_key(book_id)).await
}

pub(crate) async fn remember_replayed_in(
    backend: &Rc<dyn Store>,
    book_id: &str,
    heads: &[String],
) -> StorageResult<()> {
    let json = serde_json::to_vec(heads).unwrap_or_default();
    backend.put(&replayed_key(book_id), &json).await
}

// A replay applied to the project but not yet known to be on the server. The session that
// applied it may end before the server confirms (a reload inside the push debounce), and the
// project then goes by courier with the book closed: without this record nothing would know
// the delivery carried a replay, and the next open would replay the same work over whatever
// other devices have done since. `crate::replay` turns it into the marker above, or drops it.

const REPLAYING_PREFIX: &str = "_replaying/";

fn replaying_key(book_id: &str) -> String {
    format!("{REPLAYING_PREFIX}book:{book_id}")
}

/// What an applied replay waits to see confirmed: the project's heads once it had landed
/// there, and the `book:` heads it carried.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct AppliedReplay {
    pub project_heads: Vec<String>,
    pub book_heads: Vec<String>,
}

/// The replay this device applied to `book_id`'s project and has not seen confirmed.
pub(crate) async fn applied_replay(book_id: &str) -> StorageResult<Option<AppliedReplay>> {
    let found = backend().await?.get(&replaying_key(book_id)).await?;
    Ok(found.and_then(|b| serde_json::from_slice(&b).ok()))
}

pub(crate) async fn remember_applied_replay(
    book_id: &str,
    applied: &AppliedReplay,
) -> StorageResult<()> {
    let json = serde_json::to_vec(applied).unwrap_or_default();
    backend().await?.put(&replaying_key(book_id), &json).await
}

pub(crate) async fn forget_applied_replay(book_id: &str) -> StorageResult<()> {
    backend().await?.delete(&replaying_key(book_id)).await
}

/// The body documents the editor surfaces currently hold, every one.
///
/// For the case where a book turns out to be cut over *after* its chapter was already
/// attached: the body's registration is decided at attach time, so learning late has to
/// go back for what is open rather than wait for the next chapter to be opened.
pub(crate) fn open_body_ids() -> Vec<String> {
    let bound: Vec<String> = BOUND.with(|b| b.borrow().values().map(|d| d.doc_id.clone()).filter(|d| !d.is_empty()).collect());
    bound.into_iter().filter(|doc_id| body_is_open(doc_id)).collect()
}

/// Whether some surface is bound to `doc_id` (opened, its attach maybe still running).
pub(crate) fn body_is_bound(doc_id: &str) -> bool {
    bound_anywhere(doc_id)
}

/// Whether some editor surface currently holds `doc_id` (its session attached).
pub(crate) fn body_is_open(doc_id: &str) -> bool {
    with_body_session(doc_id, |_| ()).is_some()
}

/// Persist the body document as it now stands and re-point its delta log.
///
/// Called after the sync engine merges a peer's changes into the live session. The
/// merged state must become the new base: leaving it unpublished would keep the
/// stored snapshot (plus a delta log that never saw those changes) behind the CRDT,
/// so a reopen would silently lose the merged content. Publishing a fresh generation
/// and re-pointing the sink keeps subsequent local deltas anchored to it.
///
/// What other tabs stored since this one last read the document is merged into the
/// session first (and so shown in the editor, and sent): the new base must hold it, or
/// it would be swept. Merged work this tab had not seen counts as unsent here.
pub(crate) async fn republish_body(doc_id: &str) -> StorageResult<()> {
    let Some((store, sink, handle, claim)) = with_body_session(doc_id, |session| {
        (session.sink.store.clone(), session.sink.clone(), session.handle.clone(), session.claim)
    }) else {
        return Ok(());
    };
    let line = sink.line.borrow().clone();
    let mut merged = false;
    // Only while the pane still shows this document: it may move on while this waits for the
    // lock and the reads, and its editor's snapshot is then another document's, which must
    // not be stored as this one (nor this one's blobs merged into it). Nothing is written
    // then; what was stored stands.
    let compacted = store
        .compact(
            line.as_deref(),
            |blob| merged |= claim.stands() && handle.collab_receive(blob),
            || {
                // Not a document this editor cannot show: what is stored opens here, up to
                // the change it lacks, and the snapshot would not.
                let shows_it = claim.stands() && !handle.is_collaboration_poisoned();
                if shows_it { handle.collab_snapshot() } else { None }
            },
        )
        .await?;
    change_received(doc_id);
    match compacted {
        Compacted::Published { generation, line } => {
            sink.publish(generation, Some(line));
            if merged {
                log::info!("local-first: {doc_id}: took in what another tab stored");
                crate::sync::stored_work_merged(doc_id);
            }
        }
        Compacted::LineMoved => adopt_moved_line(doc_id).await?,
        Compacted::Nothing => {}
    }
    Ok(())
}

/// Shared body-doc attach for a chapter or a note (they differ only in `kind`'s
/// legacy-content seed loader). Adopts a local doc if one exists (guest + delta
/// replay + compaction), else seeds a fresh host doc from `seed_content`.
///
/// Returns the sink of the session it attached, whether or not the pane is still on it
/// ([`register_body_session`] decides, and knows from the sink if anything was typed), or
/// `None` when none was attached (superseded before that, or content outside the staged
/// collab scope).
async fn attach_claimed(
    claim: Claim,
    handle: &EditorHandle,
    book_id: &str,
    doc_id: &str,
    seed_content: Option<&str>,
    kind: BodyKind,
) -> StorageResult<Option<Rc<OutboundSink>>> {
    // Superseded before it began: the editor is another attach's already.
    if !claim.stands() {
        return Ok(None);
    }
    // Detach any prior session before touching the editor model.
    handle.stop_collaboration();

    let store = DocStore::open(doc_id).await?;

    // Read, adopted (or seeded) and compacted as one step: what another tab appends in
    // between would be swept by this compaction, and two tabs seeding one new body at
    // once would make two documents of it. The editor work inside is synchronous.
    crate::doc_lock::locked(doc_id, attach_body_locked(claim, handle, book_id, &store, seed_content, kind)).await
}

/// [`attach_claimed`], by the claim `surface` has on `doc_id` now.
#[cfg(test)]
async fn attach_body_inner(
    surface: SurfaceId,
    handle: &EditorHandle,
    doc_id: &str,
    seed_content: &str,
    kind: BodyKind,
) -> StorageResult<Option<Rc<OutboundSink>>> {
    let claim = claim_on(surface, doc_id).expect("claimed first");
    handle.set_read_only(true); // As `attach_body` does.
    attach_claimed(claim, handle, "book", doc_id, Some(seed_content), kind).await
}

/// [`attach_claimed`]'s step under the document's lock.
///
/// The pane may move on at any await, and the editor holds another document then (or this
/// one again, for another attach: [`Claim`]). Up to the moment the stored document is put
/// in the editor, that ends the step with nothing written. After it, the editor's copy is
/// only read while the claim stands; what was typed into it before the pane left is in the
/// sink, and is stored before the lock is let go ([`OutboundSink::settle`]).
async fn attach_body_locked(
    claim: Claim,
    handle: &EditorHandle,
    book_id: &str,
    store: &DocStore,
    seed_content: Option<&str>,
    kind: BodyKind,
) -> StorageResult<Option<Rc<OutboundSink>>> {
    let doc_id = store.doc_id();
    // One-time recovery for documents written before the surface-binding fix: what is
    // stored once it is over is this body's document.
    body_docs_swept(&store.backend).await?;
    // What was typed as an earlier page went away, and is not in the stored document yet.
    crate::unstored::restore_unlocked(store).await;

    loop {
        // The line before the copy, as a replacement writes them ([`DocStore::replace_unlocked`]).
        let mut line = store.read_line().await?;
        let mut absent = false;
        let loaded = match store.load_whole().await? {
            Stored::Whole(doc) => Some(doc),
            Stored::Absent => {
                absent = true;
                None
            }
            Stored::Torn => None,
        };
        // Its text did not come, and nothing is stored. Made on this device and never
        // written in, it is empty; any other's text is elsewhere, and is not a blank.
        let seed_content = match seed_content {
            None if absent && !server_cannot_read(doc_id) && body_shares_server_history(doc_id).await? => Some(""),
            seed_content => seed_content,
        };
        if loaded.is_some() && line.is_none() {
            // Stored before lines were: give it one, so what is typed now can be told from
            // another document's from here on.
            let new = new_line();
            store.backend.put(&store.line_key(), new.as_bytes()).await?;
            line = Some(new);
        }

        // Superseded while the backend was opening, the lock was another's or the store was
        // read (the wide window in practice): everything below would put this document into
        // an editor that shows another.
        if !claim.stands() {
            return Ok(None);
        }

        let Some(persisted) = loaded else {
            // (An edit the store refused has nothing to go into: it stays listed.)
            let Some(seed_content) = seed_content else { return Ok(no_text_to_show(claim, handle)) };
            if !absent {
                keep_before_seeding(store, &[]).await?;
                if !claim.stands() {
                    return Ok(None);
                }
            }
            return seed_and_host_kind(claim, handle, book_id, store, seed_content, kind).await;
        };
        // With what an earlier pane typed into it and the store refused.
        let mut persisted = persisted;
        let refused = refused_on(doc_id, line.as_deref());
        persisted.deltas.extend(refused.iter().map(|edit| edit.typed.delta.to_vec()));
        let sink = OutboundSink::new(store.clone(), book_id);
        // Stored already, on this line: what is typed before the compaction below is done
        // continues it.
        *sink.line.borrow_mut() = line.clone();
        let out = sink.clone();
        // The author may have clicked into the text shown while this waited.
        let opened = crate::pages::editor_utils::keeping_caret(handle, || {
            if handle
                .start_collaboration_guest(&persisted.snapshot, move |delta| out.record(delta))
                .is_err()
            {
                return false;
            }
            // Replay the persisted delta log to reach the last-saved content.
            // `collab_receive` integrates without re-broadcasting, so `sink` stays
            // untouched here.
            for delta in &persisted.deltas {
                handle.collab_receive(delta);
            }
            true
        });
        // A delta of its log this build cannot show, though the snapshot opened: the editor
        // shows the text up to it, and what is typed into this session goes nowhere
        // ([`check_editable`]). (No typing yet: the editor is still shut.)
        let stuck = opened && handle.is_collaboration_poisoned();
        if stuck {
            handle.stop_collaboration();
        }
        if !opened || stuck {
            // Base snapshot unreadable / out of the staged collab scope — the
            // editor is still untouched, so re-seed from REST and host afresh. What is
            // stored may be all there is of what was written here: kept first, and if it
            // cannot be, it is not replaced.
            let Some(seed_content) = seed_content else {
                if stuck && claim.stands() {
                    hold_read_only(claim.surface, handle);
                    set_seed_stall(claim.surface, Some(NotAttached::NotEditable));
                    return Ok(None);
                }
                return Ok(no_text_to_show(claim, handle));
            };
            if let Err(e) = keep_before_seeding(store, &refused).await {
                if stuck && claim.stands() {
                    // The server's text, as for any copy that could not be opened.
                    crate::pages::editor_utils::keeping_caret(handle, || kind.seed_editor(handle, seed_content));
                }
                return Err(e);
            }
            if !claim.stands() {
                return Ok(None);
            }
            return seed_and_host_kind(claim, handle, book_id, store, seed_content, kind).await;
        }
        // Typing has a document to go into from here on, buffered in the sink until that
        // document is stored.
        open_for_typing(claim, handle, book_id);
        // Compact the replayed session into a fresh generation snapshot: bounds
        // the log and gives this session's future deltas a clean base + prefix.
        // Nothing to merge: the lock has been held since the read.
        //
        // Only with this document's own snapshot: while the claim stands, and only if the
        // editor has one to give. Otherwise nothing is written over what is stored, which
        // is all there is of the edits in its log.
        let compacted = store
            .compact_unlocked(line.as_deref(), |_| {}, || if claim.stands() { handle.collab_snapshot() } else { None })
            .await;
        let stored = match compacted {
            Ok(Compacted::Published { generation, line }) => {
                refused_are_stored(&refused);
                sink.settle(generation, Some(line)).await
            }
            Ok(Compacted::LineMoved) => false,
            other => {
                if let Err(e) = other {
                    log::warn!("local-first: {doc_id}: not compacted, its log stands: {e}");
                }
                let generation = store.read_manifest().await?.unwrap_or_else(|| next_gen(None));
                sink.settle(generation, line).await
            }
        };
        if stored {
            return Ok(Some(sink));
        }
        // Another tab put a different document in its place since the read above: possible
        // only where nothing takes the lock ([`crate::doc_lock`]). What was typed meanwhile
        // belongs to the one that was read, so it is kept aside with it, and the pane, if it
        // is still here, takes the one stored now: until that is read and in the editor,
        // what is typed would again be replaced with the text under it.
        shut_for_typing(claim, handle);
        keep_typed_aside(store, &persisted, &sink).await?;
        if !claim.stands() {
            return Ok(None);
        }
    }
}

/// What is stored for `store`'s body does not open here and is about to be replaced with a
/// new document: keep it ([`keep_unopened`]), with the edits to it the store has `refused`.
async fn keep_before_seeding(store: &DocStore, refused: &[Rc<Edit>]) -> StorageResult<()> {
    let deltas: Vec<Vec<u8>> = refused.iter().map(|edit| edit.typed.delta.to_vec()).collect();
    if keep_unopened(store, &deltas).await? {
        refused_are_stored(refused);
        announce_rescues().await;
    }
    Ok(())
}

/// Whether the server said it cannot read body `doc_id` of the open project.
fn server_cannot_read(doc_id: &str) -> bool {
    crate::local_book::node_of_body(doc_id)
        .is_some_and(|node| rinch_core::untracked(|| crate::unreadable::is(&node)))
}

/// The server cannot read this body, or could not be asked for it, and this device holds no
/// copy that opens: there is no text to show, and a document made here would be a blank
/// passing for it. Nothing is stored, the editor takes no typing, and the page says why
/// ([`NotAttached::Unreadable`]).
fn no_text_to_show(claim: Claim, handle: &EditorHandle) -> Option<Rc<OutboundSink>> {
    if claim.stands() {
        hold_read_only(claim.surface, handle);
        set_seed_stall(claim.surface, Some(NotAttached::Unreadable));
    }
    None
}

/// Keep what is buffered in `sink`, typed into `base`, as a rescued copy, unless the
/// document stored in `base`'s place holds all of it.
async fn keep_typed_aside(store: &DocStore, base: &PersistedDoc, sink: &OutboundSink) -> StorageResult<()> {
    let mut copy = PersistedDoc { snapshot: base.snapshot.clone(), deltas: base.deltas.clone() };
    loop {
        // Again after each copy kept, which awaits.
        let typed = std::mem::take(&mut *sink.pending.borrow_mut());
        if typed.is_empty() {
            return Ok(());
        }
        copy.deltas.extend(typed.iter().map(|t| t.delta.to_vec()));
        let done = || typed.iter().for_each(Typed::stored);
        if let Some(stored) = store.load().await?
            && body_adds_nothing(&copy, &stored, true)
        {
            done();
            continue;
        }
        rescue_locked(store.doc_id(), keep_stored_copy(&store.backend, store.doc_id(), &copy)).await?;
        done();
        announce_rescues().await;
    }
}

/// Attach local-first persistence to `handle` for note `note_id` — the note-body
/// mirror of [`attach_chapter`] (doc-id `note:{note_id}`, same collab byte seam,
/// same dual-write). Seeds from `seed_content` (the REST-fetched note body) when no
/// local document exists yet. Note *structure* (title/color/tree position) is not a
/// body concern — it lives in the `book:` doc (see [`crate::local_book`]).
pub fn attach_note(
    surface: SurfaceId,
    handle: EditorHandle,
    book_id: String,
    note_id: String,
    seed_content: Option<String>,
) {
    // By the node's body name, as for a chapter (phase P, P7b). A bodiless note edits
    // `note:{id}` here and is given that name when text is first written into it
    // (`name_pending`); it syncs from then on.
    use crate::local_project::BodyOpen;
    if !structure_is_open(&book_id) {
        drop_unwritten_names();
        hold_read_only(surface, &handle);
        if seed_content.is_none() {
            set_seed_stall(surface, Some(NotAttached::Unreadable));
        }
        return;
    }
    match crate::local_project::body_to_open(&book_id, &note_id, BodyKind::Note) {
        BodyOpen::Named(doc) => {
            drop_unwritten_names();
            attach_note_body(surface, handle, book_id, doc, seed_content);
        }
        BodyOpen::NameOnSave(doc) => {
            expect_name(&doc, &book_id, &note_id);
            // It has no text anywhere yet, whether or not the server could be asked.
            let unreadable = rinch_core::untracked(|| crate::unreadable::is(&note_id));
            let seed_content = seed_content.or_else(|| (!unreadable).then(String::new));
            attach_note_body(surface, handle, book_id, doc, seed_content);
        }
        BodyOpen::NoText => {
            drop_unwritten_names();
            hold_read_only(surface, &handle);
        }
    }
}

fn attach_note_body(surface: SurfaceId, handle: EditorHandle, book_id: String, doc_id: String, seed_content: Option<String>) {
    STRANDED.with(|s| s.borrow_mut().remove(&doc_id));
    crate::local_book::clear_notice(crate::local_project::NO_TEXT_NOTICE);
    attach_body(surface, handle, book_id, doc_id, seed_content, BodyKind::Note);
}

/// Which editor loader seeds a fresh body doc (chapter vs note). The two differ only
/// in the legacy-content fallback (`load_chapter_content` / `load_note_content`); the
/// CRDT collab seam and dual-write are identical.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    Chapter,
    Note,
}

impl BodyKind {
    fn seed_editor(self, handle: &EditorHandle, seed_content: &str) {
        match self {
            BodyKind::Chapter => {
                crate::pages::editor_utils::load_chapter_content(handle, seed_content)
            }
            BodyKind::Note => crate::pages::editor_utils::load_note_content(handle, seed_content),
        }
    }
}

/// Fresh-doc path: seed the editor from the REST content, project it onto a new
/// CRDT as host, and publish the initial snapshot.
async fn seed_and_host_kind(
    claim: Claim,
    handle: &EditorHandle,
    book_id: &str,
    store: &DocStore,
    seed_content: &str,
    kind: BodyKind,
) -> StorageResult<Option<Rc<OutboundSink>>> {
    crate::pages::editor_utils::keeping_caret(handle, || kind.seed_editor(handle, seed_content));

    let sink = OutboundSink::new(store.clone(), book_id);
    let out = sink.clone();
    let snapshot = match handle.start_collaboration_host(move |delta| out.record(delta)) {
        Ok(snapshot) => snapshot,
        Err(e) => {
            // Content outside the staged collab scope (a task list). Leave the editor in
            // normal REST-only mode — no local doc, no regression to editing/autosave where
            // REST carries the body.
            //
            // Where it does not (a cut-over book with sync on) this is the silent
            // half of the invisible-write bug: nothing downstream fails, so nothing
            // downstream says anything. Record it so the page can. See `seed_stall`.
            log::warn!(
                "local-first: {}: no body sync — the editor's content could not start a \
                 collaboration session: {e}",
                store.doc_id()
            );
            set_seed_stall(claim.surface, Some(NotAttached::Unsupported(e.to_string())));
            handle.stop_collaboration();
            return Ok(None);
        }
    };
    *sink.base.borrow_mut() = Some(snapshot.as_slice().into());
    open_for_typing(claim, handle, book_id);
    // What it was seeded with, first: what the author types from here on is the difference,
    // carried onto the server's copy should that replace this one ([`install_server_body`]).
    // Best effort: without it the body attaches all the same, and a 409 keeps this copy
    // aside as before.
    if let Err(e) = record_seed_in(&store.backend, store.doc_id(), &snapshot).await {
        log::warn!("local-first: {}: could not store what it was seeded with: {e}", store.doc_id());
    }
    // A document of its own (nothing readable was stored), so a line of its own. The
    // caller holds the lock ([`attach_claimed`]). The snapshot was taken as the host
    // started, before anything was awaited: it is this document's wherever the pane is now.
    let (generation, line) = store.replace_unlocked(&snapshot).await?;
    sink.settle(generation, Some(line)).await;
    Ok(Some(sink))
}

// ── Surface-binding tests ────────────────────────────────────────────────────
//
// The race these guard against lives on web (`spawn_local` + IndexedDB); natively the
// storage futures resolve on first poll, so an attach runs start-to-finish
// synchronously and the window never opens. These test the decision function itself —
// the thing every continuation consults — rather than trying to stage a race that
// cannot occur on this target.

#[cfg(test)]
#[path = "local_store_unopened_tests.rs"]
mod unopened;

#[cfg(test)]
mod surface_tests {
    use super::*;

    // Panes 1, 2, … are surfaces (P10b, `docs/phase-p10-panes.md` §7.1). The binding is
    // thread-local and the tests share threads, so each test uses its own surface ids and
    // documents.

    #[test]
    fn the_latest_attach_owns_the_surface() {
        assert!(claim_surface(101, "chapter:a"));
        assert!(surface_holds(101, "chapter:a"));

        // The author clicks another chapter while chapter:a is still attaching.
        assert!(claim_surface(101, "chapter:b"));
        assert!(
            !surface_holds(101, "chapter:a"),
            "chapter:a's continuation must abandon itself — resuming would load its \
             content into the editor now showing chapter:b, and the autosave would \
             then persist it over chapter:b"
        );
        assert!(surface_holds(101, "chapter:b"));
        // And from a scene to a note in the same pane: one surface, whatever it shows.
        assert!(claim_surface(101, "note:n1"));
        assert!(!surface_holds(101, "chapter:b"));
        release_surface(101);
    }

    #[test]
    fn two_panes_never_supersede_each_other() {
        assert!(claim_surface(111, "chapter:p1"));
        assert!(claim_surface(112, "note:p2"));
        assert!(
            surface_holds(111, "chapter:p1"),
            "they are separate editors with separate handles: opening a note in one pane \
             must not abandon another pane's in-flight attach"
        );
        assert!(surface_holds(112, "note:p2"));
        assert_eq!(open_bound(&[111, 112]), vec!["chapter:p1", "note:p2"]);
        release_surface(111);
        release_surface(112);
    }

    /// Q3 = (c), §7.3 rule 5: a document bound to one surface is refused to another, and a
    /// refused claim binds nothing (the second pane keeps what it held, and never holds a
    /// second writer of the document).
    #[test]
    fn a_document_bound_to_one_surface_is_refused_to_another() {
        assert!(claim_surface(121, "chapter:once"));
        assert!(claim_surface(122, "note:other"));
        assert!(!claim_surface(122, "chapter:once"), "a second binding is refused");
        assert!(surface_holds(122, "note:other"), "and binds nothing: the pane keeps what it held");
        assert!(!surface_holds(122, "chapter:once"));
        assert!(surface_holds(121, "chapter:once"), "the first binding is untouched");
        // Re-claiming on the surface that holds it is no second binding.
        assert!(claim_surface(121, "chapter:once"));
        // Held read-only (`""`) on any number of surfaces is never a conflict.
        assert!(claim_surface(123, ""));
        assert!(claim_surface(124, ""));
        // Once the first lets it go, the other may take it.
        assert!(claim_surface(121, "chapter:next"));
        assert!(claim_surface(122, "chapter:once"));
        for s in 121..=124 {
            release_surface(s);
        }
    }

    /// A closed pane's continuation abandons: its surface holds nothing once released.
    #[test]
    fn a_closed_panes_continuation_abandons() {
        assert!(claim_surface(131, "chapter:closing"));
        release_surface(131);
        assert!(!surface_holds(131, "chapter:closing"));
        assert!(!bound_anywhere("chapter:closing"));
        assert!(claim_surface(132, "chapter:closing"), "and the document is free for another pane");
        release_surface(132);
    }

    fn open_bound(surfaces: &[SurfaceId]) -> Vec<String> {
        BOUND.with(|b| surfaces.iter().filter_map(|s| b.borrow().get(s).map(|d| d.doc_id.clone())).collect())
    }

    /// P7b review round 2: a bodiless note opened waits for its name; another note
    /// opened drops the wait only if nothing was written into it (written text is named
    /// or kept aside, never forgotten); a session registers with sync only once named.
    #[test]
    fn a_waiting_body_is_kept_until_named_once_text_is_written() {
        expect_name("note:a", "b", "a");
        assert!(name_is_pending("note:a"), "opened bodiless: not synced until named");
        // Nothing typed, another note opened: the wait is dropped.
        expect_name("note:b", "b", "b");
        assert!(!name_is_pending("note:a"));
        // Text written into note:b (the flag `note_text_written` sets before scheduling).
        PENDING_NAMES.with(|p| p.borrow_mut().get_mut("note:b").unwrap().edited = true);
        expect_name("note:c", "b", "c");
        drop_unwritten_names();
        assert!(name_is_pending("note:b"), "written text is never dropped unnamed");
        assert!(!name_is_pending("note:c"));
        // An edit to a body nobody waits on schedules nothing.
        note_text_written("note:other");
        assert!(!name_is_pending("note:other"));
    }

    /// Once named, the text written before the name is synced whichever way it can be:
    /// through the open editor, by the attach still running, or headless.
    #[test]
    fn a_named_body_is_synced_open_attaching_or_closed() {
        assert_eq!(after_naming(true, false, true), AfterNaming::RegisterOpen);
        assert_eq!(after_naming(true, false, false), AfterNaming::RegisterOpen, "named elsewhere, still open");
        assert_eq!(after_naming(false, true, true), AfterNaming::AttachRegisters);
        assert_eq!(after_naming(false, false, true), AfterNaming::DeliverClosed);
        assert_eq!(after_naming(false, false, false), AfterNaming::Nothing);
    }

    #[test]
    fn an_unclaimed_surface_holds_nothing() {
        // A doc-id that was never claimed is never treated as current.
        assert!(!surface_holds(199, "note:never-claimed"));
    }
}

// ── Durability proof (native): seed → persist → drop → reload → identical ─────

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::future::Future;
    use std::rc::Rc;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    use rinch_editor_collab::CollabSession;
    use rinch_editor_core::serialize::DocNode;
    use rinch_editor_core::{EditorState, Schema};

    /// Single-poll block-on: the `FsStore` futures resolve on first poll (see
    /// rinch-storage native docs), so one poll drives a composed chain to `Ready`.
    fn block_on<F: Future>(fut: F) -> F::Output {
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

    fn node_from_json(schema: &Schema, json: &str) -> rinch_editor_core::Node {
        let doc: DocNode = serde_json::from_str(json).expect("valid DocNode json");
        schema.node_from_doc(&doc).expect("node from doc")
    }

    /// The gate the 2026-08-29 loss earned: a device holding work the server has never
    /// seen still has it after the §D8 resolution replaces its document.
    ///
    /// The rescue keeps the live generation as persisted — base snapshot plus every
    /// delta — because the deltas are where unsent keystrokes live; a snapshot-only
    /// rescue would have preserved a document that stops exactly where the lost
    /// chapter did.
    #[test]
    fn a_replaced_document_leaves_this_devices_copy_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        let store = DocStore::with_backend(backend.clone(), "chapter:lost");
        let generation = block_on(store.publish_snapshot(b"base snapshot")).unwrap();
        block_on(store.append_delta(&generation, 1, b"unsent keystrokes")).unwrap();
        block_on(store.append_delta(&generation, 2, b"more unsent text")).unwrap();

        assert!(block_on(preserve_local_copy_in(&backend, "chapter:lost")).unwrap());

        let kept = block_on(read_rescued_copy_in(&backend, "chapter:lost", "r0001"))
            .unwrap()
            .expect("the rescue is readable");
        assert_eq!(kept.snapshot, b"base snapshot");
        assert_eq!(
            kept.deltas,
            vec![b"unsent keystrokes".to_vec(), b"more unsent text".to_vec()],
            "the deltas are the unsent work; a snapshot alone is not a rescue"
        );

        assert_eq!(
            block_on(rescued_copies_in(&backend)).unwrap(),
            vec![("chapter:lost".to_string(), "r0001".to_string())]
        );
    }

    /// A rescue is only useful if the author can read it back, so the stored
    /// generation must project to the same text the editor would have shown — deltas
    /// replayed, not just the base snapshot.
    #[test]
    fn a_rescued_copy_projects_back_to_its_text() {
        let schema = Rc::new(Schema::starter_kit());
        let seed = node_from_json(
            &schema,
            r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"the sentence that reached the server"}]}]}"#,
        );
        let edited = node_from_json(
            &schema,
            r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"the sentence that reached the server, and the one that did not"}]}]}"#,
        );

        let state = EditorState::create(
            schema.clone(),
            seed.clone(),
            rinch_editor_core::default_plugins(),
        );
        let mut session = CollabSession::new(&state).expect("project seed");
        let snapshot = session.snapshot();
        session
            .record_local(&schema, &seed, &edited)
            .expect("project edit");
        let delta = session.save_incremental().expect("encode the edit");

        let rescued = PersistedDoc {
            snapshot,
            deltas: vec![delta],
        };
        let json = project_rescue(&rescued).expect("a rescue projects back");
        assert!(
            json.contains("and the one that did not"),
            "the unsent edit must survive the round trip: {json}"
        );
    }

    /// A device must be able to answer "is this book cut over" before it can ask the
    /// server.
    ///
    /// Under cutover, body edits reach the server through sync and nothing else. A
    /// device that starts offline and has no cached answer treats the book as
    /// git-backed, takes the REST path, and reports an ordinary "Saved" for text that
    /// is going nowhere — so the answer has to survive a restart, and a chapter's
    /// compaction, which is what took the metadata beside a document before.
    /// A book held for an upgrade must still say how much it is keeping after the app
    /// restarts — and opening a chapter (which compacts it) must not forget that.
    /// P7b: a note saved while its project had not loaded is kept, the latest per note,
    /// across a restart, and listed for its own book only.
    #[test]
    fn a_note_save_waiting_for_its_project_survives_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(queue_note_save_in(&backend, "bk", "n1", b"first")).unwrap();
        block_on(queue_note_save_in(&backend, "bk", "n1", b"latest")).unwrap();
        block_on(queue_note_save_in(&backend, "bk", "n2", b"other")).unwrap();
        block_on(queue_note_save_in(&backend, "bk2", "n9", b"elsewhere")).unwrap();
        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        assert_eq!(
            block_on(queued_note_saves_in(&reopened, "bk")).unwrap(),
            vec![("n1".to_string(), b"latest".to_vec()), ("n2".to_string(), b"other".to_vec())]
        );
    }

    #[test]
    fn a_stored_save_forgets_its_record_only_while_it_is_the_latest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(queue_note_save_in(&backend, "bk", "n1", b"first")).unwrap();
        block_on(queue_note_save_in(&backend, "bk", "n1", b"second")).unwrap();
        // The first save's project is stored: the second is not yet, and keeps its record.
        block_on(forget_queued_note_save_if_in(&backend, "bk", "n1", b"first")).unwrap();
        assert_eq!(
            block_on(queued_note_saves_in(&backend, "bk")).unwrap(),
            vec![("n1".to_string(), b"second".to_vec())]
        );
        block_on(forget_queued_note_save_if_in(&backend, "bk", "n1", b"second")).unwrap();
        assert!(block_on(queued_note_saves_in(&backend, "bk")).unwrap().is_empty());
    }

    #[test]
    fn the_unsent_set_survives_a_restart_and_a_compaction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(remember_unsent_in(&backend, "chapter:c1", "book-a")).unwrap();
        block_on(remember_unsent_in(&backend, "book:book-a", "book-a")).unwrap();

        let store = DocStore::with_backend(backend.clone(), "chapter:c1");
        block_on(store.publish_snapshot(b"one")).unwrap();
        block_on(store.publish_snapshot(b"two")).unwrap();

        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        assert_eq!(
            block_on(unsent_docs_in(&reopened)).unwrap(),
            vec![
                ("book:book-a".to_string(), "book-a".to_string()),
                ("chapter:c1".to_string(), "book-a".to_string()),
            ]
        );
    }

    #[test]
    fn the_cutover_answer_survives_a_restart_and_a_compaction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(remember_cutover_in(&backend, "book-a", true)).unwrap();
        block_on(remember_cutover_in(&backend, "book-b", false)).unwrap();

        // Opening a chapter in that book: reconstruct, then compact.
        let store = DocStore::with_backend(backend.clone(), "chapter:probe");
        block_on(store.publish_snapshot(b"one")).unwrap();
        block_on(store.publish_snapshot(b"two")).unwrap();

        // A fresh backend over the same directory is what a restart looks like.
        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        assert_eq!(
            block_on(cut_over_books_in(&reopened)).unwrap(),
            vec!["book-a".to_string()],
            "the cut-over book must still be known, and a book that never was must not              be invented"
        );

        // Reversible: the flag can be taken off a book, and this device must stop
        // treating sync as the only way its writing leaves.
        block_on(remember_cutover_in(&reopened, "book-a", false)).unwrap();
        assert!(
            block_on(cut_over_books_in(&reopened)).unwrap().is_empty(),
            "moving a book back must clear the cached answer"
        );
    }

    /// Compaction must not take the metadata stored beside a document with it.
    ///
    /// Opening a chapter compacts it, and the sweep used to delete everything under the
    /// doc prefix that was not the live generation — including `origin` (§D8's
    /// provenance flag) and `server-fingerprint`. So a client forgot it shared history
    /// with the server every time its author opened a chapter.
    #[test]
    fn compaction_keeps_the_metadata_beside_a_document() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let store = DocStore::with_backend(backend.clone(), "chapter:probe");
        block_on(store.publish_snapshot(b"one")).unwrap();
        block_on(backend.put("chapter:probe/origin", b"synced")).unwrap();
        block_on(backend.put("chapter:probe/server-fingerprint", b"abc")).unwrap();
        // What opening the chapter again does (reconstruct, then compact).
        block_on(store.publish_snapshot(b"two")).unwrap();
        let origin = block_on(backend.get("chapter:probe/origin")).unwrap();
        let fp = block_on(backend.get("chapter:probe/server-fingerprint")).unwrap();
        assert!(
            origin.is_some(),
            "the provenance flag must survive compaction, or §D8's first gate is \
             always wrong after a chapter is opened"
        );
        assert!(fp.is_some(), "so must the headless sweep's bookkeeping");

        // Old generations still go.
        assert!(
            block_on(backend.get("chapter:probe/g0/snapshot")).unwrap().is_none(),
            "the superseded generation is still swept"
        );
    }

    /// A projected-and-never-edited document is disposable when the canonical copy
    /// replaces it; one carrying any change the canonical lacks is not.
    #[test]
    fn only_a_document_the_canonical_already_covers_is_disposable() {
        use automerge::{AutoCommit, ROOT, transaction::Transactable};
        let build = |title: &str| {
            let mut doc = AutoCommit::new();
            doc.put(ROOT, "title", title).unwrap();
            doc
        };
        // Independently built, same content: unrelated histories, nothing to lose.
        assert!(adds_nothing(&build("same"), &build("same")));
        // This device edited it.
        assert!(!adds_nothing(&build("edited"), &build("same")));
        // This device holds an extra entry the canonical copy has not heard of.
        let mut extra = build("same");
        extra.put(ROOT, "chapter", "unsent").unwrap();
        assert!(!adds_nothing(&extra, &build("same")));
    }

    /// Publishing a new generation sweeps the old one — the rescue must live outside
    /// the doc prefix or the replacement it exists to survive would collect it.
    #[test]
    fn a_rescue_survives_the_replacement_that_follows_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        let store = DocStore::with_backend(backend.clone(), "chapter:lost");
        let generation = block_on(store.publish_snapshot(b"ours")).unwrap();
        block_on(store.append_delta(&generation, 1, b"unsent")).unwrap();
        block_on(preserve_local_copy_in(&backend, "chapter:lost")).unwrap();

        // What `install_server_body` does next.
        block_on(store.publish_snapshot(b"the server's copy")).unwrap();

        let kept = block_on(read_rescued_copy_in(&backend, "chapter:lost", "r0001"))
            .unwrap()
            .expect("the rescue outlives the sweep");
        assert_eq!(kept.snapshot, b"ours");
        assert_eq!(kept.deltas, vec![b"unsent".to_vec()]);
    }

    /// A browser can be shared by several accounts: a rescued copy says whose it is, and
    /// is listed only for that account (P7d review round 2). One from before the account
    /// was recorded is listed for everyone, as it was; a copy of an account's book list is
    /// that account's.
    #[test]
    fn a_tab_stores_nothing_once_another_tab_signs_in_as_someone_else() {
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let gate: Rc<dyn Store> = Rc::new(AccountGate { inner: disk.clone() });

        crate::account::take_account_for_test(Some("alice"));
        block_on(gate.put("chapter:a/before", b"hers")).unwrap();
        // Another tab: signed out, then someone else signed in.
        crate::account::other_tab_for_test(None);
        crate::account::other_tab_for_test(Some("bob"));
        assert!(block_on(gate.put("chapter:a/after", b"typed in between")).is_err());
        assert!(block_on(gate.delete("chapter:a/before")).is_err());
        assert_eq!(block_on(disk.get("chapter:a/after")).unwrap(), None, "nothing stored for alice");
        assert_eq!(
            block_on(gate.get("chapter:a/before")).unwrap().as_deref(),
            Some(&b"hers"[..]),
            "what she stored before stays"
        );
        // Signed in as someone else here too: this tab may store again.
        crate::account::take_account_for_test(Some("bob"));
        block_on(gate.put("chapter:b/x", b"his")).unwrap();
    }

    #[test]
    fn a_rescued_copy_is_listed_only_for_the_account_that_kept_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        crate::account::sign_in_for_test(None);
        block_on(preserve_local_bytes_in(&backend, "chapter:old", b"untagged")).unwrap();
        crate::account::sign_in_for_test(Some("alice"));
        block_on(preserve_local_bytes_in(&backend, "chapter:a", b"alice's")).unwrap();
        block_on(preserve_local_bytes_in(&backend, "user:alice", b"alice's list")).unwrap();
        crate::account::sign_in_for_test(Some("bob"));
        block_on(preserve_local_bytes_in(&backend, "chapter:b", b"bob's")).unwrap();
        crate::account::sign_in_for_test(None);

        let names = |account: Option<&str>| -> Vec<String> {
            block_on(rescued_copies_of_in(&backend, account))
                .unwrap()
                .into_iter()
                .map(|(doc, _)| doc)
                .collect()
        };
        assert_eq!(names(Some("alice")), ["chapter:a", "chapter:old", "user:alice"]);
        assert_eq!(names(Some("bob")), ["chapter:b", "chapter:old"]);
        assert_eq!(names(None), ["chapter:old"], "nobody signed in sees no account's copies");
        // Every copy is still there, whoever may see it.
        assert_eq!(block_on(rescued_copies_in(&backend)).unwrap().len(), 4);
    }

    /// Two conflicts in a row keep two copies; the second must not overwrite the first.
    #[test]
    fn repeated_rescues_accumulate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        block_on(preserve_local_bytes_in(&backend, "book:b", b"first")).unwrap();
        block_on(preserve_local_bytes_in(&backend, "book:b", b"second")).unwrap();

        let copies = block_on(rescued_copies_in(&backend)).unwrap();
        assert_eq!(copies.len(), 2, "each conflict keeps its own copy");
        assert_eq!(
            block_on(read_rescued_copy_in(&backend, "book:b", "r0001"))
                .unwrap()
                .unwrap()
                .snapshot,
            b"first"
        );
        assert_eq!(
            block_on(read_rescued_copy_in(&backend, "book:b", "r0002"))
                .unwrap()
                .unwrap()
                .snapshot,
            b"second"
        );
    }

    /// Fixtures for the body-rescue tests: documents built as the editor builds them.
    struct Bodies {
        schema: Rc<Schema>,
    }

    impl Bodies {
        fn new() -> Self {
            Bodies { schema: Rc::new(Schema::starter_kit()) }
        }
        fn doc(&self, blocks: &str) -> rinch_editor_core::Node {
            node_from_json(&self.schema, &format!(r#"{{"type":"doc","content":[{blocks}]}}"#))
        }
        fn para(&self, text: &str) -> rinch_editor_core::Node {
            self.doc(&format!(r#"{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}"#))
        }
        fn session(&self, node: &rinch_editor_core::Node) -> CollabSession {
            let state = EditorState::create(self.schema.clone(), node.clone(), rinch_editor_core::default_plugins());
            CollabSession::new(&state).expect("project")
        }
        /// A document of its own holding `node` (what an editor seeded with it hosts).
        fn hosted(&self, node: &rinch_editor_core::Node) -> Vec<u8> {
            self.session(node).snapshot()
        }
        /// `snapshot` after the edit `from` → `to`, whole.
        fn edited(&self, snapshot: &[u8], from: &rinch_editor_core::Node, to: &rinch_editor_core::Node) -> Vec<u8> {
            let mut session = CollabSession::from_bytes(snapshot).expect("loads");
            session.record_local(&self.schema, from, to).expect("edit");
            session.snapshot()
        }
        /// What an editor seeded from the server's text (REST) hosts: the same content, a
        /// document of its own.
        fn seeded_from(&self, canonical: &[u8]) -> (Vec<u8>, rinch_editor_core::Node) {
            let served: DocNode = serde_json::from_str(&project_rescue(&whole(canonical.to_vec())).unwrap()).unwrap();
            let node = self.schema.node_from_doc(&served).unwrap();
            (self.hosted(&node), node)
        }
        /// The server's copy, written on another device.
        fn canonical(&self) -> Vec<u8> {
            self.edited(
                &self.hosted(&self.para("Written on device A.")),
                &self.para("Written on device A."),
                &self.para("Written on device A. And more."),
            )
        }
    }

    fn whole(snapshot: Vec<u8>) -> PersistedDoc {
        PersistedDoc { snapshot, deltas: Vec::new() }
    }

    /// What `later` (a whole document) holds that `earlier` (one too) does not, as a delta.
    fn delta_between(earlier: &[u8], later: &[u8]) -> Vec<u8> {
        use yrs::updates::decoder::Decode;
        use yrs::{ReadTxn, Transact};
        let load = |bytes: &[u8]| {
            let doc = yrs::Doc::new();
            doc.transact_mut().apply_update(yrs::Update::decode_v1(bytes).unwrap()).unwrap();
            doc
        };
        let before = load(earlier).transact().state_vector();
        load(later).transact().encode_diff_v1(&before)
    }

    /// A body this device only opened is seeded from the server's own text as a document
    /// of its own, so the server answers its first exchange 409 and its copy is installed
    /// in ours' place. Ours then holds nothing the server's lacks, and is not kept: the
    /// banner would announce "work that never reached the server" that is not there (seen
    /// on a fresh desktop). An empty copy holds nothing either, unless an edit made it so.
    /// Anything the author wrote, a mark included, is kept, and so is a copy that does not
    /// read back.
    #[test]
    fn a_body_only_opened_here_is_replaced_without_keeping_it() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let server = whole(canonical.clone());
        let (ours, seeded_node) = b.seeded_from(&canonical);
        assert!(body_adds_nothing(&whole(ours.clone()), &server, false), "only opened: nothing to keep");

        // Nothing at all (a body with no text yet), whatever the server holds: unless the
        // author emptied it here (an unsent edit), which is kept.
        let empty = b.hosted(&b.doc(r#"{"type":"paragraph"}"#));
        assert!(body_adds_nothing(&whole(empty.clone()), &server, false), "an empty copy holds nothing");
        assert!(!body_adds_nothing(&whole(empty), &server, true), "emptied here: kept");
        // The same text with an unsent edit (typed and undone) still holds nothing new.
        assert!(body_adds_nothing(&whole(ours.clone()), &server, true));

        // A sentence typed here is kept, and so is a mark.
        let typed = b.edited(&ours, &seeded_node, &b.para("Written on device A. And more. Only here."));
        assert!(!body_adds_nothing(&whole(typed), &server, false), "written here: kept");
        let bold = b.doc(
            r#"{"type":"paragraph","content":[{"type":"text","text":"Written on device A. And more.","marks":[{"type":"bold"}]}]}"#,
        );
        assert!(!body_adds_nothing(&whole(b.hosted(&bold)), &server, false), "a mark: kept");

        // So is a copy that does not read back.
        assert!(!body_adds_nothing(&whole(b"not a document".to_vec()), &server, false));
    }

    /// The decision reads every piece of the stored copy or keeps it: a delta that does not
    /// decode, or one waiting on a delta that is not there, must not hide the deltas after it
    /// (review round 1: a replay that stopped at the first bad piece read back as the
    /// server's text, and the typed sentence after it was dropped).
    #[test]
    fn a_copy_that_does_not_read_back_whole_is_kept() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let server = whole(canonical.clone());
        let now = b.para("Written on device A. And more.");
        let first = b.edited(&canonical, &now, &b.para("Written on device A. And more. Typed here."));
        let second = b.edited(
            &first,
            &b.para("Written on device A. And more. Typed here."),
            &b.para("Written on device A. And more. Typed here. Then this."),
        );
        let typed = delta_between(&canonical, &first);
        let then = delta_between(&first, &second);

        // Read whole, the copy is the server's plus the typed sentence: kept.
        let fine = PersistedDoc { snapshot: canonical.clone(), deltas: vec![typed.clone()] };
        assert!(!body_adds_nothing(&fine, &server, false));
        // An undecodable delta before it: kept all the same.
        let garbled = PersistedDoc { snapshot: canonical.clone(), deltas: vec![b"garbage".to_vec(), typed] };
        assert!(!body_adds_nothing(&garbled, &server, false), "a bad piece must not hide the typed sentence");
        // A delta whose dependency is missing: kept.
        let gap = PersistedDoc { snapshot: canonical.clone(), deltas: vec![then] };
        assert!(!body_adds_nothing(&gap, &server, false), "a delta waiting on a missing one is not nothing");
        // The server's own copy, read whole, holds nothing new.
        assert!(body_adds_nothing(&whole(canonical.clone()), &server, false));
        // The server's copy is read as an editor would show it: a piece of it waiting on a
        // missing update does not make ours, which holds what it shows, differ from it.
        let server_gap = PersistedDoc { snapshot: canonical.clone(), deltas: vec![delta_between(&first, &second)] };
        assert!(body_adds_nothing(&whole(canonical), &server_gap, false));
    }

    /// `keep_beside`, what `install_server_body` keeps before the server's copy replaces
    /// this device's: the stored copy and the editor's each only if it holds something the
    /// server's lacks, the editor's only if the stored one does not hold all of it.
    #[test]
    fn the_editors_copy_is_kept_only_if_it_holds_something_new() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (ours, seeded_node) = b.seeded_from(&canonical);
        let typed = b.edited(&ours, &seeded_node, &b.para("Written on device A. And more. Not stored yet."));
        let fresh = || {
            let dir = tempfile::tempdir().expect("tempdir");
            let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            (dir, backend)
        };
        let doc = "chapter:live";

        // Nothing stored, the editor holding only the seed: nothing kept.
        let (_dir, backend) = fresh();
        let did = block_on(keep_beside(&backend, doc, || Some(ours.clone()), &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::NothingNew);
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty());

        // The seed stored, the editor holding a sentence not stored yet: the editor's kept.
        let (_dir, backend) = fresh();
        block_on(DocStore::with_backend(backend.clone(), doc).publish_snapshot(&ours)).unwrap();
        let did = block_on(keep_beside(&backend, doc, || Some(typed.clone()), &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::Kept);
        let kept = block_on(rescued_copies_in(&backend)).unwrap();
        assert_eq!(kept.len(), 1);
        let copy = block_on(read_rescued_copy_in(&backend, doc, &kept[0].1)).unwrap().unwrap();
        assert!(project_rescue(&copy).unwrap().contains("Not stored yet."));

        // The sentence stored too: kept once (the stored copy holds the editor's).
        let (_dir, backend) = fresh();
        block_on(DocStore::with_backend(backend.clone(), doc).publish_snapshot(&typed)).unwrap();
        let did = block_on(keep_beside(&backend, doc, || Some(typed.clone()), &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::Kept);
        assert_eq!(block_on(rescued_copies_in(&backend)).unwrap().len(), 1);

        // Nothing at all: nothing to keep.
        let (_dir, backend) = fresh();
        let did = block_on(keep_beside(&backend, doc, || None, &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::NoCopy);
    }

    /// A store that records every call, to pin what `keep_beside` does in which order.
    struct Recording {
        inner: Rc<dyn Store>,
        calls: Rc<RefCell<Vec<String>>>,
    }

    impl Store for Recording {
        fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            self.calls.borrow_mut().push(format!("get {key}"));
            self.inner.get(key)
        }
        fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
            self.calls.borrow_mut().push(format!("put {key}"));
            self.inner.put(key, value)
        }
        fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
            self.calls.borrow_mut().push(format!("delete {key}"));
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            self.calls.borrow_mut().push(format!("list {prefix}"));
            self.inner.list(prefix)
        }
    }

    /// A store during one of whose calls for `doc` (or a rescued copy) the pane moves on, as
    /// it can on web, where every call is a real await: at the `at`th (from 0), `moves` runs,
    /// once.
    struct MovesOn {
        inner: Rc<dyn Store>,
        doc: &'static str,
        at: Cell<usize>,
        moves: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    impl MovesOn {
        fn called(&self, key: &str) {
            if key.starts_with(self.doc) || key.starts_with("_rescue/") {
                match self.at.get() {
                    0 => {
                        let moves = self.moves.borrow_mut().take();
                        if let Some(moves) = moves {
                            moves();
                        }
                    }
                    n => self.at.set(n - 1),
                }
            }
        }
    }

    impl Store for MovesOn {
        fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            self.called(key);
            self.inner.get(key)
        }
        fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
            self.called(key);
            self.inner.put(key, value)
        }
        fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
            self.called(key);
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            self.called(prefix);
            self.inner.list(prefix)
        }
    }

    /// P10b: one editor per pane, whatever it shows. A step that read the pane's session and
    /// then waited (a republish after a peer's change, the server's copy installed, another
    /// tab's copy taken) can find the pane on another document, at any of its reads. It must
    /// neither store that document's text as its own, nor keep it aside under its own name,
    /// nor put its own document in the editor.
    #[test]
    fn a_step_whose_pane_moved_on_touches_neither_the_editor_nor_the_store() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded) = b.seeded_from(&canonical);
        // Typed here since the seed, beside the server's text: the install carries it.
        let mine = b.edited(&seed, &seeded, &b.para("Written on device A. And more. Mine."));
        let next = b.hosted(&b.para("The next document."));
        let shown = |bytes: &[u8]| project_rescue(&whole(bytes.to_vec())).unwrap();

        for (surface, doc, step) in [
            (211, "chapter:moved-republish", "republish"),
            (212, "chapter:moved-adopt", "adopt"),
            // This tab's copy holds typing the stored one lacks: it is kept aside first.
            (215, "chapter:moved-adopt-keep", "adopt"),
            // With its seed the install carries; without one it keeps the copies aside.
            (213, "chapter:moved-carry", "install"),
            (214, "chapter:moved-keep", "install"),
        ] {
            for at in 0.. {
                let dir = tempfile::tempdir().expect("tempdir");
                let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
                let handle = crate::rinch_backend::create_editor();
                handle.start_collaboration_guest(&mine, |_| {}).expect("opens");
                let moved = Rc::new(Cell::new(false));
                let moves = {
                    let (handle, next, moved) = (handle.clone(), next.clone(), moved.clone());
                    move || {
                        assert!(claim_surface(surface, "note:the-next"));
                        handle.start_collaboration_guest(&next, |_| {}).expect("opens");
                        moved.set(true);
                    }
                };
                let on_disk = DocStore::with_backend(disk.clone(), doc);
                let stored_first = if doc == "chapter:moved-adopt-keep" { &canonical } else { &mine };
                let (generation, line) = block_on(on_disk.replace_unlocked(stored_first)).unwrap();
                if doc == "chapter:moved-carry" {
                    block_on(record_seed_in(&disk, doc, &seed)).unwrap();
                }
                let backend: Rc<dyn Store> = Rc::new(MovesOn {
                    inner: disk.clone(),
                    doc,
                    at: Cell::new(at),
                    moves: RefCell::new(Some(Box::new(moves))),
                });
                use_test_backend(backend.clone());
                let sink = OutboundSink::new(DocStore::with_backend(backend.clone(), doc), "book");
                // For "adopt", this tab's line is not the stored one: another tab moved it.
                sink.publish(generation, Some(if step == "adopt" { "an older line".to_string() } else { line }));
                assert!(claim_surface(surface, doc));
                register_body_session(BodySession {
                    doc_id: doc.to_string(),
                    book_id: "book".to_string(),
                    kind: BodyKind::Chapter,
                    claim: claim_on(surface, doc).unwrap(),
                    handle: handle.clone(),
                    sink,
                });

                match step {
                    "republish" => block_on(republish_body(doc)).unwrap(),
                    "adopt" => block_on(adopt_moved_line(doc)).unwrap(),
                    _ => drop(block_on(install_server_body(doc, "book", &canonical)).unwrap()),
                }
                release_surface(surface);
                crate::sync::forget_unsent_label(doc);
                if !moved.get() {
                    assert!(at > 0, "{doc}: the step reads the store");
                    break;
                }

                let editor = handle.collab_snapshot().expect("attached");
                assert_eq!(shown(&editor), shown(&next), "{doc} at read {at}: the editor keeps what it moved to");
                let stored = block_on(on_disk.load()).unwrap().expect("still stored");
                let stored = project_rescue(&stored).unwrap();
                // An install past its last look at the pane finishes in the store.
                assert!(
                    stored == shown(stored_first) || (step == "install" && stored == shown(&canonical)),
                    "{doc} at read {at}: stored {stored}"
                );
                for (_, slot) in block_on(rescued_copies_in(&disk)).unwrap() {
                    let copy = block_on(read_rescued_copy_in(&disk, doc, &slot)).unwrap().unwrap();
                    assert_eq!(project_rescue(&copy).unwrap(), shown(&mine), "{doc} at read {at}: kept aside");
                }
                if at == 0 && doc == "chapter:moved-carry" {
                    assert!(block_on(read_seed_in(&disk, doc)).unwrap().is_some(), "its delivery can still carry it");
                    assert!(block_on(rescued_copies_in(&disk)).unwrap().is_empty());
                }
            }
        }
    }

    /// The same loss as typing during an attach: a tab's copy is kept aside, then another
    /// document takes its place in the editor. What is typed while it is being kept is in
    /// one of the two, or was never taken, whichever store call it is typed at.
    #[test]
    fn what_is_typed_while_a_copy_is_kept_aside_is_in_it_or_in_the_editor() {
        editable_for_test("book");
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded) = b.seeded_from(&canonical);
        let mine = b.edited(&seed, &seeded, &b.para("Written on device A. And more. Mine."));
        let words = |bytes: &[u8]| project_rescue(&whole(bytes.to_vec())).unwrap();

        for (surface, doc, adopts) in [(371, "chapter:keep-adopt", true), (372, "chapter:keep-install", false)] {
            let (mut taken, mut refused) = (0, 0);
            for at in 0.. {
                let dir = tempfile::tempdir().expect("tempdir");
                let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
                let handle = crate::rinch_backend::create_editor();
                handle.start_collaboration_guest(&mine, |_| {}).expect("opens");
                let typed: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
                let types = {
                    let (handle, typed) = (handle.clone(), typed.clone());
                    move || typed.set(Some(handle.insert_text("Typed meanwhile. ")))
                };
                // Typed and not stored yet: the stored copy does not hold all of the editor's,
                // which is therefore kept too, and waited for, once it is taken.
                assert!(handle.insert_text("Not stored yet. "));
                let on_disk = DocStore::with_backend(disk.clone(), doc);
                let stored = if adopts { &canonical } else { &mine };
                let (generation, line) = block_on(on_disk.replace_unlocked(stored)).unwrap();
                let backend: Rc<dyn Store> = Rc::new(MovesOn {
                    inner: disk.clone(),
                    doc,
                    at: Cell::new(at),
                    moves: RefCell::new(Some(Box::new(types))),
                });
                use_test_backend(backend.clone());
                let sink = OutboundSink::new(DocStore::with_backend(backend, doc), "book");
                sink.publish(generation, Some(if adopts { "an older line".to_string() } else { line }));
                assert!(claim_surface(surface, doc));
                register_body_session(BodySession {
                    doc_id: doc.to_string(),
                    book_id: "book".to_string(),
                    kind: BodyKind::Chapter,
                    claim: claim_on(surface, doc).unwrap(),
                    handle: handle.clone(),
                    sink,
                });
                if adopts {
                    block_on(adopt_moved_line(doc)).unwrap();
                } else {
                    block_on(install_server_body(doc, "book", &canonical)).unwrap();
                }
                assert!(!handle.is_read_only(), "{doc}, typed at call {at}: typing goes on");
                assert!(WAITS.with(|w| !w.borrow().contains_key(&surface)));
                let mut kept = words(&handle.collab_snapshot().expect("attached"));
                for (_, slot) in block_on(rescued_copies_in(&disk)).unwrap() {
                    let copy = block_on(read_rescued_copy_in(&disk, doc, &slot)).unwrap().unwrap();
                    kept += &project_rescue(&copy).unwrap();
                }
                release_surface(surface);
                crate::sync::forget_unsent_label(doc);
                assert!(kept.contains("Mine.") && kept.contains("Not stored yet."), "{doc}, typed at call {at}: {kept}");
                match typed.get() {
                    None => break,
                    Some(true) => {
                        taken += 1;
                        assert!(kept.contains("Typed meanwhile."), "{doc}, typed at call {at}: {kept}");
                    }
                    Some(false) => refused += 1,
                }
            }
            assert!(taken > 0 && refused > 0, "{doc}: {taken} taken, {refused} refused");
        }
    }

    /// A store whose call `at` fails, and works before and after it.
    struct FailsAt {
        inner: Rc<dyn Store>,
        at: Cell<usize>,
    }

    impl FailsAt {
        fn or<T: 'static>(&self, call: rinch_storage::StorageFuture<T>) -> rinch_storage::StorageFuture<T> {
            let at = self.at.get();
            self.at.set(at.wrapping_sub(1));
            if at == 0 { Box::pin(async { Err(rinch_storage::StorageError::Backend("gone".into())) }) } else { call }
        }
    }

    impl Store for FailsAt {
        fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            self.or(self.inner.get(key))
        }
        fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
            self.or(self.inner.put(key, value))
        }
        fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
            self.or(self.inner.delete(key))
        }
        fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            self.or(self.inner.list(prefix))
        }
    }

    /// An editor on `mine` with a key not stored yet, its session registered on `surface`,
    /// about to be given the server's copy; `disk` is what `backend` writes to.
    fn about_to_install(surface: SurfaceId, doc: &str, mine: &[u8], disk: &Rc<dyn Store>, backend: Rc<dyn Store>) -> EditorHandle {
        editable_for_test("book");
        let handle = crate::rinch_backend::create_editor();
        handle.start_collaboration_guest(mine, |_| {}).expect("opens");
        assert!(handle.insert_text("Not stored yet. "));
        let (generation, line) = block_on(DocStore::with_backend(disk.clone(), doc).replace_unlocked(mine)).unwrap();
        use_test_backend(backend.clone());
        let sink = OutboundSink::new(DocStore::with_backend(backend, doc), "book");
        sink.publish(generation, Some(line));
        assert!(claim_surface(surface, doc));
        register_body_session(BodySession {
            doc_id: doc.to_string(),
            book_id: "book".to_string(),
            kind: BodyKind::Chapter,
            claim: claim_on(surface, doc).unwrap(),
            handle: handle.clone(),
            sink,
        });
        handle
    }

    /// The editor is shut for a moment in the middle of an install. Whatever the store refuses
    /// (the stored copy, before the editor's is taken; the kept copy, after), it is opened
    /// again.
    #[test]
    fn an_install_that_fails_leaves_an_editor_that_takes_typing() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded) = b.seeded_from(&canonical);
        let mine = b.edited(&seed, &seeded, &b.para("Written on device A. And more. Mine."));
        let doc = "chapter:install-fails";
        let mut failed = 0;
        for at in 0.. {
            let dir = tempfile::tempdir().expect("tempdir");
            let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let fails = Rc::new(FailsAt { inner: disk.clone(), at: Cell::new(usize::MAX) });
            let handle = about_to_install(373, doc, &mine, &disk, fails.clone());
            fails.at.set(at);
            let done = block_on(install_server_body(doc, "book", &canonical));
            let reached = fails.at.get() > at;
            fails.at.set(usize::MAX);
            assert!(!handle.is_read_only(), "failed at call {at}");
            assert!(WAITS.with(|w| !w.borrow().contains_key(&373)), "failed at call {at}");
            assert!(handle.insert_text("Goes on. "), "failed at call {at}");
            release_surface(373);
            crate::sync::forget_unsent_label(doc);
            if !reached {
                assert!(done.is_ok());
                break;
            }
            failed += usize::from(done.is_err());
        }
        assert!(failed > 3, "{failed} calls fail the install");
    }

    /// A key typed before an install and stored only after it finds the document on another
    /// line. This tab has that line already: nothing is to be taken again, or what has been
    /// typed since goes aside and the caret to the top.
    #[test]
    fn a_key_stored_late_does_not_take_an_installed_document_again() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded) = b.seeded_from(&canonical);
        let mine = b.edited(&seed, &seeded, &b.para("Written on device A. And more. Mine."));
        let doc = "chapter:stored-late";
        let mut caret_stays = Vec::new();
        for at in 0.. {
            let dir = tempfile::tempdir().expect("tempdir");
            let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let moves = Rc::new(MovesOn { inner: disk.clone(), doc, at: Cell::new(usize::MAX), moves: RefCell::new(None) });
            let handle = about_to_install(374, doc, &mine, &disk, moves.clone());
            let stays = Rc::new(Cell::new(None));
            *moves.moves.borrow_mut() = Some({
                let (handle, stays) = (handle.clone(), stays.clone());
                Box::new(move || {
                    let end = rinch_editor_core::Selection::at_end(&handle.doc());
                    handle.set_selection(end.clone());
                    block_on(adopt_moved_line(doc)).unwrap();
                    stays.set(Some(handle.selection() == end));
                })
            });
            moves.at.set(at);
            block_on(install_server_body(doc, "book", &canonical)).unwrap();
            release_surface(374);
            crate::sync::forget_unsent_label(doc);
            match stays.get() {
                Some(stays) => caret_stays.push(stays),
                None => break,
            }
        }
        // The last call comes after the lock is let go, before the new session is registered.
        // (Those inside the locked step cannot be interrupted so: the lock is what stops it.)
        assert_eq!(caret_stays.last(), Some(&true), "{caret_stays:?}");
    }

    /// The last key typed into a body reaches the store after another tab has put another
    /// document there, and the pane goes at any of the steps between: closed, on to another
    /// document, or back to this one. The key was counted as stored and was in neither
    /// document. It is in the stored one (when that shares this one's history: merged, and
    /// unsent) or in a rescued copy, once, before it stops being listed.
    #[test]
    fn a_key_stored_after_its_pane_closed_is_kept_when_another_tab_replaced_the_document() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Leaves {
            Closed,
            ToAnother,
            Back,
        }
        let b = Bodies::new();
        let doc = "chapter:closed-late";
        let was_node = b.para("Written on device A. And more. Mine.");
        for related in [false, true] {
            for leaves in [Leaves::Closed, Leaves::ToAnother, Leaves::Back] {
                let mut lost = Vec::new();
                for at in 0.. {
                    let what = format!("related {related}, {leaves:?} at call {at}");
                    crate::account::take_account_for_test(Some("ada"));
                    editable_for_test("book");
                    let was = b.hosted(&was_node);
                    let other_tabs = match related {
                        false => b.canonical(),
                        true => b.edited(&was, &was_node, &b.para("Other tab. Written on device A. And more. Mine.")),
                    };
                    let dir = tempfile::tempdir().expect("tempdir");
                    let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
                    block_on(disk.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)).unwrap();
                    let on_disk = DocStore::with_backend(disk.clone(), doc);
                    let (generation, line) = block_on(on_disk.replace_unlocked(&was)).unwrap();
                    let moves =
                        Rc::new(MovesOn { inner: disk.clone(), doc, at: Cell::new(usize::MAX), moves: RefCell::new(None) });
                    use_test_backend(moves.clone());
                    let handle = crate::rinch_backend::create_editor();
                    let typed = Rc::new(RefCell::new(Vec::new()));
                    let out = typed.clone();
                    handle.start_collaboration_guest(&was, move |delta| out.borrow_mut().push(delta)).expect("opens");
                    let sink = OutboundSink::new(DocStore::with_backend(moves.clone(), doc), "book");
                    sink.publish(generation, Some(line));
                    assert!(claim_surface(375, doc));
                    let session = |claim, sink: Rc<OutboundSink>| BodySession {
                        doc_id: doc.into(),
                        book_id: "book".into(),
                        kind: BodyKind::Chapter,
                        claim,
                        handle: handle.clone(),
                        sink,
                    };
                    register_body_session(session(claim_on(375, doc).unwrap(), sink.clone()));
                    assert!(handle.insert_text("Last words. "));
                    let last = typed.borrow_mut().pop().expect("a delta");

                    // The other tab's, while the key waits for the lock.
                    block_on(on_disk.replace_unlocked(&other_tabs)).unwrap();
                    let left = Rc::new(Cell::new(false));
                    *moves.moves.borrow_mut() = Some({
                        let (handle, left, on_disk) = (handle.clone(), left.clone(), on_disk.clone());
                        Box::new(move || {
                            left.set(true);
                            detach(375, &handle);
                            match leaves {
                                Leaves::Closed => {}
                                Leaves::ToAnother => assert!(claim_surface(375, "note:the-next")),
                                Leaves::Back => {
                                    assert!(claim_surface(375, doc));
                                    let claim = claim_on(375, doc).unwrap();
                                    let again =
                                        block_on(attach_claimed(claim, &handle, "book", doc, Some(""), BodyKind::Chapter));
                                    register_body_session(BodySession {
                                        doc_id: doc.into(),
                                        book_id: "book".into(),
                                        kind: BodyKind::Chapter,
                                        claim,
                                        handle,
                                        sink: again.unwrap().unwrap(),
                                    });
                                    drop(on_disk);
                                }
                            }
                        })
                    });
                    moves.at.set(at);
                    sink.record(last);
                    moves.at.set(usize::MAX);
                    crate::unstored::keep_now();
                    assert!(crate::unstored::page_gone_for_test().is_empty(), "{what}: still listed");

                    let stored = project_rescue(&block_on(on_disk.load()).unwrap().unwrap()).unwrap();
                    let mut places = vec![stored];
                    for (kept, slot) in block_on(rescued_copies_in(&disk)).unwrap() {
                        places.push(
                            project_rescue(&block_on(read_rescued_copy_in(&disk, &kept, &slot)).unwrap().unwrap()).unwrap(),
                        );
                    }
                    if places.iter().filter(|text| text.contains("Last words.")).count() != 1 {
                        lost.push((at, places.clone()));
                    }
                    if related && left.get() && places[0].contains("Last words.") {
                        assert!(places[0].contains("Other tab."), "{what}: {places:?}");
                    }
                    release_surface(375);
                    crate::sync::forget_unsent_label(doc);
                    if !left.get() {
                        break;
                    }
                }
                assert!(lost.is_empty(), "related {related}, {leaves:?}: {lost:?}");
            }
        }
    }

    /// Where a pane goes while an attach is at one of its store calls.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Goes {
        /// Nowhere: the author types on.
        Stays,
        /// To another document, whose attach is still running: the editor has no session.
        Leaves,
        /// To another document, its session attached.
        ToAttached,
        /// Away and back to this one: bound to it again, by another attach.
        Back,
    }

    /// What `handle` shows, if it is attached to anything.
    fn shows(handle: &EditorHandle) -> Option<String> {
        handle.collab_snapshot().map(|bytes| project_rescue(&whole(bytes)).unwrap())
    }

    /// A device whose copy of `doc` is "Base." and a delta typed since, unsent.
    fn typed_and_unsent(b: &Bodies, doc: &str) -> (tempfile::TempDir, Rc<dyn Store>, DocStore) {
        let base_node = b.para("Base.");
        let base = b.hosted(&base_node);
        let typed = b.edited(&base, &base_node, &b.para("Base. Typed and unsent."));
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(disk.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)).unwrap();
        let on_disk = DocStore::with_backend(disk.clone(), doc);
        let (generation, _) = block_on(on_disk.replace_unlocked(&base)).unwrap();
        block_on(on_disk.append_delta(&generation, 0, &delta_between(&base, &typed))).unwrap();
        (dir, disk, on_disk)
    }

    /// P10b, review round 1: an attach whose pane moves on at any of its store calls, its own
    /// compaction's included, publishes nothing of the editor's, which holds another document
    /// by then (or none yet), and leaves that document in the editor. What was typed into the
    /// stored copy before stays whole.
    fn an_attach_left(doc: &'static str, surface: SurfaceId, goes: Goes) {
        let b = Bodies::new();
        let next = b.hosted(&b.para("The next document."));
        let mut bad = Vec::new();
        for at in 0.. {
            let (_dir, disk, on_disk) = typed_and_unsent(&b, doc);
            let handle = crate::rinch_backend::create_editor();
            let moved = Rc::new(Cell::new(false));
            let moves = {
                let (handle, next, moved) = (handle.clone(), next.clone(), moved.clone());
                move || {
                    assert!(claim_surface(surface, "note:the-next"));
                    handle.stop_collaboration();
                    if goes == Goes::ToAttached {
                        handle.start_collaboration_guest(&next, |_| {}).expect("opens");
                    }
                    if goes == Goes::Back {
                        assert!(claim_surface(surface, doc));
                        handle.stop_collaboration();
                    }
                    moved.set(true);
                }
            };
            use_test_backend(Rc::new(MovesOn {
                inner: disk.clone(),
                doc,
                at: Cell::new(at),
                moves: RefCell::new(Some(Box::new(moves))),
            }));
            assert!(claim_surface(surface, doc));
            block_on(attach_body_inner(surface, &handle, doc, "", BodyKind::Chapter)).unwrap();
            release_surface(surface);
            crate::sync::forget_unsent_label(doc);
            if !moved.get() {
                assert!(at > 4, "the attach reads and writes the store");
                break;
            }
            let stored = project_rescue(&block_on(on_disk.load()).unwrap().unwrap()).unwrap();
            if !stored.contains("Typed and unsent.") {
                bad.push(format!("call {at}: stored {stored}"));
            }
            let expected = (goes == Goes::ToAttached).then(|| project_rescue(&whole(next.clone())).unwrap());
            if shows(&handle) != expected {
                bad.push(format!("call {at}: the editor shows {:?}", shows(&handle)));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn an_attach_left_mid_compaction_keeps_the_typing() {
        an_attach_left("chapter:left-attaching", 301, Goes::Leaves);
    }

    #[test]
    fn an_attach_left_for_an_attached_document_keeps_both() {
        an_attach_left("chapter:left-attached", 302, Goes::ToAttached);
    }

    #[test]
    fn an_attach_left_and_come_back_to_keeps_the_typing() {
        an_attach_left("chapter:left-and-back", 303, Goes::Back);
    }

    /// P10b, review round 1: what is typed while an attach is still storing its document is
    /// stored under that document, counted unsent (the sync engine does not hold the body
    /// yet), and sent: by its own exchange if the pane stayed, as a closed body if it left,
    /// without the author opening it again. If they came back, the attach that brought them
    /// back shows it.
    #[test]
    fn typing_during_an_attach_is_stored_counted_and_sent_wherever_the_pane_goes() {
        let b = Bodies::new();
        let book = "book-typing";
        crate::sync::sync_for_test(book);
        editable_for_test(book);
        // Over a stored copy, and over none (the seed path).
        for (stored_first, doc) in [(true, "chapter:typing-adopt"), (false, "chapter:typing-seed")] {
            for goes in [Goes::Stays, Goes::Leaves, Goes::Back] {
                let mut typed_at = Vec::new();
                for at in 0.. {
                    let (_dir, disk, on_disk) = typed_and_unsent(&b, doc);
                    if !stored_first {
                        for key in block_on(disk.list(doc)).unwrap() {
                            block_on(disk.delete(&key)).unwrap();
                        }
                    }
                    let handle = crate::rinch_backend::create_editor();
                    let (ran, typed) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
                    let moves = {
                        let (handle, ran, typed) = (handle.clone(), ran.clone(), typed.clone());
                        move || {
                            ran.set(true);
                            // Before the document is in the editor there is nothing to type
                            // into, and the editor takes none of it.
                            typed.set(handle.insert_text("During it. "));
                            assert_eq!(typed.get(), handle.is_collaborating());
                            if goes != Goes::Stays {
                                handle.stop_collaboration();
                                assert!(claim_surface(311, "note:the-next"));
                            }
                            if goes == Goes::Back {
                                assert!(claim_surface(311, doc));
                            }
                        }
                    };
                    let backend: Rc<dyn Store> = Rc::new(MovesOn {
                        inner: disk.clone(),
                        doc,
                        at: Cell::new(at),
                        moves: RefCell::new(Some(Box::new(moves))),
                    });
                    use_test_backend(backend.clone());
                    crate::sync::take_sent_for_test();
                    attach_body(311, handle.clone(), book.into(), doc.into(), Some("<p>Seeded.</p>".into()), BodyKind::Chapter);
                    let sent = crate::sync::take_sent_for_test();
                    let unsent = crate::sync::label_has_unsent(doc);
                    let case = format!("{doc} {goes:?} at call {at}");

                    if typed.get() {
                        typed_at.push(at);
                        let stored = project_rescue(&block_on(on_disk.load()).unwrap().unwrap()).unwrap();
                        assert!(stored.contains("During it."), "{case}: stored {stored}");
                        assert!(stored.contains(if stored_first { "Typed and unsent." } else { "Seeded." }), "{case}");
                        assert!(unsent, "{case}: counted unsent");
                        let delivered = sent.contains(&format!("DELIVER {doc}"));
                        if goes == Goes::Stays {
                            assert!(body_is_open(doc) && crate::sync::is_registered_for_test(doc), "{case}: syncs");
                        } else {
                            assert!(delivered, "{case}: delivered as a closed body: {sent:?}");
                        }
                    }
                    if goes == Goes::Back && ran.get() {
                        // The attach that brought the author back, once it has the lock.
                        let again = crate::rinch_backend::create_editor();
                        attach_body(311, again.clone(), book.into(), doc.into(), Some("<p>Seeded.</p>".into()), BodyKind::Chapter);
                        let shown = shows(&again).expect("attached");
                        assert!(!typed.get() || shown.contains("During it."), "{case}: shown {shown}");
                    }
                    release_surface(311);
                    crate::sync::forget_unsent_label(doc);
                    crate::sync::settle_for_test(doc);
                    if !ran.get() {
                        break;
                    }
                }
                assert!(typed_at.len() > 1, "{doc} {goes:?}: typed during the attach");
            }
        }
    }

    /// P10b, review round 1: where nothing takes the document's lock (a browser without Web
    /// Locks), another tab may put a different document in this one's place while an attach
    /// runs. What was typed into the copy the attach had read is kept aside with that copy,
    /// never appended to the other document, which stands as that tab stored it; the pane, if
    /// it is still here, shows that one.
    #[test]
    fn typing_into_a_document_replaced_during_its_attach_is_kept_aside() {
        let b = Bodies::new();
        let theirs = b.hosted(&b.para("Put here by another tab."));
        let shown = |bytes: &[u8]| project_rescue(&whole(bytes.to_vec())).unwrap();
        let doc = "chapter:replaced-meanwhile";
        editable_for_test("book");
        for leaves in [false, true] {
            let mut kept_some = false;
            for at in 0.. {
                let (_dir, disk, on_disk) = typed_and_unsent(&b, doc);
                let handle = crate::rinch_backend::create_editor();
                let (ran, typed) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
                let publishing = Rc::new(Cell::new(false));
                let moves = {
                    let (handle, ran, typed, theirs) = (handle.clone(), ran.clone(), typed.clone(), theirs.clone());
                    let (other_tab, disk, publishing) = (on_disk.clone(), disk.clone(), publishing.clone());
                    move || {
                        ran.set(true);
                        let snapshots = block_on(disk.list(doc)).unwrap();
                        publishing.set(snapshots.iter().any(|k| k.ends_with("/snapshot") && !k.ends_with("/g0/snapshot")));
                        typed.set(handle.insert_text("During it. "));
                        assert_eq!(typed.get(), handle.is_collaborating());
                        block_on(other_tab.replace_unlocked(&theirs)).unwrap();
                        if leaves {
                            handle.stop_collaboration();
                            assert!(claim_surface(321, "note:the-next"));
                        }
                    }
                };
                use_test_backend(Rc::new(MovesOn {
                    inner: disk.clone(),
                    doc,
                    at: Cell::new(at),
                    moves: RefCell::new(Some(Box::new(moves))),
                }));
                assert!(claim_surface(321, doc));
                block_on(attach_body_inner(321, &handle, doc, "", BodyKind::Chapter)).unwrap();
                let showing = shows(&handle);
                release_surface(321);
                crate::sync::forget_unsent_label(doc);
                if !ran.get() {
                    break;
                }
                // Two publishes of one document inside each other overwrite or sweep one
                // another's generation: what the lock is for, and nothing here can undo.
                if publishing.get() {
                    continue;
                }
                let stored = project_rescue(&block_on(on_disk.load()).unwrap().unwrap()).unwrap();
                let aside: Vec<String> = block_on(rescued_copies_in(&disk))
                    .unwrap()
                    .iter()
                    .map(|(_, slot)| project_rescue(&block_on(read_rescued_copy_in(&disk, doc, slot)).unwrap().unwrap()).unwrap())
                    .collect();
                // Replaced as the publish began, the publish wins: then what was typed is in
                // the document that stands.
                if stored.contains("Typed and unsent.") {
                    assert!(!typed.get() || stored.contains("During it.") || aside.iter().any(|c| c.contains("During it.")),
                        "at call {at}: stored {stored}, aside {aside:?}");
                    continue;
                }
                assert_eq!(stored, shown(&theirs), "at call {at}: the other tab's document stands as it was stored");
                if typed.get() {
                    kept_some = true;
                    assert!(
                        aside.iter().any(|c| c.contains("During it.") && c.contains("Typed and unsent.")),
                        "at call {at}: kept aside: {aside:?}"
                    );
                }
                if !leaves {
                    assert_eq!(showing, Some(shown(&theirs)), "at call {at}: the pane takes the stored document");
                }
            }
            assert!(kept_some, "replaced at least once after something was typed");
        }
    }

    /// The pane's latest attach is the only one that may touch its editor or its session,
    /// the same document's earlier one included.
    #[test]
    fn a_superseded_attach_leaves_the_editor_and_the_session_of_the_one_after_it() {
        let b = Bodies::new();
        let doc = "chapter:again";
        let (_dir, disk, _) = typed_and_unsent(&b, doc);
        use_test_backend(disk);
        let handle = crate::rinch_backend::create_editor();
        assert!(claim_surface(331, doc));
        let first = claim_on(331, doc).unwrap();
        let first_sink = block_on(attach_claimed(first, &handle, "book", doc, Some(""), BodyKind::Chapter)).unwrap().unwrap();
        let session = |claim, sink: &Rc<OutboundSink>| BodySession {
            doc_id: doc.into(),
            book_id: "book".into(),
            kind: BodyKind::Chapter,
            claim,
            handle: handle.clone(),
            sink: sink.clone(),
        };
        register_body_session(session(first, &first_sink));
        assert!(body_is_open(doc) && surface_is_open(331));

        // Away and back: the first session is not this document's editor any more, though it
        // names the document the surface is bound to.
        assert!(claim_surface(331, "note:between"));
        assert!(!body_is_open(doc));
        assert!(claim_surface(331, doc));
        let second = claim_on(331, doc).unwrap();
        assert!(!first.stands() && second.stands());
        assert!(!body_is_open(doc), "its session was made under the first claim");
        assert!(surface_is_open(331), "being attached");

        let sink = block_on(attach_claimed(second, &handle, "book", doc, Some(""), BodyKind::Chapter)).unwrap().unwrap();
        register_body_session(session(second, &sink));
        // The first attach, run late: before it begins, and as it registers.
        assert!(block_on(attach_claimed(first, &handle, "book", doc, Some(""), BodyKind::Chapter)).unwrap().is_none());
        assert!(handle.is_collaborating(), "the editor stays attached");
        register_body_session(session(first, &first_sink));
        let current = with_body_session(doc, |s| Rc::ptr_eq(&s.sink, &sink));
        assert_eq!(current, Some(true), "the second attach's session stands");

        second.attach_ended();
        assert!(surface_is_open(331));
        hold_read_only(331, &handle);
        assert!(!surface_is_open(331), "held read-only: opening it again may do better");
        release_surface(331);
        crate::sync::forget_unsent_label(doc);
    }

    /// The server cannot read a body (`crate::unreadable`): with no copy here, nothing is
    /// made in its place, and the editor takes no typing. With one, it opens as ever.
    #[test]
    fn a_text_nobody_can_show_is_not_opened_as_an_empty_one() {
        let b = Bodies::new();
        let doc = "chapter:unreadable";
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        block_on(disk.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)).unwrap();
        use_test_backend(disk.clone());
        let handle = crate::rinch_backend::create_editor();
        assert!(claim_surface(341, doc));
        let claim = claim_on(341, doc).unwrap();
        assert!(block_on(attach_claimed(claim, &handle, "book", doc, None, BodyKind::Chapter)).unwrap().is_none());
        assert!(no_text(341) && !surface_is_open(341) && !handle.is_collaborating());
        assert!(handle.is_read_only());
        assert_eq!(block_on(disk.list(doc)).unwrap(), Vec::<String>::new(), "nothing is stored for it");

        // The text arrives by the sweep, and the pane opens it again.
        let base = b.hosted(&b.para("Here again."));
        block_on(DocStore::with_backend(disk, doc).replace_unlocked(&base)).unwrap();
        assert!(claim_surface(341, doc));
        assert!(!no_text(341));
        let claim = claim_on(341, doc).unwrap();
        assert!(block_on(attach_claimed(claim, &handle, "book", doc, None, BodyKind::Chapter)).unwrap().is_some());
        assert_eq!(shows(&handle), Some(project_rescue(&whole(base)).unwrap()));
        release_surface(341);
        crate::sync::forget_unsent_label(doc);
    }

    /// What a device may send unasked in place of a body the server cannot read.
    #[test]
    fn only_a_copy_of_the_servers_own_text_is_put_back() {
        let b = Bodies::new();
        let may = |doc: &str, node: &rinch_editor_core::Node, shared: bool, seed: bool| {
            let dir = tempfile::tempdir().expect("tempdir");
            let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            block_on(disk.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)).unwrap();
            use_test_backend(disk.clone());
            let bytes = b.hosted(node);
            block_on(DocStore::with_backend(disk.clone(), doc).replace_unlocked(&bytes)).unwrap();
            if shared {
                block_on(mark_body_shares_server_history(doc)).unwrap();
            }
            if seed {
                block_on(record_seed_in(&disk, doc, &bytes)).unwrap();
            }
            block_on(may_put_back(doc)).unwrap()
        };
        let text = b.para("Salt on the wind.");
        assert!(may("chapter:theirs", &text, true, false));
        assert!(!may("chapter:never-exchanged", &text, false, false));
        assert!(!may("chapter:seeded", &text, true, true));
        assert!(!may("chapter:blank", &b.doc(r#"{"type":"paragraph"}"#), true, false));

        let dir = tempfile::tempdir().expect("tempdir");
        use_test_backend(Rc::new(FsStore::open(dir.path()).unwrap()));
        assert!(!block_on(may_put_back("chapter:none-here")).unwrap());
    }

    /// A store that cannot be read or written.
    struct Fails;

    impl Store for Fails {
        fn get(&self, _: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            Box::pin(async { Err(rinch_storage::StorageError::Backend("gone".into())) })
        }
        fn put(&self, _: &str, _: &[u8]) -> rinch_storage::StorageFuture<()> {
            Box::pin(async { Err(rinch_storage::StorageError::Backend("gone".into())) })
        }
        fn delete(&self, _: &str) -> rinch_storage::StorageFuture<()> {
            Box::pin(async { Err(rinch_storage::StorageError::Backend("gone".into())) })
        }
        fn list(&self, _: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            Box::pin(async { Err(rinch_storage::StorageError::Backend("gone".into())) })
        }
    }

    /// A store that takes nothing while `full`, and counts the writes it was asked for.
    struct Full {
        inner: Rc<dyn Store>,
        full: Rc<Cell<bool>>,
        asked: Rc<Cell<u32>>,
    }

    impl Store for Full {
        fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            self.inner.get(key)
        }
        fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
            self.asked.set(self.asked.get() + 1);
            if self.full.get() {
                return Box::pin(async { Err(rinch_storage::StorageError::Backend("full".into())) });
            }
            self.inner.put(key, value)
        }
        fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            self.inner.list(prefix)
        }
    }

    /// Typing the store refused: sent with the stored copy meanwhile, stored once there is
    /// room with nothing typed again, once, and dropped with its account.
    #[test]
    fn typing_the_store_refused_is_stored_once_there_is_room() {
        let b = Bodies::new();
        let doc = "chapter:full";
        let base_node = b.para("Base.");
        let base = b.hosted(&base_node);
        let typed = b.edited(&base, &base_node, &b.para("Base. Typed."));
        let delta = delta_between(&base, &typed);
        for signs_out in [false, true] {
            let dir = tempfile::tempdir().expect("tempdir");
            let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let (full, asked) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
            let ds = DocStore::with_backend(
                Rc::new(Full { inner: disk, full: full.clone(), asked: asked.clone() }),
                doc,
            );
            let (generation, line) = block_on(ds.replace_unlocked(&base)).unwrap();
            let sink = OutboundSink::new(ds.clone(), "book");
            sink.publish(generation, Some(line));
            full.set(true);
            sink.record(delta.clone());
            assert_eq!(refused_docs(), [doc]);
            let stored = block_on(ds.load()).unwrap().unwrap();
            assert!(stored.deltas.is_empty());
            assert_eq!(block_on(with_refused(&ds, stored)).unwrap().deltas, [delta.clone()], "sent all the same");
            retry_refused();
            assert_eq!(refused_docs(), [doc], "still owed, once");
            full.set(false);
            if signs_out {
                crate::unstored::forget_account();
            }
            retry_refused();
            assert!(refused_docs().is_empty());
            let deltas = block_on(ds.load()).unwrap().unwrap().deltas;
            assert_eq!(deltas.len(), usize::from(!signs_out), "signs out: {signs_out}");
            let before = asked.get();
            retry_refused();
            assert_eq!(asked.get(), before, "nothing is owed any more");
        }
    }

    /// What an editor opens with while its document is not in it yet: the text REST gave,
    /// with the caret where the author clicked, at its end.
    fn showing_rest(content: &str) -> EditorHandle {
        let handle = crate::rinch_backend::create_editor();
        crate::pages::editor_utils::load_note_content(&handle, content);
        handle.set_selection(rinch_editor_core::Selection::at_end(&handle.doc()));
        handle
    }

    fn text_in(handle: &EditorHandle) -> String {
        crate::find::doc::doc_text(&handle.doc())
    }

    /// Typing during an attach: refused at every store call until the document is in the
    /// editor, taken from then on, and however the attach ends the editor is left as the
    /// book allows: never read-only where it can be edited, never writable where it cannot.
    #[test]
    fn an_editor_takes_typing_once_its_document_is_in_however_the_attach_ends() {
        let b = Bodies::new();
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Ends {
            Stored,
            Seeded,
            /// A stored copy that does not read: seeded again.
            Unreadable,
            /// Text that can start no session.
            OutOfScope,
            /// The store fails at its first call.
            Fails,
        }
        editable_for_test("book-can");
        for book in ["book-can", "book-cannot"] {
            let can = book == "book-can";
            for ends in [Ends::Stored, Ends::Seeded, Ends::Unreadable, Ends::OutOfScope, Ends::Fails] {
                let doc = "chapter:ends";
                let rest = match ends {
                    Ends::OutOfScope => {
                        r#"{"type":"doc","content":[{"type":"task_list","content":[{"type":"task_item",
                        "content":[{"type":"paragraph","content":[{"type":"text","text":"A task."}]}]}]}]}"#
                    }
                    _ => "<p>Base.</p>",
                };
                for at in 0.. {
                    let case = format!("{ends:?}, {book}, typed at call {at}");
                    let (_dir, disk, on_disk) = typed_and_unsent(&b, doc);
                    if matches!(ends, Ends::Seeded | Ends::OutOfScope) {
                        for key in block_on(disk.list(doc)).unwrap() {
                            block_on(disk.delete(&key)).unwrap();
                        }
                    }
                    if ends == Ends::Unreadable {
                        block_on(on_disk.replace_unlocked(b"not a document")).unwrap();
                    }
                    let handle = showing_rest(rest);
                    let over = Rc::new(Cell::new(false));
                    let (ran, typed) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
                    let types = {
                        let (handle, ran, typed, case) = (handle.clone(), ran.clone(), typed.clone(), case.clone());
                        let over = over.clone();
                        move || {
                            if over.get() {
                                return; // The attach made fewer calls than that.
                            }
                            ran.set(true);
                            let before = text_in(&handle);
                            assert_eq!(WAITS.with(|w| w.borrow().contains_key(&361)), !handle.is_collaborating(), "{case}");
                            typed.set(handle.insert_text(" During."));
                            assert_eq!(typed.get(), can && handle.is_collaborating(), "{case}");
                            if !typed.get() {
                                // No other way in either.
                                assert!(!handle.command("setHeading1"), "{case}");
                                assert!(!handle.replace_selection_with_text("Pasted."), "{case}");
                                assert!(!handle.command("splitBlock") && !handle.command("undo"), "{case}");
                                assert_eq!(text_in(&handle), before, "{case}");
                            }
                        }
                    };
                    let backend: Rc<dyn Store> = if ends == Ends::Fails {
                        Rc::new(Fails)
                    } else {
                        let moves: Box<dyn FnOnce()> = Box::new(types);
                        Rc::new(MovesOn { inner: disk.clone(), doc, at: Cell::new(at), moves: RefCell::new(Some(moves)) })
                    };
                    use_test_backend(backend);
                    BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
                    attach_body(361, handle.clone(), book.into(), doc.into(), Some(rest.into()), BodyKind::Note);
                    over.set(true);

                    assert_eq!(handle.is_read_only(), !can, "{case}");
                    assert!(WAITS.with(|w| !w.borrow().contains_key(&361)), "{case}: no longer waiting");
                    assert_eq!(handle.is_collaborating(), !matches!(ends, Ends::OutOfScope | Ends::Fails), "{case}");
                    assert_eq!(seed_stall(361).is_some(), matches!(ends, Ends::OutOfScope | Ends::Fails), "{case}");
                    // Typing goes on where the author clicked, with no click of theirs.
                    assert_eq!(handle.insert_text(" After."), can, "{case}");
                    if can && ends != Ends::OutOfScope {
                        let during = if typed.get() { " During." } else { "" };
                        let unsent = if ends == Ends::Stored { " Typed and unsent." } else { "" };
                        assert_eq!(text_in(&handle), format!("Base.{during} After.{unsent}"), "{case}");
                    }
                    release_surface(361);
                    crate::sync::forget_unsent_label(doc);
                    crate::sync::settle_for_test(doc);
                    if !ran.get() {
                        assert!(at > 1 || ends == Ends::Fails, "{case}: the attach reads the store");
                        break;
                    }
                }
            }
        }
    }

    /// An attach whose pane moved on leaves the editor to whoever has it now: neither opened
    /// under another attach still waiting, nor closed under one that is done, nor opened
    /// where the pane was held read-only or is fetching what it shows next.
    #[test]
    fn an_abandoned_attach_never_changes_whether_the_editor_takes_typing() {
        let b = Bodies::new();
        let doc = "chapter:abandoned";
        editable_for_test("book");
        for (next, read_only) in [("waiting", true), ("open", false), ("held", true), ("fetching", true)] {
            for fails in [false, true] {
                let mut moves_seen = 0;
                for at in 0.. {
                    let (_dir, disk, _) = typed_and_unsent(&b, doc);
                    let handle = showing_rest("<p>Base.</p>");
                    let ran = Rc::new(Cell::new(false));
                    let moves = {
                        let (handle, ran) = (handle.clone(), ran.clone());
                        move || {
                            ran.set(true);
                            match next {
                                "held" => hold_read_only(371, &handle),
                                // The claim of what it showed stands until the fetch lands.
                                "fetching" => hold_for_text(371, &handle),
                                _ => {
                                    assert!(claim_surface(371, "note:the-next"));
                                    handle.set_read_only(true);
                                    wait_for_text(371, false);
                                    if next == "open" {
                                        open_for_typing(claim_on(371, "note:the-next").unwrap(), &handle, "book");
                                    }
                                }
                            }
                            if fails {
                                use_test_backend(Rc::new(Fails));
                            }
                        }
                    };
                    use_test_backend(Rc::new(MovesOn {
                        inner: disk.clone(),
                        doc,
                        at: Cell::new(at),
                        moves: RefCell::new(Some(Box::new(moves))),
                    }));
                    attach_body(371, handle.clone(), "book".into(), doc.into(), Some("<p>Base.</p>".into()), BodyKind::Chapter);
                    if ran.get() {
                        moves_seen += 1;
                        assert_eq!(handle.is_read_only(), read_only, "{next}, fails {fails}, at call {at}");
                        let waiting = WAITS.with(|w| w.borrow().contains_key(&371));
                        assert_eq!(waiting, matches!(next, "waiting" | "fetching"), "{next}, at call {at}");
                    }
                    release_surface(371);
                    crate::sync::forget_unsent_label(doc);
                    crate::sync::settle_for_test(doc);
                    if !ran.get() {
                        break;
                    }
                }
                assert!(moves_seen > 4);
            }
        }
    }

    /// Where another tab put a different document in this one's place during the attach (no
    /// Web Locks), that one is read and put in the editor in turn: a second wait, during
    /// which nothing is typed into the copy that is about to go.
    #[test]
    fn an_editor_takes_no_typing_while_it_waits_for_another_tabs_document() {
        let b = Bodies::new();
        let theirs = b.hosted(&b.para("Put here by another tab."));
        let doc = "chapter:second-wait";
        editable_for_test("book");
        /// Replaces the document at call `at`, then types at every later call.
        struct Replaces {
            inner: Rc<dyn Store>,
            at: Cell<usize>,
            each: Box<dyn Fn(bool)>,
        }
        impl Replaces {
            fn called(&self, key: &str) {
                if key.starts_with("chapter:second-wait") || key.starts_with("_rescue/") {
                    match self.at.get() {
                        usize::MAX => (self.each)(false),
                        0 => {
                            self.at.set(usize::MAX);
                            (self.each)(true)
                        }
                        n => self.at.set(n - 1),
                    }
                }
            }
        }
        impl Store for Replaces {
            fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
                self.called(key);
                self.inner.get(key)
            }
            fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
                self.called(key);
                self.inner.put(key, value)
            }
            fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
                self.called(key);
                self.inner.delete(key)
            }
            fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
                self.called(prefix);
                self.inner.list(prefix)
            }
        }
        let mut replaced = 0;
        for at in 0.. {
            let (_dir, disk, on_disk) = typed_and_unsent(&b, doc);
            let handle = showing_rest("<p>Base.</p>");
            let typed = Rc::new(RefCell::new(Vec::new()));
            let ran = Rc::new(Cell::new(false));
            let each = {
                let (handle, typed, theirs, other_tab, ran) =
                    (handle.clone(), typed.clone(), theirs.clone(), on_disk.clone(), ran.clone());
                move |replace: bool| {
                    if replace {
                        ran.set(true);
                        block_on(other_tab.replace_unlocked(&theirs)).unwrap();
                    }
                    // Not for ever: the attach stores what is typed while it stores.
                    let word = format!("<{}>", typed.borrow().len());
                    if typed.borrow().len() < 9 && handle.insert_text(&word) {
                        typed.borrow_mut().push(word);
                    }
                }
            };
            use_test_backend(Rc::new(Replaces { inner: disk.clone(), at: Cell::new(at), each: Box::new(each) }));
            attach_body(381, handle.clone(), "book".into(), doc.into(), Some("<p>Base.</p>".into()), BodyKind::Chapter);
            assert!(!handle.is_read_only(), "at call {at}");
            let shown = text_in(&handle);
            release_surface(381);
            crate::sync::forget_unsent_label(doc);
            crate::sync::settle_for_test(doc);
            if !ran.get() {
                break;
            }
            if !shown.contains("Put here by another tab.") {
                continue;
            }
            replaced += 1;
            let mut kept = shown;
            for (_, slot) in block_on(rescued_copies_in(&disk)).unwrap() {
                let copy = block_on(read_rescued_copy_in(&disk, doc, &slot)).unwrap().unwrap();
                kept.push_str(&project_rescue(&copy).unwrap());
            }
            for word in typed.borrow().iter() {
                assert!(kept.contains(word.as_str()), "at call {at}: {word} is in neither document: {kept}");
            }
        }
        assert!(replaced > 1);
    }

    /// A wait that lasts is said, once it has, and no longer than it lasts; and never about
    /// the wait of something opened since.
    #[test]
    fn a_long_wait_is_said_until_it_is_over() {
        let handle = crate::rinch_backend::create_editor();
        let no = |surface| WAITS.with(|w| w.borrow()[&surface].no);
        editable_for_test("book");
        hold_for_text(391, &handle);
        assert!(handle.is_read_only() && !slow_to_open(391), "a moment says nothing");
        let fetch = no(391);
        assert!(claim_surface(391, "chapter:slow"));
        wait_for_text(391, false);
        assert_eq!(no(391), fetch, "the fetch and the attach are one wait to the author");
        say_if_still_waiting(391, fetch);
        assert!(slow_to_open(391) && !slow_to_open(392));
        let claim = claim_on(391, "chapter:slow").unwrap();
        open_for_typing(claim, &handle, "book");
        assert!(!slow_to_open(391) && !handle.is_read_only());

        wait_for_text(391, false);
        say_if_still_waiting(391, fetch);
        assert!(!slow_to_open(391), "another wait's timer");
        release_surface(391);
        hold_for_text(391, &handle);
        say_if_still_waiting(391, no(391));
        text_did_not_come(391);
        assert!(!slow_to_open(391) && handle.is_read_only(), "it holds nothing of what is shown");
        // What the surface showed before was still attaching, and ends only now.
        assert!(claim_surface(391, "chapter:before"));
        let before = claim_on(391, "chapter:before").unwrap();
        open_for_typing(before, &handle, "book");
        assert!(handle.is_read_only(), "its text is under another title");
        // Opened again: a wait of its own, said as any other.
        hold_for_text(391, &handle);
        say_if_still_waiting(391, NOT_WAITING);
        assert!(!slow_to_open(391));
        say_if_still_waiting(391, no(391));
        assert!(slow_to_open(391));
        wait_for_text(391, false);
        open_for_typing(before, &handle, "book");
        assert!(!handle.is_read_only() && !slow_to_open(391));

        // The tab changes hands: no wait outlives it.
        hold_for_text(391, &handle);
        let left = no(391);
        say_if_still_waiting(391, left);
        hold_for_text(392, &handle);
        let late = no(392);
        release_surfaces();
        say_if_still_waiting(392, late);
        assert!(!slow_to_open(391) && !slow_to_open(392));
        assert!(WAITS.with(|w| w.borrow().is_empty()));
    }

    /// Shutting an editor for a moment touches neither one the pane has moved on from, nor
    /// the wait for what it is to show next.
    #[test]
    fn an_editor_is_shut_only_while_it_is_still_the_claims() {
        editable_for_test("book");
        let handle = crate::rinch_backend::create_editor();
        assert!(claim_surface(393, "chapter:shut"));
        let claim = claim_on(393, "chapter:shut").unwrap();
        shut_for_typing(claim, &handle);
        assert!(handle.is_read_only());
        open_for_typing(claim, &handle, "book");
        assert!(!handle.is_read_only());

        // The page fetches what comes next meanwhile: that opens the editor, not this.
        hold_for_text(393, &handle);
        shut_for_typing(claim, &handle);
        open_for_typing(claim, &handle, "book");
        assert!(handle.is_read_only());

        // The pane has moved on: the editor is another attach's, open by now.
        assert!(claim_surface(393, "chapter:next"));
        wait_for_text(393, false);
        open_for_typing(claim_on(393, "chapter:next").unwrap(), &handle, "book");
        shut_for_typing(claim, &handle);
        assert!(!handle.is_read_only());
        assert!(WAITS.with(|w| !w.borrow().contains_key(&393)));
        release_surface(393);
    }

    /// An attach that fails leaves an editor with no document behind it. The page must not
    /// call what is typed there saved, and opening the node again tries again.
    #[test]
    fn a_failed_attach_is_said_and_can_be_tried_again() {
        let b = Bodies::new();
        let doc = "chapter:fails";
        let (_dir, disk, _) = typed_and_unsent(&b, doc);
        let handle = crate::rinch_backend::create_editor();
        let attach =
            || attach_body(341, handle.clone(), "book".into(), doc.into(), Some("<p>Served.</p>".into()), BodyKind::Chapter);
        editable_for_test("book");
        use_test_backend(Rc::new(Fails));
        attach();
        assert!(!surface_is_open(341));
        assert!(seed_stall(341).is_some());
        assert!(!handle.is_read_only() && handle.insert_text("Typed. "), "the author is not locked out");
        use_test_backend(disk);
        BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
        attach();
        assert!(surface_is_open(341) && body_is_open(doc));
        assert!(seed_stall(341).is_none());
        release_surface(341);
    }

    /// P10b, review round 1: whatever a pane shows after a scene, a document or nothing (a
    /// node with no text, one shown read-only, the pane closed), the scene is a closed body
    /// from then on: the engine lets go of it and delivers what it holds unsent.
    #[test]
    fn a_body_left_for_something_that_registers_none_is_delivered() {
        let b = Bodies::new();
        let book = "book-left";
        crate::sync::sync_for_test(book);
        editable_for_test(book);
        let doc = "chapter:left-for-nothing";
        for (what, leave) in [
            ("read-only", (|handle: &EditorHandle| hold_read_only(351, handle)) as fn(&EditorHandle)),
            ("another document", |_| assert!(claim_surface(351, "note:other"))),
            ("closed", |_| release_surface(351)),
        ] {
            let (_dir, disk, _) = typed_and_unsent(&b, doc);
            use_test_backend(disk);
            let handle = crate::rinch_backend::create_editor();
            attach_body(351, handle.clone(), book.into(), doc.into(), Some(String::new()), BodyKind::Chapter);
            assert!(crate::sync::is_registered_for_test(doc), "{what}: open, its editor's exchange carries it");
            assert!(handle.insert_text("More. "));
            assert!(crate::sync::label_has_unsent(doc));
            crate::sync::take_sent_for_test();
            crate::sync::settle_for_test(doc);
            crate::sync::deliver_closed(doc, book);
            assert_eq!(crate::sync::take_sent_for_test(), Vec::<String>::new(), "{what}: not delivered while open");
            leave(&handle);
            assert!(!crate::sync::is_registered_for_test(doc), "{what}: the engine let go of it");
            assert_eq!(crate::sync::take_sent_for_test(), vec![format!("DELIVER {doc}")], "{what}");
            release_surface(351);
            crate::sync::forget_unsent_label(doc);
            crate::sync::settle_for_test(doc);
        }
    }

    /// P10b: a closed body's delivery carries its typing 1.5s after its pane left it, which
    /// may be as the author comes back. A pane that has bound the body (its attach may have
    /// read the stored copy already, with no session yet) settles it by its own exchange:
    /// nothing is replaced under it, and its seed stays for that exchange to carry with.
    #[test]
    fn a_closed_bodys_carry_leaves_a_body_a_pane_is_opening() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded) = b.seeded_from(&canonical);
        let mine = b.edited(&seed, &seeded, &b.para("Written on device A. And more. Mine."));
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(backend.clone());
        let doc = "chapter:reopening";
        let store = DocStore::with_backend(backend.clone(), doc);
        block_on(record_seed_in(&backend, doc, &seed)).unwrap();
        block_on(store.replace_unlocked(&mine)).unwrap();
        let line = block_on(store.read_line()).unwrap();

        assert!(claim_surface(221, doc));
        assert!(!body_is_open(doc), "bound, no session yet");
        // Past the first look, as if it had bound while the carry waited for the lock.
        assert_eq!(block_on(carry_closed_body_in(&backend, doc, "book", &canonical)).unwrap(), ClosedCarry::Open);
        assert_eq!(block_on(carry_closed_body(doc, "book", &canonical)).unwrap(), ClosedCarry::Open);
        assert_eq!(block_on(store.read_line()).unwrap(), line, "nothing replaced");
        assert!(block_on(has_seed(doc)), "its seed stays");

        // Let go again: carried.
        release_surface(221);
        assert_eq!(block_on(carry_closed_body(doc, "book", &canonical)).unwrap(), ClosedCarry::Carried);
        crate::sync::forget_unsent_label(doc);
    }

    /// Review round 2: the editor's copy is taken after the stored copy has been read, and
    /// when it is not kept nothing touches the store between that snapshot and the return,
    /// so the install that follows at once holds every keystroke typed meanwhile (on web
    /// every store call is a real await).
    #[test]
    fn the_editors_copy_is_taken_after_the_stored_one_is_read() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (ours, _) = b.seeded_from(&canonical);
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let doc = "chapter:order";
        block_on(DocStore::with_backend(disk.clone(), doc).publish_snapshot(&ours)).unwrap();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let backend: Rc<dyn Store> = Rc::new(Recording { inner: disk, calls: calls.clone() });

        let at_snapshot = Rc::new(RefCell::new(None));
        let live = {
            let (calls, at_snapshot, ours) = (calls.clone(), at_snapshot.clone(), ours.clone());
            move || {
                *at_snapshot.borrow_mut() = Some(calls.borrow().len());
                Some(ours)
            }
        };
        let did = block_on(keep_beside(&backend, doc, live, &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::NothingNew);
        let at = at_snapshot.borrow().expect("the editor's copy was taken");
        let calls = calls.borrow();
        assert!(
            calls[..at].iter().any(|c| c.starts_with(&format!("get {doc}/"))),
            "the stored copy is read before the editor's is taken: {calls:?}"
        );
        assert_eq!(calls[at..].len(), 0, "nothing awaited after the editor's copy is taken: {calls:?}");
    }

    /// An edit counted while the store was being read (the author emptied the chapter while
    /// waiting) is seen when the editor's copy is decided: the emptied copy is kept.
    #[test]
    fn an_edit_counted_while_waiting_keeps_an_emptied_copy() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let empty = b.hosted(&b.doc(r#"{"type":"paragraph"}"#));
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let doc = "chapter:emptied-while-waiting";
        let live = {
            let empty = empty.clone();
            move || {
                crate::sync::mark_unsent(doc, "book");
                Some(empty)
            }
        };
        let did = block_on(keep_beside(&backend, doc, live, &canonical, false)).unwrap();
        assert_eq!(did, KeptBeside::Kept);
        crate::sync::forget_unsent_label(doc);
    }

    /// `adopt_moved_line`'s decision: this tab's copy is kept only if it holds something the
    /// stored copy another tab put in its place lacks.
    #[test]
    fn a_tab_copy_another_tab_replaced_is_kept_only_if_it_holds_something_new() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let now = b.para("Written on device A. And more.");
        let longer = b.edited(&canonical, &now, &b.para("Written on device A. And more. Stored."));
        // The replacement as another tab stored it: a snapshot and a delta.
        let stored = PersistedDoc { snapshot: canonical.clone(), deltas: vec![delta_between(&canonical, &longer)] };
        let (shown, shown_node) = b.seeded_from(&longer);

        assert_eq!(tab_copy_to_keep(Some(shown.clone()), &stored, false), None, "holds nothing new");
        assert_eq!(tab_copy_to_keep(None, &stored, false), None);
        let extra = b.edited(&shown, &shown_node, &b.para("Written on device A. And more. Stored. Only this tab."));
        assert_eq!(tab_copy_to_keep(Some(extra.clone()), &stored, false), Some(extra), "an extra sentence: kept");
        assert!(tab_copy_to_keep(Some(b"not a document".to_vec()), &stored, false).is_some());
    }

    /// The page went while a body opened here for the first time was still on its way into
    /// the store: what was typed is kept with the document it was typed into, and the next
    /// page puts both where they belong, whatever it finds there, and only once.
    #[test]
    fn typing_kept_with_its_own_document_is_taken_in_wherever_that_got_to() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Finds {
            /// Nothing: the document never reached the store.
            Nothing,
            /// The document, stored after all.
            Itself,
            /// The server's copy, swept in since.
            Servers,
            /// The server's copy, rewritten where this device typed.
            Conflict,
        }
        let b = Bodies::new();
        for finds in [Finds::Nothing, Finds::Itself, Finds::Servers, Finds::Conflict] {
            crate::account::take_account_for_test(Some("ada"));
            let canonical = match finds {
                Finds::Conflict => b.hosted(&b.para("Rewritten on device A.")),
                _ => b.canonical(),
            };
            let (seed, seeded_node) = b.seeded_from(&b.canonical());
            let typed_node = b.para("Written on device A. And more. Typed.");
            let typed = b.edited(&seed, &seeded_node, &typed_node);
            let dir = tempfile::tempdir().expect("tempdir");
            let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            use_test_backend(backend.clone());
            let doc = "chapter:first-open";
            let store = DocStore::with_backend(backend.clone(), doc);

            let sink = OutboundSink::new(store.clone(), "book");
            *sink.base.borrow_mut() = Some(seed.as_slice().into());
            sink.record(delta_between(&seed, &typed));
            crate::unstored::keep_now();
            let left = crate::unstored::page_gone_for_test();
            assert_eq!(left.len(), 1, "{finds:?}");
            match finds {
                Finds::Nothing => {}
                Finds::Itself => drop(block_on(store.replace_unlocked(&seed)).unwrap()),
                Finds::Servers | Finds::Conflict => drop(block_on(store.replace_unlocked(&canonical)).unwrap()),
            }
            // Twice: the page may go again before the entry does.
            for round in 0..2 {
                crate::unstored::left_for_test(&left);
                block_on(crate::unstored::restore(&store));
                assert!(crate::unstored::page_gone_for_test().is_empty(), "{finds:?} {round}: forgotten");
                let stored = crate::sync::body_whole(&block_on(store.load()).unwrap().expect("stored")).unwrap();
                let shown: DocNode = serde_json::from_str(&project_rescue(&whole(stored)).unwrap()).unwrap();
                let expected = if finds == Finds::Conflict { b.para("Rewritten on device A.") } else { typed_node.clone() };
                assert_eq!(b.schema.node_from_doc(&shown).unwrap(), expected, "{finds:?} {round}");
                let kept = block_on(rescued_copies_in(&backend)).unwrap().len();
                assert_eq!(kept, usize::from(finds == Finds::Conflict), "{finds:?} {round}: kept aside once");
            }
            if finds == Finds::Nothing {
                // What a 409 needs to carry the typing onto the server's copy.
                assert_eq!(block_on(read_seed_in(&backend, doc)).unwrap(), Some(seed.clone()));
            }
            crate::sync::forget_unsent_label(doc);
        }
    }

    /// A device typed into a chapter it had just seeded from the server's text, before its
    /// first exchange, and closed it; the server's copy (409) then replaces it. The typing is
    /// carried onto the server's copy, which takes the stored copy's place, counted unsent:
    /// nothing is kept aside, and nothing is lost. The seed goes once it has been used.
    #[test]
    fn a_closed_body_typed_in_before_its_first_exchange_is_carried_not_kept() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded_node) = b.seeded_from(&canonical);
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(backend.clone());
        let doc = "chapter:typed-early";

        let store = DocStore::with_backend(backend.clone(), doc);
        block_on(record_seed_in(&backend, doc, &seed)).unwrap();
        let generation = block_on(store.publish_snapshot(&seed)).unwrap();
        let typed_node = b.para("Written on device A. And more. Typed on B.");
        let typed = b.edited(&seed, &seeded_node, &typed_node);
        block_on(store.append_delta(&generation, 1, &delta_between(&seed, &typed))).unwrap();

        assert!(!block_on(install_server_body(doc, "book", &canonical)).unwrap());
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty(), "carried, not kept");
        let stored = block_on(store.load()).unwrap().expect("stored");
        let carried = crate::sync::body_whole(&stored).expect("reads");
        let shown: DocNode = serde_json::from_str(&project_rescue(&whole(carried.clone())).unwrap()).unwrap();
        assert_eq!(b.schema.node_from_doc(&shown).unwrap(), typed_node, "the typing is in it, once");
        assert_eq!(
            crate::sync::body_covers(&whole(carried), &whole(canonical.clone())),
            Some(true),
            "it descends from the server's copy, so a delivery sends it"
        );
        assert!(crate::sync::label_has_unsent(doc), "unsent until the server confirms it");
        assert!(block_on(body_shares_server_history(doc)).unwrap());
        assert_eq!(block_on(read_seed_in(&backend, doc)).unwrap(), None, "the seed is let go of");
        crate::sync::forget_unsent_label(doc);
    }

    /// The editor's copy is carried only if it holds all of the stored one (on this tab's
    /// own line): work another tab stored and this editor never took in is not dropped (the
    /// copies are kept aside instead). With no copy at all nothing is carried either.
    #[test]
    fn a_stored_copy_holding_more_than_the_editors_is_not_carried() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded_node) = b.seeded_from(&canonical);
        let mine = b.edited(&seed, &seeded_node, &b.para("Written on device A. And more. Mine."));
        let theirs_tab = b.edited(&seed, &seeded_node, &b.para("Written on device A. And more. Other tab."));
        let stored = PersistedDoc { snapshot: seed.clone(), deltas: vec![delta_between(&seed, &theirs_tab)] };
        let plan = plan_install(Some(&seed), Some(&stored), false, Some(&mine), &canonical, "d");
        assert!(matches!(plan, InstallPlan::Install { keep: true, carried: false, adopt: None, .. }), "{plan:?}");
        // The stored copy is all in the editor's: carried, nothing kept.
        let stored = PersistedDoc { snapshot: seed.clone(), deltas: vec![delta_between(&seed, &mine)] };
        let plan = plan_install(Some(&seed), Some(&stored), false, Some(&mine), &canonical, "d");
        let InstallPlan::Install { install, keep: false, carried: true, adopt: None, .. } = plan else {
            panic!("carried: {plan:?}")
        };
        assert_eq!(shown_as(&b, &install), b.para("Written on device A. And more. Mine."));
        // Only opened: the server's copy as it is.
        let plan = plan_install(Some(&seed), Some(&whole(seed.clone())), false, Some(&seed), &canonical, "d");
        let InstallPlan::Install { install, keep: false, carried: false, adopt: None, .. } = plan else {
            panic!("the server's copy: {plan:?}")
        };
        assert_eq!(install, canonical);
        // No copy at all: nothing to carry, kept-aside path (which then has nothing to keep).
        let plan = plan_install(Some(&seed), None, false, None, &canonical, "d");
        assert!(matches!(plan, InstallPlan::Install { keep: true, carried: false, .. }), "{plan:?}");
    }

    /// Review M1, the courier in another tab: a copy already carried onto the server's (it
    /// descends from it) met again with a seed (one left behind, or written again before
    /// the first was let go of) is not carried a second time, which would make its typing
    /// twice; it is delivered as it is.
    #[test]
    fn a_copy_already_carried_is_not_carried_again() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, seeded_node) = b.seeded_from(&canonical);
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(backend.clone());
        let doc = "chapter:carried-twice";
        let store = DocStore::with_backend(backend.clone(), doc);
        block_on(record_seed_in(&backend, doc, &seed)).unwrap();
        let generation = block_on(store.publish_snapshot(&seed)).unwrap();
        let typed_node = b.para("Written on device A. And more. Typed on B.");
        let typed = b.edited(&seed, &seeded_node, &typed_node);
        block_on(store.append_delta(&generation, 1, &delta_between(&seed, &typed))).unwrap();

        let first = block_on(carry_closed_body_in(&backend, doc, "book", &canonical)).unwrap();
        assert_eq!(first, ClosedCarry::Carried);
        let carried = crate::sync::body_whole(&block_on(store.load()).unwrap().unwrap()).unwrap();

        block_on(record_seed_in(&backend, doc, &seed)).unwrap();
        let again = block_on(carry_closed_body_in(&backend, doc, "book", &canonical)).unwrap();
        assert_eq!(again, ClosedCarry::Related);
        let stored = crate::sync::body_whole(&block_on(store.load()).unwrap().unwrap()).unwrap();
        assert_eq!(stored, carried, "nothing written");
        let shown: DocNode = serde_json::from_str(&project_rescue(&whole(stored)).unwrap()).unwrap();
        assert_eq!(b.schema.node_from_doc(&shown).unwrap(), typed_node, "the typing is in it once");
        assert_eq!(block_on(read_seed_in(&backend, doc)).unwrap(), None, "the stale seed is let go of");
        crate::sync::forget_unsent_label(doc);
    }

    /// Paragraphs, as a document.
    fn paras(b: &Bodies, texts: &[&str]) -> rinch_editor_core::Node {
        let blocks: Vec<String> = texts
            .iter()
            .map(|t| format!(r#"{{"type":"paragraph","content":[{{"type":"text","text":"{t}"}}]}}"#))
            .collect();
        b.doc(&blocks.join(","))
    }

    /// A whole body document as the editor would show it.
    fn shown_as(b: &Bodies, bytes: &[u8]) -> rinch_editor_core::Node {
        let doc: DocNode = serde_json::from_str(&project_rescue(&whole(bytes.to_vec())).unwrap()).unwrap();
        b.schema.node_from_doc(&doc).unwrap()
    }

    /// Review round 2: an open editor whose copy already shares the server's history (a
    /// seed left behind, an answer come late) installs nothing and exchanges again; with no
    /// editor copy, the stored one decides.
    #[test]
    fn an_open_copy_already_sharing_the_servers_history_installs_nothing() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, _) = b.seeded_from(&canonical);
        let now = b.para("Written on device A. And more.");
        let live = b.edited(&canonical, &now, &b.para("Written on device A. And more. Typed."));
        let plan = plan_install(Some(&seed), None, false, Some(&live), &canonical, "d");
        assert!(matches!(plan, InstallPlan::Related), "{plan:?}");
        let plan = plan_install(Some(&seed), Some(&whole(live.clone())), true, None, &canonical, "d");
        assert!(matches!(plan, InstallPlan::Related), "{plan:?}");
        // Unrelated (a seeded copy): installed.
        let plan = plan_install(Some(&seed), None, false, Some(&seed), &canonical, "d");
        assert!(matches!(plan, InstallPlan::Install { adopt: None, carried: false, keep: false, .. }), "{plan:?}");
    }

    /// Review S1 / should-3: tab Y carried its typing onto the server's copy and stored it
    /// on a new line; tab Z, seeded on its own and typed into, then meets the 409. Z takes
    /// the stored copy on its line (never the bare server copy over it), carries its own
    /// typing onto it, and both tabs' typing is there once. Also when the server moved on
    /// since Y's install (the stored copy shares its history without holding all of it).
    #[test]
    fn another_tabs_carried_copy_is_taken_and_this_tabs_typing_carried_once() {
        let b = Bodies::new();
        let written = paras(&b, &["One.", "Two.", "Three.", "Four.", "Five."]);
        let server = b.hosted(&written);
        // Tab Y: seeded, typed, carried onto the server's copy, stored on a line of its own.
        let seed_y = b.hosted(&written);
        let typed_y = paras(&b, &["One. By Y.", "Two.", "Three.", "Four.", "Five."]);
        let ours_y = b.edited(&seed_y, &written, &typed_y);
        let crate::body_carry::Carry::Carried(carried_y) = crate::body_carry::carry(&seed_y, &ours_y, &server) else {
            panic!("Y carries")
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let store = DocStore::with_backend(backend.clone(), "chapter:two-tabs");
        let generation = block_on(store.publish_snapshot(&carried_y)).unwrap();
        let stored = block_on(store.load()).unwrap().unwrap();
        // Tab Z: seeded on its own, typed into another paragraph.
        let seed_z = b.hosted(&written);
        let live_z = b.edited(&seed_z, &written, &paras(&b, &["One.", "Two.", "Three.", "Four.", "Five. By Z."]));

        let check = |server: &[u8], expected: &rinch_editor_core::Node| {
            let plan = plan_install(Some(&seed_z), Some(&stored), true, Some(&live_z), server, "chapter:two-tabs");
            let summary = match &plan {
                InstallPlan::Related => "related".to_string(),
                InstallPlan::Install { adopt, keep, carried, .. } => {
                    format!("adopt {:?}, keep {keep}, carried {carried}", adopt.as_ref().map(Option::is_some))
                }
            };
            let InstallPlan::Install { install, adopt: Some(Some(update)), keep: false, carried: true, .. } = plan else {
                panic!("takes the stored line and carries Z's typing: {summary}")
            };
            assert_eq!(&shown_as(&b, &install), expected);
            let text = format!("{:?}", shown_as(&b, &install));
            assert_eq!(text.matches("By Y.").count(), 1, "{text}");
            assert_eq!(text.matches("By Z.").count(), 1, "{text}");
            assert_eq!(crate::sync::body_covers(&whole(install.clone()), &whole(server.to_vec())), Some(true));
            // The stored line with the one delta reads as what the editor took.
            let onto = PersistedDoc { snapshot: carried_y.clone(), deltas: vec![update] };
            assert_eq!(&shown_as(&b, &crate::sync::body_whole(&onto).unwrap()), expected);
            assert_eq!(crate::sync::body_covers(&onto, &whole(install)), Some(true));
        };
        check(&server, &paras(&b, &["One. By Y.", "Two.", "Three.", "Four.", "Five. By Z."]));
        // The server moved on (A edited the third paragraph) since Y installed its copy. (Each
        // side's edit has a paragraph none touched beside it: the merge works by paragraph.)
        let moved_on = b.edited(&server, &written, &paras(&b, &["One.", "Two.", "Three. By A.", "Four.", "Five."]));
        check(&moved_on, &paras(&b, &["One. By Y.", "Two.", "Three. By A.", "Four.", "Five. By Z."]));

        // Z only opened it: the stored copy as it is (with the server's newer edits), and no
        // copy kept.
        let InstallPlan::Install { install, adopt: Some(update), keep: false, carried: false, .. } =
            plan_install(Some(&seed_z), Some(&stored), true, Some(&seed_z), &moved_on, "chapter:two-tabs")
        else {
            panic!("takes the stored line")
        };
        assert_eq!(shown_as(&b, &install), paras(&b, &["One. By Y.", "Two.", "Three. By A.", "Four.", "Five."]));
        assert!(update.is_some(), "the server's newer edit goes onto the stored line");
        let InstallPlan::Install { adopt: Some(None), .. } =
            plan_install(Some(&seed_z), Some(&stored), true, Some(&seed_z), &server, "chapter:two-tabs")
        else {
            panic!("nothing to add to a stored copy holding all of the server's")
        };
        // This tab's own line (not moved): a new line holding the server's copy, as before.
        let InstallPlan::Install { adopt: None, .. } =
            plan_install(Some(&seed_z), Some(&whole(live_z.clone())), false, Some(&live_z), &server, "chapter:two-tabs")
        else {
            panic!("a new line")
        };
        let _ = generation;
    }

    /// Review round 3: `keep_beside` treats a stored copy the installed one covers by
    /// history as adding nothing. The adopted case: another tab's carried copy is stored,
    /// and what is installed is it merged with the server's newer copy. It does not read as
    /// the installed copy (it lacks A's newer edit) and is marked unsent, so only the covers
    /// rule keeps it from becoming a rescued copy.
    #[test]
    fn a_stored_copy_the_installed_one_covers_is_not_kept() {
        let b = Bodies::new();
        let written = paras(&b, &["One.", "Two.", "Three."]);
        let server = b.hosted(&written);
        let seed_y = b.hosted(&written);
        let ours_y = b.edited(&seed_y, &written, &paras(&b, &["One. By Y.", "Two.", "Three."]));
        let crate::body_carry::Carry::Carried(carried_y) = crate::body_carry::carry(&seed_y, &ours_y, &server) else {
            panic!("Y carries")
        };
        let moved_on = b.edited(&server, &written, &paras(&b, &["One.", "Two.", "Three. By A."]));
        let installed = crate::body_carry::union(&carried_y, &moved_on).unwrap();
        assert_ne!(shown_as(&b, &installed), shown_as(&b, &carried_y), "the copies read differently");

        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let doc = "chapter:covered";
        block_on(DocStore::with_backend(backend.clone(), doc).publish_snapshot(&carried_y)).unwrap();
        let did = block_on(keep_beside(&backend, doc, || None, &installed, true)).unwrap();
        assert_eq!(did, KeptBeside::NothingNew);
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty());
    }

    /// The data-safety edge of that rule: a stored copy related to the installed one whose
    /// only extra is a **deletion** (yrs keeps deletions out of the state vector, so its
    /// state vector is covered while its delete set is not) holds something the installed
    /// copy lacks, and is kept. A rule comparing state vectors alone would drop it.
    #[test]
    fn a_stored_copy_whose_only_extra_is_a_deletion_is_kept() {
        use yrs::updates::decoder::Decode;
        use yrs::{Array, ReadTxn, Transact};
        let b = Bodies::new();
        let installed = b.hosted(&paras(&b, &["One.", "Two."]));
        // The same document with the second paragraph deleted, and nothing else.
        let load = |bytes: &[u8]| {
            let doc = yrs::Doc::new();
            doc.transact_mut().apply_update(yrs::Update::decode_v1(bytes).unwrap()).unwrap();
            doc
        };
        let deleted = {
            let doc = load(&installed);
            let content = doc.get_or_insert_array("content");
            content.remove_range(&mut doc.transact_mut(), 1, 1);
            let bytes = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
            bytes
        };
        assert_eq!(shown_as(&b, &deleted), paras(&b, &["One."]));
        // The edge itself: by state vector alone, the installed copy holds all of it…
        let (sv_installed, sv_deleted) =
            (load(&installed).transact().state_vector(), load(&deleted).transact().state_vector());
        assert!(
            sv_deleted.iter().all(|(client, clock)| sv_installed.get(client) >= *clock),
            "precondition: a state-vector comparison would call it covered"
        );
        // …but not by history.
        assert_eq!(crate::sync::body_covers(&whole(installed.clone()), &whole(deleted.clone())), Some(false));

        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let doc = "chapter:deleted-here";
        block_on(DocStore::with_backend(backend.clone(), doc).publish_snapshot(&deleted)).unwrap();
        let did = block_on(keep_beside(&backend, doc, || None, &installed, true)).unwrap();
        assert_eq!(did, KeptBeside::Kept, "a deletion is work");
        assert_eq!(block_on(rescued_copies_in(&backend)).unwrap().len(), 1);
        // The same for the editor's copy.
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let did = block_on(keep_beside(&backend, doc, || Some(deleted.clone()), &installed, true)).unwrap();
        assert_eq!(did, KeptBeside::Kept, "a deletion in the editor is work");
    }

    /// Review S3: a closed copy seeded here and never typed in takes the server's copy (so
    /// its courier has it delivered, rather than striking every pass), and its seed goes.
    #[test]
    fn a_closed_copy_with_no_edit_of_its_own_takes_the_servers() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (seed, _) = b.seeded_from(&canonical);
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(backend.clone());
        let doc = "chapter:only-opened";
        let store = DocStore::with_backend(backend.clone(), doc);
        block_on(record_seed_in(&backend, doc, &seed)).unwrap();
        block_on(store.publish_snapshot(&seed)).unwrap();

        let done = block_on(carry_closed_body_in(&backend, doc, "book", &canonical)).unwrap();
        assert_eq!(done, ClosedCarry::Replaced);
        let stored = block_on(store.load()).unwrap().unwrap();
        assert_eq!(crate::sync::body_whole(&stored).unwrap(), crate::sync::body_whole(&whole(canonical.clone())).unwrap());
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty());
        assert!(!crate::sync::label_has_unsent(doc), "nothing of its own to send");
        assert!(block_on(body_shares_server_history(doc)).unwrap());
        assert_eq!(block_on(read_seed_in(&backend, doc)).unwrap(), None);
    }

    /// `install_server_body` for a body no editor holds: the stored copy is kept only if it
    /// holds something the server's lacks.
    #[test]
    fn a_closed_body_only_opened_here_is_not_kept() {
        let b = Bodies::new();
        let canonical = b.canonical();
        let (ours, seeded_node) = b.seeded_from(&canonical);
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(backend.clone());

        let store = DocStore::with_backend(backend.clone(), "chapter:closed");
        block_on(store.publish_snapshot(&ours)).unwrap();
        assert!(!block_on(install_server_body("chapter:closed", "book", &canonical)).unwrap());
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty(), "only opened: not kept");

        let typed = b.edited(&ours, &seeded_node, &b.para("Written on device A. And more. Only here."));
        block_on(store.publish_snapshot(&typed)).unwrap();
        assert!(!block_on(install_server_body("chapter:closed", "book", &canonical)).unwrap());
        assert_eq!(block_on(rescued_copies_in(&backend)).unwrap().len(), 1, "written here: kept");
    }

    /// Nothing stored yet is not a rescue — a fresh document has nothing to keep.
    #[test]
    fn nothing_durable_means_nothing_to_preserve() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        assert!(!block_on(preserve_local_copy_in(&backend, "chapter:fresh")).unwrap());
        assert!(block_on(rescued_copies_in(&backend)).unwrap().is_empty());
    }

    /// The one-time recovery sweep: body docs written before the surface-binding fix
    /// are discarded (they may hold another chapter's text, and a stored body doc is
    /// adopted in preference to the REST copy), structure docs are kept, and a second
    /// run is a no-op.
    #[test]
    fn recovery_discards_body_docs_once_and_keeps_structure_docs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        block_on(backend.put("chapter:one/manifest", b"g0")).unwrap();
        block_on(backend.put("chapter:one/g0/snapshot", b"stale bytes")).unwrap();
        block_on(backend.put("note:n/manifest", b"g0")).unwrap();
        block_on(backend.put("book:b/manifest", b"g0")).unwrap();
        block_on(backend.put("user:u/manifest", b"g0")).unwrap();

        block_on(body_docs_swept(&backend)).unwrap();

        assert!(
            block_on(backend.list("chapter:")).unwrap().is_empty(),
            "chapter bodies are discarded"
        );
        assert!(
            block_on(backend.list("note:")).unwrap().is_empty(),
            "note bodies are discarded"
        );
        assert_eq!(
            block_on(backend.list("book:")).unwrap().len(),
            1,
            "book structure docs are untouched — they were never written by the race"
        );
        assert_eq!(block_on(backend.list("user:")).unwrap().len(), 1);

        // A doc written after the sweep survives a second call (no repeat wipe).
        block_on(backend.put("chapter:two/manifest", b"g0")).unwrap();
        block_on(body_docs_swept(&backend)).unwrap();
        assert_eq!(
            block_on(backend.list("chapter:")).unwrap().len(),
            1,
            "the sweep runs once, not on every attach"
        );
    }

    /// Two panes of one page attach at once when it is loaded (P10c): the second finds the
    /// sweep running. It waits, and never seeds over what is stored; and a sweep that ends
    /// with a storage error is run again by whoever waited, not left "running" for good
    /// (every later open would have seeded over the stored copy).
    #[test]
    fn an_attach_that_finds_the_sweep_running_waits_for_it() {
        use std::task::{Context, Poll};
        BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        for ends in [Recovery::Done, Recovery::NotStarted] {
            block_on(backend.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION)).unwrap();
            BODY_RECOVERY.with(|r| r.set(Recovery::Running));
            let running = Sweep { ends };
            let mut cx = Context::from_waker(std::task::Waker::noop());
            let mut waits = Box::pin(body_docs_swept(&backend));
            assert!(matches!(waits.as_mut().poll(&mut cx), Poll::Pending), "it waits");
            assert!(RECOVERY_WAITERS.with(|w| !w.borrow().is_empty()), "and is told when it is over");
            drop(running);
            assert!(matches!(waits.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
            assert!(BODY_RECOVERY.with(|r| r.get()) == Recovery::Done);
        }
    }

    /// The acceptance test: a chapter Automerge doc, edited, persisted through
    /// [`DocStore`] (snapshot + delta log) onto an `FsStore`, dropped, then
    /// reconstructed from a *fresh* store over the same directory — and the
    /// reconstructed editor content must equal the original, byte-for-byte in the
    /// durable `DocNode` shape.
    #[test]
    fn chapter_doc_survives_persist_drop_reload() {
        let schema = Rc::new(Schema::starter_kit());

        // Seed content (what start_collaboration_host would snapshot).
        let seed_json = r#"{"type":"doc","content":[
            {"type":"paragraph","content":[{"type":"text","text":"The lantern guttered against the fog."}]}
        ]}"#;
        // Edited content (what the author types afterwards — the delta).
        let edited_json = r#"{"type":"doc","content":[
            {"type":"paragraph","content":[{"type":"text","text":"The lantern guttered against the fog while the harbour bell counted the hours."}]},
            {"type":"paragraph","content":[
                {"type":"text","text":"A second line, "},
                {"type":"text","text":"bold","marks":[{"type":"bold"}]},
                {"type":"text","text":" for good measure."}
            ]}
        ]}"#;

        let seed_node = node_from_json(&schema, seed_json);
        let edited_node = node_from_json(&schema, edited_json);
        let expected: DocNode = edited_node.to_doc().unwrap();

        let dir = tempfile::tempdir().expect("tempdir");

        // ── Author session: host from seed, edit, persist snapshot + delta ──
        {
            let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let ds = DocStore::with_backend(store, "chapter:proof");

            let state = EditorState::create(
                schema.clone(),
                seed_node.clone(),
                rinch_editor_core::default_plugins(),
            );
            let mut session = CollabSession::new(&state).expect("project seed");
            let snapshot = session.snapshot();
            let generation = block_on(ds.publish_snapshot(&snapshot)).unwrap();

            // Project the edit and capture its incremental delta.
            session
                .record_local(&schema, &seed_node, &edited_node)
                .expect("project edit");
            // Fallible since rinch #190 (yrs encodes the delta rather than handing
            // back a buffer it always has).
            let delta = session.save_incremental().expect("encode the edit's delta");
            assert!(!delta.is_empty(), "an edit must produce a non-empty delta");
            block_on(ds.append_delta(&generation, 0, &delta)).unwrap();
        } // drop store + DocStore entirely — simulate app exit

        // ── Reopen: fresh FsStore over the same dir, reconstruct, compare ──
        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(reopened, "chapter:proof");
        let persisted = block_on(ds.load()).unwrap().expect("a persisted doc");
        assert_eq!(persisted.deltas.len(), 1, "one delta was appended");

        // Reconstruct exactly as attach_chapter_inner's guest path does: adopt the
        // base snapshot, then replay the delta log.
        let mut guest = CollabSession::from_bytes(&persisted.snapshot).expect("load snapshot");
        let base_state = EditorState::create(
            schema.clone(),
            guest.projected_doc(&schema).unwrap(),
            rinch_editor_core::default_plugins(),
        );
        guest
            .integrate_incremental(&base_state, &persisted.deltas[0])
            .expect("replay delta");

        let reconstructed: DocNode = guest.projected_doc(&schema).unwrap().to_doc().unwrap();
        assert_eq!(
            reconstructed, expected,
            "reconstructed chapter content must equal the edited original"
        );
    }

    /// A project copy set aside after a refusal can be read: it is shown as the chapters
    /// and notes it held (an unrenderable copy used to show only "could not be
    /// projected").
    #[test]
    fn a_set_aside_project_copy_is_shown_as_its_chapters_and_notes() {
        let mut book = plotweb_crdt::BookStructure::default();
        book.title = "B".into();
        book.chapters = vec![("c1".into(), "Opening".into()), ("c2".into(), "Storm".into())];
        book.add_note("n1", "Cast", None, None);
        book.add_note("n2", "Alice", Some("n1"), None);
        let mut project = plotweb_crdt::project::project_from_book("b", &book).unwrap().project;
        let copy = PersistedDoc { snapshot: project.save(), deltas: Vec::new() };
        let json = structure_listing(&copy).expect("a listing");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let lines: Vec<String> = v["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["content"][0]["text"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            lines,
            vec![
                "Chapters, as this device had them:",
                "1. Opening",
                "2. Storm",
                "Notes, as this device had them:",
                "Cast",
                "\u{2014} Alice",
            ]
        );
        // Not a document at all: no listing (the viewer says the bytes are still kept).
        let junk = PersistedDoc { snapshot: b"junk".to_vec(), deltas: Vec::new() };
        assert!(structure_listing(&junk).is_none());
    }
}

/// Two tabs typing in one body, and one compacting while the other appends: nothing
/// either stored is lost. Plain yrs documents stand in for the editors' sessions (the
/// store does not know the difference).
#[cfg(test)]
mod tab_tests {
    use super::*;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    use yrs::updates::decoder::Decode;
    use yrs::{GetString, ReadTxn, StateVector, Text, Transact, Update};

    fn block_on<F: Future>(fut: F) -> F::Output {
        fn noop(_: *const ()) {}
        fn clone_raw(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone_raw, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        match Box::pin(fut).as_mut().poll(&mut cx) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("fs-backed storage future unexpectedly pended"),
        }
    }

    fn type_in(doc: &yrs::Doc, words: &str) -> Vec<u8> {
        let text = doc.get_or_insert_text("t");
        let before = doc.transact().state_vector();
        {
            let mut txn = doc.transact_mut();
            let len = text.len(&txn);
            text.insert(&mut txn, len, words);
        }
        doc.transact().encode_diff_v1(&before)
    }

    fn whole(doc: &yrs::Doc) -> Vec<u8> {
        doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    fn apply(doc: &yrs::Doc, bytes: &[u8]) {
        doc.transact_mut().apply_update(Update::decode_v1(bytes).unwrap()).unwrap();
    }

    fn read_back(ds: &DocStore) -> String {
        let doc = yrs::Doc::new();
        let stored = block_on(ds.load()).unwrap().expect("stored");
        for blob in std::iter::once(&stored.snapshot).chain(stored.deltas.iter()) {
            apply(&doc, blob);
        }
        let text = doc.get_or_insert_text("t");
        text.get_string(&doc.transact())
    }

    fn published(c: Compacted) -> (String, String) {
        match c {
            Compacted::Published { generation, line } => (generation, line),
            _ => panic!("expected a publish"),
        }
    }

    #[test]
    fn a_delta_appended_after_another_tab_compacted_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(backend, "chapter:two-tabs");

        // Tab A opens the chapter and types.
        let a = yrs::Doc::new();
        type_in(&a, "Alpha. ");
        let (gen_a, line) = published(block_on(ds.compact(None, |_| {}, || Some(whole(&a)))).unwrap());

        // Tab B opens it (compacting into a generation of its own) and types.
        let b = yrs::Doc::new();
        let (gen_b, line_b) =
            published(block_on(ds.compact(Some(&line), |blob| apply(&b, blob), || Some(whole(&b)))).unwrap());
        assert_ne!(gen_a, gen_b);
        assert_eq!(line, line_b, "a compaction continues the line");
        let delta_b = type_in(&b, "Beta. ");
        assert!(matches!(
            block_on(ds.append_live(Some(&line), &gen_b, next_delta_seq(), &delta_b)).unwrap(),
            Appended::Stored
        ));

        // A keeps typing into the generation it knows, which B's compaction swept: the
        // delta goes to the live one.
        let delta_a = type_in(&a, "Gamma. ");
        block_on(ds.append_live(Some(&line), &gen_a, next_delta_seq(), &delta_a)).unwrap();
        let text = read_back(&ds);
        assert!(text.contains("Alpha") && text.contains("Beta") && text.contains("Gamma"), "{text:?}");

        // What the old append did: into the swept generation, where no read looks.
        let delta_a = type_in(&a, "Delta. ");
        block_on(ds.append_delta(&gen_a, next_delta_seq(), &delta_a)).unwrap();
        assert!(!read_back(&ds).contains("Delta"), "the old way loses it");

        // A compacts: it takes in B's text, and the store keeps everything both stored.
        published(block_on(ds.compact(Some(&line), |blob| apply(&a, blob), || Some(whole(&a)))).unwrap());
        let in_a = a.get_or_insert_text("t").get_string(&a.transact());
        assert!(in_a.contains("Beta"), "A's session shows B's text: {in_a:?}");
        let text = read_back(&ds);
        assert!(["Alpha", "Beta", "Gamma", "Delta"].iter().all(|w| text.contains(w)), "{text:?}");
    }

    #[test]
    fn a_tab_whose_document_was_replaced_writes_nothing_into_the_new_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(backend, "chapter:replaced");
        let a = yrs::Doc::new();
        type_in(&a, "Ours. ");
        let (gen_a, line) = published(block_on(ds.compact(None, |_| {}, || Some(whole(&a)))).unwrap());

        // Another tab puts the server's copy (another history) in its place.
        let server = yrs::Doc::new();
        type_in(&server, "Theirs. ");
        let (_, new_line) = block_on(ds.replace_unlocked(&whole(&server))).unwrap();
        assert_ne!(line, new_line);

        let delta = type_in(&a, "More of ours. ");
        assert!(matches!(
            block_on(ds.append_live(Some(&line), &gen_a, next_delta_seq(), &delta)).unwrap(),
            Appended::LineMoved
        ));
        assert!(matches!(
            block_on(ds.compact(Some(&line), |_| panic!("nothing is merged"), || Some(whole(&a)))).unwrap(),
            Compacted::LineMoved
        ));
        assert_eq!(read_back(&ds), "Theirs. ");
    }

    #[test]
    fn only_this_tabs_own_deltas_count_as_its_own() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(backend.clone(), "chapter:whose");
        let a = yrs::Doc::new();
        let (generation, line) = published(block_on(ds.compact(None, |_| {}, || Some(whole(&a)))).unwrap());
        assert!(block_on(ds.only_ours(&generation)).unwrap());
        let delta = type_in(&a, "mine");
        block_on(ds.append_live(Some(&line), &generation, next_delta_seq(), &delta)).unwrap();
        assert!(block_on(ds.only_ours(&generation)).unwrap());
        block_on(backend.put(&format!("chapter:whose/{generation}/delta/0000000000-othertab"), &delta)).unwrap();
        assert!(!block_on(ds.only_ours(&generation)).unwrap());
        assert!(!block_on(ds.only_ours("g99")).unwrap());
    }
}
