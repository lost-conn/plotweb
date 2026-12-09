# Phase F — retire git

**Status:** in progress (started 2026-12-09). The design `docs/MIGRATION-HANDOFF.md` asked for
before opening phase F. Phase F is also step 1 of the projects restructure
(`design/06-projects-mockup.html`): git mirrors a flat chapter order, and the restructure
should not have to teach that mirror about trees.

## Where things stand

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
- **F6 — Stop writing git.** Back up and tag every repo, disable the mirror, drop the
  `BookStore` writes, and keep `plotweb-git` only as the read-only archive reader for F4's
  conversion (finished by then) and F5's divider. **Irreversible: explicit go-ahead only.**

## Invariants every slice keeps

- Unsent device work survives. Nothing in phase F rewrites a body document.
- A book with no canonical copy keeps working (git fallback) until F6, and F6 first proves
  none is left (shadow report: 0 "no canonical copy").
- The desktop app is smoke-tested on every slice: login, open book, edit, sync, and the
  surface the slice touched.
