//! Automatic updates of the desktop app (native only).
//!
//! In the background, a while after start and then twice a day, the app asks GitHub for
//! the latest release's signed manifest ([`manifest`]). If it names a newer version, the
//! file for this computer is downloaded and checked, and the next start puts it in
//! ([`machine`], which says what happens when it does not start, or the power goes).
//! Nothing here blocks a start or writing, and a failure only reaches the log. The
//! requests carry nothing about the user or the device: `User-Agent: PlotWeb`, no
//! cookies, no version.
//!
//! Only a build made by the release workflow for a tag (`PLOTWEB_SELF_UPDATE`), in a
//! place its user can write, replaces itself. Every other one (a checkout's, a
//! package's) only says in Settings that a newer version exists.
//!
//! How the releases are signed, and how the key is made and changed: DEPLOY.md,
//! "Desktop updates".

mod machine;
mod manifest;
#[cfg(test)]
mod tests;

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use semver::Version;

pub use machine::Start;
use machine::{Machine, Phase, Trial};
use manifest::Manifest;

#[cfg(all(feature = "update-test", not(debug_assertions)))]
compile_error!("`update-test` lets the environment name the update server and key: never in a release build");

/// The public keys updates are accepted from. Empty: the app never looks for updates.
const KEYS: &str = include_str!("../../update-key.pub");

/// Set, to the installed file's path, for a build started from the staging directory.
/// Part of the hand-over between versions: see [`machine`] before changing it.
const TRIAL_ENV: &str = "PLOTWEB_UPDATE_TRIAL";
/// The file a build being tried locks once its page is up.
const ALIVE: &str = "alive.lock";

/// How long a build has to stay up before it counts as working.
const SETTLE_MS: u32 = 10_000;
/// How long a build being tried may take to show its page before it is ended. Nothing
/// can have been written in it by then.
const PAGE_WITHIN: Duration = Duration::from_secs(90);
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const PLATFORM: &str = "linux-x86_64";
#[cfg(all(windows, target_arch = "x86_64"))]
const PLATFORM: &str = "windows-x86_64";
#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(windows, target_arch = "x86_64")
)))]
const PLATFORM: &str = "";

/// Why this copy does not replace itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Not a build of the release workflow.
    OwnBuild,
    /// Installed by a package manager, or run as root.
    Managed,
    NotWritable,
    /// Which file is installed cannot be told, or there is nowhere to stage.
    Unknown,
    /// The release has no build for this computer.
    NoBuild,
    /// It was tried and did not start here.
    DidNotStart,
}

/// What Settings has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No newer version is known.
    Quiet,
    Downloading(String),
    Ready(String),
    ByHand(String, Why),
}

static STATUS: Mutex<Status> = Mutex::new(Status::Quiet);

struct Updater {
    /// `Err`: only look.
    machine: Result<Machine, Why>,
    /// This process was started from the staging directory by the version before it.
    trial: bool,
    settled: Mutex<bool>,
}

static UPDATER: OnceLock<Updater> = OnceLock::new();
/// Held (shared) by every running instance; a build is only tried by one that is alone.
static RUNNING: Mutex<Option<File>> = Mutex::new(None);

// ── Settings ────────────────────────────────────────────────────────────────

/// Whether this build knows a key at all; without one Settings shows no switch.
pub fn available() -> bool {
    !keys().is_empty()
}

fn switch_file() -> Option<PathBuf> {
    Some(updates_dir()?.join("automatic"))
}

/// The "Automatic updates" switch, on unless this device turned it off. A plain file and
/// not the device store the other switches use: it is read before the app exists.
pub fn enabled() -> bool {
    switch_file().and_then(|f| fs::read(f).ok()).as_deref().map(<[u8]>::trim_ascii) != Some(b"0")
}

pub fn set_enabled(on: bool) {
    let Some(file) = switch_file() else { return };
    let saved = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&file, if on { "1" } else { "0" }));
    if let Err(e) = saved {
        log::warn!("update: could not save the switch: {e}");
    }
}

/// The line under this version's number, if there is anything to say.
pub fn message() -> Option<String> {
    say(&STATUS.lock().unwrap(), enabled())
}

fn say(status: &Status, enabled: bool) -> Option<String> {
    if !enabled {
        return None;
    }
    let by_hand = "download it from the address below and use it in place of this one.";
    match status {
        Status::Quiet => None,
        Status::Downloading(v) => Some(format!("Version {v} is downloading.")),
        Status::Ready(v) => {
            Some(format!("Version {v} is ready. It will be used the next time you start PlotWeb."))
        }
        Status::ByHand(v, why) => Some(match why {
            Why::OwnBuild => {
                format!("Version {v} is available. This copy was not downloaded from the releases page, so it does not update itself.")
            }
            Why::Managed => format!("Version {v} is available. Update PlotWeb the way you installed it."),
            Why::NotWritable => {
                format!("Version {v} is available. PlotWeb cannot change the folder it is in: {by_hand}")
            }
            Why::Unknown => format!("Version {v} is available. This copy cannot update itself: {by_hand}"),
            Why::NoBuild => format!("Version {v} is available, but not for this computer."),
            Why::DidNotStart => {
                format!("Version {v} is available, but did not start on this computer, so PlotWeb kept this one. To try it yourself, {by_hand}")
            }
        }),
    }
}

fn set_status(status: Status) {
    *STATUS.lock().unwrap() = status;
}

// ── Which copy this is ──────────────────────────────────────────────────────

fn version() -> Version {
    #[cfg(feature = "update-test")]
    let v = option_env!("PLOTWEB_UPDATE_TEST_VERSION").unwrap_or(crate::client_id::VERSION);
    #[cfg(not(feature = "update-test"))]
    let v = crate::client_id::VERSION;
    Version::parse(v).expect("this build's version")
}

fn keys() -> Vec<manifest::PublicKey> {
    #[cfg(feature = "update-test")]
    if let Ok(k) = std::env::var("PLOTWEB_UPDATE_TEST_KEY") {
        return manifest::parse_keys(&k).expect("test key");
    }
    manifest::parse_keys(KEYS).unwrap_or_default()
}

fn releases() -> String {
    #[cfg(feature = "update-test")]
    if let Ok(url) = std::env::var("PLOTWEB_UPDATE_TEST_URL") {
        return url;
    }
    crate::pages::settings::RELEASES_URL.to_string()
}

/// Whether the release workflow made this build, for a tag.
fn official() -> bool {
    cfg!(feature = "update-test") || option_env!("PLOTWEB_SELF_UPDATE") == Some("1")
}

fn updates_dir() -> Option<PathBuf> {
    Some(crate::platform::native_data_dir()?.join("updates"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packaging {
    AppImage,
    Binary,
}

impl Packaging {
    fn name(self) -> &'static str {
        match self {
            Packaging::AppImage => "appimage",
            Packaging::Binary => "binary",
        }
    }
}

/// The file the user starts. `$APPIMAGE` counts only if this program really runs out of
/// that AppImage: a terminal or editor that is one passes its own on to what it starts.
fn installed_file(exe: &Path, appimage: Option<PathBuf>, appdir: Option<PathBuf>) -> (PathBuf, Packaging) {
    match (appimage, appdir) {
        (Some(file), Some(dir)) if dir.is_absolute() && exe.starts_with(&dir) => (file, Packaging::AppImage),
        _ => (exe.to_path_buf(), Packaging::Binary),
    }
}

/// Places a package manager owns, whoever may write there.
fn is_managed(target: &Path) -> bool {
    let under = |p: &str| target.starts_with(p);
    (under("/usr") && !under("/usr/local")) || ["/nix", "/gnu", "/snap", "/app"].iter().any(|p| under(p))
}

fn is_root() -> bool {
    #[cfg(unix)]
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    return unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    false
}

/// Whether a file can be made beside `target`, which is what replacing it takes.
fn can_replace(target: &Path) -> bool {
    let Some(name) = target.file_name() else { return false };
    let probe = target.with_file_name(format!(".{}.{}", name.to_string_lossy(), std::process::id()));
    let made = fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    if made {
        let _ = fs::remove_file(&probe);
    }
    made && target.is_file()
}

/// The updater of the copy at `target`, with its staging directory made.
fn machine_for(target: PathBuf, packaging: Packaging) -> Result<Machine, Why> {
    let updates = updates_dir().ok_or(Why::Unknown)?;
    if target.starts_with(&updates) {
        return Err(Why::Unknown);
    }
    let id = ring::digest::digest(&ring::digest::SHA256, target.as_os_str().as_encoded_bytes());
    let dir = updates.join(&hex::encode(id)[..16]);
    fs::create_dir_all(&dir).map_err(|e| {
        log::warn!("update: no staging directory: {e}");
        Why::Unknown
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(Machine {
        dir,
        target,
        running: version(),
        keys: keys(),
        platform: PLATFORM,
        packaging: packaging.name(),
        #[cfg(test)]
        power: i64::MAX.into(),
    })
}

fn this_copy() -> Result<Machine, Why> {
    if !official() {
        return Err(Why::OwnBuild);
    }
    let exe = std::env::current_exe().map_err(|_| Why::Unknown)?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let (target, packaging) = installed_file(&exe, env("APPIMAGE"), env("APPDIR"));
    if is_root() || is_managed(&target) {
        return Err(Why::Managed);
    }
    machine_for(target, packaging)
}

/// The copy that started this process to try it, if one did.
fn trying_for() -> Option<Machine> {
    let target = PathBuf::from(std::env::var_os(TRIAL_ENV)?);
    // SAFETY: called first thing in `main`, before any thread is started.
    unsafe { std::env::remove_var(TRIAL_ENV) };
    let exe = std::env::current_exe().ok()?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let (file, packaging) = installed_file(&exe, env("APPIMAGE"), env("APPDIR"));
    let machine = machine_for(target, packaging).ok()?;
    let ours = fs::canonicalize(&machine.dir).ok()? == fs::canonicalize(file.parent()?).ok()?;
    (ours && machine.is_trial()).then_some(machine)
}

// ── The app's life ──────────────────────────────────────────────────────────

/// First thing in `main`: put a staged update in, if there is one.
pub fn at_start() -> Start {
    if let Some(machine) = trying_for() {
        log::info!("update: {} is being tried in place of {}", machine.running, machine.target.display());
        #[cfg(feature = "update-test")]
        test_failure("start");
        let _ = UPDATER.set(Updater { machine: Ok(machine), trial: true, settled: Mutex::new(false) });
        return Start::Here;
    }
    #[cfg(feature = "update-test")]
    test_failure("start");

    let machine = this_copy();
    let mut start = Start::Here;
    if let Ok(machine) = &machine {
        // Alone? Then this may be the start that puts an update in. Another instance is
        // still the old version, and two versions never run on the same documents.
        match machine::open_lock(&machine.dir.join("running.lock")) {
            Ok(lock) => {
                if lock.try_lock().is_ok() {
                    let may = enabled() && can_replace(&machine.target);
                    start = machine.at_start(may, |file| try_build(machine, file));
                    let _ = lock.unlock();
                }
            }
            Err(e) => log::warn!("update: {e}"),
        }
        if let Phase::Ready { candidate, .. } = machine.load().phase {
            set_status(Status::Ready(candidate.version));
        }
    }
    let _ = UPDATER.set(Updater { machine, trial: false, settled: Mutex::new(false) });
    start
}

/// Start `file` as the application and wait until it is that, or has failed.
fn try_build(machine: &Machine, file: &Path) -> Trial {
    let alive = match machine::open_lock(&machine.dir.join(ALIVE)) {
        Ok(f) => f,
        Err(e) => return Trial::Failed(e.to_string()),
    };
    let mut cmd = Command::new(file);
    cmd.args(std::env::args_os().skip(1)).env(TRIAL_ENV, &machine.target);
    // What this AppImage's runtime set is about this one, not the one being started.
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    for k in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        cmd.env_remove(k);
    }
    if let (Some(dir), Some(paths)) = (appdir, std::env::var_os("LD_LIBRARY_PATH")) {
        let kept = std::env::split_paths(&paths).filter(|p| !p.starts_with(&dir));
        match std::env::join_paths(kept) {
            Ok(p) if !p.is_empty() => cmd.env("LD_LIBRARY_PATH", p),
            _ => cmd.env_remove("LD_LIBRARY_PATH"),
        };
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Trial::Failed(e.to_string()),
    };
    // It records its own success; from then on its state is no longer `Trying`.
    let took_over = || !matches!(machine.load().phase, Phase::Trying { .. });
    let since = Instant::now();
    let mut page_up = false;
    loop {
        if took_over() {
            return Trial::TookOver;
        }
        match child.try_wait() {
            // Closed by its user before it settled: then the app is closed.
            Ok(Some(status)) if took_over() || (status.success() && page_up) => return Trial::TookOver,
            Ok(Some(status)) => return Trial::Failed(status.to_string()),
            Ok(None) => {}
            Err(e) => return Trial::Failed(e.to_string()),
        }
        if !page_up {
            page_up = matches!(alive.try_lock(), Err(fs::TryLockError::WouldBlock));
            let _ = alive.unlock();
            if !page_up && since.elapsed() > PAGE_WITHIN {
                let _ = child.kill();
                let _ = child.wait();
                return Trial::Failed("it showed no page".into());
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The app's page is up.
pub fn mounted() {
    let Some(updater) = UPDATER.get() else { return };
    if updater.trial
        && let Ok(machine) = &updater.machine
        && let Ok(file) = machine::open_lock(&machine.dir.join(ALIVE))
        && file.lock().is_ok()
    {
        // Held until this process ends.
        std::mem::forget(file);
    }
    #[cfg(feature = "update-test")]
    test_failure("page");
    // From the event loop, so it says that the loop still turns.
    rinch_core::set_timeout(SETTLE_MS, || {
        std::thread::spawn(|| {
            settle(Duration::from_secs(30));
            watch();
        });
    });
}

/// The app was closed the ordinary way: whatever it was, it worked.
pub fn closed() {
    settle(Duration::from_secs(3));
}

fn settle(patience: Duration) {
    let Some(updater) = UPDATER.get() else { return };
    let mut settled = updater.settled.lock().unwrap();
    if std::mem::replace(&mut *settled, true) {
        return;
    }
    if let Ok(machine) = &updater.machine {
        let done = machine.stayed_up().and_then(|()| if updater.trial { machine.install(patience) } else { Ok(()) });
        match done {
            Ok(()) if updater.trial => log::info!("update: {} is installed", machine.running),
            Ok(()) => {}
            Err(e) => log::warn!("update: {e}"),
        }
    }
}

// ── Looking for a newer version ─────────────────────────────────────────────

/// Look now and then, for as long as the app runs.
fn watch() {
    let Some(updater) = UPDATER.get() else { return };
    if let Ok(machine) = &updater.machine {
        let held = machine::open_lock(&machine.dir.join("running.lock")).and_then(|f| f.lock_shared().map(|()| f));
        match held {
            Ok(f) => *RUNNING.lock().unwrap() = Some(f),
            Err(e) => return log::warn!("update: switched off, no locks here: {e}"),
        }
    }
    match manifest::parse_keys(KEYS) {
        Err(e) => return log::warn!("update: switched off, update-key.pub: {e}"),
        Ok(_) if keys().is_empty() => {
            return log::info!("update: switched off, this build has no update key");
        }
        Ok(_) => {}
    }
    let mut due = Instant::now() + first_check();
    loop {
        std::thread::sleep(due.saturating_duration_since(Instant::now()).min(Duration::from_secs(60)));
        if Instant::now() < due || !enabled() {
            continue;
        }
        due = Instant::now()
            + match check(&updater.machine) {
                Ok(()) => CHECK_EVERY,
                Err(e) => {
                    log::info!("update: looked, but: {e}");
                    RETRY_AFTER
                }
            };
    }
}

fn first_check() -> Duration {
    #[cfg(feature = "update-test")]
    if std::env::var_os("PLOTWEB_UPDATE_TEST_URL").is_some() {
        return Duration::from_secs(1);
    }
    FIRST_CHECK
}

fn agent() -> ureq::Agent {
    let secs = |s| Some(Duration::from_secs(s));
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            // Redirects too: GitHub's downloads go through one.
            .https_only(!cfg!(feature = "update-test"))
            .user_agent("PlotWeb")
            .timeout_connect(secs(30))
            .timeout_recv_response(secs(60))
            .timeout_per_read(secs(60))
            .timeout_global(secs(60 * 60))
            .build(),
    )
}

fn check(machine: &Result<Machine, Why>) -> Result<(), String> {
    let agent = agent();
    let base = releases();
    let mut signed = String::new();
    get(&agent, &format!("{base}/latest/download/{}", manifest::FILE), manifest::MAX_BYTES)?
        .read_to_string(&mut signed)
        .map_err(|e| e.to_string())?;
    let manifest = Manifest::open(&signed, &keys())?;
    let version = manifest.version.to_string();
    if !manifest.is_newer_than(&self::version()) {
        set_status(Status::Quiet);
        return Ok(());
    }

    let by_hand = |why| {
        log::info!("update: {version} is available; this copy does not take it: {why:?}");
        set_status(Status::ByHand(version.clone(), why));
        Ok(())
    };
    let machine = match machine {
        Ok(m) => m,
        Err(why) => return by_hand(*why),
    };
    if machine.load().failed.contains(&version) {
        return by_hand(Why::DidNotStart);
    }
    if manifest.asset(PLATFORM, machine.packaging).is_none() {
        return by_hand(Why::NoBuild);
    }
    if !can_replace(&machine.target) {
        return by_hand(Why::NotWritable);
    }

    let before = STATUS.lock().unwrap().clone();
    let staged = machine.stage(&signed, |asset, out| {
        set_status(Status::Downloading(version.clone()));
        // From that version's own release: "latest" may have moved on meanwhile.
        let url = format!("{base}/download/desktop-v{version}/{}", asset.file);
        let mut body = get(&agent, &url, asset.size + 1).map_err(io::Error::other)?;
        io::copy(&mut body, out).map(drop)
    });
    match staged {
        Ok(new) => {
            if let Phase::Ready { candidate, .. } = machine.load().phase {
                if new {
                    log::info!("update: {version} is ready for the next start");
                }
                set_status(Status::Ready(candidate.version));
            }
            Ok(())
        }
        Err(e) => {
            set_status(before);
            Err(e.to_string())
        }
    }
}

/// The body at `url`, of which at most `limit` bytes are read.
fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<impl Read, String> {
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    Ok(response.into_body().into_with_config().limit(limit).reader())
}

/// Test builds: fail on purpose. `PLOTWEB_UPDATE_TEST_FAIL=<version>:<start|page>`.
#[cfg(feature = "update-test")]
fn test_failure(at: &str) {
    if std::env::var("PLOTWEB_UPDATE_TEST_FAIL").is_ok_and(|v| v == format!("{}:{at}", version())) {
        log::error!("update-test: failing at {at}");
        std::process::exit(42);
    }
}
