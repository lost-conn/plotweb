//! Stop writing git (phase F, slice F6).
//!
//! Until F6 every book's git repository is a live mirror of the canonical store. F6
//! freezes them: from the first boot that completes the steps below, the server never
//! writes a repository again, and git is a read-only archive behind the version
//! history's "before <date>" divider (F5) and pinned links made before F4.
//!
//! # The one-time transition, at boot, before anything else opens
//!
//! [`prepare`] runs inside [`crate::boot_state`] before SQLite or rhypedb are opened and
//! before any background pass starts, so nothing writes any store while it works:
//!
//! 1. **Every book must have a canonical copy.** For each repository under `DATA_DIR`,
//!    the `book:` document and the body of every chapter and note it lists must exist in
//!    the canonical store and be readable. A missing one is created from git, but only
//!    where the store holds none ([`crate::backfill::backfill_absent`]); an unreadable
//!    one, or one git's copy cannot be projected into, stops the transition.
//! 2. **Back everything up**, after checking there is room: a `git bundle` of every
//!    repository (written and verified in-process, see `plotweb_git::bundle`, and with
//!    `git bundle verify` too when a `git` binary is installed), and copies of the
//!    canonical store, the rhypedb directory and the SQLite database. The copies are
//!    consistent because nothing has opened those stores yet.
//! 3. **Tag** each repository `pre-f6` at the commit just bundled: the last git write.
//! 4. **Write the marker** (`{backups}/pre-f6.json`, a summary of all of it) and log
//!    `[f6] backup … ok`.
//!
//! The backup is built in `pre-f6-<timestamp>.partial` and renamed only once complete,
//! so a crash leaves a `.partial` the next attempt removes, never something that looks
//! like a finished backup.
//!
//! # F6 mode or F5 mode
//!
//! The marker is the switch. With it, the server runs frozen ([`Storage::frozen`]):
//! the mirror never runs, no route writes git, every book is cut over whatever
//! `PLOTWEB_CUTOVER_BOOKS` says, and nothing falls back to git for live content. If
//! any step above fails — no room, a bundle that does not verify, a book without a
//! readable canonical copy — there is no marker and the server **stays in F5 mode**:
//! mirror running, git written, exactly as before, with the reason logged loudly on
//! every boot until it is fixed. A failed backup therefore never leaves the canonical
//! store as the only copy. With the marker present the backup is skipped.
//!
//! Deleting the marker makes the next boot take a fresh backup (of a frozen git and a
//! current canonical store) and re-tag; it does not bring git back. Only running an F5
//! build does that — see `docs/phase-f-retire-git.md` ("Rollback").

use std::path::{Path, PathBuf};
use std::time::Instant;

use plotweb_crdt::BodyKind;
use plotweb_git::BookStore;
use serde::{Deserialize, Serialize};

/// The tag every repository gets at the moment it is frozen.
pub const TAG: &str = "pre-f6";
/// The marker's file name, in the backup root.
pub const MARKER_FILE: &str = "pre-f6.json";
/// Headroom kept free on the backup volume beyond the backup's own estimated size.
pub const DEFAULT_RESERVE: u64 = 64 * 1024 * 1024;

// ── Where git stands, for the running server ────────────────────────────────────────

/// Whether git is still written (F5) or frozen (F6), and where deleted books' repositories
/// are moved to. Decided once at boot and carried in [`crate::AppState`].
#[derive(Clone, Debug)]
pub struct Storage {
    frozen: bool,
    archive_root: PathBuf,
}

impl Storage {
    /// F5: git is a live mirror, written by the routes and the mirror pass.
    pub fn mirror(archive_root: PathBuf) -> Self {
        Storage {
            frozen: false,
            archive_root,
        }
    }

    /// F6: git is a frozen archive. Nothing writes it.
    pub fn frozen(archive_root: PathBuf) -> Self {
        Storage {
            frozen: true,
            archive_root,
        }
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// The backup root: backups, the marker, and `deleted-books/`.
    pub fn archive_root(&self) -> &Path {
        &self.archive_root
    }
}

/// `{dirname(DATA_DIR)}/backups` — `/data/backups` in production — unless
/// `PLOTWEB_BACKUP_DIR` names another directory.
pub fn default_backup_root(data_dir: &Path) -> PathBuf {
    if let Ok(dir) = std::env::var("PLOTWEB_BACKUP_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    match data_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("backups"),
        _ => PathBuf::from("backups"),
    }
}

pub fn marker_path(backup_root: &Path) -> PathBuf {
    backup_root.join(MARKER_FILE)
}

/// Whether the F6 transition has completed for this data (the marker exists). What the
/// command-line tools check before doing anything that writes git or rebuilds from it.
pub fn is_frozen_on_disk(data_dir: &Path) -> bool {
    marker_path(&default_backup_root(data_dir)).exists()
}

// ── The transition ──────────────────────────────────────────────────────────────────

/// Knobs for [`prepare`]. Production uses [`Options::from_env`].
#[derive(Clone, Debug)]
pub struct Options {
    pub backup_root: PathBuf,
    /// Free space to leave on the backup volume beyond the backup itself.
    pub reserve_bytes: u64,
    /// `false` (`PLOTWEB_F6=off`) keeps F5 mode without attempting the transition. It
    /// cannot undo a transition that has already happened.
    pub enabled: bool,
}

impl Options {
    pub fn new(backup_root: PathBuf) -> Self {
        Options {
            backup_root,
            reserve_bytes: DEFAULT_RESERVE,
            enabled: true,
        }
    }

    pub fn from_env(data_dir: &Path) -> Self {
        let enabled = !matches!(
            std::env::var("PLOTWEB_F6").map(|v| v.trim().to_ascii_lowercase()).as_deref(),
            Ok("off") | Ok("0") | Ok("false") | Ok("no")
        );
        Options {
            enabled,
            ..Options::new(default_backup_root(data_dir))
        }
    }
}

/// What [`prepare`] decided.
#[derive(Debug)]
pub enum Decision {
    /// Git is frozen: the marker exists (now or from an earlier boot).
    Frozen(Marker),
    /// Stay in F5 mode, for this reason.
    Mirror(String),
}

/// The marker: proof the backup completed, and what it holds.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Marker {
    pub completed_at: String,
    /// The backup directory.
    pub dir: String,
    pub books: usize,
    pub repositories: usize,
    pub bundles: usize,
    pub bundle_bytes: u64,
    pub crdt_files: usize,
    pub crdt_bytes: u64,
    pub rhypedb_files: usize,
    pub rhypedb_bytes: u64,
    pub sqlite_bytes: u64,
    pub total_bytes: u64,
    /// Documents given their first canonical copy from git just before the backup.
    pub backfilled: Vec<String>,
    /// `{repository (relative to DATA_DIR) → commit tagged pre-f6}`.
    pub tagged: std::collections::BTreeMap<String, String>,
    /// How the bundles were verified.
    pub verified_with: String,
    pub seconds: f64,
}

/// Decide F5 or F6 for this boot, doing the one-time transition if it has not happened.
/// Must run before SQLite and rhypedb are opened (see the module docs).
pub async fn prepare(
    db_url: &str,
    data_dir: &Path,
    rhype_dir: &Path,
    crdt_dir: &Path,
    opts: &Options,
) -> Decision {
    let marker = marker_path(&opts.backup_root);
    if marker.exists() {
        let parsed = std::fs::read(&marker)
            .ok()
            .and_then(|b| serde_json::from_slice::<Marker>(&b).ok());
        return match parsed {
            Some(m) => {
                println!(
                    "[f6] backup already taken ({}, {}); skipping. Git is a read-only archive.",
                    m.dir, m.completed_at
                );
                Decision::Frozen(m)
            }
            None => {
                eprintln!(
                    "[f6] {} exists but cannot be read; treating the backup as taken. \
                     Git is a read-only archive.",
                    marker.display()
                );
                Decision::Frozen(Marker::default())
            }
        };
    }
    if !opts.enabled {
        return Decision::Mirror("PLOTWEB_F6=off: the transition was not attempted".into());
    }

    let started = Instant::now();
    println!("[f6] no backup marker at {}: starting the one-time transition", marker.display());

    let coverage = match ensure_canonical(data_dir, crdt_dir).await {
        Ok(c) => c,
        Err(reason) => return Decision::Mirror(reason),
    };
    println!(
        "[f6] {} book(s) have a canonical copy ({} document(s) created from git just now, \
         {} listed body/bodies not on the server yet)",
        coverage.books,
        coverage.backfilled.len(),
        coverage.absent_everywhere
    );

    let sqlite = sqlite_files(db_url);
    let job = BackupJob {
        data_dir: data_dir.to_path_buf(),
        rhype_dir: rhype_dir.to_path_buf(),
        crdt_dir: crdt_dir.to_path_buf(),
        sqlite,
        backup_root: opts.backup_root.clone(),
        reserve: opts.reserve_bytes,
        books: coverage.books,
        backfilled: coverage.backfilled,
        started,
    };
    match tokio::task::spawn_blocking(move || job.run()).await {
        Ok(Ok(m)) => {
            println!(
                "[f6] backup {} ok: {} book(s), {} bundle(s) verified ({}), crdt {} file(s) {}, \
                 rhypedb {} file(s) {}, sqlite {}; {} total in {:.1}s; {} repositories tagged {TAG}",
                m.dir,
                m.books,
                m.bundles,
                m.verified_with,
                m.crdt_files,
                human(m.crdt_bytes),
                m.rhypedb_files,
                human(m.rhypedb_bytes),
                human(m.sqlite_bytes),
                human(m.total_bytes),
                m.seconds,
                m.tagged.len(),
            );
            Decision::Frozen(m)
        }
        Ok(Err(reason)) => Decision::Mirror(reason),
        Err(e) => Decision::Mirror(format!("the backup worker panicked: {e}")),
    }
}

/// The loud half of staying in F5 mode. Printed on every boot that stays there.
pub fn log_staying_in_f5(reason: &str) {
    eprintln!("[f6] ************************************************************");
    eprintln!("[f6] NOT STOPPING GIT WRITES. Staying in F5 mode: the mirror runs and");
    eprintln!("[f6] every write still reaches git, so nothing is left unprotected.");
    eprintln!("[f6] Why: {reason}");
    eprintln!("[f6] Fix that and restart; the transition is retried on every boot.");
    eprintln!("[f6] ************************************************************");
}

// ── Step 1: every book has a canonical copy ─────────────────────────────────────────

#[derive(Debug, Default)]
pub struct Coverage {
    pub books: usize,
    pub backfilled: Vec<String>,
    /// Bodies the canonical structure lists that neither git nor the store holds: a
    /// chapter created on a device whose body has not synced yet. Not a failure: git
    /// has nothing to add, and the device still holds it.
    pub absent_everywhere: usize,
}

/// Book ids under `DATA_DIR`: each subdirectory with a `manuscript/book.json`.
pub fn repo_book_ids(data_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(data_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("manuscript").join("book.json").is_file())
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Prove every book has a readable canonical copy, creating any missing document from
/// git first. `Err` names every document that stops the transition.
pub async fn ensure_canonical(data_dir: &Path, crdt_dir: &Path) -> Result<Coverage, String> {
    let books = BookStore::new(data_dir.to_path_buf());
    let mut coverage = Coverage::default();
    let mut problems: Vec<String> = Vec::new();

    for book_id in repo_book_ids(data_dir) {
        coverage.books += 1;
        let book_doc = format!("book:{book_id}");
        let chapters = books.list_chapters(&book_id).await.unwrap_or_default();
        let (notes, tree) = books.list_notes(&book_id).await.unwrap_or_default();

        // The structure first: it decides which bodies the book has.
        let mut snapshot = crate::sync::canonical_snapshot(crdt_dir, &book_doc)
            .map_err(|e| format!("{book_doc}: store read failed: {e}"))?;
        if snapshot.is_none() {
            match books.get_book(&book_id).await {
                Ok(git) => {
                    let input = crate::structure::structure_input(&git, &chapters, &notes, &tree);
                    let (src, project) = crate::backfill::book_source(&input);
                    match crate::backfill::backfill_absent(crdt_dir, &book_doc, "book", &src, project) {
                        Ok(true) => coverage.backfilled.push(book_doc.clone()),
                        Ok(false) => {}
                        Err(e) => problems.push(e),
                    }
                }
                Err(e) => problems.push(format!("{book_doc}: no canonical copy, and git's is unreadable: {e}")),
            }
            snapshot = crate::sync::canonical_snapshot(crdt_dir, &book_doc)
                .map_err(|e| format!("{book_doc}: store read failed: {e}"))?;
        }
        let Some(bytes) = snapshot else {
            if !problems.iter().any(|p| p.starts_with(&book_doc)) {
                problems.push(format!("{book_doc}: no canonical copy"));
            }
            continue;
        };
        let structure = match plotweb_crdt::materialize_book_structure(&bytes) {
            Ok(s) => s,
            Err(e) => {
                problems.push(format!("{book_doc}: canonical copy unreadable: {e}"));
                continue;
            }
        };

        let mut bodies: Vec<(String, &'static str, BodyKind, Option<String>)> = Vec::new();
        for (id, _) in &structure.chapters {
            let git = chapters.iter().find(|c| &c.id == id).map(|c| c.content.clone());
            bodies.push((format!("chapter:{id}"), "chapter", BodyKind::Chapter, git));
        }
        for id in structure.note_titles.keys() {
            let git = notes.iter().find(|n| &n.id == id).map(|n| n.content.clone());
            bodies.push((format!("note:{id}"), "note", BodyKind::Note, git));
        }
        for (doc_id, doc_type, kind, git) in bodies {
            match crate::sync::canonical_snapshot(crdt_dir, &doc_id) {
                Ok(Some(bytes)) => {
                    if let Err(e) = plotweb_crdt::materialize_body(&bytes) {
                        problems.push(format!("{doc_id}: canonical copy unreadable: {e}"));
                    }
                }
                Ok(None) => match git {
                    Some(content) => {
                        let project = plotweb_crdt::project_body(&content, kind);
                        match crate::backfill::backfill_absent(crdt_dir, &doc_id, doc_type, &content, project) {
                            Ok(true) => coverage.backfilled.push(doc_id),
                            Ok(false) => {}
                            Err(e) => problems.push(e),
                        }
                    }
                    None => coverage.absent_everywhere += 1,
                },
                Err(e) => problems.push(format!("{doc_id}: store read failed: {e}")),
            }
        }
    }

    for doc in &coverage.backfilled {
        println!("[f6] {doc}: had no canonical copy; created from git");
    }
    if problems.is_empty() {
        Ok(coverage)
    } else {
        for p in &problems {
            eprintln!("[f6] {p}");
        }
        Err(format!(
            "{} document(s) have no usable canonical copy, so git is still the only copy of \
             them: {}",
            problems.len(),
            problems.join("; ")
        ))
    }
}

// ── Step 2–4: backup, tag, marker ───────────────────────────────────────────────────

struct BackupJob {
    data_dir: PathBuf,
    rhype_dir: PathBuf,
    crdt_dir: PathBuf,
    sqlite: Vec<PathBuf>,
    backup_root: PathBuf,
    reserve: u64,
    books: usize,
    backfilled: Vec<String>,
    started: Instant,
}

/// The SQLite database file(s) behind `db_url` that exist: the database and its WAL /
/// shared-memory / journal side files. Empty for an in-memory database.
pub fn sqlite_files(db_url: &str) -> Vec<PathBuf> {
    let rest = db_url
        .strip_prefix("sqlite://")
        .or_else(|| db_url.strip_prefix("sqlite:"))
        .unwrap_or(db_url);
    let path = rest.split('?').next().unwrap_or(rest);
    if path.is_empty() || path.starts_with(":memory:") {
        return Vec::new();
    }
    let base = PathBuf::from(path);
    let mut out = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let p = PathBuf::from(format!("{}{suffix}", base.display()));
        if p.is_file() {
            out.push(p);
        }
    }
    out
}

/// Every git repository under `DATA_DIR`, as `(path relative to DATA_DIR, absolute path)`:
/// a book's `manuscript/` and `notes/`, or a book directory that is itself one.
fn repositories(data_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(data_dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for (sub, path) in [
            (name.clone(), dir.clone()),
            (format!("{name}/manuscript"), dir.join("manuscript")),
            (format!("{name}/notes"), dir.join("notes")),
        ] {
            if plotweb_git::bundle::is_repo(&path) {
                out.push((sub, path));
            }
        }
    }
    out
}

impl BackupJob {
    fn run(self) -> Result<Marker, String> {
        std::fs::create_dir_all(&self.backup_root).map_err(|e| {
            format!("cannot create the backup directory {}: {e}", self.backup_root.display())
        })?;
        // Leftovers of an attempt that died half way are our own incomplete copies.
        if let Ok(rd) = std::fs::read_dir(&self.backup_root) {
            for entry in rd.filter_map(|e| e.ok()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("pre-f6-") && name.ends_with(".partial") {
                    println!("[f6] removing an incomplete earlier attempt: {name}");
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }

        let repos = repositories(&self.data_dir);
        let git_bytes: u64 = repos.iter().map(|(_, p)| tree_size(&p.join(".git")).1).sum();
        let (_, crdt_est) = tree_size(&self.crdt_dir);
        let (_, rhype_est) = tree_size(&self.rhype_dir);
        let sqlite_est: u64 = self.sqlite.iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum();
        let estimate = git_bytes + crdt_est + rhype_est + sqlite_est;
        let need = estimate.saturating_add(estimate / 5).saturating_add(self.reserve);
        let available = fs2::available_space(&self.backup_root)
            .map_err(|e| format!("cannot read free space on {}: {e}", self.backup_root.display()))?;
        if available < need {
            return Err(format!(
                "not enough free space for the backup on {}: it needs about {} (estimate {} + 20% + \
                 {} reserve) and {} is free",
                self.backup_root.display(),
                human(need),
                human(estimate),
                human(self.reserve),
                human(available)
            ));
        }

        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let final_dir = self.backup_root.join(format!("pre-f6-{stamp}"));
        let partial = self.backup_root.join(format!("pre-f6-{stamp}.partial"));
        std::fs::create_dir_all(&partial)
            .map_err(|e| format!("cannot create {}: {e}", partial.display()))?;

        match self.fill(&partial, &final_dir, &repos) {
            Ok(marker) => Ok(marker),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&partial);
                Err(format!("backup failed (nothing was frozen; the incomplete copy was removed): {e}"))
            }
        }
    }

    fn fill(&self, partial: &Path, final_dir: &Path, repos: &[(String, PathBuf)]) -> Result<Marker, String> {
        let git_cli = git_binary();
        let mut marker = Marker {
            books: self.books,
            repositories: repos.len(),
            backfilled: self.backfilled.clone(),
            verified_with: match &git_cli {
                Some(_) => "in-process index + full walk, and git bundle verify".into(),
                None => "in-process index + full walk (no git binary installed)".into(),
            },
            ..Marker::default()
        };

        // Bundles, each verified before the next.
        let mut heads: Vec<(String, PathBuf, String)> = Vec::new();
        for (rel, repo) in repos {
            let out_dir = partial.join("git").join(rel.split('/').next().unwrap_or(rel));
            std::fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
            let file = out_dir.join(format!(
                "{}.bundle",
                rel.split_once('/').map(|(_, s)| s).unwrap_or("repo")
            ));
            let made = plotweb_git::bundle::create_bundle(repo, &file)
                .map_err(|e| format!("bundle of {rel}: {e}"))?;
            let Some(made) = made else {
                println!("[f6] {rel}: no refs, nothing to bundle");
                continue;
            };
            let checked = plotweb_git::bundle::verify_bundle(&file, partial)
                .map_err(|e| format!("bundle of {rel} does not verify: {e}"))?;
            if checked.refs != made.refs {
                return Err(format!("bundle of {rel}: the refs read back differ from those written"));
            }
            if let Some(git) = &git_cli {
                let out = std::process::Command::new(git)
                    .arg("bundle")
                    .arg("verify")
                    .arg("-q")
                    .arg(&file)
                    .current_dir(repo)
                    .output()
                    .map_err(|e| format!("git bundle verify {rel}: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "git bundle verify {rel}: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
            }
            let head = made
                .refs
                .iter()
                .find(|(n, _)| n == "HEAD")
                .map(|(_, oid)| oid.clone())
                .unwrap_or_default();
            marker.bundles += 1;
            marker.bundle_bytes += made.bytes;
            heads.push((rel.clone(), repo.clone(), head));
        }

        // Copies of the stores, checked file-for-file afterwards.
        let (files, bytes) = copy_tree(&self.crdt_dir, &partial.join("crdt"))?;
        check_copy(&self.crdt_dir, &partial.join("crdt"), files, bytes)?;
        marker.crdt_files = files;
        marker.crdt_bytes = bytes;
        let (files, bytes) = copy_tree(&self.rhype_dir, &partial.join("rhypedb"))?;
        check_copy(&self.rhype_dir, &partial.join("rhypedb"), files, bytes)?;
        marker.rhypedb_files = files;
        marker.rhypedb_bytes = bytes;
        if !self.sqlite.is_empty() {
            let dir = partial.join("sqlite");
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            for src in &self.sqlite {
                let name = src.file_name().ok_or_else(|| format!("{}: no file name", src.display()))?;
                let n = std::fs::copy(src, dir.join(name)).map_err(|e| format!("copy {}: {e}", src.display()))?;
                if n != src.metadata().map(|m| m.len()).unwrap_or(u64::MAX) {
                    return Err(format!("copy of {} is short", src.display()));
                }
                marker.sqlite_bytes += n;
            }
        }
        marker.total_bytes = marker.bundle_bytes + marker.crdt_bytes + marker.rhypedb_bytes + marker.sqlite_bytes;

        // The tag: the last write git ever gets. Each must name the commit just bundled.
        for (rel, repo, head) in &heads {
            if head.is_empty() {
                continue;
            }
            let tagged = plotweb_git::bundle::tag_head(repo, TAG).map_err(|e| format!("tag {rel}: {e}"))?;
            if &tagged != head {
                return Err(format!("{rel} moved while it was being backed up ({head} → {tagged})"));
            }
            marker.tagged.insert(rel.clone(), tagged);
        }

        marker.completed_at = crate::sync::now_stamp();
        marker.dir = final_dir.display().to_string();
        marker.seconds = self.started.elapsed().as_secs_f64();
        let summary = serde_json::to_vec_pretty(&marker).map_err(|e| format!("encode summary: {e}"))?;
        write_synced(&partial.join("MANIFEST.json"), &summary)?;
        std::fs::rename(partial, final_dir)
            .map_err(|e| format!("rename {} → {}: {e}", partial.display(), final_dir.display()))?;

        // The marker last, atomically: it is what switches git off.
        let marker_file = marker_path(&self.backup_root);
        let tmp = self.backup_root.join(format!(".{MARKER_FILE}.tmp"));
        write_synced(&tmp, &summary)?;
        std::fs::rename(&tmp, &marker_file)
            .map_err(|e| format!("write {}: {e}", marker_file.display()))?;
        if let Ok(dir) = std::fs::File::open(&self.backup_root) {
            let _ = dir.sync_all();
        }
        Ok(marker)
    }
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    f.sync_all().map_err(|e| format!("{}: {e}", path.display()))
}

/// `(files, bytes)` under `dir`, recursively. Missing → `(0, 0)`.
pub fn tree_size(dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for entry in rd.filter_map(|e| e.ok()) {
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

/// Copy `src` into `dst` recursively (regular files and directories; a symlink is
/// recreated as one). A missing `src` copies nothing.
fn copy_tree(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    if !src.exists() {
        return Ok((0, 0));
    }
    std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let mut files = 0;
    let mut bytes = 0;
    let rd = std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("{}: {e}", src.display()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = from.symlink_metadata().map_err(|e| format!("{}: {e}", from.display()))?;
        if meta.is_dir() {
            let (f, b) = copy_tree(&from, &to)?;
            files += f;
            bytes += b;
        } else if meta.is_file() {
            let n = std::fs::copy(&from, &to).map_err(|e| format!("copy {}: {e}", from.display()))?;
            files += 1;
            bytes += n;
        } else if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&from).map_err(|e| format!("{}: {e}", from.display()))?;
                std::os::unix::fs::symlink(target, &to).map_err(|e| format!("{}: {e}", to.display()))?;
            }
        }
    }
    Ok((files, bytes))
}

fn check_copy(src: &Path, dst: &Path, files: usize, bytes: u64) -> Result<(), String> {
    let (sf, sb) = tree_size(src);
    let (df, db) = tree_size(dst);
    if (sf, sb) != (df, db) || (df, db) != (files, bytes) {
        return Err(format!(
            "copy of {} is incomplete: {sf} file(s) / {sb} bytes there, {df} / {db} in the copy",
            src.display()
        ));
    }
    Ok(())
}

/// A `git` executable, if one is installed. The runtime clears `PATH`, so the usual
/// locations are tried as well.
fn git_binary() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("git")).collect())
        .unwrap_or_default();
    candidates.extend(["/usr/bin/git", "/usr/local/bin/git", "/bin/git"].map(PathBuf::from));
    candidates.into_iter().find(|p| p.is_file())
}

/// `12.3 MB`.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

// ── Deleting a book without destroying its repository ────────────────────────────────

/// Move a deleted book's directory under `DATA_DIR` (its repositories and images) to
/// `{backups}/deleted-books/{book_id}-{timestamp}`. Git history is never destroyed:
/// the move takes it out of `DATA_DIR`, so nothing lists the book again, and keeps it
/// on the same volume. `Ok(None)` when the book had no directory (created after F6
/// and never given an image). A failed move leaves the directory where it was.
pub fn archive_book_dir(data_dir: &Path, archive_root: &Path, book_id: &str) -> Result<Option<PathBuf>, String> {
    if uuid::Uuid::parse_str(book_id).is_err() {
        return Err(format!("{book_id}: not a book id"));
    }
    let dir = data_dir.join(book_id);
    if !dir.exists() {
        return Ok(None);
    }
    let parent = archive_root.join("deleted-books");
    std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let dest = parent.join(format!("{book_id}-{stamp}"));
    std::fs::rename(&dir, &dest).map_err(|e| format!("move {} → {}: {e}", dir.display(), dest.display()))?;
    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_urls_name_their_files() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.db");
        std::fs::write(&db, b"x").unwrap();
        std::fs::write(dir.path().join("p.db-wal"), b"y").unwrap();
        let url = format!("sqlite:{}?mode=rwc", db.display());
        assert_eq!(sqlite_files(&url).len(), 2);
        assert!(sqlite_files("sqlite::memory:").is_empty());
    }

    #[test]
    fn the_backup_root_sits_beside_data_dir() {
        if std::env::var("PLOTWEB_BACKUP_DIR").is_ok() {
            return;
        }
        assert_eq!(default_backup_root(Path::new("/data/books")), PathBuf::from("/data/backups"));
        assert_eq!(default_backup_root(Path::new("books")), PathBuf::from("backups"));
    }
}
