//! Project documents for flagged books (phase P, slice P2).
//!
//! For a book named in `PLOTWEB_PROJECTS_BOOKS` (and cut over, which every book is once
//! git is frozen), the live structure is its `project:{id}` document
//! ([`plotweb_crdt::project`]) instead of its `book:{id}` document. Every existing
//! caller keeps working unchanged through the two seams in [`crate::routes`]:
//! [`crate::routes::cutover_structure`] serves [`legacy_view`] of the project, and
//! [`crate::routes::edit_cutover_structure`] turns an edit of today's book shape into
//! tree operations with [`apply_legacy_edit`]. **The flag is empty in production.**
//!
//! # Created once, by the server, never re-seeded
//!
//! A project is created from the book's current canonical `book:` document with
//! [`project_from_book`] (which repairs what it can and reports every repair), under the
//! `project:{id}` lock, and only when the store holds no trace of a project document for
//! the book (`sync::doc_exists`): a second seed from a book that has changed since would
//! fork the project's history. Clients never seed one.
//!
//! [`ensure`] is the one function that creates. It runs for every flagged book at boot
//! ([`boot`], before the server answers anything but `/health`, so the deploy log
//! carries every repair and refusal and a refused book is known before any request), and
//! lazily, under the same lock, wherever a flagged book is touched without one — a book
//! created after boot, or one whose `book:` document did not exist yet at boot.
//!
//! A book whose project would lose a document ([`MigrationRefusal`]) is refused: it is
//! remembered for the life of the process, stays on its `book:` document, and is not
//! gated (old clients keep working on it). Every boot tries again.
//!
//! # A project is only served while `book:` is where it was seeded
//!
//! Creation records the `book:` document's heads in a seed record
//! (`_projects/{id}/seed`, beside the store's documents, never a doc id) before it
//! writes the project. Before a book is served from an existing project, the project
//! must load and `book:` must still be at the recorded heads. If `book:` has moved
//! (structure edits made during a rollback, with the flag emptied, then the book
//! flagged again) the project is stale: serving it would silently drop those edits, and
//! re-seeding would fork its history, so the book is **refused** (stays on `book:`,
//! ungated) with a loud log line, and someone decides. An existing project that cannot
//! be read is refused the same way, never re-seeded. The lock-free tools ask
//! [`has_project`], which applies the same seed test.
//!
//! # The `book:` document is the frozen rollback copy
//!
//! Once a flagged book's project exists, nothing writes its `book:` document: the seams
//! write the project, sync refuses `book:` for the book (426 below schema 2, 410 at 2 or
//! above), and every other writer either goes through the seams or skips the book with a
//! log line. Emptying the flag and restarting rolls back to it (losing structure edits
//! made since; bodies are shared and lose nothing).
//!
//! # Lock order
//!
//! `project:{id}` before `book:{id}` (taken only to read the book while creating the
//! project). Nothing takes them the other way round.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use plotweb_crdt::project::{
    apply_legacy_edit, legacy_view, project_from_book, LegacyRefusal, MigrationFix,
    MigrationRefusal, Project,
};
use plotweb_crdt::BookStructure;

use crate::cutover::Cutover;
use crate::sync::DocLocks;
use crate::AppState;

/// The variable naming the flagged books.
pub const ENV: &str = "PLOTWEB_PROJECTS_BOOKS";

/// `on` runs the read-only audit at boot (see [`audit`]).
pub const AUDIT_ENV: &str = "PLOTWEB_PROJECTS_AUDIT";

/// The client schema a project-backed book requires (decision 2: older clients are
/// blocked from it entirely).
pub const REQUIRED_SCHEMA: u32 = 2;

/// The project document of `book_id`. It has the book's id.
pub fn doc_id(book_id: &str) -> String {
    format!("project:{book_id}")
}

// ── The flag ────────────────────────────────────────────────────────────────

#[derive(Debug)]
enum Source {
    /// A literal list, parsed like `PLOTWEB_CUTOVER_BOOKS` (comma-separated ids, `*`).
    Inline(Cutover),
    /// `@path`: the list is read from a file and re-read when it changes; a missing
    /// file flags nothing. For the e2e suite, which creates its books at runtime and
    /// cannot name them at boot.
    File {
        path: PathBuf,
        stamp: Option<(SystemTime, u64)>,
        list: Cutover,
    },
}

#[derive(Debug)]
struct Inner {
    source: Source,
    /// Books whose project creation was refused, with why. Not flagged in effect.
    refused: HashMap<String, String>,
    /// Books whose existing project was checked this process (it loads, and `book:` is
    /// at its seed heads). Cleared whenever the flag list changes, since `book:` can be
    /// written while a book is unflagged.
    verified: std::collections::HashSet<String>,
}

/// Which books are project-backed. Shared by every clone of the app state.
#[derive(Clone, Debug)]
pub struct Projects {
    inner: Arc<RwLock<Inner>>,
}

impl Default for Projects {
    fn default() -> Self {
        Self::off()
    }
}

impl Projects {
    /// Nothing flagged: every book stays on its `book:` document.
    pub fn off() -> Self {
        Self::parse("")
    }

    /// From `PLOTWEB_PROJECTS_BOOKS`; unset or empty is [`Self::off`].
    pub fn from_env() -> Self {
        Self::parse(&std::env::var(ENV).unwrap_or_default())
    }

    /// A list (`id,id`, `*`) or `@path` to a file holding one.
    pub fn parse(spec: &str) -> Self {
        let spec = spec.trim();
        let source = match spec.strip_prefix('@') {
            Some(path) => Source::File {
                path: PathBuf::from(path.trim()),
                stamp: None,
                list: Cutover::parse(""),
            },
            None => Source::Inline(Cutover::parse(spec)),
        };
        Projects {
            inner: Arc::new(RwLock::new(Inner {
                source,
                refused: HashMap::new(),
                verified: Default::default(),
            })),
        }
    }

    /// Replace the list (tests). Shared by every clone, like the gate's overrides.
    pub fn set(&self, spec: &str) {
        let fresh = Self::parse(spec);
        let source = std::mem::replace(
            &mut fresh.inner.write().unwrap().source,
            Source::Inline(Cutover::parse("")),
        );
        if let Ok(mut inner) = self.inner.write() {
            inner.source = source;
            inner.refused.clear();
            inner.verified.clear();
        }
    }

    /// Whether nothing is flagged (an empty literal list).
    pub fn is_off(&self) -> bool {
        self.inner
            .read()
            .map(|i| matches!(&i.source, Source::Inline(c) if c.is_empty()))
            .unwrap_or(false)
    }

    /// Whether `book_id` is named by the flag (refused or not).
    pub fn is_flagged(&self, book_id: &str) -> bool {
        self.refresh();
        let Ok(inner) = self.inner.read() else {
            return false;
        };
        match &inner.source {
            Source::Inline(list) | Source::File { list, .. } => list.is_cut_over(book_id),
        }
    }

    /// Whether `book_id`'s project creation was refused this process.
    pub fn is_refused(&self, book_id: &str) -> bool {
        self.inner
            .read()
            .map(|i| i.refused.contains_key(book_id))
            .unwrap_or(false)
    }

    /// Remember that `book_id` cannot become a project (it stays on `book:`).
    pub fn mark_refused(&self, book_id: &str, why: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.verified.remove(book_id);
            inner.refused.insert(book_id.to_string(), why.to_string());
        }
    }

    /// Whether `book_id`'s project was checked this process (see [`ensure`]).
    fn is_verified(&self, book_id: &str) -> bool {
        self.refresh();
        self.inner
            .read()
            .map(|i| i.verified.contains(book_id))
            .unwrap_or(false)
    }

    fn mark_verified(&self, book_id: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.verified.insert(book_id.to_string());
        }
    }

    /// For the boot log.
    pub fn describe(&self) -> String {
        self.refresh();
        let Ok(inner) = self.inner.read() else {
            return "unreadable".into();
        };
        let list = |c: &Cutover| {
            if c.is_all() {
                "every book (*)".to_string()
            } else if c.is_empty() {
                "no books".to_string()
            } else {
                let mut ids: Vec<&String> = c.book_ids().collect();
                ids.sort();
                ids.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            }
        };
        match &inner.source {
            Source::Inline(c) => list(c),
            Source::File { path, list: c, .. } => format!("{} (from {})", list(c), path.display()),
        }
    }

    fn refresh(&self) {
        let path = match self.inner.read() {
            Ok(inner) => match &inner.source {
                Source::File { path, .. } => path.clone(),
                Source::Inline(_) => return,
            },
            Err(_) => return,
        };
        let stamp = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        let Ok(mut guard) = self.inner.write() else {
            return;
        };
        let inner = &mut *guard;
        if let Source::File {
            stamp: held, list, ..
        } = &mut inner.source
            && *held != stamp
        {
            let text = match stamp {
                Some(_) => std::fs::read_to_string(&path).unwrap_or_default(),
                None => String::new(),
            };
            let entries: Vec<&str> = text
                .lines()
                .map(|l| l.split('#').next().unwrap_or(""))
                .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
                .filter(|e| !e.is_empty())
                .collect();
            *list = Cutover::parse(&entries.join(","));
            *held = stamp;
            inner.verified.clear();
            eprintln!("[projects] flagged books from {}: {list:?}", path.display());
        }
    }
}

// ── Creation ────────────────────────────────────────────────────────────────

/// What [`ensure_blocking`] found or did.
#[derive(Debug)]
pub enum Ensured {
    /// A readable, current project already exists; nothing was written.
    Existing,
    /// Created now, with the repairs `normalize_book` made.
    Created(Vec<MigrationFix>),
    /// The book cannot become a project without losing a document.
    Refused(MigrationRefusal),
    /// The book has no canonical `book:` document to create one from (yet).
    NoBook,
    /// A project exists but `book:` is no longer where it was seeded (or there is no
    /// seed record to tell): serving it would drop whatever moved `book:`.
    Stale(String),
    /// A project exists but cannot be read. Never re-seeded.
    Unreadable(String),
}

/// The seed record's key: `book:`'s heads when the project was created.
pub fn seed_key(book_id: &str) -> String {
    format!("_projects/{book_id}/seed")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Seed {
    book_heads: Vec<String>,
    seeded_at: String,
}

/// `book:`'s heads, sorted, or `None` when it has no readable manifest.
fn book_heads(crdt_dir: &Path, book_id: &str) -> Result<Option<Vec<String>>, String> {
    let book_doc = format!("book:{book_id}");
    let heads = crate::sync::doc_heads(crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))?;
    Ok(heads.map(|mut h| {
        h.sort();
        h
    }))
}

/// `Ok(None)` when `book:` is still at the heads the project was seeded from, else why
/// not. Read-only.
fn staleness(crdt_dir: &Path, book_id: &str) -> Result<Option<String>, String> {
    let key = seed_key(book_id);
    let Some(bytes) = crate::sync::store_get(crdt_dir, &key).map_err(|e| format!("{key}: {e}"))? else {
        return Ok(Some("the project has no seed record, so whether book: moved since is unknown".into()));
    };
    let Ok(seed) = serde_json::from_slice::<Seed>(&bytes) else {
        return Ok(Some("the project's seed record is unreadable".into()));
    };
    let mut seeded = seed.book_heads;
    seeded.sort();
    match book_heads(crdt_dir, book_id)? {
        Some(now) if now == seeded => Ok(None),
        Some(_) => Ok(Some(
            "book: changed since the project was created (rollback edits?)".into(),
        )),
        None => Ok(Some("book: has no readable manifest to compare with the seed".into())),
    }
}

/// Create `book_id`'s project from its `book:` document unless the store already holds
/// one. Blocking; **the caller holds the `project:{id}` lock**. The `book:` lock is taken
/// (after it, per the lock order) only to read the book when a project is created.
pub fn ensure_blocking(
    crdt_dir: &Path,
    locks: &DocLocks,
    book_id: &str,
) -> Result<Ensured, String> {
    let doc = doc_id(book_id);
    let book_doc = format!("book:{book_id}");
    if crate::sync::doc_exists(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))? {
        match load_blocking(crdt_dir, book_id) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Ensured::Unreadable(format!("{doc}: has keys but no snapshot"))),
            Err(e) => return Ok(Ensured::Unreadable(e)),
        }
        let book_lock = locks.for_doc(&book_doc);
        let _book = book_lock.blocking_lock();
        return Ok(match staleness(crdt_dir, book_id)? {
            None => Ensured::Existing,
            Some(why) => Ensured::Stale(why),
        });
    }
    let book_lock = locks.for_doc(&book_doc);
    let _book = book_lock.blocking_lock();
    let Some(bytes) =
        crate::sync::canonical_snapshot(crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))?
    else {
        return Ok(Ensured::NoBook);
    };
    let book = plotweb_crdt::materialize_book_structure(&bytes)
        .map_err(|e| format!("{book_doc}: unreadable: {e}"))?;
    let mut migration = match project_from_book(book_id, &book) {
        Ok(m) => m,
        Err(refusal) => return Ok(Ensured::Refused(refusal)),
    };
    let saved = migration.project.save();
    // The seed record first: a project never exists without one (a crash in between
    // leaves a record and no project, and the next attempt rewrites the record).
    let seed = Seed {
        book_heads: book_heads(crdt_dir, book_id)?.unwrap_or_default(),
        seeded_at: crate::sync::now_stamp(),
    };
    let seed = serde_json::to_vec(&seed).map_err(|e| format!("seed record: {e}"))?;
    crate::sync::store_put(crdt_dir, &seed_key(book_id), &seed)
        .map_err(|e| format!("{}: {e}", seed_key(book_id)))?;
    if crate::sync::create_project_doc(crdt_dir, &doc, &saved).map_err(|e| format!("{doc}: {e}"))? {
        Ok(Ensured::Created(migration.fixes))
    } else {
        Ok(Ensured::Existing)
    }
}

/// Log what [`ensure_blocking`] did, and remember a refusal. Returns whether the book
/// is project-backed now.
fn note_ensured(state: &AppState, book_id: &str, ensured: &Ensured) -> bool {
    if matches!(ensured, Ensured::Existing | Ensured::Created(_)) {
        state.projects.mark_verified(book_id);
    }
    match ensured {
        Ensured::Existing => true,
        Ensured::Created(fixes) => {
            if fixes.is_empty() {
                println!("[projects] book {book_id}: created, no repairs");
            } else {
                let what: Vec<String> = fixes.iter().map(ToString::to_string).collect();
                println!(
                    "[projects] book {book_id}: created, {} repair(s): {}",
                    fixes.len(),
                    what.join("; ")
                );
            }
            true
        }
        Ensured::Refused(refusal) => {
            eprintln!(
                "[projects] book {book_id}: REFUSED, it stays on its book: document and is not \
                 gated: {refusal}"
            );
            state.projects.mark_refused(book_id, &refusal.to_string());
            false
        }
        Ensured::NoBook => false,
        Ensured::Stale(why) | Ensured::Unreadable(why) => {
            eprintln!(
                "[projects] book {book_id}: {why}; NOT switching to its project: it stays on \
                 its book: document and is not gated. This needs a decision (the project is \
                 neither served nor re-seeded)."
            );
            state.projects.mark_refused(book_id, why);
            false
        }
    }
}

/// Make sure a flagged book has its project, creating it if need be (under the
/// project's lock). `Ok(true)`: it has one now. `Ok(false)`: it stays on `book:` for
/// now (refused, or no `book:` document yet). `Err`: the store failed.
pub async fn ensure(state: &AppState, book_id: &str) -> Result<bool, String> {
    // The common case: checked already this process, no lock, no read. Nothing writes
    // `book:` while the book is project-backed, and a change of the flag list (the only
    // way to write it meanwhile) clears the mark.
    if state.projects.is_verified(book_id) {
        return Ok(true);
    }
    let doc = doc_id(book_id);
    let lock = state.doc_locks.for_doc(&doc);
    let _guard = lock.lock().await;
    let ensured = ensure_locked(state, book_id).await?;
    Ok(note_ensured(state, book_id, &ensured))
}

/// [`ensure_blocking`] on a worker, for a caller already holding the project's lock.
async fn ensure_locked(state: &AppState, book_id: &str) -> Result<Ensured, String> {
    let crdt_dir = state.crdt_dir.clone();
    let locks = state.doc_locks.clone();
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || ensure_blocking(&crdt_dir, &locks, &book))
        .await
        .map_err(|e| format!("worker: {e}"))?
}

/// [`ensure_locked`], logged: whether the book is project-backed. For a caller holding
/// the project's lock (checkpoint restore).
pub async fn ensure_held(state: &AppState, book_id: &str) -> Result<bool, String> {
    let ensured = ensure_locked(state, book_id).await?;
    Ok(note_ensured(state, book_id, &ensured))
}

// ── Reading ─────────────────────────────────────────────────────────────────

/// A stored project with the heads of the generation it was read from, or `None` when
/// there is none. Blocking; a caller wanting a stable read holds the project's lock.
pub fn load_blocking(crdt_dir: &Path, book_id: &str) -> Result<Option<(Project, Vec<String>)>, String> {
    let doc = doc_id(book_id);
    match crate::sync::snapshot_with_heads(crdt_dir, &doc) {
        Ok(Some((bytes, heads))) => Project::load(&bytes)
            .map(|p| Some((p, heads)))
            .map_err(|e| format!("{doc}: unreadable: {e}")),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("{doc}: {e}")),
    }
}

/// Which document carries `book_id`'s structure, as REST tells a client (`Book::model`,
/// phase P, P3): `Project` only for a project-backed book whose project was checked this
/// process, so a book that turns out refused or stale is never announced as a project.
/// Callers that just served the book's structure have ensured it by then.
pub fn model_of(state: &AppState, book_id: &str) -> plotweb_common::StructureModel {
    if state.is_project_book(book_id) && state.projects.is_verified(book_id) {
        plotweb_common::StructureModel::Project
    } else {
        plotweb_common::StructureModel::Book
    }
}

/// What reading a flagged book's structure found.
pub enum Read {
    /// The project, as today's code sees a book.
    Structure(BookStructure),
    /// Not project-backed after all (refused, or no `book:` document yet): read
    /// `book:` as before.
    NotProject,
    /// It has a project document that cannot be read (or the store failed). Never
    /// answered with the frozen `book:` copy, which would quietly serve an old book.
    Unavailable,
}

/// The legacy view of a flagged book's project, creating the project if need be.
pub async fn legacy_structure(state: &AppState, book_id: &str) -> Read {
    match ensure(state, book_id).await {
        Ok(true) => {}
        Ok(false) => return Read::NotProject,
        Err(e) => {
            eprintln!("[projects] book {book_id}: {e}");
            return Read::Unavailable;
        }
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    match tokio::task::spawn_blocking(move || load_blocking(&crdt_dir, &book)).await {
        Ok(Ok(Some((project, _)))) => Read::Structure(legacy_view(&project)),
        Ok(Ok(None)) => {
            eprintln!("[projects] book {book_id}: the project document vanished");
            Read::Unavailable
        }
        Ok(Err(e)) => {
            eprintln!("[projects] book {book_id}: {e}");
            Read::Unavailable
        }
        Err(e) => {
            eprintln!("[projects] book {book_id}: read worker failed: {e}");
            Read::Unavailable
        }
    }
}

/// One body document a project names, as sync sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyDoc {
    /// `"chapter"` for a node in a manuscript, `"note"` for one in the notes tree. A
    /// trashed node keeps what its role says (a role is given only in a manuscript).
    pub doc_type: &'static str,
    /// Not in the trash.
    pub live: bool,
}

/// Every body document `project` names, from its nodes' `body` fields — trashed nodes'
/// too (a restore brings them back, and a device may still hold edits to them).
pub fn bodies(project: &Project) -> BTreeMap<String, BodyDoc> {
    let tree = project.tree();
    let mut out = BTreeMap::new();
    for placed in tree.nodes() {
        let r = &placed.record;
        let Some(body) = r.body.clone() else {
            continue;
        };
        let id = r.id.as_str();
        let live = tree.is_live(id);
        let in_manuscript = match tree.root_of(id) {
            Some(root) if root.as_str() == plotweb_common::tree::TRASH_ROOT => r.role.is_some(),
            Some(root) if root.as_str() == plotweb_common::tree::NOTES_ROOT => false,
            Some(_) => true,
            None => r.role.is_some(),
        };
        out.insert(
            body,
            BodyDoc {
                doc_type: if in_manuscript { "chapter" } else { "note" },
                live,
            },
        );
    }
    out
}

/// The body documents of a flagged book's project; `None` when it has no readable
/// project (the caller answers 404, as for any document it cannot place).
pub async fn body_docs(state: &AppState, book_id: &str) -> Option<BTreeMap<String, BodyDoc>> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    match tokio::task::spawn_blocking(move || load_blocking(&crdt_dir, &book)).await {
        Ok(Ok(Some((project, _)))) => Some(bodies(&project)),
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            eprintln!("[projects] book {book_id}: {e}");
            None
        }
        Err(e) => {
            eprintln!("[projects] book {book_id}: read worker failed: {e}");
            None
        }
    }
}

/// The structure the lock-free tools (the F6 transition, the F5 backfill/shadow/
/// reconcile commands) must treat as a book's: its project's legacy view when the
/// store holds a project document for it, else its `book:` document. `None` when it
/// has neither. Blocking.
///
/// Deliberately keyed on the project document's existence, not on the flag: these
/// tools run without the server's state, and a book that has a project has a frozen
/// `book:` document they must neither write nor take for current.
pub fn stored_structure_blocking(
    crdt_dir: &Path,
    book_id: &str,
) -> Result<Option<BookStructure>, String> {
    if current_project(crdt_dir, book_id)? {
        return match load_blocking(crdt_dir, book_id)? {
            Some((project, _)) => Ok(Some(legacy_view(&project))),
            None => Err(format!("{}: has a manifest but no snapshot", doc_id(book_id))),
        };
    }
    let book_doc = format!("book:{book_id}");
    match crate::sync::canonical_snapshot(crdt_dir, &book_doc) {
        Ok(Some(bytes)) => plotweb_crdt::materialize_book_structure(&bytes)
            .map(Some)
            .map_err(|e| format!("{book_doc}: unreadable: {e}")),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("{book_doc}: {e}")),
    }
}

/// Whether the store holds a project document for `book_id` (the lock-free tools' test
/// for "its `book:` document is frozen"). A store error counts as yes: those tools then
/// skip the book, which writes nothing.
///
/// Only a **current** project counts: one whose seed record matches where `book:` is
/// now. A stale one (`book:` written during a rollback) is not served by anything, so
/// these tools treat its book as being on `book:` again.
pub fn has_project(crdt_dir: &Path, book_id: &str) -> bool {
    current_project(crdt_dir, book_id).unwrap_or(true)
}

fn current_project(crdt_dir: &Path, book_id: &str) -> Result<bool, String> {
    if !crate::sync::doc_exists(crdt_dir, &doc_id(book_id)).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    Ok(staleness(crdt_dir, book_id)?.is_none())
}

// ── Writing ─────────────────────────────────────────────────────────────────

/// How an edit of a project-backed book went.
#[derive(Debug)]
pub enum Outcome<E> {
    /// Written (`false`: it changed nothing).
    Applied(bool),
    /// The edit itself refused (it named something the book does not have).
    Refused(E),
    /// The adapter refused: the project holds something today's book shape cannot
    /// express, or a conflict from another device stops the edit landing exactly
    /// (`DidNotLand`, `Stale`, …). Nothing was written; the route answers 409.
    Conflict(String),
    /// The store failed. Nothing was written.
    Failed(String),
}

/// Apply `edit` (an edit of today's book shape) to the stored project as tree
/// operations. Blocking; **the caller holds the `project:{id}` lock** and has made sure
/// the project exists.
///
/// The same preparation the `book:` path makes ([`plotweb_crdt::prepare_book_edit`]:
/// the edit, relinking every note, and putting back what the edit did not mean to
/// remove), then [`apply_legacy_edit`] with `before` = the current legacy view, all
/// within the lock, so `before` cannot be stale.
pub fn edit_blocking<E>(
    crdt_dir: &Path,
    book_id: &str,
    edit: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, E>,
) -> Outcome<E> {
    let doc = doc_id(book_id);
    let mut project = match load_blocking(crdt_dir, book_id) {
        Ok(Some((project, _))) => project,
        Ok(None) => return Outcome::Failed(format!("{doc}: no project document")),
        Err(e) => return Outcome::Failed(e),
    };
    let before = legacy_view(&project);
    let after = match plotweb_crdt::prepare_book_edit(&before, edit) {
        Ok(after) => after,
        Err(e) => return Outcome::Refused(e),
    };
    match apply_legacy_edit(&mut project, &before, &after) {
        Ok(false) => Outcome::Applied(false),
        Ok(true) => match crate::sync::save_project_doc(crdt_dir, &doc, &project.save()) {
            Ok(()) => Outcome::Applied(true),
            Err(e) => Outcome::Failed(format!("{doc}: {e}")),
        },
        Err(LegacyRefusal::Write(e)) => Outcome::Failed(format!("{doc}: {e}")),
        Err(refusal) => Outcome::Conflict(refusal.to_string()),
    }
}

/// [`edit_blocking`] for a flagged book: takes the project's lock, creates the project
/// if it has none, and applies the edit. `Err(edit)` hands the edit back when the book
/// is not project-backed after all (refused, or no `book:` document yet), for the
/// caller to apply to `book:` as before.
pub async fn edit<E, F>(state: &AppState, book_id: &str, edit: F) -> Result<Outcome<E>, F>
where
    E: Send + 'static,
    F: FnOnce(&mut BookStructure) -> Result<Vec<String>, E> + Send + 'static,
{
    let doc = doc_id(book_id);
    let lock = state.doc_locks.for_doc(&doc);
    let _guard = lock.lock().await;
    match ensure_locked(state, book_id).await {
        Ok(ensured) => {
            if !note_ensured(state, book_id, &ensured) {
                return Err(edit);
            }
        }
        Err(e) => return Ok(Outcome::Failed(e)),
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    match tokio::task::spawn_blocking(move || edit_blocking(&crdt_dir, &book, edit)).await {
        Ok(outcome) => Ok(outcome),
        Err(e) => Ok(Outcome::Failed(format!("{doc}: edit worker panicked: {e}"))),
    }
}

/// What [`read_held`] found.
pub enum HeldRead {
    /// The project's legacy view, with the heads of the project generation read.
    Project(BookStructure, Vec<String>),
    /// Not project-backed after all (refused, or no `book:` document yet).
    NotProject,
}

/// The legacy view of a flagged book's project, creating it if need be, for a caller
/// that **already holds the `project:{id}` lock** (version history).
pub async fn read_held(state: &AppState, book_id: &str) -> Result<HeldRead, String> {
    if !ensure_held(state, book_id).await? {
        return Ok(HeldRead::NotProject);
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    match tokio::task::spawn_blocking(move || load_blocking(&crdt_dir, &book))
        .await
        .map_err(|e| format!("worker: {e}"))??
    {
        Some((project, heads)) => Ok(HeldRead::Project(legacy_view(&project), heads)),
        None => Err(format!("{}: no project document", doc_id(book_id))),
    }
}

/// [`edit_blocking`] on a worker, for a caller that **already holds the
/// `project:{id}` lock** and has made sure the project exists (version history).
pub async fn edit_held<E, F>(state: &AppState, book_id: &str, edit: F) -> Outcome<E>
where
    E: Send + 'static,
    F: FnOnce(&mut BookStructure) -> Result<Vec<String>, E> + Send + 'static,
{
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    match tokio::task::spawn_blocking(move || edit_blocking(&crdt_dir, &book, edit)).await {
        Ok(outcome) => outcome,
        Err(e) => Outcome::Failed(format!("{}: edit worker panicked: {e}", doc_id(book_id))),
    }
}

// ── Boot ────────────────────────────────────────────────────────────────────

/// Counts from [`boot`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BootSummary {
    pub flagged: usize,
    pub created: usize,
    pub existing: usize,
    pub repaired: usize,
    pub refused: usize,
    pub no_book: usize,
    pub errors: usize,
}

/// Every book id the metadata store knows, sorted.
async fn all_book_ids(state: &AppState) -> Vec<String> {
    let mut ids: Vec<String> = state
        .rhype
        .find("Book")
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| r.string("uuid"))
        .collect();
    ids.sort();
    ids
}

/// Create the project of every flagged, cut-over book that has none yet (see the module
/// docs). Idempotent: a second run creates nothing.
pub async fn boot(state: &AppState) -> BootSummary {
    let mut s = BootSummary::default();
    if state.projects.is_off() {
        return s;
    }
    for book_id in all_book_ids(state).await {
        if !state.projects.is_flagged(&book_id) || !state.cutover.is_cut_over(&book_id) {
            continue;
        }
        s.flagged += 1;
        let doc = doc_id(&book_id);
        let lock = state.doc_locks.for_doc(&doc);
        let _guard = lock.lock().await;
        match ensure_locked(state, &book_id).await {
            Ok(ensured) => {
                match &ensured {
                    Ensured::Existing => s.existing += 1,
                    Ensured::Created(fixes) => {
                        s.created += 1;
                        if !fixes.is_empty() {
                            s.repaired += 1;
                        }
                    }
                    Ensured::Refused(_) | Ensured::Stale(_) | Ensured::Unreadable(_) => {
                        s.refused += 1
                    }
                    Ensured::NoBook => {
                        s.no_book += 1;
                        println!("[projects] book {book_id}: no book: document yet; created on first use");
                    }
                }
                note_ensured(state, &book_id, &ensured);
            }
            Err(e) => {
                s.errors += 1;
                eprintln!("[projects] book {book_id}: could not create its project: {e}");
            }
        }
    }
    println!(
        "[projects] boot: {} flagged book(s): {} created ({} repaired), {} already had one, \
         {} refused, {} without a book: document yet, {} error(s)",
        s.flagged, s.created, s.repaired, s.existing, s.refused, s.no_book, s.errors
    );
    s
}

// ── Rollback awareness (P3) ─────────────────────────────────────────────────

/// Whether `book_id`'s stored project holds any change besides its seed: a write made
/// through the project (a device push, or a REST edit served by the adapter) that
/// `book:` never saw. `Ok(false)` when there is no project.
pub fn project_moved_past_seed(crdt_dir: &Path, book_id: &str) -> Result<bool, String> {
    let doc = doc_id(book_id);
    let Some(bytes) = crate::sync::canonical_snapshot(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))? else {
        return Ok(false);
    };
    let mut project =
        automerge::AutoCommit::load(&bytes).map_err(|e| format!("{doc}: unreadable: {e}"))?;
    let seed = plotweb_crdt::project::seed_actor(book_id);
    Ok(project.get_changes(&[]).iter().any(|c| c.actor_id() != &seed))
}

/// Every book that has a project with changes newer than `book:` but is **not**
/// flagged: the P4 rollback ("redeploy with the flag empty") would hide those changes.
/// Logged loudly at boot, flagged or not, so a rollback never hides them quietly. Read
/// only; returns the books warned about.
pub async fn rollback_warnings(state: &AppState) -> Vec<String> {
    let mut warned = Vec::new();
    for book_id in all_book_ids(state).await {
        if state.projects.is_flagged(&book_id) {
            continue;
        }
        let crdt_dir = state.crdt_dir.clone();
        let book = book_id.clone();
        let moved = tokio::task::spawn_blocking(move || project_moved_past_seed(&crdt_dir, &book)).await;
        match moved {
            Ok(Ok(false)) => {}
            Ok(Ok(true)) => {
                eprintln!(
                    "[projects] book {book_id}: has a project with changes newer than book: and is NOT \
                     flagged — rollback hides them; fold back before unflagging"
                );
                warned.push(book_id);
            }
            Ok(Err(e)) => {
                eprintln!(
                    "[projects] book {book_id}: is NOT flagged and its project cannot be read ({e}); \
                     it may hold changes book: lacks — check before unflagging"
                );
                warned.push(book_id);
            }
            Err(e) => eprintln!("[projects] book {book_id}: rollback check failed: {e}"),
        }
    }
    warned
}

// ── Audit (read-only) ───────────────────────────────────────────────────────

/// Counts from [`audit`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AuditSummary {
    pub books: usize,
    pub repaired: usize,
    pub refused: usize,
    /// `legacy_view(project)` differed from the normalized book (a bug if ever non-zero).
    pub mismatched: usize,
    /// No readable `book:` document to audit.
    pub skipped: usize,
}

/// `PLOTWEB_PROJECTS_AUDIT=on`: migrate **every** book in memory, write nothing, and log
/// per book what the migration would repair or refuse and whether the project reads
/// back as exactly the normalized book; then one summary line.
pub async fn audit(state: &AppState) -> AuditSummary {
    let mut s = AuditSummary::default();
    for book_id in all_book_ids(state).await {
        let crdt_dir = state.crdt_dir.clone();
        let book = book_id.clone();
        let line = tokio::task::spawn_blocking(move || audit_one(&crdt_dir, &book)).await;
        match line {
            Ok(AuditLine::Skipped(why)) => {
                s.skipped += 1;
                println!("[projects] audit: book {book_id}: skipped ({why})");
            }
            Ok(AuditLine::Refused(why)) => {
                s.books += 1;
                s.refused += 1;
                println!("[projects] audit: book {book_id}: REFUSED: {why}");
            }
            Ok(AuditLine::Migrated { fixes, matches }) => {
                s.books += 1;
                if !fixes.is_empty() {
                    s.repaired += 1;
                }
                if !matches {
                    s.mismatched += 1;
                }
                let repairs = if fixes.is_empty() {
                    "no repairs".to_string()
                } else {
                    format!("{} repair(s): {}", fixes.len(), fixes.join("; "))
                };
                println!(
                    "[projects] audit: book {book_id}: {repairs}; legacy view {} the normalized book",
                    if matches { "equals" } else { "DIFFERS FROM" }
                );
            }
            Err(e) => {
                s.skipped += 1;
                eprintln!("[projects] audit: book {book_id}: worker failed: {e}");
            }
        }
    }
    println!(
        "[projects] audit: {} books, {} repaired, {} refused{}{}",
        s.books,
        s.repaired,
        s.refused,
        if s.mismatched > 0 {
            format!(", {} MISMATCHED", s.mismatched)
        } else {
            String::new()
        },
        if s.skipped > 0 {
            format!(" ({} without a readable book: document skipped)", s.skipped)
        } else {
            String::new()
        }
    );
    s
}

enum AuditLine {
    Skipped(String),
    Refused(String),
    Migrated { fixes: Vec<String>, matches: bool },
}

fn audit_one(crdt_dir: &Path, book_id: &str) -> AuditLine {
    let book_doc = format!("book:{book_id}");
    let bytes = match crate::sync::canonical_snapshot(crdt_dir, &book_doc) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return AuditLine::Skipped("no canonical book: document".into()),
        Err(e) => return AuditLine::Skipped(format!("store read failed: {e}")),
    };
    let book = match plotweb_crdt::materialize_book_structure(&bytes) {
        Ok(b) => b,
        Err(e) => return AuditLine::Skipped(format!("book: unreadable: {e}")),
    };
    match project_from_book(book_id, &book) {
        Err(refusal) => AuditLine::Refused(refusal.to_string()),
        Ok(m) => AuditLine::Migrated {
            matches: legacy_view(&m.project) == m.book,
            fixes: m.fixes.iter().map(ToString::to_string).collect(),
        },
    }
}

/// Whether `PLOTWEB_PROJECTS_AUDIT` asks for the audit.
pub fn audit_requested() -> bool {
    std::env::var(AUDIT_ENV)
        .map(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_parses_like_cutover_and_is_empty_by_default() {
        assert!(Projects::off().is_off());
        assert!(!Projects::off().is_flagged("b"));
        let p = Projects::parse(" b1 , b2 ");
        assert!(p.is_flagged("b1") && p.is_flagged("b2") && !p.is_flagged("b3"));
        assert!(Projects::parse("*").is_flagged("anything"));
    }

    #[test]
    fn a_flag_file_is_re_read_and_missing_means_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("projects");
        let p = Projects::parse(&format!("@{}", path.display()));
        assert!(!p.is_off(), "a file source is not 'off', even while it is missing");
        assert!(!p.is_flagged("b1"));
        std::fs::write(&path, "b1\n# comment\nb2, b3").unwrap();
        assert!(p.is_flagged("b1") && p.is_flagged("b3"));
        std::fs::remove_file(&path).unwrap();
        assert!(!p.is_flagged("b1"));
    }

    #[test]
    fn refusals_are_remembered_and_set_clears_them() {
        let p = Projects::parse("*");
        p.mark_refused("b1", "two documents, one id");
        assert!(p.is_refused("b1") && !p.is_refused("b2"));
        p.set("b2");
        assert!(!p.is_refused("b1"));
        assert!(!p.is_flagged("b1") && p.is_flagged("b2"));
    }
}
