//! The copy taken before a build with another metadata schema opens the stores.
//!
//! Opening rhypedb with a schema that has new fields records them in the store, and every
//! older build then refuses it (DEPLOY.md, "Rolling back past a schema change"): the first
//! boot of such a build is one-way. So [`prepare`], run by [`crate::boot_state`] before any
//! store is opened, first copies everything (canonical store, rhypedb, SQLite) into
//! `{backups}/pre-schema-<UTC>/`, checked and fsynced like the other boot backups. **If the
//! copy cannot be made the server does not start**: nothing has been touched yet, so the
//! build before it still opens the stores.
//!
//! Which schema a store was last opened with is a stamp in the rhypedb directory itself
//! ([`STAMP`]), not a marker beside the backups: a rhypedb directory restored from a backup
//! brings its own stamp (or none) back, so rolling forward again takes a fresh copy. A store
//! with no stamp was last opened by a build from before the stamp, and is copied.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::backup::{human, Staging};

/// Backup directories are `{PREFIX}<UTC stamp>`.
pub const PREFIX: &str = "pre-schema-";
/// The stamp's file name, in the rhypedb directory.
pub const STAMP: &str = "PLOTWEB_SCHEMA";
const TAG: &str = "[schema]";

/// What stands for this build's schema: its text without comments and spacing, hashed.
fn current() -> String {
    let text: Vec<&str> = crate::rhype::SCHEMA_SDL
        .lines()
        .map(|l| l.split("//").next().unwrap_or(l))
        .flat_map(str::split_whitespace)
        .collect();
    Sha256::digest(text.join(" ").as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `rhype_dir` holds a store: anything but its lock and the stamp.
fn holds_a_store(rhype_dir: &Path) -> Result<bool, String> {
    let rd = match std::fs::read_dir(rhype_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", rhype_dir.display())),
    };
    for entry in rd {
        let entry = entry.map_err(|e| format!("{}: {e}", rhype_dir.display()))?;
        let name = entry.file_name();
        if name != "LOCK" && name != STAMP && !crate::backup::is_lost_found(&entry, true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Record that this build's schema has the store: after it was opened, or once a copy from
/// before that exists (so an open that fails is not copied again at every restart).
pub fn stamp(rhype_dir: &Path) -> Result<(), String> {
    let path = rhype_dir.join(STAMP);
    let now = current();
    if std::fs::read_to_string(&path).is_ok_and(|s| s.trim() == now) {
        return Ok(());
    }
    let tmp = rhype_dir.join(format!("{STAMP}.tmp"));
    crate::backup::write_synced(&tmp, now.as_bytes())?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("write {}: {e}", path.display()))?;
    crate::backup::sync_dir(rhype_dir)
}

/// Before the stores open: copy them if this build's schema is not the one the store was
/// last opened with. The copy's directory, or `None` if none was due. Blocking.
pub fn prepare(
    db_url: &str,
    rhype_dir: &Path,
    crdt_dir: &Path,
    backup_root: &Path,
    reserve: u64,
) -> Result<Option<PathBuf>, String> {
    if !holds_a_store(rhype_dir)? {
        return Ok(None);
    }
    match std::fs::read_to_string(rhype_dir.join(STAMP)) {
        Ok(s) if s.trim() == current() => return Ok(None),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", rhype_dir.join(STAMP).display())),
    }
    println!("{TAG} this build's metadata schema is new to this store: copying everything before opening it");
    let started = std::time::Instant::now();
    let sqlite = crate::backup::sqlite_files(db_url);
    std::fs::create_dir_all(backup_root)
        .map_err(|e| format!("cannot create the backup directory {}: {e}", backup_root.display()))?;
    crate::backup::check_space(backup_root, crate::backup::stores_size(crdt_dir, rhype_dir, &sqlite), reserve)?;
    let staging = Staging::begin(backup_root, PREFIX, TAG)?;
    let copied = crate::backup::copy_stores(crdt_dir, rhype_dir, &sqlite, &staging.partial).and_then(|copies| {
        let manifest = serde_json::json!({
            "completed_at": crate::sync::now_stamp(),
            "why": "before a build with another metadata schema opened the stores",
            "crdt_files": copies.crdt_files,
            "rhypedb_files": copies.rhypedb_files,
            "total_bytes": copies.total_bytes(),
        });
        staging.finish(manifest.to_string().as_bytes(), None)?;
        Ok(copies)
    });
    let copies = match copied {
        Ok(c) => c,
        Err(e) => {
            staging.abandon();
            return Err(e);
        }
    };
    stamp(rhype_dir)?;
    println!(
        "{TAG} backup {} ok: crdt {} file(s) {}, rhypedb {} file(s) {}, sqlite {}; {} total in {:.1}s",
        staging.final_dir.display(),
        copies.crdt_files,
        human(copies.crdt_bytes),
        copies.rhypedb_files,
        human(copies.rhypedb_bytes),
        human(copies.sqlite_bytes),
        human(copies.total_bytes()),
        started.elapsed().as_secs_f64(),
    );
    Ok(Some(staging.final_dir.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rhype::{RhypeStore, SCHEMA_SDL};

    /// The point of the copy: once this build has opened the store the build before it
    /// cannot, but it can open the copy, and finds its rows there.
    #[tokio::test]
    async fn the_build_before_opens_the_copy_after_this_one_opened_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let (rhype, crdt, root) = (dir.path().join("rhype"), dir.path().join("crdt"), dir.path().join("backups"));
        std::fs::create_dir_all(crdt.join("book:b/g0")).unwrap();
        std::fs::write(crdt.join("book:b/g0/snapshot"), "text").unwrap();
        let old_sdl = SCHEMA_SDL.replace("    manuscript_id: String\n", "");
        {
            let old = RhypeStore::open_with(&rhype, &old_sdl).unwrap();
            old.create(
                "User.create({uuid: \"u-1\", username: \"alice\", email: \"a@e.com\", password_hash: \"h\", \
                 created_at: \"2026-01-01 00:00:00\"})",
            )
            .await
            .unwrap();
        }

        let copy = prepare("sqlite::memory:", &rhype, &crdt, &root, 0).unwrap().expect("a copy is due");
        drop(RhypeStore::open(&rhype).unwrap());
        assert!(RhypeStore::open_with(&rhype, &old_sdl).is_err(), "one-way");

        assert_eq!(std::fs::read_to_string(copy.join("crdt/book:b/g0/snapshot")).unwrap(), "text");
        let restored = dir.path().join("restored");
        crate::backup::copy_tree(&copy.join("rhypedb"), &restored).unwrap();
        // Rolled back, then forward again: the restored store has no stamp, so it is due.
        {
            let old = RhypeStore::open_with(&restored, &old_sdl).unwrap();
            assert!(old.exists("User.filter(.uuid == \"u-1\").limit(1)").await.unwrap());
        }
        assert!(prepare("sqlite::memory:", &restored, &crdt, &root, 0).unwrap().is_some());

        // The store itself is this build's now, and opens beside the stamp.
        assert!(prepare("sqlite::memory:", &rhype, &crdt, &root, 0).unwrap().is_none());
        drop(RhypeStore::open(&rhype).unwrap());
        assert!(rhype.join(STAMP).is_file());
    }

    #[test]
    fn a_new_server_has_nothing_to_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (rhype, root) = (dir.path().join("rhype"), dir.path().join("backups"));
        assert!(prepare("sqlite::memory:", &rhype, dir.path(), &root, 0).unwrap().is_none());
        std::fs::create_dir_all(&rhype).unwrap();
        std::fs::write(rhype.join("LOCK"), "").unwrap();
        assert!(prepare("sqlite::memory:", &rhype, dir.path(), &root, 0).unwrap().is_none());
        assert!(!root.exists());
    }
}
