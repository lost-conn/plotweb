//! The pre-projects backup (phase P, slice P4).
//!
//! Before the server creates the first project for any book it takes one backup of what
//! a rollback-from-disaster would need, writes the marker `{backups}/pre-projects.json`,
//! and only then may [`super::ensure`] create a project. This mirrors F6's freeze
//! (`crate::f6`) and shares its code (`crate::backup`):
//!
//! - **What is copied**: the whole canonical store (`crdt/`: every `book:`, chapter and
//!   note document, `_history/` checkpoints, `_owners/`, any `_projects/` record), the
//!   rhypedb directory (`rhypedb/`: book rows, checkpoints, tokens) and the SQLite
//!   database with its WAL side files (`sqlite/`), each checked file-for-file, into
//!   `{backups}/pre-projects-<UTC>/` with a `MANIFEST.json`. Git is not copied: since F6
//!   it is a frozen archive already bundled in `pre-f6-*`, and nothing in phase P writes
//!   it (in F5 mode the mirror only writes git *from* the canonical store).
//! - **When**: in [`crate::boot_state`], before SQLite and rhypedb are opened, whenever
//!   `PLOTWEB_PROJECTS_BOOKS` is set at all (`*`, a list, or an `@file` that may name
//!   books later), so the stores are quiescent and the copy is consistent. Never at
//!   runtime: a book flagged later through the `@file` is created lazily, and the lazy
//!   path only checks the gate.
//! - **Durable before it counts**: built as `pre-projects-<UTC>.partial`, fsynced, renamed,
//!   then the marker written atomically (`crate::backup::Staging::finish`).
//!
//! # Failure keeps every book on `book:`
//!
//! If the backup is refused (no room) or fails, no marker is written and **no project is
//! created**, for any book, by anything (boot, lazy creation, a new book): every flagged
//! book stays on its `book:` document and is not gated, and the reason is logged loudly at
//! boot ([`Backup::Failed`]) and once more the first time a book is refused for it. Every
//! boot tries again.
//!
//! # Once taken, never again
//!
//! With the marker present the backup is skipped, whatever it says. An **unreadable**
//! marker still counts as taken ([`Backup::Assumed`]), as F6's does: it exists only because a
//! backup completed, and taking a second one now would copy a store that already holds
//! projects and could later be mistaken for the pre-projects state. A **lost** marker while
//! the store already holds a project (any `project:` document or `_projects/` record)
//! counts as taken too, for the same reason; neither ever un-serves a project. Both say so
//! loudly on every boot, and name the newest complete `pre-projects-*` backup, whose
//! `MANIFEST.json` can be copied over the marker to silence it.
//!
//! A brand-new book created while flagged needs the marker too. It has nothing to lose,
//! but one rule with no exceptions is easier to trust: without a backup it simply stays on
//! `book:` (live, ungated, nothing lost) until a boot that takes one.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::backup::{human, Staging};

/// The marker's file name, in the backup root.
pub const MARKER_FILE: &str = "pre-projects.json";
/// Backup directories are `{PREFIX}<UTC stamp>`.
pub const PREFIX: &str = "pre-projects-";

/// The marker: proof the backup completed, and what it holds.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Marker {
    pub completed_at: String,
    /// The backup directory.
    pub dir: String,
    pub crdt_files: usize,
    pub crdt_bytes: u64,
    pub rhypedb_files: usize,
    pub rhypedb_bytes: u64,
    pub sqlite_bytes: u64,
    pub total_bytes: u64,
    /// How many `book:` documents the copied canonical store holds (the book rows are
    /// not readable before the stores open).
    pub book_documents: usize,
    pub millis: u64,
}

/// Where the pre-projects backup stands for this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backup {
    /// Not attempted: the flag was empty at boot (nothing can be flagged later), or a
    /// test built the state without it.
    NotAttempted,
    /// The marker exists and reads (taken now, or by an earlier boot).
    Taken(Marker),
    /// Counted as taken without a readable marker (unreadable, or lost while projects
    /// already exist): never taken a second time. Why.
    Assumed(String),
    /// Refused or failed: no project may be created. Why.
    Failed(String),
}

impl Backup {
    /// `Ok` when projects may be created; otherwise why not.
    pub fn allows_creation(&self) -> Result<(), String> {
        match self {
            Backup::Taken(_) | Backup::Assumed(_) => Ok(()),
            Backup::NotAttempted => Err("no pre-projects backup was taken at boot (the flag was \
                                         empty then); restart with PLOTWEB_PROJECTS_BOOKS set"
                .into()),
            Backup::Failed(why) => Err(format!("the pre-projects backup failed: {why}")),
        }
    }
}

pub fn marker_path(backup_root: &Path) -> PathBuf {
    backup_root.join(MARKER_FILE)
}

/// Take the pre-projects backup unless it was taken before (see the module docs).
/// Blocking; meant to run before SQLite and rhypedb are opened. `reserve`: free space to
/// leave beyond the copy itself (`crate::f6::DEFAULT_RESERVE` in production).
pub fn prepare(db_url: &str, rhype_dir: &Path, crdt_dir: &Path, backup_root: &Path, reserve: u64) -> Backup {
    let marker = marker_path(backup_root);
    if marker.exists() {
        return read_marker(backup_root);
    }
    match store_has_projects(crdt_dir) {
        Ok(false) => {}
        Ok(true) => {
            let why = format!(
                "the marker {} is missing but the store already holds projects, so the \
                 pre-projects backup was taken before (or the projects predate P4); not taking \
                 a second one over them",
                marker.display()
            );
            loud(&why, newest_backup(backup_root).as_deref());
            return Backup::Assumed(why);
        }
        Err(e) => {
            let why = format!("could not tell whether the store already holds projects: {e}");
            log_failed(&why);
            return Backup::Failed(why);
        }
    }
    let started = Instant::now();
    println!("[projects] no pre-projects backup marker at {}: taking the backup", marker.display());
    match take(db_url, rhype_dir, crdt_dir, backup_root, reserve, started) {
        Ok(m) => {
            println!(
                "[projects] pre-projects backup {} ok: crdt {} file(s) {} ({} book document(s)), \
                 rhypedb {} file(s) {}, sqlite {}; {} total in {:.1}s",
                m.dir,
                m.crdt_files,
                human(m.crdt_bytes),
                m.book_documents,
                m.rhypedb_files,
                human(m.rhypedb_bytes),
                human(m.sqlite_bytes),
                human(m.total_bytes),
                m.millis as f64 / 1000.0,
            );
            Backup::Taken(m)
        }
        Err(why) => {
            log_failed(&why);
            Backup::Failed(why)
        }
    }
}

fn take(
    db_url: &str,
    rhype_dir: &Path,
    crdt_dir: &Path,
    backup_root: &Path,
    reserve: u64,
    started: Instant,
) -> Result<Marker, String> {
    std::fs::create_dir_all(backup_root)
        .map_err(|e| format!("cannot create the backup directory {}: {e}", backup_root.display()))?;
    Staging::remove_leftovers(backup_root, PREFIX, "[projects]");
    let sqlite = crate::backup::sqlite_files(db_url);
    crate::backup::check_space(backup_root, crate::backup::stores_size(crdt_dir, rhype_dir, &sqlite), reserve)?;
    let staging = Staging::begin(backup_root, PREFIX, "[projects]")?;
    let filled = (|| {
        let copies = crate::backup::copy_stores(crdt_dir, rhype_dir, &sqlite, &staging.partial)?;
        let book_documents = crate::sync::store_list(&staging.partial.join("crdt"), "book:")
            .map(|keys| {
                keys.iter()
                    .filter_map(|k| k.split('/').next())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
            })
            .unwrap_or(0);
        let marker = Marker {
            completed_at: crate::sync::now_stamp(),
            dir: staging.final_dir.display().to_string(),
            crdt_files: copies.crdt_files,
            crdt_bytes: copies.crdt_bytes,
            rhypedb_files: copies.rhypedb_files,
            rhypedb_bytes: copies.rhypedb_bytes,
            sqlite_bytes: copies.sqlite_bytes,
            total_bytes: copies.total_bytes(),
            book_documents,
            millis: started.elapsed().as_millis() as u64,
        };
        let summary = serde_json::to_vec_pretty(&marker).map_err(|e| format!("encode summary: {e}"))?;
        staging.finish(&summary, Some(MARKER_FILE))?;
        Ok(marker)
    })();
    if filled.is_err() {
        staging.abandon();
    }
    filled.map_err(|e: String| format!("backup failed (the incomplete copy was removed): {e}"))
}

/// Whether the canonical store holds any project document or project record.
fn store_has_projects(crdt_dir: &Path) -> Result<bool, String> {
    if !crdt_dir.exists() {
        return Ok(false);
    }
    let docs = crate::sync::store_list(crdt_dir, "project:").map_err(|e| e.to_string())?;
    let records = crate::sync::store_list(crdt_dir, "_projects/").map_err(|e| e.to_string())?;
    Ok(!docs.is_empty() || !records.is_empty())
}

/// The marker as recorded; unreadable still counts as taken (see the module docs).
pub fn read_marker(backup_root: &Path) -> Backup {
    let path = marker_path(backup_root);
    let parsed = std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice::<Marker>(&b).map_err(|e| e.to_string()));
    match parsed {
        Ok(m) => {
            println!(
                "[projects] pre-projects backup already taken ({}, {}); skipping",
                m.dir, m.completed_at
            );
            if m.dir.is_empty() || !Path::new(&m.dir).is_dir() {
                eprintln!(
                    "[projects] ****** THE PRE-PROJECTS BACKUP DIRECTORY {:?} DOES NOT EXIST: there is \
                     no pre-projects backup to restore from. Projects are still created and served \
                     (the marker says one was taken); restore it from elsewhere. ******",
                    m.dir
                );
            }
            Backup::Taken(m)
        }
        Err(e) => {
            let why = format!("the marker {} is unreadable ({e}); it still counts as taken", path.display());
            loud(&why, newest_backup(backup_root).as_deref());
            Backup::Assumed(why)
        }
    }
}

/// The newest complete `pre-projects-*` backup directory, if any.
fn newest_backup(backup_root: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(backup_root)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            name.starts_with(PREFIX) && !name.ends_with(".partial") && p.join("MANIFEST.json").is_file()
        })
        .collect();
    dirs.sort();
    dirs.pop()
}

fn loud(why: &str, newest: Option<&Path>) {
    eprintln!("[projects] ************************************************************");
    eprintln!("[projects] PRE-PROJECTS BACKUP MARKER: {why}.");
    eprintln!("[projects] No second backup is taken and projects stay served.");
    match newest {
        Some(dir) => eprintln!(
            "[projects] The newest complete backup is {}; copy its MANIFEST.json over the marker \
             to silence this.",
            dir.display()
        ),
        None => eprintln!("[projects] No complete pre-projects-* backup was found either: find out what happened to it."),
    }
    eprintln!("[projects] ************************************************************");
}

fn log_failed(why: &str) {
    eprintln!("[projects] ************************************************************");
    eprintln!("[projects] NO PROJECT WILL BE CREATED: the pre-projects backup did not complete: {why}");
    eprintln!("[projects] Every flagged book stays on its book: document and is not gated.");
    eprintln!("[projects] Retried on every boot until a backup and marker are written.");
    eprintln!("[projects] ************************************************************");
}
