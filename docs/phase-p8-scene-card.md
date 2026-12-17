# Phase P, slice P8: the scene card (design pass)

Status: **design agreed, decisions taken** (2026-12-15).
This doc covers what a scene card is and where it shows, how it is stored in the project
document, how scenes join the timeline, the "Appears in" list on a note, filtering the binder
by status and POV, what readers never see, old data, the sub-PRs, the risks, and eight
questions only the author can answer (§10). Background: `docs/phase-p-projects.md` (the P8
row, and decision 5 of 2026-12-09: "no sigils in prose, a structured scene card instead"),
`docs/phase-p7-binder.md` (the binder, roles, the editor rule), and
`design/06-projects-mockup.html` (the Workspace view's `scene()`, `card()`, `note()` and
`timeline()`, and the Phone view).

**In one paragraph.** A scene gets a small card above its prose: who tells it (POV), where it
happens (setting), who else is in it (cast), when it happens, how far along it is (status),
and a one- or two-line synopsis. The card is planning data. It lives on the node in the
`project:` document, beside the title and role, never in the prose, so no export, beta link
or Preview can ever show it. POV, setting and cast point at notes by node id, so renaming a
character changes every chip at once and nothing has to be rewritten. "When" is the very
time field notes already have (`span`, `relative`), so a dated scene sits on the existing
timeline's axis, in a row of its own per manuscript. A character or place note lists every
scene that uses it, across every manuscript ("Appears in"), computed from the structure
document alone. The binder learns to filter the manuscript by status and POV, which P7
left for this slice. Nothing old needs migrating: an empty card is the absence of these
fields.

The running example is the mockup's first scene:

> **Dawn at the marker stones** · *The Salt Road › The Flats › The Survey* ·
> POV **Ines Varga** · Where **The Salt Flats** · When **Y.T. 14, early spring** ·
> With **Tamsin Holt** · `revised` · 2,410 words
> *Ines recounts the marker stones and finds two missing.*

---

## 1. What the author sees

### 1.1 In the manuscript editor

The card sits between the editor's topbar (title, word count) and the formatting toolbar,
under the P7 banners (excluded, cut, beyond the stack), where the mockup's `scene()` puts
its `.chips` row (`plotweb-web/src/pages/book/panes/editor.rs:523` is the topbar, `:550`
the banners). Two lines:

- **A row of chips**, in the mockup's order: *POV*, *Where*, *When*, one *With* per cast
  member, the status pill, *Words*. Each chip is a label (dim) and a value.
- **The synopsis** below it, in the UI font, italic and dim, as the mockup's `.syn` style.
  A click turns it into a plain text field; Enter or a click away saves it.

A chip does two things, and they are kept apart so a click is never ambiguous:

- **Its value opens what it names.** *Ines Varga* opens her note; *Y.T. 14, early spring*
  opens the Timeline with this scene selected. Back returns to the scene at the same
  scroll place (the P7 `go_back` path). Follow mode is not in P8 (Q8).
- **Its ▾ edits it**: a picker for POV, setting and cast (Q4), the time field for *When*
  (the note editor's, `time_entry.rs`), the status list for status (Q2), and **Remove**.

An empty field shows as a dim chip with a plus (*+ POV*, *+ When*, *+ Status*), so an empty
card is one quiet line, not a form. *+ With* adds a cast member; it stays at the end of the
row. While the author types in the prose the card fades with the rest of the chrome (the
existing `is-writing` class), as the toolbar does.

The existing **"Notes here"** row (notes whose `@` names this chapter,
`editor.rs:572`) stays where it is, under the card: it is a different edge (a note saying
it is about this scene), and decision 5 keeps sigils out of the prose, not out of notes.

The card is built as its own component (`pages/book/scene_card.rs`), handed a node id and
nothing from the chapter editor, so the merged editor planned after P7 (P7 decision 2) can
take it over unchanged.

### 1.2 In the binder and the manuscript view

- **Binder rows** (`binder_model::BinderRow`, `binder_model.rs:52`): Q6 decides how much.
  The recommendation is a small **status dot** before the word count, coloured by the
  status's place in the list (the mockup's three tones: dim for *idea*, amber for *draft*,
  teal for *revised*), with the word and the POV in the row's tooltip. The 276px column
  already carries a twist, an icon, a numeral, the title, facet glyphs and a count.
- **The manuscript view** (a click on the manuscript row, `panes/manuscript.rs`) becomes the
  mockup's `outline()`: part and chapter headings, and under each chapter its scenes as
  **cards**: numeral and title, the synopsis (or "3 items" for a container without one),
  then POV, words and the status pill. A click opens the scene. This is the place to read
  the book's shape at a glance, and the one the filter (§5) narrows most visibly.

### 1.3 On a phone

At ≤768px the card folds to **one line under the title**: POV, When and the status pill
(the mockup's Phone view shows exactly *POV Ines Varga · When Y.T. 14*). A tap on the line
opens the full card as a bottom sheet, like the binder's: every chip, the synopsis field,
and the same ▾ pickers, each a full-height sheet with a search field. A tap on a chip's
value in the sheet opens what it names; Back returns to the scene. The binder sheet's rows
show the status dot (Q6) and nothing more.

### 1.4 Which nodes have a card

**Q1** decides. The recommendation is **every node with a role**, so the rule matches P7's
editor rule (a node with a role opens in the chapter editor, P7 decision 2): if it opens in
the chapter editor, it has a card. That matters because every book in production has the
level stack `["Chapter"]`, so its chapters *are* its scenes. A part or a chapter that holds
scenes has a card too; most authors will give it a synopsis and a status and nothing else.

- **A cut scene** keeps its role (P7 §1.6), so it keeps its card, read and edited as
  before. Its *When* moves it to the timeline's "cut" row (§3.3).
- **An excluded scene** keeps its card, shown under the excluded banner.
- **A role-less note**, chapter-local ones included, has no card: notes keep their facet
  strip and sigils.
- **A note dragged into a manuscript** takes a role (P7) and so gains a card. If it had a
  time (`span` or `relative`), that is already its *When* (§2.3).
- **A node in the trash** shows its card read-only, like the rest of it.

---

## 2. The data model

### 2.1 What is stored today

A node of `project:{id}` is an Automerge map under `nodes` (schema in the module docs,
`crates/plotweb-crdt/src/project.rs:8`). Beside `title`, `kind`, `role`, `numbered`,
`excluded`, `body`, `loc` and `took`, it carries the note facets: `color`, `collapsed`,
`span` (JSON), `relative` (JSON), `entity`, `pinned`, `event_parent` and `links` (JSON). They
are read into `tree::Facets` (`crates/plotweb-common/src/tree/mod.rs:449`) on every node,
manuscript nodes included: nothing stops a chapter from carrying a `span` today, nothing
writes one, and nothing reads one.

Three facts shape the design:

- **Readers ignore keys they do not know, and writers never remove them.** `read_record`
  (`project.rs:1029`) reads only its own keys. `write_fields` (`project.rs:1097`) writes
  only fields whose value changed and deletes only a known field set to none. A P7 build
  that renames a scene leaves keys it has never heard of alone. `check_push` refuses a
  node's map being *replaced* (`push.rs`, `NodeReplaced`), so no correct client can drop
  them that way either.
- **`links` is derived, never authored** (`crates/plotweb-common/src/note_links.rs:11`):
  it is rebuilt from a note's body on every save and relinked after every native write
  (`project.rs`, `relink`). The cast must therefore **not** live in `links`, or the next
  save of the scene would wipe it.
- **The note write ops refuse included nodes.** `native::update_note` checks `is_note`
  (`crates/plotweb-crdt/src/project/native.rs:112`, `:234`): a "note" is a live node that
  is not included. A scene's card needs an op of its own.

### 2.2 The fields

Five new keys on the node map, all optional (absent = not set), plus the two existing
time facets:

| Field | Key(s) | Value | Notes |
|---|---|---|---|
| POV | `pov` | a node id | One. The note whose eyes the scene is told through. |
| Setting | `setting` | a node id | One. The mockup's *Where*. A scene that moves is usually two scenes; several settings can be a new key later. |
| Cast | `cast:{node id}` | an integer (the order it was added) | One key per member, **directly on the node map** (§2.5 says why). The POV is not repeated here; if it is, the chip shows once. |
| When | `span`, `relative` | the existing JSON | **Reused, unchanged** (§2.3). |
| Status | `status` | a short word, the status's key | Q2 decides the list; the stored shape is the same whatever it decides (§2.4). |
| Synopsis | `synopsis` | plain text | A string register, not a body document and not Automerge Text (§2.6). At most 2,000 characters; line breaks kept, no formatting. |

In the code they become a `Card` struct on `tree::NodeRecord`
(`crates/plotweb-common/src/tree/mod.rs:465`), next to `facets`, not inside it: the card is
read only on nodes with a role, `Facets` stays "what a note carries", and the two share only
`span`/`relative`, which stay in `Facets`. `read_record` and `write_fields` learn the new
keys; `Card::default()` is the empty card.

**`ROOT.schema` stays 1.** Every key is additive and optional, and an older reader is
unaffected (§2.1). The new keys, their value shapes, and the rule that a `cast:` key is one
member become **frozen format** once P8b ships, as `loc` and `took` are: no later build may
read them differently without a schema bump.

### 2.3 *When* is the note time field

A scene's *When* is a `span` and/or a `relative`, the same JSON as a note's
(`crates/plotweb-common/src/note_time.rs:93`, `:146`), typed into the same field and parsed
by the same `time_entry::parse_entry`, which already handles every fuzzy case: an instant,
a range, a precision (just "Y.T. 14"), `approximate` ("around then"), `open_ended`, and
"after/before/during <note>". **Q3** asks whether that is enough. What it buys:

- no new format, no new parser, and the timeline's sort and placement code as it is;
- a note that becomes a scene keeps its date (an event note dragged into a chapter arrives
  dated);
- the mockup's labels map onto it: "Y.T. 14, early spring" is a date at month precision,
  marked approximate; "Y.T. 14, same evening" is "after *Dawn at the marker stones*". For
  that, the time field's suggestions must offer scene titles as well as note titles when
  it is a scene's field (a list change in `time_entry`, not a format change: `relative`
  already holds any node id).

`event_parent` (containment on the ribbon) is **not** on the card in the recommendation.
"Scenes during this event" (§4.3) is a list made from dates, which states no containment;
Q3's option (b) would add an explicit "part of" instead.

### 2.4 Status

`status` holds a short key such as `idea`, `draft` or `revised`, never a display label, so
an editable list (Q2, option c) can rename a status without touching a single scene. If the
author's list is editable, it is stored once per project, in `meta.statuses`: a JSON array
of `{key, label}` in order, written whole (`card::set_statuses`). As built in P8d it is
**read as the union** of the register's conflicting values (`cards::statuses_from_values`),
not last-writer-wins, so two devices editing the list at once lose no entry:

- every status either value holds is in the list: the winner's (Automerge's pick of the
  register) in its order, then each status only a losing value holds, after the nearest
  status before it that the list has;
- a status both renamed reads as the **winner's** label (the same on every replica);
- a status one device removed while the other edited the list comes back (it is still in
  the other value): safer than a lost entry, and the author can remove it again;
- a reorder on one side keeps the winner's order for the statuses both hold;
- the next write of the list (any edit) settles the register to the one value shown.

The 409 rescue carries this device's list edits three-way onto the server's list
(`cards::carry_status_list`): additions, removals, renames and a reorder made only here;
what both sides changed (a name, a removal against a rename, the order) keeps the
server's side and is named in the rescue's one notice. A new status's key is made from its
label and is never one a scene holds (a removed status's key stays with its scenes); only
**Add back** re-adopts such a key. Colour comes from the place in the list,
from dim to amber to teal, so there is no colour picker. A scene whose key is no longer in
the list shows the key itself, dim, and the filter still offers it, so nothing vanishes. No
key in the list is the default; a new scene has no status. A key is at most
`MAX_STATUS_LEN` (32 bytes), enforced by `card::set` and by `check_push`, so P8d's list
editor must keep its keys within it (labels are free).

### 2.5 How POV, setting and cast point at notes

By **node id**, never by title or token. That settles each case:

| What happens to the note | What the card shows | What is written |
|---|---|---|
| Renamed | The new title, at once (looked up by id) | Nothing. No relink: ids do not change. |
| Moved (into another folder, or into a manuscript) | The same chip | Nothing |
| Trashed | The chip, struck through: "Ines Varga (in the trash)", with **Restore** in its ▾ | Nothing. Restoring the note brings it all back, as P7's trash does. |
| Deleted for good | — | Cannot happen: no key under `nodes` is ever deleted (`project.rs:36`). Emptying the trash is later work, and must then decide what a card naming an emptied note shows. |
| An id that names no node (a hand-edited or damaged document) | "A note that is no longer here", dim, with **Remove** | Nothing until the author removes it |

The point of "nothing is written" is concurrency: a delete that cleared every card naming
the note would be a write to every scene, racing every offline edit of those scenes, and
it would be lost by restoring the note. Reading by id makes each of these cases a display
question.

**What may be pointed at.** The card ops (§2.7) accept a live node that is not a manuscript
root, is not included and has **no card of its own**: a note, wherever it is filed
(`native::is_note` and not `cards::has_card`). A scene cannot be a POV, setting or cast
member, not even a cut or excluded one (which the note tools otherwise reach as a note).
`check_push` refuses a freshly written target with a card only when the writer saw it have
one (the op giving it its role is in the writing change's history), so a note another
device made a scene concurrently is never refused (§2.9). Readers tolerate anything (an id
that later moved into a manuscript, or became a scene, is shown with its title).

**Why cast is one key per member.** The natural shape, a list or a map under one `cast`
key, has a hole: the first time two devices each add a cast member to a scene offline,
each creates the `cast` object, Automerge keeps one of the two objects, and the other
device's member is silently gone. A JSON array in one string is worse (any two concurrent
edits lose one). With one key per member, `cast:{tamsin}` and `cast:{archivist}` are
independent registers on the node map, which already exists:

- two devices adding different people both land;
- adding and removing different people both land;
- one device removing Tamsin while the other re-adds her: Automerge keeps a concurrent put
  over a delete, so **adding wins**. That errs on the side of keeping a name on the card,
  which the author can remove again; the other way round would lose one silently.

The value is the project's next Lamport counter at the time of the add
(`Project::next_stamp`, `project.rs:363`), so the chips keep the order they were added in
on every replica (ties by title, then id). There is no reordering of the cast in P8.

### 2.6 The synopsis is a field, not a body

A synopsis is a sentence or two that the author edits as a whole. A body document would
cost a sync membership entry, an owner record and a document per scene for two lines, and
would need its own editor. Automerge Text inside the project document would merge two
devices' keystrokes, but every keystroke would become a change of the structure document,
which every device syncs and `check_push` validates whole. So it is a **string register**,
written on blur and after 800 ms without typing (the note title's debounce), one change
each.

Two devices editing one synopsis offline leave two conflicting values; Automerge picks the
same winner on every replica. **The loser is not hidden**: the card reads every value
(`get_all`, as `loc` is read), and while there are two it shows the winner with a small
"Also written on another device" link that shows the other text and lets the author keep
either one (a write, which resolves the conflict). The other fields (POV, setting, status)
are single choices; for them the winner simply holds, as a node's title does today.

### 2.7 One write op, and the client

A new module `crates/plotweb-crdt/src/project/card.rs` with one op,
`card::set(p, id, CardPatch)`, where every field of the patch is "leave", "clear" or "set"
(the shape of `native::FacetPatch`, `native.rs:213`), *When* included. It runs through
`native::apply` (one `Project::change` with the relink, P7a), and refuses, writing nothing,
when:

- the node is not live or has no role (Q1);
- a POV, setting or cast id is not a note as defined above, or is the node itself;
- the synopsis is longer than 2,000 characters, or the status key is longer than 32.

The client calls it through `local_project::set_card`, like every other native write
(P7b): the device's copy, persisted, synced as `project:`. **No REST route** writes a card:
the card reaches the server by sync, and the server's only card readers are MCP (§6.2) and
the push check. Saving says "Saved on this device" until sync confirms it
(`AppStore::structure_unsent`), as typography does.

### 2.8 Convergence, field by field

| Field | Concurrent edits on two devices |
|---|---|
| POV, setting, status | Last writer wins; Automerge's winner, the same on every replica. |
| Cast | Per member. Different members: both land. Remove vs re-add of the same member: the add wins. |
| Synopsis | Last writer wins, and the other text stays visible on the card until the author picks one (§2.6). |
| When | Per key (`span`, `relative`), last writer wins, exactly as for notes today. |
| A card edit vs a move, delete or role change of the node | Independent: the card is fields, the move is `loc`. A card written on a node that was trashed meanwhile stays on it and comes back with it. |
| A card naming a note vs that note's delete | Independent (§2.5). |

P1's property tests (`crates/plotweb-crdt/tests/project_props.rs`) gain card writes among
the random moves, deletes and restores, and check that every replica reads the same card.

### 2.9 `check_push`, the client schema and the gate

**`check_push`** (`crates/plotweb-crdt/src/project/push.rs`) gains three rules, each checked
only for a key the push changed, so an older document is never refused for what no device
can undo:

- a freshly written `pov`, `setting` or `cast:` key names a node key of the merged document
  that is not reserved (`PushRefusal::CardTarget`). Keys are never deleted, so a note a
  correct writer saw is always there, trashed or not. Nor may it name a node with a card
  (§2.5) **the writer saw have one**: the op that gave the target its winning role is in
  the history of the change that wrote the target. A role given concurrently is not
  refused;
- a `cast:` value is an integer, a `synopsis` value is a string of at most 2,000
  characters, and a `status` a string of at most 32 bytes (`PushRefusal::CardValue`);
- nothing else about the card: in particular a card on a node without a role is not
  refused (a role can change concurrently; such a card is simply not shown).

**`CLIENT_SCHEMA` becomes 5** (`CARD_SCHEMA`, `crates/plotweb-common/src/client.rs:31`)
with P8b, so Settings → Devices shows which builds cannot see cards. **The required schema
does not move**: a binder book still requires 4. A P7 build reading a book with cards loses
nothing (it does not read the keys and its writes leave them alone, §2.1); it just does not
show them. This is P7b's precedent (a bump nobody is held for). Two small differences such
a build shows, both cosmetic: a cut scene with a *When* appears as an event on its notes
ribbon (§3.3 says why the new build does not), and its binder rows show no status. Cut a
desktop release with P8b, as for every schema bump.

### 2.10 What else does not change

- **Flatness and the binder switch.** `check_legacy` (`project.rs:2156`) does not look at
  card fields, so a card never makes a book non-flat, and §3.2 of P7 is untouched.
  `legacy_view` does not carry them, so a fold-back into `book:` (an emergency only, since
  P7d) leaves them in the project, where they are again after a re-flag.
- **Checkpoints.** A snapshot (`crates/plotweb-server/src/checkpoint.rs:177`) records the
  manuscript's tree and text, not facets, so a card edit makes no checkpoint, and a restore
  leaves every card as it is (a node a restore brings back from the trash keeps its card,
  because records are never deleted). Cards are planning data, like a note's date. Recording
  them is possible later (snapshot v3) if the author misses it.
- **Word counts, numbering, roles, reader pages**: nothing reads the card.
- **The dashboard card's "edited …"** moves on a card edit, because it is a write of the
  project (P7 Q5's rule).

---

## 3. The timeline

### 3.1 Where scenes go

The timeline today has two zones on one axis (`plotweb-web/src/pages/book/timeline_layout.rs:1`):
the **event ribbon** (notes with a time, nested by `event_parent`) and the **entity lanes**
(a lane per entity note, a tie per event through the lanes of everyone it `$`-references,
`participants`, `:507`). It is drawn from `store.notes`, which is the notes tree only
(`legacy_view`, `project.rs:1960`), from the structure document alone.

**Q5** decides the shape. The recommendation is the mockup's `timeline()`: a third zone,
**Manuscripts**, between the ribbon and the lanes, with one row per manuscript in binder
order:

- a light band from the first to the last dated scene, in the manuscript's colour (the
  mockup's `.bx`), which a click opens as the manuscript view;
- a **tick per dated scene** (`.tk`) at its `span` start, or a short bar if the span has an
  end; drawn soft when `approximate`, with the ribbon's own rules for precision;
- the open scene's tick highlighted (`.tk.on`), and the timeline scrolled to it when opened
  from the *When* chip.

In the mockup's example, *The Salt Road* covers eighteen months around Y.T. 14–15 and
*Tidewater* sits a decade earlier, around Y.T. 3–7, on the same axis as the Great Flood and
the Royal Survey events above and Ines's lifespan below. That picture is the point: which
chapter covers which event, without anyone writing it down.

A scene placed only relatively ("after *Tamsin's offer*") is placed the way a relative note
is. A scene with no *When* is not drawn; the status line counts it ("31 scenes have no
date"), as it counts undated notes. Dragging a scene from a holding rail onto the line is
not in P8.

### 3.2 How a scene opens from it

A click on a tick opens the scene in the chapter editor, as a binder click does, and Back
returns to the timeline at the same place. The tooltip shows the title, the *When*, the POV
and the status. On a phone the timeline is the spine (`spine_layout.rs`); scenes appear in
it as entries with their manuscript's colour, interleaved with the events by date, and a tap
opens the scene the same way.

### 3.3 Excluded, cut and trashed scenes

- **Included scenes**: solid ticks, always.
- **Excluded scenes** (still in the manuscript, not counted): hollow ticks on their
  manuscript's row, shown only when the zone's **Show excluded and cut** toggle is on (off by
  default). An alternative opening should not crowd the line.
- **Cut scenes** (a role-ful node in the notes tree): a dashed row of their own, "Cut", under
  the manuscripts, under the same toggle.
- **Trashed scenes**: never.

One consequence for the notes' own zones: a cut scene with a `span` is in the notes tree,
so today's code would also draw it on the **ribbon** as an event. From P8 the notes the
timeline reads leave out nodes with a role; they are drawn in the Manuscripts zone only.
This is the one change to what an existing timeline shows, and it can affect only a note
that went into a manuscript, took a role, and was cut again.

### 3.4 Filters

The Manuscripts zone follows the **manuscript filter** (§5): with *POV: Ines* on, only her
scenes are ticked. The ribbon and lanes keep following the notes filter, as now. The two
filters are separate states, because one narrows notes and the other scenes.

---

## 4. "Appears in"

### 4.1 Where it shows

On a note, as a new group in the note editor's context rail (`panes/note_editor.rs:575`),
after *References* and *Mentioned by*. On a phone, where the rail sits under the body, the
same. The heading counts: "Appears in 14 scenes · POV in 9". It is shown on any note that
some card names; a note no card names shows no group (as the rail already does for empty
groups).

### 4.2 What counts, and in what order

A pure function in `plotweb-common::tree` (`cards::appears_in(tree, note_id)`), shared by
the client's rail and the MCP read tools (§6.2), computed from the structure document
alone (no body is opened):

- **Which scenes:** every live node with a card (Q1) whose `pov` or `setting` is the note,
  or which has a `cast:{note}` key. Never the trash.
- **How each is labelled:** its title, its parent's label ("Chapter 2"), and what the note
  is in it: *POV*, *setting* or *with*. A note named twice on one card (POV and also in
  the cast) is listed once, with the first of POV, setting, with.
- **Order:** grouped by manuscript, in binder order, each group in **reading order**
  (`Tree::reading_order`, `crates/plotweb-common/src/tree/mod.rs:820`, which includes
  excluded subtrees). Then a group **Not in a manuscript** for cut scenes, in notes-tree
  order. This is the mockup's `note()`: *The Salt Road* first, then *Tidewater*.
- **Excluded scenes** are listed in place, marked "excluded" (the mockup's
  `· excluded`), and **cut scenes** in their own group. Neither counts in the heading's
  numbers, which count what a reader of the manuscript would meet.

Each entry opens its scene; Back returns to the note.

### 4.3 "Scenes during this event"

On a note with a time span (an event), the mockup lists the scenes that happen during it:
*Royal Survey of the Flats*, Y.T. 14 → 15½, lists the novel's scenes. The rule: an
included scene whose *When* starts inside the event's span as the ribbon draws it (so the
book's span rule applies), or whose `relative` is "during" that note. It is labelled
"Scenes during this event, by date": a list made from dates, not a claim that the event
contains the scene (the notes design never infers containment from overlap,
`crates/plotweb-common/src/lib.rs:667`). An entity note with a lifespan (Ines, Y.T. −6 →
open) shows "Appears in", not this list.

### 4.4 Cost

One pass over the project's live nodes per render of an open note, cached per project
heads in the client (the binder already rebuilds its view after every write). With a few
hundred scenes that is nothing.

---

## 5. Filtering the binder and the manuscript

P7 put the notes filter at the top of the binder's Notes section (P7 decision 6) and left
"filtering the manuscript (status and POV)" to P8.

- **Where:** a filter icon in the Manuscript section's header opens a chip bar under it,
  the same three-state chips as the notes filter (`pages/book/notes_filter.rs`: off → must →
  any of → without). Chips: each status in the list plus *no status*; each note that is the
  POV of some scene in this manuscript, plus *no POV*. Setting and cast chips can be added
  the same way later; P8 keeps to what P7 named.
- **What it narrows:** the binder's manuscript rows and the manuscript view's cards. A row
  that does not match is hidden; its ancestors stay, dimmed, so a match has somewhere to
  hang (the notes filter's rule). Numerals do not change: they are the manuscript's.
- **What it says:** the section header reads "12 of 48 scenes · 31,200 of 86,000 words"
  while a filter is on, so the author never mistakes a filtered list for the book.
- **Rearranging while filtered:** dragging inside the manuscript is off while a filter is
  on ("Clear the filter to rearrange"), because "drop after X" is ambiguous when X's hidden
  siblings sit between. **Move to…** stays, since it places against the whole tree.
- **State:** per book, on this device (`BookState`), not synced, like the notes filter.
- **What it does not touch:** word counts, Find, export, Preview and beta. "Read only
  Ines's scenes, in order" (a filtered Preview) is a natural next step but is not in P8.

The filtering logic is pure (`binder_model::filter_rows`), tested on the host like the
notes filter.

---

## 6. What readers never see

### 6.1 Beta, export and Preview

None of them can. Export (`plotweb_export` over `manuscript::parts`), beta live views and
pins (`BetaReaderView.pages`), and Preview (`GET /api/books/{id}/reader`) are all built from
`Tree::sections` and the reader-pages composition (`crates/plotweb-server/src/manuscript.rs`):
titles, bodies and structure. They read no facet today and P8 gives them none. The
synopsis is not text of any body. A test pins it (§8, P8a): a scene with every card field
set exports byte-identical, and composes to identical reader pages and beta JSON, to the
same scene without a card.

### 6.2 The author's agent (MCP)

The token is the author's, so the **read tools may show the card**:

- `book_outline`: each section entry gains a `card` object with only the fields set:
  `status`, `pov` / `setting` as `{id, title}`, `cast` as a list of those, `when` formatted
  with the project's calendar (`Calendar::format_point`) plus the raw span, and `synopsis`
  (`crates/plotweb-server/src/mcp.rs:682`);
- `read_chapter`: the same card beside the title;
- `read_note` and `list_notes`: `appears_in`, the §4.2 list;
- `manuscript_stats`: scenes per status.

The tool list stays exact (`tests/mcp.rs`); only descriptions change.

**Writes are Q7.** P5's rule is "nothing inside a manuscript", and a card is inside one. The
recommendation is **read only**: `agent_may` (`crates/plotweb-common/src/tree/reading.rs:165`)
gains `AgentEdit::SetCard`, refused on every node, and its `SetFacets` arm (`:216`), which
today allows facets on any known node ("planning data even on an included node"), is
refused on a node with a role, because on a scene `span` and `relative` *are* the card's
*When*. No tool reaches either today (`update_note` refuses anything that is not a note),
so this changes no behaviour; it keeps a later tool from writing a card by the side door.
The agent can still suggest a synopsis or a status through `add_review_comment`.

---

## 7. Migration and old data

Nothing to migrate.

- **Chapters have no card fields today.** `project_from_book` seeded chapters without
  facets (the `book:` document kept facets for notes only, and a facet on a chapter id was
  dropped as an anomaly, `LegacyAnomaly::StrayMetadata`, `project.rs:1307`). So every existing scene starts with an empty
  card, which is the absence of the keys.
- **Notes that became scenes** under P7 (dragged into a chapter) keep their `span` and
  `relative`, which now read as their *When*. Their `entity` flag and `links` stay on the
  node and are not part of the card (decision 5: no `$` reference becomes a cast member).
- **No backup, no switch, no boot pass.** The keys are additive, written only by the new op
  and by sync. Releasing P8 without the author using it changes nothing in the documents.
- **Rollback** of a P8 release is a redeploy of the previous build: card keys stay in the
  documents, unread and untouched (§2.1), and show again when P8 returns.

---

## 8. Slicing

Each slice is one PR and deploys on its own. Tests as P7 ran them: `cargo test` in both
suite modes (default and `PLOTWEB_TEST_PROJECTS=1`), at low priority (`nice -n 19 ionice -c3`,
one heavy run at a time); e2e in the default mode and `npm run test:flips`; a desktop smoke
through rinch MCP for every slice with UI.

**P8a: the card in the document, and the server (dark).** `tree::Card` on `NodeRecord`;
`read_record`/`write_fields` for the new keys (cast keys and synopsis conflicts read with
`get_all`); `project::card::set` and `CardPatch`; `check_push`'s `CardTarget`/`CardValue`;
`agent_may`'s `SetCard` and the `SetFacets` change; `tree::cards::{appears_in,
during_event}`; the MCP read additions; the schema docs in `project.rs`. *The author sees:*
nothing (the agent's outline gains cards once any exist). *Tests:*
- unit: `card::set` on every kind of node (scene, part, cut scene, note, trash, root) and
  every refusal; a P7-shaped write (`write_fields` without card keys) leaves card keys
  alone;
- property (`project_props.rs`): random card writes, cast adds and removes, among moves,
  deletes and restores on several replicas converge; remove vs re-add of one cast member
  ends with the member present; a synopsis written on two replicas reads both values until
  one is written;
- `check_push`: a POV naming no node, a reserved id, a non-integer cast value, an
  over-long synopsis are refused; a card on a role-less node is not;
- `tests/tree_surfaces.rs`: the "readers never see" test of §6.1 (export bytes, reader
  pages, beta JSON) in both suite modes;
- `tests/mcp.rs`: cards in `book_outline` and `read_chapter`, `appears_in` in `read_note`,
  the unchanged tool list, `agent_may` refusing `SetCard` and `SetFacets` on a scene.

**P8b: the card in the editor.** `pages/book/scene_card.rs` (desktop row and phone sheet),
the pickers (Q4), the synopsis field with the conflict link, the status pill and list
(Q2's seed list); `local_project::set_card`; the binder row's status dot (Q6); the
manuscript view's cards (§1.2); the trash and missing-note chip states; `rescue_onto`
(`plotweb-web/src/local_book.rs:766`) carrying card fields after a 409 (a per-node,
per-field three-way over the shared heads, theirs on conflict, listed in the same notice);
`CLIENT_SCHEMA` 5. *The author sees:* scene cards. *Tests:*
- e2e `scene-card.spec.ts`: set each field, reload, see it on a second device; two devices
  offline each add a cast member, both chips after sync; two devices edit one synopsis, the
  "also written on another device" link and keeping either; rename the POV note, the chip
  follows; trash it, the chip shows "in the trash" and Restore brings it back; a cut scene
  keeps its card; an excluded scene shows it under the banner; export, Preview and a beta
  link show nothing of it;
- e2e `scene-card-phone.spec.ts` at 390 and 360: the folded line, the sheet, a picker;
- host: the chip and row projections in `binder_model` tests;
- desktop: set POV, *When* and status through rinch MCP, reopen the book.

**P8c: Appears in, and scenes on the timeline.** The rail group (§4), "Scenes during this
event", the Manuscripts zone and Cut row (§3), the toggle, the phone spine entries, the
time field offering scene titles, and the notes zones leaving out role-ful nodes. *The
author sees:* "Appears in" on notes, scenes on the timeline. *Tests:*
- host: `timeline_layout` tests for the scene rows (ticks, bars, approximate, excluded and
  cut under the toggle, a cut scene not on the ribbon), `spine_layout` for scene entries;
  `cards::appears_in` order and grouping (two manuscripts, excluded, cut, trash);
- e2e `timeline-scenes.spec.ts`: date a scene from its card, see its tick, click it open,
  Back to the timeline; `appears-in.spec.ts`: a character in two manuscripts, an excluded
  and a cut scene, the counts.

**P8d: the manuscript filter, and the status list.** The Manuscript section's filter bar
(§5), the header counts, drag off while filtered, the Manuscripts zone following it; if Q2
chooses an editable list, its editor in the manuscript view and `meta.statuses`. *The
author sees:* filtering by status and POV. *Tests:* `binder_model` filter tests (the notes
filter's matrix, applied to scenes); e2e `binder-filter.spec.ts` (filter by status, by POV,
*without*, the counts, drag refused and Move to… allowed, clearing it); a status renamed in
the list shows on every scene, a removed one shows its key.

The order is the dependency order: P8b needs P8a's op, P8c reads P8b's data (but could ship
before P8b against hand-made test data), P8d needs statuses and POVs to filter by.

---

## 9. Risks and how each is tested

- **Lost concurrent card edits.** Each field's rule is in §2.8, cast is one key per member
  so no object-creation race exists, and the synopsis keeps both texts visible. The property
  tests of P8a run every field against moves and deletes on several replicas.
- **The card leaking to readers.** It is stored where no reading surface looks; the P8a
  test pins export, reader pages and beta JSON byte for byte with and without a card.
- **A newer field destroyed by an older build.** P7 builds never delete unknown keys
  (§2.1); P8a adds a unit test that a P7-shaped write leaves card keys alone, and
  `check_push` already refuses replacing a node's map.
- **The structure document growing.** A card edit is one small change; the synopsis is
  written on blur and debounce, never per keystroke, and capped at 2,000 characters.
- **Typing into the card inside the chapter editor.** The editor's window-level key
  handlers (the spell menu, the capture listener the note editor installs for sigils) must
  not take keys typed into the synopsis field or a picker's search. Tests in
  `scene-card.spec.ts` type into each with the editor open. Card writes are structure
  writes, not body writes, so they do not touch the body flush path.
- **The timeline drawing a scene twice.** A cut scene with a date would be both a ribbon
  event and a Cut tick; §3.3 removes role-ful nodes from the notes zones, with a host test.
- **The rescue dropping card work.** `rescue_onto` carries only the legacy shape today;
  P8b extends it to card fields and tests a 409 with card edits on both sides.
- **Desktop.** Pickers and the bottom sheet use components the binder already proved on
  rinch (its sheet and **Move to…** dialog); the desktop smoke covers each picker.

---

## 10. Open questions for the author

**Q1. Which nodes have a card.**
- (a) **Scenes only**: nodes whose role is the manuscript's deepest level (the mockup's
  `r === "scene"`). In a one-level book (`["Chapter"]`, every book today) that is the
  chapters.
- (b) **Every node with a role**: parts, chapters and scenes, wherever they sit (a cut
  scene too). The card starts empty, one quiet line.
- (c) **Every node**, notes included.

*Recommendation: (b).* It is the same rule as P7's editor choice (a role opens the chapter
editor, so the chapter editor always has a card), it gives today's books their cards on
their chapters, and a chapter that holds scenes can still carry a synopsis and a status.
(c) would duplicate what notes already have (facets, a time, sigils).

**Q2. The status list.**
- (a) Fixed: *idea, draft, revised* (the mockup).
- (b) Fixed, with a fourth: *idea, draft, revised, final*.
- (c) **The author's own list, per project**, edited in the manuscript view the way the
  level stack is, starting as *idea, draft, revised*. Renaming a status relabels every
  scene that has it; removing one leaves those scenes showing the old word until changed.

*Recommendation: (c),* shipped as the seed list in P8b and made editable in P8d. Writers'
stages differ (outline, first draft, second draft, edited, with beta readers), and the
stored shape (a key per status, §2.4) is the same for all three options, so choosing (c)
costs only the list editor.

**Q3. What "when" is.**
- (a) **The note time field, as it is**: a moment or a range at any precision, "around
  then", "still going", or "after / before / during" another note or scene, typed in the
  same field. "Scenes during this event" is a list made from dates.
- (b) (a), plus an explicit **"part of"** an event (the notes' `event_parent`), so a scene
  can be filed under *The Great Flood* whatever its date says, listed first under that
  event.
- (c) A **free label** ("Y.T. 14, same evening") shown on the card, plus an optional date
  that places it on the timeline.

*Recommendation: (a).* No new format, nothing new to learn, and a note dragged into a
chapter keeps its date. The mockup's labels are expressible in it ("same evening" is
"after *Dawn at the marker stones*"). (b) can be added later without changing anything
stored.

**Q4. Picking POV, setting and cast.**
- (a) From **entity notes only** (the notes marked as people, places or things).
- (b) From **any note**, entity notes listed first, with a search field; typing a name that
  matches nothing offers "New note: *Ines Varga*", which creates an entity note at the top
  of the notes, as `$` does in a note today.
- (c) As (b), and picking a note that is not an entity also **marks it as one**, in the same
  change, so it gets a lane on the timeline.

*Recommendation: (b).* Restricting to entities would send the author off to mark a note
before they can pick it; (c) changes another note as a side effect of editing a scene,
which nobody expects. Today an entity is one flag, not "person" or "place", so the picker
cannot tell characters from places either way.

**Q5. How scenes appear on the timeline.**
- (a) **A Manuscripts zone** between the events and the lanes, one row per manuscript, a tick
  per dated scene (the mockup's timeline), excluded and cut scenes under a toggle.
- (b) (a), plus a **tie per scene** through the lanes of its POV and cast (the POV's dot
  filled), like an event's `$` references.
- (c) Scenes as **ordinary events in the ribbon**, among the notes, in their manuscript's
  colour.

*Recommendation: (a).* It answers "which part of the story covers which events" at a glance
and leaves the lanes readable; a hundred scenes each tying three lanes would bury the
events' ties. "Who is in which scene" is what "Appears in" answers. (b) can be added later
as a toggle.

**Q6. How much of the card a binder row shows.**
- (a) A **status dot**, coloured by the status's place in the list, with the status and POV
  in the row's tooltip. The full card is on the manuscript view's cards and in the editor.
- (b) A **status pill and the POV's first name** on the row, the word count moving into the
  tooltip.
- (c) **Nothing** on the rows.

*Recommendation: (a).* The binder column is 276px and already carries a numeral, a title,
facet glyphs and a count; a pill and a name would cut most titles short. The dot is enough
to scan a chapter for unfinished scenes, and the manuscript view (§1.2) is where the whole
card is shown for every scene.

**Q7. Can the AI agent write a card?** (P5's rule: nothing inside a manuscript.)
- (a) **Read only.** The agent sees cards and "Appears in", and suggests changes as review
  comments.
- (b) **The whole card**, never prose, through a new tool (`set_scene_card`), on any scene.
- (c) The card of a scene readers cannot see (excluded or cut) only; read only elsewhere.

*Recommendation: (a)* for P8. A card is the author's plan for their own text, and granting
a write later is easy, while taking one back after the agent has filled in a hundred
synopses is not. (b) is the natural extension if the author wants "write a synopsis for
every scene" as an agent job.

**Q8. Follow mode** (the mockup's "Side pane follows the scene's POV").
- (a) **In P10, with panes.** In P8 a chip opens its note, and Back returns to the scene at
  the same place.
- (b) **Now**: a read-only POV panel in the chapter editor's side rail (where the feedback
  rail sits), showing the POV note's first paragraphs and facets, following whichever scene
  is open.
- (c) **Now**, as the note editor opened beside the scene: a two-pane layout just for this.

*Recommendation: (a).* Follow mode is a property of a pane (the mockup's badge says which
pane follows), and P10 builds panes with the flush and crosstalk work they need (the
spikes in `docs/phase-p-projects.md`). (b) would be a rail to remove again in P10, and (c)
is P10 itself, built early.

---

## 11. Decisions (the author, 2026-12-15)

The author took every recommendation.

1. **Which nodes have a card (Q1): (b), every node with a role** (parts, chapters, scenes, cut
   scenes). Today's one-level books get cards on their chapters.
2. **Status list (Q2): (c), the author's own list per project**, starting as idea / draft /
   revised. P8b ships the starting list; P8d makes it editable.
3. **What "when" is (Q3): (a), the note time field as it is**, unchanged; "scenes during this
   event" is worked out from dates. An explicit "part of" can come later.
4. **Picking POV, setting and cast (Q4): (b), any note**, entities listed first, with search;
   typing an unknown name creates a new entity note, as `$` does.
5. **Scenes on the timeline (Q5): (a), a "Manuscripts" zone**, one row per manuscript, a tick
   per dated scene, excluded and cut scenes behind a toggle.
6. **Binder rows (Q6): (a), a status dot** coloured by status, status and POV in the tooltip;
   the full card in the manuscript view and the editor.
7. **The agent (Q7): (a), read only** for P8; it suggests through review comments.
8. **Follow mode (Q8): (a), in P10 with panes.** In P8 a chip opens its note, and Back returns
   to the scene at the same place.
