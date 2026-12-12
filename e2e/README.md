# PlotWeb e2e (Playwright)

Browser end-to-end tests that drive the real built SPA against the real Axum
server over a throwaway data dir.

## Run

```bash
cd e2e
npm install                 # first time only
npx playwright install chromium-headless-shell   # first time only (downloads the browser)
npx playwright test         # builds frontend+server, starts on :3000, runs specs, tears down
```

`npx playwright test` owns the whole lifecycle via the `webServer` block in
`playwright.config.ts`: it runs `scripts/run-test-server.sh`, which builds the
server (and the frontend `dist/` if missing), points `DATABASE_URL` /
`DATA_DIR` / `RHYPEDB_DATA_DIR` at a fresh `mktemp` dir, and serves on `:3000`.
Nothing touches your real `plotweb.db` or `data/`.

### Against an already-running server

If you already have a server on `:3000` (e.g. `cargo run` + a prebuilt `dist/`):

```bash
E2E_REUSE_SERVER=1 npx playwright test
```

## What's covered

- **auth.spec.ts** — login redirect when unauthenticated; register → logout →
  log back in; wrong password; unknown user.
- **books-chapters.spec.ts** — create a book; add a chapter, write content, and
  confirm it survives a full reload; **the lost-edits regression** (leaving the
  editor within the autosave debounce must still save); cross-user book access
  (IDOR) is blocked.

Selectors live in `tests/helpers.ts`. The frontend's inputs have no associated
`<label for>`, so locators target placeholders and button text.

## Cutover + sync

Every spec runs against a server with cutover **off**, because a test creates its book
at runtime and there is no id to name in `PLOTWEB_CUTOVER_BOOKS` at boot. The cutover
paths are reached with a wildcard instead:

```
cd e2e && npm run test:cutover      # PLOTWEB_E2E_CUTOVER=* playwright test cutover-sync …
```

**sync-gate.spec.ts** runs in *both* modes, and is the pair that pins which books sync:
against the default server a git-backed book must touch no sync endpoint, and against the
cut-over server a browser that has never been configured must sync anyway — writing on it
reaches a second, equally unconfigured device. Specs that want a device with sync genuinely
off now have to say so with `plotweb_sync="0"`; leaving the flag unset no longer means off
for a cut-over book.

Worth the separate invocation: cut over **and** syncing is where every production bug in
the offline-first arc has lived — reappearing deleted text, chapters locked behind a 409,
duplicated sidebar rows — and none of them were reachable from the default suite. Reach
for this one before shipping anything that touches `cutover_*`, `mirror`, or
`local_book`.

The run-test-server script also puts `PLOTWEB_CRDT_DIR` inside the throwaway state dir,
so canonical documents don't leak between runs; without that a "fresh device" test would
inherit the previous run's sync history.

## Upgrade gate (phase P, P0)

The launch script points `PLOTWEB_REQUIRE_SCHEMA` at `<state>/require-schema`, a rules
file the server re-reads when it changes; absent (the default) means nothing is gated.
**upgrade-gate.spec.ts** writes `<book id>=99` there to hold one book it created, checks the
banner and that the edit stays on the device (and off the server) across a reload, then
deletes the file and reloads to prove the held edit reaches the server. Its Devices-list
test runs in both modes; the hold test needs `npm run test:cutover`.

## Projects mode (production's shape)

```
cd e2e && npm run test:projects     # PLOTWEB_E2E_CUTOVER=* PLOTWEB_E2E_PROJECTS=1 playwright test
```

Every book project-backed from birth (`PLOTWEB_PROJECTS_BOOKS=*`), as in production since
the P4 flip; the whole suite runs. The config gives the specs' own REST requests the
client header, since a project-backed book refuses an unlabelled REST write (426). The
specs that flip books through the projects file skip themselves.

Two things are different on a project-backed book, and a spec has to allow for both:

- **Structure made in the UI reaches the server later.** "Add chapter" / "Add Note" make
  the node on the device; the server hears of it with the next project sync, on a 1.5s
  debounce. Reading it back over REST, or opening the book on a second device, must wait
  for it: `serverChapterId` / `serverNotes`. Seed prose with `importChapters` (or
  `seedLongChapter`), not "Add chapter" plus a body PUT: once sync owns a body the server
  drops a REST body write.
- **No REST note or chapter writes.** Bodies persist per keystroke and sync; titles,
  facets and links go into the project. A spec that counts REST PUTs to prove a save
  happened uses `expectExitWrite` (none on a project book) and reads the result back.

`isProjectBook` tells the two apart from the book itself.

## Known failures

Failures that predate the binder work (P7c) and are not caused by it. A run that fails
only on these is clean; anything else is new.

- **Default** (`npx playwright test`): `text-alignment.spec.ts:78`.
- **Cutover** (`PLOTWEB_E2E_CUTOVER=*`, whole suite): `cutover-degraded-save.spec.ts:61`,
  `cutover-inline-atoms.spec.ts:112`, `notes-sigils.spec.ts:208`,
  `sync-single-writer.spec.ts:65` and `:104`, `text-alignment.spec.ts:78`.
- **Projects** (`npm run test:projects`): `cutover-degraded-save.spec.ts:61`,
  `cutover-inline-atoms.spec.ts:112`, `notes-sigils.spec.ts:208` (fails on main 2e1af57,
  4 of 4), `sync-single-writer.spec.ts:65` and `:104`, `text-alignment.spec.ts:78`.
  `project-leave-delivery` is an expected failure (`test.fail`), not counted.
