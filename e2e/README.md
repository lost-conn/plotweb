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

## The three servers

```
cd e2e && npm test               # no switch set: every project in the binder, as production is
cd e2e && npm run test:flips     # the switches are files a spec rewrites
cd e2e && npm run test:git       # a server whose books are still in git
```

- **Default.** `run-test-server.sh` unsets `PLOTWEB_CUTOVER_BOOKS`, `PLOTWEB_PROJECTS_BOOKS`
  and `PLOTWEB_BINDER_BOOKS`, so the run is also the proof that a server started with no
  variables works. Every book is a project with its binder on, and syncs. The whole suite
  runs here; the specs that need another server skip themselves.
- **Flips** (`PLOTWEB_E2E_MODE=flips`). No book is a project until a spec says so through
  `tests/switches.ts` (`projectOn`, `projectsOff`, `bindersOff`). For what happens to a book
  that moves between its old document and its project, and to one that has no binder. An
  older build's unsent work cannot be made in this one, which shows such a book read-only,
  so `tests/legacy-device.ts` puts it into the device's store with the `legacy_edit` example
  of `plotweb-crdt`.
- **Git** (`PLOTWEB_E2E_MODE=git`). `PLOTWEB_CUTOVER_BOOKS=off`, F6 off: every book opens
  read-only (`no-binder.spec.ts`).

They replace `test:cutover` and `test:projects`, whose server is now the default one. What
to allow for in a spec:

- **Structure made in the UI reaches the server later.** A new chapter or note is made on the
  device; the server hears of it with the next project sync, on a 1.5s debounce. Reading it
  back over REST, or opening the book on a second device, must wait for it: `serverChapterId`
  / `serverNotes`. Seed prose with `importChapters` (or `seedLongChapter`), not `addChapter`
  plus a body PUT: sync owns bodies, and the server drops a REST body write.
- **No REST note or chapter writes.** Bodies persist per keystroke and sync; titles, facets,
  order and links go into the project. `expectNoRestWrite` says so, and the spec then reads
  the result back.
- **The sidebar is the binder.** `helpers.ts` has its rows (`chapterRow`, `noteRow`,
  `chapterTitles`, `noteTitles`) and gestures (`dragChapter`, `renameChapter`,
  `deleteChapter`, `openNote`, `openTimeline`); on a phone they bring the sheet up first.
- **A device with sync off** has to say so with `plotweb_sync="0"`.

The script also puts `PLOTWEB_CRDT_DIR` inside the throwaway state dir, so canonical
documents don't leak between runs; without that a "fresh device" test would inherit the
previous run's sync history.

## Upgrade gate (phase P, P0)

The launch script points `PLOTWEB_REQUIRE_SCHEMA` at `<state>/require-schema`, a rules
file the server re-reads when it changes; absent (the default) means nothing is gated.
**upgrade-gate.spec.ts** writes `<book id>=99` there to hold one book it created, checks the
banner and that the edit stays on the device (and off the server) across a reload, then
deletes the file and reloads to prove the held edit reaches the server. A build from before
the binder is played with `localStorage.plotweb_client_schema` (it can only lower the schema)
and needs no rule: every book requires schema 4.

## Known failures

They predate the binder. A run that fails only on these is clean; anything else is new.

- **Default** (`npm test`): `cutover-degraded-save.spec.ts` ("a save the server cannot store
  is shown to the author"), `cutover-inline-atoms.spec.ts` ("a blockquote says it is not
  saving"), `text-alignment.spec.ts` ("centering a paragraph holds in the editor…"). The
  first two failed on every project-backed book before; the third failed in every mode.
- **Flips**, **git**: none.

`project-leave-delivery.spec.ts` is an expected failure (`test.fail`), not counted.
`typography.spec.ts` ("body font choice via the picker") skips itself without a network.
