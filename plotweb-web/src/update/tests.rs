use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use ring::signature::{Ed25519KeyPair, KeyPair};
use semver::Version;

use super::machine::{Machine, Phase, Start, Trial, MAX_ATTEMPTS, MAX_STARTS};
use super::manifest::{self, Manifest, PublicKey};
use super::{Packaging, Status, Why};

const OLD: &[u8] = b"the old build";
const NEW: &[u8] = b"the new build, somewhat longer";

/// A key made for one test and gone with it.
struct Signer(Ed25519KeyPair);

impl Signer {
    fn new() -> Self {
        let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        Self(Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap())
    }
    fn public(&self) -> PublicKey {
        self.0.public_key().as_ref().try_into().unwrap()
    }
    fn sign(&self, payload: &str) -> String {
        format!("plotweb-update-v1 {}\n{payload}", hex::encode(self.0.sign(payload.as_bytes())))
    }
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes))
}

fn payload(version: &str, platform: &str, body: &[u8]) -> String {
    serde_json::json!({
        "product": "plotweb-desktop",
        "version": version,
        "assets": [{
            "platform": platform, "packaging": "binary", "file": "PlotWeb-linux-x86_64.bin",
            "size": body.len(), "sha256": sha(body),
        }],
    })
    .to_string()
}

// ── The manifest ────────────────────────────────────────────────────────────

#[test]
fn a_signed_manifest_reads_back() {
    let key = Signer::new();
    let m = Manifest::open(&key.sign(&payload("0.3.0", "linux-x86_64", NEW)), &[key.public()]).unwrap();
    assert_eq!(m.version, Version::new(0, 3, 0));
    assert_eq!(m.asset("linux-x86_64", "binary").unwrap().size, NEW.len() as u64);
    assert!(m.asset("windows-x86_64", "binary").is_none());
    assert!(m.asset("linux-x86_64", "appimage").is_none());
}

#[test]
fn only_a_known_key_is_believed() {
    let (ours, next, other) = (Signer::new(), Signer::new(), Signer::new());
    let text = payload("0.3.0", "linux-x86_64", NEW);
    assert!(Manifest::open(&other.sign(&text), &[ours.public()]).is_err());
    assert!(Manifest::open(&ours.sign(&text), &[]).is_err(), "no key accepts nothing");
    // Both keys of a rotation are good.
    for signer in [&ours, &next] {
        assert!(Manifest::open(&signer.sign(&text), &[ours.public(), next.public()]).is_ok());
    }
}

#[test]
fn a_changed_or_cut_manifest_is_refused() {
    let key = Signer::new();
    let signed = key.sign(&payload("0.3.0", "linux-x86_64", NEW));
    let keys = [key.public()];
    assert!(Manifest::open(&signed.replace("0.3.0", "0.4.0"), &keys).is_err());
    assert!(Manifest::open(&signed.replace("linux", "winds"), &keys).is_err());
    assert!(Manifest::open(&format!("{signed} "), &keys).is_err());
    for cut in 0..signed.len() {
        assert!(Manifest::open(&signed[..cut], &keys).is_err(), "cut at {cut}");
    }
}

#[test]
fn a_signed_but_senseless_manifest_is_refused() {
    let key = Signer::new();
    let good = payload("0.3.0", "linux-x86_64", NEW);
    let size = format!("\"size\":{}", NEW.len());
    assert!(good.contains(&size));
    for bad in [
        good.replace("plotweb-desktop", "something-else"),
        good.replace("0.3.0", "three"),
        good.replace("PlotWeb-linux-x86_64.bin", "../PlotWeb"),
        good.replace("PlotWeb-linux-x86_64.bin", "a?b"),
        good.replace(&sha(NEW), "abc"),
        good.replace(&size, "\"size\":0"),
        good.replace(&size, "\"size\":99999999999"),
    ] {
        assert_ne!(bad, good);
        assert!(Manifest::open(&key.sign(&bad), &[key.public()]).is_err(), "{bad}");
    }
}

#[test]
fn only_a_strictly_newer_version_counts() {
    let key = Signer::new();
    let running = Version::new(0, 3, 0);
    for (v, newer) in [
        ("0.3.1", true), ("0.10.0", true), ("1.0.0", true),
        ("0.3.0", false), ("0.2.9", false), ("0.3.0-rc.1", false), ("0.3.0+later", false),
    ] {
        let m = Manifest::open(&key.sign(&payload(v, "linux-x86_64", NEW)), &[key.public()]).unwrap();
        assert_eq!(m.is_newer_than(&running), newer, "{v}");
    }
}

#[test]
fn the_committed_key_file_reads() {
    manifest::parse_keys(super::KEYS).expect("update-key.pub holds keys and comments only");
    assert!(manifest::parse_keys("abc").is_err());
    let line = "ab".repeat(32);
    assert_eq!(manifest::parse_keys(&format!("# x\n\n{line} # why\n")).unwrap(), [[0xab; 32]]);
}

/// The release workflow's script and this verifier agree. The key is made here by
/// openssl, as `desktop-update-key.sh` makes the real one.
#[cfg(unix)]
#[test]
fn the_release_script_signs_what_the_app_accepts() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    let sh = |cmd: &str| {
        let out = Command::new("bash").args(["-c", cmd]).current_dir(dir.path()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let secret = sh("openssl genpkey -algorithm ed25519 -outform DER -out k && base64 -w0 k");
    let public = sh("openssl pkey -inform DER -in k -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \\n'");
    fs::write(at("key.pub"), format!("# test\n{public}\n")).unwrap();
    fs::create_dir(at("dist")).unwrap();
    for f in ["PlotWeb-linux-x86_64.AppImage", "PlotWeb-linux-x86_64.bin", "PlotWeb-windows-x86_64.exe"] {
        fs::write(at("dist").join(f), f).unwrap();
    }
    let sign = |secret: &str| {
        let _ = fs::remove_file(at("dist").join(manifest::FILE));
        Command::new("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/sign-desktop-update.sh"))
            .arg(at("dist")).arg("0.3.0").arg(at("key.pub"))
            .env("PLOTWEB_UPDATE_SIGNING_KEY", secret)
            .output()
            .unwrap()
    };
    let out = sign(&secret);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{said}");
    assert!(!said.contains(&secret));
    let keys = manifest::parse_keys(&fs::read_to_string(at("key.pub")).unwrap()).unwrap();
    let m = Manifest::open(&fs::read_to_string(at("dist").join(manifest::FILE)).unwrap(), &keys).unwrap();
    assert_eq!(m.version, Version::new(0, 3, 0));
    for (platform, packaging, file) in [
        ("linux-x86_64", "appimage", "PlotWeb-linux-x86_64.AppImage"),
        ("linux-x86_64", "binary", "PlotWeb-linux-x86_64.bin"),
        ("windows-x86_64", "binary", "PlotWeb-windows-x86_64.exe"),
    ] {
        let a = m.asset(platform, packaging).unwrap();
        assert_eq!((a.file.as_str(), a.size, &a.sha256), (file, file.len() as u64, &sha(file.as_bytes())));
    }

    // A key in place but no secret, or another key's: no release, and no manifest.
    let other = sh("openssl genpkey -algorithm ed25519 -outform DER | base64 -w0");
    for secret in ["", other.as_str(), "nonsense"] {
        assert!(!sign(secret).status.success());
        assert!(!at("dist").join(manifest::FILE).exists());
    }
    // Neither: a release without a manifest. A secret with no key to match: refused.
    fs::write(at("key.pub"), "# none\n").unwrap();
    assert!(sign("").status.success());
    assert!(!at("dist").join(manifest::FILE).exists());
    assert!(!sign(&other).status.success());
}

// ── The machine ─────────────────────────────────────────────────────────────

/// A computer with PlotWeb on it: an installed file, a staging directory, and what each
/// build does when it is started.
struct Computer {
    dir: tempfile::TempDir,
    key: Signer,
    started: RefCell<Vec<Vec<u8>>>,
}

impl Computer {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("staging")).unwrap();
        fs::write(dir.path().join("PlotWeb"), OLD).unwrap();
        Self { dir, key: Signer::new(), started: RefCell::default() }
    }
    fn target(&self) -> PathBuf {
        self.dir.path().join("PlotWeb")
    }
    fn installed(&self) -> Vec<u8> {
        fs::read(self.target()).unwrap()
    }
    fn staged_files(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.dir.path().join("staging"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| !n.ends_with(".lock") && n != "state.json")
            .collect();
        v.sort();
        v
    }
    fn running(&self, version: &str) -> Machine {
        Machine {
            dir: self.dir.path().join("staging"),
            target: self.target(),
            running: Version::parse(version).unwrap(),
            keys: vec![self.key.public()],
            platform: "linux-x86_64",
            packaging: "binary",
            power: i64::MAX.into(),
        }
    }
    fn manifest(&self, version: &str) -> String {
        self.key.sign(&payload(version, "linux-x86_64", NEW))
    }
    fn stage(&self, m: &Machine) -> std::io::Result<bool> {
        m.stage(&self.manifest("0.3.0"), |_, out| out.write_all(NEW))
    }
    /// What the installed file's bytes are the build of.
    fn installed_version(&self) -> &'static str {
        match self.installed() {
            b if b == OLD => "0.2.0",
            b if b == NEW => "0.3.0",
            b => panic!("the installed file is neither build: {b:?}"),
        }
    }
    /// A user starts PlotWeb and it stays up, unless the build started is `broken`.
    /// `power` is how many changes to the disk are made before a power cut. Returns the
    /// version that ended up on the screen.
    fn start(&self, broken: &[&str], power: i64) -> Option<String> {
        let version = self.installed_version();
        if broken.contains(&version) {
            // It runs far enough to count its own start.
            let m = self.running(version);
            m.power.store(power, Ordering::SeqCst);
            return match m.at_start(true, |f| self.try_file(f, broken, power)) {
                Start::HandedOver => Some(if version == "0.3.0" { "0.2.0" } else { "0.3.0" }.into()),
                Start::Here => None,
            };
        }
        let m = self.running(version);
        m.power.store(power, Ordering::SeqCst);
        match m.at_start(true, |f| self.try_file(f, broken, power)) {
            Start::HandedOver => {
                let other = if version == "0.3.0" { "0.2.0" } else { "0.3.0" };
                Some(other.to_string())
            }
            Start::Here => {
                let _ = m.stayed_up();
                Some(version.to_string())
            }
        }
    }
    fn try_file(&self, file: &Path, broken: &[&str], power: i64) -> Trial {
        let bytes = fs::read(file).unwrap();
        let version = if bytes == NEW { "0.3.0" } else { "0.2.0" };
        assert!(bytes == NEW || bytes == OLD, "a damaged build was started");
        self.started.borrow_mut().push(bytes);
        if broken.contains(&version) {
            return Trial::Failed("exit 1".into());
        }
        let m = self.running(version);
        m.power.store(power, Ordering::SeqCst);
        assert!(m.is_trial());
        if m.stayed_up().is_err() {
            return Trial::Failed("power cut".into());
        }
        let _ = m.install(Duration::ZERO);
        Trial::TookOver
    }
}

const ALL: i64 = i64::MAX;

#[test]
fn an_update_goes_in_at_the_next_start_and_settles_at_the_one_after() {
    let pc = Computer::new();
    let m = pc.running("0.2.0");
    assert!(pc.stage(&m).unwrap());
    assert!(!pc.stage(&m).unwrap(), "already here");
    assert_eq!(pc.installed(), OLD, "nothing changes under a running app");

    assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"));
    assert_eq!(pc.installed(), NEW);
    let m = pc.running("0.3.0");
    assert!(matches!(m.load().phase, Phase::Installed { previous: Some(_), starts: 0, .. }));

    assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"));
    assert_eq!(m.load().phase, Phase::Idle);
    assert!(pc.staged_files().is_empty(), "{:?}", pc.staged_files());
    assert_eq!(pc.started.borrow().len(), 1);
    assert!(!pc.stage(&m).unwrap(), "not newer than itself");
}

#[test]
fn a_build_that_does_not_start_never_becomes_the_installed_one() {
    let pc = Computer::new();
    pc.stage(&pc.running("0.2.0")).unwrap();
    for _ in 0..5 {
        assert_eq!(pc.start(&["0.3.0"], ALL).as_deref(), Some("0.2.0"));
        assert_eq!(pc.installed(), OLD);
    }
    assert_eq!(pc.started.borrow().len() as u32, MAX_ATTEMPTS, "then it is left alone");
    let m = pc.running("0.2.0");
    assert_eq!(m.load().failed, ["0.3.0"]);
    assert!(!pc.stage(&m).unwrap(), "and not downloaded again");
    assert!(pc.staged_files().is_empty());
    // The version after it is another matter.
    assert!(m.stage(&pc.manifest("0.3.1"), |_, out| out.write_all(NEW)).unwrap());
}

#[test]
fn an_installed_build_that_keeps_dying_gives_way_to_the_previous_one() {
    let pc = Computer::new();
    pc.stage(&pc.running("0.2.0")).unwrap();
    assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"));
    for _ in 0..MAX_STARTS {
        assert_eq!(pc.start(&["0.3.0"], ALL), None);
        assert_eq!(pc.installed(), NEW);
    }
    assert_eq!(pc.start(&["0.3.0"], ALL).as_deref(), Some("0.2.0"));
    assert_eq!(pc.installed(), OLD);
    let m = pc.running("0.2.0");
    assert_eq!(m.load().failed, ["0.3.0"]);
    assert!(!pc.stage(&m).unwrap());
    assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.2.0"));
}

#[test]
fn one_good_start_settles_an_installed_build() {
    let pc = Computer::new();
    pc.stage(&pc.running("0.2.0")).unwrap();
    pc.start(&[], ALL);
    for _ in 0..MAX_STARTS {
        assert_eq!(pc.start(&["0.3.0"], ALL), None);
    }
    // It was going to be taken back, but this start went well: the previous build does
    // not start either, so this one goes on.
    pc.running("0.3.0").at_start(true, |_| Trial::Failed("no".into()));
    pc.running("0.3.0").stayed_up().unwrap();
    assert_eq!(pc.running("0.3.0").load().phase, Phase::Idle);
    assert_eq!(pc.installed(), NEW);
}

/// Cut the power at every change to the disk there is, in every part of an update and of
/// a rollback. The installed file must always be one whole build, and simply starting the
/// app again must always end in the same place.
#[test]
fn a_power_cut_anywhere_leaves_an_app_and_the_update_still_lands() {
    let mut cuts = 0;
    for at in 0.. {
        let pc = Computer::new();
        let m = pc.running("0.2.0");
        m.power.store(at, Ordering::SeqCst);
        let whole = pc.stage(&m).is_ok();
        assert_eq!(pc.installed(), OLD);
        // The next session downloads it if it is not there.
        assert_eq!(pc.start(&[], ALL).as_deref(), Some(if whole { "0.3.0" } else { "0.2.0" }));
        if !whole {
            cuts += 1;
            let _ = pc.stage(&pc.running("0.2.0"));
            assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"), "staging cut at {at}");
        }
        assert_eq!(pc.installed(), NEW);
        if whole {
            break;
        }
    }
    for at in 0.. {
        let pc = Computer::new();
        pc.stage(&pc.running("0.2.0")).unwrap();
        pc.start(&[], at);
        let landed = pc.installed_version(); // panics unless it is one whole build
        for _ in 0..3 {
            pc.start(&[], ALL);
        }
        assert_eq!(pc.installed(), NEW, "cut at {at}");
        let state = pc.running("0.3.0").load();
        assert_eq!((state.phase, state.failed), (Phase::Idle, vec![]), "cut at {at}");
        assert!(pc.staged_files().is_empty(), "cut at {at}: {:?}", pc.staged_files());
        assert_eq!(fs::read_dir(pc.dir.path()).unwrap().count(), 2, "nothing left beside the app");
        if landed == "0.3.0" && at > 40 {
            break;
        }
        cuts += 1;
    }
    for at in 0..40 {
        let pc = Computer::new();
        pc.stage(&pc.running("0.2.0")).unwrap();
        pc.start(&[], ALL);
        for _ in 0..MAX_STARTS {
            pc.start(&["0.3.0"], ALL);
        }
        pc.start(&["0.3.0"], at);
        pc.installed_version();
        for _ in 0..MAX_STARTS + 2 {
            pc.start(&["0.3.0"], ALL);
        }
        assert_eq!(pc.installed(), OLD, "rollback cut at {at}");
        assert_eq!(pc.running("0.2.0").load().failed, ["0.3.0"], "rollback cut at {at}");
        cuts += 1;
    }
    assert!(cuts > 60, "only {cuts} cuts were made");
}

#[test]
fn a_download_that_is_not_the_signed_file_is_not_kept() {
    let pc = Computer::new();
    let m = pc.running("0.2.0");
    let signed = pc.manifest("0.3.0");
    let mut longer = NEW.to_vec();
    longer.push(0);
    let mut other = NEW.to_vec();
    other[0] ^= 1;
    for body in [&NEW[..NEW.len() - 1], &longer, &other, b""] {
        assert!(m.stage(&signed, |_, out| out.write_all(body)).is_err());
        assert!(pc.staged_files().is_empty());
        assert_eq!(m.load().phase, Phase::Idle);
    }
    // A stream with no end is cut off at the promised size.
    let mut taken = 0u64;
    let endless = m.stage(&signed, |_, out| loop {
        out.write_all(&[0; 7])?;
        taken += 7;
    });
    assert!(endless.is_err());
    assert!(taken <= NEW.len() as u64);
    assert!(pc.stage(&m).unwrap(), "and the real one still goes in");
}

#[test]
fn nothing_is_staged_that_is_not_for_this_app() {
    let pc = Computer::new();
    let never = |_: &manifest::Asset, _: &mut dyn Write| panic!("downloaded");
    let m = pc.running("0.3.0");
    assert!(!m.stage(&pc.manifest("0.3.0"), never).unwrap(), "the same version");
    assert!(!m.stage(&pc.manifest("0.2.0"), never).unwrap(), "an older one");
    let m = pc.running("0.2.0");
    assert!(m.stage(&pc.key.sign(&payload("0.3.0", "windows-x86_64", NEW)), never).is_err());
    assert!(m.stage(&Signer::new().sign(&payload("0.3.0", "linux-x86_64", NEW)), never).is_err());
}

#[test]
fn a_staged_file_changed_since_is_not_started() {
    for damage in 0..4 {
        let pc = Computer::new();
        let mut m = pc.running("0.2.0");
        pc.stage(&m).unwrap();
        let file = m.dir.join("plotweb-0.3.0");
        let state = m.dir.join("state.json");
        match damage {
            0 => fs::write(&file, b"something else").unwrap(),
            1 => fs::remove_file(&file).unwrap(),
            // The state says the changed file is the right one; the signature does not.
            2 => {
                fs::write(&file, OLD).unwrap();
                let text = fs::read_to_string(&state).unwrap();
                let text = text.replacen(&sha(NEW), &sha(OLD), 1).replace(
                    &format!("\"size\":{},\"sha256\":\"{}", NEW.len(), sha(OLD)),
                    &format!("\"size\":{},\"sha256\":\"{}", OLD.len(), sha(OLD)),
                );
                fs::write(&state, text).unwrap();
            }
            // The key was withdrawn.
            _ => m.keys = vec![Signer::new().public()],
        }
        assert_eq!(m.at_start(true, |_| panic!("started")), Start::Here, "damage {damage}");
        assert_eq!(m.load().phase, Phase::Idle, "damage {damage}");
        assert_eq!(pc.installed(), OLD);
    }
}

#[test]
fn switched_off_it_waits_and_a_version_put_there_by_hand_wins() {
    let pc = Computer::new();
    let m = pc.running("0.2.0");
    pc.stage(&m).unwrap();
    assert_eq!(m.at_start(false, |_| panic!("started")), Start::Here);
    assert!(matches!(m.load().phase, Phase::Ready { attempts: 0, .. }));
    // The user put 0.4.0 there: the staged 0.3.0 is dropped, not put over it.
    let newer = pc.running("0.4.0");
    assert_eq!(newer.at_start(true, |_| panic!("started")), Start::Here);
    assert_eq!(newer.load().phase, Phase::Idle);
    assert!(pc.staged_files().is_empty());
}

#[test]
fn an_unreadable_state_is_a_clean_slate() {
    let pc = Computer::new();
    let m = pc.running("0.2.0");
    pc.stage(&m).unwrap();
    fs::write(m.dir.join("state.json"), b"{\"phase\":{\"Fut").unwrap();
    assert_eq!(m.at_start(true, |_| panic!("started")), Start::Here);
    assert!(pc.stage(&m).unwrap());
    assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"));
}

#[test]
fn two_instances_do_not_stage_at_once() {
    let pc = Computer::new();
    let (a, b) = (pc.running("0.2.0"), pc.running("0.2.0"));
    let staged = a.stage(&pc.manifest("0.3.0"), |_, out| {
        assert!(pc.stage(&b).is_err(), "the other one is at it");
        out.write_all(NEW)
    });
    assert!(staged.unwrap());
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let pc = Computer::new();
    assert!(super::can_replace(&pc.target()));
    pc.stage(&pc.running("0.2.0")).unwrap();
    let dir = pc.dir.path().to_path_buf();
    // The state file is in a directory of its own, so only the install fails.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    let can = super::can_replace(&pc.target());
    pc.start(&[], ALL);
    let installed = pc.installed();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    if !super::is_root() {
        assert!(!can);
        assert_eq!(installed, OLD);
        // Writable again: it goes in.
        assert_eq!(pc.start(&[], ALL).as_deref(), Some("0.3.0"));
        assert_eq!(pc.installed(), NEW);
    }
}

// ── Which copy, and what Settings says ──────────────────────────────────────

#[test]
fn another_programs_appimage_is_not_ours() {
    let p = |s: &str| Some(PathBuf::from(s));
    let mounted = Path::new("/tmp/.mount_PlotWeXY/usr/bin/plotweb");
    assert_eq!(
        super::installed_file(mounted, p("/home/a/PlotWeb.AppImage"), p("/tmp/.mount_PlotWeXY")),
        (PathBuf::from("/home/a/PlotWeb.AppImage"), Packaging::AppImage)
    );
    // Started from a terminal that is itself an AppImage.
    let bare = Path::new("/home/a/bin/plotweb-web");
    for dir in ["/tmp/.mount_Editor", ""] {
        assert_eq!(
            super::installed_file(bare, p("/home/a/Editor.AppImage"), p(dir)),
            (bare.to_path_buf(), Packaging::Binary)
        );
    }
}

#[test]
fn a_package_managers_files_are_left_to_it() {
    for p in ["/usr/bin/plotweb", "/nix/store/x/bin/plotweb", "/app/bin/plotweb", "/snap/plotweb/1/plotweb"] {
        assert!(super::is_managed(Path::new(p)), "{p}");
    }
    for p in ["/usr/local/bin/plotweb", "/home/a/PlotWeb.AppImage", "/opt/plotweb/plotweb"] {
        assert!(!super::is_managed(Path::new(p)), "{p}");
    }
}

#[test]
fn settings_says_what_there_is_to_say() {
    let v = || "0.3.0".to_string();
    assert_eq!(super::say(&Status::Quiet, true), None);
    assert_eq!(
        super::say(&Status::Ready(v()), true).unwrap(),
        "Version 0.3.0 is ready. It will be used the next time you start PlotWeb."
    );
    assert_eq!(super::say(&Status::Ready(v()), false), None);
    for why in [Why::OwnBuild, Why::Managed, Why::NotWritable, Why::Unknown, Why::NoBuild, Why::DidNotStart] {
        let said = super::say(&Status::ByHand(v(), why), true).unwrap();
        assert!(said.starts_with("Version 0.3.0 is available") && !said.contains("next time"), "{said}");
    }
}

/// A test's own build must never look like one that may replace itself.
#[cfg(not(feature = "update-test"))]
#[test]
fn a_build_made_here_does_not_replace_itself() {
    assert!(!super::official());
}
