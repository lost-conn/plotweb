//! The per-book binder switch (phase P, P7a; `docs/phase-p7-binder.md` §3.3).
//!
//! `PLOTWEB_BINDER_BOOKS=<ids>|*|@file`, parsed like `PLOTWEB_PROJECTS_BOOKS` (`@file` is
//! re-read when it changes), names the books whose binder is switched on. **Empty in
//! production** until P7c/P7d. In P7a the switch is dark: it only
//!
//! - raises the client schema such a book requires to [`REQUIRED_SCHEMA`] (4 since P7c;
//!   3 in P7a/P7b), through
//!   `client_gate::required_schema` (sync 426) and `client_gate::rest_gate` (REST writes),
//!   so a P3–P6 build, which would show a nested book as its legacy view with the nested
//!   text missing, is held behind the upgrade banner instead (§2.4);
//! - sets `Book::binder` on REST (`Some(true)`; absent otherwise), which a P7c client
//!   reads to show the binder;
//! - counts note-body edits in the dashboard card's "edited …" (decision Q5, §8), only
//!   for switched books so nothing changes for the others.
//!
//! A book is **switched** ([`crate::AppState::is_binder_book`]) only when it is named,
//! project-backed, and covered by a **pre-binder backup**: the newest recovery point
//! taken right before the rollback window can close (§3.1). [`backup`] is the P4
//! mechanism with its own marker (`{backups}/pre-binder.json`) and directories
//! (`{backups}/pre-binder-<UTC>/`): a **full** backup at the boot that finds a named book
//! no backup covers (from `crate::boot_state`, before the stores open), or a
//! canonical-store one at runtime for a book named later through the `@file` (taken
//! before the book's project lock, like P4's; best-effort, for testing). A backup that
//! fails leaves the uncovered books switched off (schema 2, no binder) for the rest of
//! the process, unless they are no longer flat (below), and is retried at the next boot.
//!
//! **Once a book is not flat its binder stays on** (§3.2, the guard): a project-backed
//! book whose project `check_legacy` refuses (nested, excluded, a `node:` body…) is a
//! binder book even if it is no longer named, or no backup covers it any more (a lost
//! marker, a failed backup), because the old panes would hide its text. It is logged
//! loudly (`[binder] book X stays on: not flat (…)`) at boot and whenever a re-read of
//! the list drops it. Only a book that could have been nested is ever checked: one named
//! now, covered by a pre-binder backup, switched on earlier in this process, or found not
//! flat by the boot scan ([`scan_at_boot`]); no other client nests a project.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use crate::cutover::Cutover;
use crate::projects::backup::{Coverage, Wanted};

/// The variable naming the switched books.
pub const ENV: &str = "PLOTWEB_BINDER_BOOKS";

/// The client schema a switched book requires (§2.4): the first with the binder (P7c,
/// [`plotweb_common::client::BINDER_SCHEMA`]). A P7b build (schema 3) writes natively but
/// has no binder, so it gets the 426 hold on such a book.
pub const REQUIRED_SCHEMA: u32 = plotweb_common::client::BINDER_SCHEMA;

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
            "Those books keep the old panes and require client schema 2 (one that is no longer flat keeps its binder: §3.2).",
            "Retried on the next boot.",
        ],
        needs: any_book,
        // A `*` backup covers the books it holds, not books created after it: each new
        // book gets a backup of its own before its binder is on (P7a review).
        bound_all: true,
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
    reserve: u64,
    /// Books already logged as named but not switched on (once each per process).
    warned: BTreeSet<String>,
    /// Books whose binder was on at some point in this process.
    was_on: BTreeSet<String>,
    /// Each checked project's flatness, at the heads it was checked at: `Some(why)` when
    /// it is not flat (the guard's cache).
    flat: BTreeMap<String, (Vec<String>, Option<String>)>,
    /// Books already logged as kept on by the guard (again after each re-read).
    held_logged: BTreeSet<String>,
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
        Self::parse("")
    }
}

impl Binder {
    /// From `PLOTWEB_BINDER_BOOKS`; unset or empty switches nothing on.
    pub fn from_env() -> Self {
        Self::parse(&std::env::var(ENV).unwrap_or_default())
    }

    /// A list (`id,id`, `*`) or `@path` to a file holding one.
    pub fn parse(spec: &str) -> Self {
        Binder {
            inner: Arc::new(RwLock::new(Inner {
                source: source_of(spec),
                coverage: Coverage::default(),
                reserve: crate::f6::DEFAULT_RESERVE,
                warned: BTreeSet::new(),
                was_on: BTreeSet::new(),
                flat: BTreeMap::new(),
                held_logged: BTreeSet::new(),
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

    /// Forget what this process saw (which books were on, the flatness cache, what was
    /// logged), as a new process would start: for tests of the boot scan.
    pub fn restart(&self) {
        if let Ok(mut inner) = self.inner.write() {
            inner.was_on.clear();
            inner.flat.clear();
            inner.warned.clear();
            inner.held_logged.clear();
        }
    }

    /// Record which pre-binder backups exist ([`crate::projects::backup::prepare_kind`]).
    pub fn set_coverage(&self, coverage: Coverage) {
        if let Ok(mut inner) = self.inner.write() {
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

    /// Whether a runtime backup should be taken for `book_id`: named, not covered, and
    /// no backup failed in this process.
    pub(crate) fn may_take_for(&self, book_id: &str) -> bool {
        self.is_named(book_id)
            && self
                .inner
                .read()
                .map(|i| !i.coverage.covers(book_id) && i.coverage.failed.is_none())
                .unwrap_or(false)
    }

    /// Take a canonical-store pre-binder backup covering what is named now (and
    /// `book_id`), unless one covers it already or one failed in this process. Blocking.
    pub fn cover_blocking(&self, book_id: &str, crdt_dir: &Path, backup_root: &Path) -> Result<(), String> {
        let check = |c: &Coverage| -> Option<Result<(), String>> {
            if c.covers(book_id) {
                return Some(Ok(()));
            }
            c.failed.as_ref().map(|why| Err(format!("the pre-binder backup failed: {why}")))
        };
        if let Some(answer) = check(&self.coverage()) {
            return answer;
        }
        let _one = self.taking.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(answer) = check(&self.coverage()) {
            return answer;
        }
        let mut wanted = self.wanted();
        if let Wanted::Books(ids) = &mut wanted
            && !ids.iter().any(|i| i == book_id)
        {
            ids.push(book_id.to_string());
        }
        let reserve = self.inner.read().map(|i| i.reserve).unwrap_or(crate::f6::DEFAULT_RESERVE);
        println!("[binder] book {book_id}: no pre-binder backup covers it: taking one of the canonical store");
        let taken = crate::projects::backup::take_runtime_kind(&backup::BINDER, backup_root, crdt_dir, &wanted, reserve);
        let Ok(mut inner) = self.inner.write() else {
            return Err("the binder state is poisoned".into());
        };
        match taken {
            Ok(marker) => {
                inner.coverage.backups.push(marker);
                Ok(())
            }
            Err(why) => {
                crate::projects::backup::log_failed_kind(&backup::BINDER, &why);
                inner.coverage.failed = Some(why.clone());
                Err(format!("the pre-binder backup failed: {why}"))
            }
        }
    }

    /// Record that `book_id`'s binder is on (so the guard keeps checking it if it is
    /// dropped from the list later in this process).
    pub(crate) fn note_on(&self, book_id: &str) {
        let known = self.inner.read().map(|i| i.was_on.contains(book_id)).unwrap_or(true);
        if !known && let Ok(mut inner) = self.inner.write() {
            inner.was_on.insert(book_id.to_string());
        }
    }

    /// Whether `book_id` could have been nested by the binder, so the guard must look
    /// at it: named, covered by a pre-binder backup, on earlier in this process, or
    /// found not flat before.
    pub(crate) fn may_be_held(&self, book_id: &str) -> bool {
        self.is_named(book_id)
            || self
                .inner
                .read()
                .map(|i| {
                    i.coverage.covers(book_id)
                        || i.was_on.contains(book_id)
                        || i.flat.get(book_id).is_some_and(|(_, why)| why.is_some())
                })
                .unwrap_or(true)
    }

    /// Why `book_id`'s project is not flat (`check_legacy`'s refusal), or `None` when it
    /// is flat or has no project. Cached by the project's heads, so a book whose project
    /// did not move is read once. A project that cannot be read counts as not flat (the
    /// safe side: the binder stays on). Blocking.
    pub fn not_flat(&self, crdt_dir: &Path, book_id: &str) -> Option<String> {
        let doc = crate::projects::doc_id(book_id);
        let heads = match crate::sync::doc_heads(crdt_dir, &doc) {
            Ok(Some(heads)) => heads,
            Ok(None) => return None,
            Err(e) => return Some(format!("its project cannot be read: {e}")),
        };
        if let Some((at, why)) = self.inner.read().ok().and_then(|i| i.flat.get(book_id).cloned())
            && at == heads
        {
            return why;
        }
        // Unlocked: a save may sweep the generation mid-read. That answer is not cached.
        let why = match crate::projects::load_blocking(crdt_dir, book_id) {
            Ok(Some((project, _))) => plotweb_crdt::project::check_legacy(&project).err().map(|r| r.to_string()),
            Ok(None) => None,
            Err(e) => return Some(format!("its project cannot be read: {e}")),
        };
        if let Ok(mut inner) = self.inner.write() {
            inner.flat.insert(book_id.to_string(), (heads, why.clone()));
        }
        why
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
                "[binder] book {book_id} stays on: not flat ({why}). {off_because}, but the old panes would \
                 hide its text (docs/phase-p7-binder.md §3.2). Restore a flat checkpoint to make it \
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
            eprintln!("[binder] book {book_id}: named for the binder, but it stays off: {why}");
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
        if let Source::File { stamp: held, list, .. } = &mut guard.source
            && *held != stamp
        {
            let text = match stamp {
                Some(_) => std::fs::read_to_string(&path).unwrap_or_default(),
                None => String::new(),
            };
            *list = parse_list(&text);
            *held = stamp;
            eprintln!("[binder] binder books from {}: {list:?}", path.display());
            // A re-read says again which books the guard keeps on.
            guard.held_logged.clear();
        }
    }
}

fn source_of(spec: &str) -> Source {
    let spec = spec.trim();
    match spec.strip_prefix('@') {
        Some(path) => Source::File {
            path: PathBuf::from(path.trim()),
            stamp: None,
            list: Cutover::parse(""),
        },
        None => Source::Inline(Cutover::parse(spec)),
    }
}

/// A list file: ids separated by commas, whitespace or lines; `#` starts a comment.
fn parse_list(text: &str) -> Cutover {
    let entries: Vec<&str> = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|e| !e.is_empty())
        .collect();
    Cutover::parse(&entries.join(","))
}

/// The guard's boot scan (§3.2): every project-backed book's flatness, so a book nested
/// by the binder in an earlier process is kept on even if nothing names or covers it now
/// (an emptied list and a lost marker). Loads each project once; later checks are cached
/// by heads.
pub async fn scan_at_boot(state: &crate::AppState, book_ids: &[String]) {
    let ids: Vec<String> = book_ids.iter().filter(|id| state.is_project_book(id)).cloned().collect();
    let binder = state.binder.clone();
    let crdt_dir = state.crdt_dir.clone();
    let _ = tokio::task::spawn_blocking(move || {
        for id in ids {
            binder.not_flat(&crdt_dir, &id);
        }
    })
    .await;
}

/// The boot lines: what is named, and each named book's state (a named book that stays
/// off says why, once), and every book the guard keeps on (§3.2). Call after
/// `projects::boot`, so "project-backed" is decided.
pub async fn log_boot(state: &crate::AppState) {
    let book_ids = crate::projects::all_book_ids(state).await;
    scan_at_boot(state, &book_ids).await;
    if state.binder.is_off() {
        println!("[binder] no books have the binder switched on ({ENV} unset)");
    } else {
        println!("[binder] binder books: {}", state.binder.describe());
    }
    let coverage = state.binder.coverage();
    if let Some(why) = &coverage.failed {
        eprintln!("[binder] the pre-binder backup failed this boot: {why}");
    }
    for id in book_ids.iter().filter(|id| state.binder.may_be_held(id.as_str())) {
        if state.is_binder_book(id) && state.binder.is_named(id) && state.binder.is_covered(id) {
            println!("[binder] book {id}: binder on (requires client schema {REQUIRED_SCHEMA})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_parses_like_the_projects_flag() {
        let b = Binder::parse("a, b");
        assert!(b.is_named("a") && b.is_named("b") && !b.is_named("c"));
        assert!(Binder::parse("*").is_named("anything"));
        assert!(Binder::parse("").is_off());
        assert!(!Binder::parse("").is_named("a"));
    }

    #[test]
    fn a_list_file_is_re_read_and_missing_means_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binder.txt");
        let b = Binder::parse(&format!("@{}", path.display()));
        assert!(!b.is_named("a"), "missing file: nothing named");
        std::fs::write(&path, "a # the canary\nb\n").unwrap();
        assert!(b.is_named("a") && b.is_named("b"));
        std::fs::write(&path, "b").unwrap();
        // A different length is a change even within the same mtime tick.
        assert!(!b.is_named("a") && b.is_named("b"));
    }

    #[test]
    fn only_a_backup_covers_a_book() {
        let b = Binder::parse("a");
        assert!(!b.is_covered("a"));
        b.set_coverage(Coverage {
            backups: vec![crate::projects::backup::Marker {
                covers: vec!["a".into()],
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(b.is_covered("a") && !b.is_covered("b"));
    }
}
