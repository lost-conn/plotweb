//! From a downloaded update to the installed one, one crash-proof step at a time.
//!
//! **The installed file is replaced only by a build that has already started on this
//! machine.** A build that cannot start cannot repair anything, so it must never be what
//! the user's launcher points at, not even for the moment a power cut could freeze. At
//! the next start the running version starts the new one *from the staging directory* and
//! waits. If it comes up and stays up it copies itself over the installed file (one
//! rename) and the old process ends; if not, the old process simply goes on as itself.
//!
//! ```text
//! Idle ── downloaded, verified ──> Ready
//! Ready ── start: verified again ──> Trying ── stays up ──> Proven ── rename ──> Installed
//!   ^                                  │                       │                    │
//!   └──── failed once / interrupted ───┴──── interrupted ──────┘                    │
//! Trying ── failed MAX_ATTEMPTS times ──> Idle, version in `failed` (never tried again)
//! Installed ── a start stays up ──> Idle (confirmed; the previous build is deleted)
//! Installed ── MAX_STARTS starts die early ──> Ready(rollback): the previous build goes
//!              the same way back, and the bad version into `failed`
//! ```
//!
//! What a crash or a power cut leaves, whichever step it hits:
//! - The installed file is whole: the old build before the rename, the new one after.
//! - `state.json` is whole (written beside, then renamed) and always written *before* the
//!   step it describes. A rename that happened but was not recorded is recognised by the
//!   running version being the candidate's.
//! - Nothing in the state is trusted for an update: the signed manifest is kept with it,
//!   and signature, version, platform, size and hash are checked again before every try.
//!
//! **The format of `state.json`, and the hand-over (`super::TRIAL_ENV`), are shared by
//! every version that follows:** the old version reads what the new one writes while it
//! waits. A later version may add to them, never change them.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ring::digest::{Context, SHA256};
use semver::Version;
use serde::{Deserialize, Serialize};

use super::manifest::{Asset, Manifest, PublicKey};

/// How often a version is given a start before it is given up. Two, because the first
/// failure may have been a power cut or a session ending.
pub const MAX_ATTEMPTS: u32 = 2;
/// How many starts in a row of a freshly installed version may die before it settled.
pub const MAX_STARTS: u32 = 3;

const STATE: &str = "state.json";
const PREVIOUS: &str = "previous";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub version: String,
    /// Its name in the staging directory.
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// An update, with the signed manifest that vouches for it.
    Update { manifest: String },
    /// The build that was installed before the `bad` one.
    Rollback { bad: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Idle,
    Ready { candidate: Candidate, attempts: u32 },
    /// `from` is the version that started it.
    Trying { candidate: Candidate, attempts: u32, from: String },
    Proven { candidate: Candidate, attempts: u32, from: String, previous: Option<Candidate> },
    Installed { version: String, previous: Option<Candidate>, starts: u32 },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub phase: Phase,
    /// Versions that did not start here; never tried again.
    #[serde(default)]
    pub failed: Vec<String>,
}

/// How a build started from the staging directory got on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trial {
    /// It is up, and the application from here on.
    TookOver,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// This process is the application.
    Here,
    /// Another build is; this process has nothing left to do.
    HandedOver,
}

/// The updater of one installed copy.
pub struct Machine {
    /// The staging directory, this copy's alone.
    pub dir: PathBuf,
    /// The installed file: the AppImage, the binary or the `.exe`.
    pub target: PathBuf,
    pub running: Version,
    pub keys: Vec<PublicKey>,
    pub platform: &'static str,
    pub packaging: &'static str,
    /// Tests: how many more changes to the disk succeed before "the power goes".
    #[cfg(test)]
    pub power: std::sync::atomic::AtomicI64,
}

impl Machine {
    // ── State ───────────────────────────────────────────────────────────────

    /// What is recorded. Missing or unreadable is a clean slate: whatever was staged is
    /// then downloaded again.
    pub fn load(&self) -> State {
        fs::read(self.dir.join(STATE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, state: &State) -> io::Result<()> {
        let tmp = self.dir.join("state.tmp");
        self.step()?;
        let mut f = File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(state)?)?;
        f.sync_all()?;
        drop(f);
        self.step()?;
        // A virus scanner may hold a file it has just seen written.
        replace(&tmp, &self.dir.join(STATE), if cfg!(windows) { Duration::from_secs(2) } else { Duration::ZERO })?;
        sync_dir(&self.dir)
    }

    /// Called before every change to the disk.
    #[cfg(test)]
    fn step(&self) -> io::Result<()> {
        use std::sync::atomic::Ordering;
        if self.power.fetch_sub(1, Ordering::SeqCst) <= 0 {
            self.power.store(0, Ordering::SeqCst);
            return Err(io::Error::other("power cut"));
        }
        Ok(())
    }
    #[cfg(not(test))]
    fn step(&self) -> io::Result<()> {
        Ok(())
    }

    /// Hold the right to change this copy's state and files, waiting up to `wait`.
    pub fn lock(&self, wait: Duration) -> io::Result<File> {
        let file = open_lock(&self.dir.join("update.lock"))?;
        let since = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if since.elapsed() < wait => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
    }

    fn change<T>(&self, f: impl FnOnce(&mut State) -> io::Result<T>) -> io::Result<T> {
        let _lock = self.lock(Duration::from_secs(10))?;
        f(&mut self.load())
    }

    // ── Staging ─────────────────────────────────────────────────────────────

    /// Take a verified manifest's asset in: `download` writes it to the file it is given.
    /// `Ok(false)`: nothing to do (already staged, or an update is still settling).
    pub fn stage(
        &self,
        signed: &str,
        download: impl FnOnce(&Asset, &mut dyn Write) -> io::Result<()>,
    ) -> io::Result<bool> {
        // Another copy of the app downloading holds this for as long as it takes: not waited
        // for. A program being started holds every open file of this one for a moment, a lock
        // just let go included: that is.
        let _lock = self.lock(Duration::from_secs(1))?;
        let manifest = Manifest::open(signed, &self.keys).map_err(io::Error::other)?;
        let version = manifest.version.to_string();
        let mut state = self.load();
        let settled = match &state.phase {
            Phase::Idle => true,
            Phase::Ready { candidate, .. } => {
                matches!(candidate.kind, Kind::Update { .. }) && candidate.version != version
            }
            _ => false,
        };
        if !settled || state.failed.contains(&version) || !manifest.is_newer_than(&self.running) {
            return Ok(false);
        }
        let asset = manifest
            .asset(self.platform, self.packaging)
            .ok_or_else(|| io::Error::other("no build for this computer"))?;

        let ext = self.target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let file = format!("plotweb-{version}{ext}");
        let part = self.dir.join("download.part");
        self.step()?;
        let mut out = Hashing::new(File::create(&part)?, asset.size);
        let got = download(asset, &mut out).and_then(|()| out.finish(asset.size, &asset.sha256));
        if let Err(e) = got {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        self.step()?;
        make_executable(&part)?;
        fs::rename(&part, self.dir.join(&file))?;
        sync_dir(&self.dir)?;

        let candidate = Candidate {
            version,
            file,
            size: asset.size,
            sha256: asset.sha256.clone(),
            kind: Kind::Update { manifest: signed.to_string() },
        };
        state.phase = Phase::Ready { candidate, attempts: 0 };
        self.save(&state)?;
        Ok(true)
    }

    // ── Starting ────────────────────────────────────────────────────────────

    /// The application is starting, and is the only one running from this copy. Hands
    /// over to a staged build if there is one that holds up; `run` starts the file it is
    /// given and says how that went. `updates`: whether new versions may be put in (going
    /// back to the previous one always may).
    pub fn at_start(&self, updates: bool, run: impl FnOnce(&Path) -> Trial) -> Start {
        let path = match self.change(|state| self.next(state, updates)) {
            Ok(Some(path)) => path,
            Ok(None) => return Start::Here,
            Err(e) => {
                log::warn!("update: nothing done at this start: {e}");
                return Start::Here;
            }
        };
        // The lock is free while the new build runs: it records its own progress.
        match run(&path) {
            Trial::TookOver => Start::HandedOver,
            Trial::Failed(why) => {
                log::warn!("update: {} did not start: {why}", path.display());
                if let Err(e) = self.change(|state| self.trial_failed(state)) {
                    log::warn!("update: could not record that: {e}");
                }
                Start::Here
            }
        }
    }

    /// Decide what this start does, and record it: the build to try, if any.
    fn next(&self, state: &mut State, updates: bool) -> io::Result<Option<PathBuf>> {
        let before = state.clone();
        let running = self.running.to_string();
        state.failed.retain(|v| Version::parse(v).is_ok_and(|v| v > self.running));

        // The rename happened, the note of it did not.
        let landed = match &state.phase {
            Phase::Proven { candidate, previous, .. } if candidate.version == running => {
                Some((candidate.clone(), previous.clone()))
            }
            Phase::Ready { candidate, .. } | Phase::Trying { candidate, .. }
                if candidate.version == running =>
            {
                Some((candidate.clone(), None))
            }
            _ => None,
        };
        if let Some((candidate, previous)) = landed {
            self.landed(state, candidate, previous);
        }

        let ready = match state.phase.clone() {
            Phase::Idle => None,
            Phase::Installed { version, previous, starts } => {
                if version != running {
                    // Someone put another version there by hand. It is theirs.
                    state.phase = Phase::Idle;
                    None
                } else if starts < MAX_STARTS {
                    state.phase = Phase::Installed { version, previous, starts: starts + 1 };
                    None
                } else if let Some(previous) = previous {
                    log::warn!("update: {running} died at {starts} starts in a row; going back to {}", previous.version);
                    Some((previous, 0))
                } else {
                    state.phase = Phase::Idle;
                    None
                }
            }
            Phase::Ready { candidate, attempts }
            | Phase::Trying { candidate, attempts, .. }
            | Phase::Proven { candidate, attempts, .. } => Some((candidate, attempts)),
        };

        let mut go = None;
        if let Some((candidate, attempts)) = ready {
            let wanted = match &candidate.kind {
                Kind::Update { .. } => updates,
                Kind::Rollback { bad } => *bad == running,
            };
            if attempts >= MAX_ATTEMPTS {
                self.give_up(state, &candidate);
            } else if wanted {
                match self.check(&candidate) {
                    Ok(path) => {
                        state.phase = Phase::Trying { candidate, attempts: attempts + 1, from: running };
                        go = Some(path);
                    }
                    Err(e) => {
                        log::warn!("update: dropped the staged {}: {e}", candidate.version);
                        state.phase = Phase::Idle;
                    }
                }
            } else if matches!(candidate.kind, Kind::Rollback { .. }) {
                state.phase = Phase::Idle;
            } else {
                state.phase = Phase::Ready { candidate, attempts };
            }
        }
        if *state != before {
            self.save(state)?;
        }
        self.sweep(state);
        Ok(go)
    }

    fn trial_failed(&self, state: &mut State) -> io::Result<()> {
        if let Phase::Trying { candidate, attempts, .. } | Phase::Proven { candidate, attempts, .. } =
            state.phase.clone()
        {
            if attempts >= MAX_ATTEMPTS {
                self.give_up(state, &candidate);
            } else {
                state.phase = Phase::Ready { candidate, attempts };
            }
            self.save(state)?;
            self.sweep(state);
        }
        Ok(())
    }

    fn give_up(&self, state: &mut State, candidate: &Candidate) {
        log::warn!("update: giving up on {}", candidate.version);
        if matches!(candidate.kind, Kind::Update { .. }) {
            state.failed.push(candidate.version.clone());
        }
        state.phase = Phase::Idle;
    }

    /// Everything that must hold for a staged file, read from the disk now.
    fn check(&self, c: &Candidate) -> Result<PathBuf, String> {
        if let Kind::Update { manifest } = &c.kind {
            let m = Manifest::open(manifest, &self.keys)?;
            if !m.is_newer_than(&self.running) || m.version.to_string() != c.version {
                return Err("not newer than this version".into());
            }
            let asset = m.asset(self.platform, self.packaging).ok_or("not for this computer")?;
            if asset.size != c.size || asset.sha256 != c.sha256 {
                return Err("not the file that was signed".into());
            }
        }
        if Path::new(&c.file).components().count() != 1 {
            return Err("not in the staging directory".into());
        }
        let path = self.dir.join(&c.file);
        let mut file = File::open(&path).map_err(|e| e.to_string())?;
        let mut hash = Hashing::new(io::sink(), c.size);
        io::copy(&mut file, &mut hash)
            .and_then(|_| hash.finish(c.size, &c.sha256))
            .map_err(|e| e.to_string())?;
        Ok(path)
    }

    // ── The build being tried ───────────────────────────────────────────────

    /// Whether this process is the build the state says is being tried.
    pub fn is_trial(&self) -> bool {
        matches!(self.load().phase, Phase::Trying { candidate, .. } if candidate.version == self.running.to_string())
    }

    /// This process has been up for long enough, or was closed by its user. For a build
    /// being tried that settles it; for an installed one the previous build can go.
    pub fn stayed_up(&self) -> io::Result<()> {
        self.change(|state| {
            let running = self.running.to_string();
            match state.phase.clone() {
                Phase::Trying { candidate, attempts, from } if candidate.version == running => {
                    state.phase = Phase::Proven { candidate, attempts, from, previous: None };
                    self.save(state)
                }
                // Settled; or about to be taken back, and well after all.
                Phase::Installed { version: v, .. }
                | Phase::Ready { candidate: Candidate { kind: Kind::Rollback { bad: v }, .. }, .. }
                    if v == running =>
                {
                    state.phase = Phase::Idle;
                    self.save(state)?;
                    self.sweep(state);
                    Ok(())
                }
                _ => Ok(()),
            }
        })
    }

    /// Put the proven build in place of the installed one. `patience`: how long the
    /// installed file may stay in use (Windows will not replace one that is running).
    pub fn install(&self, patience: Duration) -> io::Result<()> {
        self.change(|state| {
            let Phase::Proven { candidate, attempts, from, .. } = state.phase.clone() else {
                return Ok(());
            };
            if candidate.version != self.running.to_string() {
                return Ok(());
            }
            let mut previous = None;
            if matches!(candidate.kind, Kind::Update { .. }) {
                let (size, sha256) = self.copy(&self.target, &self.dir.join(PREVIOUS))?;
                previous = Some(Candidate {
                    version: from.clone(),
                    file: PREVIOUS.into(),
                    size,
                    sha256,
                    kind: Kind::Rollback { bad: candidate.version.clone() },
                });
            }
            state.phase = Phase::Proven { candidate: candidate.clone(), attempts, from, previous: previous.clone() };
            self.save(state)?;

            let beside = self.beside();
            let copied = self.copy(&self.dir.join(&candidate.file), &beside)?;
            if copied != (candidate.size, candidate.sha256.clone()) {
                let _ = fs::remove_file(&beside);
                return Err(io::Error::other("the staged file changed"));
            }
            if let Ok(old) = fs::metadata(&self.target) {
                fs::set_permissions(&beside, old.permissions())?;
                make_executable(&beside)?;
            }
            self.step()?;
            if let Err(e) = replace(&beside, &self.target, patience) {
                let _ = fs::remove_file(&beside);
                return Err(e);
            }
            if let Some(parent) = self.target.parent() {
                sync_dir(parent)?;
            }
            self.landed(state, candidate, previous);
            self.save(state)
        })
    }

    fn landed(&self, state: &mut State, candidate: Candidate, previous: Option<Candidate>) {
        state.phase = match candidate.kind {
            Kind::Update { .. } => Phase::Installed { version: candidate.version, previous, starts: 0 },
            Kind::Rollback { bad } => {
                state.failed.push(bad);
                Phase::Idle
            }
        };
    }

    // ── Files ───────────────────────────────────────────────────────────────

    /// The copy that is about to replace the installed file, on the same filesystem.
    fn beside(&self) -> PathBuf {
        let name = self.target.file_name().unwrap_or_default().to_string_lossy();
        self.target.with_file_name(format!(".{name}.update"))
    }

    /// Copy `from` to `to` (made anew, never through a link someone left there), flushed.
    /// Returns the size and hash of what was written.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<(u64, String)> {
        self.step()?;
        let mut from = File::open(from)?;
        match fs::remove_file(to) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut out = Hashing::new(OpenOptions::new().write(true).create_new(true).open(to)?, u64::MAX);
        io::copy(&mut from, &mut out)?;
        out.out.sync_all()?;
        make_executable(to)?;
        Ok((out.size, out.hex()))
    }

    /// Delete what the state does not name: old builds, unfinished downloads and copies.
    /// Best effort; Windows keeps a build that is running, and the next start gets it.
    fn sweep(&self, state: &State) {
        let keep: Vec<&str> = match &state.phase {
            Phase::Idle => vec![],
            Phase::Ready { candidate, .. } | Phase::Trying { candidate, .. } => vec![&candidate.file],
            Phase::Proven { candidate, previous, .. } => std::iter::once(candidate)
                .chain(previous)
                .map(|c| c.file.as_str())
                .collect(),
            Phase::Installed { previous, .. } => previous.iter().map(|c| c.file.as_str()).collect(),
        };
        if self.step().is_err() {
            return;
        }
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name != STATE && !name.ends_with(".lock") && !keep.contains(&name.as_ref()) {
                let _ = fs::remove_file(entry.path());
            }
        }
        let _ = fs::remove_file(self.beside());
    }
}

/// A writer that hashes what passes and refuses more than it was promised.
struct Hashing<W> {
    out: W,
    hash: Context,
    size: u64,
    max: u64,
}

impl<W: Write> Hashing<W> {
    fn new(out: W, max: u64) -> Self {
        Self { out, hash: Context::new(&SHA256), size: 0, max }
    }

    fn hex(self) -> String {
        hex::encode(self.hash.finish())
    }

    fn verify(self, size: u64, sha256: &str) -> io::Result<()> {
        if self.size != size {
            return Err(io::Error::other(format!("{} bytes, not {size}", self.size)));
        }
        if self.hex() != sha256 {
            return Err(io::Error::other("the contents are not the ones that were signed"));
        }
        Ok(())
    }
}

/// Flush to the disk, then check.
trait Finish {
    fn finish(self, size: u64, sha256: &str) -> io::Result<()>;
}
impl Finish for Hashing<File> {
    fn finish(self, size: u64, sha256: &str) -> io::Result<()> {
        self.out.sync_all()?;
        self.verify(size, sha256)
    }
}
impl Finish for Hashing<io::Sink> {
    fn finish(self, size: u64, sha256: &str) -> io::Result<()> {
        self.verify(size, sha256)
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size + buf.len() as u64 > self.max {
            return Err(io::Error::other(format!("longer than the {} bytes promised", self.max)));
        }
        let n = self.out.write(buf)?;
        self.hash.update(&buf[..n]);
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

pub fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
}

/// Rename over `to`, trying again for up to `patience`.
fn replace(from: &Path, to: &Path, patience: Duration) -> io::Result<()> {
    let since = Instant::now();
    loop {
        match fs::rename(from, to) {
            Err(_) if since.elapsed() < patience => std::thread::sleep(Duration::from_millis(250)),
            done => return done,
        }
    }
}

/// Make a rename in `dir` last through a power cut. Windows has no such call to make.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn make_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)?.permissions().mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
