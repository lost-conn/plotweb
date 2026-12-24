//! Durable on-disk copies, shared by the one-time backups (phase F's F6 freeze, phase P's
//! pre-projects backup) and the per-book archives (deleted books, project catch-ups).
//!
//! Everything here is plain files: copy a tree, check the copy file-for-file, fsync it,
//! and write a small summary atomically. A backup is built in `<name>.partial` and
//! renamed only once complete ([`Staging`]), so a crash leaves a `.partial` the next
//! attempt removes, never something that looks like a finished backup; the marker that
//! vouches for it is written last, atomically, after everything it names is on disk.

use std::path::{Path, PathBuf};
use std::time::Duration;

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


/// How often a tree that changed while it was copied is copied again.
const TREE_ATTEMPTS: usize = 3;

/// [`copy_tree`] then [`check_copy`], from scratch again (three times at most) if a file
/// came, went or changed size meanwhile: the canonical store's writes are a hidden file
/// renamed into place and old generations swept, so a listed file can be gone when its
/// turn comes. `dst` must be this copy's own: it is cleared before each attempt.
pub fn copy_tree_settled(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    settled(dst, || {
        let (files, bytes) = copy_tree(src, dst)?;
        check_copy(src, dst, files, bytes).map(|()| (files, bytes))
    })
}

fn settled<T>(dst: &Path, mut copy: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for _ in 0..TREE_ATTEMPTS {
        clear_dir(dst)?;
        match copy() {
            Ok(copied) => return Ok(copied),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn clear_dir(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("clear {}: {e}", dir.display())),
        _ => Ok(()),
    }
}

/// How often, and how far apart, [`copy_sqlite`] tries: about five seconds, longer than a
/// process that is shutting down keeps its database open.
const SQLITE_ATTEMPTS: usize = 20;
const SQLITE_PAUSE: Duration = Duration::from_millis(250);

/// Where a [`copy_sqlite`] attempt is; tests move the database between these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Listed,
    /// This many files copied.
    Copied(usize),
}

/// Why one attempt gave no copy.
enum NoCopy {
    /// The database changed meanwhile: worth another attempt.
    Moved(String),
    Failed(String),
}

impl NoCopy {
    /// A source file that is gone was removed by SQLite since it was listed.
    fn reading(path: &Path, e: std::io::Error) -> NoCopy {
        let why = format!("{}: {e}", path.display());
        if e.kind() == std::io::ErrorKind::NotFound { NoCopy::Moved(why) } else { NoCopy::Failed(why) }
    }
}

/// The files that hold the database's content: not `-shm`, an index SQLite rebuilds from
/// the `-wal` when it next opens the database.
fn sqlite_content(db_url: &str) -> Vec<PathBuf> {
    let mut files = sqlite_files(db_url);
    files.retain(|p| !p.to_string_lossy().ends_with("-shm"));
    files
}

/// Copy the SQLite database into `dir` as it stood at one moment, even if a connection
/// somewhere is still open. The bytes copied, 0 if there is no database.
///
/// The last connection to close folds the `-wal` into the database and removes it, and any
/// commit may fold it at any time. A `-wal` that vanished is therefore **never** simply left
/// out: the database file may have been copied before it took the `-wal`'s rows in. An
/// attempt counts only if, once everything is copied, the same files are there and each
/// still holds byte for byte what was copied. Nothing changed between the end of copying
/// and the start of comparing, then, so the copy is the database at that moment. Otherwise
/// the whole set is copied again from nothing, and a database that never holds still fails
/// the backup.
///
/// The database itself is only read as files. Opening it (`VACUUM INTO`, the backup API)
/// would create or fold its side files before the backup exists, and would refuse a
/// damaged database that a plain copy keeps as it is.
pub fn copy_sqlite(db_url: &str, dir: &Path) -> Result<u64, String> {
    copy_sqlite_with(db_url, dir, SQLITE_ATTEMPTS, SQLITE_PAUSE, &mut |_, _| {})
}

/// `at` is called with the attempt (from 0) at each [`Step`].
fn copy_sqlite_with(
    db_url: &str,
    dir: &Path,
    attempts: usize,
    pause: Duration,
    at: &mut dyn FnMut(usize, Step),
) -> Result<u64, String> {
    let mut last = String::new();
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(pause);
        }
        // Nothing of an earlier attempt stays: its `-wal` beside this one's database would
        // be read as part of it.
        clear_dir(dir)?;
        match copy_sqlite_once(db_url, dir, &mut |step| at(attempt, step)) {
            Ok(bytes) => return Ok(bytes),
            Err(NoCopy::Moved(why)) => last = why,
            Err(NoCopy::Failed(why)) => return Err(why),
        }
    }
    Err(format!(
        "the SQLite database kept changing while it was copied ({attempts} attempts; is another \
         process using it?): {last}"
    ))
}

fn copy_sqlite_once(db_url: &str, dir: &Path, at: &mut dyn FnMut(Step)) -> Result<u64, NoCopy> {
    let files = sqlite_content(db_url);
    at(Step::Listed);
    if files.is_empty() {
        return Ok(0);
    }
    std::fs::create_dir_all(dir).map_err(|e| NoCopy::Failed(format!("{}: {e}", dir.display())))?;
    let mut copies = Vec::new();
    for (n, src) in files.iter().enumerate() {
        let name = src.file_name().ok_or_else(|| NoCopy::Failed(format!("{}: no file name", src.display())))?;
        let to = dir.join(name);
        std::fs::copy(src, &to).map_err(|e| NoCopy::reading(src, e))?;
        copies.push(to);
        at(Step::Copied(n + 1));
    }
    // The list first, then the contents: a `-wal` made and folded away again in between
    // shows in the database file.
    if sqlite_content(db_url) != files {
        return Err(NoCopy::Moved("its -wal or -journal file came or went".into()));
    }
    let mut bytes = 0;
    for (src, copy) in files.iter().zip(&copies) {
        match same_bytes(src, copy)? {
            Some(n) => bytes += n,
            None => return Err(NoCopy::Moved(format!("{} changed", src.display()))),
        }
    }
    Ok(bytes)
}

/// The length of `src` and `copy` if they hold the same bytes.
fn same_bytes(src: &Path, copy: &Path) -> Result<Option<u64>, NoCopy> {
    use std::io::BufRead;
    const BUFFER: usize = 1 << 16;
    let theirs = |e| NoCopy::reading(src, e);
    let ours = |e: std::io::Error| NoCopy::Failed(format!("{}: {e}", copy.display()));
    let mut a = std::io::BufReader::with_capacity(BUFFER, std::fs::File::open(src).map_err(theirs)?);
    let mut b = std::io::BufReader::with_capacity(BUFFER, std::fs::File::open(copy).map_err(ours)?);
    let mut total = 0;
    loop {
        let (x, y) = (a.fill_buf().map_err(theirs)?, b.fill_buf().map_err(ours)?);
        let n = x.len().min(y.len());
        if x[..n] != y[..n] || (n == 0 && x.len() != y.len()) {
            return Ok(None);
        }
        if n == 0 {
            return Ok(Some(total));
        }
        a.consume(n);
        b.consume(n);
        total += n as u64;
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
pub fn stores_size(crdt_dir: &Path, rhype_dir: &Path, db_url: &str) -> u64 {
    let sqlite_bytes: u64 =
        sqlite_content(db_url).iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum();
    tree_size(crdt_dir).1 + tree_size(rhype_dir).1 + sqlite_bytes
}

/// Copy the canonical store (every document, `_history/`, `_owners/`, `_projects/`…),
/// the rhypedb directory and the SQLite database into `dest/crdt`, `dest/rhypedb` and
/// `dest/sqlite`: the first two checked file-for-file against their source afterwards
/// ([`copy_tree_settled`]), the last byte for byte ([`copy_sqlite`]).
pub fn copy_stores(crdt_dir: &Path, rhype_dir: &Path, db_url: &str, dest: &Path) -> Result<StoreCopies, String> {
    let (crdt_files, crdt_bytes) = copy_tree_settled(crdt_dir, &dest.join("crdt"))?;
    let (rhypedb_files, rhypedb_bytes) = copy_tree_settled(rhype_dir, &dest.join("rhypedb"))?;
    let sqlite_bytes = copy_sqlite(db_url, &dest.join("sqlite"))?;
    Ok(StoreCopies { crdt_files, crdt_bytes, rhypedb_files, rhypedb_bytes, sqlite_bytes })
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

    /// A listed file that is gone when its turn comes (a document written or swept
    /// meanwhile) is another attempt from nothing, not a failed backup.
    #[test]
    fn a_tree_that_changes_mid_copy_is_copied_again_from_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("store"), dir.path().join("copy"));
        write(&src.join("book:x/g1/snapshot"), "new");
        let mut attempts = 0;
        let copied = settled(&dst, || {
            attempts += 1;
            if attempts == 1 {
                write(&dst.join("book:x/g0/snapshot"), "swept since");
                return Err("copy .tmp: No such file or directory".into());
            }
            copy_tree(&src, &dst)
        });
        assert_eq!((copied, attempts), (Ok((1, 3)), 2));
        assert_eq!(tree_size(&dst), (1, 3));

        attempts = 0;
        let refused: Result<(), _> = settled(&dst, || {
            attempts += 1;
            Err("no".into())
        });
        assert_eq!((refused, attempts), (Err("no".into()), TREE_ATTEMPTS));
    }

    /// A database of `ROWS` rows, all of them only in its `-wal`, and the one connection
    /// that has it open.
    async fn open_database(dir: &Path) -> (String, sqlx::SqliteConnection) {
        use sqlx::ConnectOptions;
        let path = dir.join("p.db");
        let mut conn = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .connect()
            .await
            .unwrap();
        run(&mut conn, "CREATE TABLE t (n INTEGER)").await;
        run(&mut conn, "PRAGMA wal_checkpoint(TRUNCATE)").await;
        add_rows(&mut conn).await;
        assert!(wal(&path).metadata().unwrap().len() > 0);
        (format!("sqlite:{}", path.display()), conn)
    }

    const ROWS: i64 = 500;

    async fn run(conn: &mut sqlx::SqliteConnection, sql: &str) {
        sqlx::raw_sql(sql).execute(conn).await.unwrap();
    }

    async fn add_rows(conn: &mut sqlx::SqliteConnection) {
        let sql = format!(
            "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < {ROWS}) \
             INSERT INTO t SELECT n FROM c"
        );
        run(conn, &sql).await;
    }

    fn wal(db: &Path) -> PathBuf {
        PathBuf::from(format!("{}-wal", db.display()))
    }

    /// How many rows the copy in `dir` holds, opened as a restored database would be.
    async fn rows_in_copy(dir: &Path) -> i64 {
        use sqlx::{ConnectOptions, Connection};
        let mut conn =
            sqlx::sqlite::SqliteConnectOptions::new().filename(dir.join("p.db")).connect().await.unwrap();
        let check: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&mut conn).await.unwrap();
        assert_eq!(check, "ok");
        let rows = sqlx::query_scalar("SELECT COUNT(*) FROM t").fetch_one(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        rows
    }

    /// Copy with `at` run at `step` of the first attempt; the copy's directory, and how
    /// many attempts it took.
    fn copy_while(
        db_url: &str,
        dir: &Path,
        step: Step,
        at: impl AsyncFnOnce(),
    ) -> (PathBuf, usize) {
        let (copy, mut at, mut attempts) = (dir.join("copy"), Some(at), 0);
        let runtime = tokio::runtime::Handle::current();
        tokio::task::block_in_place(|| {
            copy_sqlite_with(db_url, &copy, 5, Duration::ZERO, &mut |attempt, now| {
                attempts = attempt + 1;
                if now == step && let Some(at) = at.take() {
                    runtime.block_on(at());
                }
            })
        })
        .unwrap();
        assert!(at.is_none(), "{step:?} was reached");
        (copy, attempts)
    }

    /// The last connection closes, so SQLite folds the `-wal` into the database and removes
    /// it, right after the files were listed or after the database was already copied.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wal_that_vanishes_mid_copy_loses_no_row() {
        use sqlx::Connection;
        for step in [Step::Listed, Step::Copied(1), Step::Copied(2)] {
            let dir = tempfile::tempdir().unwrap();
            let (url, conn) = open_database(dir.path()).await;
            let (copy, attempts) = copy_while(&url, dir.path(), step, async || conn.close().await.unwrap());
            assert!(!wal(&dir.path().join("p.db")).exists(), "{step:?}: SQLite removed it");
            assert_eq!(attempts, 2, "{step:?}");
            assert!(!wal(&copy.join("p.db")).exists(), "{step:?}: nothing of the first attempt is left");
            assert_eq!(rows_in_copy(&copy).await, ROWS, "{step:?}");
        }
    }

    /// The rows move from the `-wal` to the database, already copied, while every file stays
    /// where it is: each copy is whole, and together they would lack the rows.
    #[tokio::test(flavor = "multi_thread")]
    async fn rows_that_move_from_the_wal_to_the_database_mid_copy_are_kept() {
        for sql in ["PRAGMA wal_checkpoint(TRUNCATE)", "PRAGMA wal_checkpoint(RESTART); INSERT INTO t VALUES (0)"] {
            let dir = tempfile::tempdir().unwrap();
            let (url, mut conn) = open_database(dir.path()).await;
            let (copy, attempts) =
                copy_while(&url, dir.path(), Step::Copied(1), async || run(&mut conn, sql).await);
            assert_eq!(attempts, 2, "{sql}");
            let now: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t").fetch_one(&mut conn).await.unwrap();
            assert!(now >= ROWS);
            assert_eq!(rows_in_copy(&copy).await, now, "{sql}");
        }
    }

    /// An open database nobody writes is copied at the first attempt, `-wal` included, and
    /// left exactly as it was.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_database_at_rest_is_copied_once_and_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let (url, conn) = open_database(dir.path()).await;
        let read = || sqlite_files(&url).into_iter().map(|p| (std::fs::read(&p).unwrap(), p)).collect::<Vec<_>>();
        let before = read();
        let copy = dir.path().join("copy");
        let bytes = copy_sqlite_with(&url, &copy, 1, Duration::ZERO, &mut |_, _| {}).unwrap();
        assert!(read() == before);
        assert_eq!((2, bytes), tree_size(&copy), "the database and its -wal");
        assert_eq!(rows_in_copy(&copy).await, ROWS);
        drop(conn);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_database_that_never_holds_still_fails_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let (url, mut conn) = open_database(dir.path()).await;
        let runtime = tokio::runtime::Handle::current();
        let mut attempts = 0;
        let refused = tokio::task::block_in_place(|| {
            copy_sqlite_with(&url, &dir.path().join("copy"), 3, Duration::ZERO, &mut |attempt, step| {
                attempts = attempt + 1;
                if step == Step::Copied(2) {
                    runtime.block_on(add_rows(&mut conn));
                }
            })
        });
        assert_eq!(attempts, 3);
        assert!(refused.unwrap_err().contains("kept changing"));
    }

    #[test]
    fn no_database_is_nothing_to_copy() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy");
        assert_eq!(copy_sqlite("sqlite::memory:", &copy), Ok(0));
        assert_eq!(copy_sqlite(&format!("sqlite:{}/none.db", dir.path().display()), &copy), Ok(0));
        assert!(!copy.exists());
    }
}
