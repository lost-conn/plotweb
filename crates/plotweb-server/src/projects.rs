//! Project documents for flagged books (phase P, slices P2 and P4).
//!
//! For a book named in `PLOTWEB_PROJECTS_BOOKS` (and cut over, which every book is once
//! git is frozen), the live structure is its `project:{id}` document
//! ([`plotweb_crdt::project`]) instead of its `book:{id}` document. Every existing
//! caller keeps working unchanged through the two seams in [`crate::routes`]:
//! [`crate::routes::cutover_structure`] serves [`legacy_view`] of the project, and
//! [`crate::routes::edit_cutover_structure`] turns an edit of today's book shape into
//! tree operations with [`apply_legacy_edit`].
//!
//! # Created once, by the server, never re-seeded
//!
//! A project is created from the book's current canonical `book:` document with
//! [`project_from_book`] (which repairs what it can and reports every repair), under the
//! `project:{id}` lock, and only when the store holds no trace of a project document for
//! the book (`sync::doc_exists`): a second seed from a book that has changed since would
//! collide on the deterministic seed actor (`DuplicateSeqNumber`) and fork the project's
//! history. Clients never seed one. **Nothing creates a project before the pre-projects
//! backup has completed** ([`backup`]); without it every flagged book stays on `book:`,
//! ungated.
//!
//! A book whose project would lose a document ([`MigrationRefusal`]) is refused: it is
//! remembered for the life of the process, stays on its `book:` document, and is not
//! gated (old clients keep working on it). Every boot tries again.
//!
//! # Two documents, one live, kept in step (P4)
//!
//! A book with a project has two structure documents, and exactly one of them is live
//! at a time: the project while the book is flagged, `book:` while it is not. Whenever
//! the live one changes, the other is brought **in step** with it before it is served
//! again, and the moment is recorded in the in-step record `_projects/{id}/seed` (beside
//! the store's documents, never a doc id; named for P2's seed record, which is its first
//! value): `book:`'s heads and the project's heads at which `book:` reads exactly as the
//! project's legacy view.
//!
//! - **Rollback = fold-back.** When a book that has a project stops being project-backed
//!   (the flag emptied at boot, or the `@file` re-read at runtime), and the project moved
//!   since the in-step point, `legacy_view(project)` is written into `book:` (only if it
//!   differs from the normalized `book:`) before `book:` is served or written again, so
//!   structure edits made while it was a project are kept. If `book:` *also* moved since
//!   (it cannot: nothing writes it while the project is live) it is not overwritten: the
//!   fold-back is refused, loudly, and `book:` is served as it is.
//! - **Re-flag = catch-up, never a re-seed.** When a flagged book has a project and
//!   `book:` moved since the in-step point (edits made on the legacy path during a
//!   rollback), the project document's keys are first copied to
//!   `{backups}/project-catchup/<id>-<UTC>/`, then `book:`'s current structure is applied
//!   to the *existing* project as one legacy edit (the same `prepare_book_edit` +
//!   `apply_legacy_edit` path and keep-unmentioned rule as any REST edit), so the
//!   project's history only grows from its original seed, project-only state (trash and
//!   `took`, recovery flags, settled locations) survives, and clients' local copies keep
//!   merging. Any adapter refusal (`DidNotLand`, `NotFlat`, …) refuses the book as P2
//!   did: it stays on `book:`, ungated, with a loud "needs a decision" line, and the
//!   project is neither served nor changed. An unreadable project is refused the same
//!   way, never re-seeded.
//! - **Both moved** (only after a crash between a write and its record, or a refusal):
//!   if they read the same, only the record moves; otherwise the book is refused (on
//!   `book:`, loudly) and someone decides.
//!
//! The lock-free tools ask [`has_project`], which applies the same in-step test: a book
//! whose `book:` moved past the in-step point is read from `book:`, anything else from its
//! project.
//!
//! # Race-free transitions
//!
//! Which document is live is decided **only under the `project:{id}` lock**
//! ([`resolve_held`]), and every transition (create, catch-up, fold-back) runs inside that
//! decision, before it returns. Every writer of either structure document holds that lock
//! for its whole decide-and-write: the REST seams, the sync rounds for `book:{id}` and
//! `project:{id}`, adoption, and checkpoint capture and restore (a `book:` writer takes
//! the `book:{id}` lock after it). Every reader of `book:` structure asks [`mode`] first,
//! which takes the lock unless this process already decided `Book` for the book under it
//! with the flag unchanged since. So once the flag changes, the first request to touch the
//! book in any way performs the fold-back (or catch-up) under the lock, and a request that
//! decided on the old flag and is waiting for the lock decides again when it gets it:
//! nothing reads or writes `book:` between the flag change and the fold-back completing,
//! and nothing writes the project after it.
//!
//! # Lock order
//!
//! `project:{id}` before `book:{id}`. Nothing takes them the other way round.

pub mod backup;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use plotweb_crdt::project::{
    apply_legacy_edit, legacy_view, normalize_book, project_from_book, LegacyRefusal, MigrationFix,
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

/// Which document this process last decided is live for a book, under its
/// `project:{id}` lock (see [`resolve_held`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// Its project, checked (it loads, and is in step or was just caught up).
    Project,
    /// Its `book:` document, with any fold-back owed done.
    Book,
}

#[derive(Debug)]
struct Inner {
    source: Source,
    /// Books whose project creation was refused, with why. Not flagged in effect.
    refused: HashMap<String, String>,
    /// What [`resolve_held`] last decided per book. A `Project` entry is dropped whenever
    /// the flag list changes; a `Book` entry stays valid until a decision says otherwise,
    /// since only a decision under the lock can make the project live again.
    known: HashMap<String, Known>,
    /// Whether creation is allowed (the pre-projects backup, [`backup`]).
    backup: backup::Backup,
    /// Whether the "no backup, nothing created" line was logged this process.
    no_backup_logged: bool,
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
                known: HashMap::new(),
                backup: backup::Backup::NotAttempted,
                no_backup_logged: false,
            })),
        }
    }

    /// Replace the list (tests). Shared by every clone, like the gate's overrides. The
    /// backup state is kept.
    pub fn set(&self, spec: &str) {
        let fresh = Self::parse(spec);
        let source = std::mem::replace(
            &mut fresh.inner.write().unwrap().source,
            Source::Inline(Cutover::parse("")),
        );
        if let Ok(mut inner) = self.inner.write() {
            inner.source = source;
            inner.refused.clear();
            inner.known.clear();
        }
    }

    /// Record where the pre-projects backup stands ([`backup::prepare`]'s answer).
    pub fn set_backup(&self, backup: backup::Backup) {
        if let Ok(mut inner) = self.inner.write() {
            inner.backup = backup;
            inner.no_backup_logged = false;
        }
    }

    /// Where the pre-projects backup stands.
    pub fn backup(&self) -> backup::Backup {
        self.inner
            .read()
            .map(|i| i.backup.clone())
            .unwrap_or(backup::Backup::NotAttempted)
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
            inner.known.remove(book_id);
            inner.refused.insert(book_id.to_string(), why.to_string());
        }
    }

    /// Forget a refusal (a boot decides afresh).
    fn unrefuse(&self, book_id: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.refused.remove(book_id);
        }
    }

    /// Whether projects may be created in this process (the pre-projects backup is
    /// taken, or counted as taken).
    pub fn may_create(&self) -> bool {
        self.backup().allows_creation().is_ok()
    }

    /// Whether `book_id`'s project was checked this process (see [`resolve_held`]).
    pub(crate) fn is_verified(&self, book_id: &str) -> bool {
        self.known(book_id) == Some(Known::Project)
    }

    fn known(&self, book_id: &str) -> Option<Known> {
        self.refresh();
        self.inner.read().ok().and_then(|i| i.known.get(book_id).copied())
    }

    fn set_known(&self, book_id: &str, known: Known) {
        if let Ok(mut inner) = self.inner.write() {
            inner.known.insert(book_id.to_string(), known);
        }
    }

    fn forget_known(&self, book_id: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.known.remove(book_id);
        }
    }

    /// `true` the first time this process asks (for the one "nothing created" line).
    fn first_no_backup(&self) -> bool {
        match self.inner.write() {
            Ok(mut inner) => !std::mem::replace(&mut inner.no_backup_logged, true),
            Err(_) => false,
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
            // A project checked under the old list must be decided again (a book that
            // was unflagged meanwhile may have been folded back and written).
            inner.known.retain(|_, k| *k == Known::Book);
            eprintln!("[projects] flagged books from {}: {list:?}", path.display());
        }
    }
}

// ── The in-step record ──────────────────────────────────────────────────────

/// The in-step record's key (P2's seed record; see the module docs).
pub fn seed_key(book_id: &str) -> String {
    format!("_projects/{book_id}/seed")
}

/// `book:` and the project, at the last moment they read the same.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Seed {
    /// `book:`'s heads then.
    book_heads: Vec<String>,
    /// When the project was created.
    seeded_at: String,
    /// The project's heads then. Absent in a P2/P3 record, which was only ever written at
    /// creation: the project then was its seed change alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_heads: Option<Vec<String>>,
    /// When this record was last written, and by what (`seed`, `fold-back`, `catch-up`,
    /// `matched`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_step_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    how: Option<String>,
}

fn sorted(mut heads: Vec<String>) -> Vec<String> {
    heads.sort();
    heads
}

/// `book:`'s heads, sorted, or `None` when it has no readable manifest.
fn book_heads(crdt_dir: &Path, book_id: &str) -> Result<Option<Vec<String>>, String> {
    let book_doc = format!("book:{book_id}");
    let heads = crate::sync::doc_heads(crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))?;
    Ok(heads.map(sorted))
}

/// The in-step record: `Ok(Ok(record))`, `Ok(Err(why))` when it is missing or
/// unreadable, `Err` when the store failed.
fn read_record(crdt_dir: &Path, book_id: &str) -> Result<Result<Seed, String>, String> {
    let key = seed_key(book_id);
    let Some(bytes) = crate::sync::store_get(crdt_dir, &key).map_err(|e| format!("{key}: {e}"))? else {
        return Ok(Err("the project has no in-step record, so whether book: moved since is unknown".into()));
    };
    Ok(serde_json::from_slice::<Seed>(&bytes).map_err(|e| format!("the project's in-step record is unreadable: {e}")))
}

/// Record that `book:` (now at `book_heads`) and the project (at `project_heads`) read
/// the same. `seeded_at` is kept from the old record when there is one.
fn write_record(
    crdt_dir: &Path,
    book_id: &str,
    book_heads: Vec<String>,
    project_heads: Vec<String>,
    how: &str,
) -> Result<(), String> {
    let now = crate::sync::now_stamp();
    let seeded_at = match read_record(crdt_dir, book_id) {
        Ok(Ok(old)) => old.seeded_at,
        _ => now.clone(),
    };
    let record = Seed {
        book_heads: sorted(book_heads),
        seeded_at,
        project_heads: Some(sorted(project_heads)),
        in_step_at: Some(now),
        how: Some(how.to_string()),
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| format!("in-step record: {e}"))?;
    crate::sync::store_put(crdt_dir, &seed_key(book_id), &bytes).map_err(|e| format!("{}: {e}", seed_key(book_id)))
}

/// Whether `project` (whose stored heads are `heads`) moved since `record`.
fn project_moved(record: &Seed, project: &mut Project, heads: &[String], book_id: &str) -> bool {
    match &record.project_heads {
        Some(then) => sorted(heads.to_vec()) != sorted(then.clone()),
        // A P2/P3 record: the project was its seed alone; anything by another actor is
        // a change since.
        None => {
            let seed = plotweb_crdt::project::seed_actor(book_id);
            project.doc_mut().get_changes(&[]).iter().any(|c| c.actor_id() != &seed)
        }
    }
}

/// `book` as the project would hold it: [`normalize_book`] (what creation repairs), or
/// the book as it is when it cannot be normalized.
fn normalized(book: &BookStructure, book_id: &str) -> BookStructure {
    match normalize_book(book, book_id) {
        Ok((book, _)) => book,
        Err(_) => book.clone(),
    }
}

/// The ids (chapters and notes) `from` has and `to` does not: what an edit replacing
/// `from` with `to` removes (`prepare_book_edit` keeps anything unmentioned otherwise).
fn removed_ids(from: &BookStructure, to: &BookStructure) -> Vec<String> {
    let mut out: Vec<String> = from
        .chapters
        .iter()
        .map(|(id, _)| id.clone())
        .filter(|id| !to.chapters.iter().any(|(t, _)| t == id))
        .collect();
    out.extend(from.note_titles.keys().filter(|id| !to.note_titles.contains_key(*id)).cloned());
    out
}

/// `book:`'s current structure, or `None` when it has no canonical document.
fn read_book(crdt_dir: &Path, book_id: &str) -> Result<Option<BookStructure>, String> {
    let book_doc = format!("book:{book_id}");
    match crate::sync::canonical_snapshot(crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))? {
        Some(bytes) => plotweb_crdt::materialize_book_structure(&bytes)
            .map(Some)
            .map_err(|e| format!("{book_doc}: unreadable: {e}")),
        None => Ok(None),
    }
}

/// What a blocking transition needs from the app state.
#[derive(Clone)]
pub struct Ctx {
    pub crdt_dir: PathBuf,
    pub locks: DocLocks,
    /// `{backups}`: catch-ups copy the project there first.
    pub backup_root: PathBuf,
    /// `Ok` when the pre-projects backup allows creating a project, else why not.
    pub may_create: Result<(), String>,
}

impl Ctx {
    pub fn of(state: &AppState) -> Ctx {
        Ctx {
            crdt_dir: state.crdt_dir.clone(),
            locks: state.doc_locks.clone(),
            backup_root: state.storage.archive_root().to_path_buf(),
            may_create: state.projects.backup().allows_creation(),
        }
    }
}

// ── Becoming a project: create, check, catch up ─────────────────────────────

/// What [`ensure_blocking`] found or did.
#[derive(Debug)]
pub enum Ensured {
    /// A readable project in step with `book:` (or `book:` merely unchanged since):
    /// nothing was written, or only the in-step record.
    Existing,
    /// Created now, with the repairs `normalize_book` made.
    Created(Vec<MigrationFix>),
    /// `book:` moved during a rollback and its structure was applied to the project as a
    /// legacy edit, after the project was copied to the directory named.
    CaughtUp(PathBuf),
    /// The book cannot become a project without losing a document.
    Refused(MigrationRefusal),
    /// No pre-projects backup: nothing may be created (why).
    NoBackup(String),
    /// The book has no canonical `book:` document to create one from (yet).
    NoBook,
    /// A project exists but cannot be served as it stands: `book:` moved and the catch-up
    /// was refused, both moved apart, or no in-step record. Why.
    Stale(String),
    /// A project exists but cannot be read. Never re-seeded.
    Unreadable(String),
}

/// Make `book_id`'s project live: create it from `book:` if the store holds none (only
/// with the pre-projects backup taken), else check it is in step with `book:` and catch
/// it up if `book:` moved during a rollback. Blocking; **the caller holds the
/// `project:{id}` lock**. The `book:` lock is taken after it, per the lock order.
pub fn ensure_blocking(ctx: &Ctx, book_id: &str) -> Result<Ensured, String> {
    let crdt_dir = ctx.crdt_dir.as_path();
    let doc = doc_id(book_id);
    let book_doc = format!("book:{book_id}");
    if crate::sync::doc_exists(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))? {
        let (mut project, heads) = match crate::sync::snapshot_with_heads(crdt_dir, &doc) {
            Ok(Some((bytes, heads))) => match Project::load(&bytes) {
                Ok(p) => (p, heads),
                Err(e) => return Ok(Ensured::Unreadable(format!("{doc}: unreadable: {e}"))),
            },
            Ok(None) => return Ok(Ensured::Unreadable(format!("{doc}: has keys but no snapshot"))),
            Err(e) => return Err(format!("{doc}: {e}")),
        };
        let book_lock = ctx.locks.for_doc(&book_doc);
        let _book = book_lock.blocking_lock();
        let Some(now) = book_heads(crdt_dir, book_id)? else {
            return Ok(Ensured::Stale("book: has no readable manifest to compare with the in-step record".into()));
        };
        let view = legacy_view(&project);
        let record = match read_record(crdt_dir, book_id)? {
            Ok(record) => record,
            Err(why) => {
                // No record to tell: in step only if they read the same now.
                return match read_book(crdt_dir, book_id)? {
                    Some(book) if normalized(&book, book_id) == view => {
                        write_record(crdt_dir, book_id, now, heads, "matched")?;
                        Ok(Ensured::Existing)
                    }
                    _ => Ok(Ensured::Stale(why)),
                };
            }
        };
        let book_moved = now != sorted(record.book_heads.clone());
        if !book_moved {
            return Ok(Ensured::Existing);
        }
        let Some(book) = read_book(crdt_dir, book_id)? else {
            return Ok(Ensured::Stale("book: has no canonical document to catch the project up from".into()));
        };
        let want = match normalize_book(&book, book_id) {
            Ok((want, _)) => want,
            Err(refusal) => {
                return Ok(Ensured::Stale(format!(
                    "book: moved during a rollback and cannot be caught up into the project: {refusal}"
                )));
            }
        };
        if want == view {
            write_record(crdt_dir, book_id, now, heads, "matched")?;
            return Ok(Ensured::Existing);
        }
        if project_moved(&record, &mut project, &heads, book_id) {
            return Ok(Ensured::Stale(
                "both book: and the project changed since they were last in step, and they differ; \
                 neither is overwritten"
                    .into(),
            ));
        }
        // The rollback's edits, carried into the same project document (never a re-seed).
        let saved = match catchup_backup(crdt_dir, &ctx.backup_root, book_id) {
            Ok(dir) => dir,
            Err(e) => return Ok(Ensured::Stale(format!("book: moved during a rollback, but the project could not be backed up before catching it up: {e}"))),
        };
        let target = want.clone();
        match edit_blocking(crdt_dir, book_id, move |s| {
            let removable = removed_ids(s, &target);
            *s = target;
            Ok::<_, String>(removable)
        }) {
            Outcome::Applied(_) => {}
            Outcome::Refused(e) | Outcome::Conflict(e) => {
                return Ok(Ensured::Stale(format!(
                    "book: moved during a rollback and the catch-up was refused ({e}); the project was \
                     not changed (copy kept at {})",
                    saved.display()
                )));
            }
            Outcome::Failed(e) => return Err(e),
        }
        let after = crate::sync::doc_heads(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))?.unwrap_or_default();
        write_record(crdt_dir, book_id, now, after, "catch-up")?;
        return Ok(Ensured::CaughtUp(saved));
    }
    if let Err(why) = &ctx.may_create {
        return Ok(Ensured::NoBackup(why.clone()));
    }
    let book_lock = ctx.locks.for_doc(&book_doc);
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
    let project_heads: Vec<String> =
        migration.project.doc_mut().get_heads().iter().map(|h| h.to_string()).collect();
    let saved = migration.project.save();
    // The record first: a project never exists without one (a crash in between leaves a
    // record and no project, and the next attempt rewrites the record).
    write_record(crdt_dir, book_id, book_heads(crdt_dir, book_id)?.unwrap_or_default(), project_heads, "seed")?;
    if crate::sync::create_project_doc(crdt_dir, &doc, &saved).map_err(|e| format!("{doc}: {e}"))? {
        Ok(Ensured::Created(migration.fixes))
    } else {
        Ok(Ensured::Existing)
    }
}

/// Copy every key of `book_id`'s project document, and its in-step record, to
/// `{backup_root}/project-catchup/<id>-<UTC>/crdt/` (the store's own layout, so restoring
/// is copying them back with the server stopped), synced to disk. Returns the directory.
pub fn catchup_backup(crdt_dir: &Path, backup_root: &Path, book_id: &str) -> Result<PathBuf, String> {
    if uuid::Uuid::parse_str(book_id).is_err() && book_id.contains(['/', '\\', '.']) {
        return Err(format!("{book_id}: not a usable directory name"));
    }
    let parent = backup_root.join("project-catchup");
    std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut dest = parent.join(format!("{book_id}-{stamp}"));
    let mut n = 1;
    while dest.exists() {
        n += 1;
        dest = parent.join(format!("{book_id}-{stamp}-{n}"));
    }
    let copied = (|| {
        let mut keys = crate::sync::store_list(crdt_dir, &format!("{}/", doc_id(book_id))).map_err(|e| e.to_string())?;
        keys.push(seed_key(book_id));
        let crdt = dest.join("crdt");
        std::fs::create_dir_all(&crdt).map_err(|e| format!("{}: {e}", crdt.display()))?;
        for key in &keys {
            let Some(bytes) = crate::sync::store_get(crdt_dir, key).map_err(|e| format!("{key}: {e}"))? else {
                continue;
            };
            crate::sync::store_put(&crdt, key, &bytes).map_err(|e| format!("copy {key}: {e}"))?;
        }
        crate::backup::sync_tree(&dest)?;
        crate::backup::sync_dir(&parent)
    })();
    match copied {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

/// Log what [`ensure_blocking`] did, and remember a refusal. Returns whether the book
/// is project-backed now.
fn note_ensured(state: &AppState, book_id: &str, ensured: &Ensured) -> bool {
    match ensured {
        Ensured::Existing => {}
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
        }
        Ensured::CaughtUp(dir) => {
            println!(
                "[projects] book {book_id}: re-flagged after a rollback: book:'s structure edits applied \
                 to its project (catch-up; the project before it is kept at {})",
                dir.display()
            );
            state.checkpoints.mark(book_id);
        }
        Ensured::Refused(refusal) => {
            eprintln!(
                "[projects] book {book_id}: REFUSED, it stays on its book: document and is not \
                 gated: {refusal}"
            );
            state.projects.mark_refused(book_id, &refusal.to_string());
            return false;
        }
        Ensured::NoBackup(why) => {
            if state.projects.first_no_backup() {
                eprintln!(
                    "[projects] NO PROJECT IS CREATED: {why}. Every flagged book stays on its book: \
                     document and is not gated (first refused: book {book_id})."
                );
            }
            state.projects.mark_refused(book_id, why);
            return false;
        }
        Ensured::NoBook => return false,
        Ensured::Stale(why) | Ensured::Unreadable(why) => {
            eprintln!(
                "[projects] book {book_id}: {why}; NOT switching to its project: it stays on \
                 its book: document and is not gated. This needs a decision (the project is \
                 neither served nor re-seeded)."
            );
            state.projects.mark_refused(book_id, why);
            return false;
        }
    }
    state.projects.set_known(book_id, Known::Project);
    true
}

/// [`ensure_blocking`] on a worker, for a caller already holding the project's lock.
async fn ensure_locked(state: &AppState, book_id: &str) -> Result<Ensured, String> {
    let ctx = Ctx::of(state);
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || ensure_blocking(&ctx, &book))
        .await
        .map_err(|e| format!("worker: {e}"))?
}

// ── Going back to `book:`: fold-back ────────────────────────────────────────

/// What [`fold_back_blocking`] found or did.
#[derive(Debug, PartialEq, Eq)]
pub enum Folded {
    /// The book has no project: `book:` is all there is.
    NoProject,
    /// Nothing owed: the project has not moved since it was last in step with `book:`.
    InStep,
    /// `book:` was brought in step with the project's legacy view (`false`: it already
    /// read the same, only the record moved).
    Written(bool),
    /// Not folded back, `book:` left exactly as it is (why): both moved and differ, the
    /// project cannot be read, no in-step record and they differ.
    Refused(String),
}

/// Bring `book:` in step with `book_id`'s project before `book:` is live again (see the
/// module docs). Blocking; **the caller holds the `project:{id}` lock**; the `book:` lock
/// is taken after it. `Err` only when the store failed (nothing decided).
pub fn fold_back_blocking(ctx: &Ctx, book_id: &str) -> Result<Folded, String> {
    let crdt_dir = ctx.crdt_dir.as_path();
    let doc = doc_id(book_id);
    let book_doc = format!("book:{book_id}");
    if !crate::sync::doc_exists(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))? {
        return Ok(Folded::NoProject);
    }
    let (mut project, heads) = match crate::sync::snapshot_with_heads(crdt_dir, &doc) {
        Ok(Some((bytes, heads))) => match Project::load(&bytes) {
            Ok(p) => (p, heads),
            Err(e) => return Ok(Folded::Refused(format!("{doc}: unreadable: {e}"))),
        },
        Ok(None) => return Ok(Folded::Refused(format!("{doc}: has keys but no snapshot"))),
        Err(e) => return Err(format!("{doc}: {e}")),
    };
    let book_lock = ctx.locks.for_doc(&book_doc);
    let _book = book_lock.blocking_lock();
    let Some(book) = read_book(crdt_dir, book_id)? else {
        return Ok(Folded::Refused("book: has no canonical document to fold the project back into".into()));
    };
    let now = book_heads(crdt_dir, book_id)?.unwrap_or_default();
    let view = legacy_view(&project);
    let same = normalized(&book, book_id) == view;
    let record = match read_record(crdt_dir, book_id)? {
        Ok(record) => record,
        Err(why) => {
            if same {
                write_record(crdt_dir, book_id, now, heads, "matched")?;
                return Ok(Folded::InStep);
            }
            return Ok(Folded::Refused(format!("{why}, and book: differs from the project")));
        }
    };
    if !project_moved(&record, &mut project, &heads, book_id) {
        return Ok(Folded::InStep);
    }
    if now != sorted(record.book_heads.clone()) {
        if same {
            write_record(crdt_dir, book_id, now, heads, "matched")?;
            return Ok(Folded::InStep);
        }
        return Ok(Folded::Refused(
            "both book: and the project changed since they were last in step, and they differ; \
             book: is not overwritten"
                .into(),
        ));
    }
    if same {
        write_record(crdt_dir, book_id, now, heads, "matched")?;
        return Ok(Folded::Written(false));
    }
    let target = view.clone();
    match crate::sync::edit_structure(crdt_dir, book_id, move |s| {
        let removable = removed_ids(s, &target);
        *s = target;
        Ok::<_, String>(removable)
    })
    .map_err(|e| format!("{book_doc}: {e}"))?
    {
        crate::sync::StructureEdit::Applied(_) => {}
        crate::sync::StructureEdit::NoCanonical => {
            return Ok(Folded::Refused("book: has no canonical document to fold the project back into".into()));
        }
        crate::sync::StructureEdit::Refused(e) => return Ok(Folded::Refused(format!("book: refused the fold-back: {e}"))),
    }
    if let Some(after) = read_book(crdt_dir, book_id)?
        && normalized(&after, book_id) != view
    {
        eprintln!(
            "[projects] book {book_id}: folded back, but book: reads back slightly differently from the \
             project's legacy view (derived link indexes?); recorded as in step"
        );
    }
    let after = book_heads(crdt_dir, book_id)?.unwrap_or_default();
    write_record(crdt_dir, book_id, after, heads, "fold-back")?;
    Ok(Folded::Written(true))
}

/// Log what [`fold_back_blocking`] did, with the bookkeeping a written `book:` owes.
/// `just_refused`: the book was refused as a project a moment ago, with its own loud
/// line, so a refused fold-back is not said twice.
fn note_folded(state: &AppState, book_id: &str, folded: &Folded, just_refused: bool) {
    match folded {
        Folded::NoProject | Folded::InStep | Folded::Written(false) => {}
        Folded::Written(true) => {
            println!(
                "[projects] book {book_id}: no longer project-backed: its project's structure was \
                 folded back into book: (nothing lost)"
            );
            state.checkpoints.mark(book_id);
            let book_doc = format!("book:{book_id}");
            if state.git_is_live()
                && let Some(target) = crate::mirror::target_of_doc(&book_doc)
            {
                state.mirror.mark(book_id, &book_doc, target);
            }
        }
        Folded::Refused(_) if just_refused => {}
        Folded::Refused(why) => eprintln!(
            "[projects] book {book_id}: NOT FOLDED BACK: {why}. It is served from book: as it is; \
             the project keeps what book: lacks. This needs a decision."
        ),
    }
}

async fn fold_back_locked(state: &AppState, book_id: &str) -> Result<Folded, String> {
    let ctx = Ctx::of(state);
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || fold_back_blocking(&ctx, &book))
        .await
        .map_err(|e| format!("worker: {e}"))?
}

// ── Deciding which document is live ─────────────────────────────────────────

/// Which structure document a book is served from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Its project (checked, in step or caught up).
    Project,
    /// Its `book:` document (any fold-back owed is done, or was refused loudly).
    Book,
    /// The store failed while deciding: answer an error, touch neither document.
    Unavailable(String),
}

/// Decide which document is live for `book_id`, doing whatever transition that needs
/// first (create, catch up, fold back: see the module docs). **The caller holds the
/// `project:{id}` lock**, and keeps holding it for any write it makes on the answer.
pub async fn resolve_held(state: &AppState, book_id: &str) -> Mode {
    let known = state.projects.known(book_id);
    let flagged = state.is_project_book(book_id);
    match known {
        Some(Known::Project) if flagged => return Mode::Project,
        Some(Known::Book) if !flagged => return Mode::Book,
        _ => {}
    }
    if flagged {
        match ensure_locked(state, book_id).await {
            Ok(ensured) => {
                if note_ensured(state, book_id, &ensured) {
                    return Mode::Project;
                }
                if matches!(ensured, Ensured::NoBook) {
                    // No project and no `book:` yet: nothing to fold, nothing to remember.
                    return Mode::Book;
                }
                // Refused: on `book:`, through the fold-back check like any other.
            }
            Err(e) => return Mode::Unavailable(e),
        }
    }
    match fold_back_locked(state, book_id).await {
        Ok(folded) => {
            note_folded(state, book_id, &folded, flagged);
            state.projects.set_known(book_id, Known::Book);
            Mode::Book
        }
        Err(e) => {
            state.projects.forget_known(book_id);
            Mode::Unavailable(e)
        }
    }
}

/// [`resolve_held`], taking the `project:{id}` lock only when this process has not
/// already decided under it with the flag unchanged since. For readers; a writer holds
/// the lock itself across its decision and its write.
pub async fn mode(state: &AppState, book_id: &str) -> Mode {
    let flagged = state.is_project_book(book_id);
    match state.projects.known(book_id) {
        Some(Known::Project) if flagged => return Mode::Project,
        Some(Known::Book) if !flagged => return Mode::Book,
        _ => {}
    }
    let lock = state.doc_locks.for_doc(&doc_id(book_id));
    let _guard = lock.lock().await;
    resolve_held(state, book_id).await
}

/// [`mode`] as P2's question: `Ok(true)` when the book is served from its project now
/// (created if need be), `Ok(false)` when from `book:` (refused, unflagged, or no
/// `book:` document yet), `Err` when the store failed.
pub async fn ensure(state: &AppState, book_id: &str) -> Result<bool, String> {
    match mode(state, book_id).await {
        Mode::Project => Ok(true),
        Mode::Book => Ok(false),
        Mode::Unavailable(e) => Err(e),
    }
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
    /// Not project-backed (unflagged, refused, or no `book:` document yet): read `book:`
    /// as before. Any fold-back owed has been done by the time this is answered.
    NotProject,
    /// It has a project document that cannot be read (or the store failed). Never
    /// answered with the frozen `book:` copy, which would quietly serve an old book.
    Unavailable,
}

/// The legacy view of a book's project when it is served from one ([`mode`]), creating
/// the project (or catching it up) if need be.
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
/// for "its `book:` document is not the newest structure"). A store error counts as yes:
/// those tools then skip the book, which writes nothing.
///
/// Only a **current** project counts: one whose in-step record matches where `book:` is
/// now. If `book:` moved past the in-step point (edits made on the legacy path during a
/// rollback, not yet caught up) `book:` is the newer copy and these tools read it; if
/// only the project moved (a rolled-back book not folded back yet) the project is.
pub fn has_project(crdt_dir: &Path, book_id: &str) -> bool {
    current_project(crdt_dir, book_id).unwrap_or(true)
}

fn current_project(crdt_dir: &Path, book_id: &str) -> Result<bool, String> {
    if !crate::sync::doc_exists(crdt_dir, &doc_id(book_id)).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    let Ok(record) = read_record(crdt_dir, book_id)? else {
        return Ok(false);
    };
    Ok(book_heads(crdt_dir, book_id)?.is_some_and(|now| now == sorted(record.book_heads)))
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

/// What [`read_held`] found.
pub enum HeldRead {
    /// The project's legacy view, with the heads of the project generation read.
    Project(BookStructure, Vec<String>),
    /// Served from `book:` ([`Mode::Book`]): read it.
    NotProject,
}

/// The legacy view of a book's project when [`resolve_held`] says it is served from
/// one, for a caller that **already holds the `project:{id}` lock** (version history).
pub async fn read_held(state: &AppState, book_id: &str) -> Result<HeldRead, String> {
    match resolve_held(state, book_id).await {
        Mode::Project => {}
        Mode::Book => return Ok(HeldRead::NotProject),
        Mode::Unavailable(e) => return Err(e),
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
/// `project:{id}` lock** and has had [`Mode::Project`] from [`resolve_held`] under it.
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
    /// Refused for any reason (migration refusal, stale or unreadable project, catch-up
    /// refused, no pre-projects backup).
    pub refused: usize,
    pub no_book: usize,
    pub errors: usize,
    /// Flagged books whose project was caught up with `book:` edits made during a
    /// rollback (counted in `existing` too).
    pub caught_up: usize,
    /// Unflagged books whose project's structure was folded back into `book:`.
    pub folded_back: usize,
    /// Unflagged books whose fold-back was refused (served from `book:` as it is).
    pub fold_refused: usize,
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

/// Before the server serves anything: decide every book's live document under its lock
/// (see the module docs), so every creation, repair, catch-up, fold-back and refusal is
/// in the deploy log. Flagged, cut-over books get their project (created, checked, or
/// caught up); every other book that has a project is folded back if it owes one — which
/// is how "empty the flag and restart" rolls back. Idempotent: a second run writes
/// nothing.
pub async fn boot(state: &AppState) -> BootSummary {
    let mut s = BootSummary::default();
    for book_id in all_book_ids(state).await {
        let doc = doc_id(&book_id);
        let lock = state.doc_locks.for_doc(&doc);
        let _guard = lock.lock().await;
        state.projects.forget_known(&book_id);
        // A boot decides afresh: a refusal remembered from earlier in this process (tests
        // boot a running state) is tried again, as a real boot would.
        let flagged = state.projects.is_flagged(&book_id) && state.cutover.is_cut_over(&book_id);
        if flagged {
            state.projects.unrefuse(&book_id);
            s.flagged += 1;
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
                        Ensured::CaughtUp(_) => {
                            s.existing += 1;
                            s.caught_up += 1;
                        }
                        Ensured::Refused(_) | Ensured::Stale(_) | Ensured::Unreadable(_) | Ensured::NoBackup(_) => {
                            s.refused += 1
                        }
                        Ensured::NoBook => {
                            s.no_book += 1;
                            println!("[projects] book {book_id}: no book: document yet; created on first use");
                        }
                    }
                    if note_ensured(state, &book_id, &ensured) || matches!(ensured, Ensured::NoBook) {
                        continue;
                    }
                }
                Err(e) => {
                    s.errors += 1;
                    eprintln!("[projects] book {book_id}: could not create its project: {e}");
                    continue;
                }
            }
        } else if state.projects.is_flagged(&book_id) {
            // Flagged but not cut over (F5 only): left alone, as P2 did.
            continue;
        }
        match fold_back_locked(state, &book_id).await {
            Ok(folded) => {
                match &folded {
                    Folded::Written(true) => s.folded_back += 1,
                    Folded::Refused(_) if !flagged => s.fold_refused += 1,
                    _ => {}
                }
                note_folded(state, &book_id, &folded, flagged);
                state.projects.set_known(&book_id, Known::Book);
            }
            Err(e) => {
                s.errors += 1;
                eprintln!("[projects] book {book_id}: could not check whether it owes a fold-back: {e}");
            }
        }
    }
    if !state.projects.is_off() || s.folded_back > 0 || s.fold_refused > 0 || s.errors > 0 {
        println!(
            "[projects] boot: {} flagged book(s): {} created ({} repaired), {} already had one ({} caught \
             up after a rollback), {} refused, {} without a book: document yet; {} unflagged book(s) \
             folded back, {} fold-back(s) refused; {} error(s)",
            s.flagged,
            s.created,
            s.repaired,
            s.existing,
            s.caught_up,
            s.refused,
            s.no_book,
            s.folded_back,
            s.fold_refused,
            s.errors
        );
    }
    s
}

// ── Rollback awareness ──────────────────────────────────────────────────────

/// Whether `book_id`'s stored project holds any change since it was last in step with
/// `book:` (a write made through the project — a device push, or a REST edit served by
/// the adapter — that `book:` has not been given yet). `Ok(false)` when there is no
/// project. Read-only.
pub fn project_moved_past_in_step(crdt_dir: &Path, book_id: &str) -> Result<bool, String> {
    let doc = doc_id(book_id);
    let Some((bytes, heads)) = crate::sync::snapshot_with_heads(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))?
    else {
        return Ok(false);
    };
    let mut project = Project::load(&bytes).map_err(|e| format!("{doc}: unreadable: {e}"))?;
    match read_record(crdt_dir, book_id)? {
        Ok(record) => Ok(project_moved(&record, &mut project, &heads, book_id)),
        // No record: compare with the seed alone (P2's rule).
        Err(_) => {
            let seed = plotweb_crdt::project::seed_actor(book_id);
            Ok(project.doc_mut().get_changes(&[]).iter().any(|c| c.actor_id() != &seed))
        }
    }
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
