# Phase P, slice P7: the unified binder (design pass)

Status: **draft for the author** (2026-12-11), written before any code. It covers what the
binder looks like and does, how its writes reach the project document, how and when the
rollback window closes, the gaps P5/P6 left for this slice, the sub-PRs, the risks, and six
questions only the author can answer (at the end). Background: `docs/phase-p-projects.md`
(the P7 row, the Decisions and the "As built" notes) and `design/06-projects-mockup.html`
(the Workspace and Phone views and their scripts).

**In one paragraph.** One tree in the sidebar replaces the sidebar chapter list, the
chapters pane and the notes tree. A row is a node: a manuscript root, a part, a chapter, a
scene or a note. Dragging moves it, and where it lands decides whether it counts. Every
structure edit becomes a native tree operation (`Project::move_to`, `create_at`,
`set_fields`, `delete_subtree`, `restore`) on the device's `project:` copy, synced as
today. The legacy adapter (`apply_legacy_edit`) stops being the write path. A book
stays foldable back into `book:` while it is **flat**. The first write that makes it non-flat (a
nested scene, an excluded chapter, a scene cut to the notes) is the point of no return
**for that book**. The binder is switched on per book, so that point is reached one book
at a time, after a fresh backup.

---

## 1. What the author sees

### 1.1 Layout

**Desktop** (mockup Workspace view, `.binder`): the binder *is* the sidebar, the same
276px column that holds today's chapter list. It contains, top to bottom:

- The project header, as today: mini jacket, title, word count. The count now comes from
  the tree's included nodes, not from summing the chapter list (P5's note).
- **Manuscript**: the manuscript root row (book icon, P6's manuscript title), then its tree.
  The header's "+" adds a node at the end of the manuscript's top level.
- **Notes**: the project-wide notes tree, with its own "+".
- **Trash**: collapsed by default, at the bottom. See Q3.
- The tools footer stays (Typography, Beta readers, History, Preview, Theme, All
  projects, Sign out). **Timeline** joins it as in the mockup's `.tools`. It is the
  timeline that sits under the notes pane's Tree/Timeline switch today.

The main pane opens whatever was clicked. The full-width chapters pane and the notes tree
pane are gone. A click on the manuscript root opens the **manuscript view**, the
chapters pane grown up (mockup `outline()`): title, words, counts per role, the level
stack and numbering settings, and the root's own body ("front matter") if it has one.
The panes stay one at a time until P10.

**Phone** (mockup Phone view, `#phoneSheet`): the binder is a bottom sheet over the open
document, about 72% of the height, opened from the topbar's menu button, which today opens
the sidebar drawer. It holds the same rows, manuscript first and notes below. Long-press
drags a row, as `notes-dnd.spec.ts` already does for notes. Every row also has a **⋯ menu**
with **Move to…**, so no gesture is needed to move anything (§6, desktop parity).

### 1.2 Rows

The mockup's `row()`, from left to right: the expand twist, an icon (book for a manuscript,
folder for a note with children, page otherwise, a dashed page when excluded), a numeral
(see 1.3), the title, then facet glyphs (entity dot, event bar; these already exist on notes)
and the word count. Included nodes show their own words plus everything included below them.
Excluded and note rows show no count. Collapse state syncs, as `collapsed` does today.

Badges:
- **Excluded**: dimmed italic row with a dashed icon (`.row.ex`). Its whole subtree is shown
  the same way.
- **Recovered**: a small "recovered" pill on a node the tree put at the notes root
  (`Tree::recovered`). Its tooltip names the reason in plain words, for example "was moved
  into *The Survey* on another device while *The Survey* was being deleted". To clear it,
  move the row anywhere, or choose **Keep here** in the row menu (a move to where it already
  is). Either writes a fresh `loc`. Restoring the deleted parent also takes a
  `ParentDeleted` node back home (P1 rule).
- **Undone move** (decision 1): after a sync merge, any node that is new in `Tree::undone()`
  gets one notice. Example: "*Crossing* was moved on two devices at once; the later move was
  undone." The notice uses the existing `structure-notice` banner. Nothing changes on screen
  except the row's place.

### 1.3 Roles, levels and numbering

- Each manuscript has a **level stack** (`ManuscriptMeta.levels`) that is edited in the
  manuscript view, for example *Part › Chapter › Scene*. A node created in the binder gets
  `default_role(levels, depth)`. **A move never changes a role** (decision 3).
- The one exception is copied from the mockup's `move()`: a node that has **no role** (a
  note) and is moved into a manuscript gets the role for its new depth, written in the same
  change. That is a first assignment, not a re-role, and the toast says so ("It takes the
  role *Scene* from the level stack").
- The row menu has **Role ▸** (the stack's names, plus *None*), so the author can change a
  role deliberately. Changing the stack never rewrites existing nodes.
- Migrated books have the stack `["Chapter"]` (`MIGRATED_LEVELS`). Unchanged, a scene nested
  under a chapter would get the role *Chapter*. **Q1** asks what to do about that.
- **Numbering**: only included nodes with `numbered` set are counted. They are counted per
  role in reading order, across the whole manuscript (`Numbering::Continuous`, the default)
  or restarting under each parent (`PerParent`, a manuscript setting). The row menu toggles
  **Number / Don't number**, for a prologue or an interlude. The binder shows the numeral on
  every numbered role except the stack's deepest level when the stack has more than one
  (the mockup numbers chapters but not scenes). Parts show "Part I" in the manuscript view.
  A migrated one-level book therefore reads exactly as today's chapter list, which already
  numbers 1…n.
- Export is unchanged: P5 headings are titles at the role's level. Printing "Chapter 7" in
  exports is not part of P7.

### 1.4 Containers with bodies

Any node may have a body (decision 2). A container opens like any node: its own body in the
editor. Under the title, an empty body shows the placeholder "Text before what this
contains: an epigraph, an introduction (optional)". Below the editor, a plain list of its
children links to each one. The scene cards are P8. Export already prints title, then body,
then children (P5).

### 1.5 Opening a node: which editor

There are still two editors in P7: the manuscript editor (3s debounce, feedback rail, find,
no sigils) and the note editor (800ms debounce, sigils, facets, calendar). **Q2** chooses
the rule. The recommendation is **by role**: a node that has a role opens in the manuscript
editor wherever it sits, and a node with no role opens in the note editor. Under that rule a
cut scene stays prose (no sigil menu, its feedback rail kept), and an excluded scene shows
the mockup's banner: "Excluded: kept in place, but not counted, exported or shown to beta
readers. **Include it**". A cut scene shows: "Not in the manuscript. Drag it back into a
chapter to restore it."

Either way, **the editor opens the node's `body` document as the tree names it**, never
`chapter:{id}` or `note:{id}` built from the node id (see 2.1).

### 1.6 Drag and drop

The geometry is the notes tree's, which `notes-dnd.spec.ts` pins: the top 28% of a row drops
before it, the bottom 28% after it, the middle into it, and the Notes header drops at the end
of the notes root. Every rule below is enforced by `tree::validate_move` before anything is
written. The binder only explains each refusal.

| Drop | Result | What the author is told |
|---|---|---|
| Anything into itself or its own subtree | No drop highlight | (nothing) |
| A manuscript root anywhere | Refused | "Manuscripts stay at the top level of a project." |
| A node beside the manuscript root (top level) | Refused (`NotAManuscript`) | "Only manuscripts sit at the top." |
| An included node to the notes, or under an excluded node | Moved; no longer included | "Moved out of *The Salt Road*. 1,980 words stop counting and beta readers won't see it. Nothing is deleted." |
| A note into a manuscript, not under anything excluded | Moved; now included; gets a role if it had none | "Now part of *The Salt Road*: counted, exported, and in the next beta snapshot. It takes the role *Scene*…" |
| Within a manuscript | Moved; role kept; numbers recomputed | (no toast) |
| A row onto the Trash section | Delete (`delete_subtree`), not a move | See Q3 |
| A trashed row out of the Trash | `restore`, or a move to where it was dropped | "Restored." |
| Any move the merge did not land (`DidNotLand`) | Rolled back | `CONFLICT_NOTICE`, as today |

**Cut a scene** is the second row of the table: drag it to Notes. The row menu also has
**Cut to notes**, which moves the node to the end of the notes root. The node keeps its role
and `numbered` flag. Its number drops out, and the numbers after it close up. Drag it back
and the number returns. Its body, history and beta feedback (anchored on the node id) are
not touched.

### 1.7 The excluded toggle

A row menu item (**Exclude / Include**) and the editor banner both toggle it. It exists
only for nodes inside a manuscript. Notes are never included, so the item is hidden there.
It is a `set_fields(excluded)`, so the node stays where it is. Its subtree goes dim.

**New note here** on a manuscript row creates a role-less, excluded child: decision 4's
chapter-local note. It opens in the note editor (under the role rule) and shows dashed
inside the chapter.

### 1.8 What goes and what stays

- **Goes:** the sidebar chapter list (`sidebar.rs`), the chapters pane's list and reorder,
  the notes pane's Tree view (`render` of `panes/notes.rs`), and the "Manuscript" and "Notes"
  section headers.
- **Stays, reached differently:** the Timeline (footer tool) and the Calendar (from the
  timeline and from a note's time field, as today).
- **Stays as it is:** History, Typography, Beta readers, Find, and Preview.
- **The notes filter bar** (tags, facets, time) loses its home. See **Q6**.

---

## 2. Write path

### 2.1 Client: native operations on the device's copy

Today every structure **and metadata** write of a project book goes through the shadow
`book:` document. The edit is made there and diffed into the project by
`apply_legacy_edit` (`local_book::with_book` → `edit_project`). That adapter **refuses
everything once the project is not flat**. The refusal covers more than chapter and note
moves: renames, note colours, facets, link indexes (`note_links`), typography
(`set_font_settings`), the calendar and the span rule. **All of these callers must move**,
or a non-flat book silently stops saving its typography and its link index. The inventory
is every `with_book` and `edit_structure` caller in `local_book.rs`, `pages/book/mod.rs`,
`panes/{chapters,notes,note_editor}.rs`, and the calendar and typography panes.

The new API is one entry point, `local_project::edit(book_id, |p: &mut Project| -> Result<_, ProjectError>)`:

- It runs the closure on the open project inside **one Automerge change**. This needs a
  public `Project::change(|p| …)` wrapping today's private `atomically`, so a compound op
  rolls back whole: "move into a manuscript and take a role", or "create a node, then fill
  in its title and colour".
- Then it persists, rebuilds the projections and nudges sync, exactly as
  `apply_to_project` does now.
- A `ProjectError` rolls back and shows `CONFLICT_NOTICE`, or a specific message for
  `Move(_)` refusals.
- Metadata writes become `Project::set_meta` and `set_manuscript_meta` (typography is per
  manuscript, already stored there).

**Body names.** A node gets its body name **when it is created**, and the name is always
derived from **its own id**:

- `chapter:{id}` for a node created directly under a manuscript root;
- `note:{id}` for one created anywhere in the notes tree (directly under the notes root or
  nested under another note: `root_of(parent)` is the notes root);
- `node:{id}` for anything else inside a manuscript (a nested scene, a chapter-local note,
  a container), and for a manuscript root that later gets front matter.

The prefixes stay opaque to every reader. The choice has two purposes. A book whose
author only does flat things stays flat (`check_legacy` wants exactly `chapter:{id}` and
`note:{id}`), so its rollback stays open. And two devices can never give one node two
different body documents (2.3).

**Projections.** The binder renders from a new `store.binder: Signal<Vec<BinderRow>>`
(flattened rows: id, depth, kind, role label, numeral, title, included, excluded, recovered
reason, words, body). It is built from `project.tree()` and the manuscript meta after every
local op and every merged sync round. The surfaces that still read the legacy signals keep
them, now derived from the tree:

- `store.chapters` = the manuscript's **included sections** in reading order (`Tree::sections`),
  each carrying its body name. Find, Preview, the sidebar total and the beta pane read
  this. Audit every consumer, because a surface that reads the top-level list instead hides
  nested text.
- `store.notes` = the notes root tree, which the timeline, calendar and link index read.

**Word counts.** Today the client only knows chapter counts from REST `/chapters` plus the
live count of the open chapter. P7a adds `GET /api/books/{id}/word-counts` → `{doc_id: words}`
(the server's cached `canonical_word_count`, owner-checked). The client overlays the live
count of the open body, as `record_chapter_word_count` does now.

**Editors open by body name.** `local_store` opens `format!("chapter:{chapter_id}")`
(`local_store.rs:541`), `format!("note:{note_id}")` (`:1438`), and `find.rs:460` checks
the same. All three take the doc id from the node's record instead. A node with no body
(only a manuscript root, under the naming rule) gets `node:{id}` named in the project
**before** the body is first persisted. The project change must reach the server before the
body does, so the server's sync membership (`nodes[].body`) admits the body. P3's new
chapters already depend on this ordering, and P7 needs an e2e test for it.

### 2.2 Server: one native seam, and the REST routes on it

P7a adds `projects::edit_native(state, book_id, |p: &mut Project| …)`. It runs under the
held `Decision` (same lock order: `project:` then `book:`), loads the project, runs the
closure in one change, saves, then calls `claim_book_bodies` and `checkpoints.mark`.
`ProjectError::DidNotLand` and `Move(_)` → 409 `CONFLICT_ERROR`. An unreadable project →
500. For a project-backed book, every server-side structure writer goes through it instead
of `edit_cutover_structure`'s adapter path:

- **Notes REST** (`routes/notes.rs`):
  - create → `create_at` (parent = the given note, or the notes root; body `note:{id}`);
  - update → `set_fields`;
  - move → `move_to`;
  - delete → `delete_subtree`;
  - tree order → one `move_to` per node whose place changed.
- **Chapters REST** (`routes/chapters.rs`): kept with its legacy meaning, defined over the
  primary manuscript's **top level**:
  - create → `create_at(root, end)` with the default role and body `chapter:{id}`;
  - rename → `set_fields`;
  - reorder → `move_to` for each node that moved, and **409 if the given ids are not exactly
    the top-level children**;
  - delete → `delete_subtree`.

  No P3+ client calls these for a project book. They remain for scripts, tests and anything
  older.
- **Import** (`routes/import.rs`): new chapters are `create_at` at the end of the primary
  manuscript. Its "a refused import removes the bodies it wrote" rule stays.
- **Book metadata** (`routes/books.rs:282`: title, description, cover) → `set_meta`.
- **MCP `create_note` / `update_note`**: the same native ops. `agent_may` is checked **on the
  tree the write is about to change, inside the same lock**. That closes the P5
  check-then-write window as well as the "every note write is refused on a non-flat
  project" gap. No new tools in P7. Moving notes already exists (`update_note`'s parent).
  P9 renames the tools. `tests/mcp.rs` keeps its exact tool list and gains non-flat cases:
  - a note filed in the notes tree of a nested book can be created, renamed and moved;
  - a move into a chapter is refused;
  - a move under an excluded chapter-local note is allowed, and the node stays excluded.

For a book that is not project-backed, `edit_cutover_structure` is unchanged (none exist in
production, but the suite runs both modes).

**Reads by body name.** The server still builds body ids from node ids in places:
`routes/notes.rs:47,242,421,496` and MCP `read_note`. A chapter cut to the notes has body
`chapter:X`, which `note:X` does not find, so it reads blank. Those reads take the body
name from the tree, the way `manuscript.rs` already does.

**Remaining `legacy_view` users.** `cutover_structure` keeps serving it, as a best effort,
to:
- REST `GET /chapters` and `GET /notes`, now documented as "the primary manuscript's top
  level" and "the notes tree", nothing deeper;
- the book metadata reads (beta description and cover, export title, MCP `list_books`);
- P4's fold-back and catch-up.

`apply_legacy_edit` survives for three callers only: the client's legacy replay, P4's
catch-up, and a `book:`-served book's own path. A later cleanup slice deletes them with
`book:` (§3.4).

### 2.3 `check_push` follow-ups

Two items were left out of P3's optional list. Each is decided here.

- **Lost body conflict values.** These matter once any node can gain a body. A push after
  which a node holds **two different `body` values** (`get_all` on `body`) is refused with a
  new `PushRefusal::BodyConflict`. So is a push that **renames** an existing body or names one
  that is not `{chapter,note,node}:{that node's id}`. Server-side writers (restore's
  `kept_bodies`, migrations) do not go through `check_push` and are unaffected. With 2.1's
  naming rule, correct clients never trip it. The check is cheap: per node, only when
  `body` changed.
- **Moves under a trashed non-root node.** **Not added.** A device that moved a node into
  a subtree that was deleted elsewhere while it was offline is legitimate, and P1's
  `took` rescue already shows such a node at the notes root, recovered. Refusing it would
  need the device's causal view of the delete, which `check_push` does not have. Since
  the outcome is already safe and visible (the "recovered" badge), the cost is not worth
  it. The reasoning goes into `push.rs`'s module docs so nobody re-adds it as an obvious
  gap.

### 2.4 The client gate

`CLIENT_SCHEMA` becomes **3** in P7b. A book whose binder is switched on (§3.3) requires
schema 3, using the P0/P2 machinery (`client_gate::required_schema`). A P3–P6 build (a
stale web tab, or the desktop app) would show a non-flat book as its legacy view, with nested
scenes simply missing, and would have every structure edit refused. Holding it behind the
426 banner ("needs a newer PlotWeb", work kept locally) is clearer and loses nothing. Books
without the binder keep requiring 2.

*P7c raises it again:* `CLIENT_SCHEMA` is **4** (`client::BINDER_SCHEMA`) and a switched
book requires 4 (`binder::REQUIRED_SCHEMA`). A P7b build (schema 3) writes natively but has
no binder: it would show a binder book as its top-level chapter list, nested scenes out of
reach. It now gets the 426 hold on binder books only; project-backed books without the
binder still require 2. Settings → Devices shows every schema-2 and schema-3 device as
"needs update" (the summary counts them), though only binder books hold a schema-3 one.

---

## 3. Closing the rollback window

### 3.1 Where the point of no return is

A project folds back into `book:` exactly while `check_legacy` passes. These are the
conditions:
- every node in the primary manuscript is a direct child, not excluded, with body
  `chapter:{id}`;
- every notes-tree node has body `note:{id}`;
- no `loc` is unreadable.

A rollback (`PLOTWEB_PROJECTS_BOOKS` emptied; since P7d, set to `off`) of a flat book is
lossless today. Once a book
is not flat, the same rollback is a **partial fold-back**: `FOLDED BACK ONLY PARTLY` names
each node `book:` cannot show. Nothing is deleted, but those nodes are invisible to the
P6-era client served from `book:`. If `book:` is then edited, the re-flag catch-up may be
refused ("needs a decision").

So the window does not close at a deploy. **It closes per book, at the first non-flat
write**, and only a binder action can make that write. 2.2's native REST and MCP ops
preserve flatness: they create `chapter:`/`note:` bodies at the top level and in the notes
tree, and `agent_may` forbids the agent every shape-changing move.

### 3.2 What stops working, per book, after that point

- **Rollback by emptying the projects flag**: partial, as above. It stays available as an
  emergency switch but is no longer a recovery plan. *Since P7d* an empty flag means every
  book, the rollback is spelled `off`, and a book with a `_binder/{id}` record that is not
  flat is left out of it (it stays a project, with its binder).
- **Turning the binder off for that book**: ignored, with a loud log line
  (`[binder] book X stays on: not flat (…)`) at boot and again whenever a re-read of the
  `@file` list drops it. The old panes would hide text. The same holds when the book's
  pre-binder backup is lost (an unreadable marker) or a later backup fails. *As built in
  P7c, review round 2* (`AppState::is_binder_book`, `binder::Binder`):
  - The first time a book is on by name (named, covered by a pre-binder backup,
    project-backed) the server writes a **record** in the canonical store,
    `_binder/{id}` = `{"since", "how"}`. The record is never removed by the switch.
  - A book is a binder book **iff** it is named and covered, **or** it has that record
    and its project is not flat (`check_legacy` refuses it).
  - A book that was **never** switched on (no record) is never held, however it came to
    be not flat: an unreadable loc, a recovered chapter, MCP or adapter edits. The boot
    lines name each such book (`[binder] book X is not flat (…) but its binder was never
    switched on …: left off`), and it stays off.
  - Cost: the record is read once per book per process. Flatness is checked once per
    write of the project (the server counts every manifest write of a `project:`
    document on its own write and sync paths, `sync::project_writes`): for every
    project-backed book at boot, off the async threads, and afterwards only for a book
    that has the record and is not on by name, on the first ask after a write.
  - A project that cannot be read keeps the last decision. With no decision yet, the
    record alone decides (on that path it is present: on), logged. A record that cannot
    be read counts as absent (off), logged. A read error never switches on a book that
    has no record.
  - A book made flat again (a flat checkpoint restored, the nesting undone) follows the
    switch again. Emptying the projects flag still turns it off (the book is no longer
    project-backed): that is the partial rollback above, not a binder switch.
- **Clients below schema 4**: held on that book (§2.4).
- **The legacy replay** of pre-P3 `book:` work held on a schema-1 device: `apply_legacy_edit`
  refuses on a non-flat project. Today a refusal says the changes "will be tried again"
  (`replay.rs:338`), which would repeat forever. P7b changes this: once the project is not
  flat, the device's `book:` copy is set aside and shown in the rescue viewer (P3 built it),
  with one notice. The work is kept and visible, but not merged.

### 3.3 The switch, and the rollout

P7 ships **behind a per-book server switch**: `PLOTWEB_BINDER_BOOKS=<ids>|*|@file`, parsed
like `PLOTWEB_PROJECTS_BOOKS`. REST `Book` gains `binder: Option<bool>`. A client shows the
binder only when it is set, and otherwise the old panes, which run on native ops after
P7b. A switched-on book requires schema 3 (4 since P7c, §2.4). *Since P7d* there are no old
panes and a list of ids is no longer a limit: §9, "P7d".

**A pre-binder backup goes first.** The boot that finds a binder-switched book not covered
by any backup takes a full backup: `{backups}/pre-binder-<UTC>/`, marker `pre-binder.json`,
reusing `src/backup.rs` and P4's coverage logic as is. The newest recovery point is then
taken right before the window can close, not on 2026-12-11.

Recommended rollout:

1. **P7a** deploys dark. Watch the boot and the MCP reads in production.
2. **P7b** deploys. Every book still uses the old UI, now writing natively, and is still
   flat. The full rollback is still open. Let it run for a few days of real writing.
3. **Check the Devices list.** No device below schema 2 should hold unsent `book:` work.
   The author's desktop is the known one: rebuild it, or confirm it has nothing unsent. Its
   replay then lands while the book is still flat.
4. **P7c**: switch on one throwaway book (`PLOTWEB_BINDER_BOOKS=<scratch id>` + restart; the
   pre-binder backup is taken). Nest, exclude, cut, restore a checkpoint, and use two
   devices. Then switch on one real book.
5. **P7d**: `*` + restart. The old panes and the client's shadow write path are deleted.
   (Steps: "P7d release steps" in §9.)

**What is irreversible, and when:**

| Moment | Reversible? | Recovery if something is wrong |
|---|---|---|
| P7a, P7b deploys | Yes: redeploy the previous build | — |
| A book's binder switched on, still flat | Yes: switch it off | — |
| A book never switched on (no record) that is not flat anyway | Not affected: it stays off whatever its shape, named at boot | Name it to give it the binder |
| That book's first non-flat write | **No** for rollback; the binder stays on while the book is not flat, whatever the list or the backups say, because it has its `_binder/{id}` record (§3.2's guard) | Restore a checkpoint from before (P5's `restore_manuscript` takes a flat version onto a nested book, keeping text from outside the version aside); the trash; the pre-binder backup |
| That book made flat again (a flat checkpoint restored, the nesting undone) | Yes: switch it off | — |
| P7d (`*`) | Per book, as above | As above |

### 3.4 Recovery after the window

The recovery story becomes:

- **checkpoints v2**: they record the whole manuscript tree, and restore works on any
  shape, so restoring a pre-binder checkpoint is the per-book undo of a restructure;
- **the trash**: nothing is hard-deleted;
- **the pre-binder and pre-projects backups**, restored by hand.

`book:` documents, fold-back, catch-up and the replay stay **in the code** through P7. That
code is harmless and can only help. A later cleanup slice removes them once every device
is on schema 3. P7d updates the P4 runbook: the projects flag is no longer to be emptied.

---

## 4. Gaps carried from P5 and P6

| Gap | In P7? |
|---|---|
| History modal shows nothing when a restore fails (`modals.rs:221` only handles `Ok`) | **Yes, P7c.** Show the server's message in the dialog: a 409 `Unexpressible`/`CONFLICT_ERROR` text, or "could not be restored" for a 500. Non-flat restores become ordinary once nesting exists. |
| Aside text not shown (`GET …/history/{cp}/aside`) | **Yes, P7c.** A BeforeRestore checkpoint in History shows "*N passages kept aside*", expandable and read-only, each with **Copy text**. A "make it a note" action is deferred: a read-only view loses nothing. |
| Card "edited …" ignores note edits | **The author decides: Q5.** It is a one-line change in `canonical_book`'s loop either way. |
| MCP native tree ops | **Yes, P7a** (2.2): the tree path for the existing note tools; the rule checked under the write's lock; no new tools until P9. |
| Note writes refused on a non-flat project (REST and MCP) | **Yes, P7a** (2.2). |
| Undone-move notice (decision 1) never shown to the author | **Yes, P7c** (1.2). |

---

## 5. Slicing

Each slice is one PR and can be deployed on its own. Tests run as usual:
- `cargo test` in both suite modes (default and `PLOTWEB_TEST_PROJECTS=1`), `nice`/`ionice`;
- e2e in the default and the cut-over/projects modes;
- a native desktop smoke through rinch MCP.

**P7a: server native seam (dark).** `projects::edit_native`; notes, chapters, import,
book-meta and MCP writes on it for project books; body reads by tree name; `GET …/word-counts`;
`check_push` body-conflict rule; `PLOTWEB_BINDER_BOOKS`, `Book.binder`, required schema 3
for switched books, the pre-binder backup and its boot lines; `Project::change` made public.
*The author sees:* nothing (MCP note writes would now work on a non-flat book, but none
exists). *Tests:*
- every notes, chapters and MCP route on a hand-built non-flat project: nested scenes, a cut
  chapter in the notes, an excluded chapter-local note;
- flat parity: REST answers identical before and after, both suite modes;
- the `agent_may` cases under the lock;
- `check_push` refusing a body conflict and a rename;
- the backup taken once, covering the switched books.

**P7b: client writes natively (old UI).** `local_project::edit`; every `with_book` and
`edit_structure` caller ported (chapters, notes, facets, links, titles, typography,
calendar, span rule); editors open by body name; `CLIENT_SCHEMA` 3; the replay's set-aside
fallback when not flat. The shadow stays only as a **read** projection for the old panes.
*The author sees:* nothing. *Tests:*
- the existing e2e suite unchanged in projects mode, which is the main proof;
- a two-device e2e of concurrent offline reorders (the later move undone, the notice
  deferred to P7c);
- body-before-project ordering for a new chapter made offline;
- property tests extended with field writes (role, excluded, body) concurrent with moves,
  and with the compound "move in + take a role" op (`project_props.rs`);
- desktop: add, rename and reorder a chapter; edit a note's facets; change typography.

**P7c: the binder, behind the switch.** The binder (desktop sidebar, phone sheet), rows,
roles and level-stack settings, numbering, excluded toggle, containers, the drag rules and
**Move to…**, the trash, the recovered badge, the undone notice, the manuscript view, the
editor choice (Q2); History's restore errors and aside view. The old panes stay for books
without the switch. *The author sees:* the binder on the switched books. *Tests:*
- e2e `binder.spec.ts` for every row of the 1.6 table, cut and restore of a scene, excluding
  a chapter (counts and export), the role on entry, numbering after a cut, the trash and
  restore, and a recovered orphan from two devices;
- a hidden-text audit spec: a nested scene is found by Find, shown in Preview and counted on
  the dashboard;
- phone widths 390/360 (sheet, long-press, Move to…);
- desktop: open, nest, cut and restore through rinch MCP (drag *and* Move to…).

**P7d: on for every book; old panes removed.** `*` in production (go-ahead), the chapters
pane list, notes Tree view, sidebar chapter list and shadow write path deleted, the runbook
updated, Q5's choice applied. *The author sees:* the binder everywhere. *Tests:* the full
suites with the old panes gone (specs that drove them are ported or retired, each named in
the PR).

---

## 6. Risks and how each is tested

- **Replicas computing different trees.** The binder adds no tree logic of its own: every
  op is a `Project` method, and `tree.rs` stays the only materializer. P1's property tests
  (`tree_props.rs`, `project_props.rs`) gain concurrent field writes and the compound
  role-on-entry op. A two-device e2e checks agreement after crossing offline moves.
- **Hidden text.** Any surface still reading a top-level list misses nested scenes.
  Mitigation: `store.chapters` *is* the included sections (2.1), and the P7c audit spec
  covers Find, Preview, dashboard and beta. Grep every `store.chapters` reader in review.
- **Flush when the open node changes under the editor.** The editor is chosen at open time,
  and by role (Q2), so a move never switches editors; only an explicit role change does,
  and that path runs `flush_pending_edits` first. Deleting the open node flushes, then shows
  its parent. When another device trashes or moves the open node, the editor stays open
  with a banner ("deleted on another device: **Restore**"), the same way a moved chapter
  keeps its editor today. Tests: e2e for each exit inside the debounce window, matching the
  existing flush specs.
- **A body pushed before the project names it** (404, then the client unregisters it).
  Mitigation: names are written at create (2.1). Test: offline create, then reconnect, in
  P7b.
- **Desktop parity.** rinch's native drag-and-drop is not proven for a long tree. **Move
  to…** in every row menu is the guaranteed path, and it is tested on desktop through rinch
  MCP. Drag is checked early in P7c; if it falls short, desktop ships menu-only and gets a
  card. Clicks inside draggable rows are dropped (the design-revamp trap), so row actions
  stay siblings of the drag source, as in `panes/notes.rs`.
- **Old clients.** Schema 3 holds them on switched books (2.4). A stale web tab reloads into
  the new build.
- **Closing the window by accident.** It closes only by a binder action on a switched book
  (3.1), after a fresh backup. The boot lists non-flat books: `[projects] N book(s) no longer
  flat (rollback would be partial): …`.

---

## 7. Open questions for the author

**Q1. Level stack for the migrated books.** Every book today has `["Chapter"]`, so a scene
nested under a chapter would default to the role *Chapter*.
- (a) Leave it. The author sets each manuscript's stack in the manuscript view before
  nesting.
- (b) Treat an untouched `["Chapter"]` as `["Chapter", "Scene"]`. The binder writes it, in
  the same change, the first time anything is nested under a chapter, and says so in the
  toast.
- (c) Ask in a one-time dialog on the first nest.

*Recommendation: (b).* It is the common case, it is written only when it is first needed,
it is changeable afterwards (adding *Part* above it later re-roles nothing), and it adds no
dialog.

**Q2. Which editor opens a node.**
- (a) **By role**: a node with a role (chapter, scene, part…) opens in the manuscript
  editor wherever it is, and a node without one in the note editor.
- (b) **By location**: inside a manuscript opens the manuscript editor and outside opens the
  note editor (the mockup's `body()`).

*Recommendation: (a).* Under (b), a cut scene would open with the sigil menu on. `$` refs
typed into it would ride back into the prose when it returns, against decision 5, and its
feedback rail would vanish while it is out. Under (a), a move never switches editors
mid-session, which removes a whole class of flush hazards (§6). Chapter-local notes are
role-less, so they still open as notes.

**Q3. Delete and the trash.** Deleting is a move to the trash and nothing is lost, but
today a chapter delete asks first in a dialog, and restoring a chapter has no UI.
- (a) A collapsed **Trash** section at the bottom of the binder, with **Restore** and
  drag-out. Delete becomes immediate, with an **Undo** toast and no dialog.
- (b) The same Trash section, keeping the confirm dialog.
- (c) Trash in the History tool instead of the binder.

*Recommendation: (a).* The delete really is reversible now, and a dialog for something
undoable trains people to click through dialogs. The trash is where the author looks for
what they deleted.

**Q4. Keep the old panes as a fallback?**
- (a) Remove them in P7d.
- (b) Keep a "classic view" toggle for a few weeks.
- (c) Keep them only for books that are still flat.

*Recommendation: (a)*, with the switch (§3.3) serving as the trial period. The old panes
cannot show a nested book (they would hide text), so they cannot be a fallback for the
books where one would matter. Before P7d they remain on every book not yet switched.

**Q5. Should the dashboard card's "edited …" move when a note is edited?** (Asked after P6,
not yet answered.)
- (a) Yes: any body the project names, notes included (not the trash).
- (b) No: the structure and the manuscript's included bodies only, as now.

*Recommendation: (a).* With one tree, "the project" is everything in it, and a planning
session that only touches notes is still work on the project. The cost is one cached
timestamp read per note body per card, which is cheap at nine books. The card's word
count stays the manuscript's.

**Q6. Where the notes filter goes.** The notes pane's filter bar (tags, facets, time terms)
goes away with the notes Tree view.
- (a) A filter field at the top of the binder's Notes section, narrowing only the notes
  (never the manuscript) and keeping matching rows' ancestors visible, the way the Tree
  filter works now. The Timeline keeps sharing the same filter state (`BookState`), as it
  does with the Tree today.
- (b) The filter lives only on the Timeline, and the binder has plain text search.

*Recommendation: (a)* in P7c, reusing `notes_filter.rs` as is. The filter is how a large
notes tree stays usable, and (b) would take that away from the place notes are opened.
Filtering the manuscript is a different feature (scene card status and POV, P8).

## 8. Decisions (the author, 2026-12-11)

1. **Level stack (Q1): leave it.** Migrated books keep `["Chapter"]`; nothing is rewritten on the
   first nest. The author sets each manuscript's level stack themselves, so P7 must make the
   stack editable (manuscript view) and reachable from the binder; a nest beyond the stack gets
   `default_role` as the tree defines it, and the binder should make that visible rather than
   silently surprising (e.g. a hint pointing at the level stack).
2. **Editor (Q2): by role, and plan to merge the editors.** A node with a role (chapter, scene,
   part, a cut scene) opens in the manuscript editor wherever it sits; a role-less note keeps the
   note editor (sigils, facets). A **merged editor** is planned as its own slice after P7 (not in
   P7); P7 must not entrench the split further than it is today.
3. **Delete (Q3): trash + Undo toast.** Collapsed Trash section at the bottom of the binder with
   Restore and drag-out; delete is immediate with an Undo toast, no confirm dialog.
4. **Old panes (Q4): removed in P7d.** The per-book switch is the trial period.
5. **Card "edited …" (Q5): notes count.** Any body the project names (not the trash) moves it;
   the card's word count stays the manuscript's.
6. **Notes filter (Q6): top of the binder's Notes section**, notes only, ancestors kept visible,
   Timeline shares the filter state; reuse `notes_filter.rs`.

---

## 9. As built

### P7a: server native seam (dark)

**The seam.** `projects::edit_native(state, book_id, edit)` (blocking core
`edit_native_blocking`) loads the project, runs the edit and a link relink in one
`Project::change` (now public: all or nothing, nests; a failure inside a nested
`atomically` fails the whole change), saves only if the heads moved, and maps
`NativeError::Refused` → `CanonicalWrite::Refused`, `NativeError::Conflict` and every
`ProjectError` but `Automerge`/`Load` → 409 `CONFLICT_ERROR`, `Automerge`/`Load` → 500. It is
reached through `routes::edit_cutover_structure`, which gained a fourth argument (the native
closure) and runs it in place of the adapter on the `Mode::Project` branch, under the held
decision (same locks, same `claim_book_bodies` afterwards). The F5 git-first path and a
`book:`-served book keep the legacy closure. The ops live in `src/native.rs`:
`create_note`/`update_note`/`delete_note`/`move_note`/`replace_note_tree`,
`add_chapter`/`rename_chapter`/`delete_chapter`/`reorder_chapters`, `set_book_meta`.

**Decisions made while building (none contradict §8):**

- **Every project-backed book takes the native path**, flat or not (all production books
  since the P4 flip). The parity below is what makes that safe.
- **What a "note" is, server side**: a live node that is not reserved, has kind `Node`, and
  is not included, i.e. anything in the notes tree, a recovered node, and an excluded node
  (and its subtree) inside a manuscript: the same line `agent_may` draws. `GET /notes` still
  lists the notes tree only (its legacy meaning); `GET /notes/{id}`, the note writes and
  MCP `read_note`/`update_note` reach any note, chapter-local ones included.
- **A note the server creates is always named `note:{id}`** (§2.2), wherever it is filed.
- **Bodies by the name the node gives, read and write** (review round 1 widened this from
  reads): on a project-backed book `routes::body_names` / `routes::body_target` resolve a
  node's body from the tree, never from its id. A note's body is read (`project_note`) and
  written (`PUT /notes/{id}` content, its authority check, the stale-claim clear) there, so
  a cut chapter's `chapter:X` or a chapter-local `node:x1` is the document touched; the
  same for `GET /chapters`, `GET /chapters/{id}` (`canonical_chapter_from`) and
  `PUT /chapters/{id}` content on a top-level node whose body is not `chapter:{id}`. A body
  another book owns (or whose owner is unreadable) is never written (500, nothing stored).
  **A node with no body**: a note gets `note:{id}`, named on the node in the same native
  change that takes the request (`native::update_note`), then the text is written there; a
  top-level node of the chapter list (a part) refuses text with 409
  (`chapters::NO_TEXT_OF_ITS_OWN`), since the chapter content path writes no structure; the
  binder gives such a node a body (P7c). Body names never change (`check_push`), so a name
  read before the write's lock still names that body. Sweep of the other sites that build
  `chapter:{id}` / `note:{id}`: the git-era tools (F6 catch-up, backfill, shadow, audit,
  `doc_times`) and `book:` membership read git or `book:` structures, where those names
  are the definition; import, `native::create_note` and `add_chapter` *create* nodes with
  exactly those names; checkpoint/aside, export, beta and the MCP read tools already read
  by body (`manuscript.rs`, P5).
- **Chapter reorder keeps the legacy leniency** (unknown ids dropped, duplicates collapsed,
  an omitted chapter kept at its old place) instead of §2.2's "409 unless exactly the
  top-level children": flat parity, and no P3+ client calls it for a project book.
  `native::reorder_target` is the rule.
- **One deliberate difference from the adapter**: a *partial* reorder no longer leaves links
  to the omitted chapter unresolved. The adapter relinked before re-adding the chapters an
  order left out; the native path relinks after. Only a stale client sends a partial order.
  (`native::tests::a_partial_reorder_no_longer_unresolves_links`.)
- **A move to a parent that is not a note** answers as the legacy route always has (500
  "failed to move note"), kept for parity, **except** the note's current parent: a
  chapter-local note is reordered among its siblings under its included chapter
  (`native::move_note`, MCP `update_note` with `position` and/or that `parent_id`); what is
  included does not change, and `agent_may` allows it.
- **A refused note create leaves no body**: MCP `create_note` with a body stores and claims
  `note:{id}` before the structure write; if that write is refused (the agent rule under
  the lock, a parent that is not a note), fails or conflicts, the body and its owner record
  are removed (`routes::discard_body`, shared with the refused import).
- **`Project::change` nests truly**: `apply_legacy_edit` and `restore_manuscript` asked
  `get_heads()` to say whether they changed anything, which closes Automerge's open
  transaction (0.5.12) and broke all-or-nothing inside a change. They now use
  `Project::mark` / `changed_since` (heads outside a change, the pending-op count inside
  one). `save`/`merge`/`doc_mut().get_heads()` inside a change are documented as closing
  it. Test: `a_legacy_edit_nests_in_a_change`.
- **MCP**: the pre-check on a read of the tree stays (an early, specific answer), and the
  same `agent_may` rule is checked again on the tree the write changes, inside the lock
  (`routes::notes::TreeRule`, refusals prefixed `RULE_REFUSED`). A tool that makes two writes
  (create then facets; move then rename) checks each under its own lock. The tool list is
  unchanged. The MCP note index (`notes::note_index`) is the tree's for a project book.
- **`check_push`**: `PushRefusal::BodyConflict` (a node left with two `body` values),
  `BodyRenamed` (an existing body renamed or removed) and `NotOwnBody` (a new body not named
  `{chapter,note,node}:{node id}`), checked only when a node's body values changed. Module
  docs record why moves under a trashed non-root node are not refused (§2.3).
- **`GET /api/books/{id}/word-counts`** → `{doc_id: words}`: every body the project names
  (trashed included) or, for a `book:`-served book, its chapters' and notes'; the cached
  `canonical_word_count`, owner-checked (another book's body, or one with no count, is left
  out). Session auth, 404 for a book the caller does not own.
- **The binder switch** (`src/binder.rs`): `PLOTWEB_BINDER_BOOKS` (ids / `*` / `@file`,
  re-read on change). `AppState::is_binder_book` = named **and** project-backed **and**
  covered by a pre-binder backup; a named book that is not is logged once (`[binder] book X:
  named for the binder, but it stays off: …`). A switched book requires schema 3 for sync
  and REST writes (`client_gate::required_schema`; `rest_gate` already gated project books),
  and reads `Book.binder: true` (absent for every other book).
- **The pre-binder backup** is P4's mechanism with its own names: `projects::backup::Kind`
  (marker, prefix, log tag and lines, which books need one), `PROJECTS` (byte-identical P4
  lines) and `binder::backup::BINDER` (`pre-binder.json`, `{backups}/pre-binder-<UTC>/`,
  `[binder]`). Boot: `boot_state` takes a **full** backup only when a named book (one with a
  `book:` or project document) is covered by none; nothing named takes nothing. Runtime (a
  book named later through the `@file`; testing only, as P4's): a canonical-store backup is
  taken before the book's project lock in `decide`/`mode`. A failure keeps every uncovered
  book switched off (schema 2) until the next boot. Boot lines (after `projects::boot`):
  `[binder] no books have the binder switched on (PLOTWEB_BINDER_BOOKS unset)` or
  `[binder] binder books: …` plus `[binder] book X: binder on (requires client schema 3)`.
  **A `*` pre-binder backup covers only the books it holds** (`Kind::bound_all`;
  `Marker::books`, the book/project documents in the copy): a book created after it is not
  covered, so with `*` it gets its own canonical-store backup before its project lock on
  first touch (its creation, in practice) and only then is switched; a boot that finds such
  a book uncovered takes a full one. P4's pre-projects marker keeps `*` = every book (no
  `books` list), so production's book creation is unchanged until the binder is named.
- **Q5 server side**: done, and only for switched books, so every other card reads exactly
  as before: `canonical_book`'s `updated_at` also takes the latest change of every live body
  the project names outside the included sections (notes, chapter-local notes; never the
  trash). The word count stays the manuscript's.

**Parity evidence.**
- `tests/native.rs::a_flat_book_answers_the_same_through_the_native_ops`: 21 REST writes
  (chapters create/rename/reorder/content/delete, notes create/update with facets/move/
  refused moves/tree PUT/delete, book metadata) and an import, each run on a book served
  from `book:` and on a project-backed one; after every step the write's answer and every
  read (`GET /books/{id}`, `/chapters`, `/notes`, each chapter and note) are equal up to ids
  and clocks. Runs in both suite modes.
- `native::tests` (unit): adapter vs native `legacy_view` after every op on a flat project,
  and `native_ops_keep_the_trees_hidden_invariants`: after every native op on a flat
  project (loaded as a device would), each node placed exactly once and every stored node
  placed, nothing recovered, no move undone, no unreadable loc, `took` changed only on a
  deleted node, no untouched node re-keyed, and every key the op wrote ends in the
  writer's salt and is unique among its siblings (trash locs aside: P1's `delete_subtree`
  files them all at `PosKey::first()`). Deeper checks for P7c, when non-flat writes come
  from the binder: the `tree_props`/`project_props` property suites driven through the
  native ops with concurrent replicas (settle stamps reused, `took` union on concurrent
  deletes, recovered-node restore), and `check_push` run over every native write's result.
- The whole existing suite passes in both modes; the only tests changed are the two in
  `tests/projects.rs` that asserted the adapter's refusal of a non-flat book (now: the
  writes land and the scene stays nested; the 409 and the refused-import cleanup are
  exercised on a project with no manuscript).

**Review round 2:** only a request carrying text resolves and owner-checks a body
(`body_target`); a title, colour or facets edit answers exactly as before, even with the
body's owner record unreadable (`tests/native.rs::a_title_edit_never_reads_the_body_owner`).
Reusing the project `cutover_structure` already loaded, instead of the second
`projects::current` read per chapter/note request, was left out: `cutover_structure` hands
back the legacy view, not the project, so it would widen the seam; a candidate for P7b's
read path.

**For P7b (from review round 2):** a REST text write to a note node with no body names
`note:{id}` on it (above). A P7b+ device may meanwhile give the same node a body of its own
(`node:N`); after the merge the node holds two body values, and that device's next push is
refused with `BodyConflict` and goes through the rescue. P7b must rule this out: e.g. the
server never names a body on a node a client may also name (refuse text to a bodiless node,
as the chapter route does), or the client always defers to a body name the server gave.

**Deferred:** nothing from P7a's list. Not done here (later slices, as planned): client
native writes and `CLIENT_SCHEMA` 3 (P7b); the binder UI (P7c). (`checkpoints.mark` and the
F5 mirror mark run in `routes::project_write` after a changed native write, as they did after
the adapter's.)

### P7b: client writes natively (old UI)

**What changed.** Every structure and metadata write the web/desktop client makes to a
project-backed book is a native tree operation on the device's copy of `project:{id}`,
never a legacy edit:

- **One set of ops for client and server.** P7a's `crates/plotweb-server/src/native.rs`
  moved, with its tests, to `plotweb_crdt::project::native` (`crates/plotweb-crdt/src/project/native.rs`);
  the server's `native` module re-exports it (plus `facet_patch`, the git-crate facet
  type's conversion) and `projects::NativeError` is the shared type. `native::apply(p, op)`
  runs an op and the relink in one `Project::change`; the server's `edit_native_blocking`
  calls it too. So whatever the server's REST writes were proven to produce (P7a's parity
  tests), the client's writes produce.
- **Client entry point:** `plotweb-web/src/local_project.rs` (`edit` and one function per
  write: add/rename/move/delete chapter, create/move/delete note, collapse, note title and
  colour, facets, link index, typography, calendar, span rule) over
  `local_book::edit_native`, which applies the op to `Mode::Project`, persists, rebuilds
  the shadow, nudges sync and re-projects once the write is durable. Callers ported:
  `pages/book/mod.rs` (add, rename ×2, drag reorder, delete chapter; add note),
  `panes/chapters.rs` (the leaving chapter's title), `panes/notes.rs` (drag move, delete,
  collapse), `panes/note_editor.rs` (the sigil menu's create, with its entity mark in the
  same change), and through `local_book`'s `note_meta`/`note_links`/`note_facets`/
  `set_font_settings`/`set_calendar`/`set_span_rule` (which dispatch by mode: `flush.rs`,
  the facet toggles, typography and calendar panes are unchanged). `edit_structure`,
  `edit_project`, `new_local_chapter` and `new_local_note_id` are gone; `with_book` is a
  logged no-op on an open project (only a REST answer racing a mid-session switch reaches
  it; the server wrote that change natively already). The shadow `book:` view is read
  only. `apply_legacy_edit` stays on the client for exactly two inputs that are legacy
  diffs: the replay and the 409 rescue (`rescue_onto`, which already sets a non-flat copy
  aside whole).
- **The drag is one move** (`native::move_chapter`, new: the dragged chapter to an index
  counted without it). The adapter planned the whole list and wrote the same single move
  on a flat book; the native op writes only that chapter's place, so two devices dragging
  different chapters offline both land (e2e below).
- **Body names.** An editor opens the body the node's record names
  (`local_project::body_to_open`, used by `local_store::attach_chapter`/`attach_note`;
  `body_name` by the chapters pane's `open_body` and `find.rs`), and **opening never
  writes** (review round 1). A node with no body is treated as the server treats it: a
  bodiless note edits `note:{id}` locally and is not offered to sync (the server would
  not know it). Review round 2: its name is written **at the first local edit**
  (`OutboundSink::record` notes it; the naming runs on the next tick, outside the
  editor's callback and any borrow of the open book; `local_store::name_pending`), or at
  the save if that has not happened (`local_project::note_links` asks first), as one
  native change (`local_project::name_note_body`). Text typed before the name was counted
  nowhere, so naming it also marks the body **unsent** (`sync::mark_unsent`: the PENDING
  set and the durable `_unsent/…` marker, as a sweep that finds local work does), whether
  or not the editor is still open: an open session is registered, one still attaching
  registers when it lands, and a closed one is delivered headless (`sync::deliver_closed`),
  so switching notes inside the debounce or going offline loses nothing. When this
  device's change named it, it is also **born here**: no other copy can exist yet, so the
  server's copy is built from this one. When another writer named it first (found as
  already named, or after a project merge by `local_store::recheck_pending_names`, which
  registers the open session) it is marked unsent but **not** born here: this device
  seeded its copy on its own (`<p></p>` under its own client id), so it shares no history
  with the other writer's; the server refuses it (409) and the usual provenance path keeps
  this device's text as a rescued copy when the note is next opened. Nothing is merged
  into the other copy and nothing is lost. If it can no longer be named (deleted, moved
  into a manuscript, or given another body by then), the text is kept as a **rescued
  copy** (the live editor's state, else the stored one; the rescue banner lists it), the
  editor is held read-only, the note's indicator reads "Not saved here — kept as a
  rescued copy" and a notice says so (`local_project::STRANDED_NOTICE`): never left
  unmarked. A note save says what its native writes came to (`local_project::NoteSave`):
  refused keeps the note dirty and shows "Save failed — retry"; a project still loading
  on this device (`Structure::Waiting`, which lasts the session: a waiting book never
  switches to its project mid-session) is not a failure: the save's title, colour and
  link-index text are kept under `_note_saves/{book}/{note}` (the latest per note,
  `local_project::queue_note_save`), the note reads "Saved on this device", and they
  are made when the book is next opened with its project
  (`local_project::apply_queued_note_saves`, from `local_book::open_project`; kept
  while still waiting, forgotten once made or refused). The body is in its own document
  either way. No retry timer: a note save runs on every exit, leaving the book included,
  and a timer armed there would outlive the page whose signals it reads (the book page
  also cancels the note debounce in its cleanup). A delivery's 404 while the book's live
  structure document is itself unsent (a body named or made here, delivered before the
  project push lands) is expected and is not counted towards `MAX_DELIVERY_STRIKES`; it
  is retried when the structure syncs. Left: a tab killed between the
  first keystroke and the next tick names nothing; the text is in the local store and
  is named and marked the next time text is written into that note. A bodiless top-level
  node opens read-only in the chapter editor with a notice and nothing persisted
  (`local_store::hold_read_only`), as REST refuses its text with 409; the notice clears
  when anything else is opened, and find/replace does not wait for a body it will never
  attach (no matches there).
  `sync`'s
  `project_names_body` and the unsent count's body set read the tree's names
  (`local_book::project_bodies`), and the rescue banner labels a body by the node that
  names it (`node_of_body`). Sync treats a `node:` body as a body everywhere: the sweep,
  the delivery of closed unsent work and the unsent count ask one question
  (`sync::is_body_label`), so a `node:` body reported as kept on this device is also
  delivered. New chapters and notes get `chapter:{id}`/`note:{id}` in the
  op that creates them (`born_here` as before), so a flat book stays flat.
- **`CLIENT_SCHEMA` 3** (`plotweb-common/src/client.rs`, with `NATIVE_SCHEMA` = 3, which
  `binder::REQUIRED_SCHEMA` now names). `projects::REQUIRED_SCHEMA` stays 2: a
  project-backed book without its binder still admits a P3–P6 build (e2e below shows a
  schema-2 device syncing beside a schema-3 one, no 426); such a device shows "needs
  update" in Settings → Devices, which is what that list is for.
- **Replay set-aside** (`replay::set_aside`): when the open project is not flat
  (`local_book::project_is_flat`, i.e. `check_legacy`), when the legacy edit is refused,
  or when the device's work cannot be read against the frozen copy (with unsent work),
  the device's whole `book:` copy is kept as a rescued copy (`preserve_local_bytes`; the
  rescue viewer already shows a `book:` copy as its chapters and notes), one notice says
  so, and the replay is marked done. If the copy cannot be kept nothing is marked and the
  next session tries again. No more "will be tried again" every session.

**Departures from §2.1.**

- *Body naming rule.* §2.1 names a later body `node:{id}` for anything not created
  directly under a manuscript root or in the notes tree. P7b instead gives **any**
  bodiless node `note:{id}` (`native::ensure_body`), the very name P7a's REST text write
  gives such a node. That settles the review-round-2 race: if the server and a device
  both name a body on one bodiless node concurrently they write the same value, and
  `check_push`'s body-conflict check compares distinct values, so nothing is refused
  (`native::tests::a_bodiless_node_is_given_its_note_name` merges exactly that and runs
  `check_push`). That holds for the **structure** only: if both wrote text into
  `note:{id}` before seeing each other's naming, there are two `note:{id}` body documents
  with no shared history; sync does not merge them (that would concatenate), and the
  provenance handshake and the rescue keep both. New nodes made by P7b's ops are flat-shaped anyway (`chapter:`/`note:`);
  the only bodiless nodes are what the binder or a restore makes, which no production
  book has. P7c may still pick `node:{id}` for binder-made nodes **at creation**; what it
  must not do is name one later differently from the server.
- *Errors.* The closure returns `native::NativeError`, not `ProjectError`: an op's own
  refusal (`Refused`: a move into its own subtree, a note that is gone) is logged only, as
  the legacy path did; `Conflict`/`Project` (DidNotLand, a project without a manuscript)
  show `CONFLICT_NOTICE`. A not-yet-loaded project shows `local_project::WAITING_NOTICE`.
  A specific message for `Move(_)` refusals is left to P7c, where a drag can make one.
- *Metadata* goes through `native::set_book_meta` (P7a's op): `set_meta` for the book's
  fields, `set_manuscript_meta` on the primary manuscript for typography, as §2.1 says;
  per-manuscript choice of *which* manuscript is P7c's.
- *Projections* (`store.binder`, word counts from `/word-counts`) are P7c's: the old panes
  still read the shadow, which a native write re-projects once the write is durable
  (`local_book::on_settled`, milliseconds later on the web, at once on the desktop store)
  rather than synchronously as the shadow path did; the pages that add a chapter push it
  themselves and skip an id the projection already listed.
- *No REST beside the metadata writes.* Typography, the calendar and the span rule were
  written to the project **and** sent as `PUT /api/books/{id}`; for a project book the
  server's PUT only writes the same fields into the same project (`set_book_meta`; git is
  frozen, the book list keeps no such field), so in project mode the PUT is no longer sent
  and the pane says "Saved" when the native write landed ("Not saved" if it was refused).
  Review round 2: like every other save, a native settings save says "Saved on this
  device" until the server has it: while sync is off for the book, while it is held for
  an upgrade, or while its project holds edits sync has not confirmed (offline; the new
  `AppStore::structure_unsent`, kept by `sync` beside the unsent set, by label; only the
  document the book is written to counts, so a stale marker on a project book's frozen
  `book:` copy cannot pin it, and forgetting a marker republishes it), then "Saved"
  (`panes::calendar::status_text`). Typography now shows a status too
  (`#typography-status`: the same words, and REST's answer on a `book:`-served book).
  Project settings (title, description, cover) still go through REST: the server also
  writes the title into the account's book list (rhypedb), which no project write does.

**Tests.**

- `plotweb-crdt` unit (`project::native::tests`, 9): P7a's parity and hidden-invariant
  tests, moved, plus the client's ops: a drag reads the same as the adapter's reorder and
  writes only the dragged chapter's loc; collapse and link-index writes read the same; the
  compound create-with-entity is one change and rolls back whole; a bodiless node is
  given `note:{id}` and a concurrent server naming passes `check_push`.
- `project_props.rs`: `replicas_converge_on_one_tree` now also writes roles and bodies,
  makes the compound "move in + take the role of the new depth" op (asserted to land, set
  the role, and be exactly one change), and races a field write (title, role, excluded,
  body) against a move of the same node on two replicas with one view (both stand).
  New: `adapter_and_native_devices_converge_with_no_refusal`, the mixed-version proof: a
  device on the adapter (schema 2) and one on native ops (schema 3) make random edits to
  one flat project offline and push through a server replica; every push passes
  `check_push`, the adapter never refuses, the native ops refuse only on their own terms,
  every copy stays flat (`check_legacy`) and all end on one tree. Ran with
  `PROPTEST_CASES=600` once beside the default counts.
- `plotweb-web` unit: the local_book project tests now drive native ops (and show a
  rename landing on a non-flat project, which the adapter refused); the schema-dependent
  tests read `CLIENT_SCHEMA`; `local_project::opening_a_bodiless_node_writes_nothing`
  (opening a bodiless top-level node or note leaves the project's heads unchanged; the
  first text names `note:{id}`, once; one already named, by this device or another,
  writes nothing; a top-level node, a note naming another body, a gone note and a
  deleted one strand the text and write nothing); sync's sweep and closed-unsent delivery
  tests include a `node:` body. Review round 2: `sync`'s
  `a_body_named_after_its_text_is_marked_unsent_and_delivered_when_closed` and
  `structure_unsent_lists_books_whose_structure_is_unconfirmed`, and (round 3)
  `saved_here_only_reads_the_live_structure_and_clears_when_forgotten` and
  `a_404_while_the_structure_is_unsent_is_not_a_strike`; `local_store`'s
  `a_waiting_body_is_kept_until_named_once_text_is_written` (written text is never
  dropped unnamed when another note opens) and `a_named_body_is_synced_open_attaching_or_closed`.
- e2e: `npm run test:projects` (`PLOTWEB_E2E_PROJECTS=1` with cutover: the launch script
  flags `*`, every book project-backed from creation, as in production; the specs that
  flip books through the projects file skip themselves). New
  `e2e/tests/projects-native.spec.ts` (runs in cutover and projects modes): two devices
  dragging different chapters offline both land; two dragging the same chapter converge
  on one of the two orders everywhere (the other undone; its notice is P7c); a chapter
  made offline reaches the server with its body, its first accepted body push after the
  accepted project push, no 5xx; a device reporting schema 2 and one on 3 edit one project
  offline and converge with no 409 and no hold. That last test is the P7b build with its
  reported schema lowered, so it writes natively: it proves the **gate** (a schema-2
  device is still admitted beside a schema-3 one), not coexistence with the real old
  build. Coexistence with the old build's write path rests on the crdt-level proptests:
  `adapter_and_native_devices_converge_with_no_refusal` and (review round 1)
  `two_native_devices_an_old_one_and_the_server_converge`, two native devices, one on the
  adapter and the server's own native writes, up to 60 steps, every push through
  `check_push`, the adapter never refusing and every copy flat after every step, all on
  one tree at the end, and the adapter device still able to rename and reorder (run with
  `PROPTEST_CASES=500` once beside the default). `tests/native_messy.rs` runs every client
  op on a tree with a `ParentDeleted`-recovered note, an undone cycle move and an undone
  concurrent drag of one chapter: each lands, keeps the book flat, and leaves the adapter
  able to write. (The browser's own requests keep their
  header; in projects mode `playwright.config.ts` gives the specs' **own** REST seeding
  through `page.request` the current client's `x-plotweb-client`, since a project book
  answers a headerless write with 426. Playwright's `extraHTTPHeaders` would not do: it
  overrides the page's header too, device id and schema hook included.)
- **Results.** Cutover mode: 134 passed, 1 skipped, 6 failed (the known six). Default: 107
  passed, 33 skipped, 1 failed (text-alignment:78, known). Projects mode (new; never run
  before): 87 passed, 14 skipped, 40 failed; the same suite on `main` (264023c, with the
  same harness hook) fails 49, and **every one of P7b's 40 fails there too**. P7b passes
  three that `main` fails (notes-dnd ×2, cutover-multi-device:252: drags and a chapter
  made on another device, now native) and skips the 6 that flip books through the file.
  The 40 are specs written for `book:`-served books: REST-seeded chapters read back
  before the device has synced them ("chapter not found after create", the reader,
  feedback, find/replace), REST note PUTs a project book's flush does not make
  (notes-flush-on-exit, calendar, timeline), and the four known cut-over failures. Making
  the suite project-aware is left as its own task.
- **Desktop smoke** (native build with `debug-mcp`, driven through rinch MCP against a
  scratch server with every book project-backed): added a chapter, renamed one, dragged
  one to the top, toggled a note's entity facet and changed paragraph spacing; each read
  back from the server's REST (`/chapters`, `/notes`, the book's `font_settings`). The
  first run found a doubled row after "Add chapter": the desktop store is durable at
  once, so the re-projection had already shown the new chapter before the page pushed it
  again; the push now skips an id already listed (`pages/book/mod.rs`), and a rebuilt
  run showed one row.

### P7c: the binder, behind the switch

**What changed.** A book whose binder is switched on (`Book.binder = true`, P7a's
`PLOTWEB_BINDER_BOOKS`) gets the binder as its sidebar; every other book renders exactly as
before (the old chapter list, chapters pane and notes Tree view stay until P7d).

- **Ops** (`crates/plotweb-crdt/src/project/binder.rs`, shared by client and server like
  P7b's `native`): `create` (a section or a note under any live node, a manuscript root or
  the notes root; a section inside a manuscript takes `default_role` of its depth, a note
  made inside a manuscript is excluded and role-less, decision 4's chapter-local note),
  `move_node` (refused before writing by `validate_move`; every role-less node of the
  moved subtree that becomes included takes the role of its new depth **in the same
  change**; a trashed node moved to a live parent is restored there; returns `Moved` for
  the toast, with `roles_given`), `move_back` (Undo: the move back and the roles it gave
  taken off, one change), `cut_to_notes`, `keep_here` (a move to where it already is: a
  fresh `loc`, which clears a recovered badge), `set_excluded` (manuscript nodes only;
  including gives every role-less node that now counts the role of its depth, same
  change), `set_role` (refuses to take the role off an included node), `set_numbered`, `rename`
  (any node; P7b's `rename_chapter` stays top level), `set_collapsed`, `delete`,
  `restore`, `set_levels` (trimmed, deduplicated, at least one; re-roles nothing,
  decision Q1), `set_numbering`, plus the pure `numerals` and `role_counts`. Client
  wrappers `local_project::binder_*` run each through `native::apply` (one change with
  the relink), exactly as P7b's writes.
- **Projection** (`plotweb-web/src/binder_model.rs`, pure and host-tested):
  `build(project) -> BinderView` (one row per visible node: area, depth, title, role,
  numeral, included/excluded/dimmed, recovered reason, facets, which editor it opens,
  the bodies it counts, `beyond_stack`), the drop geometry (`zone_at`, the notes tree's
  28/44/28 split), `plan_drop` (every §1.6 row, refusals mapped to the table's words by
  `refusal_text`), `move_message`, `undone_notice`, `opens_of`, `export_choices`, roman
  numerals and the numbering label. `store.binder` holds the view; `local_book` rebuilds it after every write and
  every merge.
- **UI** (`plotweb-web/src/pages/book/binder.rs`, CSS in `css.rs::BINDER_CSS`): the
  Manuscript, Notes (with Q6's filter bar from `notes_filter.rs` at its top) and Trash
  sections; rows with twist, icon, numeral, title, recovered pill, facet marks and word
  count; a ⋯ menu per row (Open, Rename, New *level* inside, New note here, Move to…, Cut
  to notes, Exclude/Include, the role list with None, Number/Don't number, Keep here,
  Delete); drag with a drop highlight; the toast with Undo for moves and deletes (no
  confirm dialog, Q3); a Move to… dialog listing every destination (the ones `plan_drop` refuses are
  greyed and not clickable); the trash with Restore per row. On ≤768px the sidebar is a
  bottom sheet (72% high, grab handle, 40px rows) opened by the topbar's menu button; a
  long press starts a drag (rinch's touch DnD), and Move to… needs no gesture.
- **Editors** (Q2): a node with a role **or an included one** opens in the chapter editor
  (the server's `GET /chapters/{id}` serves any live node with a body on a binder book);
  only a role-less node that does not count opens in the note editor
  (`binder_model::opens_of`; the note editor's saves of manuscript text would be refused). The chapter editor carries a banner when the open node is
  excluded ("Include it"), inside an excluded node, cut to the notes, bodiless ("Add
  text", which names `note:{id}` through `native::ensure_body`, the server's name), or
  nested beyond the level stack; children of the open node are listed under it.
- **Manuscript view** (clicking the manuscript row; reuses `BookPane::Chapters`, whose old
  list is hidden on a binder book): word and role counts, the level stack shown and
  editable ("Chapter › Scene", with the hint that nothing written is renamed), numbering
  (across the manuscript / restart in each part), and the contents.
- **Reads.** New `GET /api/books/{id}/sections` (owner-checked, read-only, any book):
  `manuscript::chapters`, the included sections in reading order with their content.
  For a binder book `store.chapters` is those sections (titles from the device's tree),
  so Find and the export list cover nested scenes; Preview reads `/sections` too. Word
  counts come from `/word-counts`, overlaid with the open editor's live count.
- **Undone notice** (decision 1): a merge that adds nodes to `Tree::undone()` shows one
  notice naming every one of them ("*X* was moved on two devices at once; the later move
  was undone.", or "*X*, *Y* and *Z* were moved … the later moves were undone."), once, in
  the `structure-notice` banner; exactly the moves named are marked told
  (`undone_seen`, seeded when the book opens).
- **History** (§4 gaps): on a binder book a refused restore keeps the dialog open with
  the server's 409 text, or "This version could not be restored. Nothing was changed;
  try again in a moment." for anything else (`ApiError` now carries `status`); a
  BeforeRestore checkpoint lists "*N passages kept aside*", expandable, read-only, each
  with **Copy text**.
- **Refusal messages**: `local_project::edit` maps `NativeError::Project(Move(why))` to
  §1.6's words instead of the generic conflict notice (into-itself refusals say nothing).

**Departures.**

- *Phone sheet breakpoint.* The bottom sheet appears at ≤768px, where today's drawer
  appears, not at decision 4's 1440px: that width is about three columns, which do not
  exist until P10.
- *Bodies at creation.* Every binder-made node gets its body at creation
  (`binder::body_for_new`: `note:{id}` anywhere in the notes tree, nested notes included,
  `chapter:{id}` directly under a manuscript root, `node:{id}` anywhere else in a
  manuscript), as §2.1 asks, so a notes tree made in the binder stays legacy-expressible;
  the only later naming is the explicit "Add text" (P7b's `note:{id}` rule, same as the
  server), never on open.
- *Export choices.* On a binder book the export dialog lists only the top-level sections:
  the server's export selects by part ("selecting a section selects everything nested in
  it", P5), so a nested scene goes with its chapter and is never offered alone.
- *Front matter.* The manuscript root's own body is read by every surface (P5) but the
  binder offers no way to write one; deferred to P7d.
- *Container placeholder.* A container's empty body shows the ordinary empty editor with
  its children listed below, not a placeholder text inside the editor.
- *Manuscript view* lists the top-level contents only (nested ones are in the binder).
- *Metadata.* Typography stays on the primary manuscript (P7b); the level stack and
  numbering are edited for the manuscript whose view is open (every project has one until
  P9).
- *Beta reader limit* stays a number (the place in the top-level list, the server's rule).

**Tests** (as first built; review round 1 added to them, below).

- `plotweb-crdt`: `project::binder::tests` (8: body naming by where a node is made, the
  level stack naming new depths without re-roling, a move keeping its role and a note
  taking one on entry, refused moves with their reason, numbering closing up after a
  cut, exclusion only inside a manuscript, delete and restore in place, Keep here
  clearing a recovered badge) and the property test
  `binder_ops_on_two_devices_converge_and_every_push_is_accepted` (two devices and the
  server run random binder ops offline in between: every push passes `check_push`, no op
  fails except with a worded refusal, `check_tree` holds on every copy after every step,
  all end on one tree; also run once with `PROPTEST_CASES=400`).
- `plotweb-server`: `tests/binder.rs` gains `a_binder_book_serves_a_nested_node_to_the_chapter_editor`
  and `sections_are_the_included_sections_in_reading_order`.
- `plotweb-web` unit: `binder_model` (7: a migrated book's rows, nesting/cutting/excluding/
  trash in the rows, the beyond-stack flag, collapsed rows, drops following the §1.6
  table, move messages, an undone move told once) and `panes::manuscript` (level stack parsing).
- e2e (cutover and projects modes; `binder` added to `npm run test:cutover`):
  `binder.spec.ts` — every row of §1.6 (into itself, a manuscript root, beside the root,
  within, out to the notes, a note in taking its role, onto the Trash, out of the Trash,
  with Undo), cut a scene and restore it through Move to…, numbering after a cut and
  back, excluding a chapter (counts, export, numbering, the editor banner's Include), a
  note taking the Scene role on entry and opening as prose, delete with Undo and Restore,
  a recovered orphan from two devices (badge, notes root, Keep here), crossed moves on
  two devices (the undone notice); `binder-hidden-text.spec.ts` — a nested scene found by
  Find, listed by Preview, counted on the dashboard card; `binder-phone.spec.ts` — 390 and
  360 wide: the bottom sheet's geometry, a long-press drag, Move to… out and back, opening
  a row closes the sheet; `binder-history.spec.ts` — a refused restore shows the 409 text
  and the 500 line in the dialog, then a real restore keeps a cut chapter's text aside,
  shown as "1 passage kept aside" with its text and Copy text.

**Results** (as first built). `cargo test --workspace`: 734 passed, 0 failed (51 test binaries).
`PLOTWEB_TEST_PROJECTS=1 cargo test -p plotweb-server`: 403 passed, 0 failed.
`plotweb-web` unit (`cargo test --bin plotweb-web`): 368 passed. `trunk build`: clean.
e2e default: 107 passed, 45 skipped, 1 failed (text-alignment:78, known); the binder specs
skip there. Cutover: 145 passed, 2 skipped, 6 failed (the known six: cutover-degraded-save:61,
cutover-inline-atoms:112, sync-single-writer:65 and :104, text-alignment:78,
notes-sigils:208). Projects: 134 passed, 14 skipped, 5 failed (cutover-degraded-save:61,
cutover-inline-atoms:112, sync-single-writer:65 and :104, text-alignment:78, all on the
known list; `project-leave-delivery` is still its expected failure). The 11 binder tests
pass in both cutover and projects modes. No new failures in any mode.

**Desktop smoke** (native build `--features debug-mcp`, `RINCH_DEBUG=1`, scratch
`XDG_DATA_HOME`/`XDG_STATE_HOME`/`XDG_CONFIG_HOME`, `PLOTWEB_SERVER` at a scratch server
with every book cut over, project-backed and binder-switched), driven through rinch MCP:
signed in, opened the book (binder shown), **dragged** a chapter into another (nested,
beyond-stack hint shown, numbers recomputed), **dragged** it onto the Notes header (cut,
toast with Undo), restored it with **Move to…** into the manuscript (toast "Now part of
…"), opened a row in the chapter editor; each step read back from the server's
`/sections`. Desktop drag works; nothing shipped menu-only. Screenshots under the
scratchpad's `p7c-shots/` (`native-desktop-*.png`).

**Found and fixed on the way.** The notes filter's count kept a note that had moved into
the manuscript (the client's note list only ever grew); a binder book now keeps exactly
the notes tree's nodes in it.

**Review round 1.** Each fix has a regression test.

1. *An included node with no role* opened in the note editor, whose saves were refused.
   Ops: every role-less node that comes to be included takes the role of its depth in the
   same change, whether by a move (the whole moved subtree), an include (`set_excluded(false)`
   on it or an ancestor) or a restore; `set_role(None)` is refused on an included node
   (`INCLUDED_NEEDS_ROLE`), and the menu offers "None (a note)" only for a node that does
   not count. Editor: `binder_model::opens_of`, chapter editor for a role **or** an included
   node, also used by the children list. Tests: `binder::tests::including_gives_…`,
   `an_included_node_cannot_lose_its_role_…`, `binder_model::an_included_node_opens_…`, e2e
   `binder.spec.ts` "an included note takes a role …".
2. *Nested notes* are `note:{id}` (`body_for_new` asks `root_of(parent)`); a notes tree made
   in the binder passes `check_legacy`. Test: `a_note_made_anywhere_in_the_notes_tree_…`.
3. *Undo of a move that gave roles* runs `binder::move_back`: the move back and the roles
   the move gave (`Moved::roles_given`, the whole subtree's) taken off, one change. Tests:
   `a_moved_subtree_takes_roles_and_undo_takes_them_back_…`, the proptest's Undo sequence,
   the e2e above.
4. *History restore* on a binder book re-reads `/sections` (each row replaces the
   snapshot's row of that id; rows it does not carry are kept) and `/word-counts`, never
   `/chapters`. The other snapshot writers were checked: the book load merges `/sections`
   after `/chapters`; import adds top-level chapters only (what it makes); chapter delete
   and add are legacy paths a binder book does not take; Find's replace updates one row in
   place. Tests: `local_book::a_fresh_sections_answer_…`, e2e `binder-history.spec.ts` (Find
   hits a nested scene right after a restore, no reload).
5. *Schema*: `CLIENT_SCHEMA` 4 (`BINDER_SCHEMA`), `binder::REQUIRED_SCHEMA` 4; project-backed
   books without the binder still require 2. A P7b build (schema 3) gets the 426 hold on
   binder books only. Settings → Devices now lists every schema-2 and schema-3 device as
   "needs update" (the current build reports 4). Tests: `tests/binder.rs`
   `a_switched_book_requires_schema_4_…` (a schema-3 client held on sync and REST writes,
   served on the other book), the Devices unit tests, `upgrade-gate.spec.ts`'s
   "schema 4" row.
6. *§3.2's guard* (replaced in round 2 by the record, below). Tests: `a_nested_book_stays_a_binder_book_when_it_is_dropped_from_the_list`
   (and turns off once flat again), `a_nested_book_stays_on_when_its_backup_is_lost_or_a_later_one_fails`,
   `the_boot_scan_keeps_a_nested_book_on_with_nothing_naming_or_covering_it`.
7. *Deleting the open note* flushes its pending edit before `binder_delete` (the save
   after it was refused on a trashed node), then leaves the editor. Test: the e2e above
   types, deletes inside the save window, undoes, and finds the text, no notice.
8. *Nits.* Every undone move of one merge is named in one notice and exactly those are
   marked told (`undone_notice`; test `every_move_one_merge_undoes_is_told_in_one_notice`).
   Export: the dialog offers a binder book's top-level sections only, matching the export,
   which selects by part (see Departures). The proptest now has bodiless nodes, "Add
   text", the numbering rule and both Undo sequences, and fails on any refusal the op's
   preconditions do not predict (`Expect`: `validate_move`'s answer for a placement,
   `TooDeep` for a create past `MAX_DEPTH`, a worded refusal only for excluding a note or
   taking the role off an included node). `node_as_chapter`/`node_as_note` answer only on
   binder books. Aside passages decode older bodies' HTML entities with the export's
   decoder, now shared as `plotweb_common::markdown::decode_entities`. The `p.tree()`
   re-materialisation per op is left as is.

**Round 1 results.** `cargo test --workspace`: 741 passed, 0 failed (51 binaries; +4 crdt
binder tests, +3 server guard tests). `PLOTWEB_TEST_PROJECTS=1 cargo test -p
plotweb-server`: 406 passed. `plotweb-web` unit: 373 passed (`binder_model` now 10).
`trunk build`: clean. The binder proptest passed with `PROPTEST_CASES=500`. Full e2e (client
code outside the binder changed): default 106 passed, 46 skipped, 2 failed
(text-alignment:78, known; notes-ribbon:183, which passed 3 of 3 alone and is a reload race in code this slice does not touch); cutover 145 passed, 2 skipped,
7 failed (the known six, plus the new binder test, which clicked "new note" while typing
had collapsed the chrome: the spec now restores the chrome first, and it passed 2 of 2 in cutover); projects
134 passed, 14 skipped, 6 failed (the known five plus notes-sigils:208, on the cutover
known list; it fails the same way at e342971, before round 1). The 12 binder tests pass in projects mode.

**Review round 2.** Each fix has a regression test.

1. *The guard never switches a book on.* Round 1 held any project-backed book found not
   flat, so a book nobody named could get the binder (and a schema-3 hold) from an
   unreadable loc, a recovered chapter or an MCP or adapter edit. Now a book switched on
   by name gets its `_binder/{id}` record (`binder::record_key`, written by
   `Binder::record_on` from `is_binder_book` and the boot scan), and only a book with the
   record is held (§3.2). The boot lines name every non-flat book that was never switched
   on, and leave it off. Tests (`tests/binder.rs`):
   `a_book_never_switched_on_is_never_held_however_it_is_nested` (nested by a direct
   project edit, then `log_boot`: off, no record, schema 3 not held, also after a
   restart), `the_record_survives_a_restart_and_keeps_a_nested_book_on_with_nothing_naming_or_covering_it`
   (the record's fields, then a restart with the list emptied and the marker gone), and the
   dropped-from-list and lost-backup tests from round 1, unchanged except that the
   lost-backup test now switches the books on before nesting (the binder is the only
   client that nests).
2. *Guard cost.* `is_binder_book` no longer opens the store on every call. The record is
   read once per book per process. Flatness is cached against
   `sync::project_writes(doc)`, an in-memory count of manifest writes of each `project:`
   document, bumped by the one manifest writer (`sync::put_manifest`) that every save,
   sync round, adoption, disown and rebuild goes through. `check_legacy` runs at boot in
   `spawn_blocking` for every project-backed book, then only on the first ask after a
   write, and only for a book with the record that is not on by name. Test:
   `a_decided_book_is_not_read_again_until_its_project_is_written` (a flat project put
   back behind the server's back is not seen until the server writes the project).
3. *Read errors.* An unreadable project keeps the last decision. With none, the record
   decides (present: on), logged once. An unreadable record counts as absent (off),
   logged once. Test: `an_unreadable_project_keeps_the_last_decision_and_without_one_only_the_record_decides`.
4. *e2e harness schema.* `e2e/playwright.config.ts` reads `CLIENT_SCHEMA` from
   `crates/plotweb-common/src/client.rs` (one place), instead of a literal 3.
5. *Roles.* `Moved::roles_given` and the new `binder::Restored::roles_given` carry
   `(node, role)`. `move_back` and the new `delete_back` (the Undo of a restore, by Restore
   or by a drag out of the trash) take off only the roles still held as given, and only
   from nodes that do not count, in the same change (`take_back_roles`). A refused
   `set_role(None)` on an included node is told as `binder_model::NEEDS_ROLE_NOTICE`
   (`op_refusal_text`), not the conflict notice. The proptest gains `UndoRestore` and a
   step that moves, syncs with the server, then undoes (`run_move_sync_undo`: the Undo
   lands or is refused exactly as `validate_move` says on the merged tree, and a role
   changed by another device in between is kept). Tests:
   `undo_keeps_a_role_the_author_changed_after_the_move`,
   `undoing_a_restore_takes_back_the_roles_it_gave_in_the_same_change` (both restore paths,
   one change), `binder_model::taking_the_role_off_a_part_that_counts_has_its_own_words`.
6. *Known e2e failures* are now listed in `e2e/README.md` ("Known failures"), with
   notes-sigils:208 on the projects list (it fails on main 2e1af57 in projects mode, 4 of
   4, and at e342971).

**Round 2 results.** `cargo test --workspace`: 746 passed, 0 failed (51 binaries).
`PLOTWEB_TEST_PROJECTS=1 cargo test -p plotweb-server`: 409 passed. `plotweb-web` unit:
374 passed. `trunk build`: clean. `tests/binder.rs`: 17. Crdt binder unit tests: 14. The
binder proptest passed with `PROPTEST_CASES=500`. e2e cutover (`binder*`,
`upgrade-gate`): 16 passed. e2e projects (the whole suite): 134 passed, 14 skipped, 6
failed, exactly the projects known list in `e2e/README.md`; every binder test passes. No
client code outside the binder changed (the harness change only relabels the specs' own
REST requests with schema 4, which no book without the binder treats differently), so
the default and full cutover suites were not rerun.

**Left to P7d.** Turning the switch on for every book; deleting the old panes; a
placeholder inside a container's empty editor (all done there). Still open after P7d:
front matter (the root's own body) editing; a "make it a note" action for aside passages.

### P7d: the binder for every book (design)

This build has one sidebar, the binder. So it must never open a book in a way that hides
text, and never switch a book on without its pre-binder backup. Written before the code.

**The three variables.** An unset or empty variable now means "every book" where it used to
mean "none", because the safe direction has turned round: emptying a flag must never again
move a book back to a document that cannot show it.

| Variable | Unset or empty | `*` | A list of ids | `off` |
|---|---|---|---|---|
| `PLOTWEB_CUTOVER_BOOKS` | On a server with **no data yet**: every book (git is frozen at the first boot, no repository is ever made). On one that has data and no F6 marker: as before, nothing is cut over and the boot log says what to set | every book | those books | nothing |
| `PLOTWEB_PROJECTS_BOOKS` | **every book** | every book | those books, as before | **none**: the rollback |
| `PLOTWEB_BINDER_BOOKS` | **every project-backed book** | the same | **the same**: the list is no longer a limit, and the boot log says so | none |

- `off` can be followed by ids (`off,<id>`): only those books. Tests use it.
- `@file` takes the same words. A missing or empty file means what an unset variable means.
- **A mistake is ignored, loudly** (the two lists, `PLOTWEB_PROJECTS_BOOKS` and
  `PLOTWEB_BINDER_BOOKS`, and their files). Quotes around a value or an entry are dropped. An
  entry that is not `*`, `off`, a book id (a UUID) or, as the whole value, `@/path`, is left
  out, with a boot line `**** <variable>: "<entry>" IS NOT A VALID ENTRY AND IS IGNORED …`.
  Alone it reads as unset, so `of` for `off` rolls nothing back and switches nothing off.
- *Why a binder list is not a limit.* Production names five books there. Read as a limit,
  a deploy that left the variable alone would make everybody else's books read-only in
  this build. Read as "every book", it does what P7d is for: the boot takes a full
  pre-binder backup first, because five of the books are not covered by one, and then
  switches them on. Nobody has to remember to change a variable for the deploy to be safe.
- *Why a projects list still is one.* It is the per-book rollback, and production has `*`.
- *Why a server with data is not cut over on its own.* A book that was never cut over is
  written to git first, so its canonical copy may be stale, and freezing would bring git
  "up to date" from it. Only a server with no database, no repository and no canonical
  document at all has nothing to get wrong.

**When a book has the binder.** Unchanged (§3.2): it is project-backed, named (now: not
`off`) and covered by a pre-binder backup; or it was switched on before and is not flat.
Two changes to the machinery behind it:

- **A book created later is backed up alone.** A `*` backup covers the books it holds, so
  each new book gets a backup of its own before its binder is on. That copied the whole
  canonical store. With every book switched that would be one full copy for each project
  anybody creates, so the runtime backup now copies that book's documents, owner records
  and history only. The boot backup is still the full one. A backup that fails, the boot's
  or a runtime one, is tried again at the next request for a book that has none, at most
  once a minute in all (`backup::Pace`), where it used to hold until a restart: a book
  without its backup is read-only in this build.

  | | Boot | Runtime |
  |---|---|---|
  | Covers | every book there is, or the ids named | pre-binder: that one book. Pre-projects: the books flagged |
  | Holds | the whole canonical store with its history, rhypedb, SQLite | pre-binder: that book's structure documents (`project:` too), texts, owner records and checkpoints. Pre-projects: the whole canonical store with its history |
  | Does not hold | images | SQLite (accounts, beta links, feedback), rhypedb (who owns what), images |
  | Consistent | yes: nothing is open yet | best effort: copied while the server writes |

  Both check the free space before they copy anything, and neither leaves a partial
  directory behind when it fails.
- **The guard reaches the projects flag.** Under `off`, a book that was switched on and is
  not flat stays project-backed, and so keeps its binder, with a log line. `book:` could
  show only part of it. A flat book is folded back whole, as before. The partial fold-back
  code stays, for a project that became not flat without ever being switched on.

**A book that cannot have the binder** opens **read-only**: its migration was refused, its
backup failed, the server is older than P7a or keeps the book in git, it was rolled back, or
its project has not reached this device.

- The sidebar is a plain list of titles: the project's own tree when the device has it
  (nested nodes included), else the server's chapters and notes. Each opens in its editor,
  which takes no typing. One notice says so in plain words. The manuscript view's place
  says the same and offers Export. History, Beta readers and Preview work. Import,
  Typography and the Timeline are not offered, because they change the book.
- The body document is still attached and synced, so text this device wrote and never sent
  is what is shown, and it is still delivered. The same goes for unsent structure in a
  `book:` or `project:` document.
- The refusal is made in one place, `local_book::edit_native`: no structure write lands
  unless the open book has the binder. Hiding the controls is courtesy on top of that.
- *Why read-only.* Every alternative needs a second way to write structure: the shadow
  path this slice removes, or the old panes. These cases are rare, they are somebody's
  mistake to fix on the server, and a book that can be read but not changed cannot lose
  anything while they fix it.
- While a book is still opening, its titles are listed but cannot be opened. If it has not
  opened after ten seconds the notice appears, and goes away again if it does open.
- A book that gets its binder while it is open (the server was flipped) is asked about
  again, and becomes editable without a reload.

**What can be undone.** §3.3's table holds: a flat book can be rolled back, and a book that
is not flat cannot, by anything but restoring a checkpoint. Redeploying the P7c build is
possible at any time: it reads the five ids as a limit again, and the guard keeps the
binder on every other book that is no longer flat.

### P7d as built

**Server.** `cutover.rs` reads all three variables with one parser (`parse_switch`); what a
bare list of ids means is the variable's own (`BareList`: a limit for the projects list, not
for the binder's). `binder.rs` and `projects.rs` hold the rest of the design above.
`tests/switches_boot.rs` boots a server for each value of the table.

**Client, removed.** The sidebar's chapter list, the chapters pane's list, the notes page
with its Tree view, and everything that wrote structure over REST or into the shadow
(`pages/book/sidebar.rs`, the section and pane headers, the list drag and drop, the `book:`
writers in `local_book.rs`), with their state, CSS and API calls. The shadow itself stays:
it is what every reader of chapters and notes reads, and it is written only from the project.

**Client, what took their place.**
- The workspace tools under the binder have a **Timeline** entry: the notes' timeline, its
  filter bar and the calendar button are a page of their own (`#timeline-pane`). The filter
  is one signal, so it is the same in the binder's Notes and on the timeline.
- With the notes filter on, a note kept only as the way to a match is drawn faint, and the
  mark of a dated note says the date on hover. Both were the Tree view's.
- On a phone the sidebar is always the bottom sheet.
- The manuscript's page (the binder's first row) is what "Chapters" was: the word count,
  Import and Export, the level stack, what starts a reader page, and the top level's contents.
- A container's empty editor says "Text before what this contains: an epigraph, an
  introduction (optional)" (`state::CONTAINER_PLACEHOLDER`, the editor's own placeholder:
  never part of the text).

**A book without the binder** is `pages/book/plain_list.rs`. Six notices, by what is known:

| Notice | When |
|---|---|
| This project opens read-only for now | the server has no binder for it |
| This project has not loaded on this device | the server has one, but the project's document has not reached this device |
| This project could not be loaded | the server did not answer for the book (offline, 408, 429, 5xx) |
| This project cannot be opened | the server answered that this account cannot have it (401, 403, 404, 410: deleted, another account's, signed out); nothing the tab still holds of it is listed |
| Still opening… | nothing after 10 s |
| This browser is not letting PlotWeb store anything | its storage would not open, so there is nowhere to keep an edit |

**A page shows its own project only** (`open_page.rs`). The signals these pages read
(`store.rs`) are shared by every page, and answers come late, so every book page has a
token. Opening one clears what the last one showed; a binder carries its project's id and
counts for no other; an answer that arrives once its page is gone changes nothing. While the
page is the open one, what could not be fetched (the book, or its `project:` document) is
asked for again, after 2 s and then at growing intervals up to a minute, and at once when the
browser is back online. When it arrives the binder comes without a reload. The document this
device has stored by then is read again first and wins: the server's copy never replaces it.

**One tab, several accounts** (review round 2, `account.rs`). The tab's memory belongs to the
account that filled it: a sign-out, or a sign-in as someone else, drops the open project, the
binder, the page's signals and token, and sync's registrations, so the next account can
neither see nor write in the last one's project, by the Back button or offline. Nothing
stored is touched; the last account's unsent work goes to its book when its owner signs in
again. Rescued copies say whose they are, and are listed for that account only (copies from
older builds, which say nothing, for everyone). Tabs share the account (round 3): another tab
of the browser signing out, or in as someone else, makes every other tab let go the same way
and show the sign-in page with "Signed out in this tab". A tab hears of it from the `storage`
event, on waking, and before every write to the device's store, which it refuses from that
moment: nothing is stored for the previous account once another has signed in. What it had
stored before goes to its owner's book as above; a keystroke made in the moment before the
tab hears of it (the time the event takes to arrive) is not stored and reaches neither book,
because whoever typed it may be the other account's person.

Known limits of the review rounds: a chapter title typed and the page reloaded within a
second of it can be lost (the title waits on a 1 s debounce); on a 390 or 360 px wide screen
the editor toolbar's alignment buttons run past the edge (the toolbar is untouched by P7d,
so it is as on `main`).

Limits, all in this rare state only: from the server's lists (no project on the device) an
excluded scene inside a chapter, and a note inside a chapter, are not listed. They are in
the project and appear once it loads. A browser with no local storage at all cannot hold a
project, so it stays read-only. Project settings (title, description, cover) and a history
restore go through the server and still work.

**Q5 for every book.** The card's "edited" counts note edits on every book, switched or not.

**Old clients.** Every book with its binder on requires client schema 4, so after the
release a build below it is held on **every** project, where before it was held on the five
switched ones. (A build below schema 2 already was, since the projects flip.) Its work stays on the device and is delivered after the update.

**Unsent work while there is no binder.** Read-only is about new edits; what the device already
holds still travels. A project the server serves goes by its own exchange while the book is
open, and by the courier from any other page (`sync.rs`, "Delivering a closed book's project"),
its bodies after it; neither asks about the binder. After a rollback the server has no project
to send it to (404): the structure stays marked unsent here, opening the book says so, its
text is still delivered then, and once the book is switched back the courier delivers the rest
without its being opened. A page left open through both, or opened while the book was rolled back, finds
out with its next sweep (a minute at most), takes the notice away and sends what it holds,
texts included (`sync::served_again`, `sync::moved_to_project`). A legacy replay, too, is made and delivered whether or not the
binder is on.

**Known limit.** A rolled-back book whose only unsent work is *text* (no structure) keeps it
on the device until the book is opened there, or is switched back on. The dashboard says
nothing about it: its courier is for projects, and the server has none for this book. Nothing
is lost, and opening the book sends it.

### P7d release steps

Needs the author's go-ahead. Merging into `main` deploys nothing; merging into `release` does.

1. **Look at Settings → Devices first**, for every account that writes. A device marked
   "needs update" will be held on every project once this is live. A web page only has to be
   reloaded. A desktop app has to be replaced, so publish a desktop release that reports
   schema 4 before this one goes live.
2. **Variables.** Nothing has to change for the deploy to be safe. Recommended:
   - `PLOTWEB_BINDER_BOOKS`: `*`, or remove it (the five ids work, and log a line asking for
     this);
   - `PLOTWEB_PROJECTS_BOOKS`: leave `*`. Never `off`, except as the rollback below;
   - `PLOTWEB_CUTOVER_BOOKS`: leave it (ignored since F6).
3. **Disk: check the free space before deploying.** The first boot copies the canonical
   store, rhypedb and SQLite once more, and will not start the copy without room for it
   (`backup::check_space`: the size of the three, a fifth more, and 64 MB left over). So on
   the volume that holds `PLOTWEB_BACKUP_DIR`, `df -h` has to show more than that; `du -sh`
   on `PLOTWEB_CRDT_DIR`, `RHYPEDB_DATA_DIR` and the SQLite file gives the size. If it does
   not, make room first: an older backup directory is the usual candidate, moved off the
   machine rather than deleted.
4. **Deploy, and read the boot lines**. None of them may say `IS NOT A VALID ENTRY` (a
   mistyped variable). Then, in this order:
   - `[binder] pre-binder backup: N book(s) named for the binder and not covered by any
     backup: taking a full backup`, then `[binder] pre-binder backup …/pre-binder-<UTC> ok (full, covers …)`.
     On later boots: `every book named for the binder is covered by an earlier backup (…);
     none taken`;
   - `[projects] project-backed books: every book (*)`, and the `[projects] boot: …` line
     with **0 refused**;
   - `[binder] the binder is on for: …`, after `*` with no line that says a list is not a limit;
   - one `[binder] book X: binder switched on, recorded as _binder/X` for each book that had
     none, and on every boot `[binder] book X: binder on (requires client schema 4)`;
   - `[binder] boot: N of N book(s) have the binder; 0 open read-only`. **This is the line to
     check.** If the second number is not 0, a `NO BINDER` line above it names each book and
     says why.
5. **Check in the app**: a project of your own opens with the binder and takes a word; the
   dashboard's counts are what they were; a beta link still reads.
6. **If the backup failed** (`NO BINDER WILL BE SWITCHED ON …`, in a starred banner): the books
   already switched on and covered keep working, and every other book opens read-only.
   Usually the disk is full: make room. The books then recover by themselves: the next
   request for one takes a backup of that book and switches it on, at most one attempt a
   minute until one succeeds, and at once for each after that. Restart instead to get the
   full backup (SQLite and rhypedb too, see the table in §9) before anybody writes: that is
   the better choice right after a deploy.

**What can still be undone.**

| To undo | How | What it costs |
|---|---|---|
| The release | Redeploy the build before it | It reads an empty variable as "none", so keep `PLOTWEB_PROJECTS_BOOKS=*` set. With the binder at `*` every book keeps it; with the five ids the others go back to the old panes, except those that are no longer flat. Nothing is lost |
| The binder, for a flat book | There is no other sidebar in this build, so `PLOTWEB_BINDER_BOOKS=off` makes it read-only. Only useful to stop writes | Writing |
| A project, for a flat book | `PLOTWEB_PROJECTS_BOOKS=off` (or the ids to keep) and restart: it is folded back into `book:` whole | It is read-only in this build; to write in it, deploy P6 or earlier as well, with the variable empty (it does not know `off`) |
| Either, for a book that is no longer flat | Not possible. Both switches leave it alone and say so in the log | Restore a checkpoint (P5), the trash, or the pre-binder backup by hand |

**Tests.** `tests/switches_boot.rs`, `tests/binder.rs`, `tests/projects.rs`; the client's
`plain_list` and `binder_model` unit tests; e2e `binder-every-book.spec.ts` (no variables
set), `no-binder.spec.ts` (an older server, a lost connection, `book:`, git), and the specs
ported from the old panes. Modes: `e2e/README.md`.

## 10. Reader pages

P5 gave readers a flat list of sections, so a Part › Chapter › Scene book read as one
page per node: every scene its own contents entry, a part that says "This chapter is
empty.", scene titles printed in exports. Readers now turn through **pages** composed
from those sections.

### 10.1 What the author decided

1. A chapter reads as one piece: its own text, then its scenes in order, a scene break
   between them.
2. Scene titles are hidden from readers unless the manuscript's setting shows them.
3. A part gets a title page, and the contents list groups its chapters under it.
4. The author picks which level starts a page (by default the Chapter level), next to
   the level stack.
5. Preview, beta links (live and pinned) and exports follow the same rules. Feedback
   stays on the scene it was written on; places and bookmarks are kept.

### 10.2 The composition

One pure module, `plotweb_common::tree::pages`, used by the server and the exports; the
client draws what the server composed, with the types from the same module.
`compose(sections, page_level)` cuts the included sections, in reading order, into
consecutive runs. A section's level is `heading_level` (its role's place in the stack,
else its depth):

- **at** the page level: starts a text page (a chapter nested in a chapter too);
- **above** it: a title page (title, then its own text if any);
- **below** it: flows into the page of its nearest ancestor that is in the list. A scene
  directly under a part therefore follows the part's title-page text. With no such
  ancestor (a scene at the top of the manuscript) it is a page of its own, listed by its
  title;
- **reading order wins**: where another page came in between (a scene after a chapter
  nested beside it, a part's scene after the part's chapters), the ancestor's page is over.
  The section starts a page, listed by its title, and what else belongs to that ancestor
  continues on it. Nothing ever joins a page it has no ancestor on;
- the manuscript root's own body is a text page before everything.

`page_level`: the chosen name while the stack has it; else the level named "Chapter" (any
case); else the only level; else, if the deepest is Scene or Beat, the one above it; else
the deepest.

`openings` says what stands before each section of a page: nothing, a scene break, or its
title. A break stands only between two pieces of text (never beside an empty body), and not
where either side already has a horizontal rule at the join (`TextEdges`, read from the
stored text). With titles shown, a title takes the break's place.

A flat manuscript composes to a page a chapter (`is_plain`), and then nothing about pages
is sent, frozen or printed: every surface is what it was.

### 10.3 Settings

`ManuscriptMeta::page_level` (a level's name) and `show_titles`, stored as `page_level` and
`show_titles` in the manuscript's object of the project document, written only once they
differ from the default. Ops: `binder::set_page_level` (refuses a name the stack does not
have) and `set_show_titles`, each one change. A value of another type reads as the default.
**No `CLIENT_SCHEMA` bump**: older builds read the fields they know and never rewrite the
object, so the keys survive them; `check_push` looks at nodes, not at a manuscript's
settings, and accepts them. Renaming the chosen level in the stack drops the choice back to
the default.

Checkpoints record neither the level stack nor these two, and a restore leaves all three as
they are now.

### 10.4 The wire

Additive:

- `BetaReaderView.pages`: `[{id, title, kind: "text"|"title", depth, sections: [id…]}]`, absent
  when the book is plain. `chapters` stays the section list, and `…/chapters/{id}` still
  serves a section alone, so a tab loaded before this deploy goes on as it was. (That list
  carries scene titles even when the author hides them: hiding is presentation, not
  secrecy.)
- `GET /api/beta/{token}/pages/{section}` and, for the owner's Preview,
  `GET /api/books/{id}/reader` and `…/reader/pages/{section}`: the page holding that section,
  `{id, title, kind, sections: [{id, opening, title?, level, content}]}`. Both go through
  `beta_frozen::live_page`/`reader_page`. A hidden title is not in it. 404 for what is not a
  section, 403 past the link's limit. A live page reads only its own bodies.
- A reader's limit is applied to each section (`Part::limit`) **before** composing, so
  nothing about what lies beyond it can be in a page, a title or a count.
- A pinned copy keeps `structure` (the page settings and each section's level and
  ancestors) as they were when it was pinned; copies from before have none and read one
  section a page, as their readers know them.

### 10.5 Places, marks, feedback

Everything stays keyed by **section**. The reader wraps each section's text, sanitised by
itself, in its own element; marks are painted and selections resolved inside it. A selection
that runs over a scene break is cut back to its first section, visibly, before the comment
box opens. Quotes are found again by `pages/quote_match.rs` (host-tested, shared with the
editor's jump to a comment). Marks are painted in a callback of their own, after the page is
cut into screens, so nothing that goes wrong with one can cost the reader the page.

Progress and bookmarks store the section at the top of the screen and the screen counted from
where that section starts (`plotweb-web/src/pages/reader_place.rs`): the same fields as
before, so an old value (a scene and its page when it stood alone) opens at that scene inside
its chapter. The number depends on the layout it was counted in:

- past the section's end on this one (it was read on a phone, this is a desktop), the place is
  the section's **last** screen, never its start;
- progress is saved when the reader goes somewhere (opens a page, turns one), and opening
  saves the place asked for, not the screen it was clamped to. Laying the page out again (a
  resize, a web font or a picture arriving late) saves nothing and comes back to the same
  place, so a wider window and back is where they were. It counts the screens again, so the
  last ones of a page that grew can be reached;
- a page's first section starts where the page does, title included, so a part opens on its
  title even where that fills the screen; and a reader on the screen with the title is at the
  part, though a scene may start below it.

**What is a chapter to read** is one rule (`plotweb_common::reader_chapters`), behind the
numbers and the total in the contents, the folio's "CH 2 OF 9", and the dashboard's chapter
and unread counts: every page, except a title page with other pages listed under it. That one
is a heading. So a part holding only scenes is a chapter, numbered, and unread until it is
opened (its text is on its title page); a book of nothing but parts has as many chapters as
parts; and a part with nothing in it yet counts as an empty chapter always did. Text that a
part with chapters has on its own title page does not count by itself.

### 10.6 Export

`ExportChapter::opening` says how a section opens. Markdown prints a break as `---`, DOCX as
its centred `* * *`, EPUB as `<hr/>`, and EPUB writes a document a page with parts nesting
chapters in the contents. Each is XML, so every void element (a picture's `<img>` above all)
is closed and its attributes quoted (`coerce_void_elements_xhtml`): one left open would cost
the whole chapter. Shown titles are headings at their own level. Choosing a top-level
section still takes everything in it. Flat books are byte-identical
(`crates/plotweb-export/tests/flat_golden.rs`, whose fixtures the exporter before this wrote).

Markdown back through import: a flat book is as before. Import is flat and splits at `#` and
`##`, so a Part › Chapter › Scene export comes back as one chapter per part and per chapter,
with the scenes inside their chapter between breaks (with titles shown, under `###`). In a
Chapter › Scene book hidden scenes now stay in their chapter; before, and still with titles
shown, each came back as a chapter.

### 10.7 Tests

`tree::pages` unit tests (each rule) and `tree_props::pages_hold_every_section_once_in_order`
(any tree, any limit: every section on exactly one page, in order, a scene with its chapter
unless a page came in between, and what counts as a chapter);
`project::binder` tests for the settings (stored only once chosen, garbage, older writers,
convergence) and the binder proptest's two new ops; `plotweb-server/tests/reader_pages.rs`
(preview, live and pinned links, limits, old pins, places, unread, flat responses, exports,
restore); `plotweb-export/tests/epub_xml.rs` (chapters with pictures, read back with an XML
parser); `reader_place` and `quote_match` unit tests; e2e `binder-reader-pages.spec.ts` and
`binder-reader-places.spec.ts` (another width, a resize, a late font or picture, a comment on a
line of dialogue, a part of scenes, a closed reader's listeners).
