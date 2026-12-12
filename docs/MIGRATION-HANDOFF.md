# PlotWeb Offline-First Migration — Handoff

**Purpose:** hand this work to a future session. Read this + `docs/offline-first-rinch-plan.md`
(the locked architecture + v1 Automerge schema) and you can pick up the next steps.

---

## TL;DR

PlotWeb is migrating from **git-backed storage** to **local-first Automerge CRDTs**
(offline-first, multi-device). Phases A–E are **done and live**: the canonical store is
authoritative, sync carries every edit, and git is a **live mirror** kept current by the
debounced `mirror` pass. Only **phase F (retire git)** remains, and it is the one
hard-to-reverse step.

**Cutover is complete (2026-09-18): `PLOTWEB_CUTOVER_BOOKS=*` — every book reads from the
canonical store.** It ran on two pilot books from 2026-09-03 and was widened after a clean
soak. Production is on **v66**, healthy: 9 books, 2 users, 151 documents, shadow verdict
*clean* (151/151 agree with git, 0 diverged, 0 unreadable, 0 without a canonical copy).

**Still reversible in one restart.** Unset the variable, `jkbase restart --force`, and every
book is git-authoritative again in ~30s — at *current* content, because git has been
mirroring throughout. That stays true only until phase F.

---

## What's done (this arc), with commits

All on `origin/main`. Deploy = push to `origin` → GitHub Action → jkbase build (see Runbook).

**Native port + upstream rinch** (earlier in the arc):
- Pure-rinch frontend runs on web *and* native desktop. Fixed the native crash classes
  (`Closure::wrap` panics off-wasm even behind a `platform::` guard — use the `web_only!`
  macro), `set_inner_html` via `NodeHandle`, reactive inputs, `key:` on loops, Typography
  panel rewrite. Commits `7e109fa`,`c15fc78`,`d9cac44`,`0d5762e`,`04d8877`,`fdd17be`.
- Six upstream rinch PRs merged (#113 text_align, #114 rinch-ws, #115 rinch-storage,
  #116 render_surface, #117 editor-collab lists, #118 rinch-dom viewport relayout).
  PlotWeb repinned to rinch `f7e1c37` (`85f3218`).

**Phase 2 — client local-first store** (all 4 v1 doc types; each proven natively via the
rinch MCP — local edit beats a divergent server after restart):
- `72f8467` chapter bodies · `150979f` note bodies + book structure · `11f07d4` user-index
  (dashboard). Files: `plotweb-web/src/local_store.rs`, `local_book.rs`, `local_user.rs`.
- **Dual-write**: every existing REST save stays; the local Automerge write is *additive*.
  Local docs seed from the REST API when absent. Nothing lost; web behavior unchanged.

**Migration (git → Automerge), reversible/git-as-fallback:**
- `fb3ffd0` the plan (in `docs/offline-first-rinch-plan.md`, §"Migration off git").
- `da3fcac` **A+B**: `crates/plotweb-crdt` = canonical projection + `roundtrip_*` validators;
  `plotweb-server audit-migration` read-only dry-run.
- `6b67d31` **boot-time lock-free audit** (env `PLOTWEB_AUDIT_ON_BOOT`) — runs the content
  audit alongside the live server, logs to `jkbase logs`.
- `9039640` **legacy-tolerant**: converts pre-DocNode content (Markdown chapters / HTML
  notes) the same way the editor does. `plotweb_common::markdown_to_html` (line-based, no
  paragraph collapse) + `slice_from_html` mirror of `EditorHandle::load_html`.
- `d3fa62b` **Option 3**: split `hard_break`→paragraphs so legacy `<br>` notes migrate.
- `e220df7` **Phase C backfill**: `plotweb-server backfill-migration` (+ env
  `PLOTWEB_BACKFILL_ON_BOOT`) writes one Automerge snapshot per clean doc into
  `PLOTWEB_CRDT_DIR` (default `data/crdt`). Additive, reversible, idempotent, lock-free.

**Prod audit progression** (each an app restart with the audit flag on): 50 flagged →
5 → **0**. Then backfill: **92 blobs, 0 flagged**. Git byte-identical throughout.

---

## Codebase map

- **`crates/plotweb-crdt/`** — the ONE canonical git-DocNode→Automerge projection, shared
  by validate (audit) and emit (backfill). `body.rs` (`roundtrip_body`/`project_body` +
  `BodyKind` + `prepare_body_node` + `split_hard_breaks_doc`), `book.rs`
  (`roundtrip_book_structure`/`project_book_structure`), `user.rs` (user index). **Equality
  is semantic**: `coalesce` merges adjacent same-mark text runs before comparing (so inline
  segmentation isn't a false diff). Change the projection ONLY here so client + server + the
  audit's "clean" verdict never diverge.
- **`crates/plotweb-server/src/audit.rs`** — `run` (the `audit-migration` subcommand, rhypedb-
  enumerated, incl. `user:`), `run_content_audit`/`run_boot_audit` (lock-free, DATA_DIR-
  enumerated, content-only), `audit_one_book` (shared per-book walk).
- **`crates/plotweb-server/src/backfill.rs`** — `run` (subcommand) / `run_boot_backfill` /
  `run_content_backfill`. FsStore blob store, keyed `{doc_id}/{snapshot,manifest,src-sha}`.
  Idempotent via `src-sha` = sha256 of the **source** content (Automerge `save()` bytes have
  a random actor id, so blob-hashing wouldn't be stable).
- **`crates/plotweb-server/src/main.rs`** — subcommand dispatch (`audit-migration`,
  `backfill-migration`) + the two boot hooks (env-gated).
- **`plotweb-web/src/local_store.rs`** — client `DocStore` (generation + manifest pointer-
  flip recipe), the cross-platform `spawn` for `!Send` storage futures, `attach_chapter`/
  `attach_note`. `local_book.rs`/`local_user.rs` — hand-projected `book:`/`user:` docs.
- **`docs/offline-first-rinch-plan.md`** — architecture + **v1 Automerge schema** (doc types
  `user:` / `book:` / `chapter:` / `note:`) + the migration phase list.

---

## Operational runbook (READ THIS — non-obvious)

**Deploy.** Merge `main` into `release` → GitHub Action `.github/workflows/jkbase-deploy.yml`
pushes it to jkbase → jkbase builds + deploys (`DEPLOY.md`; before 2026-12-12 every push to
`main` deployed). **`deploy.sh` is LEGACY, unused.**
The jkbase build is a **Rust/Trunk buildpack** (`~/projects/personal/jkbase`
`crates/jkbuild/src/buildpacks/{rust,trunk}.rs`), NOT the Dockerfile (also legacy). The
buildpack caches `CARGO_HOME` but **NOT `target/`** → every deploy is a full recompile;
**build-minutes are metered** and the monthly quota is the real constraint (we hit it once;
it was raised). A cheap win is carded: point `CARGO_TARGET_DIR` at the jkbase `/cache` drive
in `rust.rs`. Watch a deploy with `jkbase project info plotweb` (Version bumps vN→vN+1) +
`https://pw.lostconnection.dev/health`. jkbase health-checks before cutover — a broken build
keeps the old version (fail-safe). Builds take several minutes.

**jkbase CLI** (`~/.cargo/bin/jkbase`, authed). Read-only: `deployments`, `logs
--project plotweb -n N`, `project info plotweb`, `usage`, `quota`. **The installed CLI is
older than `~/projects/personal/jkbase`** (it lacks `restart`, `db`, `backup`). Setting a
secret does NOT auto-apply — it needs a **restart** to re-inject env. The CLI can't
`restart`; the user restarts from the jkbase console (or `jkbase deploy` = full rebuild).

**`jkbase restart` exists now** (`jkbase restart --project plotweb --force`): it re-injects
secrets/env **without a rebuild**, which is the cheap way to apply a `jkbase secret set`.
The note below about the CLI lacking it is out of date — a full `deploy` for a flag change
burns metered build minutes for nothing.

**The migration flags** (env, via `jkbase secret set NAME=1` + restart; unset with `=0`):
- `PLOTWEB_AUDIT_ON_BOOT` — runs the read-only content audit on boot, logs `[boot-audit]`.
- `PLOTWEB_BACKFILL_ON_BOOT` — runs the backfill on boot, logs `[backfill]`. Writes only
  `PLOTWEB_CRDT_DIR`; git+rhypedb read-only. Idempotent (re-runs skip unchanged).
- `PLOTWEB_SHADOW_ON_BOOT` — phase D: compares every canonical document against git and
  logs `[boot-shadow]`. Read-only. With the backfill flag also set, the two run in one
  task, backfill first, so a single boot does "refresh, then measure".
- All three are lock-free (no rhypedb lock) so they run alongside the live server. Turn
  them off when not in use (they re-run every restart otherwise).

**Reconciling on the deployment.** `PLOTWEB_RECONCILE_ON_BOOT` is **no longer honoured**
(since `3504bb4`): a reconcile rebuilds documents while clients are connected, and the
`*_ON_BOOT` hooks were built for read-only passes. Setting it now only logs a `[boot]`
refusal. A reconcile is an explicit, non-boot invocation of
`plotweb-server reconcile --prefer git|crdt [--dry-run]` (see "Resolving a divergence"
below), run against a copy of the deployment's data taken with the server stopped, or in
a one-off job on the platform if it grows one — jkbase itself gives logs, secrets, restart
and deploy, no shell. Every rebuild sets the copy it replaces aside at
`_quarantine/{doc_id}/e{n}/snapshot`; `plotweb-server quarantine list` / `quarantine show
<doc_id> <epoch>` read those back.

**The boot flags after full cutover.** `PLOTWEB_AUDIT_ON_BOOT` and
`PLOTWEB_BACKFILL_ON_BOOT` have done their job and should be off. The backfill projects
*git into canonical*, which under `*` aims a writer at the store that is now the source of
truth; the only thing keeping that safe is its ownership guard (`synced_at.is_some()` →
skip, `backfill.rs:159`), and nothing else needs it any more — import, restore and every
structure-changing route write the canonical copy themselves. Leave
`PLOTWEB_SHADOW_ON_BOOT` on: it is read-only and it is the instrument that says whether
canonical and git still agree, which is the question phase F rests on.

**Cutting a book over** (phase E, `PLOTWEB_CUTOVER_BOOKS=<book-id>[,<book-id>]` or `*` + restart):
that book's chapter/note bodies are read from the canonical store and REST writes land in
both it and git. An **absent** or unreadable canonical copy falls back to git; a readable
one is served even if git disagrees, because under sync git is routinely up to the
mirror's debounce behind and refusing there just takes the chapter away mid-sentence. Reversible by unsetting and restarting; git has been mirroring, so
a rollback returns to current content. Cut over a book of ours first, never a user's.

**Sync writes mirror into git automatically, for cut-over books only.** A sync push moves
the canonical copy without touching git, so a background pass (`mirror.rs`, always on, no
flag) materializes and writes it back — once the document has been quiet for 30s, or
within 5 minutes of the first change if someone keeps typing. No commit when git already
matches. Structure as well as bodies: a chapter added, renamed, reordered or deleted on a
device is carried across the same way. It refuses one thing — a canonical structure that
has lost *every* chapter or note while git still has them, which is likelier a
half-written document than an emptied book. Non-cut-over books are left alone on purpose: git is still authoritative there,
so a difference should surface in the shadow report and be reconciled with a stated
direction, not be silently overwritten by the CRDT. Consequence worth knowing: for a
cut-over book, commits now appear a little after the edit rather than on save.

**Resolving a divergence** (`plotweb-server reconcile --prefer git|crdt [--dry-run]`):
only touches documents the shadow pass reports as **diverged** — client-owned *and*
disagreeing with git. Staleness is not its job; a backfill run fixes that. `--prefer git`
re-projects git and clears ownership (so the backfill maintains that document again);
`--prefer crdt` materializes the stored document into git through the ordinary write path.
Always dry-run first: it rewrites someone's prose.

Structure (`book:`) documents are covered by both directions, not just bodies. `--prefer
git` re-projects `book.json` and clears ownership; `--prefer crdt` replays the stored
structure into git through the mirror's own writes — and, unlike the background mirror, it
*is* allowed to empty a book, because someone chose that at the command line. Before this,
a diverged structure document was reported and skipped with advice ("clear ownership and
re-run the backfill") that no command implemented, which meant it had no supported repair.

**Run the migration tooling locally** (subcommands; server can be stopped or not — lock-free):
```
DATABASE_URL=sqlite:$S/plotweb.db DATA_DIR=$S/books RHYPEDB_DATA_DIR=$S/rhypedb \
  ./target/release/plotweb-server audit-migration [--json report.json]
... PLOTWEB_CRDT_DIR=$C ./target/release/plotweb-server backfill-migration
```

**`plotweb-git` reads COMMITTED content, not the working tree.** To seed legacy/flagged test
content, set it via the REST API (`PUT /api/books/{b}/chapters/{c}` with a `content` string) —
editing the on-disk JSON file WITHOUT committing is NOT seen (cost real debugging time).
Book layout: `DATA_DIR/<book_id>/manuscript/{book.json,chapters/<id>.json}` +
`notes/`. Chapter/note content is the `content` field (DocNode JSON for new, raw
Markdown/HTML for legacy). `POST /api/books` needs a `description` field.

**Native desktop + rinch MCP** (drive the real GUI) — see the `plotweb-native-desktop-build`
memory. Build `cd plotweb-web && cargo build --features debug-mcp`, run with
`PLOTWEB_LOCAL_DATA=<dir>` (client local store) + `PLOTWEB_SERVER=http://127.0.0.1:3000`,
then rinch MCP `list_apps`→`connect <PID>`→`click`/`type_text`/`screenshot`. Window size
varies per launch — `query_selector` for real coordinates, don't hardcode. For rinch co-dev,
`plotweb-web/Cargo.toml` takes an **uncommitted** `[patch."…/rinch"]` → `../../rinch` (see
DEPLOY.md; committing it breaks the jkbase build).

**Before changing anything that writes a CRDT, read §D9** of
`docs/sync-engine-design.md` ("never apply a whole-state write derived from a
possibly-stale source"). It is the shape five production bugs in this arc shared, and it
is not obvious from any one of them.

**Verification bar used throughout:** builds at **16 frontend warnings** (baseline), full
`cargo test`, `e2e` (26 specs — see below), and for anything user-facing a **native MCP
drive** proving local beats a divergent server.

---

## Next steps (the work to pick up)

The canonical Automerge store is **live and authoritative for every book**. Items 1–5 below
are done; item 6 (retire git) is all that is left, and it is the only step that cannot be
undone with a restart. Open it with a written design.

1. ~~**Sync engine (the big one).**~~ **DONE — all slices built.** Designed in
   `docs/sync-engine-design.md`. The forks are settled there (book-scoped periodic HTTP, real heads-based
   protocol, session-cookie auth, canonical store = the backfilled `PLOTWEB_CRDT_DIR`).
   Landed: the Phase-0 spike relay is gone (it was live, unauthenticated, and unbounded),
   and `POST /api/books/{book_id}/sync/{doc_id}` + `POST /api/sync/user` now run the real
   protocol against the canonical store, authorized and per-doc locked.
   Slice 3 also landed: `plotweb-web/src/sync.rs` syncs the `user:` and `book:` docs
   (callback-driven, `rinch_core::set_timeout` poll). It ran behind a global opt-in flag
   until one writer made sync the only path a cut-over book's edits have; now **cutover
   implies sync, per book**, and `PLOTWEB_SYNC` / `localStorage["plotweb_sync"]` is an
   override — `"1"` on everywhere, `"0"` off everywhere. Proven natively with two app instances: a chapter
   added on one device appears in the other's open book **in place**.
   Slices 2 and 4 landed after that: the upstream rinch `EditorHandle` sync pass-through
   (rinch PR #182) exposed the collab session's protocol methods, and chapter/note **bodies**
   now sync through that seam while the body is open — remote changes are integrated
   *through the attached session* so the model is rebuilt and re-projected, never loaded
   behind the session's back (which is what the chapter-crosstalk bug did).
   §D8 is handled by a **provenance handshake** before a body's first exchange
   (`establish_body_provenance`, `plotweb-web/src/sync.rs`): a body seeded from REST shares
   no history with the canonical copy, and Automerge merges disjoint histories by
   *concatenation*, so exactly one side must take the other wholesale first — we `adopt`
   (claiming a still-provisional backfill copy) or fall through to an ordinary exchange,
   which merges and so preserves anything typed since the last push.
2. ~~**`user:` index backfill.**~~ **DONE** — `backfill::run_user_backfill` enumerates
   `Book` rows from rhypedb, groups by owner (same git fallbacks as `books::list`), and
   emits one `user:{id}` blob each. **No downtime needed**: the boot hook
   (`PLOTWEB_BACKFILL_ON_BOOT`) now also runs this pass using the *server's own* rhypedb
   handle, so the single-writer lock is never contended. The `backfill-migration`
   subcommand runs it too, but only with the server stopped (it says so if the lock is
   held). Idempotent via `src-sha`, and it skips client-synced docs like the content pass.
3. ~~**Phase D — shadow read.**~~ **BUILT** — `plotweb-server shadow-report`, or env
   `PLOTWEB_SHADOW_ON_BOOT` to soak beside live traffic (read-only, lock-free, like the
   audit). It compares the **stored** canonical document against git, which is the
   question the audit never asked: the audit projects fresh and proves the projection is
   lossless, while this proves that what clients have actually written still agrees with
   git. Reports match / diverged / no-canonical-copy / unreadable, and only a clean run
   should let phase E proceed.
4. ~~**Phase E — cutover.**~~ **DONE.** Per-book `PLOTWEB_CUTOVER_BOOKS` flag; reads come
   from the canonical store, writes reach both, git stays a **live mirror** (REST writes
   directly, sync writes via the debounced `mirror` pass) so the flag really flips back.
   Bodies and structure both: the chapter list, notes tree and book metadata read from
   the `book:` document, every structure-changing route records into it, and structure
   changes made on a device are mirrored into git. Deletion follows §D7 in both
   directions. The `book:`/`user:` disjoint-history check now exists too
   (`sync::histories_are_disjoint`), so §D8 is enforced for both CRDTs.
5. ~~**Phase E — widen the cutover.**~~ **DONE (2026-09-18)** — `PLOTWEB_CUTOVER_BOOKS=*`,
   all 9 books, both users. Pre-flight found one real defect, fixed in `9330a1c` (PR #64):
   `import/confirm` wrote git without calling `apply_cutover_structure`, so an imported
   manuscript landed on disk and was **invisible** in a cut-over book. It hid because
   `cutover_structure` degrades to git when it finds no canonical copy — a book that never
   had one looks fine — so the regression test seeds the canonical document *before*
   importing. Every other structure-changing route was already correct.

6. **Phase F — retire git.** Last, manual, with a backup/tag. The one hard-to-reverse step.

   **What still reads git** (surveyed 2026-09-18 — this is the actual scope, and it is
   larger than "stop writing the repos"). Everything below is *unconditional* git access
   with no cutover branch at all, so it works today only because git is a live mirror:

   - **Version history** — `routes/history.rs`: `list` (:38), `list_chapters` (:62),
     `get_chapter` (:101), `diff` (:170). Four of five endpoints are pure git reads.
     `restore` (:141) is the exception — it already calls `apply_cutover_restore`.
   - **Export** — `routes/export.rs`: `get_book` (:63) and `list_chapters` (:74). Exported
     content comes straight from git, never through `cutover_body`.
   - **Beta-reader views** — `routes/beta.rs`, essentially the whole reader surface:
     `reader_view` (:324), `reader_chapter` (:403), `reader_can_access_chapter` (:450),
     `read_progress_for_link` (:479), `reader_create_feedback` (:670),
     `list_shared_books` (:1145), plus pinned-commit HEAD resolution in `create_link`
     (:142) / `update_link` (:227). Pinned commits are a *git concept*; phase F has to
     decide what a pinned snapshot means in a CRDT world.
   - **Sync membership** — `routes/sync.rs::doc_type_in_book` (:477), documented in-file as
     a pre-cutover shortcut that must move to the canonical `book:` document. Consequence
     today: a chapter created on a device is unsyncable until the mirror lands it in git
     (30s–5min).

   None of these can simply have their git calls deleted. Each needs a canonical-store
   equivalent, or an explicit decision to drop or redesign the feature. Version history is
   the genuinely hard one: git gives commit-level history for free and the CRDT does not
   expose an equivalent today.

   Sequencing that follows from the above: close the four surfaces *first*, while git is
   still a live mirror and every step is reversible. Only then tag/back up the repos and
   stop writing them.

**Also worth landing** (would remove Option-3's compromise): extend `rinch-editor-collab`'s
projection to **inline atoms** (`hard_break`/`image`/`horizontal_rule`) — upstream rinch PR,
like #117 did for lists. Then legacy `<br>` notes keep their line breaks instead of splitting.

---

## Known issues / open cards (Overboard project `cmr2954t9007fk4f3d3fbzagp`, lane TODO)

- **rinch-dom native layout** — inline-block `%`-width collapses; native `<select>` renders
  options inline (needs a real combobox widget). Framework gaps; the Typography panel is
  functional but visually cramped natively.
- **Import paragraph-collapse** — `plotweb-import` (external `.md` import) collapses
  single-newline-separated paragraphs into one block (CommonMark soft-break). Does NOT affect
  the migration (legacy *stored* content uses the line-based `markdown_to_html`, which is
  fine), but affects importing manuscripts.
- **`chapter-reorder.spec.ts` e2e** — regressed mid-session; fails on the deployed baseline
  too (not migration-related). Likely environmental (`:3000` squatter breaking Playwright
  cookie auth) or a flake. The reorder feature itself works (verified natively).
- **Pre-existing, non-fatal** (seen in `jkbase logs`, not from this work): legacy SQLite
  migration warning `no such column: description` on every boot (content lives in
  git/rhypedb, not that column); Resend email fails (`pw.lostconnection.dev` unverified on
  Resend + a malformed `from`) — password-reset email won't send until fixed.

---

## How to verify (quick reference)

- **Builds:** `cargo build` (workspace) + `cargo build --release -p plotweb-server` (deploy
  mirror) + `cd plotweb-web && cargo build --target wasm32-unknown-unknown` (16 warnings).
- **Tests:** `cargo test` (workspace); `cargo test -p plotweb-crdt` (20 — the projection +
  audit fixtures); `cargo test -p plotweb-server` (integration + `tests/backfill.rs`).
- **e2e:** `pkill -x plotweb-server; cd e2e && npx playwright test` (26 specs; `chapter-reorder`
  currently fails pre-existing).
- **Migration on real data:** flip `PLOTWEB_AUDIT_ON_BOOT`/`PLOTWEB_BACKFILL_ON_BOOT`, read
  `jkbase logs`. Locally: the subcommands above against a seeded tempdir (seed content via the
  REST API, not file edits).
