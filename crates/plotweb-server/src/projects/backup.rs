//! The pre-projects backup (phase P, slice P4).
//!
//! No project is created for a book unless a backup taken **before** it covers that book.
//! Each backup is listed in the marker `{backups}/pre-projects.json` with the books it
//! covers (`covers`: book ids, or `"*"` for every book). It mirrors F6's freeze
//! (`crate::f6`) and shares its code (`crate::backup`).
//!
//! - **At boot** ([`prepare`], from [`crate::boot_state`], before SQLite and rhypedb are
//!   opened, so the copy is consistent): if a flagged book that has a `book:` document but
//!   no project is covered by no backup, a **full** backup is taken into
//!   `{backups}/pre-projects-<UTC>/`: the whole canonical store (`crdt/`: every `book:`,
//!   chapter and note document, `_history/`, `_owners/`, `_projects/`), the rhypedb
//!   directory (`rhypedb/`) and the SQLite database with its WAL side files (`sqlite/`),
//!   each checked file-for-file, plus a `MANIFEST.json`. It covers what the flag names
//!   (`*`, or the listed ids). Git is not copied: since F6 it is a frozen archive already
//!   bundled in `pre-f6-*`, and nothing in phase P writes it. **Nothing flagged** (an empty
//!   list, a missing or empty `@file`) **takes nothing.**
//! - **At runtime** (a book flagged later through the `@file`, or created while
//!   flagged, that no backup covers): a **canonical-store** backup (`crdt/` only, which is
//!   all a project creation writes into) covering what is flagged then, taken by the
//!   first request that touches the book **before** it takes the book's project lock
//!   (`projects::cover_unlocked`; one at a time per process), so the copy never holds
//!   up the book's other requests behind the lock. **It is best-effort, not a
//!   consistent snapshot**: the store is open and being written, and the copy is checked
//!   only by file count and total bytes (retried three times if a write lands mid-copy).
//!   Only the boot backup, taken before the stores open, is consistent. Runtime `@file`
//!   flips are for testing; production flips by setting the variable and restarting.
//! - **Durable before it counts**: built as `pre-projects-<UTC>.partial`, fsynced,
//!   renamed, then the marker rewritten atomically (`crate::backup::Staging::finish`);
//!   if the marker cannot be written the copy is removed.
//!
//! So a canary flip of one book backs up for that book; a later `*` flip takes a fresh
//! backup (the canary's is weeks old by then) before creating any other project.
//!
//! # Failure keeps uncovered books on `book:`
//!
//! A backup that is refused (no room) or fails is logged loudly; no project is created for
//! a book no backup covers, by anything, while [`Coverage::failed`] says so: those books
//! stay on their `book:` documents, ungated. **It is tried again** (P7d review: without a
//! project a book opens read-only, so waiting for a restart is not good enough): at the
//! next request that touches such a book, as a runtime backup, but at most once every
//! [`RETRY_EVERY`] per process ([`Pace`]), and by the next boot, as a full one. Free space
//! is checked before anything is copied, a failed copy is removed, and a repeated failure
//! logs one line an attempt.
//!
//! What such a runtime backup holds is less than the boot's: the canonical store alone
//! (or one book's documents, [`Kind::one_book`]), copied while it is being written; not
//! SQLite, not rhypedb.
//!
//! # A marker that cannot be read, or is lost
//!
//! A book that already has a project needs no backup to be served, whatever the marker
//! says: an unreadable or lost marker never un-serves a project and never takes a backup
//! for those books. It only means no backup can be shown to cover a book *without* a
//! project, so the next creation takes a fresh one. An unreadable marker is kept, renamed
//! `pre-projects.json.unreadable-<UTC>`, when a new backup is recorded.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backup::{human, Staging};

/// The marker's file name, in the backup root.
pub const MARKER_FILE: &str = "pre-projects.json";
/// Backup directories are `{PREFIX}<UTC stamp>`.
pub const PREFIX: &str = "pre-projects-";
/// In [`Marker::covers`]: every book.
pub const ALL: &str = "*";

/// Which of the phase P backups a call is about: the pre-projects one (P4, this
/// module's [`PROJECTS`]) or the pre-binder one (P7a, [`crate::binder::backup`]). The
/// mechanism is the same (`docs/phase-p7-binder.md` §3.3: "reusing `src/backup.rs` and
/// P4's coverage logic as is"); the names, log lines and which books need one differ.
pub struct Kind {
    /// The marker's file name, in the backup root.
    pub marker_file: &'static str,
    /// Backup directories are `{prefix}<UTC stamp>`.
    pub prefix: &'static str,
    /// The log tag, `[projects]`.
    pub tag: &'static str,
    /// How the log names it, `pre-projects`.
    pub name: &'static str,
    /// The boot line when nothing is taken: `every {covered} …`.
    pub covered: &'static str,
    /// The boot line when one is taken: `{n} {needing} …`.
    pub needing: &'static str,
    /// What an unreadable marker means, after the marker line.
    pub unreadable_means: &'static str,
    /// The lines logged (each with the tag) when a backup fails.
    pub failed: &'static [&'static str],
    /// Whether book `id` (one with a `book:` or project document) still needs a backup
    /// before the step this one guards.
    pub needs: fn(crdt_dir: &Path, id: &str) -> Result<bool, String>,
    /// Whether a backup taken for every book ([`ALL`]) covers only the books it holds
    /// ([`Marker::books`]), so a book created later gets its own before its step (the
    /// pre-binder backup). `false` keeps P4's meaning: `*` covers every book, ever.
    pub bound_all: bool,
    /// Whether a runtime backup copies only the documents of the one book it is for
    /// ([`copy_book`]) instead of the whole canonical store. Goes with `bound_all`: every
    /// book created since the last boot needs one, and a copy of the store for each
    /// would grow with the square of their number.
    pub one_book: bool,
}

/// The pre-projects backup (P4): before a book's project is created.
pub const PROJECTS: Kind = Kind {
    marker_file: MARKER_FILE,
    prefix: PREFIX,
    tag: "[projects]",
    name: "pre-projects",
    covered: "flagged book without a project is",
    needing: "flagged book(s) without a project and",
    unreadable_means: "Books that already have a project stay served and need no backup; a book \
                       without one gets a fresh backup before its project is created.",
    failed: &[
        "NO PROJECT WILL BE CREATED for a book no backup covers: the pre-projects backup did not complete: {why}",
        "Those books stay on their book: documents and are not gated.",
        "Fix the cause (usually disk space). Tried again at such a book's next request, at most once a minute, and at the next boot.",
    ],
    needs: needs_project,
    bound_all: false,
    one_book: false,
};

/// A flagged book needs a pre-projects backup while it has a `book:` document and no
/// project.
fn needs_project(crdt_dir: &Path, id: &str) -> Result<bool, String> {
    Ok(crate::sync::doc_exists(crdt_dir, &format!("book:{id}")).map_err(|e| e.to_string())?
        && !crate::sync::doc_exists(crdt_dir, &super::doc_id(id)).map_err(|e| e.to_string())?)
}

/// One completed backup, as the marker lists it.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Marker {
    pub completed_at: String,
    /// The backup directory.
    pub dir: String,
    /// The books it was taken for: ids, or [`ALL`].
    #[serde(default)]
    pub covers: Vec<String>,
    /// `full` (boot: canonical store, rhypedb, SQLite), `canonical` (runtime: the
    /// canonical store only) or `book` (runtime: one book's documents, [`Kind::one_book`]).
    #[serde(default)]
    pub scope: String,
    pub crdt_files: usize,
    pub crdt_bytes: u64,
    pub rhypedb_files: usize,
    pub rhypedb_bytes: u64,
    pub sqlite_bytes: u64,
    pub total_bytes: u64,
    /// How many `book:` documents the copied canonical store holds.
    pub book_documents: usize,
    pub millis: u64,
    /// For a kind with [`Kind::bound_all`]: the books (a `book:` or project document)
    /// the copy holds, which is all an [`ALL`] backup covers. Absent in P4's markers (and
    /// in any written before P7a), where `*` covers every book.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub books: Option<Vec<String>>,
}

impl Marker {
    pub fn covers(&self, book_id: &str) -> bool {
        self.covers.iter().any(|c| {
            c == book_id
                || (c == ALL && self.books.as_ref().is_none_or(|held| held.iter().any(|b| b == book_id)))
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct MarkerFile {
    backups: Vec<Marker>,
}

/// Which backups exist, and whether more may be taken, for this process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Every backup the marker lists.
    pub backups: Vec<Marker>,
    /// The marker exists but cannot be read (why).
    pub unreadable: Option<String>,
    /// The last backup taken in this process failed (why): no project is created for a book
    /// no backup covers until one succeeds.
    pub failed: Option<String>,
}

/// How long after a failed backup the next may be tried.
pub const RETRY_EVERY: Duration = Duration::from_secs(60);

/// When a runtime backup may be tried: at once, until one fails (at boot or at runtime),
/// then every [`RETRY_EVERY`] until one succeeds.
#[derive(Debug)]
pub(crate) struct Pace {
    every: Duration,
    failed_at: Option<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace { every: RETRY_EVERY, failed_at: None }
    }
}

impl Pace {
    pub fn due(&self) -> bool {
        self.failed_at.is_none_or(|at| at.elapsed() >= self.every)
    }

    /// The outcome of the last attempt.
    pub fn record(&mut self, failed: bool) {
        self.failed_at = failed.then(Instant::now);
    }

    pub fn set_every(&mut self, every: Duration) {
        self.every = every;
    }
}

impl Coverage {
    /// Whether a backup taken before now covers `book_id`.
    pub fn covers(&self, book_id: &str) -> bool {
        self.backups.iter().any(|m| m.covers(book_id))
    }

    /// Whether `book_id` may get a project: covered, or a backup of it has yet to fail.
    pub fn may_create(&self, book_id: &str) -> bool {
        self.failed.is_none() || self.covers(book_id)
    }
}

/// What the flag names, for a backup's `covers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    All,
    Books(Vec<String>),
}

impl Wanted {
    fn covers(&self) -> Vec<String> {
        match self {
            Wanted::All => vec![ALL.to_string()],
            Wanted::Books(ids) => ids.clone(),
        }
    }

    fn names(&self, book_id: &str) -> bool {
        match self {
            Wanted::All => true,
            Wanted::Books(ids) => ids.iter().any(|i| i == book_id),
        }
    }
}

pub fn marker_path(backup_root: &Path) -> PathBuf {
    backup_root.join(MARKER_FILE)
}

/// The marker as recorded (missing: no backups).
pub fn read(backup_root: &Path) -> Coverage {
    read_kind(&PROJECTS, backup_root)
}

/// [`read`] for either kind.
pub fn read_kind(kind: &Kind, backup_root: &Path) -> Coverage {
    let path = backup_root.join(kind.marker_file);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Coverage::default(),
        Err(e) => return unreadable(kind, &path, &e.to_string()),
    };
    match serde_json::from_slice::<MarkerFile>(&bytes) {
        Ok(file) => {
            for m in &file.backups {
                if m.dir.is_empty() || !Path::new(&m.dir).is_dir() {
                    eprintln!(
                        "{} ****** THE {} BACKUP DIRECTORY {:?} DOES NOT EXIST (listed \
                         in {}): restore it from elsewhere if it is needed. ******",
                        kind.tag,
                        kind.name.to_uppercase(),
                        m.dir,
                        path.display()
                    );
                }
            }
            Coverage { backups: file.backups, ..Coverage::default() }
        }
        Err(e) => unreadable(kind, &path, &e.to_string()),
    }
}

fn unreadable(kind: &Kind, path: &Path, e: &str) -> Coverage {
    let why = format!("the marker {} is unreadable ({e})", path.display());
    eprintln!(
        "{} {} BACKUP MARKER: {why}. {}",
        kind.tag,
        kind.name.to_uppercase(),
        kind.unreadable_means
    );
    Coverage { unreadable: Some(why), ..Coverage::default() }
}

/// At boot, before the stores open: take a full backup if a flagged book without a
/// project is covered by no backup (see the module docs). Blocking.
pub fn prepare(
    db_url: &str,
    rhype_dir: &Path,
    crdt_dir: &Path,
    backup_root: &Path,
    reserve: u64,
    wanted: &Wanted,
) -> Coverage {
    prepare_kind(&PROJECTS, db_url, rhype_dir, crdt_dir, backup_root, reserve, wanted)
}

/// [`prepare`] for either kind.
pub fn prepare_kind(
    kind: &Kind,
    db_url: &str,
    rhype_dir: &Path,
    crdt_dir: &Path,
    backup_root: &Path,
    reserve: u64,
    wanted: &Wanted,
) -> Coverage {
    let mut coverage = read_kind(kind, backup_root);
    let needing = match books_needing(kind, crdt_dir, wanted, &coverage) {
        Ok(n) => n,
        Err(why) => {
            log_failed_kind(kind, &why);
            coverage.failed = Some(why);
            return coverage;
        }
    };
    if needing.is_empty() {
        if wanted != &Wanted::Books(Vec::new()) {
            println!(
                "{} {} backup: every {} covered by an \
                 earlier backup ({} listed); none taken",
                kind.tag,
                kind.name,
                kind.covered,
                coverage.backups.len()
            );
        }
        return coverage;
    }
    println!(
        "{} {} backup: {} {} not covered by any \
         backup: taking a full backup",
        kind.tag,
        kind.name,
        needing.len(),
        kind.needing
    );
    let sqlite = crate::backup::sqlite_files(db_url);
    match take(kind, backup_root, crdt_dir, Some((rhype_dir, &sqlite)), wanted, reserve) {
        Ok(m) => coverage.backups.push(m),
        Err(why) => {
            log_failed_kind(kind, &why);
            coverage.failed = Some(why);
        }
    }
    coverage
}

/// At runtime: a canonical-store backup covering `wanted`, recorded in the marker.
/// Blocking. The caller serializes these (one at a time per process).
pub fn take_runtime(backup_root: &Path, crdt_dir: &Path, wanted: &Wanted, reserve: u64) -> Result<Marker, String> {
    take(&PROJECTS, backup_root, crdt_dir, None, wanted, reserve)
}

/// [`take_runtime`] for either kind.
pub fn take_runtime_kind(
    kind: &Kind,
    backup_root: &Path,
    crdt_dir: &Path,
    wanted: &Wanted,
    reserve: u64,
) -> Result<Marker, String> {
    take(kind, backup_root, crdt_dir, None, wanted, reserve)
}

/// Named books that have a `book:` or project document, still need a backup
/// ([`Kind::needs`]), and have no backup covering them.
fn books_needing(kind: &Kind, crdt_dir: &Path, wanted: &Wanted, coverage: &Coverage) -> Result<Vec<String>, String> {
    if wanted == &Wanted::Books(Vec::new()) || !crdt_dir.exists() {
        return Ok(Vec::new());
    }
    let mut ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for prefix in ["book:", "project:"] {
        let keys = crate::sync::store_list(crdt_dir, prefix).map_err(|e| e.to_string())?;
        ids.extend(
            keys.iter()
                .filter_map(|k| k.split('/').next())
                .filter_map(|d| d.strip_prefix(prefix))
                .map(str::to_string),
        );
    }
    let mut out = Vec::new();
    for id in ids {
        if !wanted.names(&id) || coverage.covers(&id) {
            continue;
        }
        if !(kind.needs)(crdt_dir, &id)? {
            continue;
        }
        out.push(id);
    }
    Ok(out)
}

fn take(
    kind: &Kind,
    backup_root: &Path,
    crdt_dir: &Path,
    full: Option<(&Path, &[PathBuf])>,
    wanted: &Wanted,
    reserve: u64,
) -> Result<Marker, String> {
    let started = Instant::now();
    std::fs::create_dir_all(backup_root)
        .map_err(|e| format!("cannot create the backup directory {}: {e}", backup_root.display()))?;
    // The book a runtime backup of one book is for.
    let one = match (kind.one_book, full, wanted) {
        (true, None, Wanted::Books(ids)) if ids.len() == 1 => Some(ids[0].as_str()),
        _ => None,
    };
    let estimate = match (full, one) {
        (Some((rhype, sqlite)), _) => crate::backup::stores_size(crdt_dir, rhype, sqlite),
        // Small beside the space kept free.
        (None, Some(_)) => 0,
        (None, None) => crate::backup::tree_size(crdt_dir).1,
    };
    crate::backup::check_space(backup_root, estimate, reserve)?;
    let staging = Staging::begin(backup_root, kind.prefix, kind.tag)?;
    let filled = (|| -> Result<Marker, String> {
        let (copies, scope) = match (full, one) {
            (Some((rhype, sqlite)), _) => {
                (crate::backup::copy_stores(crdt_dir, rhype, sqlite, &staging.partial)?, "full")
            }
            (None, Some(book)) => (copy_book(crdt_dir, &staging.partial, book)?, "book"),
            (None, None) => (copy_canonical(crdt_dir, &staging.partial)?, "canonical"),
        };
        let book_documents = crate::sync::store_list(&staging.partial.join("crdt"), "book:")
            .map(|keys| {
                keys.iter()
                    .filter_map(|k| k.split('/').next())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
            })
            .unwrap_or(0);
        let books = if kind.bound_all {
            let copied = staging.partial.join("crdt");
            let mut ids = std::collections::BTreeSet::new();
            for prefix in ["book:", "project:"] {
                let keys = crate::sync::store_list(&copied, prefix).map_err(|e| format!("list the copy: {e}"))?;
                ids.extend(
                    keys.iter()
                        .filter_map(|k| k.split('/').next())
                        .filter_map(|d| d.strip_prefix(prefix))
                        .map(str::to_string),
                );
            }
            Some(ids.into_iter().collect())
        } else {
            None
        };
        let marker = Marker {
            books,
            completed_at: crate::sync::now_stamp(),
            dir: staging.final_dir.display().to_string(),
            covers: wanted.covers(),
            scope: scope.to_string(),
            crdt_files: copies.crdt_files,
            crdt_bytes: copies.crdt_bytes,
            rhypedb_files: copies.rhypedb_files,
            rhypedb_bytes: copies.rhypedb_bytes,
            sqlite_bytes: copies.sqlite_bytes,
            total_bytes: copies.total_bytes(),
            book_documents,
            millis: started.elapsed().as_millis() as u64,
        };
        let manifest = serde_json::to_vec_pretty(&marker).map_err(|e| format!("encode manifest: {e}"))?;
        let list = marker_list_with(kind, backup_root, &marker)?;
        staging.finish(&manifest, Some((kind.marker_file, &list)))?;
        Ok(marker)
    })();
    match filled {
        Ok(m) => {
            println!(
                "{} {} backup {} ok ({}, covers {}): crdt {} file(s) {} ({} book \
                 document(s)), rhypedb {} file(s) {}, sqlite {}; {} total in {:.1}s",
                kind.tag,
                kind.name,
                m.dir,
                m.scope,
                m.covers.join(", "),
                m.crdt_files,
                human(m.crdt_bytes),
                m.book_documents,
                m.rhypedb_files,
                human(m.rhypedb_bytes),
                human(m.sqlite_bytes),
                human(m.total_bytes),
                m.millis as f64 / 1000.0,
            );
            Ok(m)
        }
        Err(e) => {
            staging.abandon();
            Err(format!("backup failed (the incomplete copy was removed): {e}"))
        }
    }
}

/// The canonical store alone, into `dest/crdt`, checked against its source. The store is
/// open at runtime: a copy that does not match (a write landed meanwhile) is retried.
fn copy_canonical(crdt_dir: &Path, dest: &Path) -> Result<crate::backup::StoreCopies, String> {
    let target = dest.join("crdt");
    let mut last = String::new();
    for _ in 0..3 {
        let _ = std::fs::remove_dir_all(&target);
        let (files, bytes) = crate::backup::copy_tree(crdt_dir, &target)?;
        match crate::backup::check_copy(crdt_dir, &target, files, bytes) {
            Ok(()) => {
                return Ok(crate::backup::StoreCopies { crdt_files: files, crdt_bytes: bytes, ..Default::default() });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// One book's documents alone, into `dest/crdt` in the store's own layout: its `book:` and
/// project documents, every body either names that is not another book's, their owner
/// records, its project and binder records, and its checkpoint history. The store is open
/// and being written, so every copied document is read back from the copy, and the lot is
/// copied again (three times at most) if one does not read.
fn copy_book(crdt_dir: &Path, dest: &Path, book_id: &str) -> Result<crate::backup::StoreCopies, String> {
    let target = dest.join("crdt");
    let mut last = String::new();
    for _ in 0..3 {
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(|e| format!("clear the copy: {e}"))?;
        }
        std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        match copy_book_once(crdt_dir, &target, book_id) {
            Ok(()) => {
                let (files, bytes) = crate::backup::tree_size(&target);
                return Ok(crate::backup::StoreCopies { crdt_files: files, crdt_bytes: bytes, ..Default::default() });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn copy_book_once(crdt_dir: &Path, target: &Path, book_id: &str) -> Result<(), String> {
    let (book_doc, project_doc) = (format!("book:{book_id}"), super::doc_id(book_id));
    let mut docs = std::collections::BTreeSet::from([book_doc.clone(), project_doc]);
    if let Some(bytes) = crate::sync::canonical_snapshot(crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))? {
        let structure =
            plotweb_crdt::materialize_book_structure(&bytes).map_err(|e| format!("{book_doc}: unreadable: {e}"))?;
        docs.extend(crate::owners::structure_bodies(&structure));
    }
    if let Some((project, _)) = super::load_blocking(crdt_dir, book_id)? {
        docs.extend(super::bodies(&project).into_keys());
    }
    docs.retain(|doc| crate::owners::ownership(crdt_dir, doc, book_id) != crate::owners::Ownership::Foreign);
    let mut keys = vec![super::seed_key(book_id), crate::binder::record_key(book_id)];
    for doc in &docs {
        keys.push(crate::owners::key(doc));
        keys.extend(crate::sync::store_list(crdt_dir, &format!("{doc}/")).map_err(|e| format!("{doc}: {e}"))?);
    }
    for key in keys {
        // A key that is not there is a record the book never had, or a generation swept
        // since the listing (the check below finds out whether it was needed).
        if let Some(bytes) = crate::sync::store_get(crdt_dir, &key).map_err(|e| format!("{key}: {e}"))? {
            crate::sync::store_put(target, &key, &bytes).map_err(|e| format!("copy {key}: {e}"))?;
        }
    }
    for doc in &docs {
        let held = crate::sync::doc_exists(crdt_dir, doc).map_err(|e| format!("{doc}: {e}"))?;
        let copied = crate::sync::canonical_snapshot(target, doc).map_err(|e| format!("the copy of {doc}: {e}"))?;
        if held && copied.is_none() {
            return Err(format!("the copy of {doc} is missing"));
        }
    }
    crate::backup::copy_tree(&crdt_dir.join("_history").join(book_id), &target.join("_history").join(book_id))?;
    Ok(())
}

/// The marker file's new bytes: what it lists now, plus `marker`. An unreadable marker is
/// kept beside it (renamed), never overwritten.
fn marker_list_with(kind: &Kind, backup_root: &Path, marker: &Marker) -> Result<Vec<u8>, String> {
    let path = backup_root.join(kind.marker_file);
    let mut file = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<MarkerFile>(&bytes) {
            Ok(file) => file,
            Err(_) => {
                let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
                let kept = backup_root.join(format!("{}.unreadable-{stamp}", kind.marker_file));
                std::fs::rename(&path, &kept).map_err(|e| format!("keep the unreadable marker: {e}"))?;
                eprintln!("{} the unreadable marker was kept as {}", kind.tag, kept.display());
                MarkerFile::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => MarkerFile::default(),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    file.backups.push(marker.clone());
    serde_json::to_vec_pretty(&file).map_err(|e| format!("encode marker: {e}"))
}

/// A runtime backup failed: in full the first time, then a line an attempt.
pub(crate) fn log_runtime_failure(kind: &Kind, again: bool, why: &str) {
    if again {
        eprintln!("{} the {} backup failed again: {why}", kind.tag, kind.name);
    } else {
        log_failed_kind(kind, why);
    }
}

pub(crate) fn log_failed_kind(kind: &Kind, why: &str) {
    eprintln!("{} ************************************************************", kind.tag);
    for line in kind.failed {
        eprintln!("{} {}", kind.tag, line.replace("{why}", why));
    }
    eprintln!("{} ************************************************************", kind.tag);
}
