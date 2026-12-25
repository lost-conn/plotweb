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

### The `release` branch

**Merging to `main` does not deploy.** Work collects on `main`, and goes live when `main`
is merged into `release`: `.github/workflows/jkbase-deploy.yml` then does the push in B.
`release` is what was last sent to production.

```bash
gh pr create --base release --head main --title "Release: ..."
```

Merge that PR with a merge commit (never squash or rebase: jkbase takes only a
fast-forward of what it has). An urgent fix that cannot wait for the rest of `main`
branches from `release`, is merged there, and `release` is then merged back into `main`.

Each deploy costs about 20 build minutes of the project's monthly allowance, so deploy
when something needs to be live, not per merge. `jkbase usage` shows what is used and
`jkbase quota` the cap: check before merging into `release`. At the cap jkbase still takes
the push and the workflow is green, but **no build starts**. That commit then needs a
newer one on `release`, or `jkbase deploy` from a clean checkout of `release`, once there
are minutes again. Do not run `jkbase quota --set-build-minutes` without the platform
operator's admin token: it does not fail, it lowers the cap to the platform default.

### Rolling back past a schema change (one-way)

Redeploying an older build is a rollback only while the metadata store's schema
(`rhypedb/schema.rhype`) is the one that build knows. **From P9a on it is not:** P9a adds
`BetaLink.manuscript_id`, and an older build (v101 and everything before P9a) refuses to
open a store that has it, with `schema would drop catalog entries … allow_schema_shrink`,
so the server does not boot. (`rhype::tests::a_build_from_before_beta_links_had_a_manuscript_refuses_a_store_this_one_opened`
pins this.) P9b's `Checkpoint.manuscript_id` repeats it: a P9a build refuses a store a
P9b build opened (`rhype::tests::a_build_from_before_checkpoints_had_a_manuscript_refuses_a_store_this_one_opened`).
Rolling back past such a release then means one of:

- **restore the rhypedb backup** taken before the release (a copy of `RHYPEDB_DATA_DIR`,
  or a snapshot of the `/data` volume) and accept losing every metadata write since
  (beta links, feedback, tokens, books' rows and every version-history checkpoint
  recorded after it: their snapshots stay in the canonical store, unlisted); or
- **ship a build that opens with shrink allowed**: the older code with
  `Database::open_with_options(…, OpenOptions { allow_schema_shrink: true, .. })`
  (`rhypedb-engine`) in `rhype::RhypeStore::open`. That
  retires the new fields for good (one-way too) and loses what they held (which
  manuscript each beta link reads: every link then reads the primary; which
  manuscript each checkpoint records: every checkpoint is then listed as the
  primary's, so a second manuscript's versions show in the primary's history). A P9b
  build rolled forward again over such a store refuses to show or restore one of those
  under the primary (409 "this version is of another manuscript": the snapshot names its
  own root). The rolled-back build has no such guard: restoring one there would move
  that manuscript's nodes into the primary, so tell authors with several manuscripts
  not to restore versions until it is rolled forward.

Rolling forward again needs neither.

**The copy is taken by the server itself** (`src/schema_backup.rs`): the first boot of a
build whose schema is new to the store copies the canonical store, rhypedb and SQLite into
`/data/backups/pre-schema-<UTC>/` before opening any of them, and logs
`[schema] backup /data/backups/pre-schema-<UTC> ok: …`. Check for that line after such a
release. If the copy cannot be made the server logs `[schema] NOT STARTING` and exits with
nothing changed, so `jkbase rollback` works: free some space, or roll back. To restore
(server stopped), as under "Git freeze backup" below, with `B=/data/backups/pre-schema-<UTC>`.
The schema a store was last opened with is stamped in `/data/rhypedb/PLOTWEB_SCHEMA`; do not
delete it (the next boot would only take another copy). These copies are never pruned.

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

# --- reports inbox — optional; nobody can read what users send if unset ---
jkbase secret set PLOTWEB_INBOX_ACCOUNTS=<account id>
```

Notes:

- **`DATA_DIR` / `RHYPEDB_DATA_DIR` / `DATABASE_URL`** are not secret, but jkbase
  only delivers env via the secret mechanism, so they go through `secret set` too.
  All three point under `/data`, the mounted volume — so git book repos, the
  rhypedb metadata store, and the SQLite db all persist across redeploys.
- **`PLOTWEB_INBOX_ACCOUNTS`** takes account **ids** (comma-separated), not usernames. To find
  yours, open `/api/auth/me` while signed in, or set your username once: it is ignored, and the
  boot log's `[reports]` line gives that account's id. Every MCP token of a named account that is
  not limited to some projects can then read and answer the inbox too: limit or revoke the ones
  that should not.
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
instead, the backup failed or was refused (reason on the `Why:` line): the server is running
in F5 mode (git still written, mirror on), safe, and retries on the next boot. It is refused
unless `PLOTWEB_CUTOVER_BOOKS=*`. Where git and the canonical store differ (typically an
edit made within the mirror's 30 s debounce before the restart), git is first brought up to
date from the canonical copy and the boot logs each document with the commit that held
git's old version; that old state is tagged `pre-f6-catchup` and is in the bundle. Only a
document that still differs afterwards keeps F5 (listed in the banner).

The port answers from the first second: while the backup runs, `/health` is 200 and every
other request 503 ("starting"), so the health check cannot restart the container mid-backup.
For scale, the smoke backup of a small data set took well under a second; production's
(9 books, ~200 documents) is expected to take seconds, but nothing depends on that.

- **Location:** `/data/backups/pre-f6-<UTC>/` (same volume as the data; copy it off-box if
  you want an off-site copy). Contents: `git/<book>/{manuscript,notes}.bundle` (verified
  git bundles of every repo, all refs), `crdt/` (canonical store), `rhypedb/`, `sqlite/`
  (`plotweb.db` and side files), `MANIFEST.json`. Images under `books/<id>/images/` are not
  copied (F6 does not touch them). Every repo is also tagged `pre-f6` at its last write.
- **Marker:** `/data/backups/pre-f6.json` (counts, sizes, backfilled documents, tagged HEADs).
  Its existence is what puts the server in F6 mode, and the backup is fsynced before it is
  written. Do not delete it: the next boot sees the `pre-f6` tags, takes a second backup and
  stays in F6 (a "refreeze"), harmless but wasteful. If it becomes unreadable the server
  stays in F6 and logs a banner every boot; copy the backup's `MANIFEST.json` over it. A
  banner also appears if the backup directory it names is gone.
- **Space:** it needs roughly the size of `books/*/.git` + `crdt/` + `rhypedb/` + `plotweb.db`,
  plus 20% and 64 MiB free on the volume, or it stays in F5 and says so.
- **Deleted books:** archived to `/data/backups/deleted-books/<id>-<UTC>/` before anything is
  deleted: the book's directory (repos and images) moved there, plus `crdt/` (copies of its
  canonical documents and `_history/<id>/` checkpoint history, in the store's layout) and
  `checkpoints.json`. If the archive cannot be made the delete fails and nothing is lost.
  To recover (server stopped): `cp -a <archive>/crdt/. /data/crdt/`, move the directory back
  to `/data/books/<id>` (minus `crdt/` and `checkpoints.json`), then re-create the `Book`
  row. Prune by hand if ever needed.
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
# SQLite: move its -wal away too (it would be replayed over the copy), and take the whole
# directory back (the copy's own -wal, if it has one, holds its latest rows)
mkdir /data/sqlite.bad && mv /data/plotweb.db* /data/sqlite.bad/ && cp -a "$B/sqlite/." /data/
```

Restoring the stores takes the server back to the moment before F6 (anything written since is
in the `.bad` copies). To rerun the transition afterwards, delete the marker.

**If anything looks wrong after F6, restore from the backup (above) rather than rolling
back.** Rolling back to an F5 build is for escaping a bug in the F6 build itself, briefly,
and it is safe only with exactly this environment:

- `PLOTWEB_CUTOVER_BOOKS=*`
- `PLOTWEB_BACKFILL_ON_BOOT`, `PLOTWEB_SHADOW_ON_BOOT`, `PLOTWEB_AUDIT_ON_BOOT`,
  `PLOTWEB_RECONCILE_ON_BOOT` all unset
- never `plotweb-server reconcile --prefer git` (git is stale at `pre-f6`; that rebuilds
  every document from it and discards everything written since)

Then the canonical store stays authoritative and the F5 mirror catches git up per document
as each next changes; books created under F6 have no repo (the mirror logs errors for them;
they keep working). **Residual risk:** on the F5 build a transient canonical error during a
structure edit falls back to git's structure and writes it over the canonical one, which
during a rollback can revert a book's chapter list, titles and notes tree to the freeze
(bodies untouched; recover the structure from a checkpoint). Rolling forward again needs
no new backup, and the F6 build gives any body F5 wrote only to git a canonical copy on
boot; check the F5 logs for `canonical edit failed, writing git first`. See
`docs/phase-f-retire-git.md` (F6, Rollback).

## Desktop updates

The desktop app updates itself from the newest GitHub release. A minute or so after start,
then twice a day, it fetches `PlotWeb-update.manifest` from `releases/latest/download/`. If
that names a newer version, the app downloads the file for this computer in the background
and puts it in at the next start. The code is `plotweb-web/src/update/`; `machine.rs`
describes each step and what a crash or power cut leaves.

- **Signed.** The manifest names the version and, per file, its platform, packaging, size
  and SHA-256, and is signed with an Ed25519 key. The app holds the public key
  (`plotweb-web/update-key.pub`), so a release nobody signed, a changed file, an older
  version or another platform's file is refused.
- **A version that does not start is never installed.** The old version starts the new one
  from a staging directory (`updates/` in the app's data directory) and waits. Only once
  the new one has been up for ten seconds, or was closed normally, does it replace the
  installed file, by one rename. Otherwise the old version carries on. After two failed
  tries the version is left alone and Settings says so. The previous file is kept until
  the new version has started well once more; three starts in a row that die bring it back.
- **Which copies update.** Release builds only (`PLOTWEB_SELF_UPDATE` in the workflow), in
  a folder the user can write. A checkout's build, a package manager's, or one run as root
  only says in Settings that a newer version exists.
- **Settings → Desktop app → Automatic updates** turns it off; then nothing is requested.
- **Version 0.2.0 and older have no updater.** Whoever has one must download the first
  version with the updater by hand, once.

### Setting up the key (once)

Until this is done the app looks for no updates, and a release carries no manifest.

1. `gh auth status`: signed in, with rights to the repository's secrets.
2. `./scripts/desktop-update-key.sh new --backup <file>`, on your own machine. It stores the
   private key in the repository secret `PLOTWEB_UPDATE_SIGNING_KEY` and writes the public
   one to `plotweb-web/update-key.pub`. Move the backup off the computer, somewhere safe.
3. Commit `plotweb-web/update-key.pub` and merge it **before** tagging: the key has to be in
   the build.
4. Raise `version` in `plotweb-web/Cargo.toml` (and `Cargo.lock`), merge, and push the tag
   `desktop-v<version>`.

What a tag build does: key and secret both there, it signs, and checks the signature against
`update-key.pub`; neither, it publishes without a manifest, with a warning; only one, or two
that do not belong together, it fails before publishing. After adding a missing secret,
re-run the failed job. Pull request and manual builds never use the secret.

### Changing the key

Installed apps know only the keys they were built with, so the new one has to reach them in
a release signed with the old one:

1. `./scripts/desktop-update-key.sh next --backup <file>`, commit `update-key.pub` (now with
   both keys) and publish a release. It is still signed with the old key.
2. When everyone has that version, `./scripts/desktop-update-key.sh use <file>`. Later
   releases are signed with the new key. Anyone who skipped the release in step 1 needs one
   download by hand.
3. Remove the old key's line from `update-key.pub` in a later release.

**If the key is lost** (the secret deleted, no backup): nothing breaks, but no installed app
will accept another update. Delete the line in `update-key.pub`, run `new`, release, and
everyone downloads that version by hand once.

**If the key leaks:** whoever has it also has to get a file into this repository's releases
to reach anyone, since the app only downloads from there. Rotate at once, but remove the old
line in the release of step 1, and treat access to the repository as the thing to check.
Apps on older versions trust the leaked key until they have updated.

### Testing the updater

`cargo test update::` in `plotweb-web/` covers the manifest, every step, and a power cut at
each write. `scripts/test-desktop-update.py` runs real builds end to end on Linux, with a
throwaway key, a local server and scratch directories. It uses the `update-test` feature,
which lets the environment name the server and key and does not compile without debug
assertions.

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
- **rinch** is pinned to `rev = b363a63…` in `plotweb-web/Cargo.toml`, kept in
  sync with the `Dockerfile`'s `RINCH_COMMIT` (and the `rinch-*` git deps in the
  root `Cargo.toml`, `plotweb-crdt` and `plotweb-server` — they must all name the
  same rev). **rinch comes from our fork, `lost-conn/rinch`, branch `plotweb`**
  (upstream `main` plus any unmerged upstream PRs we depend on), rather than from
  `joeleaver/rinch` directly, so every commit we ship against stays reachable.
  `b363a63` is the current tip of that branch: upstream `main` at ba98c4f98 plus eight
  of our pull requests still open upstream: joeleaver/rinch#3878
  (`EditorHandle::finish_composition`; a composed word is written where it was begun
  when the author leaves it), #3880 (a click inside an `<svg>`), #3881 (marks waiting
  at a caret; `EditorHandle::on_stored_marks_change`), #3885 (native replies over 10 MB), #3888
  (the document hears of a cancelled touch), #3889 (a native request is limited by its
  silence, not its whole length), #3890 (the caret keeps its place when a remote update also
  adds or removes a block) and #3892 (an app adds marks of its own to the editor's schema;
  `crates/plotweb-text` does). Repin every site above as the
  `plotweb` branch advances; all sites must name the same rev.
- **yrs moves with rinch.** rinch builds its editor CRDT on yrs 0.28.2 from
  `joeleaver/yrs-fork`, pinned by rev in rinch's own root `Cargo.toml`. We read body
  documents with yrs directly, so the root `Cargo.toml` (`[workspace.dependencies]`)
  and `plotweb-web/Cargo.toml` name **the same git URL and rev**. When a rinch repin
  moves its yrs, move both of ours in the same commit; a different rev still
  compiles, with two copies of yrs in one binary. `cargo tree -i yrs` must
  show one version, in the root and in `plotweb-web`.
- **Collab coordinated upgrades:** rinch-editor-collab changes what it writes
  without moving its format tag, and an older peer is poisoned by what a newer one
  writes (`SessionPoisoned`). The 172f1d7 → 5ff256a bump crosses several: since
  rinch #1503/#1851 every newly inserted inline atom (`image`, `hard_break` /
  Shift+Enter) carries `@for`, and `blockquote`, `embed` and tables entered the
  scope (see rinch `docs/internals/editor.md`, "coordinated upgrade"). The
  5ff256a → f9e7389 bump leaves rinch-editor-collab and rinch-storage untouched;
  its one model change is rinch #2210: align-left on an unaligned block now
  stores an explicit `text_align: left` instead of leaving it unset. f9e7389 →
  3607ecd leaves both crates untouched. 3607ecd → e37dc91 moves yrs from 0.27 to
  the 0.28.2 fork and leaves the format tag alone. Checked with 30 sample documents
  (each version read the other's bytes, and edits made by both converged on all 30)
  and 12 stored bodies, which read the same: old and new peers can share a document.
  Whole-number attributes are encoded differently, and both versions read both
  encodings. Two Markdown conversions changed, both for the better: the text on the
  line under a lone `<br>` is kept on import, and overlapping marks nest properly on
  export. e37dc91 → d7be593 leaves both crates untouched.
  d7be593 → 7498cdb changes where rinch-editor-collab puts the caret, not what it writes.
  7498cdb → b363a63 leaves both crates untouched. The advice below still holds
  for every bump. Server and SPA ship together, but a browser tab still running a pre-deploy bundle, or a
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
