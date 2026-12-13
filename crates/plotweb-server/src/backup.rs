//! Durable on-disk copies, shared by the one-time backups (phase F's F6 freeze, phase P's
//! pre-projects backup) and the per-book archives (deleted books, project catch-ups).
//!
//! Everything here is plain files: copy a tree, check the copy file-for-file, fsync it,
//! and write a small summary atomically. A backup is built in `<name>.partial` and
//! renamed only once complete ([`Staging`]), so a crash leaves a `.partial` the next
//! attempt removes, never something that looks like a finished backup; the marker that
//! vouches for it is written last, atomically, after everything it names is on disk.

use std::path::{Path, PathBuf};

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

pub fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    f.sync_all().map_err(|e| format!("{}: {e}", path.display()))
}

/// fsync a directory, so the entries created or renamed in it survive a crash.
pub fn sync_dir(dir: &Path) -> Result<(), String> {
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("fsync {}: {e}", dir.display()))
}

/// fsync every regular file and directory under `root` (and `root` itself): the
/// backup must be on disk before the marker that relies on it is (phase F, F6).
/// Symlinks are not followed. A missing `root` is nothing to sync.
pub fn sync_tree(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for entry in rd {
            let entry = entry.map_err(|e| format!("{}: {e}", d.display()))?;
            let path = entry.path();
            let meta = path.symlink_metadata().map_err(|e| format!("{}: {e}", path.display()))?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                std::fs::File::open(&path)
                    .and_then(|f| f.sync_all())
                    .map_err(|e| format!("fsync {}: {e}", path.display()))?;
            }
        }
        dirs.push(d);
    }
    // Deepest first, so each directory is synced after the entries in it.
    for d in dirs.iter().rev() {
        sync_dir(d)?;
    }
    Ok(())
}

/// The file system's own directory at the root of an ext volume, often readable by root
/// only: never data, and never copied (one would fail every backup of a store that is a
/// volume of its own). Only a **directory** of exactly this name **at the root** of what
/// is copied ([`is_lost_found`]): anything else so named is data like any other.
pub const LOST_FOUND: &str = "lost+found";

/// Whether `entry`, found directly in the root being copied (`at_root`), is the volume's
/// [`LOST_FOUND`] directory.
pub(crate) fn is_lost_found(entry: &std::fs::DirEntry, at_root: bool) -> bool {
    at_root
        && entry.file_name() == LOST_FOUND
        && entry.path().symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// `(files, bytes)` under `dir`, recursively. Missing → `(0, 0)`. Counts what
/// [`copy_tree`] copies.
pub fn tree_size(dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![(dir.to_path_buf(), true)];
    while let Some((d, at_root)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for entry in rd.filter_map(|e| e.ok()).filter(|e| !is_lost_found(e, at_root)) {
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            if meta.is_dir() {
                stack.push((entry.path(), false));
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

/// Copy `src` into `dst` recursively (regular files and directories; a symlink is
/// recreated as one). A missing `src` copies nothing; its root's [`LOST_FOUND`] is left
/// out.
pub fn copy_tree(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    copy_tree_from(src, dst, true)
}

fn copy_tree_from(src: &Path, dst: &Path, at_root: bool) -> Result<(usize, u64), String> {
    if !src.exists() {
        return Ok((0, 0));
    }
    std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let mut files = 0;
    let mut bytes = 0;
    let rd = std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("{}: {e}", src.display()))?;
        if is_lost_found(&entry, at_root) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = from.symlink_metadata().map_err(|e| format!("{}: {e}", from.display()))?;
        if meta.is_dir() {
            let (f, b) = copy_tree_from(&from, &to, false)?;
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

pub fn check_copy(src: &Path, dst: &Path, files: usize, bytes: u64) -> Result<(), String> {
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


/// Fail unless `root`'s volume has room for a copy of about `estimate` bytes, plus 20%,
/// plus `reserve` left free afterwards.
pub fn check_space(root: &Path, estimate: u64, reserve: u64) -> Result<(), String> {
    let need = estimate.saturating_add(estimate / 5).saturating_add(reserve);
    let available = fs2::available_space(root)
        .map_err(|e| format!("cannot read free space on {}: {e}", root.display()))?;
    if available < need {
        return Err(format!(
            "not enough free space for the backup on {}: it needs about {} (estimate {} + 20% + \
             {} reserve) and {} is free",
            root.display(),
            human(need),
            human(estimate),
            human(reserve),
            human(available)
        ));
    }
    Ok(())
}

/// A backup directory being built: `{root}/{name}.partial` until [`Staging::finish`]
/// renames it to `{root}/{name}`.
pub struct Staging {
    pub root: PathBuf,
    pub partial: PathBuf,
    pub final_dir: PathBuf,
}

impl Staging {
    /// Create `root` if need be, remove every `{prefix}*.partial` an earlier attempt
    /// left (our own incomplete copies), and start `{prefix}{UTC stamp}` (with `-2`,
    /// `-3`… if that name is taken). `tag` prefixes the log line.
    pub fn begin(root: &Path, prefix: &str, tag: &str) -> Result<Staging, String> {
        std::fs::create_dir_all(root)
            .map_err(|e| format!("cannot create the backup directory {}: {e}", root.display()))?;
        Self::remove_leftovers(root, prefix, tag);
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let mut name = format!("{prefix}{stamp}");
        let mut n = 1;
        while root.join(&name).exists() {
            n += 1;
            name = format!("{prefix}{stamp}-{n}");
        }
        let final_dir = root.join(&name);
        let partial = root.join(format!("{name}.partial"));
        std::fs::create_dir_all(&partial).map_err(|e| format!("cannot create {}: {e}", partial.display()))?;
        Ok(Staging {
            root: root.to_path_buf(),
            partial,
            final_dir,
        })
    }

    /// Remove every `{prefix}*.partial` under `root`: incomplete copies an attempt that
    /// died half way left behind.
    pub fn remove_leftovers(root: &Path, prefix: &str, tag: &str) {
        if let Ok(rd) = std::fs::read_dir(root) {
            for entry in rd.filter_map(|e| e.ok()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(prefix) && name.ends_with(".partial") {
                    println!("{tag} removing an incomplete earlier attempt: {name}");
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }

    /// Remove the incomplete copy.
    pub fn abandon(&self) {
        let _ = std::fs::remove_dir_all(&self.partial);
    }

    /// Make it count, in this order: every file and directory entry of the copy reaches
    /// the disk, then `MANIFEST.json` (`manifest`), then the rename to the final name,
    /// then — if `marker` names one — the marker file in `root` with the bytes given,
    /// written atomically. Durable before it counts: otherwise a power cut could leave a
    /// marker over a backup that was only ever in the page cache.
    ///
    /// If the marker cannot be written the completed copy goes too: whatever the marker
    /// gates is retried next boot, and retries must not stack full copies until the disk
    /// fills.
    pub fn finish(&self, manifest: &[u8], marker: Option<(&str, &[u8])>) -> Result<(), String> {
        sync_tree(&self.partial)?;
        write_synced(&self.partial.join("MANIFEST.json"), manifest)?;
        sync_dir(&self.partial)?;
        std::fs::rename(&self.partial, &self.final_dir).map_err(|e| {
            format!("rename {} → {}: {e}", self.partial.display(), self.final_dir.display())
        })?;
        let Some((marker, marker_bytes)) = marker else {
            return sync_dir(&self.root);
        };
        let tmp = self.root.join(format!(".{marker}.tmp"));
        let written = (|| {
            sync_dir(&self.root)?;
            write_synced(&tmp, marker_bytes)?;
            let marker_file = self.root.join(marker);
            std::fs::rename(&tmp, &marker_file).map_err(|e| format!("write {}: {e}", marker_file.display()))?;
            sync_dir(&self.root)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_dir_all(&self.final_dir);
            let _ = sync_dir(&self.root);
            return Err(e);
        }
        Ok(())
    }
}

/// What [`copy_stores`] copied.
#[derive(Debug, Clone, Copy, Default)]
pub struct StoreCopies {
    pub crdt_files: usize,
    pub crdt_bytes: u64,
    pub rhypedb_files: usize,
    pub rhypedb_bytes: u64,
    pub sqlite_bytes: u64,
}

impl StoreCopies {
    pub fn total_bytes(&self) -> u64 {
        self.crdt_bytes + self.rhypedb_bytes + self.sqlite_bytes
    }
}

/// The estimated size of a [`copy_stores`] copy.
pub fn stores_size(crdt_dir: &Path, rhype_dir: &Path, sqlite: &[PathBuf]) -> u64 {
    let sqlite_bytes: u64 = sqlite.iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum();
    tree_size(crdt_dir).1 + tree_size(rhype_dir).1 + sqlite_bytes
}

/// Copy the canonical store (every document, `_history/`, `_owners/`, `_projects/`…),
/// the rhypedb directory and the SQLite file(s) into `dest/crdt`, `dest/rhypedb` and
/// `dest/sqlite`, each checked file-for-file against its source afterwards.
pub fn copy_stores(crdt_dir: &Path, rhype_dir: &Path, sqlite: &[PathBuf], dest: &Path) -> Result<StoreCopies, String> {
    let mut out = StoreCopies::default();
    let (files, bytes) = copy_tree(crdt_dir, &dest.join("crdt"))?;
    check_copy(crdt_dir, &dest.join("crdt"), files, bytes)?;
    out.crdt_files = files;
    out.crdt_bytes = bytes;
    let (files, bytes) = copy_tree(rhype_dir, &dest.join("rhypedb"))?;
    check_copy(rhype_dir, &dest.join("rhypedb"), files, bytes)?;
    out.rhypedb_files = files;
    out.rhypedb_bytes = bytes;
    if !sqlite.is_empty() {
        let dir = dest.join("sqlite");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for src in sqlite {
            let name = src.file_name().ok_or_else(|| format!("{}: no file name", src.display()))?;
            let n = std::fs::copy(src, dir.join(name)).map_err(|e| format!("copy {}: {e}", src.display()))?;
            if n != src.metadata().map(|m| m.len()).unwrap_or(u64::MAX) {
                return Err(format!("copy of {} is short", src.display()));
            }
            out.sqlite_bytes += n;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Only the volume's own directory at the root is left out of a backup: a directory
    /// of that name deeper down, or a file of that name, is data (P7d review round 2).
    #[test]
    fn only_the_roots_lost_found_directory_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("store");
        write(&src.join("lost+found/#123"), "the file system's");
        write(&src.join("chapter:x/g0/snapshot"), "12345");
        write(&src.join("chapter:x/lost+found/delta"), "678");
        let (files, bytes) = copy_tree(&src, &dir.path().join("copy")).unwrap();
        assert_eq!((files, bytes), (2, 8), "everything but the root's lost+found");
        assert_eq!(tree_size(&src), (2, 8));
        assert!(dir.path().join("copy/chapter:x/lost+found/delta").is_file());
        assert!(!dir.path().join("copy/lost+found").exists());
        check_copy(&src, &dir.path().join("copy"), files, bytes).unwrap();

        // A file so named at the root is data too.
        let other = dir.path().join("other");
        write(&other.join("lost+found"), "a file");
        let (files, bytes) = copy_tree(&other, &dir.path().join("other-copy")).unwrap();
        assert_eq!((files, bytes), (1, 6));
        assert_eq!(tree_size(&other), (1, 6));
    }
}
