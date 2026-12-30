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
  log back in; wrong password.
- **app-shell.spec.ts** — the service worker (`plotweb-web/sw.js`) against small builds served by
  `site.ts`: a deploy, one that is broken or half there, a foreign page, a tab open over a deploy, no
  room, moving over from the worker before (`fixtures/sw-v1.js`), and the real build's file list.
- **offline-work.spec.ts** — the real app from its own host, taken away altogether: a day's work,
  another device's meanwhile, and what is said of the things that need the server.
- **books-chapters.spec.ts** — create a book; **the lost-edits regression** (leaving the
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
- **Wait for the thing, not for a time.** Before a reload or a second device, wait until the
  server has the words: `reachedServer`, `serverChapterTitles`, `unsentLabels`. A fixed
  `waitForTimeout` of seconds is only for showing that something does *not* happen.
- **Watch what can happen.** The client has no REST write of a text, so a spec watching for
  one passes whatever the app does. "Nothing was written" is `watchPushes`, with an edit made
  first to show that the watch hears one.
- **A device with sync off** has to say so with `plotweb_sync="0"`.

The script also puts `PLOTWEB_CRDT_DIR` inside the throwaway state dir, so canonical
documents don't leak between runs; without that a "fresh device" test would inherit the
previous run's sync history.

## Typing latency with several editors (phase P, P10a)

```
cd e2e && npm run test:perf      # not part of `npm test`; about half an hour at the defaults
```

`perf/panes.perf.ts` measures a keystroke's input-to-paint time with 1, 3, 6 and 9 live
editors, each holding its own 5,000-word scene, for the split-panes design
(`docs/phase-p10-panes.md`, "P10a results", which has the numbers and how to read them).
The server serves `plotweb-web/dist-perf/`, a `trunk build --release --features
perf-harness` build (`PLOTWEB_E2E_PERF=1` in `run-test-server.sh`); the `perf-harness`
Cargo feature adds the `/perf-panes` page, which no other build has. It drives the installed
Google Chrome (`P10A_CHANNEL` to change), headless unless `P10A_HEADED=1`. Knobs (the
defaults are what the doc's figures used): `P10A_NS` (default `1,3,6,9`), `P10A_RUNS` (2),
`P10A_CHARS` (1200), `P10A_TRACKS` (`fr`, or `px` for pixel-sized panes), `P10A_READ=1`
(also the read-view fallback at N=9), `P10A_OUT` (where the JSON results go, default
`perf/results/`). Run it on an idle machine and look at the load averages it records.

It never reuses a server `npm test` started (that one serves `dist/`, without the
harness): `E2E_REUSE_SERVER` is ignored here, and `P10A_REUSE_SERVER=1` reuses only a
server started with `PLOTWEB_E2E_PERF=1`, which the specs check (`/p10a-harness.txt`).
The page types only into accounts it seeded (`p10a_…`) and refuses any other.

The desktop half has no Playwright: the same page is the desktop build's whole window when
`PLOTWEB_PERF_PANES` is set (`book=…;n=…;user=…;pass=…;out=…`, see `perf_panes.rs`), and it
types into itself through rinch's event queue and writes its own JSON. The doc gives the
command lines.

## Upgrade gate (phase P, P0)

The launch script points `PLOTWEB_REQUIRE_SCHEMA` at `<state>/require-schema`, a rules
file the server re-reads when it changes; absent (the default) means nothing is gated.
**upgrade-gate.spec.ts** writes `<book id>=99` there to hold one book it created, checks the
banner and that the edit stays on the device (and off the server) across a reload, then
deletes the file and reloads to prove the held edit reaches the server. A build from before
the binder is played with `localStorage.plotweb_client_schema` (it can only lower the schema)
and needs no rule: every book requires schema 4.

## Known failures

None, in any of the three. A failure is new, or a flake worth reading the trace of.

`typography.spec.ts` ("body font choice via the picker") skips itself without a network.
