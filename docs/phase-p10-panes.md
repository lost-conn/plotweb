# Phase P, slice P10: panes (design pass)

Status: **draft for the author** (2026-12-18), written before any code, on `main` at
235d75f (P9 complete). It covers what the book page is today and why one pane is baked into
it, the layout model and where it is kept, focus and follow mode, stacking, edge-drop
splits and presets, narrow screens, keeping work safe when a pane closes or changes, the
same document in two panes, nine live editors, desktop and web, accessibility, the
sub-PRs, the risks, what is deferred, and the questions only the author can answer (§16).
Background: `docs/phase-p-projects.md` (decision 4 of 2026-12-09, the P10 row, "Spikes",
"Biggest risks"), `design/06-projects-mockup.html` (the Workspace and Phone views, the
"Panes" design note and its script), `docs/phase-p7-binder.md` (decision 2: the editor by
role, and the merged editor), `docs/phase-p8-scene-card.md` (Q8: follow mode waits for
P10) and `docs/phase-p9-manuscripts.md` (§5: the open manuscript).

**Fixed before this pass.** Panes are free splits capped at **3 columns × 3 panes per
column**, modelled as a **column list, not a binary split tree**. At a full grid at 1440px
the binder becomes a sheet once three columns are open (decision 4). The P10 row's four
parts: (a) 1–3 columns plus follow mode, (b) stacking in a column, (c) edge-drop splits and
presets, (d) narrow-screen tabs. The layout is **per device**: it never enters the project
document.

**In one paragraph.** Today the book page shows one thing at a time. That is not a CSS
fact but a deep one: there is exactly one chapter editor and one note editor, each a
single `EditorHandle` in a page-wide signal; the device's store binds one document per
editor *kind*; sync keeps one open body per kind registered; and the flush that saves the
last seconds of typing asks "which pane is active?" and finds one answer. P10 turns each of
those "one" into "one per pane", behind the same guards that the v17 hotfix and PR #62
put in after real text was lost, and only then draws columns, stacks, drops and tabs on top.
None of the three spikes the plan asked for has been run, so the first slice runs them and
nothing visible ships until they pass. The server and the project document do not change:
P10 is a client slice from end to end.

The running example is P9's *The Salt Road* project: the author writes *Dawn at the
marker stones* (Ch. 1, sc. 1) in the left column, with *Ines Varga* (the scene's POV) and
the Timeline stacked in a right column, and *Tidewater*'s *Low water* in a middle column.

---

## 1. What exists today

### 1.1 The book page: one main pane

- **`BookPane`** (`plotweb-web/src/pages/book/mod.rs:48-63`) is a single enum: the
  manuscript view (`Chapters`), `Editor(id)`, `NoteEditor(id)`, `Typography`,
  `BetaReaders`, `Timeline`, `History`, `Calendar`. **`BookState.active_pane`**
  (`state.rs:80`) holds the one that is showing.
- Every pane is **mounted all the time and hidden by CSS** (`mod.rs:1433-1495`: "Editor
  pane (CSS toggle, always in DOM — preserves undo history)", `panes/editor.rs:347`,
  `:481`; the timeline at `panes/notes.rs:211`). Switching panes only flips `display`.
  Since ffa7cbd the timeline's layouts are memos that idle while hidden
  (`panes/timeline.rs:81`).
- **`BookState`** (`state.rs:78-421`) is about 150 page-wide signals in one `Copy` struct:
  editor state, find, beta, history, binder, the scene card (`card`, `:303`), return
  targets for Back (`calendar_return` `:297`, `note_return` `:300`, `timeline_back`
  `:331`, `scene_return` `:334`), and so on. Almost every field assumes one pane.
- The sidebar (`mod.rs:1294`) is the binder (P7c, the only sidebar since P7d), 276px wide
  (`css.rs:1719`), with the tools strip at its foot (Timeline, Typography, New manuscript,
  Beta readers, History, Preview, Theme, All projects, Sign out). At ≤768px it is a
  bottom sheet at 72% height, opened from the mobile topbar (`css.rs:1925-1957`).
- The open manuscript and the binder's row highlight follow the one open node
  (`binder.rs:166` `open_inside`; `open_ms.rs:122` `fonts_root` reads `active_pane`).
- The editor font CSS is page-wide and keyed by **element ids**: `#editor-main` and
  `#note-editor-main` (`mod.rs:1203-1255`, `editor_utils.rs:509-630`), and
  `scroll_to_text_in_editor` finds the prose by `#editor-main` (`panes/editor.rs:51`,
  `:61`, `:261`). The ids are on `panes/editor.rs:601` and `panes/note_editor.rs:978`.

### 1.2 Two editor surfaces, everywhere

There are exactly two prose surfaces, the **chapter editor** and the **note editor**
(P7 decision 2 picks between them by role), and the number two is written into four
layers:

| Layer | What is per kind | Where |
|---|---|---|
| Page | `chapter_handle`, `note_handle` (made once per page, `spellchecked_editor()`), `loaded_chapter_id` / `loaded_note_id`, `chapter_dirty` / `note_dirty`, `auto_save_timer_id` / `note_save_timer_id`, `chapter_title_edit` | `state.rs:56`, `:88-129`, `:192`, `:257`, `:464-465` |
| Edit hooks | one `on_change` per handle, gated on `active_pane` being that kind | `mod.rs:735`, `:1156` |
| Device store | the document each surface is bound to (`ACTIVE_CHAPTER_BODY` / `ACTIVE_NOTE_BODY`), its session (`CHAPTER_SESSION` / `NOTE_SESSION`), its seed-time stall | `local_store.rs:846-851`, `:914-919`, `:1098-1101`; `claim_surface` `:855`, `surface_holds` `:892`, `hold_read_only` `:873`, `release_surfaces` `:884` |
| Sync | the open-body set is "whatever the two surfaces hold" | `local_store.rs:1374` `with_body_session`, `:2665` `open_body_ids`, `:2674` `body_is_open`; `sync.rs:197` `still_open` |

`local_store`'s own tests pin the shape: "the latest attach owns the surface", "chapter and
note surfaces do not supersede each other" (`local_store.rs:2921-2951`). `store.open_body`
(`store.rs:34`), the comparison base for a rescued copy, is one value too.

### 1.3 The flush path

`flush.rs` is the result of two incidents:

- **PR #62** (ca6389e) stopped the chapter editor losing its last 3s from exits that did
  not save, and stopped leaked listeners and timers touching a dead page.
- **9d1311c** found the note editor losing its last 800ms from **thirteen** exits (the
  sidebar, opening a chapter, a rail link, signing out, the dashboard…), because the exits
  named the chapter editor. The fix: one `flush_pending_edits` that dispatches on the
  active pane (`flush.rs:133-141`), so "exits no longer name an editor".

Its four rules (`flush.rs:21-37`) are the contract every exit relies on: cancel the
pending timer; write only if the model holds *this* document (`loaded_* == id`); write
only if it was edited (`*_dirty`); clear the dirty flag only once the write is issued
(`claim_write`, `flush.rs:60-74`, with host tests at `:303-393`). The chapter half adds
the sync-stall veto (`flush.rs:160-192`), the note half the project writes of title,
colour and links (`flush.rs:212-295`), and `flush_on_hide` (`flush.rs:149`) handles
`pagehide` / `visibilitychange` (`mod.rs:664-684`).

`flush_pending_edits` is called from **31 places**, and `active_pane` is set from 20 and
read from 53 (grep over `plotweb-web/src`). Every one of them means "the" pane.

The **v17 hotfix** (`docs/sync-engine-design.md:475-489`) added two invariants for
anything that touches an editor asynchronously: **never load into an editor that still
holds another document's session** (`editor_utils::detach_before_load`,
`editor_utils.rs:40`), and **re-check the binding after every await** (`claim_surface` /
`surface_holds`). Both defects were invisible natively, because the desktop store's
futures resolve on first poll.

### 1.4 Sync per open document

- `register_body` (`sync.rs:577-604`) registers the body an editor just attached and drops
  every body entry that is no longer open: "Only one body syncs at a time per surface".
- The engine is keyed by **document id** (`sync.rs`'s `ENGINE`), so a document is
  registered once however many editors hold it; but the live session it merges into is
  found by `with_body_session`, which returns the first surface holding it.
- An open body polls every 20s (`POLL_INTERVAL_MS`, `sync.rs:56`) and is nudged 1.5s after
  an edit (`:54`); closed ones are caught by the book's heads sweep every 60s
  (`SWEEP_INTERVAL_MS`, `:762`).
- A local edit is stored delta by delta through the session's `OutboundSink`
  (`local_store.rs:695-720`), under the generation the session last published.

### 1.5 What follows the open manuscript (P9c)

`open_ms.rs` (`docs/phase-p9-manuscripts.md` §5.4): `BookState.manuscript` (`state.rs:170`)
is set by opening a manuscript row, a scene anywhere (`do_switch_chapter` calls
`open_ms::follow`, `panes/chapters.rs:118`) or a timeline band, and remembered per
project per device (`plotweb_open_ms/{book}`, `open_ms.rs:146-190`). The manuscript view,
Import, Export, Preview, Beta readers, Typography, History, the sidebar total and Find's
"This manuscript" follow it; a note leaves it alone. The editor's fonts are those of the
manuscript the open scene is in (`fonts_root`, `open_ms.rs:122`).

### 1.6 The page token, rinch and the desktop build

- **The page token** (`open_page.rs`): each opening of a project page gets a number; every
  late callback starts with `state.live()` (`state.rs:444`: the token, and
  `active_pane.is_alive()` as the scope canary). Panes add a second question: *is this
  pane still showing what the callback was started for?*
- **rinch**: a reactive child `{move || node}` renders as text, so node swaps must be
  `if`/`match` blocks (memory note); `onclick` fires on **pointerdown** (touch defers to
  pointerup inside scroll containers, rinch PR #104), so clickable rows must stay siblings
  of drag sources, as the binder's are. rinch mounts **any number of editors**: its
  registry keys each `EditorHandle` by container node id per document
  (`rinch/crates/rinch-editor-view/src/registry.rs`). Native drag and drop works for the
  binder (P7c desktop smoke, `docs/phase-p7-binder.md:1147`).
- **Desktop**: `web_sys::window()` panics natively and building a `Closure` aborts even
  behind a guard, so browser code goes through `platform::` and `web_only!`; native keys
  go through `rinch_core::on_app_key` (`mod.rs:697`).

### 1.7 Per-device storage today

Two patterns, both per device and never in the project:
- **`localStorage` on web, the local store on desktop**, read at page open: the open
  manuscript (`open_ms.rs:151-190`, key `plotweb_open_ms/{book}`, synchronous on web so the
  page opens right the first time).
- **The local store on both**, versioned keys: the chrome-fade switch
  (`chrome_settings.rs:18`, `chrome/v1/fade`) and the spellcheck switch.

Neither is per account (`open_ms` says so: two accounts on one device share where a
project reopens).

### 1.8 The merged editor

P7 decision 2 (`docs/phase-p7-binder.md:616-619`): a node with a role opens in the
manuscript editor, a role-less note in the note editor, and "a **merged editor** is
planned as its own slice after P7 (not in P7); P7 must not entrench the split further
than it is today." P8 built the scene card as its own component so the merged editor can
take it over (`docs/phase-p8-scene-card.md:65-67`); P9 deferred it again
(`docs/phase-p9-manuscripts.md:768`). It has no design yet. What it means in practice:
**one editor surface** that opens any node, with the chapter editor's tools (feedback rail,
scene card, find) when the node has a role and the note editor's (sigils, facets, time,
calendar) when it has none; one debounce, one flush arm, one session slot.

It matters to P10 because every pane must host an editor. With two kinds, each pane
carries two handles (eighteen at a full grid) and every per-pane table in §7 has two arms.
Q1 asks where it goes.

### 1.9 The spikes: none has been run

`docs/phase-p-projects.md` ("Spikes") listed three, to run "in parallel with P1–P4":

1. **Two editors on one document.** Exit: 1,000 random interleaved edits converge on web
   and native with nothing lost. Fallback: the second pane is a live read-only view.
2. **Per-pane flush.** The flush path and editor surfaces become a registry keyed by
   surface. Exit: closing, replacing or retargeting a pane inside the 3s debounce loses
   nothing, on every exit path.
3. **Nine live editors.** Exit: with 9 × 5k-word scenes, typing in the focused pane stays
   under 16 ms (native) / 25 ms (web) at p95. Otherwise unfocused panes drop to a read view.

**No result exists.** The git log has spikes only from phase 0 (`6dadc2a`, `d2f8a82`,
`3eae484`, recorded in `docs/offline-first-rinch-plan.md` §"Spike ① – ③"); no doc, commit,
test or memory note records a pane spike, a typing-latency measurement or a two-handle
test in PlotWeb. What exists that bears on them:

- **For 1:** rinch's CRDT layer converges many peers under random edits
  (`rinch-editor-collab/tests/it/fuzz.rs:1116-1208`, up to six peers × 500 rounds) and two
  `EditorHandle`s converge through `start_collaboration_host` / `_guest` /
  `collab_receive` (`rinch-editor-view/src/handle/collaboration.rs:43`, `:79`, `:125`;
  tests in `handle/tests/collab/convergence.rs`), including a **read-only guest** that keeps
  receiving (`handle/tests/collab/read_only.rs:39`). That is the editor half. PlotWeb's
  half is untested: one stored document written by two sessions (each `OutboundSink`
  records only its own handle's edits, `local_store.rs:713`), one generation re-pointed by
  `republish_body`, one sync registration merging into one of two sessions.
- **For 2:** the four-rule `claim_write` and its tests (`flush.rs:303-393`) and the e2e
  exit specs (`notes-flush-on-exit`, `chapter-body-crosstalk`, `no-save-without-edit`,
  `editor-title-switch`) cover one surface per kind; nothing covers a surface that is
  closed or retargeted.
- **For 3:** nothing. No perf harness exists for typing; rinch MCP has `perf_stats` for
  the native window.

So the design treats all three as open, and **P10a runs them before anything else**
(§13). The design below is written for the outcome the plan hopes for, and says at each
point what changes if a spike fails.

### 1.10 What that adds up to

Panes are mostly not a layout problem. Of the work, the visible grid is the smaller part;
the larger is turning "the chapter editor" and "the note editor" into "the editor in pane
*n*" in the page state, the device store, sync and the flush, without reopening the
holes PR #62, 9d1311c and the v17 hotfix closed. That is why P10b (surfaces) ships with
one pane on screen and changes nothing the author can see.

---

## 2. The model

### 2.1 The layout record

```rust
/// One device's layout of one project (`plotweb-web/src/panes_model.rs`, pure, host-tested).
pub struct Layout {
    /// 1..=3 columns, left to right.
    pub columns: Vec<Column>,
    /// The focused pane. Always names a pane in `columns`.
    pub focus: PaneId,
    /// The pane the author last wrote a scene in: what follow panes follow (§3.3).
    pub source: Option<PaneId>,
}
pub struct Column {
    /// Share of the stage width (0.0–1.0; the columns sum to 1).
    pub width: f32,
    /// 1..=3 panes, top to bottom.
    pub panes: Vec<Pane>,
}
pub struct Pane {
    /// Stable for the life of the pane; never reused within a layout.
    pub id: PaneId, // u32
    /// Share of the column height (the panes of a column sum to 1).
    pub height: f32,
    pub view: View,
    pub follow: Option<Follow>,
}
```

This is the mockup's `columns: [{ width, panes: [{ node, height, follow? }] }]` with a
stable pane id and a focus. Every operation is a pure function on it
(`split_right(layout, pane, view)`, `split_down`, `close`, `replace`, `focus_move(dir)`,
`apply_preset`, `resize`), and the caps are enforced there: `split_right` refuses a fourth
column, `split_down` a fourth pane in a column, `close` never removes the last pane (it
empties it, §3.2). The grid in §4 and the tabs in §6 are two drawings of the same record.

### 2.2 What a pane can show

```rust
pub enum View {
    /// A node's text, opened by P7 decision 2: a node with a role in scene mode, one
    /// without in note mode. The mode is decided when the pane opens it, never by a move.
    Node(NodeId),
    /// A manuscript's view (outline, cards, stack, numbering): today's `BookPane::Chapters`.
    Manuscript(NodeId),
    Timeline,
    Calendar,
    History(Option<NodeId>),     // the manuscript; None = the one §3.4 says
    Typography(Option<NodeId>),
    BetaReaders(Option<NodeId>),
    /// Nothing yet: "Open something from the binder" and the last few things opened.
    Empty,
}
```

`BookPane` becomes `View` (one variant each, plus `Empty`; `Editor` and `NoteEditor` fold
into `Node`, the mode being the open rule's answer). A `Node` that is a manuscript root
shows its manuscript view, as a click on a root row does today. **Preview** stays a route
of its own (Q10). **Find** stays a floating overlay; it searches the focused pane's text
("This chapter") or the manuscripts (§3.4). The **feedback rail** belongs to the focused
pane while it shows a scene (mockup: "The feedback rail belongs to the focused manuscript
pane").

### 2.3 Where it is kept, and its format

- **Per device, per project** (Q6): web `localStorage["plotweb_panes/{book}"]`, desktop the
  same key in the local store, read when the page opens exactly as `open_ms::restore`
  does (`open_ms.rs:151`): synchronously on web so a three-column layout does not flash
  as one pane first. Written on every layout change, debounced 500ms, and at `pagehide`.
- **Format**: JSON, versioned inside the value:
  `{"v":1,"focus":3,"source":1,"columns":[{"w":0.5,"panes":[{"id":1,"h":1,"view":{"node":"…"}}]},…]}`.
  Each view is a one-key object (`{"node":id}`, `{"manuscript":id}`, `"timeline"`,
  `{"history":id|null}`…), follow is `{"follow":"pov"|"setting"|"when"}`. A reader
  ignores unknown keys; a value with a higher `v` than it knows, or one that does not
  parse, is **set aside, never written over** (kept as `plotweb_panes/{book}.unread`) and
  the page opens with one pane, so an older build on the same desktop (a downgrade) never
  destroys a newer build's layout.
- **Not synced, not per account.** A desktop's nine panes do not follow the author to the
  phone (decided). Two accounts on one device share a project's layout, as they share its
  open manuscript; nothing in it is private (node ids of a project the other account
  cannot open simply fail to open, below).
- **Two tabs** of one project each hold their own layout in memory; the last to change it
  writes the key. A tab never re-reads the key while open.

### 2.4 Repair on load

Every load runs `Layout::repair(binder)` before drawing anything: columns and panes over
the caps are dropped from the end; widths and heights are renormalised; a pane whose
node is gone (deleted on another device, in another project's layout copied by hand) or
whose manuscript is no longer live shows `Empty` with one line ("*Low water* is in the
trash." / "That is no longer in this project."), never an error; a `focus` or `source`
naming no pane falls back to the first pane. A layout naming nothing at all is today's
page: one pane with the open manuscript's view. Repair is pure and host-tested.

### 2.5 What is not in it

Scroll positions and caret positions (each pane keeps its own while open; reopening the
project starts at the top, as today), the feedback rail's state, Find's state, collapse
state (synced in the project, unchanged), and anything typed.

---

## 3. Focus and follow

### 3.1 Focus

One pane is focused. It gets the keyboard, the teal top line, full opacity and its
editor's toolbar; the others dim slightly (mockup `.pane:not(.on) .pb{opacity:.82}`) and
show their prose without a toolbar. A pointer press anywhere in a pane focuses it, before
the press does anything else (the mockup's `mousedown`). While the author types, the chrome
fades as today (`editor_writing`, `state.rs:124`): the binder, the tools rail and every
pane header; the other panes' prose stays as it is.

Focus is per page; it is not an exit. Moving focus flushes nothing: every pane keeps its
own pending save (§7), so the debounce of the pane just left runs to its end and saves
as if the author were still there.

### 3.2 Opening things: replace, beside, split

| Gesture | Opens | Notes |
|---|---|---|
| Click a binder row, a card, a search hit, an outline entry | **In the focused pane** (replaces what it shows) | Today's behaviour, per pane; the pane's own Back returns |
| **Shift**-click (Cmd/Ctrl too) | In a new pane **to the right** of the focused one | Mockup |
| **Alt**-click | In a new pane **below** the focused one | Mockup |
| A link or chip in the text: POV, setting, cast, Appears in, "Notes here", a note's `@`/`$` link | **Beside**: the pane already showing it, else the follow pane, else a split right, else below, else the least recently focused other pane | Mockup's `open(…,"beside")`; the toast says when a pane was reused |
| A tool (Timeline, History, Typography, Beta readers, Calendar) | Q4 (recommended: beside, as above) | Today: replaces the one pane |
| A pane header's split buttons | Splits that pane; the new pane shows Q3's choice | Mockup: the same view |
| Close (×) | Closes the pane (§7); the last pane is emptied, not removed | |

A pane remembers where it came from: **Back** is per pane (`note_return`, `scene_return`,
`timeline_back`, `calendar_return` become one small stack on the pane, not page-wide
fields), so the note opened from a scene's POV chip in the right column returns there, not
to whatever the left column shows. When the grid is full, "beside" reuses a pane and says
"All nine panes are in use, so it opened in *Ines Varga*'s pane." (mockup wording).

### 3.3 Follow mode

A follow pane shows something **derived from the scene the author is writing**, and
changes when that scene changes. Q2 decides what. The recommended version:

- **The source** is the pane the author last focused while it showed a scene
  (`Layout.source`). Focusing a follow pane, a note or the timeline does not change it, so
  clicking into *Ines Varga* to read does not make *Ines Varga* the thing being followed.
- **What a pane can follow** is one field of the source scene's card (P8): **POV** (the
  POV note), **Setting** (the setting note), or, for a timeline pane, **When** (the
  timeline scrolled to the scene's time, the scene's tick highlighted, P8c's
  `timeline_back` mechanism). Set from the pane's ⋯ menu: Follow ▸ POV / Setting / When /
  Off. Several panes may follow, each its own field (POV above, Timeline at When below).
- **Badge**: a follow pane's header says what it follows and from where: "Following POV of
  *Dawn at the marker stones*". With nine panes this is how the author tells a follow pane
  from one that stays put (mockup).
- **When the field is empty** (the scene has no POV) the pane keeps what it showed, and the
  badge says "*Crossing* has no POV", with **+ POV** opening the source's card field.
- **Typing in a follow pane pins it.** The first edit turns following off for that pane
  (badge gone, a one-line toast "Stopped following: you're editing *Ines Varga*. Follow
  again from ⋯"). A pane is therefore never retargeted under text the author is typing,
  which removes the most dangerous new exit (§7.4) rather than only guarding it.
- **Opening beside prefers the follow pane** (mockup): a chip click lands there and turns
  following off for it (it now shows what the author asked for).
- Follow writes nothing to the project and nothing to the server.

### 3.4 The open manuscript, with panes

P9c's single open manuscript (`BookState.manuscript`) becomes **the manuscript of the
focused pane**: a scene's manuscript, a manuscript view's root, a manuscript-specific tool
pane's manuscript; a note, the timeline or the calendar leave it as it was. Everything
§5.2 of P9 lists follows it as now: the binder highlight of the manuscript header, the
sidebar total, Preview, New beta link, the Typography and History a tool button opens,
Find's "This manuscript", Import and Export. A tool pane, once open, keeps the manuscript
it was opened for (P9c's `typography_of` rule, generalised: History of *Tidewater* stays
*Tidewater*'s when the focus moves to *The Salt Road*), and says which in its header.
`plotweb_open_ms/{book}` keeps working, and is still what a project with one pane opens
into.

Fonts become **per pane**: each pane shows its text in its own manuscript's typography
(`open_ms::fonts_root` asked per pane), so *The Salt Road* and *Tidewater* can sit side by
side in their own faces. The font CSS moves from `#editor-main` / `#note-editor-main`
(page-wide ids) to a per-pane scope (`[data-pane="3"] .editor-content …`), generated per
distinct manuscript in view.

The binder highlights **every** row that some pane shows (focused pane's row strong, the
others faint), so the author can see what is open where.

---

## 4. Columns and stacking

### 4.1 Columns (P10 row, part a)

- 1–3 columns. Split right inserts a column after the pane's own and gives the new one
  half of that column's width. Closing a column gives its width to its left neighbour
  (the right one if it was first).
- **Resize**: a 6px handle between columns (pointer drag, a double-click resets to equal),
  clamped so no column is narrower than `PANE_MIN_PX` (400px, tuned on real screens in
  P10c). Widths are shares of the stage, so a window resize keeps proportions.
- **The binder** (decision 4): it stays the 276px sidebar while the columns fit beside it
  (`276 + columns × 400 ≤ width`) and **becomes a sheet once three columns are open**
  (at 1440px three columns get 480px each). As a sheet it slides over the panes from the
  left, opened by the binder button at the top of a 44px **tools rail** that takes the
  sidebar's place and keeps the tools strip's icons (Timeline, Typography, Beta readers,
  History, Preview, Theme, All projects, Sign out); a row opened from the sheet closes it,
  as the phone sheet does now. Ctrl+B (Cmd+B) toggles it. With two columns at a width where
  they no longer fit beside it (`< 1076px`) the binder is a sheet too.
- **Grid or tabs**: at 1000px and wider the layout is drawn as columns whenever every
  column gets at least `PANE_MIN_PX`; otherwise (narrower windows, three columns under
  1200px) it is drawn as **tabs** (§6). The layout itself never changes with the window:
  widening it again brings the columns back.

### 4.2 Stacking (part b)

- 1–3 panes per column. Split down inserts below and halves the pane's height. Close gives
  the height to the pane above (below if it was the top one).
- A 6px handle between stacked panes resizes them, with a minimum of 120px.
- **A short pane folds**: under 260px tall, the scene card collapses to its one-line
  summary (mockup), the editor toolbar shows only when focused, and the pane header
  shrinks to one 28px line.
- Stacking costs height, not measure (mockup); it is the cheap way to keep reference
  material beside the writing, so presets lean on it (§5.4).

### 4.3 The pane header

One strip per pane, replacing today's editor topbar row where it would duplicate it:
crumb (*The Salt Road* › Ch. 1 › *Dawn at the marker stones*, or the tool's name and
manuscript), the save state dot, the follow badge, and on hover or focus the buttons
**Split right**, **Split down** (hidden at the cap), **⋯** (Follow ▸, Open in new pane ▸,
Close others) and **Close**. The editable title stays in the editor (it is the node's
title, not the pane's). With one pane on screen the strip is not drawn at all and the page
looks exactly as today.

---

## 5. Edge-drop splits, shortcuts and presets (part c)

### 5.1 Drop targets

A row dragged over a pane shows one of three targets (mockup `zone()`):

- **Right edge** (the pane's right 30%): split right and open there; offered only while
  there are fewer than three columns.
- **Bottom edge** (bottom 30%): split down and open there; only while the column has
  fewer than three panes.
- **Anywhere else**: open in this pane (replace).

The right edge wins where the two overlap. At a cap the edge simply is not offered (the
pane highlights as "replace"). Drops use rinch's drag events, the same mechanism as the
binder's drop rows (P7c), which works natively.

### 5.2 From where

- **Binder rows** (every row: scenes, notes, manuscripts, trash rows open read-only as
  today). The drag that moves a row within the binder is the same drag: over the binder it
  moves, over a pane it opens. Nothing is moved by dropping on a pane.
- **Cards** in the manuscript view and **ticks** on the timeline.
- **Pane headers**: dragging a header onto another pane's edge moves that pane there
  (deferred to a later slice if P10e runs long, §15; close and reopen does the same).
- **Not** text links inside prose (a drag inside the editor selects text).

### 5.3 Keyboard and menu equivalents

Every drop has a non-drag path (the binder's "Move to…" rule, P7):

- Row ⋯ menu: **Open in new pane ▸ Right / Below**, and **Open beside**.
- **Ctrl+Alt+←↑→↓** moves focus between panes (mockup); **Ctrl+Alt+Shift+→ / ↓** splits
  the focused pane right / down; **Ctrl+Alt+W** closes the focused pane; **Ctrl+Alt+F**
  toggles follow (POV) on it; **Ctrl+B** toggles the binder sheet. Native through
  `rinch_core::on_app_key` (`mod.rs:697`), web through the page's `keydown` listener, as
  Ctrl+S and Ctrl+F are now.
- Shift-/Alt-click (§3.2) work on every row and card.

### 5.4 Presets

A layout control in the pane bar (mockup `seg`), a row of small grid icons. Q5 decides
the set. Recommended four:

| Preset | Shape | Fills |
|---|---|---|
| **Single** | `[1]` | The focused pane |
| **Side by side** | `[1,1]` | Focused pane · a POV follow pane |
| **Writing + notes** | `[1,2]` | Focused pane · POV follow pane over a Timeline following When |
| **Three columns** | `[1,1,1]` | Focused pane · POV follow · Timeline at When |

Applying a preset **keeps every pane it can** in reading order (column by column, top to
bottom), fills new places with the list above, and closes the rest through §7's close
(nothing pending is lost; a pane holding unsaved text is flushed like any close). The
mockup's `[1,3]`, `[2,2]` and `[3,3,3]` stay reachable by splitting.

### 5.5 A full grid

At nine panes the split buttons and edges disappear; "beside" reuses the follow pane, then
the least recently focused other pane, and says so (§3.2).

---

## 6. Narrow screens (part d)

### 6.1 Breakpoints

| Width | Drawn as | Binder |
|---|---|---|
| ≥ 1000px, columns fit (§4.1) | Columns and stacks | Sidebar, or sheet at three columns / when they do not fit |
| 769–999px, or columns do not fit | **Tabs**: one pane at a time, a tab strip at the top in reading order | Sidebar if it fits beside one 400px pane, else sheet |
| ≤ 768px (phone) | **Stops**: one pane at a time, a switcher along the bottom (Q7) | The bottom sheet, as today |

The thresholds are those of the mockup (`@media (max-width:1000px)` tabs) and today's phone
sheet (`css.rs:1925`). The layout record is the same at every width; only the drawing
changes, so rotating a tablet or narrowing a window never loses a pane.

### 6.2 Tabs

A tab per pane, column by column, top to bottom (mockup `renderPanes`): the node's title
(or the tool's name), the follow badge as a small dot, a close ×. The focused pane is the
selected tab. Splits from a tab add a tab after it; the tab strip scrolls sideways past the
width. A follow pane retargets while its tab is not selected and shows the new content when
selected.

### 6.3 The phone

Q7 decides. Recommended (the mockup's Phone view): each pane is a **stop** on a bottom
switcher; the switcher scrolls once there are more than four; a tap switches. The binder
stays the bottom sheet opened from the topbar's menu button (P7c), opening over whichever
stop is in front. A tap on a POV chip jumps to the stop showing it (or opens it beside, as
§3.2). The switcher **hides while the author types** (the soft keyboard is up and
`editor_writing` is set) and comes back with the chrome. On a phone the default is one
stop; splitting is only "Open beside" (a new stop), never right/below, and the layout is
the phone's own (per device). Long-press in the switcher closes a stop.

### 6.4 The binder sheet rule, in one place

The binder is a sheet when (a) the width is ≤ 768px, or (b) three columns are open, or
(c) `276 + columns_drawn × 400 > width`. Otherwise it is the sidebar. One pure function
(`panes_model::binder_is_sheet(width, layout)`), host-tested, used by both the drawing and
the e2e phone/desktop specs.

---

## 7. Closing, replacing and retargeting without losing work

### 7.1 Surfaces: the registry (spike 2's design)

Every editor becomes a **surface**, keyed by a `SurfaceId` = the pane's id:

```rust
/// One per pane that can show text (`pages/book/surface.rs`).
pub struct Surface {
    pub pane: PaneId,
    pub handle: EditorHandle,              // made once per pane, reused as today's are
    pub loaded: Signal<Option<String>>,    // node id whose text the model holds (was loaded_*_id)
    pub dirty: Signal<bool>,               // (was chapter_dirty / note_dirty)
    pub timer: Signal<Option<TimeoutHandle>>,
    pub mode: Signal<Mode>,                // Scene or Note: decision 2, fixed at open
    pub title_edit: Signal<Option<TitleEdit>>,
    pub synopsis: …, pub sigils: …, pub back: Signal<Vec<View>>,
}
```

- **Page state splits in two.** `BookState` keeps what is truly per page (book id, page
  token, binder, beta, find, the layout, the focused pane); a `PaneState` holds what each
  pane needs (its surface, its view, its scroll, its Back stack, its scene card). Every
  `active_pane.get()` (53 reads) becomes either "the focused pane" (tools, Find, the
  open manuscript) or "this pane" (a pane's own render and callbacks). Each read is decided
  explicitly in P10b's diff, and named in its description.
- **The device store** keys surfaces by `SurfaceId`, not by `BodyKind`:
  `ACTIVE_*_BODY` → `BOUND: HashMap<SurfaceId, doc_id>`; `*_SESSION` → sessions per
  **document** (§8), each listing the surfaces showing it; `claim_surface(surface, doc)`,
  `surface_holds(surface, doc)`, `hold_read_only(surface, …)`, `release_surfaces()` (every
  surface), `open_body_ids()` (every bound document). The BodyKind still travels with the
  attach (a note's naming rules need it), but it no longer picks a slot.
- **Sync** asks `local_store::body_is_open(doc)` as now, which now means "some surface
  shows it"; `register_body` drops only bodies no surface shows.

### 7.2 Per-pane flush

`flush_pending_edits(state, store)` becomes two functions:

- `flush_surface(pane)`: today's arm for that pane's mode, with `claim_write(loaded,
  dirty, target)` on **that pane's** signals, the stall veto, the word count, the note's
  project writes, `flush_chapter_title` and `flush_synopsis` for that pane. Unchanged rules,
  one pane.
- `flush_all(state, store)`: `flush_surface` for every pane, for the exits that leave the
  page or the account (dashboard, sign-out, account switch, `pagehide`/hidden, a
  history restore, the duplicate and import flows that flush "what is open" today).

**The rule for exits changes from "flush the active pane" to "flush the pane that is
changing".** An exit that changes what a pane shows calls `flush_surface(that pane)` before
it changes `view`; an exit that leaves the page calls `flush_all`. There is exactly one
function that changes a pane's view, `panes::set_view(state, pane, view)`, and it flushes
first; every opener (§3.2) goes through it. That is the property that keeps the 31
call sites from regressing: they stop naming a pane at all, as 9d1311c made them stop
naming an editor.

Debounce timers capture `(pane, node)` and fire only if that pane still holds that node
(`loaded == node`), exactly as the chapter timer checks `captured_cid` today
(`mod.rs:546-560`); a pane closed before its timer fires was flushed by the close, and its
timer was cancelled with it.

### 7.3 Crosstalk invariants, per pane

The v17 hotfix's two rules hold per surface:

1. **Never load into a handle that holds another document's session**: `set_view`
   detaches the pane's handle (`detach_before_load`) before anything is loaded, and only
   that pane's.
2. **Re-check after every await**: every attach continuation checks
   `surface_holds(pane, doc)` *and* that the pane still exists (a closed pane's id is never
   reused, §2.1), then `state.live()`.

And two new ones:

3. **A pane is never retargeted under typing.** Follow retargets only clean panes;
   typing pins (§3.3). A retarget that meets a dirty pane anyway (a race) flushes it first
   through `set_view`.
4. **A closed pane's handle is destroyed only after its flush.** `close` = `flush_surface`,
   detach, release the binding, drop the handle; never the reverse.

### 7.4 Every exit

| Exit | Before | After P10 |
|---|---|---|
| Open something in a pane (row, card, chip, search hit, Back) | `flush_pending_edits` (active) | `set_view` → `flush_surface(pane)` |
| Close a pane | — (new) | `flush_surface(pane)`, then destroy (§7.3 rule 4) |
| A preset that drops or replaces panes | — (new) | `flush_surface` for each pane it changes |
| Follow retarget | — (new) | only clean panes; else pinned, never retargeted |
| Focus another pane | — | nothing (each pane's timer runs to its end) |
| The node shown is deleted or moved elsewhere (this device or another) | editor stays with a banner (P7 §6) | per pane, unchanged |
| Tab or stop switch (narrow screens) | — | nothing (every pane stays mounted, §9) |
| Dashboard, sign-out, account switch, another project | `flush_pending_edits` | `flush_all` |
| `pagehide` / hidden | `flush_on_hide` | `flush_on_hide` for every pane |
| Role change of the open node (editor mode would change) | flush, reopen | per pane, unchanged |
| History restore, duplicate, import | flush the open one | `flush_all` |

---

## 8. The same document in two panes

Q3 decides whether the author may have it. If yes, and spike 1 passes:

- **One session per document, many handles.** The first pane to open a document makes the
  session as today (host or guest of the stored document); a second pane joins **as a
  guest of the first handle** (`collab_snapshot` → `start_collaboration_guest`), and the
  document's session holds a small **hub**: each handle's `outbound` goes to the one
  `OutboundSink` (stored once) **and** to every other handle's `collab_receive`. rinch's
  rule "the transport owns relaying" (`collaboration.rs:27-42`) is exactly this: a hub
  fanning out raw deltas.
- **Sync merges into the hub**, not into "the" session: `republish_body` and the sync
  merge integrate a remote change once and fan it out to every handle.
- **One stored writer**: only the hub's sink persists, under one generation; the hub
  survives while any pane shows the document, and the last pane to close it flushes and
  drops it.
- **Undo is per pane**: each handle's history records its own typing and maps through the
  other pane's as peer changes (rinch's history does this for collaborators).
- **Saves**: dirty and the debounce are per pane, the stored text per document; a note's
  title and colour save compares against what that pane loaded (`note_heading_saved`), so
  two panes on one note write only what each changed.
- **Find's Replace all** over a scene open in another pane replaces through that scene's
  hub, never by loading it into the focused pane behind the other's back.

**If spike 1 fails**, the second pane is a **live read-only view** (rinch's read-only
guest, `handle/tests/collab/read_only.rs:39`): it shows the text as it changes, with a line
"Also open in the left pane: edit it there", and a click on that line focuses the editable
pane. Nothing else in the design changes.

---

## 9. Performance with nine editors

What must stay cheap is **a keystroke in the focused pane**. The budget is the plan's:
p95 under 16 ms natively and 25 ms on the web, measured from the key event to the next
painted frame, with nine panes each showing a 5,000-word scene.

What P10 does to keep it there, before any measurement:

- **One editor per pane, mounted only for text views.** Today every view is mounted and
  hidden (§1.1). With panes, a pane mounts its current view only; its editor handle is kept
  (not mounted) while it shows a tool, so its undo history survives as it does now. Nine
  panes are nine editors at most, not eighteen (Q1) and not nine copies of every view.
- **Per-pane effects, not page-wide ones.** The effects that today repaint both editors on
  any binder or dictionary change (`mod.rs:383-406`: spell words, user words, the switch)
  and re-read the open node (`mod.rs:307-372`) become per pane and read only that pane's
  node, so a structure write costs nine cheap checks, not nine redraws.
- **Spellcheck runs on visible text only** in unfocused panes, and only after a change to
  that pane's document.
- **Sync**: only the focused pane's document polls at 20s; the others rely on the edit
  nudge and the book's 60s heads sweep (`sync.rs:56`, `:762`). Nine open documents would
  otherwise be 27 polls a minute.
- **The timeline** keeps idling while not visible (ffa7cbd); in a narrow tab layout only
  the selected tab is laid out.
- **Tabs and stops keep panes mounted but hidden**, so switching is instant and nothing is
  flushed; an unselected tab costs memory, not frame time.

**Spike 3 measures, P10a, both platforms**: a throwaway build (not merged) mounts nine
panes in the real page state from P10b's branch (or, if that is not ready, nine
`spellchecked_editor()` handles on a test route like phase 0's `/editor-spike`), each with
a 5k-word scene; a scripted typist types 2,000 characters in the focused pane at 10/s while
another device's edits arrive in two of the others. Web: Playwright, `performance.now()` in
the editor's `on_change` to the next `requestAnimationFrame`, p50/p95/max reported. Native:
rinch MCP `perf_stats` over the same run. Also measured: memory with nine documents, page
open time with nine panes, and one, three and six panes for the curve.

**If it fails**, unfocused panes become **read views** (Q8): the scene's text drawn as
static HTML from the document (the reader's renderer, no editor), updated when the document
changes, turned into the live editor when the pane is focused (a click focuses and places
the caret where it was clicked). The budget is then re-measured with one live editor and
eight read views. A middle step, if the curve says so: the three most recently focused
panes stay live.

---

## 10. Desktop and web

- **Shared code**: the model (`panes_model.rs`), repair, the binder-sheet rule and every
  layout operation are pure and host-tested; the drawing is rsx with `if`/`match` for node
  swaps (never `{move || node}`).
- **Keys**: native `on_app_key`, web `keydown` (§5.3), both calling the same functions.
- **Storage**: localStorage on web, the local store natively (§2.3), behind one module
  (`panes_store.rs`), with `web_only!` around every browser API and no
  `web_sys::window()` in shared code.
- **Resize handles** use rinch pointer events (`ondragmove`, as the timeline ghost does),
  no DOM `mousemove`; the window size natively comes from rinch's click context
  (`mod.rs:1271-1286` uses it for the reveal zone).
- **Drops** use rinch's drag events, proven natively for the binder (P7c).
- **Desktop smoke** every slice: rinch MCP opens three columns, splits, drops a row on an
  edge, types in two panes, closes one inside the debounce, restarts the app and finds the
  layout and the text.
- **Not on desktop in P10**: a pane in its own window (rinch can hold two windows, but the
  page state is one per window today), §15.

---

## 11. Accessibility

- Each pane is a `region` landmark labelled by its crumb ("*Dawn at the marker stones*,
  pane 1 of 3"); the focused pane has `aria-current="true"`.
- Every pointer action has a key or menu path (§5.3); the edge drop's is the row menu's
  **Open in new pane**.
- Focus moves (Ctrl+Alt+arrows) put the keyboard in the pane's editor, or its first
  control for a tool view; the focus ring is the teal top line plus a 2px outline when
  focus arrived by keyboard.
- Narrow screens: the tab strip is a `tablist` with `tab`s and arrow-key movement; the
  phone switcher is the same, labelled "Panes".
- Changes the author did not make in view (a follow pane retargeted, a pane reused when
  the grid is full, a pinned follow pane) are announced through the existing toast, which
  becomes `aria-live="polite"`.
- Dimmed unfocused panes keep text contrast at WCAG AA (the dim is on chrome, not prose,
  in dark mode); `prefers-reduced-motion` turns the sheet slide and the split animation
  into instant changes.

---

## 12. Server, schema and rollout

- **Server**: nothing. No route, no field, no project change; the layout never leaves the
  device.
- **Schema**: `CLIENT_SCHEMA` stays 6. A P10 build writes exactly the project and body
  operations a P9 build writes; an older device on the same project sees nothing different.
- **Rollout** (Q9): P10c–P10e ship behind a **per-device switch**, Settings → This device →
  "Split panes", off by default; with it off the page is today's page (one pane, no split
  controls). P10f turns it on by default (the switch stays, so a device can turn it off).
  With one pane, every slice is byte-for-byte today's page, so the existing e2e suite is
  the parity proof.
- Releases: P10a nothing; P10b can go out alone (it changes no behaviour and is the
  riskiest refactor, so it should meet real use before the grid is built on it); P10c–P10f
  can go out together. Desktop: cut a desktop release after P10f.

---

## 13. Slicing

Each slice is one PR and deploys on its own. Tests as P7–P9 ran them: `cargo test` for the
host crates, `plotweb-web`'s host tests, at low priority (`nice -n 19 ionice -c3`, one
heavy run at a time); e2e in the default mode (and `npm run test:flips` where a slice
touches what a mode changes); phone widths 390 and 360; a desktop smoke through rinch MCP
for every slice with UI.

**P10a: the spikes (nothing merged but results).** Runs spike 1 and spike 3 on a branch.
Spike 1: a host test (native target, real `EditorHandle`s, an in-memory store) with two
handles on one stored document through the hub of §8: 1,000 random interleaved edits from
both, plus remote deltas arriving through the sync path; the two handles, the stored
document reloaded from scratch and a third "server" peer all agree, character for
character; then the same in the browser (a Playwright run on the branch's build) because
the v17 defects were invisible natively. Spike 3: §9's measurement, web and native.
Spike 2 is P10b's design and its exit is P10b's test list. **Output:** a results section
appended to this doc (numbers, what failed, which fallback each decision takes), and the
spike-1 harness kept as a test if it passes. *The author sees:* nothing. **Gate:** P10b
starts only once both results are recorded and Q3 and Q8 are settled against them.

**P10b: surfaces (dark: one pane on screen).** The registry (§7.1), `PaneState` and the
page split, the device store keyed by surface, sessions per document with the hub (or the
read-only mirror if spike 1 failed), sync registration by "some surface shows it",
`set_view`, `flush_surface` / `flush_all` and every exit moved onto them (§7.4, each
named in the PR), per-pane Back stacks, per-pane font scope and the `#editor-main` ids
replaced by per-pane attributes, the layout record and its storage (`v1`, one pane), repair
on load. If Q1 says so, the editor's plumbing is merged here (one surface type, two modes).
*The author sees:* nothing. *Tests:*
- host: `panes_model` (every operation, the caps, repair of every malformed layout,
  `binder_is_sheet`), `claim_write` per surface (the existing tests, now per pane), the
  surface binding (`the_latest_attach_owns_the_surface` per pane; two panes never
  supersede each other; a closed pane's continuation abandons), the layout format (round
  trip, unknown keys kept, a higher `v` set aside);
- e2e: the whole suite unchanged (parity), especially `notes-flush-on-exit`,
  `chapter-body-crosstalk`, `no-save-without-edit`, `editor-title-switch`,
  `two-tabs-store`, `sync-single-writer`, `body-sync`, `account-switch`;
- desktop: open a scene and a note, type, switch, reload; nothing lost.

**P10c: columns and follow (row part a).** Split right, close, 1–3 columns, focus, the
pane header, column resize, the binder sheet and tools rail (§4.1, decision 4), opening
rules (§3.2) with Shift-click, follow mode (§3.3), the open manuscript per focused pane
(§3.4), per-pane fonts, Ctrl+Alt+←/→, the "Split panes" device switch. *The author sees:*
side-by-side panes with the switch on. *Tests:*
- host: opening rules (beside → existing, follow, split, reuse), follow source and field
  resolution, pin on edit;
- e2e `panes.spec.ts`: split, type in both panes, close each inside the 3s and 800ms
  windows (text kept), retarget a follow pane by changing scene (POV pane follows), type in
  the follow pane (pinned, never retargeted), the same scene in two panes (both converge,
  or the mirror if spike 1 failed), two manuscripts side by side in their own fonts, the
  binder sheet at 1440px with three columns, the layout restored after reload, a node
  deleted on another device while open in a pane;
- desktop: the same, through rinch MCP.

**P10d: stacking (part b).** Split down, row resize, short-pane folding, Alt-click,
Ctrl+Alt+↑/↓, closing within a column. *Tests:* host (caps per column, heights); e2e
`panes-stack.spec.ts` (3×3 grid, type in the bottom-right pane, close the middle of a
column inside the debounce, the scene card folded in a short pane); desktop.

**P10e: edge drops, shortcuts and presets (part c).** Drop zones (§5.1) from rows, cards
and ticks; the row menu's Open in new pane; every shortcut of §5.3; the preset control and
its fill rules (§5.4); the full-grid reuse toast. *Tests:* host (preset application keeps
panes in reading order, fills, closes with flush), e2e `panes-drop.spec.ts` (drag a row to
the right edge, to the bottom edge, onto the middle; at the cap no edge; a preset with
unsaved text in a pane it closes: text kept), keyboard-only run of the same; desktop drag
onto an edge.

**P10f: narrow screens, and on by default (part d).** Tabs (769–999px and when columns do
not fit), the phone switcher (≤768px), the binder sheet rule everywhere, the switcher
hiding while typing, tab/stop a11y; the device switch on by default. *Tests:* host
(drawing mode per width); e2e `panes-narrow.spec.ts` at 1280, 900, 390 and 360 (tabs and
stops from the same layout, switching keeps unsaved text, the binder sheet over a stop, a
POV chip jumping to its stop); the full suite with the switch on; desktop window narrowed to
tabs. Cut a desktop release.

**The perf budget** is re-run (§9's harness, kept as `npm run test:perf`, out of the
default suite because CI timing is noisy) at the end of P10c, P10d and P10f, and recorded
in each PR.

---

## 14. Risks and how each is tested

- **Losing the last seconds of typing on a new exit** (close, preset, retarget). One
  function changes a pane's view and flushes first (§7.2); retargeting never touches a
  dirty pane (§7.3); every exit has a row in §7.4 and an e2e inside each debounce window
  (P10c–P10e). P10b keeps every existing exit spec green before any new exit exists.
- **Crosstalk: one document's text written into another.** Bindings per surface, detach
  before load per handle, re-check after every await, pane ids never reused (§7.3);
  host tests on the binding; `chapter-body-crosstalk.spec.ts` run with two panes switching
  quickly in P10c; browser runs, not only native (the v17 lesson).
- **Two handles on one document diverging or doubling text.** Spike 1 before anything
  (P10a); one stored writer per document (§8); the fallback is a read-only mirror.
- **Nine editors too slow.** Spike 3 before anything; §9's structural limits; the read-view
  fallback; the budget re-run per slice.
- **Sync load with nine open documents.** Only the focused document polls; the heads sweep
  covers the rest (§9); measured in spike 3 (requests per minute).
- **A pane naming something gone.** Repair on load and per-pane `Empty` with a reason
  (§2.4); host tests; an e2e deleting an open node on another device.
- **A newer layout destroyed by an older build** (desktop downgrade). Versioned value, set
  aside unread, never overwritten (§2.3); host test.
- **The refactor itself** (150 page signals, 53 reads of the active pane). P10b ships alone
  with nothing visible, every read decided and listed in the PR, the full e2e suite as the
  parity proof, and a release before the grid.
- **Desktop parity.** Every gesture has a key/menu path; rinch MCP smoke every slice.
- **Phones.** One stop by default; the switcher hides while typing; 390/360 specs.

---

## 15. Deferred

- **The merged editor's visible half** (one look and toolbar for scenes and notes), if Q1
  puts only the plumbing in P10.
- **Preview in a pane** (Q10), and the reader's composed pages beside the scene.
- **Moving a pane by dragging its header**; until then close and reopen.
- **A pane in its own desktop window.**
- **Named, saved layouts** beyond the presets; a layout per manuscript.
- **Syncing a layout across devices** (decided per device; could be "send this layout to
  my other devices" later).
- **Scroll and caret positions remembered across reloads.**
- **Graph and Search tools** from the mockup's tools strip (they exist only in the mockup).
- **Following the cast** (a pane per cast member) and following a link chain.

---

## 16. Questions for the author

**Q1. The merged editor: before, inside, or after panes?** (P7 decided to merge the scene
and note editors one day.)
- (a) **Before P10**, as its own slice: one editor for everything, then panes.
- (b) **Inside P10's first build slice, plumbing only**: every pane gets one editor that
  opens a scene or a note in the right mode, so it looks exactly as today; the visible
  merge (one toolbar, one look) stays a later slice.
- (c) **After P10**: each pane carries both editors, as the page does today.

*Recommendation: (b).* The work P10 must do anyway (one editor per pane, one save path per
pane) is most of the merge's plumbing, and doing it once halves the number of editors at a
full grid (nine, not eighteen). (a) delays panes behind a design nobody has drawn; (c)
builds every per-pane table twice and then rebuilds it.

**Q2. What follow mode follows.**
- (a) **A field of the scene you are writing**: its POV note (the default), its setting, or,
  for a timeline pane, its time. Typing in a follow pane stops it following.
- (b) **Whatever you click in the binder**: a preview pane that shows the row you selected
  last.
- (c) **No automatic following**: chips and links just open "beside".

*Recommendation: (a).* It is what the mockup drew ("Side pane follows the scene's POV")
and what P8 deferred here: while you write *Dawn at the marker stones*, *Ines Varga* is
beside it, and when you move to a Tamsin scene, Tamsin is. Chips still open beside, as in
(c), so nothing is lost by choosing (a).

**Q3. The same scene in two panes.**
- (a) **Both editable**: split a scene to look at its start while writing its end; typing
  in either shows in both (only if the first spike proves it safe).
- (b) **The second is read-only**, live, with "Also open in the left pane: edit it there".
- (c) **Never twice**: opening a scene that is already open focuses its pane; a split opens
  an empty pane instead.

*Recommendation: (a), falling back to (b) if the spike fails.* Re-reading an earlier page
while writing is the main reason to split a long chapter. (c) is the safest, but it makes
"Split right" on a scene do something surprising.

**Q4. Where tools open** (Timeline, History, Typography, Beta readers, Calendar, a
manuscript's view).
- (a) **In the pane you are in**, replacing the scene (as today), with Back to return.
- (b) **Beside**: the same rule as a POV chip, so the scene stays where it is.
- (c) **As sheets** over the panes, never in a pane.

*Recommendation: (b).* The point of panes is to keep writing while you look something up;
a tool that throws the scene out of its pane defeats that. With one pane on screen, (b)
behaves like (a) until you split, so nothing changes for a single-pane day.

**Q5. Presets.**
- (a) **Four**: Single · Side by side · Writing + notes (one wide pane, two stacked) ·
  Three columns, filled with the scene, its POV (following) and the timeline at its time.
- (b) **The mockup's seven** (adds 1+3, 2+2 and the full 3×3).
- (c) **None**: splitting only.

*Recommendation: (a).* Four covers the layouts a writer reaches for; the others are one or
two splits away, and seven small grid icons in the bar is clutter.

**Q6. Is the layout remembered per project or once for the device?** (It stays on this
device either way, as decided.)
- (a) **Per project**: *The Salt Road* reopens in three columns, *Short fiction* in one.
- (b) **One layout** for every project on this device (the panes reopen with whatever the
  project has at those places).

*Recommendation: (a).* What sits beside the writing depends on the project (a cast-heavy
novel versus a single story), and the open manuscript is already remembered per project.

**Q7. Panes on a narrow window and on a phone.**
- (a) **Tablet/narrow window: tabs along the top; phone: stops along the bottom** (the
  mockup), the bottom switcher hiding while you type.
- (b) **Tabs along the top everywhere**, phone included.
- (c) **Phone: one pane only**; the desktop's panes do not exist there, and "open beside"
  just opens.

*Recommendation: (a).* The bottom of a phone is where the thumb is, the switcher gets out
of the keyboard's way while typing, and on a tablet the top strip reads like any tabbed
app. (c) is simplest but loses "jump from the scene to its POV and back" on the phone,
which is where it saves the most taps.

**Q8. If nine live editors turn out too slow.** (The third spike decides whether this
arises.)
- (a) **Panes you are not in show the text read-only** and become editable the moment you
  click into them (the caret lands where you clicked).
- (b) **Fewer live panes**: the three you used last stay editable, the rest read-only.
- (c) **Lower the cap** below nine.

*Recommendation: (a), or (b) if the measurement shows three live editors cost nothing.* A
click into a pane already focuses it, so (a) adds nothing you would notice; (c) gives up
the 3×3 you decided on.

**Q9. Turning panes on.**
- (a) **A device switch** (Settings → This device → "Split panes"), off until the narrow
  screens slice lands, then on by default.
- (b) **On for everyone slice by slice**: columns appear in one release, stacking in the
  next.

*Recommendation: (a).* You can try each slice on your desktop while phones and other
users keep today's page, and turn it off on a device if something goes wrong. With one
pane on screen the page is today's either way.

**Q10. Preview as reader in a pane.**
- (a) **Later** (§15): Preview stays a full page, as today.
- (b) **In P10**: a "Reader" pane showing the focused scene's composed page, live as you
  type.

*Recommendation: (a).* The reader is a page of its own with its own loading and places
(P7 §10), and putting it in a pane is a slice by itself. Writing beside a note or the
timeline is what panes are for first.
