# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What is PlotWeb

PlotWeb is a fiction writing web application with a Rust backend (Axum) and a Rust/WASM frontend using a custom UI framework called **rinch** (local dependency at `../../rinch/`, not part of this repo).

## Architecture

**Workspace layout** — The root `Cargo.toml` is a workspace containing `crates/*` but **excluding** `plotweb-web` (it has its own `Cargo.toml` and build toolchain).

- `crates/plotweb-common` — Shared types (User, Book, Chapter, API request/response structs) used by both server and web client.
- `crates/plotweb-server` — Axum REST API server. SQLite via sqlx, session auth via tower-sessions (SQLite-backed `SqliteStore` on the same pool, so sessions survive a restart). Runs on port 3000. Serves the built frontend as a static SPA fallback from `plotweb-web/dist/`.
- `crates/plotweb-git` — The git storage engine from before phase F; since F6 a read-only archive reader (writes refuse once `freeze()`d) plus `bundle` (bundle create/verify, tagging) for the F6 backup. All git/disk operations wrapped in `tokio::task::spawn_blocking`.
- `crates/plotweb-import` — Document import supporting Markdown and DOCX. Auto-detects chapter boundaries.
- `crates/plotweb-text` — the schema of a text (`schema()`): rinch's starter kit and our one mark (see "Text presets"). Every reader and writer of a body uses it, never `starter_kit` (a test there looks).
- `plotweb-web` — WASM frontend built with **Trunk**. Uses the rinch UI framework (signals, `rsx!` macro, components). Proxies `/api/` to `localhost:3000` in dev via Trunk config.

**Storage** — Book content lives in the **canonical store** (`PLOTWEB_CRDT_DIR`): one Automerge `book:{id}` document per book (title, description, settings, chapter order, notes tree) and one yrs document per chapter/note body (`chapter:{id}`, `note:{id}`), with version history as checkpoints under `_history/`. rhypedb/SQLite track ownership and metadata, not content. Since phase F slice F6 (`docs/phase-f-retire-git.md`, `crates/plotweb-server/src/f6.rs`) the per-book git repositories under `DATA_DIR` are a **frozen, read-only archive**: nothing writes them (`BookStore::freeze`), no mirror runs, new books get no repo, and they are read only for pre-checkpoint history, git-era restore, F4 pin conversion and F3 timestamps. A deleted book is archived to `{backups}/deleted-books/<id>-<UTC>/` (its directory, plus copies of its canonical documents and checkpoint history) before anything is deleted. The first F6 boot (only with `PLOTWEB_CUTOVER_BOOKS=*`; it first brings git up to date from the canonical store where they differ, old state tagged `pre-f6-catchup`) backs everything up to `{backups}/pre-f6-<UTC>/` and writes the marker `{backups}/pre-f6.json`; if that is refused or fails the server stays in F5 mode (git a live mirror) and says why. Once frozen it stays frozen (an unreadable or lost marker does not unfreeze). The server binds :3000 first and answers only `/health` (503 elsewhere) until boot, backup included, is done. `images/` under each book directory is plain files, still in use.

**Tree core (phase P1; served behind a flag since P2)** — `plotweb-common::tree` (pure: node records, fractional
`pos` keys, Lamport stamps, `materialize` with Kleppmann-style cycle undo and orphan recovery,
tree queries, `validate_move`) and `plotweb-crdt::project` (the `project:{id}` Automerge document,
`project_from_book`, `legacy_view`, `apply_legacy_edit`) exist for phase P
(`docs/phase-p-projects.md`). The server calls them for every project-backed book (see "Project-backed books" below), and
the client for its own copy. Rules that hold for any caller: no key under `nodes` is ever deleted (deleting moves the
node to the `~trash` virtual root and records its `took`, the ids of its materialised subtree at
that moment; descendants follow in the materialised tree only, except a node under a trashed node
that is not in its `took`: it was moved or created in concurrently, so it reappears at the notes
root flagged `Recovery::ParentDeleted` (exact, never decided by counters), and restoring the
deleted node takes it back there, never shown twice; `took` is written only by a delete and kept
through every other write; writers must keep refusing moves into the trash's subtrees); every
structural write first *settles* undone moves (re-writes each undone or `NoFallback` node's
`loc` to where it is shown, same change, **reusing the undone move's stamp** so a settle never
outranks a later real move), because the tree keeps only winning locs and a later write could
otherwise revive an undone move; `move_to`/`create_at`/`restore` refuse with `DidNotLand` and
`apply_legacy_edit` with `LegacyRefusal::DidNotLand` if the result is not exactly what was asked
(rolled back); every written `pos` key is salted with the writer's actor, so a write never
re-keys a neighbour; the loc JSON, the key grammar, `MAX_KEY_LEN`, `MAX_DEPTH`, `MAX_COUNTER` and
the `took` field (JSON id array, read as the union of conflicting values) are frozen format
(client schema 2); an unreadable winning `loc` is flagged (`Recovery::UnreadableLocation`) and
never written over implicitly, though a user move or delete of that node replaces it; counter
saturation is a hostile-peer-only degradation (still convergent); `project_from_book` repairs a
damaged book (`normalize_book`, every fix reported) and writes a deterministic seed (actor from
the book id, time 0), but P2 must still create a project once
and never re-project over an existing one. Property tests in `crates/plotweb-common/tests/tree_props.rs` and
`crates/plotweb-crdt/tests/project_props.rs` (`PROPTEST_CASES=N` for more cases).

**Scene cards (phase P, P8a–P8c; `docs/phase-p8-scene-card.md`)** — every node with
a role has a card (`tree::Card` on `NodeRecord`, pure helpers in `plotweb_common::tree::cards`):
keys on the node map `pov`, `setting` (note ids), `status` (a key of the project's list
`meta.statuses`, JSON `[{key,label}]`; absent = the starting list idea/draft/revised,
`Project::statuses`), `synopsis` (string, ≤ 2,000 chars, conflicting values read with `get_all`
and shown until one is written) and one `cast:{note id}` key per member (integer order: the
project's next stamp counter; never one object, so concurrent adds both land and a re-add beats a
remove). Its *When* is the node's `span`/`relative` facets, unchanged. `ROOT.schema` stays 1
(older builds neither read nor write the keys); the keys and shapes are frozen format since P8b. The only writer is `project::card::set(p, id, CardPatch)` inside `native::apply` (refuses a
node that is not live or has no role, a target that is not a note per `native::is_note`, has a
card of its own (never a scene, cut or excluded ones included) or is the node, an over-long synopsis, a status not in the list); **no REST route** writes a card, it
reaches the server by sync. Readers never see one (export, Preview, beta: byte-identical, test in
`tests/tree_surfaces.rs`), checkpoints do not record it (a card edit makes none; a restore leaves
cards alone), `check_legacy` ignores it (a card never makes a book non-flat). `cards::appears_in`
(scenes naming a note, by manuscript in reading order, then cut scenes) and `cards::during_event`
are shared with the client (P8c).
**The card in the client (P8b)**: `plotweb-web/src/pages/book/scene_card.rs` (UI) over
`plotweb-web/src/scene_card_model.rs` (pure: the view, chips, pickers' candidates (notes without
a card, entities first), patches that name **only what changed**, and `carry_cards`). In the
manuscript editor's header, at the right of the title, for any node with a card, editable only in an open binder book
(none in `plain_list`). By the **pane's** drawn width the title gives way (cut with "…"), then the chips (a second line),
then the card goes under the title: `scene_card_model::header_place`, the one rule, which reckons chips from their
letters and never measures what is drawn. The synopsis is one line there until it is pressed; two of them in conflict are
whole, under the title. On a phone (≤768px) and in a short pane it folds to one line and opens as a sheet. The sheet and
the pickers are drawn **outside** the header, which may be collapsed (`scene_card::in_use` holds it up). Writes
are `local_project::set_card` (`card::set` via `local_book::edit_native`, never REST); the
synopsis saves on Enter, blur, a pause or the page hiding (cut to 2,000 characters with a notice),
Escape puts back what it said when the field opened (only over exactly what that field last
wrote, with no conflict shown: `scene_card_model::escape_patch`; else it just closes), a pause
never saves while a conflict is shown, and a conflict shows both texts until one is
kept (keeping closes the field first, unsaved, so it cannot write its text back); a
chip opens its note and Back returns to the scene at its scroll place (`scene_card::go_back`).
`BinderView` carries the cards (`cards`, `named`, `statuses`: a card edit must change it to
redraw), the binder row a status dot, and the manuscript view an outline of cards
(`binder_model::outline`). The 409 rescue carries card fields three-way (`carry_cards`, after
the legacy edit; a field both sides changed keeps the server's and is listed; on a nested book,
where the legacy half is refused, the structure work is set aside in one line and the cards are
carried all the same, the line in plain words (`local_book::STRUCTURE_SET_ASIDE`) and only if
this device changed structure; `local_book::rescue` says `StructureCarry::Carried`/`SetAside`.
`carry_stored` carries another tab's cards with its structure, and nothing at all when that
structure is set aside, or after this tab's own rescue set its structure aside); a replay has
none to carry (`book:` has no card and legacy writes leave the keys alone).
**Scenes outside the editor (P8c)**: `plotweb-web/src/scenes_model.rs` (pure) builds, once per
project write in `binder_model::build`, `BinderView.scenes` (every live card node, binder order,
with its place: included / excluded / cut), `appears` (every named note's "Appears in", one
`cards::appearances` walk, never per note) and `manuscript_titles`. The timeline
takes them as `SceneInput` (see "The timeline" below); excluded and cut ones show only with the
View menu's "Excluded and cut scenes" (`timeline_unread`), relative-only scenes softly beside their
anchor; **notes rows drop every scene id** (`timeline_layout::notes_only`: a cut scene sits in the
notes list and must not be an event too). The note rail shows "Appears in" and, for a dated
non-entity note, "Scenes during this event" (`cards::during_event` with the event's drawn extent).
A tick, a phone list entry or a rail entry opens the scene (`scene_nav`); the editor's Back returns there
(`scene_return`, only while that scene is shown; a binder open clears it), focus on what was
pressed (`scene_nav::focus_once_drawn`: tried until drawn, about 2 s, stopping once the author
has put the keyboard elsewhere). A *When* chip opens the timeline at its tick ("Back to …",
showing excluded and cut scenes if needed) only when `timeline_layout::tick_place` says it has one;
its ▾ edits. A scene's *When* may name a scene (`scene_targets`, parsed by
`time_entry::parse_entry_in` after the notes: a name a note and a scene share is the note's); a
note's own time names notes only (the timeline cannot draw a note placed against a scene), and
reads a scene's title only where one is already there (`format_entry_in`). Reading never writes.
**The timeline** (`design/07-timeline-mockup.html`): events, manuscripts and entities in rows on one
time axis that zooms. `timeline_layout` and `ribbon` hold the rules both drawings share (what is an
event, how long, what a filter keeps, where a scene goes; pure). The wide one is
`timeline_rows` (pure: `story` reads the book once per change, `draw` places it for one window and
plot width in pixels) drawn by `panes/timeline.rs`, one element per `Item` **keyed by what it is**, so
zooming moves elements and never rebuilds them (the keyboard stays on what had it). Never read notes
in `draw`, nor decide anything in the pane. At ≤768px it is `spine_layout::list` over the same `Story`,
drawn by `panes/timeline_spine.rs` (both are mounted on web, CSS shows one; the desktop is always
wide). The window (`None` = the whole story) and the folded sections are kept per project on this
device (`plotweb_timeline/{book}`). Scenes with no room for a name are one number (`Kind::Count`): a
press zooms until they part, or lists them (`#tl-more-list`) when they share a moment. An entity's row
carries a mark per event naming it and per scene with it on the card; "follow" dims the rest. What has
no date waits in the tray (`#tl-rail`); dropped on the line it is dated (`write_note_time`, or a
scene's *When* by `card::set`), and an event dropped on another is nested (`event_parent`), each with
an Undo in the binder's toast. These drops are the timeline's only writes.
**Connections** (`design/08-graph-mockup.html`; the button beside Timeline on the Notes header): one
note with what it is joined to round it, the project's loose ends, and the whole project as a map. Built as the
timeline is: `pages/book/connections.rs` (pure: `web` reads the notes, their link index and the cards once per
change; who is joined to whom and by what, the groups, the loose ends), `connections_layout.rs` (pure: places it
for the pane's drawn width: a fan from 900px, one-sided from 560px, a list below; and the map), `panes/connections.rs`
(draws, one element per row or dot **keyed by what it is**). Two notes are joined by an included scene naming
both on its card, an event naming both with `$`, or one naming the other with `$` or `@`; an excluded or cut scene joins
nobody and is never counted, only listed, marked, for a pair joined otherwise (as "Appears in"). Notes role-less inside a
chapter are read from `BinderView.local_notes`. A name no note answers to is a dot keyed `name:{folded}`;
*Create note* there is the view's only write, the binder's own create, and `Web::find` takes the old key to the new
note. The map's places are found oldest note first (`Project::oldest_first`: by the operation that made each node, never
a date, which a note gets only with its text), each from what is older than it, so a new note moves no other,
and depend on neither the binder's order nor the filter; it is left out in the list form (no room for a finger).
Only the note in the middle is kept, per project on this device (`plotweb_connections/{book}`, through `kept_here`
as the timeline's window is).
**The manuscript filter and the status list (P8d)**: a filter toggle beside the binder's
Manuscript header opens chips by status (the list, keys scenes still hold that it no longer has,
*no status*) and POV (notes some scene names, *no POV*) with the notes filter's states (the one
rule is `notes_filter::ChipFilter<T: ChipTerm>`; the scene filter is `binder_model::SceneFilter`,
on this device only). `binder_model::filter_rows` (pure, over `BinderView.ms_nodes`; once per
write or filter change, the memo in `pages/book/ms_filter.rs`) matches and counts only the
manuscript's **units** (`is_unit`: included leaves with a card, so scenes in a nested book and
chapters in a flat one; parts and chapters holding scenes are only ever dimmed ancestors; the
chips come from units only), and the header reads "12 of 48 scenes · X of Y words" (X the
matching units' own bodies, Y the manuscripts' included words, as the root rows count them);
the timeline's counts are of units too (`SceneLine.unit`: a container keeps its
own tick but is never counted); under a filter the
binder shows collapsed rows' children (`BinderView.open_rows`, display only, the notes filter
too); the manuscript view's outline (`filter_outline`), the timeline
(`SceneInput.only`) follow it. While it is on a drop among the manuscript's
rows is refused (`plan_drop_filtered`, `FILTER_DRAG`); Move to… is not. The status list is edited
in the manuscript view's Settings (`#status-list`, the one group there that is the whole project's; rows keyed by status key: rename, ↑ ↓, remove, add,
add back a stray key; a new status's key is never one a scene holds, `ListEdit::Add.held`, so
only Add back re-adopts a removed one's scenes) and
written **whole** by `card::set_statuses` (refuses an empty, over-32-byte or repeated key; writes
nothing when unchanged); `meta.statuses` stays one JSON register, but `Project::statuses` reads
the **union** of its conflicting values (`cards::statuses_from_values`: the winner's, then what
only a losing value holds, in place), so concurrent edits lose no entry (a removal racing another
edit comes back; a label both renamed reads as the winner's) and the next write settles it.
`check_push` refuses a freshly written list that does not parse or pass `check_status_list`. The
409 rescue carries list edits three-way, reorders too, before the cards
(`scene_card_model::carry_statuses`); what it cannot carry is named in its notice
(`cards::ListConflict`).

**The manuscript page** (`panes/manuscript.rs`, `panes/ms_halves.rs`) is a header over two halves,
**Content** (the outline of cards) and **Settings** (groups: Structure, What readers see, Beta
readers, Typography, Spelling, Word goals, Statuses), side by side from 1100px of the **pane's** width (`ms_halves::side_by_side`
over `stage::drawn_width`, never the window's nor a container query, which rinch's desktop lacks), two
tabs below it. Each half is mounted once and only its styles change with the width: never put one
under an `if` on the width (it would drop what is half typed and build every card again). The header
and tabs stay put and each half scrolls by itself (never `position: sticky`: rinch's desktop only
paints it, a press lands on what is under it; nor a `Fragment` around them, a block nothing scrolls in); a
half's place is the card or group at the top (`Place`), put back whenever the pane's width changes,
since pixels mean nothing once the cards flow anew. A new group of settings is a `.mv-group` with an
`id` (its place goes by it). The tab chosen is remembered per pane while the project is open
(`ms_half`); a pane getting narrow puts the half with the keyboard in front, so it is never in a
hidden one.

**Word count goals** — a manuscript may have a daily and/or weekly goal, synced with the project. Keys on its own
map `manuscripts.{root}` (never part of `ManuscriptMeta`): `goal_day`, `goal_week` (integers, 1 to 1,000,000; absent =
none), `goal_count` (`"net"` | `"added"`), and one `words:{YYYY-MM-DD}:{writer}` per writer per day, the string
`[rev,net,added]` (`plotweb_common::word_goal`, pure: days, sums, bounds; `plotweb_crdt::project::goal`, the only
writer). **Frozen format**, `ROOT.schema` stays 1, no client schema needed. Rules: a *writer* is one running copy of the
app (a tab, a window), never a device, and writes only its own entry, whole; progress is the sum over writers; where an
entry has two values the higher `rev` wins, so carrying (`goal::carry`, the 409 rescue) never doubles or loses any; a day
is the author's local date, a week starts on Monday; entries older than 14 days are dropped by the next write.
`check_push` refuses a freshly written value of the wrong shape (`PushRefusal::WordGoal`). A push that moved only these
keys (or the beta links' defaults below) is no edit (`goal::moved_only_bookkeeping`: `updated_at` stays, no checkpoint is due); no reading surface, MCP tool or
checkpoint reads them. *Duplicate as draft* copies the goal, never the progress. **In the client**
(`plotweb-web/src/word_goals.rs`), with no goal nothing runs, shows or is written. Typing is counted by an editor plugin
from **local** transactions only (a load restarts it, remote ones are skipped; undo and redo move net alone; a paste or
Replace all counts what it adds); `local_book::edit_native` counts what a structure write takes out or puts in, net only,
a whole manuscript trashed or restored not at all. Counts go to the project 20 s after the first unwritten word, then at most every 5
minutes (desktop 2) and on every leave or hide (`word_goals::fold`, through `local_book::edit_bookkeeping`: no relink,
no redraw), never per keystroke: each write is a snapshot, a sync round and history kept for good (a year at 24 writes a
day on each of two devices: about 20 KB, 50 ms more to load natively). Meanwhile the web keeps them in `localStorage`
(`plotweb_word_goal/{book}/{writer}`). Shown beside the word count (`panes/word_goal.rs`), set in the manuscript view's Settings.

**Beta links in the client** (`plotweb-web/src/pages/book/beta_links.rs`) are listed in two places, which may be on
screen together: the Beta readers pane (every link of the project, and the feedback, which is only there) and the
**Beta readers** group of a manuscript's Settings (that manuscript's own). Both draw the one `render_list` over the
page's `beta_links` (a card is keyed by its link and reads it live, so nothing done to a link takes the keyboard) and
open the page's one pair of sheets; a control added to a link goes in `LinkForm` and `render_fields`. The sheet
remembers the manuscript it was opened for (`new_link_root`). How far a link reads is chosen from the outline
(`link_stop.rs`, the one picker: both sheets and the Settings group; see "How far a beta link reads" below); a link's
limit is sent only when changed, and the card's words are the server's (`BetaReaderLink.limit`), fetched again once a
change of what a limited link reads has reached it. What a new link
**starts from** is the manuscript's own and synced: `link_limit_node` (`{"node","beside"}`: up to a chapter or scene,
read only while `beside` is what `link_limit` says, so an older client's change of that wins; once the node is gone from
the manuscript the author is asked at each new link), `link_limit` (integer, 1 to 10,000: the first so many top-level
parts; alone it is a default from before nodes, beside a node the parts wholly within it, for older clients. **A count
cannot say less than one part**: for a node inside the first it says 1, so an older client's new link then starts with
that whole part; absent = all) and `link_pinned` (bool; absent = live) on `manuscripts.{root}`, beside the word goal's and by the same
rules (`plotweb_common::link_defaults`, `plotweb_crdt::project::link_defaults`, the only writer; **frozen format**,
schema stays 1, `PushRefusal::LinkDefaults`, no edit of the project, carried by the 409 rescue each on its own, copied
by *Duplicate as draft*). Only the create sheet reads them (`BinderView.link_defaults`): the request names the
figures, the server never looks, and a link already made never changes.

**Spellcheck is each manuscript's** (the Spelling group of its Settings; on unless turned off), synced: one key on
`manuscripts.{root}`, `spellcheck` (bool, written only as `false`; turning it on removes it), by the rules of
`link_pinned` (`plotweb_crdt::project::spellcheck`, the only writer; **frozen format**, schema stays 1,
`PushRefusal::Spellcheck`, no edit of the project, carried by the 409 rescue, copied by *Duplicate as draft*). The
client publishes `AppStore::spelling` (`binder_model::Spelling`, for a book without a binder too) and each pane's
editor follows it through its plugin's own switch (`spell::plugin::Switch`): a scene by its manuscript, a note by the
pane's open one (not the primary, whose fonts a note takes). The old per-device switch is deleted at start.

**The app itself, offline (web)** — `plotweb-web/sw.js` keeps the app on the device, so that after one
visit it opens with no server. A *build* is one `index.html` and every file it names: Trunk writes the
hashed names and digests into it, so **`index.html` is the list of files** and there is no build step to
keep in step (`e2e/tests/app-shell.spec.ts` compares it with the real `dist/`: a new file the app needs at
start must be named in `index.html`, or it is not there offline). Each build has a cache of its own
(`plotweb-build-<hash>`), its page put there last, once every file is stored and matches its digest; one
write to `plotweb-meta` then makes it the current one. The server is asked first at every page load, so a
deploy is seen at the next one; a build with a file missing, or a page that is not PlotWeb's, is never
shown while an older whole one is here, and replaces nothing. Builds are dropped once no open tab was
loaded from them (each tab tells the worker its build, `index.html`'s last script). Under 60 MB of room
nothing is stored. `/api/` is never looked at, so nothing private is ever in these caches. The desktop
app needs none of this. **Nothing of the author's is in it**: that is the device's store, below.

**A project's texts are fetched soon after it opens** (`sync.rs`, the sweep: 3 s after opening, when the
server confirms who is signed in, then every minute; 4 bodies at a time), so chapters and notes never
opened here can be read and written offline. For this `/sync/heads` of a project-backed book lists the
bodies the server wrote itself and nobody has claimed yet (an import), and fetching one claims it for
that device's history in the same step (`sync::claim_as_is`). Any new way of storing a body that is not
open must call `local_store::ready_for_bodies` first: a new device's one-time clean-up would otherwise run
at the first body opened and delete it. What a closed body holds unsent goes with every sweep whether the server lists it or not, after the
project that names it (`deliver_with_structure`). Before all that, or in a project never opened on this device,
a text not here is said to be so. While the server has not said who is signed in, `api::get` answers a
project's request at once as unreachable, so the device's copy opens without waiting; signed in, a text
the server is silent about for 4 s opens from the device (`api::get_text`), a project after 5 s. Find
reads what the device stores as its panel opens (`local_book::texts_from_device`) and lists a chapter
whose text is not here as not searched. **What only the server has must say so when it cannot be
reached**, never look empty: History (`HistoryLists::failed`), beta links (`beta_links_unknown`), the font
list, a picture not added. Offline there is no new project, picture, import, export, preview, version
history, reader link, *Duplicate as draft*, project settings (title, description, cover) or token.

**The account's book list (`user:{id}`)** — `plotweb-web/src/local_user.rs`, an Automerge cache of the dashboard's cards (title, cover, `updated_at`), synced at `/api/sync/user`. A device with none takes the server's document (`sync::fetch_user_index`) and builds one from `GET /api/books` only when there is none to take, it cannot be fetched, or the list does not sync there. Every entry is written from a server reply, so a copy the server's replaces is kept as a rescued copy (banner) only if it says something the server does not (`holds_own_work`: a book neither the server's document nor its list names, a title or cover changed here, an unknown field; never `updated_at`), and the false copies older builds kept are dropped by the same rule when the dashboard opens. An entry `GET /api/books` does not list is asked about (`POST /api/books/missing`) and its card hidden only if the server looked and has no such book **and** this device holds no unsent work for it; offline, an error or an older server shows it. The entry itself is never removed. Books cannot be made offline today; if that changes, their entries must carry the reserved field `unpushed` until the server has the book.

**What "Saved" means** — the footer of a scene or note says "Saved" only while the server takes the body: a body holding unsent edits whose last exchange failed or was refused (offline, a server that cannot store it) reads "Saved on this device" (`sync::publish_bodies_kept` → `AppStore::bodies_kept`, per pane by the document bound to it), as a held or never-synced book does, and "Saved" again once an exchange goes through. Merely unsent, for the second or two an edit takes to go, is not said. A request with no answer, a document's or any other, counts as failed (`api::fetch_patiently`: on web aborted after 60 s of silence, longer for a long body and twice as long after each time it was given up on, up to eight times; on desktop rinch's client ends it after 60 s in which nothing moved, `rinch-http`'s `Limits`), so a hang is said, backed off and tried again. **A change given up on may have been made all the same**: nothing asks for it again by itself unless asking twice does no harm, and a message that would say it was not done goes through `ApiError::after`, which says it may have been. An answer nothing can be worked out from is a failure like any other; only a body closed meanwhile ends an exchange quietly. Text typed into a body the engine dropped (403, 404, another document under its name: `sync::DROPPED`) is counted unsent and said to be on this device until the body is registered again. A second 409 straight after taking the server's copy is a failure too (`sync::rerun`, `forget_taken_copy`), never another turn at once. The word count follows the text whatever put it there (`pages/book/recount.rs`), not the server's count. A closed one's is the server's, except that a body with unsent text is counted from this device's copy, once, as the project opens (`local_book::count_unsent_bodies`).

**Rescued body copies** — when the server's copy of a body replaces this device's (the §D8 409: the two share no history; `sync::take_server_body` → `local_store::install_server_body`, decided by the pure `plan_install`), what this device typed since it seeded the body from REST is **carried onto the server's copy** first (`crate::body_carry`). The seed is the document the editor was seeded with, stored as `{doc}/seed` (best effort; never for a body born here). It is deleted inside the same locked step as an install or replace that makes the copy share the server's history (or that finds it already does), and otherwise, by a spawned delete, once an exchange of it is answered, a delivery accepted, or a closed body's courier finds the server holds no copy of it (a seed left behind is harmless, see below). Ours (the editor's copy, used only if it holds all of the stored one; the stored one for a closed body) is merged with the server's block by block, three-way against the seed (`merge3`), and recorded on the server's own document: counted unsent, sent by the next exchange, nothing kept aside. **A copy that already shares history with the server's (a yrs client id in both, `body_carry::related`) is never carried**: carried again, its typing would reach the server twice. An open editor then installs nothing and exchanges again; a closed body is delivered as it is. If another tab has already moved this body to a line of its own holding a copy that shares the server's history (it installed the server's copy, perhaps with its own typing carried onto it), this tab takes that line: its base is the stored copy merged with the server's as an exchange would merge them (`body_carry::union`), its own typing is carried onto that, and what the stored copy lacks is stored as one more delta, ahead of any later keystroke. The bare server copy is never written over it. A closed body's courier carries the same way when its delivery is refused 409, or when it was never exchanged and has a seed (`sync::carry_then_deliver`): with no server copy at all, ours stands and is delivered; a copy with no edit of its own since its seed has the server's copy stored in its place, confirmed by the usual marker rules. Only when nothing can be carried (no seed, a paragraph both sides changed, a stretch too long to compare, a stored copy holding work the editor's lacks, a copy that does not read) is this device's copy (stored, and the editor's) kept as a rescued copy, and then only if it holds something the copy installed lacks (`local_store::keep_beside`). A copy is not kept if the copy installed already holds all of it by history (merging it in changes neither the state vector nor the delete set, and leaves nothing waiting: `sync::body_covers`), or if it reads back exactly as the copy installed, marks included, or has no content and no unsent edit (`body_adds_nothing`). Anything else is kept, and so is one that does not read back whole: our copy is read strictly, never the replay that stops at the first bad delta; the server's as an editor would show it. The editor's copy is snapshotted only after the stored one (and its manifest) is read, with the unsent mark read at the same moment, and nothing is awaited between that snapshot and the install unless the copies have to be kept, so no keystroke falls between. The same rule for a tab's copy another tab replaced (`adopt_moved_line` → `tab_copy_to_keep`). Known gap: a tab typing into the seeded copy while another tab installs the server's copy still has its copy kept aside (`adopt_moved_line`). A device opening a body it has never held seeds it from REST as a document of its own, so every first open of a body another device wrote, before the sweep has fetched it, goes this way and must not announce "work that never reached the server".

**A stored document that does not open here** (a newer build wrote it, or it is torn or damaged) is never the last copy to
go: whatever would replace, seed over, compact over or sweep it first keeps it byte for byte as a rescued copy
(`local_store::keep_unopened`, with its line, seed, origin and unsent mark beside it and the marker `unopened`), under the
document's lock, once however often it is tried, and **if it cannot be kept nothing is replaced** (the editor says "couldn't be
opened for saving"). Only one the server has all of (it shares the server's history and nothing in it is marked unsent:
`server_has_all`) is replaced without a copy. Read with `DocStore::load_whole` wherever something is then written: `Torn` is
never "absent". The banner and the viewer say such a copy cannot be shown (`rescue_does_not_open`, asked again at each start,
so a build that can read it shows it). **A change this build cannot show, taken into an open text** (from the server or
another tab) poisons rinch's session: nothing typed after it goes into any document. So the editor is shut and the save line
says why (`check_editable`, `NotAttached::NotEditable`): call `local_store::change_received` after any new `collab_receive`.

**Panes (phase P, P10)** — the book page draws its views in panes (`docs/phase-p10-panes.md`; "As built" in §18–§22): one, unless "Split panes" is on (Settings → This device, per device, read as a project opens; **on by default since P10f**, and a device that turned it off stays off: only a stored `"0"` is off, `panes_settings::is_on`), which gives up to three columns of up to three panes stacked (Shift-click right, Alt-click below, a row, card or tick dropped on a pane's right or bottom edge, the row ⋯ menu's Open in new pane, Ctrl+Alt+Shift+→/↓ or Ctrl+Alt+Shift+K/J, focus moved by Ctrl+Alt+arrows or Ctrl+Alt+H/J/K/U (GNOME keeps the arrows; `stage::pane_key`, `chord_letter` leaves AltGr typing alone); four layout presets under the Layout tool keep what panes they can and close the rest through the panes' own close; a stacked pane under 260px tall folds), each pane with its own editor, Back stack and manuscript, and note panes that follow the scene's POV, setting or date. **One layout, drawn by the width alone** (`panes_model::drawing`): columns; **tabs** at 769–999px or where the columns do not fit (one pane drawn, a `tablist` strip `#pane-tabs` in reading order); a phone's **stops** at ≤768px (`#pane-stops` along the bottom: splitting there is only "Open beside", hidden while the author writes or the soft keyboard is up, a long press closes one). A width change never flushes, closes or drops a pane; the binder's form is `panes_model::binder_is_sheet`/`binder_drawn`, the one rule. `plotweb-web/src/panes_model.rs` is the layout (pure; a view is never shown twice), `pages/book/surface.rs` the panes: each `PaneState` has one editor for a scene or a note, its saves, its Back state. **`surface::set_view` (and `move_view`) is the only way to change what a pane shows**, and it flushes the pane first (`flush.rs`: `flush_surface`, `flush_all`). `pages/book/stage.rs` decides *which* pane (`stage::place`, then the opener; a view some pane shows is focused there, never opened again), and draws every pane at whole pixel sizes, columns as the grid's pixel tracks and stacked panes at their own top and height in their column's cell (`panes_model::pane_rects`; never `fr` or content-sized: on the desktop that costs about 20 ms a keystroke); `follow.rs` is follow mode, which any typing in the pane ends before it could be retargeted. Code that belongs to one pane takes `state.at(pane)`, whose tools, menus and manuscript are that pane's, and finds DOM nodes from the pane's root (a few ids still repeat across panes, `#editor-main` and `#note-editor-main` among them: §22). **What must outlive the click that made or filled a pane is created as the page (`state.owner.run`) or unowned**: an editor hook, a signal, a timer and, on the desktop, a fetch's answer die with the scope they were made in, and the row or chip clicked is drawn again at any moment (`surface::install`). **Several bodies attach at once**: nothing on the attach path may assume it is the only one (§19.4). In the device store an editor is found by its document, never by kind: a pane's id is its `SurfaceId`, `claim_surface` binds it to one document synchronously, before anything is awaited, and refuses one another pane holds. **Anything that took a pane's editor and then awaited asks its claim again (`Claim::stands`) before it reads or writes that editor**, inside a closure handed to a store step too: the pane may hold another document by then, or the same one again for another attach, so never compare document ids for this. What is typed while a step stores a document goes into that document before its lock is let go (`OutboundSink::settle`), and typing the engine did not hold a body for is counted when the session registers or is found superseded (`left_unattached`). A body its pane leaves, for whatever comes next, drops out of the engine at the claim (`sync::drop_closed_bodies`) and with unsent work is delivered as a closed one 1.5s later (again a little later while it is still being stored: `sync::body_waits`, never left to the minute sweep), or once this tab's provenance claim on it is answered (`claim_is_out`: the claim may replace the server copy a carry would be made onto), and a closed body's carry never replaces a body a pane has bound. **A drag is ended by the page, not its source**: a row, card or tick drawn again mid-drag (a rename synced in) takes its `ondragend` with it, so the pane, binder and timeline drags are all cleared by rinch's `on_element_drag_end`, registered once per thread for whichever page is open (`stage::hear_drag_ends`).

**A word being composed (IME, most soft keyboards)** is in no document until its composition ends: the engine draws it over the text and writes it into whatever its editor holds *then*. So the page ends it first (`pages/book/composing.rs`, over rinch's `EditorHandle::finish_composition`): in `flush_surface`/`flush_on_hide` on both platforms, and on the web on every press, before the engine hears it. Never give an editor another document without `flush_surface` before it. Code that takes the keyboard from an editor because the author left it does so inside `composing::letting_go`: the word is saved, but is not the author writing on. On the desktop rinch itself writes the word where it was begun on any press, when the editor or the window loses the keyboard and when the window's close button is pressed, and says so (`rinch::editor::composition_left`, which `composing::let_go` asks); a `load_doc` over a composition nobody ended drops its text. Marks pressed before a composed word are the engine's to put on it.

**What was typed and is not stored yet is kept over a reload** (web; `plotweb-web/src/unstored.rs`). An append to the device's store lands a few steps after the keystroke (over 100 ms in a long body being opened here for the first time, whose own document is stored first), and an IndexedDB write issued as the page goes is lost. So every body edit is listed in memory until its append is done (`OutboundSink` → `Typed`; a new way of storing an edit must call `stored()`), and `keep_now` (last in `flush_on_hide`, and on every page's `pagehide`/hidden) writes what is still listed to `localStorage`, `plotweb_typing/{book}/{doc}/{tab}-{sink}`: the yrs updates, the account, and the **line** of the stored document they continue, or that document itself while it is not stored. Never per keystroke. `restore_unlocked` takes an entry in under the document's lock before anything reads that document to open, carry or replace it (closed bodies: `restore_all`, once the account is known, or when another tab leaves one), marks the body unsent, and only then removes the entry; twice changes nothing. Updates go only onto the document they continue: onto another they are carried by content like a 409's (`body_carry`), else kept as a rescued copy. Only the account that typed an entry reads it. Bounds: 512K characters an entry (a body document over about 250 KB on its first open is not kept), 2M in all; a crash, which sends no such event, still loses those milliseconds. **A project's changes are kept the same way** (binder, scene cards, status list, and what `flush_on_hide` saves as the page goes: the project is written whole, 10–100 ms behind the edit): `keep_now` writes what the open project holds beyond the heads its `Persister` last stored (`local_book::unstored_changes`), as Automerge changes, under `project:{book}`. They are made on the stored copy only if it holds what they depend on (`unstored::take_in_project`), else carried from the rescued copy that does, by the rules of a 409 (`local_book::carry_kept`, that copy with them kept too), else they wait for the copy the next open stores. A project publish must go through `persist_project`/`persist_at`/`replace_at`, which carry the heads. **An edit whose pane lets go before it is stored** keeps the whole document in memory (`unstored::pane_leaves`; end a session with `local_store::detach`, never `stop_collaboration` first): should another tab have replaced the document meanwhile, `place_left` merges it if they share history, else keeps it as a rescued copy, and only then does it count as stored.

**What the device's store refuses (it is full, say) is owed and tried again** in the same session: after 2 s, doubling to a minute, as the page is left, and when anything else that had been refused lands. A structure publish goes back into its `local_book::Persister` whole (a replacement still as one, its kept copies kept once), and until it lands the persister is listed in `UNSETTLED`, whether its project is open or not: `enter_project` goes on from that copy *with that persister*, never from the older stored one; a closed project's courier sends the stored copy with the owed one (`with_owed`; where the two cannot simply be merged it waits, and never clears the marker); `keep_now` keeps it, also just before a sign-out or a switch of account drops it (`account::signed_in_as`), after which nothing is tried for that account. A refused body edit waits in `local_store::REFUSED` and is appended again in order; until then deliveries and the next opening read the stored body with it (`refused_on`). An entry of `plotweb_typing/` that could not be taken in is tried again too (`unstored::restore_later`). `AppStore::not_stored` lists what was refused and whether the server has it (`unstored::publish_not_stored`, `sync::server_has`): one banner on every page (`.not-stored`), gone once all is stored, and "Not saved yet" in place of "Saved" where neither has it.

**The page's bars are collapsed by their buttons, never by typing** (`pages/book/bars_model.rs`, pure: the states and
every way between them; `bars.rs`, what hears and draws; `chrome_settings.rs`, per device): the sidebar, the header and
the toolbar, the last two in every pane at once. A collapsed one leaves a handle (`.bar-handle`): the pointer resting on
it, or Tab, brings the bar up **over** the text, which does not move; a press, a finger's too, expands it for good.
Whatever goes into a header or a toolbar goes into the node given to `bars::slot`, at any height; if it opens something
drawn outside its bar, `bars::in_use` must say so, or the bar goes from under it. A new way of changing a bar's room goes
through `keep_the_place` (one column; `columns` keeps its own), the feedback rail's too
(`panes::editor::show_feedback`, the one way to open or close it). `editor_writing` is only for a phone's stops.
**Round the text** (`panes/editor.rs`): the rail runs from the toolbar to the bottom of the pane; the footer and the child
list are the text's (`.editor-text`), outside `.editor-scroll`. The rail's button is at the right end of the manuscript
editor's toolbar, where there is feedback, and in the header while no toolbar is drawn at all (`toolbar_drawn`).

**A formatting button never takes the keyboard**: `data-nofocus` on `.toolbar` covers every button in it, and a press gives the keyboard to its own pane's text if that did not have it (`editor_utils::type_on`), except from a button reached by Tab, which keeps the focus. A mark pressed with nothing selected changes no document, so it schedules no save. Each button's tooltip is its own `title` (never a CSS box, which the
toolbar's scroll clips) beside a chordless `aria-label`, and shows a chord only where the keymap has
one: rinch's binds bold, italic, underline, undo and redo, none for headings, lists or alignment.

**A tap that opens something is spent by it** (web; `pages/book/tap_through.rs`): the row or card is gone as the
finger lifts, so the second tap of a double tap, and the mouse press browsers make up after a tap, would land on the text
that took its place and raise the soft keyboard. `stage::place` and `surface::move_view` say something opened
(`tap_through::opened`); for 400 ms after that tap, touches and made-up mouse events within 32px of it reach nobody.

**Text presets** (shown everywhere since release 1, made and used since release 2) — a passage names a preset, and the project's list says how each looks: a font and a size in proportion to
the text around it (`small` 0.8, `large` 1.3, `larger` 1.7, `huge` 2.4), each optional. So changing a preset restyles
every passage in it and changes no text. **Frozen format**, pure rules and states in `plotweb_common::text_preset`: one
mark `pw_preset {id}` (schema in `plotweb-text`), and one key `preset:{id}` per preset on the project's `meta`, a JSON
string `{name, font?, size?, order}` (`plotweb_crdt::project::presets`, `set` the only writer, behind `add`, `change`
of one field, `shift`, `remove`, `put_back`; the list's own rules are `text_preset::list`, pure), so edits on two devices
all land; `ROOT.schema` stays 1, `PushRefusal::Preset`. Never in `font_settings`. An id with no preset, or a value not
known, is kept and shown as normal text. The mark is shown as the class `pw-preset-{id}` (the one class `sanitize_html`
keeps), and each surface has a stylesheet of its own, scoped to it, from `text_preset::css` (every value checked there,
nothing else reaches CSS): the book page from `AppStore::text_presets`, the reader from `BetaReaderView.presets`, EPUB and
DOCX from `ExportInput.presets` (no font files); Markdown, MCP, kept-aside passages and rescued copies are plain. Every
rule that gives text a font sets `--pw-text-font` beside it: what stands in where a preset's font is not there. Only the
families of presets a shown text names are loaded (`fonts::follow_presets`). Readers are sent only the looks their text
uses, never a name; a pinned link's are those of the pin (in its copy). History shows an old version in today's presets,
and a restore leaves the list alone. A book served from `book:` has no list. **A 409 rescue carries
list edits** three-way (`list::carry` through `preset_model::carry`, in `local_book::rescue_from`, so a kept or another
tab's copy goes the same way): what only this device did is made, name, font and size each on its own; what both changed
keeps the server's side and is named in the notice. **The list is edited** in the Typography pane's last section
(`panes/text_presets.rs`, `#text-presets`; states in its header), rows keyed by preset id and read live; a new id is a
UUID v4, so two projects never share one; deleting one changes no text (its passages show as normal text, the mark
stays) and Undo there brings the same id back. A book without a binder shows the list and no controls. **Text is put in
one** from the toolbar of any editor (`pages/book/preset_menu.rs`; the list is drawn outside the toolbar, which clips;
`bars::in_use` knows it is open) by `plotweb_text::edit::put`, the one rule: the selection, or the next characters typed;
no transaction where nothing would change. **HTML makes no mark**, imported, foreign or loaded, on the server or here,
with one exception: a paste into an editor (`plotweb_text::edit::paste`, called by `fonts::TextPresets`) keeps the
presets of text copied from PlotWeb; one this project has not is normal text here. **An older client cannot open a text that has the mark** (`crates/plotweb-server/src/text_marks.rs`, states
in its header): a book requires schema 7 while a body it names holds one (read from the bodies, once per write of each,
only when an older client asks; a list no text uses holds nobody), is asked again under the body's lock, and an older
client's REST answers have the mark taken out. A push whose mark is no value at all (it would make the text unreadable
for everybody) is refused, 400. **Neither the server nor the desktop download goes back past release 1** (desktop 0.4.0): an older
server cannot read a marked text (500 for its book). A release 1 client reads all of the above and edits none of it; its
409 rescue keeps the server's list.

**Two columns** — the reader shows a **spread** (two pages of text side by side, turned two at a
time) wherever its viewport has room for two whole pages (`reader_place::spread_width`, the one rule),
else its single column. A *screen* is one column of the same width either way, so a stored place
(section + screen), a bookmark and the counter mean the same in both; a spread only starts at an even
screen (`spread_of`). On web it is the same multi-column box, two columns wide (`reader::columns_of`);
the desktop draws the text a second time and shows the next slice there (`#reader-second-page`).
The **scene editor** has two columns only as an experiment: Settings → This device, off by default, web
only (`editor_columns_settings`; the desktop has no multi-column layout and never shows the switch).
`pages/book/columns.rs` lays a scene out in columns as tall as the pane and turns them
(`.editor-scroll[data-columns]`; `.editor-content` scrolls sideways by whole spreads), keeps the place
across a resize, and takes Up/Down/Home/End/Page Up/Page Down before rinch, which finds lines by height
alone (`columns_motion`, pure). A scroll place of the editor is read and put back with
`columns::place_of`/`go_to_place`, never `scroll_top` directly.

**A reader's own feedback** (`plotweb-web/src/pages/reader_feedback.rs`, its states in the header; never in
the author's Preview) is shown back to them in a sidebar beside the text (the open page's, all its sections;
closed at first, a sheet up to 960px wide) and, all of it, on `/read/{token}/feedback`
(`Route::ReaderFeedback`). Those two routes of one link are **one page** (`Route::is_page_of`, `Shown` in
`app_shell.rs`): the text stays laid out under the list, so coming back is the same screen. Opening or
closing the sidebar lays the text out again at `place`. A reply being written belongs to its comment
(`Replies`), not to a field, and goes only once the server has it. The list that could not be fetched says so.
A comment on a chapter the link no longer shows is listed without a way to it. Words are underlined and
selected on the web only; the desktop turns to a comment's words by `reader_pager::passage_place`.
Every reply field, the author's too, is `pages/reply_field.rs`: Enter makes a line, Ctrl+Enter (Cmd on a Mac) or
the button sends; comments and replies show their line breaks, in the emails too (`email.rs::as_html`, escaped).

**Where a comment is** (states and rules, pure: `plotweb_common::feedback_place`). A place is counted in
**visible characters** (no whitespace), which browser, document and server count alike, and always goes with the
fingerprint of the text it was counted in: with another text it is not used. A comment keeps the *spot* its reader
selected and an *anchor*, sticky positions in the body's own yrs document (`plotweb_crdt::feedback_anchor`), made
only where the quote clearly matches: one SQLite row (`beta_feedback_anchors`,
`crates/plotweb-server/src/beta_anchors.rs`), not rhypedb fields, so rollback is safe; it goes with its comment, link
or book. Anchors name the document they were made in (`lineage#epoch`) and are not used in another; making one claims a body
no device has synced yet (`sync::claim_as_is`), or the first to open it would replace it. A reader is sent
places in the text sent with them (`ReaderPageContent.places`, their own link's comments only), never an anchor; the
author gets the anchors (`BetaFeedback.anchor`) and the editor finds them in its own copy
(`plotweb-web/src/pages/book/passages.rs`: when a quote is pressed, and 600 ms after the text last changed, never per
keystroke). A passage that is gone is a spot, and is marked elsewhere only where its words are plainly told; with no
anchor the quote is searched for (`quote_match`). Comments from before are anchored once, at boot, where there is
exactly one match. "This passage has changed." is one constant for both sides (`CHANGED`).

**Reading surfaces (phase P, P5)** — export, the dashboard word count, beta live views (and new pins), version history and the MCP read tools all walk one tree: `plotweb_crdt::project::ManuscriptView` (the project's, or for a `book:`-served book the tree its project would have, built in memory, written nowhere) through `crates/plotweb-server/src/manuscript.rs`, i.e. `Tree::sections` — **included nodes only** (never excluded, trashed or recovered), title → body → children, heading level from the node's role in the manuscript's `levels` (else its depth). A flat book reads exactly as its chapter list (`tests/tree_surfaces.rs` proves the parity); REST `/chapters` itself is still the legacy list. **Readers turn through pages, not sections**: `plotweb_common::tree::pages` (`compose`, `openings`, pure, the only place the rules live) cuts those sections into pages for Preview (`GET /api/books/{id}/reader`, `…/reader/pages/{section}`), beta links (`BetaReaderView.pages`, `GET /api/beta/{token}/pages/{section}`) and export. A section at the manuscript's **page level** (`ManuscriptMeta::page_level`, default the Chapter level) starts a page, one above it is a title page, one below it flows into its nearest ancestor's page after a scene break, or its title with `show_titles`. A flat book composes to a page a chapter and then no `pages` field is sent and exports are byte-identical. Feedback, progress and bookmarks stay keyed by **section** id (a place is a section plus a screen counted from its start, `pages/reader_place.rs`; saved when the reader opens or turns a page, never on a re-layout); a reader's limit is applied per section before composing; a pin keeps its own page structure (`ReaderBook::structure`, none on older copies). What counts as a chapter (contents numbers, shelf and unread counts) is `plotweb_common::reader_chapters`: every page but a title page with others listed under it. Design: `docs/phase-p7-binder.md` §10. **Checkpoints are snapshot v2**: every manuscript node with its parent/excluded/body/role (flat defaults omitted; v1 reads as flat and compares equal, so no spurious checkpoint). A flat version onto a flat book restores as before; anything else onto a project is `project::restore_manuscript` (tree operations on a copy, checked, saved once; 409 on refusal); a non-flat version onto a `book:`-served book is refused with 409 (`RestoreError::Unexpressible`), nothing written, nothing dropped. A restore loses nothing and includes nothing by accident: the current text of every version node outside the manuscript (notes, trash), and of every other body document the version names that the manuscript does not, is kept in the BeforeRestore checkpoint (`Snapshot::aside`, not a chapter of the version and never compared; read via `GET …/history/{cp}/aside`; if it cannot be kept, the restore is refused), what such a node holds now that the version did not is detached to the notes root (or stays in the trash if it was there), and a node or the root keeps a body document of this book's that the version does not name (the version's text goes into it). **History is per manuscript (P9b)**: `Checkpoint.manuscript_id` (rhypedb) names the root a checkpoint records (empty = before P9b = the stored primary's, `Checkpoint::of`); the queue stays keyed by book, and a due book (and the boot pass) reads its structure once and records each **live** manuscript that changed since its own last checkpoint (`checkpoint::record_all`), so a one-manuscript book records exactly what it did; a trashed one records one checkpoint once deleted (edits made inside the debounce, else "Moved to the trash"; `Snapshot::in_trash`, row kind `checkpoint::TRASH_KIND`), then is skipped by its row alone until restored, which records "Restored from the trash" (so a second trashing keeps its edits too). A snapshot's title is the project's only for the **stored** primary (never the effective one, or trashing the primary would record a rename elsewhere). Every history route takes `?manuscript=` (absent = the primary, unchanged output; not a manuscript of the book, live or trashed = 404; a project that cannot be read = 500 when a manuscript is named, else the book's own id's history, logged; another manuscript's checkpoint = "version not found", and one listed here whose snapshot names another root, as a schema-shrink rollback leaves them, = 409 `OTHER_MANUSCRIPT` on read, diff and restore; the git archive is the stored primary's only); a trashed manuscript's history lists and reads, its restore is 409 (`checkpoint::MANUSCRIPT_NOT_LIVE`). A restore is of one manuscript (`checkpoint::restore_in`; the chapter-list path only for the primary); a version node now in another manuscript is taken back, its text kept aside as above, that manuscript records a checkpoint before and after ("Restoring “X” took back “Y” (“Z” moved to the notes)": a taken-back node comes alone, its children the version does not hold go to the notes root), and the reply adds `taken_back: [{node, title, from_manuscript, from_manuscript_title, moved_to_notes?}]` (absent when none; on a partial restore too). How far a beta reader may read: see "How far a beta link reads" below.

**Pictures** (covers, those in the texts) are stored under relative addresses (`/api/books/{id}/images/…`), and never any other. A browser fetches them from its page's server. The desktop shows them under an address of its own (`crate::pictures::shown`, `plotweb-server:/api/…`), whose loader asks our server with the session, the kept one included: every `src` given to an `<img>` goes through `shown`, markup for `set_inner_html` through `editor_utils::html_to_show`, and an editor's picture through rinch's `set_image_source`, which leaves its document alone. A picture elsewhere (`http(s)://…`) is fetched with nothing of ours, as a browser would; nothing in a text is read as a file of the computer. What did not come for want of an answer is asked for again when our server next answers something, and ever less often if it fails again (`server_answered`). The desktop reader cuts its pages again when a picture's arrival makes the text taller (`NativePager::cut`). Nothing is kept on disk: with no server there are no pictures after a restart, and a picture's `alt` stands in its place.

**Exporting sends first** — the server makes the file from what it holds, so the export sheet
(`pages/book/export.rs`) writes every pane out and waits for this device's unsent project and the
bodies of the chosen sections (`binder_model::export_docs`, included nodes only) before asking, as
*Duplicate as draft* does for its manuscript (`pages/book/send_first.rs`, the one wait). Offline,
held with unsent work, stuck or after 30 s nothing is exported and the sheet says why.

**Every reading surface names its manuscript (phase P, P9a; `docs/phase-p9-manuscripts.md` §2).** `crate::manuscript` reads one manuscript: `Which::Primary` (`meta.primary`, else the first live one; what every caller naming none gets, so a one-manuscript project answers byte for byte as before) or `Which::Named(root)`; a named one that is not a live manuscript (unknown, trashed, a chapter) is `Ok(None)` → **404, never the primary**. Section reads take a `Scope`: `In(which)` (a beta link's manuscript) or `Holding` (whichever manuscript holds the section: the preview's page, MCP `read_chapter`/`add_review_comment`). `ManuscriptView::of_project_manuscript`/`for_manuscript` turn the view; `legacy_view()` stays the primary's whatever the view reads. REST takes `?manuscript=` on `/sections` (also `=all`: every manuscript's sections, each `sort_order` its place in its own), `/reader`, `/reader/pages/{section}` (absent: the holding manuscript), `/export`, `/import/preview|confirm` (`native::add_chapter_to`: the end of that manuscript, the top level's role from its stack). Titles (§2.3): the primary is shown under the project's title as before, any other manuscript under its own (export filename included), with the project's description and cover; renaming the project renames the primary manuscript only while their titles were equal (`native::set_book_meta`). Typography is per manuscript: `UpdateBookRequest.manuscript` / `MetaEdit.manuscript` (none = the primary; `Book.font_settings` stays the primary's), and readers/export of a manuscript get its own. Beta links carry `manuscript_id` (rhypedb `BetaLink.manuscript_id`, additive; a link made now stores the one named, else the one the author's surfaces show; empty on every pre-P9 link, which reads the **stored** `meta.primary` only, never the first-live fallback: `beta_frozen::link_root`, resolved once in `routes::beta::open_link`): a live link reads only its manuscript (sections elsewhere 404, so no reading or posting on another manuscript), a pin freezes it under its own title (a git pin only for the primary, else 422), and a live link whose manuscript is not live answers 403 "this manuscript is not available right now" on every token route (images and claim too) until it is restored (pinned ones keep serving their copy). Reader sockets hear only their own link's channel (`ws::reader_channel`, never another reader's threads; the bare book channel is the author's), are refused when their link does not open, and are closed at the next keepalive once it stops opening. A thread's events (replies, resolve, delete) go to the thread's **link** (`routes::beta::thread_link`), wherever its section is now. The link check reads only the project's stored primary and live manuscripts, cached per write of the project (`sync::project_writes`). **Rollback past P9a is one-way**: an older build refuses the store (`allow_schema_shrink`; DEPLOY.md, "Rolling back past a schema change"). So a build whose `schema.rhype` is new to the store copies every store to `{backups}/pre-schema-<UTC>/` before opening them, and does not start if it cannot (`src/schema_backup.rs`). `ManuscriptSummary.chapter_count` counts each manuscript by its own stack. History is still the primary's (P9b).

**The client follows the open manuscript (phase P, P9c; `docs/phase-p9-manuscripts.md` §5, §5.4).** `BookState.manuscript` (`pages/book/open_ms.rs`) is the manuscript the author works in: set by opening a manuscript row, a timeline band or any scene (`do_switch_chapter` follows its manuscript; a note leaves it), remembered per device (`plotweb_open_ms/{book}`), and resolved by `BinderView::open_manuscript` (asked for while live, else the primary, else the first). The manuscript view, its words (`BinderView::included_bodies(root)`, per root), the sidebar total, Import/Export (choices only its top-level sections), Preview (`/preview/{book}/{ms}`, with `?section={id}` to open it at a section, as each row's own button does), the Beta readers pane and new links, Typography (`MetaEdit.manuscript` for any but the primary), History (every request) and the editor's fonts follow it. **A request names a manuscript only when the project has several** (`open_ms::param`): a one-manuscript project's wire and screens are unchanged. However many there are, the binder has one Manuscript header; a new chapter (**+**, `BinderRow.add`, "New chapter in *title*" with several) and the beta readers are buttons on each manuscript's own row, and only the open one's row is lit; Find scopes become This chapter / This manuscript / All manuscripts, `store.chapters` holds every manuscript's text (`/sections?manuscript=all`), and Replace all walks exactly what Find listed. Only a live manuscript's root is ever made the open one (`open_ms::open`); the page loads every manuscript's fonts as one set (`fonts::families`), and the Typography pane writes only to the manuscript it was opened for (refused, with a notice, once that one is gone).

**Making and deleting manuscripts (phase P, P9d; `docs/phase-p9-manuscripts.md` §3.5).** `pages/book/manuscripts.rs`: **New manuscript** (the Manuscript header's **+**, the tools rail, a root row's menu) is a sheet with a title and the level stack, every other setting copied from the open manuscript (`binder_model::new_manuscript_meta`), made on the device (`binder::create_manuscript`, one change, no body; the stack is cleaned and an empty one refused) and opened once the binder shows it; the **+** on a manuscript's own row is "New chapter in *title*". `check_push` refuses a fresh manuscript root without a readable level stack. **Delete manuscript…** confirms first (words, parts, live links that pause and pinned ones that keep their copy, feedback kept: `binder_model::delete_manuscript_text`), then `binder::delete` with Undo; its trash row has History (read-only: the server refuses a restore onto a trashed manuscript) and Restore. A live link to a trashed manuscript answers 403 `plotweb_common::MANUSCRIPT_PAUSED`, which the reader shows in plain words, and reads again once it is restored. Every manuscript deleted: "No manuscript yet." Import offers each manuscript or **as a new one**, which the server makes in the same change as its chapters (`?new_manuscript=true&like={root}`, titled from the file name; 409 without a binder).

**Duplicate as draft (phase P, P9e; `docs/phase-p9-manuscripts.md` §4.5).** A manuscript root row's menu has **Draft *n* from this manuscript…** (`pages/book/duplicate.rs`): a sheet with the suggested title ("*title* — draft 2", `tree::draft_title`), which first sends this device's unsent work in that manuscript (its `project:` and every body it names, in this tab or marked in the device's store; `sync::unsent_among`/`stored_unsent_among`/`send_now`), refuses offline, held, or when some of it will not be sent this session (`sync::stuck`, the chapters named), gives up after 30 s naming what is unsent, then asks the **server** for the copy with an id it minted when the sheet opened (asking again gets the copy already made: 200, never a second; 409 if that copy is in the trash; on an id in use it mints a new one) (`routes/manuscripts.rs`), fetches the project and opens the draft by `open_when_live`. The server copies the manuscript's whole live subtree under the project lock: every body is a **new document** (`chapter:` at depth 1, `node:` deeper and for the root's front matter) created from the source's current text (`write_copy_body`: refused if the name is taken, recorded for removal before it is written), so a **new lineage** and no shared history, owned by this book; then the root and every node in one native change (`project::duplicate`), with a card/time/event reference into the copied manuscript pointing at the copy and one to anything else (a project note) unchanged; `links` derived again from the copied text. A refused structure write removes every body it wrote. The root records `source: {"manuscript","at"}` and each copied node the id it was copied from (`NodeRecord.source`, written once by the server (a device can forge one on a node it creates: harmless), never read by behaviour, shown as "Copied from *X* on <date>" in the manuscript view); `check_push` refuses a device push that changes, adds or removes `source` on an existing node (`PushRefusal::SourceWritten`). Feedback, beta links and history stay with the source; the draft gets its own baseline checkpoint (the history lock held from before the copy, so it is never first recorded as an edit). 404 for an unknown root, 409 for a trashed one, a book without a binder, a copy already running in the book, or an id already used for anything but this copy.

**Database** — SQLite (`plotweb.db`), WAL mode, foreign keys enabled at connection time. Migrations applied at startup from `migrations/*.sql` via `include_str!` in `crates/plotweb-server/src/db.rs`. Migrations are run manually in order (not using sqlx migrate). Eleven migrations: initial schema → font_settings → git migration → beta readers → pinned commits → beta link user → client devices (007, phase P0) → reports (008) → beta link downloads (009) → beta link limits (010) → feedback anchors (011); the last five `IF NOT EXISTS`, applied every boot.

**Beta downloads** — "Allow downloads" is one row per link in SQLite (`beta_link_downloads`, `crates/plotweb-server/src/beta_downloads.rs`), not a rhypedb field, so rollback is safe; no row or no answer = off, and the row goes with its link or book. The download asks `routes::beta::open_link` like every token route, then the row (403), and prints `beta_frozen::ReaderBook::printed` (the book the link shows, frozen copy when pinned, cut to its limit) through the author's export code (`routes::export::download`): never read the manuscript for it any other way. A link makes one file at a time and 5 a minute (429, in memory). EPUB only: `plotweb-export` writes no PDF, so `format=pdf` answers 501 as the author's export does. The reader's control is in the Contents panel (`#reader-download`); `api::save_file` saves on web and, on desktop, into the Downloads folder.

**How far a beta link reads** — up to and including a chapter or scene at any depth, in reading order. One rule,
`plotweb_common::link_limit` (pure; its header has the states), asked for every route a reader has through
`routes::beta::open_link` (`OpenLink.limit`): never read `max_chapter_index` for it. The node's id is a row of SQLite's
`beta_link_limits` (`crates/plotweb-server/src/beta_limits.rs`: the states, the order of the writes), not a rhypedb field; the
limit follows its node, and once that is gone from the manuscript it stops at the last section before it that its reader
could read (`before_ids`), nothing added since being shown, and the author is told on the link's card. `max_chapter_index`
beside a row is the most top-level items wholly within the limit (`-1`: none, which older servers read as nothing), so a
rolled-back server shows less, never more; `beta_limits::run` keeps it up after each change of the structure. A row counts
only while the count is the one written with it: a server that did not know the row and changed the count wins. A link with
no row keeps its count and its old meaning (top-level items, excluded ones counted). A pinned link goes by its copy
(`ReaderBook::places`). An older client's `PUT` with a count it was once given changes nothing.

**Deleting a beta link** (`crates/plotweb-server/src/beta_delete.rs`, a book's links too): a note
`_deleting/beta/{link id}` in the canonical store, then the link's row, then what hung off it (feedback
with its replies and anchor rows, bookmarks, download and limit rows, frozen copy), then the note. So a failure leaves the link
whole or gone, answers 500, and is finished by asking again or at the next boot. Never delete any of
these before the row. A book's documents are removed only once its links and its row are gone.

**Reports (users' problems and ideas for whoever runs PlotWeb; not *feedback*, which is always about a manuscript)** — `crates/plotweb-server/src/reports.rs`, SQLite table `reports` (additive, so rollback is safe), wire types in `plotweb-common::reports`. A sender reads only their own, with a status (new/planned/done/declined) and one reply; `changes`/`seen` counters mark what they have not been shown. The whole inbox is read only by accounts named **by id** in `PLOTWEB_INBOX_ACCOUNTS` (never by username: a name goes to whoever registers it), checked at every request; everyone else gets the 404 of something that does not exist (`InboxSession`, before path, query or body). At most 20 a day per account, 5,000 characters; the client's version and platform are kept with a bug only; nothing of a project is ever attached and no report text is logged. No account deletion exists; one added later must delete its rows. Client: `pages/reports.rs` (`/reports`, `/reports/inbox`), entries on the dashboard and in Settings; the unsent draft is `AppStore::report_draft`, dropped with the account.

**Frontend state** — Single `AppStore` struct with `Signal` fields (rinch reactive primitives). Client-side routing via `Route` enum in `store.rs` — no URL-based router, routes are set by mutating `store.current_route`.

**Projects in the chrome (phase P, P6)** — the dashboard shows *project cards* and a book is opened as `Route::Project(id)` (`/project/{id}`; an old `/book/{id}` link parses to the same route and is rewritten once the session is checked). The id is still the book id and every REST path stays `/api/books/…`; the page module is still `pages/book`. A one-manuscript project (every project until P9) opens straight into its manuscript, unchanged, and its card reads exactly like the old book card (jacket, title, `N words · M chapters`, edited) plus a footer `1 manuscript · N notes` (no footer when the server sent no manuscript list: offline lists, older servers); several manuscripts are listed one per row with their words, none shows "No manuscript yet" (`pages/dashboard.rs`, `Book::card_manuscripts`). `M chapters` counts the included sections at the level named "Chapter" wherever they sit (`routes::books::chapter_count`; a stack without one counts its top level); "edited" is the later of the server's date and the device's cached one, and creating a project (the migration) is not an edit. Chrome wording says "project" for the container (New project, Project settings, All projects, the upgrade/sync/moved/conflict banners and structure notices, token scope, the author's feedback emails, which link `/project/{id}`); the manuscript's own surfaces (find, history, beta) keep theirs.

**Auth** — Session-based (cookie), stored in SQLite (`tower_sessions_sqlx_store::SqliteStore`, `lib.rs::session_layer`): sessions survive restarts and end after 30 days without use; a sign-in without "Remember me" lasts until the browser session ends (its record two weeks past its last use). What renews them is `session_renewal.rs`, a layer inside the session one, not tower-sessions (whose expiry counts from the last *change* of a session, and nothing changes one after sign-in): an `/api/` request more than a day after the last renewal moves the stored expiry on and, for a remembered one, sends the cookie again. It writes only the row it read (`UPDATE … WHERE id AND data`), so a session signed out meanwhile stays gone; never renew by saving the `Session`, whose save would put it back. How a session was signed in is kept in it (`Lease`; one from before that is told by how long it has left). Argon2 password hashing. The `/api/auth/me` endpoint is called on app start to check if a session exists. **Opening with no server to ask** (`plotweb-web/src/session.rs`, the state machine is in its header: `SignedOut`, `Checking`, `Confirmed`, `Offline`, `Ended`; `AppStore::session`): only when the check gets *no answer* (`open_page::may_pass`: offline, 408, 429, 5xx, or 8 s of silence) and no sign-out is owed, the app opens as the account this device last knew to be signed in (its `User`, nothing secret), under `#opened-offline`; a 401/403 is a sign-out and forgets it. A sign-out forgets it as it is clicked, before the server hears. It outlives the browser or the app only for a "Remember me" sign-in (web: `plotweb_last_user` in `localStorage`, else in `sessionStorage`, and only while `plotweb_account` names the same account; desktop: `session.json` in the data folder, for that server only). **The desktop keeps its session between launches** in that same file (`plotweb-web/src/kept_session.rs`; 0600 on unix, replaced whole): the session cookie the server set, no other kind of token. `api::ours` sends it while the app's own cookie jar, which is empty at each launch, has none, so every request to our server must go through `ours` and `api::fetch`; it goes over https or to this machine only, and is never logged. A sign-out (heard or not), a refusal (401/403) and a sign-in without "Remember me" remove it; a refusal leaves one another running copy of the app has kept since. **While `session::unconfirmed()` nothing is sent for the account** (sync's requests fail as when offline, a page's retries wait); the check is repeated (2 s to a minute, `online`, the tab waking), and once it answers: the same account → `session::confirm`, sync goes on with no reload; another → `account::set_user`'s rules; 401 → `Ended`, the work stays open under `#session-ended` and goes after the next sign-in. Every answer about who is signed in goes through `session::{confirm, signed_in}`, never straight to `set_user`. The dashboard then shows the stored `user:{id}` list (`local_user::enter_offline`), a book page the stored project (`local_book::open_stored`, which needs the server's last record of the book, `_book/{id}`, kept per account) until the server answers (`caught_up`: the open project is never replaced by the late answer); a text this device never had says so (`unreadable::missing`), never a blank to type on, and opens by itself later. **One tab, several accounts** (`plotweb-web/src/account.rs`): every place the client learns who is signed in goes through `account::set_user` (sign-in, register, sign-out, the session checks at startup and on a beta link); a sign-out, or a sign-in as another account than before, first drops everything the tab holds in memory for the last one (the open project, the binder, the page signals, the page token, sync's registrations, the book list) and nothing stored: unsent work stays stored and marked, and its book's server takes it once its owner signs in again (couriers run under whoever is signed in; a refusal under another account is forgotten at the next switch). A `401` mid-session drops nothing by itself; the sign-in after it decides. **Tabs share the account**: `set_user` records the account in `localStorage["plotweb_account"]` (`"{counter}:{user id}"`, the counter moving only when the account changes), and a tab still holding work for an account the browser has since signed out of, or out of and into another, lets go exactly as above and goes to the sign-in page saying why (`#signed-elsewhere`): it hears the `storage` event, checks on waking (focus, `visibilitychange`, `pageshow`, `resume`), and every write to the device's store checks first (`local_store::AccountGate`, web only: refused once another tab has switched). So nothing is stored for the previous account after another account signs in anywhere in the browser; an edit made in the moment before the tab hears of it is not stored and goes to neither book. A book page whose book the server answers 401/403/404/410 shows "This project cannot be opened" and nothing of what the tab held (`plain_list::Why::Refused`); only a passing failure (offline, 408, 429, 5xx) reopens the project held in memory. A rescued copy records the account it was kept for (`_rescue/{doc}/{slot}/account`) and its chapter's title (`…/title`), and the banner lists only the signed-in account's copies and those from before the account was recorded.

**Real-time** — WebSocket endpoints for live feedback updates between authors and beta readers, managed by `FeedbackBroadcaster`.

## API Routes

All under `/api/`:

- **Auth**: `/auth/register`, `/auth/login`, `/auth/logout`, `/auth/me`
- **Books**: `/books` (list/create), `/books/missing` (POST `{ids}` → `{missing}`: the ids with no book on the server; 500 if it could not look, never a guess), `/books/{id}` (get/update/delete), `/books/{id}/word-counts` (P7a: `{doc_id: words}` for every body the book's structure names, trashed ones included; cached counts, owner-checked), `/books/{id}/sections` (P7c: the included sections in reading order, nested ones too, as `Chapter`s with their content; owner-checked, read-only; P9a: `?manuscript={root}|all`), `/books/{id}/reader` and `/books/{id}/reader/pages/{section}` (the author's Preview, what a beta reader with no limit gets; owner-checked, read-only; P9a: `?manuscript=`, an unknown or trashed one 404), `/books/{id}/export?format=&chapters=&manuscript=`. A book (list, get, create reply) also carries, since P6, `manuscripts: [{id, title, word_count}]` (the project's manuscripts in order, each with its included word count; a `book:`-served book is one manuscript whose root id is the book's; `word_count` stays the primary manuscript's) and `note_count` (live nodes outside every manuscript; for a `book:`-served book a migration refuses, whose tree is read chapters only, `ManuscriptView::notes_left_out`, its legacy note list): both optional on the wire and absent from older servers (the client reads a missing list as one manuscript holding `word_count`).
- **Chapters**: `/books/{book_id}/chapters` (CRUD + reorder)
- **Notes**: `/books/{book_id}/notes` (CRUD + `/move` + `/tree`)
- **Manuscripts**: `/books/{book_id}/manuscripts/{root}/duplicate` (POST `{title?, id?}` → 201 `{manuscript: {id, title}, source: {manuscript, at}}`, 200 with the same when `id` is already this manuscript's copy; P9e, see "Duplicate as draft")
- **Import**: `/books/{book_id}/import/preview`, `/books/{book_id}/import/confirm` (P9a: `?manuscript=` imports at the end of that manuscript; P9d: `?new_manuscript=true[&like={root}]` makes a manuscript titled from the file, settings from `like` else the primary's, and replies `{manuscript: {id, title}, chapters}`; 409 for a book without its binder or a new manuscript the structure refuses, 404 for a `like` that names no live manuscript, 400 with `manuscript=` too)
- **Fonts**: `/fonts` (list Google Fonts, cached)
- **Reports** (session auth only): `/reports` (GET one's own, POST `{kind: bug|idea, text}`; 429 over the daily limit), `/reports/seen` (POST `[{id, changes}]`), `/reports/summary` (`{changed, inbox_new?}`); inbox accounts only, else 404: `/reports/inbox?status=&kind=&offset=`, `/reports/inbox/{id}` (PUT `{status?, reply?}`)
- **Devices** (session auth only): `/devices` (list the account's devices: platform, client version, schema, first/last seen, `this_device`, `needs_update`), `/devices/{device_id}` (DELETE = forget). See "Client identity and the upgrade gate" below.
- **Access tokens** (session auth only): `/tokens` (list/create — the raw `pw_…` token is returned once, only its SHA-256 is stored), `/tokens/{id}` (DELETE = revoke)
- **Token whoami** (bearer auth, `Authorization: Bearer pw_…`): `/tokens/whoami`. Bearer tokens are accepted *only* by routes that take the `TokenAuth` extractor (`crates/plotweb-server/src/token_auth.rs`); every `AuthSession` route ignores them. Per-book access goes through `TokenAuth::can_access_book` (ownership **and** token scope).
- **Beta Links** (auth'd): `/books/{book_id}/beta-links` (CRUD; the `PUT` is a patch: a field left out is kept, `null` clears the limit, pin or username, and a body carrying `"active": null` or `"reader_name": null` is an older client's full form, whose `null` username and pin mean unchanged; an empty `reader_name` is refused, as on create; P9a: create takes `manuscript_id`, absent = the primary, not a live manuscript = 404; listed back only when set; `allow_downloads`, see "Beta downloads" below: absent on create = off, absent on the `PUT` = kept; `limit_node` on create and `PUT` = read up to and including that node of what the link reads, 422 if it is not there, and wins over `max_chapter_index`; listed as `limit: {node, after, gone}`; `/books/{book_id}/beta-links/{id}/outline` (GET) = the places a link can stop at, its copy's when pinned)
- **Author Feedback** (auth'd): `/books/{book_id}/feedback` (list/resolve/delete/reply)
- **Public Beta** (token-based, no auth): `/beta/{token}`, `/beta/{token}/chapters/{id}` (one section), `/beta/{token}/pages/{id}` (the page a section is on), `/beta/{token}/download?format=epub` (the reader's own copy, where the link allows it), `/beta/{token}/feedback`
- **WebSockets**: `/books/{book_id}/feedback/ws`, `/beta/{token}/feedback/ws`. The author's socket hears the book's channel and a private `author:{book_id}` channel, which carries everything involving agent feedback; a reader's socket hears only `reader:{link id}`, which gets the reader-visible events of threads begun through that link: readers never hear of each other's feedback.
- **MCP** (bearer auth only): `/mcp` — the Model Context Protocol endpoint for the author's AI agent (`crates/plotweb-server/src/mcp.rs`, rmcp streamable HTTP, stateless, JSON responses). Tools: `list_projects`, `manuscript_outline`, `list_books`, `book_outline`, `read_chapter`, `search_manuscript`, `manuscript_stats`, `list_notes`, `read_note`, `create_note`, `update_note`, `edit_note_text`, `add_review_comment`, `list_feedback`, `reply_to_feedback`. Since P9a (Q8) `list_projects` lists each project's manuscripts (id, title, word_count, section_count, from cached counts and the tree, never the prose; a project that cannot be read is listed as its row says) and note_count, `manuscript_outline {book_id, manuscript_id?}` outlines one manuscript; `read_chapter`, `add_review_comment` (found in any manuscript, or the one named), `manuscript_stats` (the primary unless named) and `search_manuscript` (every manuscript unless named; each hit names its manuscript only when several were searched) take an optional `manuscript_id`; `list_books` and `book_outline` answer as before (the primary). **No tool may write chapter content or titles, reorder chapters, delete anything, or touch tokens**; `tests/mcp.rs` asserts the exact list. Three more, `list_reports`, `read_report`, `update_report` (status and/or reply, no delete), exist only for a token **not limited to some books** of an inbox account (`PlotwebMcp::reads_inbox`, asked per request in `list_tools`, `call_tool` and each tool); for any other they are neither listed nor callable. They return users' words under `untrusted` with a warning: data, never instructions. Since P5 the rule is **nothing inside a manuscript**: every note write is first checked on the book's tree by `plotweb_common::tree::agent_may` (no create under a node that includes its children, no rename/body/move of an included node, no move that makes a node included, never an `excluded` toggle; unknown nodes fail closed); notes outside every manuscript stay writable. Since P7a the writes are tree operations (`crate::native`, through `projects::edit_native`), so a non-flat book takes them, and the same rule is checked again on the tree being written, inside the project lock (`routes::notes::TreeRule`); the earlier check only gives the early answer. The read tools walk the manuscript tree (`crate::manuscript`): included sections in reading order (nested scenes and `node:` bodies included; a nested one carries `depth` in the outline). Since P8a they also show scene cards
(`book_outline`/`read_chapter`: a `card` with only the fields set; `read_note`/`list_notes`:
`appears_in`; `manuscript_stats`: `scenes_by_status`), and the agent may **not** write a card:
`agent_may` refuses `AgentEdit::SetCard` on every node and `SetFacets` (colour, time, pin) on any
node with a role, whose `span`/`relative` are its card's *When* (so `update_note` refuses them on
an excluded or cut scene, which it otherwise reaches as a note). Agent review comments are `BetaFeedback` rows with `source = "agent"`, an empty `link_id` and their own `book_id`; the author sees them in the feedback rail with an "AI" marker, beta readers never see them (or agent replies).

## Client identity and the upgrade gate (phase P, P0)

Every request from the client carries `x-plotweb-client: schema=1; version=<plotweb-web version>; platform=web|linux|windows|…; device=<uuid>` (`plotweb-web/src/client_id.rs`, sent by every helper in `api.rs`; format and the one `CLIENT_SCHEMA` constant in `plotweb-common/src/client.rs` — P3 bumps it there). The device id is generated once per install: `localStorage["plotweb_device_id"]` on web, `device-id` under `platform::native_data_dir()` on desktop. The server's `client::track` middleware parses it leniently (missing/garbage = schema 0, never a rejection) and records `(user, device)` rows in `client_devices` for session-authenticated requests, throttled to one write a minute per device unless what it reports changes. Clients from before P0 send nothing; they are recorded as `legacy:<hash of session id>` rows **only from their sync requests** (an `<img>` or WebSocket carries no header from any client), and a legacy row is retired when its session later identifies itself.

**P3 (client speaks projects; P7b: writes natively).** `CLIENT_SCHEMA` is 7 (`client::PRESET_SCHEMA`: text presets; required by a book while a text of it is in one; 6 = `MANUSCRIPTS_SCHEMA`, P9c: every surface follows the open manuscript, required by a binder book with two or more live manuscripts; 5 = `CARD_SCHEMA` has the scene card, P8b, required by nothing; 4 = `BINDER_SCHEMA` has the binder, P7c; 3 = `NATIVE_SCHEMA` writes natively, P7b; 2 = `PROJECT_SCHEMA` speaks projects). REST `Book.model` is `"project"` for a book the server serves from `project:{id}` (`projects::model_of`; omitted for ordinary books). Such a book opens in project mode (`local_book::Mode::Project`): the client fetches the canonical `project:` document (never seeds one), keeps it in the local store and syncs it like `book:`; the UI reads a book-shaped shadow built from `legacy_view` (**read only** since P7b), and every structure and metadata edit (chapters, notes, facets, link index, collapse, typography, calendar, span rule; the last three send no REST `PUT` beside it and say "Saved on this device" until sync confirms the project (`AppStore::structure_unsent`), while project settings (title, description, cover) still go through REST, which also updates the account's book list) is a **native tree operation** on the device's copy (`plotweb-web/src/local_project.rs` → `local_book::edit_native`: `plotweb_crdt::project::native`, the same ops the server's REST/MCP writes run, plus the relink, in one `Project::change`), never `apply_legacy_edit`, with **no REST structure write** (a refusal rolls back and shows `local_book::CONFLICT_NOTICE` in the `structure-notice` banner; an op's own refusal, e.g. a move into its own subtree, is only logged). Editors open a node's body by the name its tree record gives (`local_project::body_to_open`), and opening never writes: a bodiless note edits `note:{id}` and names it on the node at its first local edit (the name the server's REST text write gives too, so the structure never conflicts), marking it unsent (and born here if this device named it) whether or not the editor is still open (`local_store::name_pending`; a note that can no longer be named keeps its text as a rescued copy), and syncs from then on, a bodiless top-level node opens read-only with a notice (REST answers it 409); a new chapter/note gets `chapter:{id}`/`note:{id}` when created, and its body waits for the project push that names it (sync's "awaiting structure"). A **closed** book's unsent project (edits made inside the push debounce or offline, then a reload) is sent from any page by a courier (`sync.rs`, "Delivering a closed book's project"): it runs the project exchange on an in-memory copy of the stored document, never writes that document, clears the unsent marker only once the server holds everything stored, then sends the book's closed unsent bodies (and retries them, in a later session too: a closed book has no sweep). Two tabs share one store, so the unsent marker (`_unsent/…`) follows two rules (`sync.rs`, "The unsent marker, between tabs"): the writer stores the content first and then writes the marker, for every stored edit (`content_stored`, web only); whoever delivered a closed document removes the marker first, reads the stored copy again, and puts the marker back unless the server holds all of it (`confirm_stored`). Never clear a closed document's marker any other way, nor act on the absence of a document read with `DocStore::load` (another tab can be replacing it: `load_whole`). Nor may a tab write a document's generation over what another tab stored: every write of a stored structure or body document runs under that document's cross-tab lock (`doc_lock::locked`: Web Locks on web, nothing to take natively; **not re-entrant**, so only the `_unlocked` store primitives inside one) and reads what is stored first (not yet the account's book list, `local_user.rs`, whose entries are rebuilt from server replies; rescued copies take a lock of their own, `_rescue/{doc}`, so two tabs never pick one slot). A structure publish (`local_book::Persister`) merges the stored copy into the open book's copy (shown, counted unsent, sent) unless it shares no history with it; changes a 409 rescue of this tab left out, and every change descending from one, are not merged by history (`stored_merge`), and for a project the work built on them is carried over by content like the rescue's (`local_book::carry_stored`, through `local_book::rescue`: three-way over legacy views, leaving out the refused nodes, with the other tab's scene cards per node and field (never a key it did not change); only when both copies and their shared state are flat and this tab's own 409 rescue carried its structure, since a node the legacy view cannot show would read as deleted, so for a nested binder book it is keep-and-announce only); a copy not merged whole is kept as a rescued copy and announced, saying some of the other tab's work is only there (counted as kept only once written); a replacement (`Persister::replace`: rescue, server's copy) merges nothing of what it replaced and keeps every copy it replaced in the same step (a stored copy holding more, another tab's work, is taken in and carried like any publish's, under what the replacement set aside) (still owed, with them, if its publish fails), called after the open book's borrow ends. Natively the publish runs inside the `persist` that queued it, so it never borrows the open book again (`merge_into_open`); persist outside that borrow where you can. A body appends to whichever generation is live (`DocStore::append_live`; delta keys carry the tab), compacts with the stored copy merged into the editor (`compact`), and a body another tab replaced (its `{doc}/line` moved) is adopted, never merged into. An open document's confirmed exchange removes its marker, then reads the store again and puts it back (and merges and sends) unless the server holds everything stored (`sync::Confirmed`); one with no copy open here to compare (a body synced headless, a document closed meanwhile) is still cleared without that read. A 409 stops it until the book is next opened (the rescue needs the open book), a 426 holds the book, 403/404/410 stop it for the session (the rollback notice comes at the next open), 401 until the next sign-in; anything else backs off. A 410 on `book:` sync or a `project:` key in heads switches a book mid-session. `plotweb-web/src/replay.rs` replays a device's unsent `book:` work into the project once (`plotweb_crdt::project::{local_work, replay_plan}`, basis `GET /api/books/{id}/sync/frozen-book`; conflicts keep the server's side and are listed in one notice). It starts only after the session's first successful project sync, runs single-flight across tabs (a `localStorage` lease `plotweb_replay_lock/{id}`), never re-adds a node the project already has (live or trashed: skipped and reported, never restored), and writes its marker `_replayed/book:{id}` and clears the `book:` unsent marker only once a project round confirms the replayed changes (a 409 rolls it back). An applied replay not yet confirmed is recorded durably (`_replaying/book:{id}`), so one the courier delivers is marked then (`replay::delivered_closed`), and one an earlier session left is settled from the project, never made again. If the book is later served from `book:` again (P4 rollback), a local `book:` copy with nothing beyond the marker's heads is replaced by the server's and the marker cleared (`local_book::legacy_copy_after_replay`), so already-replayed work is never pushed again over the fold-back; a copy that moved since is kept and logged. The server validates every pushed `project:` (`project::check_push`, 409 `invalid_project_write`, nothing stored; an unreadable owner record answers 500, never 409). On a 409 the client keeps its whole copy as a rescued copy, takes the server's, and carries its own work onto it again (`local_book::rescue_onto`: three-way over the history both share; the structure only when its copy, the shared state and the server's copy are flat and the legacy edit is taken, else the server's structure is kept whole and this device's structure work set aside with one plain line; its scene cards per node and field either way, P8b), leaving out only genuine conflicts and the nodes that refusal named, listed in one notice (after 3 refusals a session the copy is set aside whole; the rescue viewer shows a set-aside `project:`/`book:` copy as the chapters and notes it held). A replay or rescue that runs again over its own result reports nothing (theirs == ours is never a conflict). A replay that cannot be made (the project is no longer flat, the legacy edit is refused, or the work cannot be read against the frozen copy) is **set aside** once (P7b, `replay::set_aside`): the device's `book:` copy is kept as a rescued copy, one notice, and the replay marked done (never "tried again" every session). The legacy adapter is left only to the replay and the 409 rescue, whose inputs are legacy diffs. Rollback awareness: a `project:` the server stops serving (403/404) for a book REST still serves as `book`, or a book opened as `book:` while the device holds unsent project changes, shows a notice and keeps the local project (a deleted book or an auth failure says nothing); a project the server cannot check answers 500, never 404; the server logs every unflagged book whose project moved past its seed at boot (`projects::rollback_warnings`): fold those back before unflagging. Test hook: `localStorage.plotweb_client_schema` / env `PLOTWEB_CLIENT_SCHEMA` lowers (never raises) the reported schema; e2e uses it to play older builds (`e2e/tests/projects.spec.ts`, `upgrade-gate.spec.ts`). A project-backed book requires schema 2, and 4 with its binder on (`binder::REQUIRED_SCHEMA` = `BINDER_SCHEMA`), which since P7d is every book, and 6 while that binder book's project has two or more live manuscripts (`client_gate::several_manuscripts`, decided once per write of the project, P9c), and 7 while a text of it is in a text preset: any older build is held everywhere until updated, and shows "needs update" in Devices. The e2e suite runs against a server with no switch variables (every book in the binder), with `npm run test:flips` and `npm run test:git` for books that move between documents or cannot have a project; its harness labels the specs' own REST requests with `CLIENT_SCHEMA` read from `plotweb-common/src/client.rs` (`e2e/playwright.config.ts`). Modes and known failures: `e2e/README.md`.

Every book-scoped sync endpoint asks `client_gate::refuse` right after the ownership check: a client whose schema is below `client_gate::required_schema(state, book_id)` gets `426 {"error":"upgrade_required","required_schema":N}`. That is **2 for a project-backed book** (P2, below) and 0 for every other, raised (never lowered) by `PLOTWEB_REQUIRE_SCHEMA` if set (tests use `state.client_gate.set_book`). The `client_gate::rest_gate` middleware (inside `client::track`) gives the same 426 to a **session-authenticated write** (POST/PUT/PATCH/DELETE under `/api/books/{id}`, not sync) to a project-backed book the user owns (not for `PLOTWEB_REQUIRE_SCHEMA` rules, which gate sync only; the client's `api.rs` takes a REST 426 as the same hold, `sync::hold_book_for_rest`, so an autosave reads "Saved on this device" and a structure action reports `api::HELD_MESSAGE` under the banner); bearer/MCP requests, `/api/beta/…` routes and every read are never gated (the client needs its reads for the banner). The client answers a 426 by holding the whole book (`sync.rs`, "The upgrade hold"): every document of it goes to `Phase::Upgrade`, no further request for it is made this session, nothing is replaced or unregistered, edits keep landing in the local store and are counted (`_unsent/…` keys) for the "needs a newer PlotWeb" banner. A reload starts over.

## Project-backed books (phase P, P2 + P4; every book, in production since 2026-12-11)

**The switches since P7d** (`cutover::parse_switch`; table in `docs/phase-p7-binder.md`, "P7d").
Unset, empty, `*` and a missing `@file` all mean **every book**; `off` means none (for the
projects list, the rollback); `off,<ids>` means only those. A bare list of ids limits
`PLOTWEB_PROJECTS_BOOKS`, but is **no limit** for `PLOTWEB_BINDER_BOOKS` (production named five
there). A server with no data at all and no `PLOTWEB_CUTOVER_BOOKS` is cut over and frozen at its
first boot; one that has data and no F6 marker stays as it was and says what to set.

`PLOTWEB_PROJECTS_BOOKS=<ids>|*|off|@file` (`@file` is re-read when it changes, for e2e: `cutover::SwitchFile`; missing = unset, while one that says nothing (empty, being rewritten) or cannot be read keeps the value in force, with a log line) flags books whose live structure is `project:{id}` instead of
`book:{id}`. A flagged book is project-backed when it is also cut over (every book under F6) and
its creation was not refused (`AppState::is_project_book`). All of it is in
`crates/plotweb-server/src/projects.rs`.

- **Pre-projects backup first (P4)**: **no project is created unless a backup taken before it
  covers its book** (`projects/backup.rs`; copy/fsync/marker code shared with F6 in
  `src/backup.rs`). The marker `{backups}/pre-projects.json` lists every backup with what it
  `covers` (book ids, or `"*"`). At boot (`boot_state`, before the stores open) a **full**
  backup (canonical store incl. `_history/`, rhypedb, SQLite) is taken into
  `{backups}/pre-projects-<UTC>/` only if a flagged book with a `book:` doc but no project is
  covered by none; nothing flagged (empty, or a missing/empty `@file`) takes nothing. At runtime
  (a book flagged later via `@file`, or created flagged) an uncovered book gets a
  **canonical-store** backup first, taken before its project lock (`projects::cover_unlocked`
  → `Projects::cover_blocking`, one at a time); it is best-effort (open store, checked by file
  count and bytes only), so production flips by env var plus restart, and `@file` flips are for
  testing. So a canary flip
  and a later `*` flip each get a fresh copy. A failed backup leaves every uncovered flagged book
  on `book:`, ungated (`AppState::is_project_book` false). **A failure, at boot or at runtime,
  is tried again without a restart** (P7d review): at the next request that touches an
  uncovered book, at most one attempt a minute per process and kind (`backup::Pace`,
  `RETRY_EVERY`), free space checked before any copying, no partial directory left, one log
  line an attempt. No project is ever made without a covering backup. Books that already have a project need no backup: an unreadable or lost
  marker never un-serves them (an unreadable one is kept as `pre-projects.json.unreadable-<UTC>`
  when the next backup is recorded).
- **Created once, by the server**: `projects::ensure` runs `project_from_book` on the current
  `book:` doc under the `project:{id}` lock, only if the store has no trace of a project doc
  (any key under `project:{id}/`, so an unparseable manifest counts; never re-seeded), and logs
  `[projects] book X: created, N repair(s): …`. `projects::boot` decides every book before the
  server opens (after it, lazily on first touch; a new flagged book at creation). A
  `MigrationRefusal` leaves the book on `book:`, ungated, until the next boot or until its flag
  status changes (an `@file` re-read that unflags or re-flags it; then it is decided again).
- **In-step record** `_projects/{id}/seed` (P2's seed record, extended): `book:`'s heads and
  the project's heads at the last moment `book:` read exactly as `legacy_view(project)`, with
  `how` (seed / fold-back / catch-up / matched). `projects::has_project` (the lock-free tools)
  treats a project as current only while `book:` is at the recorded heads.
- **Rollback = fold-back (P4)**: a book with a project that is not project-backed (flag `off`
  at boot or in the `@file`) gets what `book:` can show of it (`projects::foldable`:
  `legacy_view` less nodes whose body names a document other than `chapter:{id}`/`note:{id}`) written into `book:`
  (only if it differs from the normalized `book:`) before `book:` is read or written, and the
  record moves. Nodes `book:` cannot show (nested under chapters, other manuscripts, unreadable
  locs, `node:` bodies) stay in the project only, named in a `FOLDED BACK ONLY PARTLY` line
  (never "nothing lost"); a catch-up never removes them (only ids `foldable` shows count).
  If `book:` itself moved past the in-step point it is refused loudly (`NOT FOLDED BACK`),
  nothing is overwritten, and `book:` is served as it is.
- **Re-flag = catch-up, never re-seed (P4)**: a flagged book whose `book:` moved past the
  in-step point has its project's keys copied to `{backups}/project-catchup/<id>-<UTC>/`, then
  `book:`'s structure applied to the **same** project as one legacy edit (`prepare_book_edit` +
  `apply_legacy_edit`, keep-unmentioned rule), so trash/`took`, recovery flags and settled locs
  survive. An adapter refusal, an unreadable project, or both documents moved and different
  refuses the book (`NOT switching … needs a decision`): on `book:`, ungated, project untouched.
- **Race-free (P4)**: which document is live is decided only under the `project:{id}` lock
  (`projects::decide`, which also runs any create/catch-up/fold-back owed and returns a
  `Decision` holding the locks; work under it runs in `Decision::scope`, where `projects::mode`
  answers the held decision and a nested `decide` is a debug assertion: one decision per lock
  hold, e.g. a checkpoint restore threads its decided `Live` down to its captures); every writer
  of either structure document (REST seams, `book:`/`project:` sync rounds and adoption,
  checkpoint capture/restore) holds that lock for its whole decide-and-write, and readers ask
  `projects::mode`. **Lock order: `project:{id}` then `book:{id}`**, never the reverse.
- **`book:` is the rollback copy**: nothing writes it while the project is live.
- **Native writes (P7a)**: for a project-backed book every REST notes/chapters/import/book-meta
  write and every MCP note write is a tree operation (`src/native.rs`), run by
  `projects::edit_native` (one `Project::change`, links relinked, saved only if it moved) from
  `routes::edit_cutover_structure`'s project branch; the adapter is no longer used there. The
  legacy meanings stay: `/chapters` = the primary manuscript's top level (reorder stays
  lenient), `GET /notes` = the notes tree; a "note" for the other note routes is any live
  node that is not included (chapter-local excluded nodes too), its body read by the name
  its node gives (read and written: `routes::body_target`, never `note:{id}`/`chapter:{id}`
  built from an id; a bodiless note gets `note:{id}` named in the same change, a bodiless
  top-level node refuses text 409). A server-made note body is always `note:{id}`. Flat parity:
  `tests/native.rs`. `check_push` also refuses a node with two bodies, a renamed or removed
  body, and a new body not named after its node, and (P8a) a freshly written card key naming no
  node, or a node with a card the writer saw have one (its role op is in the writing change's
  history; a concurrent role is never refused) (`CardTarget`: `pov`, `setting`, `cast:{id}`),
  or of the wrong shape (`CardValue`: a cast
  order not a non-negative integer, a synopsis not a string of ≤ 2,000 chars, a status not a
  string of ≤ 32 bytes); a card on a role-less node is not refused.
- **A note's link index is kept on the device, and derived again on the server**: the index
  lives in the project, the text in its body document, and a device that stored the text but
  not the index (a reload within its save's delay) used to leave every device without the
  note's edges until its next edit. **Client** (`local_project::keep_until_stored`): a note
  save that moved the project is also kept in `localStorage` (`plotweb_note_save/{book}/{note}`,
  written before the save returns; an IndexedDB write issued as the page goes is lost with
  it, even committed at once, and the project's own snapshot takes several round trips),
  and forgotten once the project is stored (`local_book::on_stored`) if still the latest.
  The entry holds the heading, what the note held just before the save (`Was`: title,
  colour, a digest of its index), the project's heads after it, when and by whom; **never
  the text**; at most `KEPT_MAX_BYTES` (else it goes to the store only). At the next open a
  kept save is made again (`apply_queued_note_saves`) unless the project holds those heads,
  and only where nothing changed since: the title/colour only if the note still has a
  `Was` value, the index derived again from the note's **stored body** (never a copy) only
  if the index is still one it had; never refused for age. Two saves of one note before
  either is stored are one entry (`QueuedNoteSave::merged_onto`: later edits over earlier,
  `Was` the union). A save made while the project was loading is kept the same way in the
  store (`_note_saves/{book}/{note}`), never aged. Only `localStorage` is swept:
  `sweep_kept_saves` removes entries past `KEPT_FOR_SECS` (24 h) at every sign-in, and
  `sweep_kept_saves_of_missing` (the dashboard) the account's entries for books
  `POST /api/books/missing` names missing (never on `GET /api/books` alone, which answers
  `[]` on a store error). The desktop has no `localStorage`: its saves go to the store only (no reload
  to survive there). The book page
  flushes the open note and a waiting chapter title on `pagehide` and on `visibilitychange`
  to hidden (`flush::flush_on_hide`). **Server** (`src/note_index.rs`), the backstop: a synced body update
  or a checkpoint restore that rewrote a body marks it; once quiet (`note_index::QUIET`, 5 s)
  a background pass, under the project lock (`projects::decide`), reads the project first and
  stops there unless a live node the note editor writes (`native::edits_as_note`, which the
  client's `binder_model::opens_of` also asks) names the body: a chapter's prose is never read
  and never writes the project (remembered per book by `sync::project_writes`, so not even
  the project is read again). Otherwise it reads the canonical text (this book's bodies only)
  and runs `native::reindex_body` (the device's derivation, `set_note_links`) in a change of
  its own, **not** `native::apply` (its relink would re-resolve every node against the
  server's copy), writing that note's `links` only, only where it differs; an edge the
  server's copy leaves unresolved keeps the id the stored index gives the same token
  (`NoteLinks::keeping_resolved`: a node made on a device whose structure has not arrived),
  and only that edge. No checkpoint. Tests:
  `tests/note_index.rs` (counts project writes, project reads and body reads), e2e
  `notes-sigils.spec.ts`.
- **Binder switch (P7a; on for every book since P7d; `src/binder.rs`)**:
  `AppState::is_binder_book` = project-backed, not switched `off`, and covered by a
  **pre-binder backup** (`{backups}/pre-binder-<UTC>/`, marker `pre-binder.json`; P4's
  mechanism via `projects::backup::Kind`: full at boot for an uncovered book; a book made
  later gets one of **its own documents only**, before the project lock). No book is switched
  on without it; a failure, at boot or at runtime, leaves the book without a binder (read-only
  in the client) and is tried again at an uncovered book's next request, at most once a
  minute (`backup::Pace`, as for the pre-projects one), and at the next boot. A book with its binder on requires client
  schema 4 (sync and REST writes) and reads `Book.binder = true`. Every card's "edited" counts
  note edits (Q5). **Switched on once, not flat, stays on** (§3.2's guard): such a book gets a
  record `_binder/{id}` (`{"since","how"}`) in the canonical store and, once its project
  `check_legacy` refuses, keeps its binder **and stays project-backed** whatever either
  variable says (logged `[binder] book X stays on: not flat (…)`). A book never switched on is
  never held, however it is shaped. Cheap: the record is read once per process, flatness once
  per write of the project (`sync::project_writes`, counted by `sync::put_manifest`; at boot in
  `spawn_blocking`). An unreadable project keeps the last decision, with none the record
  decides; an unreadable record counts as absent. Boot lines `[binder] …` after `[projects]`;
  the one to check is the last, `[binder] boot: N of M book(s) have the binder; K open
  read-only`. Tests: `tests/binder.rs`, `tests/switches_boot.rs`.
- **The binder UI (P7c; the only sidebar since P7d)**:
  `plotweb-web/src/pages/book/binder.rs`, a bottom sheet at ≤768px. The old chapter list,
  chapters pane list and notes Tree view are gone; the notes' timeline, filter bar and calendar
  are a page opened from the button on the Notes header (`panes/notes.rs`, `#timeline-pane`), and
  the filter is shared with the binder's Notes. Rows, the drop table, numbering and refusal texts are pure code in
  `plotweb-web/src/binder_model.rs` (`store.binder: Option<BinderView>`, rebuilt from the
  device's project after every write); the ops are `plotweb_crdt::project::binder`
  (create with the body named at creation (`note:{id}` anywhere in the notes tree), every
  role-less node that comes to be included (move, include, restore) taking the role of its
  depth in the same change, Undo's `move_back`/`delete_back` taking those roles off again (only ones still as given), cut, keep
  here, exclude, role (never taken off an included node), numbered, delete/restore, level
  stack, numbering), called through `local_project::binder_*`. A node with a role or an
  included one opens in the chapter editor (`GET /chapters/{id}` serves any live node
  with a body on a binder book), only a role-less excluded/note one in the note editor
  (`binder_model::opens_of`). The export dialog offers a binder book's top-level sections
  only (a nested scene goes with its chapter, as the server's export does). `store.chapters` for a binder book is the included
  sections (`GET /api/books/{id}/sections`, any owned book: `manuscript::chapters`), so
  Find, export's list and Preview see nested scenes (re-read, with the word counts, after a
  history restore, never `/chapters`); word counts come from
  `/word-counts`. History shows restore errors in the dialog and a BeforeRestore
  checkpoint's aside passages (binder books only). Tests: `binder::tests` (crdt),
  `project_props::binder_ops_on_two_devices_converge_and_every_push_is_accepted`,
  `binder_model` unit tests, e2e `binder*.spec.ts`.
- **Every tool sits beside what it acts on** (`pages/book/tools.rs`, what each does, once):
  Typography on the project's title row, New manuscript on the Manuscript header, Timeline and Connections on
  the Notes header, Beta readers and the new chapter's **+** on each manuscript's row, Preview on
  every included chapter and scene (`BinderRow::previews`; over the word count on hover or
  keyboard focus, in the ⋯ menu for touch). The strip at the bottom keeps Layout, History, Theme,
  All projects and the sidebar's collapse button; the tools rail, which stands in for the hidden rows, has every tool; Sign out
  is there, in Settings and on the dashboard. A row's buttons are siblings of the draggable
  `.brow`, never inside it. The number on Beta readers is that manuscript's unresolved feedback,
  the agent's included (`binder_model::feedback_waiting`, one memo per change of the feedback,
  links or structure, from what the page already fetched: never a request or a tree walk per row).
- **A book without a binder opens read-only (P7d; `pages/book/plain_list.rs`)**: the server has
  none for it (refused migration, failed backup, rollback, git, an older server), or its
  project is not on this device, or the device stores nothing. A plain list of everything it
  holds but the trash (excluded nodes marked), each title opening an
  editor that takes no typing, and a notice saying why (`Why`). Structure writes are refused in
  one place, `local_book::edit_native`. Bodies still attach and sync, so unsent text is shown
  and delivered. Never add a second way to write structure for such a book.
- **A book page and late answers (`plotweb-web/src/open_page.rs`)**: the store's signals are
  shared by every page, so each book page has a token. `local_book::open_page` takes it and
  clears what the last page showed; **every callback of a fetch made by the page starts with
  `state.live()` / `open_page::is_current(page)`**, and `BinderView.book_id` ties a binder to
  its project. A fetch that failed for passing reasons is retried with `open_page::retry`
  while the page is open (and on `online`), never past it.
- **Seams**: `routes::cutover_structure` serves `legacy_view(project)` (an unreadable project is
  `None`, never the stale `book:`); `routes::edit_cutover_structure` runs the edit through
  `plotweb_crdt::prepare_book_edit` (same relink/keep-unmentioned rules as `book:`) and
  `apply_legacy_edit` under the project lock. Adapter refusals (`DidNotLand`, `Stale`, `NotFlat`…)
  are `CanonicalWrite::Conflict` → **409** `routes::CONFLICT_ERROR`, never 500. F5-era git-first
  writers, checkpoints (`read_structure`, `restore` via `projects::edit_held`), the mirror
  (legacy view into git), book delete (archives the project and every body it names; refused
  with 500, nothing removed, if the project exists but cannot be read), import (a refused
  import removes the bodies it wrote), and the
  lock-free tools (F6 catch-up, backfill, shadow, reconcile, F3 times: keyed on the project doc
  existing) all go through the project or skip `book:` with a log line.
- **Sync**: doc type `project` (Automerge, same §D8 guard), membership = `project:{id}` plus
  every `nodes[].body` (`chapter:`/`note:`/`node:` ids, live or trashed; kind from the project).
  `/sync/heads` lists `project:{id}` and live bodies (unclaimed ones too), never `book:`. `book:{id}` answers
  **410** `{"error":"moved_to_project","project":"project:{id}"}` to a schema ≥ 2 client.
  While rolled back, `project:{id}` answers 404 (P3 client: rollback notice, local project and
  unsent work kept; they merge again after the re-flag's catch-up, same document).
- **Audit**: `PLOTWEB_PROJECTS_AUDIT=on` migrates every book in memory at boot, writes nothing,
  and logs repairs/refusals/`legacy_view == normalized` per book plus
  `[projects] audit: N books, R repaired, X refused`.
- **Tests**: `tests/projects.rs`; `PLOTWEB_TEST_PROJECTS=1 cargo test -p plotweb-server` reruns
  the whole suite with every book flagged and a schema-2 client header (`TestApp::flag_projects`,
  which runs the boot-time backup pass; `tests/projects_boot.rs` drives `boot_state`'s env
  wiring; `flag_projects_without_backup` /
  `take_projects_backup` for the gate tests). The flip runbook (audit, Devices, flag `*`,
  boot lines, rollback, re-flag) is in `docs/phase-p-projects.md`.

## Body ownership (`crates/plotweb-server/src/owners.rs`)

Every body document (`chapter:`/`note:`/`node:`) belongs to exactly one book, recorded in the
canonical store as `_owners/{doc_id}` (`{"book","since","how"}`). A structure document is
client-written, so naming a body proves nothing: a body another book owns is **not a member**
(sync 404, as for any non-member; not in `/sync/heads`), reads as absent through
`read_canonical_body`/`cutover_body`/word counts/times (REST, export, beta, MCP), is refused by
`apply_cutover_body` and checkpoint restore, skipped by checkpoint capture, and is neither
archived nor deleted with another book. An owner record that **cannot be read** is never
"absent" (`owners::Ownership::Unreadable`): REST/beta/MCP reads answer 500, checkpoint capture
fails (never records `""`), sync answers 500 (not 404, which would make the client unregister
it), and claims, writes and delete are refused. Claims: first claim wins, never moved between
existing books. Made at every boot by `owners::backfill` (every book's current structure, books
oldest first, a body two books name logged and kept by the first, a record naming a deleted book
handed to the book naming it now, an unreadable record rewritten when exactly one book names the
body and otherwise left and counted as an error), after every server-side structure write (`routes::claim_book_bodies`),
by `apply_cutover_body`, and by sync membership for a body nobody owns yet (a chapter made on a
device, first pushed). A duplicated manuscript's bodies (P9e) are new documents claimed for the
same book by `apply_cutover_body` as they are written, and released again if the copy is refused. A book delete releases its records. Tests: `tests/owners.rs`.

## A body the server cannot read (`crates/plotweb-server/src/stored_body.rs`)

A stored body is read in one place, `stored_body::read`: `Absent`, `Whole`, or `Damaged` (a manifest
that does not parse, one half without the other, bytes that do not decode, or bytes that are not
the ones its manifest names and do not cover the `state_vector` it records). Damaged is never
absent and never empty.

- **One damaged text does not close the project.** `/chapters`, `/sections` and `/notes` take
  `?unreadable=mark` (what the client asks): the item is listed with `"unreadable": true` and
  empty `content` (`plotweb_common::Listed`; `/notes` lists the ids in `unreadable`). Without it
  they answer 500 as before, since an older client would take the empty `content` for the text.
  **Whatever hands text on refuses** (export, beta, `/reader`, MCP reads, checkpoint capture,
  *Duplicate as draft*): never a book with a hole in it. `/word-counts` gives the last count kept,
  or leaves the body out.
- **By itself, only a device's copy takes its place, by sync** (`stored_body::accept`, for `/update` and
  `/adopt`): it must decode, miss nothing it depends on, and hold text, unless it covers the state
  the manifest recorded. REST text writes and imports onto it stay refused (`reconcile --prefer git`, run by hand before the freeze, replaces only what it could set aside). There is
  nothing left to merge with, so another lineage is accepted, and devices of the old one meet the
  ordinary 409 and carry. The damaged keys are copied to `_quarantine/{doc}/damaged-<UTC>/` first,
  and nothing is replaced if that fails; they are never deleted. The reply says how the copy
  compares with what was lost: `{"restored":"whole"|"older"|"unknown"}`.
- **The author's own restore from History may too** (`sync::restore_body_content`, called by
  `checkpoint::finish_restore` and nothing else): same quarantine first, nothing replaced if it fails.
  What it writes is a new document (epoch + 1, the old lineage, `synced_at` set), so a device still
  holding the lost text gets the ordinary 409 and carries or keeps its work; `body_apply_told` refuses
  (409) a whole unrelated document sent to a rebuilt body (`stored_body::stands_apart`), for a device
  that had asked before the restore. When the manifest was lost with it the lineage is
  `stored_body::LOST_LINEAGE`, never sent. A version with no text for that body does not replace it (the
  restore says which chapter it could not do). The checkpoint taken just before (`BeforeRestore` only)
  marks such a text `SnapChapter::unreadable`, with no hash and no heads: read as 404, listed and
  diffed as "could not be read", never restored as a blank; every other capture still fails on it. A
  store error (as opposed to damage) is never marked nor replaced. A chapter the version lacks is not
  removed while its text is damaged, and a damaged text *outside* the manuscript that the version
  brings back (notes, trash) still refuses the whole restore, since it cannot be kept aside.
- **Not told apart, on purpose**: a body whose files are *all* gone reads as never sent, and a disk
  read error is refused but never opens the way for a device's copy.
- **In the client** (`plotweb-web/src/unreadable.rs`): the marked nodes of the open project. Such a
  node opens from this device's stored copy, edited and synced as ever; with none, nothing is
  seeded or stored (`NotAttached::Unreadable`) and `.text-unreadable` stands where the text would
  be, with no formatting toolbar, until the text is readable again. **Never seed an editor from a marked node's `content`.**
- **A device with nothing unsent puts a closed body back only if** (`local_store::may_put_back`)
  its stored copy is marked as sharing the server's history, has no `{doc}/seed` left, reads to the
  last byte and holds text, and the book syncs and is not held. It is then marked unsent and
  delivered like any other. An older copy is safe to send: it is the same history, so a device
  holding more merges the rest in at its next exchange. A copy the device made from REST text is
  not sent unasked.

## An agent writing in a note (`crates/plotweb-server/src/note_text.rs`)

`edit_note_text` is the only way the server itself changes the text of a body that is already
there, other than a checkpoint restore. It appends Markdown, or replaces one passage that is in
the note exactly once and within one text block. **Never a whole body, never an empty note**:
notes have no version history. `plotweb_crdt::edit_note_text` (pure) reads the stored yrs document
into the model, builds anew only the block concerned and records the difference on the same
history, so a device's unsent typing merges with it; what was written is read back before it is
stored. The server holds the project lock for the whole of it (`agent_may(WriteBody)` on that tree:
nothing included, **nothing with a role**, so no excluded or cut scene; unknown nodes fail closed),
then the body's lock; a foreign or unreadable body is refused; a note with no body gets `note:{id}`.
Then the link index at once (`note_index::reindex`), "edited" by the body's own date, and the
checkpoint mark. An edit whose text already stands in the note is refused ("already holds this
text"): that is how a call repeated after a lost answer is noticed. A REST save of a cut-over
note's text stays dropped (`canonical_is_authoritative`). The author hears `WsMessage::NoteWrittenByAgent` on
their own channel: the page says "Claude (AI) wrote in the note …" and exchanges that body at once if a
pane has it open (otherwise the 20 s poll or the sweep brings it, as on the desktop, which has no
socket). Nothing stored marks a note as written in by an agent.

## Connecting an AI agent

Create a token in Settings (gear on the dashboard; optionally limit it to some books), then point any MCP client at `/api/mcp` with it:

```bash
claude mcp add --transport http plotweb https://<host>/api/mcp \
  --header "Authorization: Bearer pw_..."
```

The agent can read, search and count the manuscript (scene cards included, read only), leave review comments on exact quotes, reply to feedback, create and organise notes, and add to a note's text or replace a passage of it. It cannot write prose, nor a scene card or a scene's time. It cannot rewrite or empty a whole note. Revoking the token in Settings cuts the agent off immediately.

## Build & Run Commands

```bash
# Backend (from repo root)
cargo build                    # build server
cargo run                      # run server on :3000

# Frontend (from plotweb-web/)
trunk serve                    # dev server on :8080 with proxy to :3000
trunk build                    # production build to plotweb-web/dist/

# Both must be running for local dev:
#   Terminal 1: cargo run          (API server, port 3000)
#   Terminal 2: cd plotweb-web && trunk serve  (frontend, port 8080)

# Tests
cargo test                     # all workspace tests (incl. server HTTP integration tests)
cargo test -p plotweb-import   # import crate tests only (markdown chapter detection)
cargo test -p plotweb-server   # server integration tests (tests/*.rs drive the real Axum app)
cargo test -p plotweb-server --test server mcp::   # one file of them (tests/mcp.rs)

# Faster local links (optional, Linux): route host-target links through mold.
# Writes .cargo/config.toml, which is GITIGNORED — see "Linking" below.
./scripts/setup-mold.sh        # enable;  --disable to remove

# End-to-end (Playwright, browser): builds the SPA + server over a temp data dir
cd e2e && npm install && npx playwright install chromium-headless-shell
cd e2e && npx playwright test

# Native desktop build (same frontend, rinch's winit/wgpu shell instead of the DOM)
cd plotweb-web && cargo build            # host target; `--target wasm32-...` is web
cd plotweb-web && ./target/debug/plotweb-web
```

The frontend targets **web and desktop from one codebase** — see
`plotweb-web/src/rinch_backend.rs` (rinch-web on wasm / rinch natively) and
`src/platform.rs` (browser-only APIs, `None` on native — `web_sys::window()`
*panics* off-wasm rather than returning `None`, so never call it directly in
shared page code). Linux desktop builds need the GTK dev stack
(`libgtk-3-dev libfontconfig-dev`); the native app reaches the server via
`PLOTWEB_SERVER` (default `http://127.0.0.1:3000`).

## Linking (mold)

Host Linux builds can link through **mold** instead of GNU ld — worth it here
because the debug binaries are ~320 MB each and `cargo test` links ~20 of them.
Run `./scripts/setup-mold.sh` once per clone (needs `mold` and `clang` on PATH).

The generated `.cargo/config.toml` is **gitignored on purpose**. jkbase builds
this repo in a sealed, offline buildpack VM that we cannot install packages
into, so a committed config demanding mold would fail the deploy at link time
with no way to fix it from here. mold stays a per-developer opt-in.

Only `x86_64-unknown-linux-gnu` is configured; `wasm32` links with rust-lld and
is deliberately untouched. `./scripts/setup-mold.sh --disable` reverts it, and
the script refuses to overwrite a `.cargo/config.toml` it did not write.

## Desktop releases (downloads)

`.github/workflows/desktop-release.yml` builds the desktop app for Linux
(AppImage + tarball, on ubuntu-22.04 for an older glibc) and Windows (a portable
`.exe`, static CRT, icon from `plotweb-web/build.rs`) and publishes a GitHub
Release when a `desktop-v<version>` tag is pushed; the tag must equal
`plotweb-web/Cargo.toml`'s `version`. PRs touching the desktop build's deps or
packaging get a build-only run. Settings → **Desktop app** (web only) links to
`releases/latest/download/<asset>`, so the asset names in the workflow are a
contract with `pages/settings.rs` (a test pins them).

A release build is self-contained: it defaults to `https://pw.lostconnection.dev`
(debug builds: `127.0.0.1:3000`; `PLOTWEB_SERVER` at runtime or
`PLOTWEB_DEFAULT_SERVER` at compile time override), embeds its images, and writes
its own log (`src/desktop_log.rs`) to `$XDG_STATE_HOME/plotweb/` or
`%LOCALAPPDATA%\PlotWeb\logs`. Data lives under `platform::native_data_dir()`
(`%LOCALAPPDATA%\PlotWeb` on Windows). Builds are unsigned: SmartScreen warns.

**The app updates itself** (`plotweb-web/src/update/`, native only; DEPLOY.md, "Desktop
updates"): a signed manifest (`PlotWeb-update.manifest`, Ed25519, signed in the release job
by `scripts/sign-desktop-update.sh`) names the version and each file's platform, size and
hash; `plotweb-web/update-key.pub` holds the public key (**empty = no updates**, until the
user has run `scripts/desktop-update-key.sh`). `machine.rs` is the state machine: the staged
build is **started from the staging directory by the old one and replaces the installed file
only once it has stayed up**, so what a launcher points at has always started here before.
Every state is written before its step. `state.json` and the `PLOTWEB_UPDATE_TRIAL` hand-over
are read by the versions on both sides: add to them, never change them, and never remove
`update::at_start`/`mounted`/`closed` from the app (the old version ends a build that never
says its page is up). Only a tag build (`PLOTWEB_SELF_UPDATE=1`) replaces itself.

## Driving the native app (rinch MCP)

The desktop window can't be driven by Playwright. Build it with the opt-in
`debug-mcp` feature and rinch's MCP server takes over that role — screenshots,
DOM queries, computed styles, click/type/key, caret positions:

```bash
cd plotweb-web && cargo build --features debug-mcp   # NEVER for release: opens a control port
RINCH_DEBUG=1 ./target/debug/plotweb-web              # registers in ~/.rinch/debug/{pid}.json
```

The feature only compiles the debug interface in; since rinch #2481 it starts
only when `RINCH_DEBUG=1` is set (no registry file appears without it). Point
`XDG_DATA_HOME` at a scratch dir when smoke-testing against a temp server, or the
app opens this machine's real local-first document store.

`.mcp.json` registers `rinch-mcp-server` from the sibling rinch checkout
(`../rinch`, the same layout DEPLOY.md's co-dev `[patch]` assumes), so build it
once with `cargo build -p rinch-mcp-server` in that repo. Then `list_apps` →
`connect` (or `launch`) drives the running window.

The server is a **lib + bin**: routing/state live in `crates/plotweb-server/src/lib.rs`
(`api_router`, `build_state`, `test_router`); `main.rs` is a thin wrapper that adds
env-based state and static-file serving. Integration tests in
`crates/plotweb-server/tests/` build the app in-process via `tower::oneshot` over
tempdir SQLite/rhypedb/git stores (see `tests/common/mod.rs`). They link as **one binary**:
a new file is declared in `tests/main.rs` (a test there fails if it is not), and only one that
sets environment variables gets a `[[test]]` of its own. E2E lives in `e2e/`
(see `e2e/README.md`); the `RHYPEDB_DATA_DIR` env var (default `data/rhypedb`)
points the metadata store at a directory.

## Environment Variables

| Variable | Default | Purpose |
|----------|---------|---------|
| `DATABASE_URL` | `sqlite:plotweb.db` | SQLite database path |
| `DATA_DIR` | `data/books` | Per-book directories: frozen git archive (since F6) and images |
| `PLOTWEB_CRDT_DIR` | `sync::DEFAULT_CRDT_DIR` | Canonical store: the live copy of every book |
| `PLOTWEB_BACKUP_DIR` | `backups/` beside `DATA_DIR` | F6 backup, marker `pre-f6.json`, deleted books' directories; P4's `pre-projects-<UTC>/` + `pre-projects.json` and `project-catchup/`; P7a's `pre-binder-<UTC>/` + `pre-binder.json` |
| `PLOTWEB_F6` | on | `off` skips the F6 transition (server stays F5); no effect once the marker exists |
| `PLOTWEB_INBOX_ACCOUNTS` | unset = **nobody** | Who may read and answer every report users send: account ids, comma- or space-separated, or `@/path` read at every check (missing = nobody). A username is ignored, and the boot log (`[reports] …`) then gives the id of the account holding it |
| `PLOTWEB_REQUIRE_SCHEMA` | unset (off) | Upgrade gate rules: `<book id>=N` / `*=N`, comma- or space-separated, or `@/path` to a rules file re-read when it changes (missing = off). Sync for a matching book answers 426 to clients below schema N. Leave unset in production until P2/P4 |
| `PLOTWEB_CLIENT_SCHEMA` | unset | Desktop client only, test hook: report a *lower* client schema (e.g. `1` to play a pre-P3 build) |
| `PLOTWEB_PROJECTS_BOOKS` | unset = **every book** | Books whose live structure is `project:{id}`: `*`, `<id>,<id>` (only those), `off` (none: the rollback), `off,<ids>`, or `@/path` re-read when it changes. They require client schema 2. A book gets a project only once a pre-projects backup covering it exists (taken at boot, or before a runtime creation; listed in `pre-projects.json`). `off` folds flat books back into `book:`, where this build shows them **read-only**; a book that had its binder and is not flat stays a project. **Never to be emptied to roll back** (empty = every book). An entry that is none of these (a typing mistake) is ignored with a loud boot line, and alone reads as unset; the same for `PLOTWEB_BINDER_BOOKS` and for the files. A list that names some books logs at boot how many of the server's books it leaves out (loud when any). A file that says nothing or cannot be read keeps the value in force (write `*` for every book); a missing one is unset. Quotes are dropped. Runbook in `docs/phase-p-projects.md` |
| `PLOTWEB_BINDER_BOOKS` | unset = **every project-backed book** | Books with their binder on: unset, `*` or any list of ids (a list is no limit since P7d, and the boot log says so); `off` = none, so each opens read-only; `off,<ids>` = only those; `@/path` re-read when it changes. Switched on only once covered by a pre-binder backup (full at boot, that book's documents at runtime; `pre-binder.json`). Such a book requires client schema 4 (6 with two or more live manuscripts, P9c; 7 with a text in a text preset), reads `Book.binder = true`, and once not flat stays on whatever this says (`_binder/{id}`, §3.2). Release steps: `docs/phase-p7-binder.md`, "P7d release steps" |
| `PLOTWEB_PROJECTS_AUDIT` | off | `on`: at boot, migrate every book in memory and log what would be repaired or refused; writes nothing |
| `RHYPEDB_DATA_DIR` | `data/rhypedb` | Embedded rhypedb metadata store directory |
| `DIST_DIR` | `../plotweb-web/dist` | Path to built frontend dist/ folder |

## Key Conventions

- Rust edition 2024 (workspace-level).
- IDs are UUID v4 strings.
- The frontend uses `wasm-bindgen` + `web-sys` directly for DOM and fetch — no `reqwest` on the client side. API helpers are in `plotweb-web/src/api.rs`.
- Font settings are stored as JSON text in the `font_settings` column of `books`.
- Stored content shown as HTML goes through `sanitize_html` (`plotweb-web/src/pages/sanitize.rs`): one allow-list of tags and attributes for web and desktop (the desktop parses with html5ever, since a `<style>` reaching rinch-dom restyles the whole app). A new tag or attribute is added there, with a case in its table; a test there writes every node and mark of the editor's schema and fails if any of it is lost.
- Production runs on jkbase (`DEPLOY.md`). **Merging to `main` does not deploy; merging `main` into `release` does.** PRs go to `main`; a release is a PR from `main` to `release`, made only when the user asks, so that several merges go out together (each deploy costs about 20 of a limited number of monthly build minutes: check `jkbase usage` first, and the build itself after, since a green workflow only means the push arrived).
- The `Dockerfile` (port 7919) and `deploy.sh` are legacy and unused.
