# Phase P — books → projects

Status: **plan agreed, open questions decided** (2026-12-09). Phase F is finished: the canonical
Automerge store is the only live copy and git is a frozen archive.

The six decisions of 2026-12-09 (see `design/06-projects-mockup.html`) are fixed: one home per
node; any node can have a body; roles explicit, defaulted from a per-manuscript level stack and never
re-roled by a move; notes project-wide, chapter-local notes are excluded children; no sigils in
prose, a structured scene card instead; panes are free splits capped at 3 columns × 3 panes.

## What the code tells us

- **There is no client version gate.** Old clients already treat an unknown status (e.g. 426) as
  "back off and retry" with local work intact, so a gate can hold them safely; they just can't say
  why yet.
- **All structure goes through two seams** in `routes/mod.rs`: `cutover_structure()` (read) and
  `edit_cutover_structure()` (write). Chapters, notes, books, import, export, beta, MCP, sync and
  checkpoints all sit behind them.
- **A node's kind comes from its doc-id prefix** (`chapter:` / `note:`) in three places.
- **Moves duplicate today**: a move is delete-from-one-list + insert-into-another, so two offline
  moves of the same node merge into two copies.
- **The client re-implements the structure logic by hand** (`local_book.rs` mirrors
  `plotweb-crdt`). Tree logic must not be duplicated like that — two replicas computing different
  trees is the worst possible bug.
- **The editor assumes two fixed surfaces** (one chapter, one note), with one flush path keyed on
  the single active pane.

## Data model

A new `project:{id}` document (same id as the book); `book:{id}` is kept, frozen, as the rollback copy.

- `meta`: title, calendar, span rule.
- `manuscripts`: per manuscript `{levels, numbering, font_settings}`.
- `nodes`: per node `{title, kind, role, numbered, excluded, body, facets…, loc}`.
  - `body` names the node's body document explicitly. Existing nodes keep `chapter:X` / `note:Y`;
    new ones get `node:Z`. Prefixes become opaque names; nothing branches on them.
  - `loc` is one last-writer-wins value `{parent, pos, stamp, prev}`, so parent and position always
    change together. `pos` is a fractional index (ties by node id); `stamp` is a Lamport counter.
- **Concurrent moves** follow Kleppmann et al.'s move semantics: replay in stamp order, skip a move
  that would put a node under itself (the node stays at `prev`). Locally, a cycle-making move is
  refused before it is written. **Orphans** (parent deleted concurrently) reappear at the notes root
  with a "recovered" badge and never count as included. Nothing is ever duplicated or lost.
- **One pure tree implementation** in `plotweb-common::tree` (no Automerge dependency), used by both
  server and client.

## Slices

Each slice is one PR, tested (`cargo test`, e2e, native desktop smoke) and deployable on its own.

| Slice | What | The author sees |
|---|---|---|
| **P0** Device identity + upgrade gate | Every request names its client schema/version/device. The server records last-seen per device. Clients learn a 426 "Upgrade" state: stop all sync for that book, keep recording locally, show "update PlotWeb; N unsent changes kept". | A **Devices** list in Settings. Cut a desktop release. |
| **P1** Tree core | `plotweb-common::tree` + `plotweb-crdt::project`, unwired. Includes `project_from_book`, `legacy_view()` (project → today's flat book) and `apply_legacy_edit` (today's edits → tree ops, only while flat). Property tests: N replicas with random concurrent moves/creates/deletes always agree; every node exactly once; no cycles; round-trip for every production book shape. | Nothing. |
| **P2** Server projects behind a flag | `PLOTWEB_PROJECTS_BOOKS` (like cutover), empty in production. For flagged books the two seams serve `legacy_view` / `apply_legacy_edit`, so every existing caller is unchanged. Sync learns a `project:` doc. Every sync request (structure **and** bodies) from a client below schema 2 answers 426 for a flagged book. Checkpoints read the project doc. A `projects-audit` dry run. The whole server suite re-runs with the flag on. *As built:* the project is created once by the server (a boot pass before serving, lazily under the project's lock for books flagged or created later), never re-seeded; a refused book stays on `book:` ungated; session REST writes from schema < 2 are gated too (bearer/MCP, beta and reads are not); `book:` of a flagged book answers 410 `moved_to_project` to schema ≥ 2; adapter refusals answer 409; the dry run is `PLOTWEB_PROJECTS_AUDIT=on` at boot; the suite flag is `PLOTWEB_TEST_PROJECTS=1`. Review fixes: a project is served only while `book:` is at the heads recorded when it was seeded (`_projects/{id}/seed`), else the book is refused with a loud log (stale after a rollback, or unreadable), never re-seeded; every body has one owning book (`_owners/{doc}`, boot backfill, first claim wins), closing cross-book body access through a client-written structure for `book:` and `project:` books alike (an unreadable owner record is a read error, 500 on REST and sync and a failed checkpoint capture, never an absent body; the boot backfill rewrites it when exactly one book names the body); the client takes a REST 426 as the P0 hold. | Nothing. |
| **P3** Client speaks project docs | Dormant unless the server says `model: "project"`. Never seeds a project doc from REST (fetches the canonical one). On first open, a device's unsent structure work in its old `book:` doc is replayed through the server. Gate test: a device holding unsent body **and** structure work meets the migrated doc and still has its work. *As built:* `CLIENT_SCHEMA` is 2 (`PROJECT_SCHEMA` = 2); REST `Book` carries `model: "project"` for a served project (omitted for `book`), and a 410 on `book:` sync or a `project:{id}` key in a heads sweep switches an open book mid-session. The client fetches `project:{id}` with `GET …/sync/project:{id}` and never seeds one; with no copy and no server it opens the book read-only with a notice. Structure edits (chapters and notes: add, rename, reorder, delete, move, facets, collapse) are made on the device's copy only, through `apply_legacy_edit` against a book-shaped *shadow* of `legacy_view` (no REST structure writes for a project book: a REST create plus a local create would write one id twice), and synced as `project:`; a refusal (`DidNotLand`, a non-flat project) rolls back and shows "That change could not be made: the book changed on another device (a sync conflict). Try again after it has synced." New chapters and notes get `chapter:`/`note:` bodies (never `node:`). Legacy replay is client-side, pushed through the server's validation: the diff basis is the server's frozen `book:` (`GET …/sync/frozen-book`, 404 unless the book moved), merged with the device's `book:` copy; `base` = frozen merged with the device's copy at its last replayed heads; a three-way merge (`replay_plan`) against the project's legacy view keeps the server's side of every conflict and lists it in one notice; the marker `_replayed/book:{id}` (the device's `book:` heads) makes it idempotent, and the `book:` unsent marker is cleared once replayed. The server validates every pushed `project:` (`check_push`): skeleton unchanged, no node key deleted or replaced, reserved ids, every freshly written `loc` readable with a live parent, a trash move must record a `took` containing the node, a newly named body must be `chapter:`/`note:`/`node:` and not owned by another book; a refusal answers 409 `invalid_project_write` and nothing is stored. Review fixes: an unreadable owner record answers 500 (retry, nothing set aside), never 409; `check_push` also refuses a `took` rewritten without a fresh `loc` for the node; a 409 no longer sets the device's whole copy aside: it is kept as a rescued copy, and its work is carried onto the server's copy by a three-way `replay_plan` over the history both share, leaving out only conflicts and the nodes the refusal names (one notice), at most three times a session; the replay starts after the session's first good project sync, takes a cross-tab `localStorage` lease, skips (and reports) a re-add of any node the project already has, trash included, and is marked only once a project round confirms it (a 409 rolls it back); the structure model is cached per book (`_model/{id}`) for lists built offline; rollback awareness on both sides (client notice for unsent project changes on a book served from `book:` again; server boot warning for unflagged books whose project moved past its seed); the server validates pushes by forking at the stored heads only when a `project:` round moved them (no per-round clone); device-row writes are serialised (the cap could be overshot). Final round: `replay_plan` never reports theirs == ours as a conflict (a repeated replay is silent); the rollback notice needs REST to say the book exists and reads as `book`; a project that cannot be checked or read answers 500 on its sync routes; a set-aside structure copy is viewable as a chapters-and-notes listing (chosen over automatically re-running old copies, which could replay stale work over later edits); `drop_note` reports lifted children and never removes one it cannot lift; the refused-node set is per refusal; a project book's chapter list keeps the live word count of chapters REST never listed. Test hook: `localStorage.plotweb_client_schema` (web) / `PLOTWEB_CLIENT_SCHEMA` (desktop) can only *lower* the schema a build reports. | Nothing. Cut a desktop release. |
| **P4** Production flip | **Needs the author's go-ahead**, and the Devices list must show every device updated. First boot backs up (reusing F6's backup code, sticky marker) and creates `project:{id}` per book — idempotent, lossless (no body or `book:` doc written). Rollback until P7: redeploy P3 with the flag empty. *As built (the code; the flip itself is the runbook below):* **backup** — no project is created unless a backup taken before it covers its book. `{backups}/pre-projects.json` lists every backup and what it `covers` (ids or `"*"`). `boot_state` takes a full backup `{backups}/pre-projects-<UTC>/` (the whole canonical store incl. `_history/`, rhypedb, SQLite + WAL; not git, frozen since F6 and already in `pre-f6`) before the stores open, only when a flagged book with no project is covered by none (nothing flagged, a missing or empty `@file` included, takes nothing); a book flagged at runtime or created flagged that none covers gets a canonical-store backup just before its project (one at a time). A canary flip of one book and a later `*` flip therefore each get a fresh copy. The copy/fsync/staging/marker code is `src/backup.rs`, shared with F6. A refused or failed backup leaves every uncovered flagged book on `book:`, ungated, with one loud banner, and is retried only at the next boot. Books that already have a project need no backup: an unreadable or lost marker never un-serves them (an unreadable one is kept aside when the next backup is recorded). Fold-back writes only what `book:` can show (`projects::foldable`) and names the rest; one decision per lock hold (`projects::Decision`; a checkpoint restore threads its decision to its captures). **Fold-back** — a book with a project that is not project-backed (flag emptied at boot or in the `@file`) has `legacy_view(project)` written into `book:` (only if it differs from the normalized `book:`) before `book:` is read or written, under `project:` then `book:` locks; refused loudly (nothing overwritten) if `book:` itself moved past the in-step point. **Catch-up** — a re-flagged book whose `book:` moved (rollback edits) has its project's store keys copied to `{backups}/project-catchup/<id>-<UTC>/`, then `book:`'s structure applied to the *same* project as one legacy edit (`prepare_book_edit` + `apply_legacy_edit`, keep-unmentioned); never re-seeded, so trash/`took`, recovery flags and settled locs survive and devices' copies keep merging; an adapter refusal or unreadable project refuses the book (on `book:`, ungated, "needs a decision"). The seed record `_projects/{id}/seed` became the **in-step record** (`book_heads` + `project_heads`, `how` = seed / fold-back / catch-up / matched). **Race-free:** which document is live is decided only under the `project:{id}` lock (`projects::resolve_held`), every writer of either structure document (REST seams, `book:`/`project:` sync rounds and adoption, checkpoint capture/restore) holds it for its whole decide-and-write, and readers ask `projects::mode` (lock-free only for a decision this process already made with the flag unchanged since). No client change: a rolled-back `project:` answers 404 (P3's rollback notice; local work kept) and a re-flagged `book:` 410 (P3 switches back; `…/sync/frozen-book` is `book:` as the catch-up read it). Tests: `tests/projects.rs` (P4 section), `tests/project_push.rs`, e2e `projects.spec.ts` (flip → edit → rollback → legacy edit → re-flag). | Nothing changes. |
| **P5** Tree-aware surfaces | Export walks title → body → children (heading level from role). Word counts and search cover included nodes only. Checkpoint snapshots v2 record the tree (v1 still reads and restores). Beta live views use tree order (frozen pins need nothing). **MCP ban becomes "anything inside a manuscript"**: no moves that change included status, no excluded toggles, no titles of included nodes; boundary tests added. *As built:* **one walk** — `Tree::sections(root, levels)` (`plotweb-common::tree::reading`): the included nodes below a manuscript root in `included_reading_order` (title → body → children), the root itself only if it has a body (heading 0), each with `heading_level` = the role's 1-based place in the manuscript's `levels`, else its depth. `plotweb_crdt::project::ManuscriptView` is the tree every surface reads: the project's own (`of_project`), or for a `book:`-served book the tree its project would have (`of_book`: `normalize_book` + the very records `project_from_book` seeds, `seed_records`, written nowhere; a migration refusal falls back to the chapters alone). Server side it is `src/manuscript.rs` (`read`, `parts`, `part`, `chapters`, `body_docs`): a `chapter:{id}` body of node `{id}` is read through the same `routes::canonical_chapter` as the chapter list (git fallback included), any other body (`node:`, a note moved in, a body on a container or the root) through `read_canonical_body` (owner-checked, unreadable = error, never blank). **Surfaces** — export (`ExportChapter { title, content: Option, level }`: `#`×level / `HeadingN` / `<hN>` + nested EPUB contents; a container prints its heading only; a subset selects a section with everything nested in it), the dashboard word count (included bodies' cached counts), beta live views and new pins (sections in reading order, `sort_order` = place; a reader's `max_chapter_index` keeps its meaning, the place in the top-level chapter list the author sets it from (the legacy chapter list, excluded chapters included): a section is readable iff its top-level node's place there is within it (`manuscript::Part::limit`, the root's own body counts 0; a frozen copy carries the places that differ from `sort_order` in `ReaderBook::limits`, empty for a flat book), and an excluded node's subtree is never a section), MCP `book_outline` (a `depth` field only for a section not at depth 1), `read_chapter`, `search_manuscript`, `manuscript_stats`, `add_review_comment`, `list_feedback` titles. Excluded, trashed and recovered nodes are never read, counted, searched, exported or shown. REST `/chapters` stays the legacy chapter list. **Checkpoints v2** (`checkpoint.rs`, `SNAPSHOT_VERSION` 2): every manuscript node depth first, excluded ones included, with `parent` / `excluded` / `body` (when not `chapter:{id}`) / `container` / `role` / `unnumbered`, each omitted at its flat default, plus `root` and the root's own body as an entry; a v1 snapshot reads as a flat v2 one and a flat book's v2 snapshot compares equal to its v1 (a role recorded on one side only is no difference; v2 records "no role" as `no_role`, so a v2-vs-v2 role change, losing one included, is a change), so the deploy records no spurious checkpoint (except once for a damaged `book:` with duplicate or unusable chapter ids, which v2 cannot record; a restore never removes such a chapter). History lists a version's included entries; its `aside` entries are not chapters of the version (restoring it does not bring them back) and are read through `GET /api/books/{id}/history/{cp}/aside` (id, title, document, content, word count; the client does not show them yet). `aside` is never compared: a checkpoint is skipped as unchanged only if its manuscript is the same and it keeps nothing aside the previous one did not, so a refused restore leaves no spurious checkpoint. Restore: a flat target (v1, git commit, flat v2) onto a flat current shape takes the P2/P4 path unchanged (legacy adapter or `book:`) when it brings nothing back from outside the manuscript but childless chapters from the trash; onto a project otherwise it is `project::restore_manuscript` — top down `create_at` / `restore` + `move_to` / `set_fields`, nodes the version lacks trashed only if the version restored over was kept, the result checked node by node, run on a loaded copy under the held `Decision` and saved once (a refusal is 409 `CONFLICT_ERROR`, nothing saved); a v1 target with no roles keeps each node's role (a node it brings back gets `default_role` for its depth); a v2 role, none included, is restored exactly. **Nothing lost, nothing silently included:** before any write, the BeforeRestore checkpoint captures as `Snapshot::aside` entries (never restored) the current body of every version node outside the current manuscript (cut to the notes, in the trash, a deleted chapter's document) and every other body document the version names that no manuscript entry holds (a node or root that names none or another now, a container); only this book's documents that exist, owner-checked; if that capture fails the restore is refused (500, nothing written). Known cost: aside documents are read whole under the locks, with no reuse of earlier captures. A node brought back from outside comes alone: what the version did not have under it is detached to the notes root if it was live (`RestoreReport::detached`: excluded from the manuscript, never trashed) and stays in the trash if it was there (`left_in_trash`); without a kept copy, an extra that the restore would newly make included is detached too. A node, the manuscript root included, whose current body document is this book's (or nobody's) and not the one the version names keeps its current one (`kept_bodies`) and the version's text is written into it; another book's document is replaced by the version's name. A node the version had without a body loses its body name only when the version replaced was kept. A non-flat version onto a `book:`-served book is refused before anything is written or kept, `RestoreError::Unexpressible` → 409 with a message saying why (also a version of another manuscript). Restore locks every body document of the current manuscript and of the version. **MCP** — `tree::agent_may(tree, AgentEdit)` is checked on one read of the book's tree (`manuscript::read_checked`) before every `create_note`/`update_note` write: no create under a node that includes its children, no rename/body/move of an included node, no move that would make a node included, no move to the manuscripts root at all, never an `excluded` toggle; notes outside every manuscript stay writable; unknown nodes fail closed, and so does a cut-over book whose tree cannot be read (store error, unreadable project: the tool refuses). The check is not held across the write (the notes routes take the structure lock themselves): an author edit landing in between is not seen, the same window any two notes writers share. The tool list is unchanged. **Parity** — `tests/tree_surfaces.rs` proves, for flat books served from `book:` and from their project, export bytes (Markdown exact; DOCX/EPUB every entry but the dated/uuid ones) = `plotweb_export::export` over `GET /chapters`, dashboard counts and beta views = the chapter list; `ManuscriptView::of_book` == `of_project` after a migration across flat shapes (`plotweb-crdt` tests); the existing export, beta, checkpoint and MCP suites pass unchanged in both suite modes. Non-flat: nested scenes with `node:` bodies, a container part, excluded, trashed and recovered nodes (`tree_surfaces.rs`, MCP tests), v2 restore round trip, flat-onto-nested restore, the `book:` refusal. **Client:** unchanged — the chapters pane total sums the legacy chapter list, which equals the included-only total for every flat book; P7's binder must take it from `tree.included`. **Deferred:** the note tools (REST and MCP) still write through the legacy adapter, so on a project that is no longer flat every note write is refused (409) until a later slice gives them a tree path; the history modal shows nothing when a restore is refused (pre-existing: it ignores every error). | Nothing yet (flat books read exactly as before). |
| **P6** Projects in the chrome | Routes and dashboard become projects; a one-manuscript project opens straight into it. | Project cards. |
| **P7** Unified binder | One tree replaces the chapter list and notes pane: excluded toggle, level stack and roles, numbering, bodies on containers, cut a scene = drag it to notes. Native move operations replace the adapter (old clients are already blocked since P4). **The rollback window closes here.** | The new binder. |
| **P8** Scene card | POV, setting, cast, when, status, synopsis as facets; scenes with a "when" join the timeline; character notes get "Appears in". | Scene cards. |
| **P9** Many manuscripts | Create, move between, duplicate-as-draft (new body docs, new lineage). Beta links per manuscript; export, stats and typography per manuscript; import into a chosen manuscript; MCP `list_projects` / `manuscript_outline`. | Several manuscripts per project. |
| **P10** Panes | (a) 1–3 columns + follow mode, (b) stacking in a column, (c) edge-drop splits and presets, (d) narrow-screen tabs. Layout is per device. | Split panes. |

## P4 flip runbook

The flip is a deploy-config change, made by hand with the author's go-ahead; nothing in the code
turns it on. **Production flips by setting `PLOTWEB_PROJECTS_BOOKS` and restarting**, never by
editing an `@file` at runtime: only the boot backup, taken before the stores open, is a
consistent snapshot. A book flagged at runtime (an `@file` edit, which is for e2e and testing)
gets a best-effort copy of the open canonical store (checked by file count and bytes only),
taken before its project lock so it does not stall other requests.

1. **Audit (dry run).** Deploy with `PLOTWEB_PROJECTS_AUDIT=on` (flag still empty). It migrates
   every book in memory and writes nothing. Expect one line per book (repairs, refusals,
   `legacy_view == normalized`) and the total
   `[projects] audit: N books, R repaired, X refused`. Every refusal needs a decision before the
   flip (a refused book simply stays on `book:` after it, ungated). Remove the variable again.
2. **Devices.** Settings → Devices: every device that edits these books must show
   `needs_update: false` (client schema 2). An old device is blocked from every flipped book
   (426, its work kept locally) until it updates.
3. **Flip** (optionally a canary first: `PLOTWEB_PROJECTS_BOOKS=<one id>`, then `*`; each
   flip that adds books takes its own fresh backup). Set `PLOTWEB_PROJECTS_BOOKS=*` and
   redeploy. Expected boot lines, in order:
   - `[projects] pre-projects backup: N flagged book(s) without a project and not covered by any backup: taking a full backup`
   - `[projects] pre-projects backup …/pre-projects-<UTC> ok (full, covers *): crdt … (N book document(s)), rhypedb …, sqlite …`
   - `[projects] project-backed books: every book (*)`
   - one `[projects] book X: created, …` line per book (with any repairs)
   - `[projects] boot: N flagged book(s): N created (R repaired), 0 already had one …, 0 refused …`

   If the backup fails you see the `NO PROJECT WILL BE CREATED for a book no backup covers`
   banner instead and those books stay on `book:`, ungated; fix the cause (usually disk space)
   and restart. Later boots say `every flagged book without a project is covered by an earlier
   backup (…); none taken` and `0 created, N already had one`. A book created later (flagged by
   `*`) is already covered by the `*` backup. `pre-projects.json` lists every backup with what
   it covers; the newest covering a book is the one to restore that book from.
4. **Rollback** (until P7). Empty `PLOTWEB_PROJECTS_BOOKS` and redeploy. Every book whose
   project changed since the flip is folded back into `book:` at boot:
   `[projects] book X: no longer project-backed: its project's structure was folded back into book: (nothing lost)`
   and `… N unflagged book(s) folded back, 0 with nodes book: cannot show, 0 fold-back(s) refused`.
   A `FOLDED BACK ONLY PARTLY` line names every node `book:` cannot show (nested under a
   chapter, in another manuscript, an unreadable location, a `node:` body): those stay in the
   project, untouched, and come back on re-flag; nothing is deleted. P3 clients cannot make
   such shapes (they write flat books with `chapter:`/`note:` bodies), so this needs a client
   from a later slice or a hand-edited project. **If such a book is then edited on `book:`
   during the rollback, the re-flag catch-up may be refused** (the adapter cannot apply
   `book:`'s edits over a project `book:` never showed whole): the book stays on `book:`,
   ungated, with a `NOT switching … needs a decision` line, the project untouched (a copy is in
   `project-catchup/`), and someone must decide by hand. A `NOT FOLDED BACK` line
   means `book:` was changed behind the project's back: nothing was overwritten, the book is
   served from `book:` as it is, and someone must decide (the project is untouched, and the
   pre-projects backup and checkpoints are there). Updated devices show the rollback notice
   and keep any unsent project changes locally.
5. **Re-flag.** Set the flag again and redeploy. A book edited during the rollback is caught up
   (`[projects] book X: re-flagged after a rollback: book:'s structure edits applied to its project
   (catch-up; the project before it is kept at …/project-catchup/<id>-<UTC>)`); the others say nothing new. A
   catch-up the adapter refuses leaves that book on `book:`, ungated, with a
   `NOT switching … needs a decision` line. No project is ever re-seeded. A refusal holds until
   the next boot, or until the book's flag status changes (an `@file` re-read that unflags or
   re-flags it), when it is decided again; a retried catch-up reuses its earlier project copy
   while the project is unchanged.

## Spikes (in parallel with P1–P4, nothing shipped)

1. **Two editors on one document.** Exit: 1,000 random interleaved edits converge on web and native
   with nothing lost. Fallback: the second pane is a live read-only view.
2. **Per-pane flush.** The flush path and editor surfaces become a registry keyed by surface. Exit:
   closing, replacing or retargeting a pane inside the 3s debounce loses nothing, on every exit path.
3. **Nine live editors.** Exit: with 9 × 5k-word scenes, typing in the focused pane stays under
   16 ms (native) / 25 ms (web) at p95. Otherwise unfocused panes drop to a read view.

## Decisions (the author, 2026-12-09)

1. **Conflicting offline moves:** the later move is undone, with a notice; orphans are recovered to
   notes (excluded, "recovered" badge).
2. **Old clients after the flip: blocked entirely.** A device below schema 2 gets 426 on every sync
   request for a migrated book (structure and bodies), keeps all unsent work locally and shows
   "update PlotWeb; N unsent changes kept". After updating, P3's replay delivers its work.
3. **Duplicate-as-draft** keeps a `source` link as provenance only, no behaviour.
4. **Full 3×3 grid at 1440px:** the binder becomes a sheet once three columns are open.

## Biggest risks

- Client and server computing different trees → one pure `tree` module + property tests.
- The legacy adapter expressing a move as delete + insert → valid only while flat, property-tested.
- Lost offline structure work on old devices → the 426 hold, legacy replay and P3's gate test.
- The rollback window closes at P7 → after that, recovery is the backup plus checkpoints.
- Panes multiply the flush/crosstalk hazards fixed in the v17 hotfix and PR #62.
- Desktop installs are manual, so updates lag → P0's Devices list makes that visible before P4.
