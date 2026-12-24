#!/usr/bin/env python3
"""Drive the desktop updater end to end on Linux: real builds, a throwaway key, a local
server, scratch directories and a virtual display (Xvfb). Nothing of this computer's own
PlotWeb is read or written. What it covers is in the scenario names below.

    ./scripts/test-desktop-update.py <work dir> [--appimage-runtime ANY.AppImage]

Builds two debug builds with the `update-test` feature into the work directory first (kept
there for the next run; delete them to rebuild). With --appimage-runtime the scenarios run
a second time with real AppImages, made with mksquashfs and the runtime of the AppImage
named. Needs cargo, openssl and Xvfb. CARGO names the cargo command (e.g. a wrapper).
"""
import argparse, hashlib, http.server, json, os, shutil, signal, subprocess, sys, threading, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OLD, NEW = "0.9.1", "0.9.2"
ap = argparse.ArgumentParser()
ap.add_argument("work", type=Path)
ap.add_argument("--appimage-runtime", type=Path)
args = ap.parse_args()
work = args.work.resolve()
work.mkdir(parents=True, exist_ok=True)


def build(version):
    out = work / f"plotweb-{version}"
    if not out.exists():
        subprocess.run([*os.environ.get("CARGO", "cargo").split(), "build", "--features", "update-test"],
                       cwd=ROOT / "plotweb-web", check=True,
                       env={**os.environ, "PLOTWEB_UPDATE_TEST_VERSION": version})
        shutil.copy2(ROOT / "plotweb-web/target/debug/plotweb-web", out)
    return out


def appimage(binary):
    """A real AppImage of `binary`, on the runtime of the one given."""
    given = args.appimage_runtime.read_bytes()
    size = int(subprocess.check_output([str(args.appimage_runtime.resolve()), "--appimage-offset"]))
    out = work / f"{binary.name}.AppImage"
    if out.exists():
        return out
    app = work / "AppDir"
    shutil.rmtree(app, ignore_errors=True)
    (app / "usr/bin").mkdir(parents=True)
    shutil.copy2(binary, app / "usr/bin/plotweb")
    (app / "AppRun").write_text(
        '#!/bin/sh\nHERE="$(dirname "$(readlink -f "$0")")"\n'
        'export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\n'
        'exec "$HERE/usr/bin/plotweb" "$@"\n')
    (app / "AppRun").chmod(0o755)
    fs = work / "app.squashfs"
    fs.unlink(missing_ok=True)
    subprocess.run(["mksquashfs", app, fs, "-root-owned", "-noappend", "-quiet", "-no-progress"], check=True)
    out.write_bytes(given[:size] + fs.read_bytes())
    out.chmod(0o755)
    return out


class Server(http.server.ThreadingHTTPServer):
    def __init__(self):
        self.files, self.seen = {}, []
        super().__init__(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.serve_forever, daemon=True).start()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.seen.append((self.path, dict(self.headers)))
        body = self.server.files.get(self.path)
        self.send_response(200 if body is not None else 404)
        self.send_header("Content-Length", str(len(body or b"")))
        self.end_headers()
        self.wfile.write(body or b"")

    def log_message(self, *_):
        pass


sha = lambda b: hashlib.sha256(b).hexdigest()
secret = subprocess.check_output("openssl genpkey -algorithm ed25519 -outform DER | base64 -w0", shell=True, text=True)
public = subprocess.run("base64 -d | openssl pkey -inform DER -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \\n'",
                        shell=True, text=True, input=secret, stdout=subprocess.PIPE, check=True).stdout


class Computer:
    """A scratch home with PlotWeb OLD in it, and a release page of its own."""

    def __init__(self, name, old, kind):
        self.home = work / "homes" / f"{kind}-{name}"
        shutil.rmtree(self.home, ignore_errors=True)
        (self.home / "Apps").mkdir(parents=True)
        self.kind = kind
        self.app = self.home / "Apps" / ("PlotWeb.AppImage" if kind == "appimage" else "plotweb-web")
        shutil.copy2(old, self.app)
        self.server, self.procs = Server(), []
        self.log = self.home / "state/plotweb/plotweb.log"

    def release(self, version, body, tamper=lambda signed: signed):
        dist = self.home / "dist"
        shutil.rmtree(dist, ignore_errors=True)
        dist.mkdir()
        ours = "PlotWeb-linux-x86_64." + ("AppImage" if self.kind == "appimage" else "bin")
        for f in ["PlotWeb-linux-x86_64.AppImage", "PlotWeb-linux-x86_64.bin", "PlotWeb-windows-x86_64.exe"]:
            (dist / f).write_bytes(body if f == ours else b"another platform's file")
        (self.home / "key.pub").write_text(public + "\n")
        subprocess.run([ROOT / "scripts/sign-desktop-update.sh", dist, version, self.home / "key.pub"], check=True,
                       stdout=subprocess.DEVNULL, env={**os.environ, "PLOTWEB_UPDATE_SIGNING_KEY": secret})
        signed = (dist / "PlotWeb-update.manifest").read_bytes()
        self.server.files = {f"/download/desktop-v{version}/{ours}": body,
                             "/latest/download/PlotWeb-update.manifest": tamper(signed)}

    def start(self, fail=""):
        env = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG")}
        env |= {"HOME": str(self.home), "XDG_DATA_HOME": str(self.home / "data"), "XDG_STATE_HOME": str(self.home / "state"),
                "XDG_CONFIG_HOME": str(self.home / "config"), "XDG_CACHE_HOME": str(self.home / "cache"),
                "XDG_RUNTIME_DIR": str(self.home / "run"), "DISPLAY": display,
                "PLOTWEB_SERVER": "http://127.0.0.1:9",  # nobody there: offline
                "PLOTWEB_UPDATE_TEST_URL": f"http://127.0.0.1:{self.server.server_port}",
                "PLOTWEB_UPDATE_TEST_KEY": public, "PLOTWEB_UPDATE_TEST_FAIL": fail}
        (self.home / "run").mkdir(mode=0o700, exist_ok=True)
        self.mark = len(self.text())
        p = subprocess.Popen([self.app], env=env, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.procs.append(p)
        return p

    def text(self):
        return self.log.read_text() if self.log.exists() else ""

    def wait(self, words, seconds=60):
        """Wait for `words` in what was logged since the last start."""
        end = time.time() + seconds
        while words not in self.text()[self.mark:]:
            if time.time() > end:
                raise AssertionError(f"never logged {words!r}; since the last start:\n{self.text()[self.mark:]}")
            time.sleep(0.1)

    def stop(self):
        """End every process of this computer: each start is a session of its own."""
        for p in self.procs:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait()
        self.procs = []
        time.sleep(0.5)

    def state(self):
        found = list((self.home / "data/plotweb/updates").glob("*/state.json"))
        return json.loads(found[0].read_text()) if found else {"phase": "Idle", "failed": []}

    def phase(self):
        p = self.state()["phase"]
        return p if isinstance(p, str) else next(iter(p))

    def until(self, what, seconds=40):
        end = time.time() + seconds
        while not what():
            assert time.time() < end, f"still {self.state()}\n{self.text()[self.mark:]}"
            time.sleep(0.1)

    def has(self, build):
        return sha(self.app.read_bytes()) == sha(build.read_bytes())

    def staged(self):
        """OLD runs, finds the release, and stages it."""
        p = self.start()
        self.wait("is ready for the next start")
        return p


def updates(pc, old, new):
    "stage, restart, and the new version is there and settles"
    pc.release(NEW, new.read_bytes())
    pc.staged()
    assert pc.has(old), "replaced under a running app"
    for path, headers in pc.server.seen:
        assert headers.get("user-agent", headers.get("User-Agent")) == "PlotWeb", headers
        extra = {k.lower() for k in headers} - {"host", "user-agent", "accept", "accept-encoding"}
        assert not extra, f"{path} also said {extra}"
    pc.stop()
    first = pc.start()
    pc.wait(f"{NEW} is installed")
    assert pc.has(new) and os.access(pc.app, os.X_OK)
    assert first.wait(10) == 0, "the old process ends"
    os.killpg(first.pid, 0)  # and the new one is running
    pc.stop()
    pc.start()
    pc.until(lambda: pc.phase() == "Idle")
    pc.stop()
    left = [f.name for f in (pc.home / "data/plotweb/updates").glob("*/*") if f.suffix != ".lock"]
    assert left == ["state.json"], left
    assert [f.name for f in pc.app.parent.iterdir()] == [pc.app.name]


def broken(pc, old, new):
    "builds that cannot start: the old version comes up instead, twice, then never again"
    for i, (body, fail) in enumerate([(b"#!/bin/sh\nexit 1\n", ""), (b"\x7fELF not really", ""),
                                      (new.read_bytes()[: 1 << 20], ""),
                                      (b"#!/bin/sh\nexec sleep 1000\n", ""),  # ended after 90 s
                                      (new.read_bytes(), f"{NEW}:start"), (new.read_bytes(), f"{NEW}:page")]):
        shutil.rmtree(pc.home / "data", ignore_errors=True)
        pc.release(NEW, body)
        pc.staged()
        pc.stop()
        for attempt in (1, 2):
            p = pc.start(fail)
            pc.wait("did not start", 100)
            time.sleep(1)
            assert p.poll() is None, "the old version goes on"
            assert pc.has(old)
            pc.stop()
        assert pc.state()["failed"] == [NEW], (i, pc.state())
        pc.start(fail)
        pc.wait("DidNotStart")
        assert "is being tried" not in pc.text()[pc.mark:]
        assert pc.has(old)
        pc.stop()


def rollback(pc, old, new):
    "an installed version that starts dying gives way to the previous one"
    pc.release(NEW, new.read_bytes())
    pc.staged()
    pc.stop()
    pc.start()
    pc.wait(f"{NEW} is installed")
    pc.stop()
    for _ in range(3):
        assert pc.start(f"{NEW}:page").wait(60) == 42
    pc.start(f"{NEW}:page")
    pc.wait(f"{OLD} is installed")
    assert pc.has(old) and pc.state()["failed"] == [NEW]
    pc.stop()


def killed(pc, old, new):
    "everything killed while the new version is being tried"
    pc.release(NEW, new.read_bytes())
    pc.staged()
    pc.stop()
    pc.start()
    pc.wait("is being tried")
    assert pc.phase() == "Trying"
    pc.stop()
    assert pc.has(old)
    pc.start()
    pc.wait(f"{NEW} is installed")
    assert pc.has(new)
    pc.stop()


def two(pc, old, new):
    "a second instance neither tries nor downloads while the first one runs"
    pc.release(NEW, new.read_bytes())
    pc.staged()
    second = pc.start()
    time.sleep(14)
    assert second.poll() is None and pc.has(old) and pc.phase() == "Ready"
    assert "is being tried" not in pc.text()
    assert sum("/download/desktop-v" in p for p, _ in pc.server.seen) == 1
    pc.stop()


def refused(pc, old, new):
    "a changed manifest, and the switch"
    pc.release(NEW, new.read_bytes(), lambda s: s.replace(NEW.encode(), b"0.9.3"))
    pc.start()
    pc.wait("not signed by a key this app knows")
    pc.stop()
    pc.release(NEW, new.read_bytes())
    (pc.home / "data/plotweb/updates/automatic").write_text("0")
    pc.server.seen.clear()
    pc.start()
    time.sleep(14)
    assert pc.server.seen == [] and pc.phase() == "Idle"
    pc.stop()


old, new = build(OLD), build(NEW)
kinds = [("binary", old, new)]
if args.appimage_runtime:
    kinds.append(("appimage", appimage(old), appimage(new)))
r, w = os.pipe()
xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(w), "-screen", "0", "1280x900x24", "-nolisten", "tcp"],
                        pass_fds=[w], stderr=subprocess.DEVNULL)
display = ":" + os.read(r, 16).decode().strip()
bad = 0
try:
    for kind, o, n in kinds:
        for scenario in (updates, broken, rollback, killed, two, refused):
            pc = Computer(scenario.__name__, o, kind)
            try:
                scenario(pc, o, n)
                print(f"ok      {kind:8}  {scenario.__doc__}", flush=True)
            except AssertionError as e:
                bad += 1
                print(f"FAILED  {kind:8}  {scenario.__doc__}\n{e}", flush=True)
            finally:
                pc.stop()
                pc.server.shutdown()
finally:
    xvfb.terminate()
sys.exit(1 if bad else 0)
