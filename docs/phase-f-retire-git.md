# Phase F — retire git

**Status:** in progress (started 2026-12-09). The design `docs/MIGRATION-HANDOFF.md` asked for
before opening phase F. Phase F is also step 1 of the projects restructure
(`design/06-projects-mockup.html`): git mirrors a flat chapter order, and the restructure
should not have to teach that mirror about trees.

## Where things stand

**Since F6** git is a frozen archive and the canonical store is the only live copy; the rest of
this section describes the state phase F started from.

Every book is cut over: the canonical Automerge store is authoritative and git is a **live
mirror**. Turning cutover off brings git back as authoritative within one restart, at current
content. Phase F ends that, so it goes in slices, and each slice stays reversible until the
last one.

"Git is a mirror" is only half true today. Grepping `state.books.*` / `BookStore` turned up
four kinds of dependency:

| Kind | Where | What it means |
|---|---|---|
| **Structure writes go through git** | `routes/{books,chapters,notes,import}.rs` → `apply_cutover_structure` → `structure::read_structure_input` | A REST route writes git, then *re-reads git* to work out the canonical delta. Canonical is downstream of git for every REST structure change. Device (sync) writes go the other way, canonical → git, through `mirror.rs`. |
| **Metadata reads** | `routes/books.rs` (get/list, `book_word_count`), chapter and note lists (timestamps, word counts), `mcp.rs` (`list_notes` tree, `get_book`), `routes/mod.rs:411` | Titles and order come from canonical; timestamps, word counts and a few fields still come from git. |
| **Whole surfaces that read git** | `routes/history.rs` (4 of 5 endpoints; checkpoints since F5), `routes/export.rs`, `routes/beta.rs` (the whole reader surface plus pinned commits; canonical since F4), `routes/sync.rs::doc_type_in_book` | No cutover branch at all. These work only because git is current. |
| **Git as a path** | `routes/images.rs` (`base_dir()/{book}/images`) | Images are files under the repo directory. Not a git dependency, only a location; it survives as a plain directory. |

## Decisions (2026-12-09)

1. **Version history = CRDT checkpoints.** Where the mirror commits today, the server records
   a checkpoint `{doc_id, heads, at, label}` in rhypedb. Preview, diff and restore rebuild
   content at those heads (Automerge keeps full history; the server already holds every
   change). Pre-retirement history stays readable from the frozen repos, listed under a
   "before <date>" divider. The repos are frozen, never deleted.
2. **Beta pins = frozen copies.** Pinning stores an immutable rendered copy (book title,
   chapter titles and HTML, in reading order) on the server. Existing `pinned_commit` links
   are converted once, from git, while git still exists. That also suits the restructure,
   where a pin snapshots one manuscript.
3. **Delivery = one PR per slice.** Each slice is tested (`cargo test`, e2e where it touches
   the UI, and a **native desktop smoke** through rinch MCP), then merged once green. Merging
   deploys to production. **F6 needs the author's explicit go-ahead and a backup.**

## Slices

Each slice must leave the system correct whether or not git is still running.

- **F1 — Sync membership from canonical.** `doc_type_in_book` reads the canonical `book:`
  document. Fixes the real bug that a chapter created on a device can't be synced for 30s–5min,
  until the mirror lands it in git. Falls back to git only for a book with no canonical copy.
- **F2 — Canonical-first structure writes.** A REST structure write makes *one edit*
  to the canonical `book:` document, computed from the document itself
  (`plotweb_crdt::edit_book_structure`, server helper `routes::edit_cutover_structure`),
  instead of writing git and copying git's whole structure back. That copy-back reverted
  whatever a device had synced and the mirror had not yet carried (a web rename of chapter
  B undid a device's rename of chapter A), and it made a chapter git hadn't heard of
  impossible to rename from the web. Routes **still write git afterwards** as the mirror
  (reads of timestamps and word counts depended on it until F3). For a cut-over book a git
  failure there is logged rather than fatal, and the mirror catches it up. F6 drops that
  write.
  - **F2a:** chapters (create, rename, delete, reorder), book settings, import.
    Import mints ids in git, so git goes first there and only the new chapters are
    appended canonically.
  - **F2b:** notes: create, update (title, colour, facets, link index), delete (whole
    subtree, like git), move, and tree save. A tree from a stale client keeps notes it
    didn't place. A note created *with* a body still writes git and the body first, then
    publishes into the structure.
  - Every edit returns the ids it removes; an id dropped without being returned stays.
    After each edit every note's link index is **re-resolved** from its stored tokens
    against the edited titles (`LinkIndex::relink`), so renames re-point `@`/`$` edges
    without reading any bodies. Before, this came from re-extracting git's lagging
    bodies.
  - What's left of the old path: `apply_cutover_structure` (books with no canonical
    copy yet) and `apply_cutover_restore` (since F5 only a git restore of a book with no canonical copy yet).
    `read_structure_input` still feeds the mirror, the shadow pass and the reconciler.

- **F3 — Metadata and export reads.** Book get/list, chapter and note lists and gets, the
  MCP tools and export read the canonical store for a cut-over book; git is consulted only
  for a value the store doesn't have yet (per field, so a missing number never shows as 0).
  - The canonical structure decides what exists: a chapter or note a device created is
    listed and readable before git has it, and one a device deleted is gone before git
    drops it.
  - **Timestamps** live in each document's manifest. Every save stamps `updated_at` when
    the heads changed (a save that changes nothing leaves it), and a document's first
    save stamps `created_at`. A boot pass (`doc_times`) copies git's values into
    manifests that predate the fields, never overwriting a stamp, idempotently, while git
    still exists.
  - A book's `updated_at` is now the latest change to its structure **or any chapter
    body**. Git reported `book.json`'s mtime, which a chapter edit never touched.
  - **Word counts** use the same `count_words` as before, cached in a file inside the
    live generation's directory (`{doc}/{gen}/wordcount`). Every save publishes a new
    generation and sweeps the old one, so the cache invalidates itself and the dashboard
    opens only bodies that changed.
- **F4 — Beta from canonical, plus frozen pins.** Everything a reader sees goes through
  `beta_frozen::reader_book` / `reader_chapter`; `routes/beta.rs` no longer calls
  `state.books`.
  - **Live** links read the author's own canonical paths (`list_chapters_inner`,
    `get_chapter_inner`, the canonical structure), so a reader sees a device's edit before
    git's mirror does.
  - **Pinned** links read a **frozen copy**: the whole reader-facing book (title,
    description, fonts, cover, every chapter's title, position and body) written once
    when the pin is made, as JSON under `_frozen/beta/{link_id}` in the canonical store.
    Not a CRDT document: nothing edits it, and no sync, sweep or backfill path reads `_`
    keys. Unpinning or deleting the link (or the book) drops it.
  - A new pin's `pinned_commit` is the copy's SHA-256 cut to 40 hex characters, so the
    author's "Pinned: abc1234" badge still identifies the version. Pinning to an explicit
    commit still works while git exists and freezes that commit.
  - **Conversion:** a boot pass (`beta_frozen::run_boot`) freezes every link that holds a
    commit but no copy, from git at that commit, and keeps the commit in `pinned_commit`.
    Idempotent, logs `[beta] N pinned link(s): …`. Until it has run for a link, reads fall
    back to git at the commit. **F6 must not start until production logs 0 failed.**
- **F5 — Checkpoint history.** A cut-over book's version history is checkpoints of the
  canonical store (`crate::checkpoint`); `routes/history.rs` reads git only for the archive
  below the divider.
  - **A checkpoint** is a rhypedb row `Checkpoint {uuid, book_id, at, label, kind,
    snapshot}` (the list) pointing at a **snapshot**: the book title and every chapter's
    id, title, document heads and content hash, in order. Snapshots and contents are
    content-addressed blobs under `{PLOTWEB_CRDT_DIR}/_history/{book_id}/` (a subdirectory,
    so the store's flat directory, listed on every save's sweep, does not grow with
    history). An unchanged chapter costs nothing in the next checkpoint. Ids are
    `cp-<uuid>`, never confusable with a 40-hex git oid in `{commit}`.
  - **Deviation: content, not heads alone.** Heads rebuild a `book:` document (Automerge
    keeps every change) but not a body: bodies are yrs since rinch #190, opened with
    garbage collection on (`skip_gc` is never set), so deleted text is gone from the
    document once integrated, and a rebuild (`replace_canonical_from_git`) drops the old
    history outright. So each checkpoint stores the materialized content of the chapters
    that changed, beside their heads. Heads stay as the cheap "moved since the last
    checkpoint?" test (manifest only, no load); after a rebuild the next checkpoint just
    re-reads that chapter, and older checkpoints are unaffected. A checkpoint whose blobs
    are missing stays listed and answers 404 "this version is no longer available".
  - **When:** every canonical write to a cut-over book marks it in `CheckpointQueue` (sync
    writes in `routes::sync`, and `apply_cutover_body`, `edit_cutover_structure`,
    `apply_cutover_structure`). `checkpoint::run` records one after 30 s quiet or 5 min of
    continuous change (the mirror's debounce, but per book, so a burst from any path is
    one version), skipping one that changes nothing in the manuscript (a note edit).
    `checkpoint::run_boot` records a catch-up checkpoint for any book that moved while the
    in-memory queue was down, or a **baseline** ("Version history begins") for a book with
    none. Idempotent. A checkpoint that fails is re-queued and retried when next due.
  - **Never invented text:** a chapter whose canonical body cannot be read fails the
    checkpoint (no git text, no `""` in its place). Only a chapter with no canonical body
    reads git, and only a chapter in neither is empty. A book whose captures keep failing
    simply has no checkpoints, and lists its git log as before.
  - **Labels** are derived from the change ("Edited “One”", "Renamed “A” to “B”; Added
    “C”", "Deleted …", "Reordered chapters"). **Diffs** compare prose (one line per text
    block, `line_diff`), against the previous checkpoint or `?against=<cp-id>`; a title-only
    change is `renamed`, and the baseline has no diff (it is not a change). The preview's
    chapter list carries titles and counts but no bodies (each body is fetched when opened).
    Blob reads and diffs run on the blocking pool.
  - **Restore is a forward write**, for checkpoints and git-era commits alike, holding the
    history lock, then the `book:` lock, then (sorted) the lock of every chapter in the
    current structure or the target for its whole run, so no sync round or REST write can
    land between its steps (every other path holds one document lock at a time, so this
    cannot deadlock). Inside: a checkpoint of the current state (so undebounced edits
    survive), one canonical structure edit setting the chapter list (deleted chapters come
    back with their ids), each body through `sync::apply_body_content`, the mirror marked,
    then a "Restored to: …" checkpoint. If the current state cannot be captured the restore
    still goes ahead but removes no current chapter (its text would be kept nowhere). If a
    body write fails the request answers 500 naming the chapters, and what was reached is
    recorded as an ordinary checkpoint, never as "Restored to". Document identity (lineage,
    epoch) is unchanged, so devices merge it. Book settings are not restored.
    `restore_to_commit` is used only for a book that is not cut over or has no canonical
    copy. The mirror flushes structures before bodies, so a re-added chapter has a git
    file (`mirror_chapters` → `create_chapter`) before its body is written.
  - **The list:** for a book with checkpoints, checkpoints newest first, then the git log
    up to its first checkpoint (`list_commits_until`, topologically sorted so same-second
    commits keep their order) with `archived: true`. Later git commits are mirror
    duplicates and are not listed. A book with no checkpoints lists its whole git log.
    `?archived=false` pages the checkpoints alone and `?archived=true` the archive alone;
    without it the two are one list (what older clients read).
    `GET /books/{id}/history-start` → `{"started_at"}` dates the divider. The panel shows
    the recent section with "Load older", then "Before <date>" and a "Show earlier
    versions" button that loads the archive with its own paging, so the archive is always
    reachable however many checkpoints there are. Git-era entries preview and diff from
    git as before. There is no server-wide epoch.
  - Deleting a book deletes its Book row first, then (under the history lock) drops its
    queue entry, its checkpoints and `_history/{book_id}/`; a recording that finds the row
    gone records nothing, so a pending or in-flight checkpoint cannot bring it back.
  - **Storage:** blobs are gzip-compressed (`flate2`) and named by the hash of the
    uncompressed bytes; blobs written before compression (no gzip magic) still read.
    Measured: a ~3,000-word chapter (~20 KB of DocNode JSON) is ~7 KB per checkpoint that
    changes it (English prose compresses to ~35%); the snapshot is a few hundred bytes.
    Nothing is pruned.
  - **For F6:** the archive reads (`list_commits_until`, `list_chapters_at_commit`,
    `get_chapter_at_commit`, `diff_commit`) are what must survive in `plotweb-git`. A book
    with no repo simply lists no archive.
- **F6 — Stop writing git.** The server never writes a git repository again. Git is a frozen,
  read-only archive, read only by F5's archive history (`list_commits_until`,
  `list_chapters_at_commit`, `get_chapter_at_commit`, `diff_commit`), git-era restore (a
  forward canonical write), F4's one-time pin conversion (`get_book_at_commit`) and F3's
  `doc_times` boot pass. Repositories are never deleted.
  - **The transition** (`src/f6.rs`, `f6::prepare`, run from `boot_state` before SQLite or
    rhypedb is opened and before any pass or the mirror starts). If the marker
    `{backups}/pre-f6.json` exists the server is in F6 mode; that file is the one switch.
    The transition is refused (F5 mode, logged) unless `PLOTWEB_CUTOVER_BOOKS=*`: a book
    that is not cut over is written to git first, so its canonical copy may be stale.
    `main` binds :3000 before any of this and serves `/health` 200 and everything else 503
    ("starting") until boot finishes (`BootGate`), so however long the backup takes, the
    platform's health check (10 s interval, 5 s timeout) never restarts the container in
    the middle of it. Otherwise, on the first boot of an F6 build:
    1. **Every book gets a canonical copy** (`ensure_canonical`). A missing `book:` document
       or a missing body the canonical structure lists is created from git
       (`backfill::backfill_absent`, which only ever writes a document that does not exist,
       so nothing newer is overwritten). A canonical document that exists but cannot be
       read, or a book git cannot read either, stops the transition. A body neither has (a
       device chapter not synced yet) is counted, not a failure.
       Then **git is caught up** (`f6::diverged_documents`, the shadow pass's comparison
       over every document both hold, one read each, then `catch_up_git`). Git is usually
       *behind* a cut-over book: the mirror queue is in memory, so a restart inside its 30 s
       debounce loses the pending write, and nothing re-mirrors that document until it is
       edited again (any edit just before a deploy). Rarely it is *ahead* (a git write whose
       canonical write then failed). Under cutover `*` the canonical copy is what every
       reader has been served, so for each differing document git is written from it
       through the mirror's own write path (structures first, then bodies). Before that,
       each affected repository's HEAD is tagged `pre-f6-catchup` (annotated, naming the
       transition) so git's previous version stays reachable even if a write amends the
       last commit, and it goes into the bundle; afterwards a commit
       "PlotWeb F6: brought up to date with the canonical store…" records it. Each document
       is logged with the commit that held git's old version. The comparison then runs
       again: only a document that still differs (the mirror refused, e.g. a canonical
       structure that lost every chapter, or a write failed) keeps F5, listed, to be
       settled by hand (`shadow-report`, then `reconcile` per document).
    2. **Disk check**: the size of every repo's `.git`, the canonical store, rhypedb and SQLite,
       plus 20% and a 64 MiB reserve, against `fs2::available_space` of the backup root.
    3. **Backup** into `{backups}/pre-f6-<UTC>.partial/`: a `git bundle` of each repository
       (written with libgit2's pack builder in bundle v2 format, since the runtime image has
       no `git` binary), each one verified by indexing it into a scratch repo and walking
       every commit and tree, and its refs compared with the repo's (plus `git bundle verify`
       when a `git` binary is on PATH); copies of the canonical store (`crdt/`), rhypedb
       (`rhypedb/`) and the SQLite files (`sqlite/`), each size-checked. Both databases are
       copied before this process opens them, so the copies are consistent.
    4. **Tag** every repository `pre-f6` at its HEAD (the last git write), checking the tag
       equals the HEAD the bundle carries. Then `MANIFEST.json`, the rename to
       `pre-f6-<UTC>/`, and the marker (counts, sizes, backfilled docs, tagged HEADs,
       timestamp) written via temp file + rename + directory fsync. Before the manifest,
       every file and directory of the backup is fsynced (`f6::sync_tree`), so a power cut
       cannot leave a marker over a backup that was only in the page cache. One log line:
       `[f6] backup … ok: …`.
    Any failure removes the `.partial` directory (or, if only the marker could not be
    written, the completed `pre-f6-<UTC>/` and the tags this attempt added, so retries
    never stack full copies and a `pre-f6` tag always means a freeze completed), prints a
    loud `NOT STOPPING GIT WRITES`
    banner with the reason, and boots in **F5 mode** (mirror running, every git write as
    before). The transition is retried on every boot. `PLOTWEB_F6=off` skips it (stays F5).
    `PLOTWEB_BACKUP_DIR` overrides the backup root (default: `backups/` beside `DATA_DIR`,
    so `/data/backups` in production, on the same volume).
  - **Every F6 boot** (marker present) runs step 1's backfill again, and only that: a
    document an F5 build wrote to git alone while rolled back to (an F5 import writes bodies
    to git only) would otherwise read as blank. It fills only documents the canonical store
    has no copy of, never touches one it has, and a problem it finds is logged without
    unfreezing anything. (It cannot add to the structure a chapter an F5 build put in git's
    structure only; see Rollback.)
  - **Frozen is sticky.** An unreadable marker still means F6: it exists only because a
    backup completed and the server then ran frozen, so everything since lives in the
    canonical store alone, and F5 mode would restart paths that treat git as a source
    (boot backfill, `edit_cutover_structure`'s legacy fallback) and could write git's
    pre-freeze state over it. The boot logs a loud banner and describes the backup from the
    newest `pre-f6-*/MANIFEST.json` instead (copy it over the marker to silence it). A
    marker whose backup directory is gone gets a banner too. A *missing* marker with
    repositories tagged `pre-f6` (it was deleted or lost) is a **refreeze**: a fresh backup
    without the cutover and divergence checks (git is stale by design), and F6 even if that
    backup fails (loudly; retried next boot).
  - **F6 mode** (`AppState.storage` frozen; `AppState::git_is_live()` / `live_git()`):
    `BookStore::freeze()` makes every write method return `GitStoreError::ReadOnly` as a
    backstop; the mirror is never spawned and its queue is disabled; every book is cut over
    whatever `PLOTWEB_CUTOVER_BOOKS` says (logged as ignored); the git-era SQLite→git
    migrations are skipped. Every route writes canonical only, never a quiet fallback to
    git. A **structure** write that cannot be made (book metadata, chapter/note create,
    rename, reorder, move, delete) answers 500 (`CanonicalWrite::Failed`). A **body** save
    that cannot be stored answers 200 with the save receipt's "not stored" warning
    (`save_warning`, the same path F5 used): the editor shows it and keeps the text, which
    is the behaviour the client is built around; creating a note *with* a body (REST or MCP)
    fails outright instead, since nothing would hold the body. Reads never fall back to git
    for live content or metadata; a book without a readable canonical structure is a
    404/failed read. A body whose canonical copy exists but cannot be read is an error, not
    an empty body: 500 "could not be read" for a chapter or note (and for the lists that
    carry bodies), 500 from export and the beta views, a tool error from MCP. A body that
    genuinely has no document reads as empty. A REST body write to a body no document holds
    yet creates it (`apply_cutover_body`), as before.
  - **New books** get no repository: `create_canonical_book` writes the `book:` document
    (title, description, created date, empty chapter and note lists; typography, cover,
    calendar and span rule set later all live there too). Import mints ids, writes each
    body, then appends the chapters to the structure in one edit. MCP `create_note` with a
    body stores the body before publishing the note. History of a repo-less book is
    checkpoints only.
  - **Deleting a book** is archive-then-delete (`f6::BookArchive`). First, in F5 and F6
    alike, `{backups}/deleted-books/<id>-<UTC>/` is made: the book's directory under
    `DATA_DIR` (repositories and images) is **moved** there (it is the archive's root),
    and copies of its canonical `book:`, chapter and note documents (each under its
    document lock) and its checkpoint history go into `crdt/` in the canonical store's own
    layout (`crdt/_history/<id>/`), with the checkpoint rows in `checkpoints.json`; all
    fsynced. If any of that fails it is undone and the delete answers 500 with nothing
    deleted. Then the row, beta data and checkpoints go as before, and in F6 the canonical
    documents. Recovering is copying `crdt/*` back into `PLOTWEB_CRDT_DIR` (and the
    directory back into `DATA_DIR`) with the server stopped, then re-creating the `Book`
    row. Nothing deletes a repository or, since F6, the only copy of a book's text.
  - **Retired, gated rather than deleted:** the mirror (not spawned), shadow and reconcile
    (`PLOTWEB_SHADOW_ON_BOOT` / `PLOTWEB_BACKFILL_ON_BOOT` / `PLOTWEB_AUDIT_ON_BOOT` are
    ignored with a log; the `reconcile`, `backfill-migration` and `shadow-report`
    subcommands refuse once the marker exists), and every `apply_cutover_structure*` path
    that re-read git's structure (early return). They stay compiled so an F5 build and these
    tools keep working on a server that never transitioned.
  - **Rollback** (redeploying an F5 build after F6 ran). **Prefer restoring from the
    backup** (DEPLOY.md) **if anything looks wrong**; roll back only to escape a bug in the
    F6 build itself, and as briefly as possible. The F5 build ignores the marker and starts
    the mirror again; for the canonical store to stay authoritative it needs, exactly:
    - `PLOTWEB_CUTOVER_BOOKS=*` (otherwise uncut books read and write git, which is stale
      at `pre-f6`, and every F6 edit to them disappears from view);
    - `PLOTWEB_BACKFILL_ON_BOOT`, `PLOTWEB_SHADOW_ON_BOOT`, `PLOTWEB_AUDIT_ON_BOOT` and
      `PLOTWEB_RECONCILE_ON_BOOT` unset (the backfill projects stale git text into documents
      no client has claimed; the shadow and audit reports would compare against a stale
      git and mislead);
    - never `plotweb-server reconcile --prefer git` (it rebuilds canonical documents from
      the stale git, discarding everything written under F6).

    What it then does: git is stale at `pre-f6`; the F5 mirror catches each document up the
    next time it changes (a structure change carries the whole structure). Books created
    under F6 have no repository, so the mirror logs git write errors for them and their
    history is checkpoints only.

    **Residual risk, which F6 cannot remove** (the F5 build is fixed): on F5, a *transient*
    canonical read/write error during a structure edit makes `edit_cutover_structure`
    return `Legacy`, and the legacy path (`apply_cutover_structure`) writes **git's**
    structure over the canonical one. During a rollback git's structure is the pre-F6 one
    (or one the mirror refreshed since), so a single such error can revert a book's
    chapter list, titles and notes tree to their state at the freeze; bodies are not
    touched, and the lost structure is recoverable from the newest checkpoint or the
    backup. F5 imports also write bodies to git only. Git is deliberately not kept in step
    to soften this: it stays frozen.

    Rolling forward again: the marker is still there, so the F6 build boots straight into
    F6 without a second backup, and its every-boot backfill gives any body an F5 build
    wrote only to git a canonical copy. It cannot recover a structure the F5 legacy path
    reverted (above), nor add a chapter that F5 put only into git's structure; check the
    F5 logs for `canonical edit failed, writing git first` (or `canonical edit worker
    panicked`) after a rollback and restore those books' structure from a checkpoint.
  - Tests: `tests/stop_writing_git.rs` (REST and device writes leave every repo byte-for-byte
    untouched; a repo-less book works across lists, chapters, notes, history, export, beta
    live and pinned, MCP and import; the backup is taken once with verifying bundles,
    copies and tags; a blocked backup root, too little disk or `enabled=false` keep F5 with
    the mirror carrying writes into git; a git-only book is backfilled before freezing; an
    unreadable canonical copy keeps F5; delete moves repos aside; the archive stays
    readable and a git-era restore writes forward without moving HEAD; review fixes: every
    F6 boot backfills a git-only body, the transition waits for cutover `*`, git behind
    canonical (a body and a rename lost with the mirror queue) or ahead of it is caught up
    and frozen with its old version tagged, a divergence the catch-up cannot settle keeps
    F5, a deleted book is recoverable from its archive, an unreadable body
    is a 500/tool error and never blank, an unreadable marker stays frozen and finds the
    backup, a failed marker write leaves no copy or tag behind, a lost marker refreezes,
    and `/health` answers while booting). `TestApp::new()` is
    F5, `TestApp::new_frozen()` F6, `TestApp::boot(opts)` boots the production way.

## Invariants every slice keeps

- Unsent device work survives. Nothing in phase F rewrites a body document.
- A book with no canonical copy keeps working (git fallback) until F6, and F6 first proves
  none is left: its transition creates every missing copy from git and refuses to freeze
  git while any document has no usable canonical copy.
- The desktop app is smoke-tested on every slice: login, open book, edit, sync, and the
  surface the slice touched.
