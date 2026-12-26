# Phase P, slice P9: many manuscripts (design pass)

Status: **design agreed** (2026-12-17): the author accepted every recommendation in §10 (Q1–Q10).
This doc covers what a project with several manuscripts already does today, the rule that
makes every surface name its manuscript, making, deleting and moving manuscripts,
duplicate-as-draft, the client, the schema bump, the sub-PRs, the risks, what is deferred,
and the questions only the author can answer (§10). Background: `docs/phase-p-projects.md`
(the P9 row, and decision 3 of 2026-12-09: "duplicate-as-draft keeps a `source` link as
provenance only, no behaviour"), `design/06-projects-mockup.html` (decision 1, "every node
has exactly one home"; §5, project-wide vs per manuscript; "Surfaces that change"),
`docs/phase-p7-binder.md` (binder, roles, the editor rule, reader pages §10) and
`docs/phase-p8-scene-card.md` (cards, the Manuscripts zone, "Appears in").

**In one paragraph.** A project can hold any number of manuscripts: a novel and its
prequel novella, or a collection where each story is its own. The data model has allowed
this since P1, and the binder already draws every manuscript, but almost every other
surface still reads "the primary manuscript" and nothing else, so a second manuscript
today is half there: its rows show and its scenes open, but its view, export, Preview,
beta links, version history, Find and the agent all mean the first one. P9 makes every
surface name the manuscript it is about, with "none named" meaning the primary, so a
one-manuscript project reads, exports and syncs byte for byte as it does now. Only then
does the author get **New manuscript**, **Duplicate as draft** (a copy with new body
documents and a record of where it came from), import as a new manuscript, and deleting
one. Moving a scene between manuscripts already works and keeps its role.

The running example is the mockup's *The Salt Road* project: the novel **The Salt Road**
(Part › Chapter › Scene, 18,840 words) and the prequel novella **Tidewater** (Chapter ›
Scene, 6,910 words), sharing one cast, one map and one timeline; and *Short fiction*, four
stories, each a manuscript with the level stack `Story`.

---

## 1. What exists today

### 1.1 The model already holds several

- **Manuscript roots** sit under the virtual root `~manuscripts`, in position order
  (`crates/plotweb-common/src/tree/mod.rs:15`, `Tree::manuscripts` at `:681`). They never
  nest; `validate_move` refuses any move of a manuscript root at all (`:923`), so they can
  be created, trashed and restored but **not reordered**: their order is the order they
  were made in.
- **Per-manuscript settings** (`ManuscriptMeta`, `tree/mod.rs:271`: level stack,
  numbering, typography, page level, scene titles) are stored under `manuscripts.{root}`
  and written by `Project::set_manuscript_meta` (`crates/plotweb-crdt/src/project.rs:484`).
- `Project::create_manuscript` (`project.rs:588`) makes a root and its settings in one
  change; `Project::restore` brings a trashed root back under `~manuscripts`
  (`project.rs:830`); `binder::delete` trashes any live node, a root included
  (`project/binder.rs:313`).
- **The primary** is an explicit stored field, `meta.primary` (`project.rs:174`), set to
  the book id at migration (`:2009`). `primary_manuscript` (`project.rs:2107`) reads it
  while it names a live manuscript, else the first one: trashing the primary silently
  moves every legacy surface to the next manuscript.
- The binder's ops already **move nodes between manuscripts**: `binder::move_node` reports
  `from_manuscript` / `to_manuscript` (`binder.rs:127-170`), roles are kept (decision 3),
  a role-less node takes the role of its new depth from the *target* manuscript's stack
  (`give_roles`, `binder.rs:175`), and new nodes take `chapter:{id}` directly under any
  manuscript root (`body_for_new`, `binder.rs:67`).
- `check_push` accepts a client-made manuscript: e2e's `secondManuscript` helper
  (`e2e/tests/legacy-device.ts:126`) pushes one and the server keeps it
  (`appears-in.spec.ts:116`). Nothing in the UI makes one yet.

### 1.2 What each surface does with a second manuscript now

| Surface | Today | Where |
|---|---|---|
| Binder rows | Every manuscript's tree, in order | `binder_model.rs:203-236` |
| Binder "+" on the Manuscript header | Adds to the **first** manuscript | `pages/book/binder.rs:753-759` |
| Clicking a manuscript row | Opens `BookPane::Chapters` with no id: **always the first manuscript's view** | `binder.rs:184-188`, `panes/manuscript.rs:19-22` |
| Row highlight | Every manuscript row is "selected" while the view is open | `binder.rs:303`, `:325` |
| Manuscript view: words | Sum of **every** manuscript's included bodies, under the first one's title | `binder_model.rs:221`, `panes/manuscript.rs:43-49` |
| Manuscript view: roles, stack, numbering, pages, outline, Import, Export | The first manuscript | `panes/manuscript.rs:52`, `:90` |
| Move to…, drag | Lists and accepts every manuscript | `binder.rs:902` |
| Move toast | Silent for an included scene moved from one manuscript into another | `binder_model.rs:941` |
| Opening a scene of the second | Works (`GET /chapters/{id}` serves any live node with a body on a binder book) | CLAUDE.md, P7c |
| Delete a manuscript | Model allows it; the row menu hides Delete for roots | `binder.rs:629` |
| Typography | One setting: `set_book_meta` writes the primary's; `Book.font_settings` is the primary's | `project/native.rs:594-603` |
| Project rename | Also renames the **primary manuscript** | `project/native.rs:589-592` |
| `store.chapters` (Find, export list, sidebar total) | Every manuscript's sections, but text only for the primary's (`/sections`) or a scene opened this session | `local_book.rs:2613`, `:917-922`; `routes/books.rs:455` |
| Find "Whole book" | Lists the second's sections but has no text to search there; **Replace all** opens and changes them | `panes/find.rs:150-162` |
| Export dialog | Offers the second's chapters (`export_choices` takes a child of *any* root); the server exports the primary only, so they are dropped, and ticking only those answers 400 "no chapters to export" | `binder_model.rs:973`; `routes/export.rs:95`, `:126` |
| Export title | The project's title | `routes/export.rs:69` |
| Import | Always the end of the primary (`native::add_chapter`) | `routes/import.rs:172`, `:268`; `native.rs:478` |
| Preview (`/reader`) | The primary | `manuscript.rs:195` via `beta_frozen.rs:249` |
| Beta links | No manuscript field; live links and new pins read the primary; a scene moved into the second vanishes for readers | `rhypedb/schema.rhype:62-74`; `beta_frozen.rs:249-252` |
| Feedback | Keyed by node id and book, so it follows a scene anywhere | `schema.rhype:96` |
| Version history | Checkpoints capture the primary only: an edit made only in the second records **no checkpoint**; it has no history | `checkpoint.rs:693` |
| Restore | A primary version takes back a scene since moved to the second (it is "outside" now; its text kept aside) | `project/restore.rs:8-21` |
| Dashboard card | One row per manuscript with words and a bar; footer `2 manuscripts · N notes`; no total | `pages/dashboard.rs:286-325`; `routes/books.rs:886-921` |
| `Book.word_count`, `chapter_count` | The primary's | `routes/books.rs:815`, `:841` |
| Card rows for other manuscripts | Counted with the **primary's** level stack (harmless for words) | `routes/books.rs:897` |
| REST `/chapters`, `/notes` | Primary's top level; the notes tree | `native.rs:468`; P7a |
| MCP | `list_books` counts the primary's top level; `book_outline`, `read_chapter`, `search_manuscript`, `manuscript_stats`, `add_review_comment` walk the primary; `list_notes` is the notes tree: **the agent cannot see the second at all** | `mcp.rs:807-841`, `:847`, `:932`, `:967`, `:1021`, `:1459` |
| Timeline Manuscripts zone | One row per manuscript; only the first's band opens | `panes/timeline.rs:1657`; `timeline_layout.rs:470`, `:1517` |
| "Appears in", scene chips | Every manuscript, grouped (P8c) | `scenes_model.rs:214` |
| Read-only plain list | Every manuscript | `plain_list.rs:210` |
| Fold-back (`book:` rollback) | Names the second's nodes `FOLDED BACK ONLY PARTLY` | `projects.rs:717` |

### 1.3 What that adds up to

Nothing here loses text: every write is a tree operation, and the second manuscript's
bodies sync as members. But a second manuscript made today would mislead the author in
nine places (its view, words, export list, Find, Preview, beta, history, the agent, the
project rename), and its edits would have **no version history**. That is why P9's first
slices change no behaviour an author can see, and New manuscript comes last but one.

---

## 2. The rule: every surface names its manuscript

**Server.** Every reading surface takes an optional manuscript id; absent means the
primary (§2.1), so every existing caller, older client, script and agent config gets
exactly today's answer. **Client.** The book page has an *open manuscript* (§5.1), and
every surface opened from it asks about that one.

### 2.1 The primary, and what it still means

`meta.primary` stays as stored (Q5). It is what a caller that names no manuscript gets:
REST `/chapters` and `/notes` (scripts, tests), `Book.word_count` / `chapter_count` /
`font_settings` (older clients' cards and editors), `legacy_view` and fold-back, MCP tools
called without `manuscript_id`, import without a target, beta links and checkpoints made
before P9. If it is trashed, `primary_manuscript` falls back to the first live one, as now,
and restoring it makes it primary again. No surface built in P9 relies on it. So once the
primary is trashed, every default surface (no manuscript named: cards, REST `/chapters`,
Preview, export, MCP without `manuscript_id`) shows the fallback manuscript **under the
project's title** (§2.3), until the primary is restored. Beta links do not follow it: a
link with no manuscript of its own reads the stored primary only and pauses while it is
in the trash (§2.5, P9a review).

### 2.2 Server reading

- `ManuscriptView::of_project_manuscript(project, root)` beside `of_project`
  (`project/view.rs:47`), which becomes `of_project_manuscript(p, primary)`. The view's
  `levels`, typography and page rules are that manuscript's. `of_book` is unchanged (a
  `book:` book has one).
- `crate::manuscript` (`read`, `manuscript`, `manuscript_and_view`, `page`, `part`,
  `chapters`, `body_docs`) takes `Option<&str>`. An unknown or trashed id is
  `Ok(None)` → **404** on REST, never the primary (a stale bookmark must not export the
  wrong book).
- `part` keeps one convenience: given a node id and no manuscript, it finds the node's own
  manuscript (`binder::manuscript_of`), so `GET …/reader/pages/{section}`, MCP
  `read_chapter` and feedback creation work for any included section without the caller
  knowing where it lives.
- REST gains `?manuscript={id}` on `/sections`, `/reader`, `/reader/pages/{section}`,
  `/export`, `/import/preview|confirm`, `/history` and its sub-routes. `/sections` also
  takes `manuscript=all` (every manuscript's sections in binder order), for the client's
  Find (§2.10). `/word-counts` already covers every body.
- `Part::limit` (`manuscript.rs:385`) counts places in **that manuscript's** top-level
  list, not `legacy_view`'s chapter list (which is the primary's).

### 2.3 Titles

Readers and exports of the primary keep seeing the project's title, so a one-manuscript
project's export and beta JSON are byte-identical. Any other manuscript is presented under
its own title, with the project's description and cover. `set_book_meta`
(`native.rs:589`) renames the primary manuscript with the project **only while their titles
were equal**: a one-manuscript project behaves as now, and renaming *Short fiction* no
longer renames *Lantern Moths*. A manuscript is renamed from its binder row (exists).

### 2.4 Typography

Per manuscript, as `ManuscriptMeta.font_settings_json` already allows. The Typography pane
edits the open manuscript's; `MetaEdit` gains `manuscript: Option<NodeId>` (none = the
primary, for older clients' REST `PUT`). The chapter editor, Preview, export and beta take
the typography of the manuscript the text is in; a note uses the primary's (as now).
`Book.font_settings` stays the primary's.

### 2.5 Beta links

- `BetaLink` gains `manuscript_id: String` (rhypedb, `schema.rhype:62`; empty = the
  primary, which is every existing link). `CreateBetaLinkRequest` takes it; the Beta
  readers pane creates links for the open manuscript and lists every link with its
  manuscript's name when there are several.
- A live link reads its manuscript (§2.2); a new pin freezes that manuscript
  (`ReaderBook.title` per §2.3). Existing frozen copies are untouched.
- `max_chapter_index` keeps its meaning, within the link's manuscript. (Since then a link can stop at a chosen chapter
  or scene instead: `crates/plotweb-server/src/beta_limits.rs`.)
- Reader feedback stays keyed by section id, so a scene moved to another manuscript keeps
  its threads in the author's rail; the link's reader simply no longer reaches it (Q4). A
  reader posting on a section outside the link's manuscript is refused (today's limit
  check, `routes/beta.rs:837`, extended to "and in this manuscript").
- A link whose manuscript is in the trash answers like a deactivated link; pinned links
  keep serving their frozen copy (Q9).

### 2.6 Export and import

Export takes `manuscript` (§2.2): its included sections, its page rules, its title (§2.3);
the dialog offers that manuscript's top-level sections only (`export_choices` filtered by
`manuscript_of`). The filename is the manuscript's title. Import takes a target (Q1):
`native::add_chapter` gains a root argument (`add_chapter_to(p, root, id, title)`), the
chapters taking the top level's role from *that* manuscript's stack; or, for a new
manuscript, the server makes the root first in the same change (§3.1's op), titled from
the file name.

### 2.7 Version history

History becomes **per manuscript**, as the mockup's §5 places snapshots:

- `Checkpoint` gains `manuscript_id` (rhypedb, `schema.rhype:169`; empty = the primary).
  Snapshot v2 already records its `root`. The debounce, the boot catch-up and the
  "unchanged" test run per live manuscript, so an edit in *Tidewater* records a
  *Tidewater* checkpoint and nothing for *The Salt Road*.
- `GET …/history?manuscript=` lists one manuscript's; restore calls
  `restore_manuscript(p, root, …)` (`restore.rs:76`), which already takes the root.
- A restore that takes back a node now in **another manuscript** does so (a version is a
  version), keeps that node's current text aside as today, and says so in the result:
  "Also took back *Low water* from *Tidewater*." Both manuscripts record their
  checkpoints around it (the other's `BeforeRestore` too), so either can be undone.
- A trashed manuscript's history stays and is shown in its trash row's menu
  (**History…**), read-only until restored.
- A duplicate starts its own history with a baseline checkpoint (§4).

*As built (P9b).* A new row names its manuscript's root; an empty `manuscript_id` (every
row from before P9b) is the **stored** primary's, as for beta links. The queue stays keyed
by book (a write does not say which manuscript it touched): once the book is due, its
structure is read once and each live manuscript that changed since its own last
checkpoint is recorded, so the debounce's timing is the book's and the "unchanged" test
the manuscript's. The boot pass does the same per book (`BootSummary.manuscripts`). Every
history route takes `?manuscript=` (list, `history-start`, chapters, chapter, aside, diff,
restore): absent is the primary (stored while live, else the first live one), unchanged
output; an id that is not a manuscript of the book, live or trashed, is a 404; a
checkpoint of another manuscript is "version not found"; the git archive belongs to the
stored primary only. Restoring onto a trashed manuscript is a 409 with
`checkpoint::MANUSCRIPT_NOT_LIVE`. The restore reply adds `taken_back: [{node, title,
from_manuscript, from_manuscript_title}]` when it took nodes back (absent otherwise, so
`{"ok": true}` is unchanged); the other manuscript's checkpoint after it is labelled
"Restoring “The Salt Road” took back “Low water”". Undo from the other manuscript's
history moves the node back there; undo from the restored manuscript's history leaves the
manuscript as it was and moves the node to the trash (as for any node a version does not
hold), its text kept.

*Review round 1 (P9b).* A snapshot's title is the project's only for the **stored**
primary, so trashing or restoring the primary records nothing in another manuscript. A
manuscript deleted inside the debounce records one last checkpoint while in the trash
(`Snapshot::in_trash`), then nothing until restored. A row listed under one manuscript
whose snapshot names another root (what an `allow_schema_shrink` rollback leaves) is a 409
on read, diff and restore. A taken-back node comes alone: its children the version does
not hold go to the notes root, named in `taken_back[].moved_to_notes` and in the other
manuscript's label ("… took back “Inland” (“Gulls” moved to the notes)"). A partial
restore's reply carries `taken_back` too. An unreadable project is a 500 on every history
route that names a manuscript. The boot line counts manuscripts (`baselines`, `recorded`,
`unchanged`) apart from books with no structure yet.

*Review round 2 (P9b).* The trash marker follows the manuscript both ways: once deleted it
records one checkpoint (its last edits, else "Moved to the trash"; row kind `trash`), and
once restored one more ("Restored from the trash"), so a second trashing is caught like
the first. A marked trashed manuscript is skipped by its row alone (no snapshot load, not
counted at boot). With no manuscript named, an unreadable project reads the book's own
id's history (as before P9b), logged.

### 2.8 The author's agent (MCP)

Q8 decides naming. The recommended shape:

- **New** `list_projects`: each project with its manuscripts (`id`, `title`,
  `word_count`, `section_count`) and `note_count`. **New** `manuscript_outline
  {book_id, manuscript_id?}`: `book_outline`'s chapters part for one manuscript (cards
  included), without the notes tree.
- `read_chapter`, `search_manuscript`, `manuscript_stats`, `add_review_comment` take an
  optional `manuscript_id`; `read_chapter` and `add_review_comment` find a section in any
  manuscript by its id (§2.2). Search without one searches every manuscript and says which
  each hit is in.
- `list_books` and `book_outline` stay, answering as today (the primary), described as
  the older names. `tests/mcp.rs`'s `EXPECTED_TOOLS` gains the two new ones (a product
  decision recorded there); `agent_may` is unchanged: "nothing inside a manuscript" covers
  every manuscript, and the agent still cannot create a manuscript, move a node across the
  boundary or duplicate.

### 2.9 Card, dashboard and stats

`ManuscriptSummary` gains `chapter_count` (counted with that manuscript's own stack, which
also fixes `books.rs:897`). The card keeps P6's shape (Q7). The manuscript view shows the
open manuscript's words, role counts and pages; its words stop summing every manuscript
(`binder_model.rs:221` becomes per root).

### 2.10 Find

Q10 decides the scopes. Whatever is chosen, every scope searches text it actually has:
the client fetches `/sections?manuscript=all` at book load, so `store.chapters` carries
every manuscript's section text, each row filtered by `binder_model::manuscript_of` when a
scope narrows. **Replace all** walks exactly the scope that **Find** searched (today it can
change text Find never showed).

---

## 3. Making, deleting and moving manuscripts

### 3.1 New manuscript

- **Where:** a **+** on each manuscript's own header in the binder (the binder's single
  "Manuscript" header becomes one header per manuscript once there are two; with one it
  looks exactly as now), and **New manuscript** under the binder's tools. The dialog asks
  for a title and shows the level stack it will get, editable there.
- **Its settings:** copied from the manuscript the author is in (level stack, numbering,
  page level, scene titles, typography), so a second novel in a series starts like the
  first; the stack is changed in the dialog for a novella or a story. No front matter, no
  cover of its own.
- **The op:** `binder::create_manuscript(p, id, title, meta)` →
  `Project::create_manuscript` at the end of `~manuscripts`, one change, no body (front
  matter is the root's body, written later as now). Client-side, like every binder write;
  it syncs as `project:`. `check_push` already accepts it; P9d adds one rule: a fresh
  manuscript root's `manuscripts.{id}` entry must hold a readable level stack.
- After creation the new manuscript is the open one (§5.1), its view in front.

### 3.2 Delete and restore

The root row's menu gains **Delete manuscript** (today hidden, `binder.rs:629`). A confirm
names what goes with it: "*Tidewater* (6,910 words, 14 scenes) moves to the trash with
everything in it. Its 2 beta links stop working until you restore it; feedback is kept."
(Q9.) It is `binder::delete`: one trash loc with its `took`; nothing removed; restorable
from the trash with **Restore** (`Project::restore` puts it back in its old place). The last
manuscript can be deleted: the project shows "No manuscript yet" (P6's card state) and the
binder's empty Manuscript header with its **+**.

### 3.3 Order

Not reorderable in P9: manuscripts list in the order they were made (the primary first,
unless it was deleted). Reordering needs a root move that `validate_move` refuses today, a
change to frozen semantics for a cosmetic gain; deferred (§9).

### 3.4 Moving nodes between manuscripts

Already built: a drag onto another manuscript's row or into its tree, or **Move to…**,
which lists every manuscript. P9 adds only what the author is told and what follows from
it (Q4):

- The toast for an included node moved from one manuscript into another, now silent
  (`binder_model.rs:941`): "Moved to *Tidewater*: counted there now. *The Salt Road*'s beta
  readers won't see it; *Tidewater*'s will." The words carried are counted.
- Roles are never re-roled (decision 3): a *Chapter* moved into a manuscript whose stack is
  `Story` keeps *Chapter* and shows P7's "beyond the stack" badge; a role-less node takes
  the target's role for its depth (exists).
- Numbering and pages follow the target's settings; cards, POV chips and "Appears in"
  follow the node (they are by node id).
- Feedback follows the scene (keyed by node id); readers are per manuscript (§2.5).
- History: both manuscripts record a checkpoint at the next debounce (§2.7).

### 3.5 As built (P9d)

- **New manuscript** is in the tools strip under the binder (`#tool-new-manuscript`), in
  every manuscript root row's ⋯ menu, and on the empty section header's **+** once no
  manuscript is left. The **+** on each manuscript's own header stays P9c's "New chapter
  in *title*": it was built and specced that way in P9c, and a header + that made a
  manuscript beside a + that makes a chapter would be two identical icons doing different
  things. The dialog (`pages/book/manuscripts.rs`, a `Sheet`, so a bottom sheet under
  768px) asks for a title and the level stack (prefilled with the open manuscript's; any
  separator `parse_stack` reads); everything else is the open manuscript's
  (`binder_model::new_manuscript_meta`; a page level the new stack does not name falls
  back to the default). `binder::create_manuscript` trims the stack, drops blanks and
  duplicates and refuses an empty one (`NO_LEVELS`, shared with `set_levels`); the new
  manuscript is opened once the binder shows it (`manuscripts::open_when_live`; what
  is open is flushed first, and the open is dropped if the author has left the pane or
  the page meanwhile: never a late jump).
- `check_push` refuses a fresh manuscript root whose `manuscripts.{id}.levels` does not
  read as at least one non-blank name (`PushRefusal::ManuscriptSettings`). A device that
  deletes a manuscript writes only locs and `took`; restoring one writes its loc and, as
  any restore does, the roles `give_roles` gives the role-less nodes it brings back into
  the manuscript: both accepted as any delete and restore.
- **Delete manuscript…** (root row menu, `binder::delete`, which now accepts a live
  manuscript root) asks first (`binder_model::delete_manuscript_text`: words, role
  counts in stack order, live links "stop working until you restore it", pinned links
  "keep showing that version", "Feedback is kept."; links are the active ones naming the
  root, or naming none while it is the **stored** primary), then deletes with the usual
  toast and Undo. The trash row of a manuscript has **History** (its versions, read-only:
  the Restore buttons are hidden and the pane says so, the server refusing with 409 in
  any case) and **Restore**. With no manuscript left the binder says "No manuscript yet."
  and the view offers New manuscript and Import.
- A live link to a manuscript in the trash answers 403 `plotweb_common::MANUSCRIPT_PAUSED`;
  the reader shows "The author has taken this manuscript down for now…" at opening and
  if a page fetch meets it mid-read (`pages::reader::beta_error_text`). Restoring the
  manuscript brings the link back as it was.
- **Import** (Q1 (c)): the sheet offers "Into *title*" for each live manuscript and "As a
  new manuscript", starting on the open one (on "As a new manuscript" only when the
  binder is built and lists none: `binder_model::import_default`). A new manuscript is made **by the server**
  (`?new_manuscript=true&like={root}`, `routes::import::Destination::New`): the root and
  its chapters in one project change, titled from the file name
  (`title_from_filename`), settings copied from `like` (else the primary's), bodies
  removed if the change is refused. Server-side because the server must hold the
  manuscript before it can import into it: a root made on the device would need a
  project push round trip (and a connection) before the upload could name it. Refused
  with 409 for a book without its binder (and when the change itself refuses the new
  root, bodies removed), 404 for a `like` that names no live manuscript of the book
  (nothing written), and 400 when `manuscript=` is named too; the
  reply is `{"manuscript": {id, title}, "chapters": [...]}` (into a manuscript it is
  still the chapter list).

---

## 4. Duplicate as draft

**Draft 2 from this manuscript**, decision 1's way to reuse text: one node, one home, so
reuse is a copy.

### 4.1 What is copied

Q2 decides the scope. Recommended: the manuscript's **whole subtree as it stands**: every
live node under the root, included or not (excluded scenes, chapter-local notes, the
dashed "Alt opening"), in the same shape, with:

- title, role, `numbered`, `excluded`, collapsed state;
- the **scene card** (status, POV, setting, cast, when, synopsis): POV, setting and cast
  are note ids, and notes are project-wide, so the copy points at the same *Ines Varga*,
  and her "Appears in" lists both drafts; a dated copy sits on the timeline in its own
  manuscript's row;
- the root's settings (level stack, numbering, page level, scene titles, typography) and
  the root's own body (front matter);
- each body's **current text**, as the server holds it.

Not copied: the trash, scenes cut to the notes (they are notes now, and stay shared),
`links` (rebuilt from bodies by the relink), feedback, beta links, history (Q3).

### 4.2 New bodies, new lineage, made by the server

A copy is new text with its own future, so every copied body is a **new document**, named
after its new node by the binder's rules (`chapter:` under the root, `node:` deeper; never
`note:`), created from the source's current content with a fresh lineage id
(`docs/one-writer-and-lineage.md` §4.1): no shared CRDT history, so the two drafts can
never merge into each other by accident.

It runs on the server, as import does (`import_canonical`, `routes/import.rs:223`), because only the server is
sure to hold every body of the manuscript: `POST /api/books/{id}/manuscripts/{root}/duplicate
{title}` reads the source subtree under the project lock, writes every new body with
`apply_cutover_body` (claimed for this book), then makes the root and the nodes in **one**
native change (`projects::edit_native`, top down, `create_at` with the copied fields). If
the structure write is refused, the bodies it wrote are removed (import's rule) and nothing
is left behind. The client then fetches the project as it does after an import.

Because it copies what the server has, the dialog waits until this device has nothing
unsent for the book ("Sending this device's last changes first…"), and it needs a
connection (offline: "Duplicating needs a connection", as import). A large manuscript is
seconds of work; the dialog shows progress and the route is single-flight per book.

### 4.3 Lineage record

Provenance only (decision 3): the copied root carries `source: {"manuscript": <root>,
"at": <UTC>}` and every copied node `source: <node it was copied from>`, written once by
the server and never read by any behaviour. The manuscript view says "Copied from *The Salt
Road* on 16 December 2026". Readers ignore unknown keys and writers never remove them (P8
§2.1), so older builds keep them; `check_push` refuses a client writing `source` on a node
it did not create in the same push. A device can still push a *new* node carrying a
made-up `source`; that is harmless (it changes only the next draft's number and the
"Copied from" line).

### 4.4 Name

The dialog suggests "*The Salt Road* — draft 2" (2 = one more than the copies already made
from that source, counted from `source`), editable. The copy is placed straight after its
source's last copy, or at the end (§3.3: order is creation order, so "at the end").

### 4.5 As built (P9e)

- **The route** is `routes/manuscripts.rs` (`POST /api/books/{id}/manuscripts/{root}/duplicate
  {title?, id?}`; an absent or blank title takes the suggestion). It answers 201
  `{"manuscript": {"id", "title"}, "source": {"manuscript", "at"}}`. **Idempotent by
  id**: the client mints the new root's id (`id`) when the sheet opens and sends it with
  every attempt; asked again with an id that is already a manuscript whose `source`
  names this one (the first answer was lost), it answers **200** with that copy and
  makes nothing, or **409** (`COPY_IN_THE_TRASH`) if that copy has since been trashed.
  An id used for anything else is **409** (`ID_IN_USE`), as is a new body name some
  document already has (nothing written over); the client then mints a new id and asks
  the author to press again. An id that is not a node id is 400; no id, and the server
  mints one. An unknown `root`,
  or a node that is not a manuscript root, is **404**; a manuscript in the trash is
  **409** (`IN_THE_TRASH`, "restore it first": it exists, so it is not a 404); a book
  without its binder is 409 (`import::NO_NEW_MANUSCRIPT`, as an import as a new
  manuscript); a second copy of the same book while one runs is 409
  (`DUPLICATE_RUNNING`, single-flight per book in the process); a body that cannot be
  read or written is 500, nothing made. It is a session REST write under
  `/api/books/{id}`, so `client_gate::rest_gate` holds an old build (426).
- **Under the project lock** (`projects::decide`, then `Decision::scope`): plan on the
  stored project (`plotweb_crdt::project::duplicate::plan`), read every source body
  (`read_canonical_body`: another book's or a never-written body copies as empty text,
  an unreadable one refuses the whole copy), write every new body
  (`write_copy_body`: a name some document or owner record already has is refused
  first; then the name is recorded for removal *before* it is claimed and written, so a
  write that fails half way is removed too; created from the text alone, a fresh yrs
  document and a fresh lineage, manifest type `chapter` as every body's, claimed for
  this book; it does not mark the checkpoint debounce), then
  `duplicate::duplicate` in one `projects::edit_native` change. The change checks the
  source again against the plan (`SOURCE_MOVED`), so it never copies half of something
  that moved. A refusal, an error, or a change that wrote nothing removes every body
  written (`discard_body`, owner records released). Then `claim_book_bodies`, the lock is
  let go, and `checkpoint::record_baseline` records the draft's first checkpoint
  ("Copied from “*title*”", kind `baseline`, `Trigger::Copied`). The book's history lock
  is taken first (`checkpoint::hold_history`, before the decision, as a restore takes
  them) and held until then, so the debounce the structure write marks cannot record
  the draft as an "edit" before its baseline.
- **A crash** between the body writes and the structure change leaves claimed bodies
  that no structure names. Harmless: nothing names or reads them and no surface counts
  them. A retry with the same id gets fresh ids for every node, so it collides only on
  the root's own front matter (`node:{root}`, when the source root has a body): 409
  `ID_IN_USE`, and the client asks again with a new id. Otherwise the retry makes the
  copy and the orphans stay.
- **Body names**: `chapter:{id}` at depth 1, `node:{id}` deeper and for the root's own
  front matter (`node:{root}`); a node with no body gets none.
- **What is remapped**: a card's POV, setting or cast, a `relative` time's note and an
  `event_parent` that name a node *inside* the copied manuscript name its copy (the
  root's own facets too); anything
  else (a project note such as *Ines Varga*) is the same node. `synopsis_also` (a
  conflict's losing synopses) is not copied. `links` is not copied; for the nodes the
  note editor writes (`native::edits_as_note`) it is derived again from the copied text,
  as a device's save would, and `native::apply` relinks.
- **`source` on the wire**: `NodeRecord.source: Option<String>`, the JSON
  `{"manuscript","at"}` on a root (`ManuscriptSource`, read only on `Kind::Manuscript`)
  and the plain node id on a copied node (`NodeRecord::copied_from`). `write_fields`
  writes it only when writing a new node; `set_fields` refuses a change
  (`ProjectError::FixedField("source")`); `check_push` refuses a push that changes,
  adds or removes it on a node the server already had (`PushRefusal::SourceWritten`),
  and lets a node new in the push carry one (a copy the server made, merged onto
  another history). A device can forge one on a node it creates; that is harmless, as
  it changes only the next draft's number and the "Copied from" line.
- **Numbering** (`tree::draft_number`): two more than the number of manuscripts,
  trashed ones included, whose `source` names this one (the original is draft 1); a number whose title "*base* —
  draft *n*" a manuscript already has is skipped, and a source already called
  "… — draft *n*" is numbered from its base title.
- **The client** (`pages/book/duplicate.rs`): **Draft *n* from this manuscript…** in
  every manuscript root row's ⋯ menu (only there). Its sheet has the suggested title and
  **Make the copy**. Then: flush what is open; refuse at once when the browser says it
  is offline (`platform::is_offline`; natively there is no such signal, and the request
  itself fails with no answer, below) or the book is held; otherwise send this device's
  unsent work **in that manuscript** (`project:{id}` and every body the manuscript
  names, `binder_model::manuscript_docs`): what this tab holds unsent
  (`sync::unsent_among`) and what the device's store marks unsent
  (`sync::stored_unsent_among`: another tab's work, markers not yet loaded; taken into
  this tab's set as a load takes them, so they are sent), through `sync::send_now`
  every 2 s (so a backoff does not outlast the wait). It looks again every 250 ms and
  asks the server only once none is left. It refuses at once, naming the chapters, when
  some of that work will not be sent this session (`sync::stuck`: delivery given up,
  "reload PlotWeb", or a sign-in wanted), and gives up after 30 s naming what is still
  unsent (`binder_model::dup_wait`, `unsent_names`). A request with no answer (status 0)
  says the copy *may* have been made ("check the binder"); pressing **Make the copy**
  again sends the same id, so it answers with that copy rather than make another. On
  `ID_IN_USE` or `COPY_IN_THE_TRASH` the sheet mints a new id and says so: pressing
  again makes a new copy. The work of other manuscripts and notes does not hold it
  up: the server copies only this manuscript. On success it fetches the project
  (`pull_soon`) and the word counts, and opens the draft by `open_when_live`.
- **The manuscript view** says "Copied from *title* on 16 December 2026"
  (`binder_model::copied_from_text`; the source's title as it is now, "another
  manuscript" once it is gone; the date where the reader is, `platform::local_date`:
  the browser's time zone, natively `localtime_r` on Unix, else the UTC date).

---

## 5. The client

### 5.1 The open manuscript

`BookState.manuscript: Signal<Option<String>>`, the manuscript the author is working in:

- set when the author opens a manuscript row, a scene inside one, or its band on the
  timeline (`MsRow::opens` true for every row);
- remembered per device per project (`localStorage["plotweb_open_ms/{book}"]`; on desktop
  the same key in the local store), and used when the project next opens (Q6);
- `None` or a manuscript no longer live reads as the primary, else the first.

`BookPane::Chapters` shows the open manuscript's view; only its row is highlighted
(`store_root` compares with it). Opening a note leaves it as it was.

### 5.2 What follows it

The manuscript view (title, words, roles, stack, numbering, pages, outline), its Import and
Export buttons, Preview (`/reader?manuscript=`), the Beta readers pane, Typography, History,
the scene editor's typography, the sidebar total, and Find's "This manuscript" scope. The
binder's per-manuscript headers carry their own **+**. Everything else (notes, calendar,
timeline, trash, project settings, token scope) is project-wide and unchanged.

### 5.3 What does not change

A one-manuscript project: the binder header reads "Manuscript" as now, the view, words,
export, Preview, beta pane and history show the same things, and no request carries
`manuscript=` unless there are several (so the wire is unchanged too). The e2e suite runs
unchanged; the parity tests (§7) pin it.

### 5.4 As built (P9c)

- `plotweb-web/src/pages/book/open_ms.rs` holds the rule: `current` (the open one,
  resolved by `BinderView::open_manuscript`: asked for while live, else the primary, else
  the first), `param` (the same, but `None` unless there are several: every request goes
  through it, so a one-manuscript project's wire is unchanged), `follow` (opening a scene,
  from the binder, the timeline, Find, Appears in or anywhere else, goes through
  `do_switch_chapter`, which follows its manuscript; a note is in none and leaves it).
- `BinderView` gained `included` (bodies **per root**; the old all-manuscripts list is
  gone), `primary`, `stored_primary`, `manuscript_of` and `headers()`. The binder keeps
  one `.brows` for the manuscripts (specs and the drop code index it): the first header
  is the section header as before, each later manuscript's header (`.bsec.bsec-ms`, label
  "Manuscript", its own **+** titled "New chapter in *title*") sits among the rows.
- Preview is `/preview/{book}/{manuscript}` (`Route::ReaderPreview(book, Some(ms))`); the
  path without a manuscript is the primary's, as before.
- Find: with one manuscript the scopes stay "This chapter" / "Whole book" and the footer
  "Replace all in book"; with several, "This chapter" / "This manuscript" / "All
  manuscripts" (`find_all_manuscripts`), "Replace all in manuscript" / "in every
  manuscript", and the confirm names the manuscript. `store.chapters` carries every
  manuscript's text: `/sections?manuscript=all` at the page's load when the book lists
  several, or once when a second manuscript first appears in the binder (from another
  device). Replace all walks `find_results`, i.e. exactly what Find listed.
- Typography: the primary's stays the book's (`Book.font_settings`, `MetaEdit` with no
  manuscript, as before); another's is written with `MetaEdit.manuscript` and read from
  the project's `ManuscriptMeta`. The editor's fonts are those of the manuscript the open
  scene is in (a note: the primary's; the view: the open manuscript's).
- The Beta readers pane says which manuscript a new link reads, and each link's
  manuscript (a link with none: the stored primary's) once there are several.
- History names its manuscript on every request (list, start, preview, aside, diff,
  restore) and says "Versions of *title*"; a restore re-reads every manuscript's sections
  and shows P9b's `taken_back` as a toast ("Also took back …").
- The open manuscript is remembered under `plotweb_open_ms/{book}` (localStorage on web;
  the local store on desktop, read asynchronously as the page opens). The key is per
  project, not per account (two accounts on one device share where each project reopens).
  Only a live manuscript's root is ever made the open one (`open_ms::open` ignores an
  empty id, a node or a trashed manuscript); "Set the levels" opens the stack of the
  manuscript the open scene is in.
- Review round 1: the page loads **every** manuscript's fonts as one set
  (`fonts::families`, `open_ms::all_fonts`), so a scene shows in its manuscript's fonts
  and opening Typography never unloads another's; the Typography pane writes to the
  manuscript it was opened for (`typography_of`) and refuses, with a notice, once that one
  is no longer live; History drops an answer for a manuscript it no longer shows; a
  restore stopped partway still shows its `taken_back`; the cross-manuscript move toast
  says "Live links to *The Salt Road* no longer show it; live links to *Tidewater* do, up
  to their limit" (a pinned link keeps its copy); with the binder filter on, every
  manuscript's rows stay under its own header, which stays when nothing in it matches;
  `/preview/{book}/{ms}/…` previews `{ms}`.

---

## 6. Schema and the gate

`CLIENT_SCHEMA` becomes **6** (`MANUSCRIPTS_SCHEMA`) in P9c, the slice whose client handles
a second manuscript everywhere. A P8 build (schema 5) loses nothing in a several-manuscript
project (its writes are the same tree operations), but its manuscript view, export list,
Find, Preview, beta pane, typography and history all silently mean the first manuscript.
So, unlike P8's "nothing requires it":

- a project with **two or more live manuscripts** requires schema 6 (sync and REST writes,
  `client_gate::required_schema`), computed once per write of the project as flatness is
  for the binder (`sync::project_writes`, `sync.rs:422`), cached per process;
- every other book keeps requiring 4, so no one-manuscript project locks anybody out;
- Settings → Devices shows schema-5 devices as "needs update" from P9c's release.

As built: the schema-6 rule is for books **with their binder on** (every book since P7d);
a project-backed book without its binder (shown read-only) keeps requiring 2. Whether a
project has several live manuscripts is P9a's per-write cache
(`beta_frozen::book_manuscripts_checked`); an unreadable project keeps the last answer
(one manuscript when there is none), and is logged.

No manuscript can be made by a user before P9d, so the gate first matters there; it is
built in P9c so it is in place first.

**Rollback is one-way from P9a.** P9a adds `BetaLink.manuscript_id` to rhypedb, and a
build from before it refuses to open a store that has the field (`allow_schema_shrink`),
so it does not boot; P9b's `Checkpoint.manuscript_id` repeats this. Rolling back means
restoring the rhypedb backup taken before the release, or shipping a build that opens
with shrink allowed (which drops the fields and what they held). DEPLOY.md, "Rolling back
past a schema change".

---

## 7. Slicing

Each slice is one PR and deploys on its own; nothing an author can see changes until P9d,
so P9a–P9c may go out in one release. Tests as P7 and P8 ran them: `cargo test` in both
suite modes (default and `PLOTWEB_TEST_PROJECTS=1`) at low priority (`nice -n 19 ionice
-c3`, one heavy run at a time), e2e in the default mode and `npm run test:flips`, a desktop
smoke through rinch MCP for every slice with UI.

**P9a: the server reads per manuscript (dark).** `ManuscriptView::of_project_manuscript`;
`crate::manuscript` and its callers take a manuscript (§2.2); `?manuscript=` on sections,
reader, pages, export, import; `Part::limit` per manuscript; titles (§2.3) and the rename
rule; typography per manuscript (`MetaEdit.manuscript`); `BetaLink.manuscript_id` and the
beta routes (§2.5); `ManuscriptSummary.chapter_count`; MCP's two new tools and
`manuscript_id` params (Q8). *The author sees:* nothing (the agent can see every
manuscript). *Tests:*
- parity, `tests/tree_surfaces.rs` and `project_cards.rs`: with no parameter, export bytes,
  reader pages, beta JSON, sections, cards and every MCP answer are unchanged for flat and
  nested one-manuscript books, both modes;
- new `tests/manuscripts.rs`: a project with *The Salt Road* and *Tidewater*: each
  surface with `?manuscript=` reads only that one (export, Preview pages, sections,
  import's target and roles from its stack); an unknown or trashed id is 404; a live beta
  link on *Tidewater* reads it, a pinned one freezes it under its own title; a reader
  cannot post on *The Salt Road* through it; its limit counts *Tidewater*'s chapters; the
  project rename rule both ways; typography per manuscript;
- `tests/mcp.rs`: the new tool list; `list_projects`; `manuscript_outline` per manuscript;
  `read_chapter` and `add_review_comment` on a *Tidewater* scene; `search_manuscript`
  across both, naming each hit's manuscript; `agent_may` refusing a create or move inside
  *Tidewater*.

**P9b: history per manuscript (dark).** `Checkpoint.manuscript_id`; capture, debounce and
the boot catch-up per live manuscript; `?manuscript=` on the history routes; restore by
root; the cross-manuscript take-back reported (§2.7). *The author sees:* nothing (one
manuscript: the same checkpoints). *Tests:* `tests/checkpoint_history.rs`: a flat book
records exactly the checkpoints it did (both modes); an edit in *Tidewater* records only
its checkpoint; restoring a *Tidewater* version leaves *The Salt Road* alone; restoring a
*Salt Road* version that holds a scene now in *Tidewater* takes it back, keeps its text
aside, reports it, and both histories can undo it; a trashed manuscript's history lists.

**P9c: the client follows the open manuscript.** `BookState.manuscript` (§5.1) and every
surface of §5.2; one binder header per manuscript; the manuscript row opens its own view;
the words fix; Find reads `/sections?manuscript=all` and its scopes (Q10), Replace all
over the same scope; export choices per manuscript; the move toast across manuscripts;
every timeline band opens; Beta readers and Typography and History per manuscript;
`CLIENT_SCHEMA` 6 and the gate (§6); Q6's opening rule. *The author sees:* nothing in a
one-manuscript project. *Tests:*
- host: `binder_model` (headers, words per root, export choices, the move message across
  manuscripts), `timeline_layout` (every band opens);
- e2e `manuscripts.spec.ts`, with `secondManuscript`: open each manuscript's view, its
  words, Export only its chapters (the download holds them), Preview its pages, create a
  beta link on it and read it as the reader, change its typography and see the first
  unchanged, its History, Find in "This manuscript" and in all, Replace all touching only
  what Find showed, reopen the project into the last manuscript; a schema-5 client is held
  on that book and not on a one-manuscript one;
- the whole existing e2e suite unchanged (one-manuscript parity);
- desktop: open the second manuscript's view and a scene in it through rinch MCP.

**P9d: making and deleting manuscripts.** New manuscript (§3.1: binder **+**, tools entry,
the dialog with its settings), `binder::create_manuscript`, the `check_push` rule; Delete
manuscript with its confirm and the trash row's Restore and History (§3.2, Q9); import as a
new manuscript or into a chosen one (Q1); the card's total if Q7 wants one. *The author
sees:* several manuscripts. *Tests:* `binder::tests` (create, delete, restore, the primary
falling back and coming back); property test (`project_props.rs`): manuscripts created,
deleted and restored on several replicas among moves converge, nodes moved into a
manuscript trashed concurrently are recovered (P1's rule); e2e `manuscripts-make.spec.ts`
(make *Tidewater* with Chapter › Scene, write in it on two devices, delete it while a beta
link reads it, the reader's notice, restore it, the link reads again; import a file as a
new manuscript and into an existing one); phone widths 390/360 (headers, the dialog as a
sheet).

**P9e: duplicate as draft.** The route (§4.2), `source` (§4.3) and its `check_push` rule,
the dialog with the wait for unsent work, the view's "Copied from"; the new manuscript's
baseline checkpoint. *The author sees:* **Draft 2 from this manuscript**. *Tests:*
`tests/manuscripts.rs`: every node and field of Q2's scope copied, bodies new documents
with the source's text and a new lineage, owned by this book, `source` recorded; the
source untouched byte for byte; a refused structure write leaves no bodies; feedback,
links and history stay with the source; e2e `duplicate.spec.ts` (duplicate, edit the copy,
the original unchanged, both listed under *Ines Varga*'s "Appears in", both on the
timeline; offline refusal; an unsent edit is sent before the copy is made).

The order is the dependency order and the rule of the brief: the server reads per
manuscript (a, b) before the client asks (c), and every surface handles a second
manuscript (c) before a user can make one (d).

---

## 8. Risks and how each is tested

- **A one-manuscript project changing.** Every new parameter is optional and absent from
  a one-manuscript client's requests; P9a's parity tests pin export bytes, reader pages,
  beta JSON, cards and MCP answers in both suite modes, and the e2e suite runs unchanged.
- **The wrong manuscript served.** An unknown or trashed id is a 404, never the primary
  (§2.2); tests in P9a for each route.
- **A second manuscript without history.** P9b lands before anyone can make one; its test
  proves an edit in only the second records a checkpoint.
- **Readers seeing the wrong book.** A link carries its manuscript from creation; every
  existing link is the primary's (empty field), which is what it reads today: the
  **stored** primary only, never the first-live fallback, so trashing the primary pauses
  those links rather than moving them. Reader sockets hear only their manuscript's
  channel.
- **Rollback.** One-way from P9a (rhypedb schema, §6); DEPLOY.md says what it takes.
- **Duplicate leaving orphans or mixing lineages.** Bodies first, structure in one change,
  bodies removed on refusal (import's tested rule); new documents only; the property that
  the source is untouched is tested byte for byte.
- **Old devices.** The schema-6 gate holds a P8 build on a several-manuscript project
  only (§6), with its work kept locally (the P0 hold).
- **The primary moving under legacy surfaces when it is deleted.** Documented and tested
  (P9d); every P9 surface names its manuscript, so only scripts and older clients see it.

---

## 9. Deferred

- **Reordering manuscripts** (a root move under `~manuscripts`; `validate_move` refuses it
  today). Creation order until an author asks.
- **The merged editor** (P7 decision 2): chapter and note editors stay separate.
- **Panes and follow mode** (P10): one manuscript open at a time in the main pane; two
  drafts side by side waits for panes.
- **Word targets** per manuscript (the mockup's §5 lists them; nothing exists to carry).
- **A manuscript's own cover and description**; an omnibus export of several manuscripts;
  a beta link covering several.
- **Notes in Find** (if Q10 leaves them out) and project-wide stats beyond the card.
- **Transclusion** ("include" nodes pointing at another manuscript's node): rejected for
  now by decision 1, possible later as an explicit node kind.

---

## 10. Questions for the author (decided 2026-12-17: every recommendation accepted)

**Q1. Importing a file.**
- (a) **Into a manuscript you choose**, added at its end (the plan's wording).
- (b) **As a new manuscript**, named from the file (the mockup's wording).
- (c) **Both**: the import dialog asks "Into *The Salt Road* / Into *Tidewater* / As a new
  manuscript", starting on the manuscript whose view it was opened from.

*Recommendation: (c).* Adding found chapters to a book in progress and bringing in a whole
finished story are both common, and both are one choice in the same dialog.

**Q2. What "Draft 2 from this manuscript" copies.**
- (a) **What readers see**: included scenes only.
- (b) **The manuscript as it stands**: everything inside it, excluded scenes and the
  notes filed beside chapters included, with their scene cards and the manuscript's
  settings and front matter. Not the trash, not scenes already cut to the notes.
- (c) (b), plus the scenes cut from it into the notes.

*Recommendation: (b).* A draft is where you are, parked alternatives and chapter notes
included; (a) would silently drop work you kept on purpose. (c) cannot be done reliably:
nothing records which manuscript a cut scene came from, and cut scenes are shared notes.

**Q3. What comes along with a draft.**
- (a) **Nothing but the text and its shape**: feedback, beta links and version history
  stay with the original; the draft starts its own history and says "Copied from *The Salt
  Road* on …".
- (b) (a), plus **unresolved feedback** copied onto the matching scenes of the draft.
- (c) (a), and the original's **beta links move** to the draft.

*Recommendation: (a).* Feedback was given on the original's words; copying it makes two
threads that drift apart, and moving readers to a draft they never agreed to read
surprises them. The original keeps everything and can be read next to the draft.

**Q4. Moving a scene to another manuscript.** (Both drag and **Move to…** work already.)
- (a) **Move freely**: its feedback goes with it, it keeps its role, and a message says
  "counted in *Tidewater* now; *The Salt Road*'s beta readers won't see it".
- (b) (a), but **ask first** when the scene has unresolved feedback or a live beta link
  reads it.
- (c) **No moves between manuscripts**; copy instead.

*Recommendation: (a).* It is how cutting a scene already behaves (P7), the message says what
changed, and Undo puts it back. (b) adds a dialog to an action the author does often while
restructuring; (c) would make every reorganisation a duplicate.

**Q5. Is one manuscript "the main one"?** Older devices, scripts and an agent that names no
manuscript need a default.
- (a) **Invisible**: the project's first manuscript (the one it had before P9) is the
  default; nothing in the app shows it; if it is deleted the next one stands in until it is
  restored.
- (b) **Visible**: a "Main" mark in the binder and **Make main** in a manuscript's menu.

*Recommendation: (a).* Nothing the author uses after P9 depends on it: every surface works
on the manuscript you are in. A choice with no visible effect is clutter.

**Q6. What a project with several manuscripts opens into.**
- (a) **Where you left it on this device**: the last manuscript you worked in (its view or
  its last scene); the first manuscript the very first time.
- (b) **A project overview**: a page listing the manuscripts (words, beta links, last
  edited) and the notes, from which you pick one.
- (c) Always **the first manuscript**.

*Recommendation: (a).* The binder already lists every manuscript one click away, and the
dashboard card is the overview; an extra page in front of the writing is a step every day.

**Q7. Totals on the dashboard card.**
- (a) **One row per manuscript only** (as the mockup and today's card show): "The Salt
  Road 18,840 · Tidewater 6,910", footer "2 manuscripts · 8 notes".
- (b) (a), plus **a total** in the footer: "25,750 words in 2 manuscripts · 8 notes".
- (c) A total instead of the rows.

*Recommendation: (a).* A novel and its novella are separate books; their sum is a number
nobody submits or targets. (b) costs one line if you like to watch it grow.

**Q8. The AI agent's tools.** Your agent's connection (`claude mcp add …`) and any saved
instructions use today's tool names.
- (a) **Rename** `list_books` and `book_outline` to `list_projects` and
  `manuscript_outline`.
- (b) **Add** `list_projects` and `manuscript_outline`, let the reading tools take a
  manuscript, and **keep** `list_books` and `book_outline` working as they do now.
- (c) Only add a manuscript to the existing tools, no new names.

*Recommendation: (b).* Nothing you have set up breaks, and the new names say what they
read. The old two can be retired later if they go unused.

**Q9. Deleting a manuscript that beta readers are reading.**
- (a) **To the trash, with a warning** naming its beta links and feedback: live links
  show readers "not available right now" until you restore it; links pinned to a version
  keep working; feedback is kept.
- (b) **Refuse** while it has active beta links: "turn its links off first".
- (c) To the trash, and its links are **switched off for good**.

*Recommendation: (a).* Deleting is always undoable in PlotWeb (the trash), and so should
this be: restoring the manuscript brings its readers back where they were.

**Q10. What Find searches.**
- (a) **This chapter · This manuscript · All manuscripts** (Replace all within the chosen
  scope).
- (b) (a), plus **Notes** (find only, no replace).
- (c) **This chapter · Whole project** (every manuscript), as today's two choices.

*Recommendation: (a).* "This manuscript" is the common case once there are several;
"All manuscripts" finds a name across a series. Notes have their own filter, and searching
them properly needs their text loaded and a replace path through the note editor: worth
its own small slice later (§9) if you want it.

A new manuscript's settings were a candidate question and are decided by design (§3.1):
copied from the manuscript you are in, and shown in the dialog to change.
