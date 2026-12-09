# Deploying PlotWeb to jkbase (buildpack flow)

PlotWeb deploys to [jkbase](https://github.com/joeleaver/jkbase) using the
**buildpack** flow, not the Dockerfile. **Both** the Rust backend and the WASM
frontend are built **server-side** on the platform — the Rust buildpack for the
backend, the trunk buildpack for the frontend. Nothing is pre-built locally and
no `dist/` is committed.

The committed `Dockerfile` is kept as a fallback only — `jkbase.toml` selects the
buildpack (`builder` is left unset → `auto`).

> **Platform requirement:** server-side frontend builds need jkbase.app to be
> running a jkbase build that includes the trunk buildpack
> (joeleaver/jkbase **#49**, **#50**) and the monorepo build-`context` feature
> (**#52**). All are merged upstream; the platform must have rolled them. If it
> hasn't yet, fall back to the pre-built `[hosting]` form (git history of this
> file) until it does.

## How the pieces fit

- **Backend** — `[servers.api]` uses the Rust buildpack. The platform build VM
  runs `cargo fetch` (network up, through an egress proxy that allows github.com
  and crates.io) then `cargo build --release --offline`. The single binary is
  shipped to `/app/plotweb-server`.
- **Frontend** — `[sites.app] build = "trunk"` runs the trunk buildpack
  server-side (`trunk build --release` in `plotweb-web/`) and serves the produced
  `dist/` as a static SPA. `context = "."` mounts the whole repo into the build VM
  so the frontend crate's in-repo sibling dep (`plotweb-common`) resolves.
- **External deps as git deps** — both **rhypedb** (root `Cargo.toml`) and
  **rinch** (`plotweb-web/Cargo.toml`) are pinned **git deps**, because the sealed
  build VM can't see sibling path deps but the fetch phase can reach github.
  (`plotweb-common` stays a path dep — it's in-repo and resolves via `context`.)
- **Routing** — `[routes."/api/*"]` sends `/api/*` (including the
  `/api/.../feedback/ws` WebSocket upgrades) to the `api` server; everything else
  falls through to the static SPA, with SPA fallback to `index.html`.

## One-time setup

1. Authenticate: `jkbase login`
2. Set the secrets / env (see below).
3. Attach the domain (if not already): `jkbase domain add pw.lostconnection.dev`
   then add the DNS record and `jkbase domain verify pw.lostconnection.dev`.

## Deploy workflow

Both builds happen server-side, so there's **no local pre-build**. Two options:

```bash
# A. Tarball upload, from the repo root (where jkbase.toml lives).
jkbase deploy

# B. Push-to-deploy: one-time connect (mints a token + adds a `jkbase` remote),
#    then every push to the trigger branch deploys.
jkbase repo connect
git push jkbase main
```

Push-to-deploy works precisely *because* nothing is pre-built: `git push` ships
only committed content, and there is no committed `dist/` to be omitted — jkbase
builds the frontend from source. (`jkbase repo github` scaffolds a GitHub Actions
workflow for the same thing.)

## Environment variables and secrets

jkbase has **no env field in `jkbase.toml`** — every runtime env var (both
non-secret config and real secrets) is set with `jkbase secret set`. The runtime
clears the environment and injects these.

Set these once per project (re-run to change a value):

```bash
# --- storage layout: both stores live under the single mounted /data volume ---
jkbase secret set DATA_DIR=/data/books
jkbase secret set RHYPEDB_DATA_DIR=/data/rhypedb
jkbase secret set DATABASE_URL=sqlite:/data/plotweb.db

# --- email (Resend) — optional; email features are disabled if RESEND_API_KEY is unset ---
jkbase secret set RESEND_API_KEY=<resend-api-key>
jkbase secret set RESEND_FROM='PlotWeb <noreply@pw.lostconnection.dev>'
jkbase secret set APP_URL=https://pw.lostconnection.dev
```

Notes:

- **`DATA_DIR` / `RHYPEDB_DATA_DIR` / `DATABASE_URL`** are not secret, but jkbase
  only delivers env via the secret mechanism, so they go through `secret set` too.
  All three point under `/data`, the mounted volume — so git book repos, the
  rhypedb metadata store, and the SQLite db all persist across redeploys.
- **`DIST_DIR`** is intentionally NOT set. The static SPA is served by jkbase's
  static server (the built `[sites.app]`), not by the backend binary, so the
  server's built-in `ServeDir` fallback is never hit by routed traffic.
- **Rotating `RESEND_API_KEY`**: create a new key in the Resend dashboard, then
  `jkbase secret set RESEND_API_KEY=<new-key>` and redeploy (or restart) so the
  new value is injected. Revoke the old key afterwards. `jkbase secret list`
  shows keys (names only); `jkbase secret rm <KEY>` removes one.

## Data volume layout

A single persistent volume named `data` is mounted at `/data`:

```
/data
├── books/        # DATA_DIR — per-book dirs: git repos (frozen archive since F6) + images/
├── crdt/         # PLOTWEB_CRDT_DIR — canonical store: the live copy of every book
├── rhypedb/      # RHYPEDB_DATA_DIR — embedded rhypedb metadata store
├── backups/      # F6 backup + marker, deleted books' directories (PLOTWEB_BACKUP_DIR)
└── plotweb.db    # DATABASE_URL — legacy SQLite (still opened + migrated at boot)
```

## Git freeze backup (phase F, F6)

The first boot of an F6 build stops writing git, after backing everything up once. It
logs `[f6] backup /data/backups/pre-f6-<UTC> ok: …` and then, on every later boot,
`[f6] backup already taken (…); skipping`. If it logs a `NOT STOPPING GIT WRITES` banner
instead, the backup failed (reason on the `Why:` line): the server is running in F5 mode
(git still written, mirror on), safe, and retries on the next boot.

- **Location:** `/data/backups/pre-f6-<UTC>/` (same volume as the data; copy it off-box if
  you want an off-site copy). Contents: `git/<book>/{manuscript,notes}.bundle` (verified
  git bundles of every repo, all refs), `crdt/` (canonical store), `rhypedb/`, `sqlite/`
  (`plotweb.db` and side files), `MANIFEST.json`. Images under `books/<id>/images/` are not
  copied (F6 does not touch them). Every repo is also tagged `pre-f6` at its last write.
- **Marker:** `/data/backups/pre-f6.json` (counts, sizes, backfilled documents, tagged HEADs).
  Its existence is what puts the server in F6 mode. Do not delete it on a running F6 server:
  the next boot would take a second backup and keep going in F6, harmless but wasteful.
- **Space:** it needs roughly the size of `books/*/.git` + `crdt/` + `rhypedb/` + `plotweb.db`,
  plus 20% and 64 MiB free on the volume, or it stays in F5 and says so.
- **Deleted books:** their directories (repos and images) are moved to
  `/data/backups/deleted-books/<id>-<UTC>/`, never removed. Prune by hand if ever needed.
- **Opt out for a boot:** `PLOTWEB_F6=off` skips the transition (stays F5). Has no effect once
  the marker exists.

**Restoring from the backup** (server stopped):

```bash
B=/data/backups/pre-f6-<UTC>
# a repo, from its bundle (any git; or use the repo itself, tagged pre-f6)
git clone "$B/git/<book>/manuscript.bundle" /data/books/<book>/manuscript
# the stores, wholesale
mv /data/crdt /data/crdt.bad && cp -a "$B/crdt" /data/crdt
mv /data/rhypedb /data/rhypedb.bad && cp -a "$B/rhypedb" /data/rhypedb
cp -a "$B/sqlite/plotweb.db" /data/plotweb.db
```

Restoring the stores takes the server back to the moment before F6 (anything written since is
in the `.bad` copies). To rerun the transition afterwards, delete the marker.

**Rolling back to an F5 build** after F6 ran loses nothing, provided `PLOTWEB_CUTOVER_BOOKS=*`
stays set: the canonical store remains authoritative and the F5 mirror catches git up per
document as each next changes. Books created under F6 have no repo (the mirror logs errors
for them; they keep working). Keep `PLOTWEB_BACKFILL_ON_BOOT` unset during a rollback. See
`docs/phase-f-retire-git.md` (F6) for the details.

## Keep the two lockfiles' wasm-bindgen in step

The trunk buildpack downloads the exact `wasm-bindgen` CLI in its fetch phase so
the offline compile can run it, but it reads the version from the **root**
`Cargo.lock` (the build `context`), not `plotweb-web/Cargo.lock`. When they differ,
trunk refuses the provisioned CLI offline and the frontend build fails. jkbase's
build log cuts trunk's error off, so all you see is cargo's `Finished` line and
`exit status: 1`. A rinch repin that bumps wasm-bindgen in `plotweb-web` must bump
the root lock too:

```bash
cargo update -p wasm-bindgen-futures --precise <plotweb-web's version>   # from the repo root
```

`crates/plotweb-server/tests/deploy_lockfiles.rs` fails `cargo test` when they
drift. To see a build's real state, `GET https://api.jkbase.app/projects/plotweb/builds`
(bearer token from `~/.jkbase/credentials`). A successful GitHub "Deploy to jkbase"
run only means the push landed, not that the build succeeded.

## Health check

`jkbase.toml` declares `[servers.api.health_check] path = "/health"`. The backend
serves `GET /health` → `200 OK` (no auth, no session). interval `10s`, timeout
`5s`.

## Local linker (mold) — never reaches the build VM

`./scripts/setup-mold.sh` writes a `.cargo/config.toml` that links the host
Linux target through mold. That file is gitignored, so the buildpack VM never
sees it: the VM has no mold, and a committed config would fail the deploy at
link time. If you ever hand-write `.cargo/config.toml` for something else, keep
it out of git for the same reason.

## Co-developing rhypedb / rinch locally (UNCOMMITTED patch)

Because rhypedb and rinch are now git deps, a plain `cargo build` / `trunk build`
fetches them from github instead of your local checkouts. To iterate on them and
PlotWeb together, add `[patch]` sections pointing back at the sibling checkouts —
rhypedb in the **root `Cargo.toml`**, rinch in **`plotweb-web/Cargo.toml`**:

```toml
# DO NOT COMMIT — local co-dev only. The jkbase build VM cannot see sibling path
# deps, so committing these would break the buildpack deploy.

# root Cargo.toml:
[patch."https://github.com/joeleaver/rhypedb"]
rhypedb-engine = { path = "../../personal/rhypedb/crates/rhypedb-engine" }
rhypedb-query  = { path = "../../personal/rhypedb/crates/rhypedb-query" }
rhypedb-schema = { path = "../../personal/rhypedb/crates/rhypedb-schema" }

# plotweb-web/Cargo.toml:
[patch."https://github.com/joeleaver/rinch"]
rinch              = { path = "../../rinch/crates/rinch" }
rinch-core         = { path = "../../rinch/crates/rinch-core" }
rinch-tabler-icons = { path = "../../rinch/crates/rinch-tabler-icons" }
```

Keep these out of commits (e.g. `git update-index --skip-worktree <file>` while
iterating, or just remember to drop them before committing). The original git
deps' `default-features`/`features` flags still apply; the patch only swaps the
source.

## Follow-up: repin the git deps

- **rhypedb** is pinned to `rev = 680de58…`, the tip of rhypedb's
  `feat/optional-fastembed` branch (it makes the fastembed/ONNX stack opt-in,
  which our `default-features = false` build requires; rhypedb `master` may not
  have it yet). Once that merges to `master`, repin all three `rhypedb-*` deps in
  the root `Cargo.toml` (and the matching note in `Cargo.toml` / `Dockerfile`).
- **rinch** is pinned to `rev = f9e7389…` in `plotweb-web/Cargo.toml`, kept in
  sync with the `Dockerfile`'s `RINCH_COMMIT` (and the `rinch-*` git deps in the
  root `Cargo.toml`, `plotweb-crdt` and `plotweb-server` — they must all name the
  same rev). **rinch comes from our fork, `lost-conn/rinch`, branch `plotweb`**
  (upstream `main` plus any unmerged upstream PRs we depend on), rather than from
  `joeleaver/rinch` directly, so every commit we ship against stays reachable.
  `f9e7389` is the current tip of that branch: a merge whose tree is exactly
  upstream `main` (01d6512), with nothing unmerged on top. Our PRs
  #836/#837/#838 landed upstream as #847/#846/#859, and #3042
  (`rinch::font::register_font`, which the desktop build uses to register the
  Typography panel's downloaded fonts) as d627e68. Repin every site above
  as the `plotweb` branch advances; all sites must name the same rev.
- **Collab coordinated upgrades:** rinch-editor-collab changes what it writes
  without moving its format tag, and an older peer is poisoned by what a newer one
  writes (`SessionPoisoned`). The 172f1d7 → 5ff256a bump crosses several: since
  rinch #1503/#1851 every newly inserted inline atom (`image`, `hard_break` /
  Shift+Enter) carries `@for`, and `blockquote`, `embed` and tables entered the
  scope (see rinch `docs/internals/editor.md`, "coordinated upgrade"). The
  5ff256a → f9e7389 bump leaves rinch-editor-collab and rinch-storage untouched;
  its one model change is rinch #2210: align-left on an unaligned block now
  stores an explicit `text_align: left` instead of leaving it unset. Server and
  SPA ship together, but a browser tab still running a pre-deploy bundle, or a
  native desktop build from before the bump, is such a peer — reload open tabs
  and rebuild the desktop app after a rinch bump.

## Verification status

Verified locally:

- `cargo build -p plotweb-server` — builds, fetching the rhypedb git dep from
  github; the dependency tree is ONNX/fastembed-free.
- `trunk build --release` in `plotweb-web/` — builds against **rinch as a git
  dep** and produces `dist/` (index.html + the wasm bundle).
- `jkbase.toml` parses against `jkbase-common::config::ProjectConfig`.

Not yet verified end-to-end: a live deploy exercising the **server-side trunk
build + monorepo `context`** on jkbase.app — that depends on the platform running
the trunk/context features (see the platform-requirement note up top).
