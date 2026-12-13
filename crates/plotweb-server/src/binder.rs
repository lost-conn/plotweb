//! The binder switch (phase P, P7a; every book since P7d: `docs/phase-p7-binder.md` §3.3
//! and §9).
//!
//! `PLOTWEB_BINDER_BOOKS` (blank, `*`, `<ids>`, `off` or `@file`, the file re-read when it
//! changes) names the books whose binder is switched on. Since P7d that is **every
//! project-backed book**, whatever the variable says, unless it says `off`: the client has
//! no other sidebar, so a list of ids (production's, from P7c) is not a limit any more
//! ([`crate::cutover::parse_switch`]; `off,<ids>` is, for tests). For a switched book the
//! server
//!
//! - requires client schema [`REQUIRED_SCHEMA`] (4 since P7c), through
//!   `client_gate::required_schema` (sync 426) and `client_gate::rest_gate` (REST writes),
//!   so an older build, which would show a nested book with the nested text missing, is
//!   held behind the upgrade banner instead (§2.4);
//! - sets `Book::binder` on REST (`Some(true)`; absent otherwise), which the client reads
//!   to show the binder. Without it the client opens the book read-only (P7d).
//!
//! A book is **switched** ([`crate::AppState::is_binder_book`]) only when it is named,
//! project-backed, and covered by a **pre-binder backup**: the newest recovery point
//! taken right before the rollback window can close (§3.1). [`backup`] is the P4
//! mechanism with its own marker (`{backups}/pre-binder.json`) and directories
//! (`{backups}/pre-binder-<UTC>/`):
//!
//! - **at boot** a **full** backup, if a book that exists is covered by none (from
//!   `crate::boot_state`, before the stores open);
//! - **at runtime** a copy of **one book's documents** ([`Kind::one_book`]), for a book no
//!   backup covers: one created since the boot, named later through the `@file`, or left
//!   uncovered because the boot's failed. Taken before the book's project lock. It holds
//!   that book's structure, texts, owner records and checkpoints as they are then (the
//!   project included), not SQLite, rhypedb or any other book.
//!
//! While no backup covers it a book stays off (read-only), unless it is no longer flat
//! (below). A failure, at boot or at runtime, is tried again at the next request for an
//! uncovered book, at most once a minute ([`Pace`]); the next boot tries a full one.
//!
//! [`Kind::one_book`]: crate::projects::backup::Kind::one_book
//!
//! **A book switched on once stays on while it is not flat** (§3.2, the guard). The
//! first time a book is on by name (named, covered, project-backed) the server writes a
//! record in the canonical store, `_binder/{id}` (`{"since", "how"}`, [`record_key`]). A
//! book is a binder book iff it is **named and covered**, or it **has that record and its
//! project is not flat** (`check_legacy` refuses: nested, excluded, a `node:` body…):
//! switched `off`, or its backup lost or failed, such a book keeps its binder, because
//! nothing else shows all of its text, and says so loudly
//! (`[binder] book X stays on: not flat (…)`) at boot and after every re-read of the list.
//! The same record and the same test keep it project-backed
//! ([`crate::AppState::is_project_book`], P7d). A book that was **never** switched on is
//! never held, however it came to be not flat (an unreadable loc, a recovered chapter, MCP
//! or adapter edits): the boot lines name it, and it stays off.
//!
//! The decision is cheap: the record is read once per book per process, and flatness is
//! checked once per write of the project ([`crate::sync::project_writes`], counted on the
//! server's own write and sync paths), at boot off the async threads, then lazily after a
//! write, only for a book that has the record and is not on by name. A project that
//! cannot be read keeps the last decision; with none, the record alone decides (it is
//! present on that path: on), logged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use crate::cutover::{file_of, log_invalid, parse_switch, BareList, Cutover};
use crate::projects::backup::{Coverage, Pace, Wanted};

/// The variable naming the switched books.
pub const ENV: &str = "PLOTWEB_BINDER_BOOKS";

/// The client schema a switched book requires (§2.4): the first with the binder (P7c,
/// [`plotweb_common::client::BINDER_SCHEMA`]). A P7b build (schema 3) writes natively but
/// has no binder, so it gets the 426 hold on such a book.
pub const REQUIRED_SCHEMA: u32 = plotweb_common::client::BINDER_SCHEMA;

/// The canonical-store key of `book_id`'s record that its binder was switched on (§3.2).
pub fn record_key(book_id: &str) -> String {
    format!("_binder/{book_id}")
}

/// What `_binder/{id}` holds.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Record {
    since: String,
    how: String,
}

/// A project's flatness, as the guard last decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Flatness {
    /// `check_legacy` accepts it (or the book has no project).
    Flat,
    /// `check_legacy` refuses it, with why.
    NotFlat(String),
    /// It cannot be read and nothing was decided before (why).
    Unknown(String),
}

impl From<Option<String>> for Flatness {
    fn from(why: Option<String>) -> Self {
        match why {
            Some(why) => Flatness::NotFlat(why),
            None => Flatness::Flat,
        }
    }
}

pub mod backup {
    //! The pre-binder backup: P4's mechanism ([`crate::projects::backup`]) under its own
    //! names.

    use std::path::Path;

    use crate::projects::backup::Kind;

    /// The marker's file name, in the backup root.
    pub const MARKER_FILE: &str = "pre-binder.json";
    /// Backup directories are `{PREFIX}<UTC stamp>`.
    pub const PREFIX: &str = "pre-binder-";

    /// The pre-binder backup's [`Kind`].
    pub const BINDER: Kind = Kind {
        marker_file: MARKER_FILE,
        prefix: PREFIX,
        tag: "[binder]",
        name: "pre-binder",
        covered: "book named for the binder is",
        needing: "book(s) named for the binder and",
        unreadable_means: "A named book no backup can be shown to cover gets a fresh backup \
                           before its binder is switched on.",
        failed: &[
            "NO BINDER WILL BE SWITCHED ON for a book no backup covers: the pre-binder backup did not complete: {why}",
            "Those books open read-only (one that was switched on before and is no longer flat keeps its binder: §3.2).",
            "Fix the cause (usually disk space). A copy of one such book's documents is tried at its next request, at most once a minute in all; a restart tries the full backup again.",
        ],
        needs: any_book,
        // A `*` backup covers the books it holds, not books created after it: each new
        // book gets a backup of its own before its binder is on (P7a review).
        bound_all: true,
        // So such a backup is that book's documents, not the whole store (P7d).
        one_book: true,
    };

    /// Every named book that exists needs one (the binder is on only while covered).
    fn any_book(_crdt_dir: &Path, _id: &str) -> Result<bool, String> {
        Ok(true)
    }
}

/// Where the list comes from.
#[derive(Debug)]
enum Source {
    Inline(Cutover),
    File {
        path: PathBuf,
        stamp: Option<(SystemTime, u64)>,
        list: Cutover,
    },
}

#[derive(Debug)]
struct Inner {
    source: Source,
    coverage: Coverage,
    /// When a runtime backup may be tried.
    pace: Pace,
    reserve: u64,
    /// Books already logged as named but not switched on (once each per process).
    warned: BTreeSet<String>,
    /// Whether each book has its `_binder/{id}` record, as read or written in this
    /// process (a read that failed is not kept).
    recorded: BTreeMap<String, bool>,
    /// Each checked project's flatness, at the write count it was checked at
    /// ([`crate::sync::project_writes`]): `Some(why)` when it is not flat.
    flat: BTreeMap<String, (u64, Option<String>)>,
    /// Books already logged as kept on by the guard (again after each re-read).
    held_logged: BTreeSet<String>,
    /// Books whose record or project could not be read, logged once each.
    unreadable_logged: BTreeSet<String>,
}

/// Which books have the binder switched on. Shared by every clone of the app state.
#[derive(Clone, Debug)]
pub struct Binder {
    inner: Arc<RwLock<Inner>>,
    /// Runtime backups, one at a time.
    taking: Arc<std::sync::Mutex<()>>,
}

impl Default for Binder {
    fn default() -> Self {
        Self::parse("off")
    }
}

impl Binder {
    /// From `PLOTWEB_BINDER_BOOKS`; unset or empty names every book.
    pub fn from_env() -> Self {
        Self::parse(&std::env::var(ENV).unwrap_or_default())
    }

    /// Say which entries of the variable are not valid, and ignored (a file's are said
    /// when it is read).
    pub(crate) fn log_invalid_env() {
        let spec = std::env::var(ENV).unwrap_or_default();
        if file_of(&spec).is_none() {
            log_invalid("[binder]", ENV, None, &parse_switch(&spec, BareList::EveryBook).1);
        }
    }

    /// What to name (see the module docs), or `@path` to a file saying it.
    pub fn parse(spec: &str) -> Self {
        Binder {
            inner: Arc::new(RwLock::new(Inner {
                source: source_of(spec),
                coverage: Coverage::default(),
                pace: Pace::default(),
                reserve: crate::f6::DEFAULT_RESERVE,
                warned: BTreeSet::new(),
                recorded: BTreeMap::new(),
                flat: BTreeMap::new(),
                held_logged: BTreeSet::new(),
                unreadable_logged: BTreeSet::new(),
            })),
            taking: Arc::new(std::sync::Mutex::new(())),
        }
    }

    /// Replace the list (tests). The backup state is kept.
    pub fn set(&self, spec: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.source = source_of(spec);
            inner.warned.clear();
            inner.held_logged.clear();
        }
    }

    /// Forget what this process saw (the records read, the flatness cache, what was
    /// logged), as a new process would start: for tests of a restart. The records in the
    /// store stay.
    pub fn restart(&self) {
        if let Ok(mut inner) = self.inner.write() {
            inner.recorded.clear();
            inner.flat.clear();
            inner.warned.clear();
            inner.held_logged.clear();
            inner.unreadable_logged.clear();
        }
    }

    /// Record which pre-binder backups exist ([`crate::projects::backup::prepare_kind`]).
    pub fn set_coverage(&self, coverage: Coverage) {
        if let Ok(mut inner) = self.inner.write() {
            inner.pace.record(coverage.failed.is_some());
            inner.coverage = coverage;
        }
    }

    /// Which pre-binder backups exist.
    pub fn coverage(&self) -> Coverage {
        self.inner.read().map(|i| i.coverage.clone()).unwrap_or_default()
    }

    /// Free space a runtime backup must leave.
    pub fn set_reserve(&self, reserve: u64) {
        if let Ok(mut inner) = self.inner.write() {
            inner.reserve = reserve;
        }
    }

    /// How long after a failed backup the next may be tried
    /// ([`crate::projects::backup::RETRY_EVERY`] normally).
    pub fn set_retry_every(&self, every: std::time::Duration) {
        if let Ok(mut inner) = self.inner.write() {
            inner.pace.set_every(every);
        }
    }

    /// Whether nothing is named (an empty literal list).
    pub fn is_off(&self) -> bool {
        self.inner
            .read()
            .map(|i| matches!(&i.source, Source::Inline(c) if c.is_empty()))
            .unwrap_or(false)
    }

    /// Whether `book_id` is named by the variable.
    pub fn is_named(&self, book_id: &str) -> bool {
        self.refresh();
        self.inner
            .read()
            .map(|i| match &i.source {
                Source::Inline(list) | Source::File { list, .. } => list.is_cut_over(book_id),
            })
            .unwrap_or(false)
    }

    /// Whether a pre-binder backup covers `book_id`.
    pub fn is_covered(&self, book_id: &str) -> bool {
        self.inner.read().map(|i| i.coverage.covers(book_id)).unwrap_or(false)
    }

    /// What the variable names now, for a backup's coverage.
    pub fn wanted(&self) -> Wanted {
        self.refresh();
        let Ok(inner) = self.inner.read() else {
            return Wanted::Books(Vec::new());
        };
        let list = match &inner.source {
            Source::Inline(list) | Source::File { list, .. } => list,
        };
        if list.is_all() {
            Wanted::All
        } else {
            let mut ids: Vec<String> = list.book_ids().cloned().collect();
            ids.sort();
            Wanted::Books(ids)
        }
    }

    /// Whether a runtime backup should be taken for `book_id` now: named, not covered, and
    /// none failed within the last minute (at boot or since).
    pub(crate) fn may_take_for(&self, book_id: &str) -> bool {
        self.is_named(book_id) && self.covered_or_not_due(book_id).is_none()
    }

    /// `Ok` when a backup covers `book_id`, `Err` when none does and the last failed too
    /// recently to try again ([`Pace`]); `None`: take one.
    fn covered_or_not_due(&self, book_id: &str) -> Option<Result<(), String>> {
        let Ok(inner) = self.inner.read() else {
            return Some(Err("the binder state is poisoned".into()));
        };
        if inner.coverage.covers(book_id) {
            return Some(Ok(()));
        }
        let why = inner.coverage.failed.as_deref().unwrap_or("it was not taken");
        (!inner.pace.due()).then(|| Err(format!("the pre-binder backup failed: {why}")))
    }

    /// Copy `book_id`'s documents into a pre-binder backup of their own, unless one
    /// covers it already. After a failure, the boot's or one of these, the next is tried a
    /// minute later at the earliest, whichever book asks. Blocking.
    pub fn cover_blocking(&self, book_id: &str, crdt_dir: &Path, backup_root: &Path) -> Result<(), String> {
        if let Some(answer) = self.covered_or_not_due(book_id) {
            return answer;
        }
        let _one = self.taking.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(answer) = self.covered_or_not_due(book_id) {
            return answer;
        }
        let reserve = self.inner.read().map(|i| i.reserve).unwrap_or(crate::f6::DEFAULT_RESERVE);
        let wanted = Wanted::Books(vec![book_id.to_string()]);
        let taken = crate::projects::backup::take_runtime_kind(&backup::BINDER, backup_root, crdt_dir, &wanted, reserve);
        let Ok(mut inner) = self.inner.write() else {
            return Err("the binder state is poisoned".into());
        };
        inner.pace.record(taken.is_err());
        match taken {
            Ok(marker) => {
                inner.coverage.failed = None;
                inner.coverage.backups.push(marker);
                Ok(())
            }
            Err(why) => {
                let again = inner.coverage.failed.replace(why.clone()).is_some();
                crate::projects::backup::log_runtime_failure(&backup::BINDER, again, &why);
                Err(format!("the pre-binder backup failed: {why}"))
            }
        }
    }

    /// Whether `book_id` was ever switched on: its `_binder/{id}` record, read once per
    /// process. `Err` when it cannot be read (not kept, so asked again next time).
    pub fn has_record(&self, crdt_dir: &Path, book_id: &str) -> Result<bool, String> {
        if let Some(known) = self.inner.read().ok().and_then(|i| i.recorded.get(book_id).copied()) {
            return Ok(known);
        }
        let key = record_key(book_id);
        let found = crate::sync::store_get(crdt_dir, &key)
            .map_err(|e| format!("{key}: {e}"))?
            .is_some();
        if let Ok(mut inner) = self.inner.write() {
            inner.recorded.insert(book_id.to_string(), found);
        }
        Ok(found)
    }

    /// Write `book_id`'s record unless it has one: the book is on by name (named,
    /// covered, project-backed). Once per book per process; a failure is logged and
    /// tried again on the next call.
    pub(crate) fn record_on(&self, crdt_dir: &Path, book_id: &str) {
        if self.has_record(crdt_dir, book_id) == Ok(true) {
            return;
        }
        let key = record_key(book_id);
        let record = Record {
            since: crate::sync::now_stamp(),
            how: "named by PLOTWEB_BINDER_BOOKS and covered by a pre-binder backup".into(),
        };
        let written = serde_json::to_vec(&record)
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::sync::store_put(crdt_dir, &key, &bytes).map_err(|e| e.to_string()));
        match written {
            Ok(()) => {
                if let Ok(mut inner) = self.inner.write() {
                    inner.recorded.insert(book_id.to_string(), true);
                }
                println!("[binder] book {book_id}: binder switched on, recorded as {key}");
            }
            Err(why) => self.log_unreadable(
                book_id,
                &format!(
                    "its binder is on, but its record {key} could not be written: {why}. Until it \
                     is (tried again on each request), the guard (§3.2) would not keep it on if \
                     it were switched off."
                ),
            ),
        }
    }

    /// Whether `book_id`'s project is flat ([`Flatness`]). Checked once per write of the
    /// project in this process ([`crate::sync::project_writes`]), so a book whose
    /// project did not move costs no store read. A project that cannot be read keeps the
    /// last answer; with none it is [`Flatness::Unknown`]. Blocking on a miss.
    pub fn flatness(&self, crdt_dir: &Path, book_id: &str) -> Flatness {
        let doc = crate::projects::doc_id(book_id);
        let writes = crate::sync::project_writes(&doc);
        let last = self.inner.read().ok().and_then(|i| i.flat.get(book_id).cloned());
        if let Some((at, why)) = &last
            && *at == writes
        {
            return Flatness::from(why.clone());
        }
        // Unlocked: a save may sweep the generation mid-read; that is a read error, and
        // a read error decides nothing.
        let why = match crate::projects::load_blocking(crdt_dir, book_id) {
            Ok(Some((project, _))) => plotweb_crdt::project::check_legacy(&project).err().map(|r| r.to_string()),
            Ok(None) => None,
            Err(e) => {
                let e = format!("its project cannot be read: {e}");
                return match last {
                    Some((_, why)) => {
                        self.log_unreadable(book_id, &format!("{e}; keeping the last decision"));
                        Flatness::from(why)
                    }
                    None => Flatness::Unknown(e),
                };
            }
        };
        if let Ok(mut inner) = self.inner.write() {
            inner.flat.insert(book_id.to_string(), (writes, why.clone()));
        }
        Flatness::from(why)
    }

    /// Log, once per book per process, that its record or project could not be read.
    pub(crate) fn log_unreadable(&self, book_id: &str, what: &str) {
        let first = self
            .inner
            .write()
            .map(|mut i| i.unreadable_logged.insert(book_id.to_string()))
            .unwrap_or(false);
        if first {
            eprintln!("[binder] book {book_id}: {what}");
        }
    }

    /// Log, once per book (again after a re-read of the list), that the guard keeps
    /// `book_id`'s binder on, and why it would otherwise be off.
    pub(crate) fn log_held(&self, book_id: &str, off_because: &str, why: &str) {
        let first = self
            .inner
            .write()
            .map(|mut i| i.held_logged.insert(book_id.to_string()))
            .unwrap_or(false);
        if first {
            eprintln!(
                "[binder] book {book_id} stays on: not flat ({why}). {off_because}, but nothing else shows \
                 all of its text (docs/phase-p7-binder.md §3.2). Restore a flat checkpoint to make it \
                 flat again before switching it off."
            );
        }
    }

    /// Log, once per book per process, why a named book's binder is not on.
    pub(crate) fn warn_once(&self, book_id: &str, why: &str) {
        let first = self
            .inner
            .write()
            .map(|mut i| i.warned.insert(book_id.to_string()))
            .unwrap_or(false);
        if first {
            eprintln!("[binder] book {book_id}: NO BINDER, it opens read-only: {why}");
        }
    }

    /// For the boot log.
    pub fn describe(&self) -> String {
        self.refresh();
        let Ok(inner) = self.inner.read() else {
            return "unreadable".into();
        };
        let (list, from) = match &inner.source {
            Source::Inline(c) => (c, String::new()),
            Source::File { path, list, .. } => (list, format!(" (from {})", path.display())),
        };
        let what = if list.is_all() {
            "every project-backed book".to_string()
        } else if list.is_empty() {
            "no books (off): a book without it opens read-only in this build".to_string()
        } else {
            let mut ids: Vec<&str> = list.book_ids().map(String::as_str).collect();
            ids.sort();
            ids.join(", ")
        };
        format!("{what}{from}")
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
        if let Source::File { stamp: held, list, .. } = &mut guard.source
            && *held != stamp
        {
            let text = match stamp {
                Some(_) => std::fs::read_to_string(&path).unwrap_or_default(),
                None => String::new(),
            };
            let (fresh, invalid) = parse_switch(&text, BareList::EveryBook);
            log_invalid("[binder]", ENV, Some(&path), &invalid);
            *list = fresh;
            *held = stamp;
            eprintln!("[binder] binder books from {}: {list:?}", path.display());
            // A re-read says again which books the guard keeps on.
            guard.held_logged.clear();
        }
    }
}

fn source_of(spec: &str) -> Source {
    match file_of(spec) {
        Some(path) => Source::File { path, stamp: None, list: Cutover::every_book() },
        None => Source::Inline(parse_switch(spec, BareList::EveryBook).0),
    }
}

/// What the boot scan found for one book (§3.2).
enum Scanned {
    /// On by name (its record written now if it had none).
    OnByName,
    /// Has its record and its project is not flat: kept on.
    Held,
    /// Not flat, but never switched on: left off.
    NeverOn(String),
    Other,
}

/// The guard's boot scan (§3.2), off the async threads: writes the record of every book
/// on by name, and decides every project-backed book's flatness once, so the first
/// requests find it cached.
async fn scan_at_boot(state: &crate::AppState, book_ids: &[String]) -> Vec<(String, Scanned)> {
    let ids: Vec<(String, bool)> = book_ids
        .iter()
        .filter(|id| state.is_project_book(id))
        .map(|id| (id.clone(), state.binder.is_named(id) && state.binder.is_covered(id)))
        .collect();
    let binder = state.binder.clone();
    let crdt_dir = state.crdt_dir.clone();
    tokio::task::spawn_blocking(move || {
        ids.into_iter()
            .map(|(id, by_name)| {
                if by_name {
                    binder.record_on(&crdt_dir, &id);
                    return (id, Scanned::OnByName);
                }
                let flat = binder.flatness(&crdt_dir, &id);
                let scanned = match (binder.has_record(&crdt_dir, &id), flat) {
                    (Ok(true), Flatness::NotFlat(_) | Flatness::Unknown(_)) => Scanned::Held,
                    (Ok(false), Flatness::NotFlat(why)) => Scanned::NeverOn(why),
                    _ => Scanned::Other,
                };
                (id, scanned)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// The boot lines: what is named, each book's state (one without the binder says why,
/// once), every book the guard keeps on, every book that is not flat but was never
/// switched on (left off) (§3.2), and last the count to check after a deploy. Call after
/// `projects::boot`, so "project-backed" is decided.
pub async fn log_boot(state: &crate::AppState) {
    let book_ids = crate::projects::all_book_ids(state).await;
    println!("[binder] the binder is on for: {}", state.binder.describe());
    let spec = std::env::var(ENV).unwrap_or_default();
    let (listed, _) = parse_switch(&spec, BareList::Only);
    if state.binder.wanted() == Wanted::All && file_of(&spec).is_none() && !listed.is_all() && !listed.is_empty() {
        println!(
            "[binder] {ENV} lists {} book(s). Since P7d a list is not a limit: every project-backed \
             book has the binder. Set it to * (or `off` to switch it off).",
            listed.book_ids().count()
        );
    }
    let coverage = state.binder.coverage();
    if let Some(why) = &coverage.failed {
        eprintln!("[binder] the pre-binder backup failed this boot: {why}");
    }
    let mut with = 0;
    for (id, scanned) in scan_at_boot(state, &book_ids).await {
        match scanned {
            Scanned::OnByName => {
                with += 1;
                println!("[binder] book {id}: binder on (requires client schema {REQUIRED_SCHEMA})");
            }
            // Says `stays on: not flat` (once per re-read).
            Scanned::Held => {
                with += state.is_binder_book(&id) as usize;
            }
            Scanned::NeverOn(why) => eprintln!(
                "[binder] book {id} is not flat ({why}) but its binder was never switched on \
                 (no {}): left off, so it opens read-only (docs/phase-p7-binder.md §3.2).",
                record_key(&id)
            ),
            Scanned::Other => {}
        }
    }
    // A book that is not project-backed, or not covered, says why.
    for id in &book_ids {
        state.is_binder_book(id);
    }
    println!(
        "[binder] boot: {with} of {} book(s) have the binder; {} open read-only",
        book_ids.len(),
        book_ids.len() - with
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";

    /// Every book, whatever the variable says, unless it says `off` (P7d).
    #[test]
    fn a_list_is_not_a_limit_and_only_off_switches_off() {
        for every in ["", "*", &format!("{A}, {B}"), "of"] {
            let b = Binder::parse(every);
            assert!(b.is_named(A) && b.is_named("anything"), "{every:?}");
            assert_eq!(b.wanted(), Wanted::All);
        }
        assert!(!Binder::parse("off").is_named(A));
        let some = Binder::parse(&format!("off,{A}"));
        assert!(some.is_named(A) && !some.is_named(B));
    }

    #[test]
    fn a_list_file_is_re_read_and_missing_means_every_book() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binder.txt");
        let b = Binder::parse(&format!("@{}", path.display()));
        assert!(b.is_named(A), "missing file: as if unset");
        std::fs::write(&path, format!("off\n{A} # the canary\n")).unwrap();
        assert!(b.is_named(A) && !b.is_named(B));
        std::fs::write(&path, "off").unwrap();
        // A different length is a change even within the same mtime tick.
        assert!(!b.is_named(A));
        std::fs::write(&path, "offf").unwrap();
        assert!(b.is_named(A), "a mistake in the file is ignored too");
        std::fs::remove_file(&path).unwrap();
        assert!(b.is_named(A) && b.is_named(B));
    }

    #[test]
    fn only_a_backup_covers_a_book() {
        let b = Binder::parse(A);
        assert!(!b.is_covered(A));
        b.set_coverage(Coverage {
            backups: vec![crate::projects::backup::Marker {
                covers: vec![A.into()],
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(b.is_covered(A) && !b.is_covered(B));
    }
}
