# Phase P, slice P10: panes (design pass)

Status: **design agreed** (2026-12-18): the author accepted every recommendation in §16
except Q3, where he chose **(c) never twice**: a scene, note or tool already open in a pane
is never opened a second time; every way of opening it focuses the pane that has it (§8).
**Since 2026-12-25 nothing fades while the author writes**, whatever is said of it below: the
sidebar, the header and the toolbar have collapse buttons (`pages/book/bars_model.rs`). Only a
phone's stops are still put away.
Built so far: P10a (§17), P10b (§18) and P10c (§19, behind the "Split panes" switch).
Written before any code, on `main` at 235d75f (P9 complete). It covers what the book page
is today and why one pane is baked into it, the layout model and where it is kept, focus
and follow mode, stacking, edge-drop splits and presets, narrow screens, keeping work safe
when a pane closes or changes, the one-document-one-pane rule, nine live editors, desktop
and web, accessibility, the sub-PRs, the risks, what is deferred, and the author's
decisions (§16).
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
A document is never open in two panes (Q3 = (c)), so "one per pane" never becomes "two on
one document": each body still has exactly one editor, one session and one stored writer,
as today. None of the three spikes the plan asked for has been run; Q3 retires the first,
the second is P10b's design, and the third (nine editors) runs first, before anything
visible ships. The server and the project document do not change: P10 is a client slice
from end to end.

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
Q1 decided where it goes: its plumbing is merged in P10b (Q1 = (b)).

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
  half was never tried: one stored document written by two sessions (each `OutboundSink`
  records only its own handle's edits, `local_store.rs:713`), one generation re-pointed by
  `republish_body`, one sync registration merging into one of two sessions.
  **Retired by Q3 = (c)**: a document is never open in two panes (§8), so none of these
  questions arises and spike 1 is not run.
- **For 2:** the four-rule `claim_write` and its tests (`flush.rs:303-393`) and the e2e
  exit specs (`notes-flush-on-exit`, `chapter-body-crosstalk`, `no-save-without-edit`,
  `editor-title-switch`) cover one surface per kind; nothing covers a surface that is
  closed or retargeted.
- **For 3:** nothing. No perf harness exists for typing; rinch MCP has `perf_stats` for
  the native window.

So the design treats spikes 2 and 3 as open. **P10a runs spike 3 before anything else**;
spike 2 is P10b's design (§7), and its exit is P10b's test list (§13). Spike 1 is retired
by Q3 = (c). The design below is written for the outcome the plan hopes for, and §9 says
what changes if spike 3 fails (Q8: unfocused panes become read views).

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
    /// Share of the stage width (0.0–1.0; the columns sum to 1). Drawn as a definite
    /// pixel width resolved from the stage on resize, never an `fr` track (§4.1).
    pub width: f32,
    /// 1..=3 panes, top to bottom.
    pub panes: Vec<Pane>,
}
pub struct Pane {
    /// Stable for the life of the pane; never reused within a layout.
    pub id: PaneId, // u32
    /// Share of the column height (the panes of a column sum to 1). Drawn in pixels,
    /// as `width` is (§4.2).
    pub height: f32,
    pub view: View,
    pub follow: Option<Follow>,
}
```

This is the mockup's `columns: [{ width, panes: [{ node, height, follow? }] }]` with a
stable pane id and a focus. Every operation is a pure function on it
(`open(layout, view, how)`, `split_right(layout, pane)`, `split_down`, `close`,
`focus_move(dir)`, `apply_preset`, `retarget_follow`, `back`, `resize`), and the caps are
enforced there: `split_right` refuses a fourth column, `split_down` a fourth pane in a
column, `close` never removes the last pane (it empties it, §3.2). The grid in §4 and the
tabs in §6 are two drawings of the same record.

**One invariant above the caps (Q3 = (c)): no view appears twice.** Every operation that
puts a view in a pane first asks `Layout::find(view)`; if a pane already shows it, the
operation **focuses that pane and changes nothing else** (`Opened::Focused(pane)` rather
than `Opened::Placed(pane)`). `Empty` is the only view that may repeat. §8 lists every path.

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
is normalised to `Manuscript(root)`, as a click on a root row shows its view today, so the
two spellings can never sit in two panes. Two views are the same when their variant and
target are equal: `History(The Salt Road)` and `History(Tidewater)` may both be open, two
`Timeline`s may not (`None` is resolved to the manuscript §3.4 names before comparing). **Preview** stays a route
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
naming no pane falls back to the first pane; a view stored in two panes (a hand-edited or
corrupt value) is kept in the first in reading order and the others show `Empty`. A layout
naming nothing at all is today's page: one pane with the open manuscript's view. Repair is
pure and host-tested.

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

Every row below first applies §2.1's invariant: **if some pane already shows what is being
opened, that pane is focused and nothing else changes** (no split, no replace, no Back
entry). The pane flashes its teal line once so the eye finds it, and on tabs or stops it
becomes the selected one. §8 goes through every path.

| Gesture | Opens (when nothing shows it yet) | Notes |
|---|---|---|
| Click a binder row, a card, a search hit, an outline entry | **In the focused pane** (replaces what it shows) | Today's behaviour, per pane; the pane's own Back returns |
| **Shift**-click (Cmd/Ctrl too) | In a new pane **to the right** of the focused one | Mockup |
| **Alt**-click | In a new pane **below** the focused one | Mockup |
| A link or chip in the text: POV, setting, cast, Appears in, "Notes here", a note's `@`/`$` link | **Beside**: the follow pane, else a split right, else below, else the least recently focused other pane | Mockup's `open(…,"beside")`; the toast says when a pane was reused |
| A tool (Timeline, History, Typography, Beta readers, Calendar) | Beside, as above (Q4); with one pane open, in it, and from a tool's own pane, in its place (§19.1) | Today: replaces the one pane |
| A pane header's split buttons | A new **empty** pane right of / below that pane, focused, listing the last few things opened that no pane shows | The mockup split copied the view; Q3 = (c) rules that out |
| Close (×) | Closes the pane (§7); the last pane is emptied, not removed | |

A pane remembers where it came from: **Back** is per pane (`note_return`, `scene_return`,
`timeline_back`, `calendar_return` become one small stack on the pane, not page-wide
fields), so the note opened from a scene's POV chip in the right column returns there, not
to whatever the left column shows. Back **skips** entries another pane shows now (they are
on screen already) and goes to the first one that is not; with none left, Back is hidden.
When the grid is full, "beside" reuses a pane and says
"All nine panes are in use, so it opened in *Ines Varga*'s pane." (mockup wording).

### 3.3 Follow mode

A follow pane shows something **derived from the scene the author is writing**, and
changes when that scene changes. As decided (Q2 = (a)):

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
- **When the target is already open in another pane** (the author opened *Ines Varga* in
  the left column, and the scene's POV is *Ines Varga*), the follow pane **does not open a
  second copy**: it keeps what it showed, and its badge says "POV *Ines Varga* is open in
  the left column", a click on which focuses that pane. When that pane later shows
  something else or closes, the follow pane takes the target up at the next change of
  source or at once (it re-checks whenever the layout changes, and never while it is the
  focused pane: §19.1 item 9).
- **Opening beside prefers the follow pane** (mockup): a chip click lands there and turns
  following off for it (it now shows what the author asked for), unless another pane
  already shows the target, which is then focused instead.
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
others faint), so the author can see what is open where, and so a click on a faint row
(which focuses its pane, §8) does what the highlight suggests.

---

## 4. Columns and stacking

### 4.1 Columns (P10 row, part a)

- 1–3 columns. Split right inserts a column after the pane's own and gives the new one
  half of that column's width; the new pane is `Empty` (or what was being opened into it,
  §3.2). Closing a column gives its width to its left neighbour
  (the right one if it was first).
- **Resize**: a 6px handle between columns (pointer drag, a double-click resets to equal),
  clamped so no column is narrower than `PANE_MIN_PX` (400px, tuned on real screens in
  P10c). Widths are shares of the stage, so a window resize keeps proportions.
- **Panes are drawn at definite pixel sizes** (P10a, §17.3): each column's width is
  resolved from the stage's width and the record's shares **on every resize** (the window,
  the binder sheet opening or closing, a column handle) and written as pixels; **never
  `fr` or content-sized tracks** (`1fr`, `minmax(0, 1fr)`, `auto`, `min-content`, a flex
  share left to the layout engine). The shares stay in the record; only the drawing is in
  pixels. With `minmax(0, 1fr)` columns rinch re-measures every paragraph of the edited
  pane on about 40% of keystrokes, 22 ms at p95 on the desktop against a 16 ms budget,
  and nothing on the web shows it. The resize source and the flex variant: §10. This
  holds until rinch's fix (§15) lands and a P10 desktop check (§13) shows `fr` tracks
  cheap.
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
- Heights follow §4.1's rule: definite pixel sizes resolved from the column's height and
  the record's shares on every resize, never `fr` or content-sized rows.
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
looks exactly as today. (P10c draws the buttons always, not on hover: a touch screen has
no hover, and a pane that cannot be closed by what is seen is a trap.)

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
pane highlights as "replace"). **A row some pane already shows** offers no targets at all:
while it is dragged, that pane is outlined ("Open here") and the others stay plain, and a
drop anywhere on the stage focuses it (Q3 = (c)). Drops use rinch's drag events, the same
mechanism as the binder's drop rows (P7c), which works natively.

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
  the focused pane right / down (**Ctrl+Alt+H / J / K / U** move left / down / right / up
  and **Ctrl+Alt+Shift+K / J** split right / down too: GNOME keeps the arrow chords);
  **Ctrl+Alt+W** closes the focused pane; **Ctrl+Alt+F**
  toggles follow (POV) on it; **Ctrl+B** toggles the binder sheet. Native through
  `rinch_core::on_app_key` (`mod.rs:697`), web through the page's `keydown` listener, as
  Ctrl+S and Ctrl+F are now.
- Shift-/Alt-click (§3.2) work on every row and card.

### 5.4 Presets

A layout control in the pane bar (mockup `seg`), a row of small grid icons. Four, as
decided (Q5 = (a)):

| Preset | Shape | Fills |
|---|---|---|
| **Single** | `[1]` | The focused pane |
| **Side by side** | `[1,1]` | Focused pane · a POV follow pane |
| **Writing + notes** | `[1,2]` | Focused pane · POV follow pane over a Timeline following When |
| **Three columns** | `[1,1,1]` | Focused pane · POV follow · Timeline at When |

Applying a preset **keeps every pane it can** in reading order (column by column, top to
bottom), fills new places with the list above **skipping anything a kept pane already
shows** (the next item on the list, else `Empty`: a POV follow pane whose POV is already
open in a kept pane starts with its badge pointing there, §3.3), and closes the rest
through §7's close (nothing pending is lost; a pane holding unsaved text is flushed like
any close). The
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

Until P10f the two lower rows were drawn as one pane at a time with "‹ 2 of 3 ›" in its
strip (§19.2); P10f draws them as below (§22).

### 6.2 Tabs

A tab per pane, column by column, top to bottom (mockup `renderPanes`): the node's title
(or the tool's name), the follow badge as a small dot, a close ×. The focused pane is the
selected tab. Splits from a tab add a tab after it; the tab strip scrolls sideways past the
width. A follow pane retargets while its tab is not selected and shows the new content when
selected.

### 6.3 The phone

As decided (Q7 = (a), the mockup's Phone view): each pane is a **stop** on a bottom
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
  `ACTIVE_*_BODY` → `BOUND: HashMap<SurfaceId, doc_id>`; `*_SESSION` → `SESSIONS:
  HashMap<SurfaceId, BodySession>`, one per surface exactly as today's one per kind;
  `claim_surface(surface, doc)`, `surface_holds(surface, doc)`, `hold_read_only(surface,
  …)`, `release_surfaces()` (every surface), `open_body_ids()` (every bound document). The
  BodyKind still travels with the attach (a note's naming rules need it), but it no longer
  picks a slot. Because a document is never in two panes (§8), `BOUND` is one-to-one:
  **`claim_surface` refuses a document another surface holds** (a debug assertion, and in
  release it logs and binds nothing, so the pane shows the text read-only rather than open
  a second writer). `with_body_session(doc)` still finds at most one session, so nothing
  that calls it changes.
- **Sync** asks `local_store::body_is_open(doc)` as now, which now means "some surface
  shows it"; `register_body` drops only bodies no surface shows. Each open body is
  registered once, by its one surface, as today: **two panes never share a body
  registration**, and an open body's merges go into its one session.
- **`store.open_body`** (`store.rs:34`, the rescue comparison base) becomes a map by
  document id, one entry per open body.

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

And three new ones:

3. **A pane is never retargeted under typing.** Follow retargets only clean panes;
   typing pins (§3.3). A retarget that meets a dirty pane anyway (a race) flushes it first
   through `set_view`.
4. **A closed pane's handle is destroyed only after its flush.** `close` = `flush_surface`,
   detach, release the binding, drop the handle; never the reverse.
5. **One document, one surface** (Q3 = (c), §8). Enforced twice: by the layout
   (`Layout::find` before every placement) and by the device store (`claim_surface`
   refuses a document bound elsewhere). The second catches what the first cannot see: two
   nodes that name one body document (which `check_push` refuses, but an old or damaged
   project could hold), and a binding left over by a callback that raced a close.

### 7.4 Every exit

| Exit | Before | After P10 |
|---|---|---|
| Open something in a pane (row, card, chip, search hit, Back) | `flush_pending_edits` (active) | `set_view` → `flush_surface(pane)` |
| Open something another pane already shows | — (new) | nothing: that pane is focused, no pane changes (§8) |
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

## 8. One document, one pane

**Decided (Q3 = (c)): never twice.** A scene, a note, a manuscript view or a tool that
some pane already shows is never opened a second time. Every way of opening it **focuses
the pane that has it**, flashes that pane's teal line once, and changes nothing else: no
split, no replace, no Back entry, no flush (focus is not an exit, §3.1). On tabs and stops
that pane's tab or stop is selected. The rule lives in one place, `Layout::open` (§2.1),
which `panes::set_view` calls for every opener, and is backed by the device store's
one-to-one binding (§7.3 rule 5).

### 8.1 Every path

| Path | When the target is already open in pane *P* |
|---|---|
| Click a binder row, a manuscript-view card, an outline entry, a search hit, an Appears-in entry, a timeline tick, a "Notes here" item | Focus *P*. The focused pane keeps what it shows |
| Shift-click / Alt-click (split right / below) | Focus *P*; no split is made |
| A chip or link opening "beside" (POV, setting, cast, `@`/`$` links) | Focus *P*; the follow pane is not touched and keeps following |
| Edge drop (§5.1) | No drop targets are offered; *P* is outlined while dragging; the drop focuses *P* |
| A pane header's Split right / Split down | Never a question: the new pane opens `Empty` (§3.2), with a list of recent things no pane shows |
| A preset (§5.4) | Kept panes stay as they are; new places skip what a kept pane shows, taking the next fill or `Empty` |
| Follow mode retargeting onto a document *P* shows | The follow pane keeps what it shows; its badge says "POV *Ines Varga* is open in the left column" (click: focus *P*); it takes the target up once *P* no longer shows it (§3.3) |
| Back (per pane) | Entries another pane shows are skipped; Back goes to the first that is not, else is hidden (§3.2) |
| A tool button (Timeline, Calendar, History, Typography, Beta readers) | Focus the pane showing that tool for that manuscript; `History(Tidewater)` beside `History(The Salt Road)` is allowed (different views, §2.2) |
| History: previewing a version of a scene open in *P* | Allowed: the preview is the version's text, read-only, not the live document. A **restore** writes through the server as today; *P*'s open session receives the change through sync |
| Find: a hit in a scene open in *P* | Focus *P* and select the hit there ("This chapter" is the focused pane's scene) |
| Find: **Replace all** | For each scene in scope: replaced through the editor of the pane that shows it, if one does; otherwise opened in the focused pane as today. Never loaded into a second editor |
| A feedback item ("go to quote") | Focus *P* and scroll to the quote there |
| A new manuscript or draft opening (P9d `open_when_live`, P9e) | Focus the pane showing its view if one does; else as a click |
| The structure arriving late, a role change (`mod.rs:307` reopen) | Same pane, same document: not an "open" for this rule |
| A stored layout naming one view twice | Repair keeps the first (§2.4) |

### 8.2 What the rule makes unnecessary

- **Spike 1** (two editors on one document): not run.
- **The per-document hub**, a second session on one document, and `start_collaboration_guest`
  between two local handles: none exists. Each open body has **one editor, one session,
  one `OutboundSink`, one storage generation**, exactly as today, so the question of two
  sinks writing one stored document under one generation (`republish_body` re-pointing
  both) does not arise.
- **Shared body registrations**: two panes never hold one body, so sync's one-registration-
  per-document engine and `with_body_session`'s "the surface holding it" stay true as
  written (§7.1).
- **Per-pane undo across panes**, Replace all through a hub, and the read-only mirror
  fallback: not needed.
- **Two note panes saving one note's title and colour**: cannot happen.

### 8.3 The proof that no path opens a second editor

Kept from P10b on, in every slice:
- **host, property test** (`panes_model`): random sequences of every layout operation
  (`open` with each placement, split, close, preset, follow retarget with random card
  fields and random other panes, back, resize, repair of random stored values) never leave
  two panes with the same non-`Empty` view, and an `open` of a shown view returns
  `Focused(P)` with the layout unchanged but for `focus`;
- **host** (`local_store`): `claim_surface` refuses a document bound to another surface,
  and a refused claim binds nothing;
- **e2e `panes-once.spec.ts`** (P10c, extended in P10d–P10f): with a scene and its POV
  note open, every path of §8.1 is tried against them; after each the page holds exactly
  one editor per document (each pane's editor carries `data-doc`), and the expected pane is
  focused. Run at desktop width, as tabs and as phone stops.

---

## 9. Performance with nine editors

What must stay cheap is **a keystroke in the focused pane**. The budget is the plan's:
p95 under 16 ms natively and 25 ms on the web, measured from the key event to the next
painted frame, with nine panes each showing a 5,000-word scene. (As P10a measured it,
§17.1: to the main-thread frame complete on the web, to the frame's present submitted on
the desktop; a display's vsync can add a frame after either, §17.7.)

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

**Spike 3 measures, P10a, both platforms** *(the plan as written before the spike;
superseded by what was run, §17.1: the harness is committed behind a feature, timing is
the keydown's timestamp to the end of the main-thread frame on the web and injection to
present-submitted in process on the desktop, not `performance.now()` or rinch MCP, and
each run types 1,200 characters)*: a throwaway build (not merged) mounts nine
`spellchecked_editor()` handles, each attached through `local_store` to its own stored
5k-word scene (nine different documents, as Q3 = (c) guarantees), in a 3×3 grid on a test
route like phase 0's `/editor-spike`; a scripted typist types 2,000 characters in the focused pane at 10/s while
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

**Measured (P10a, §17):** nine live editors fit on both platforms in the harness (web p95
6.3 ms, desktop 6.9 ms), so no read views, provided the real page confirms it at P10c
(§17, "What the verdict rests on"); on the desktop only with panes sized in pixels
(§4.1), because rinch's grid re-measures a whole editor per keystroke inside
`minmax(0, 1fr)` tracks (p95 22 ms). The rinch fix is a follow-up for the rinch fork
(§15).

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
- **Pane sizes are pixels** (§4.1, §4.2): definite pixel sizes resolved from the stage on
  resize, never `fr` or content-sized tracks; the shares stay in the record. The stage's
  size comes from:
  - **desktop**: there is no native resize event, so watch the **stage element's
    `bounds_signal()`** in an effect, as the reader re-cuts its pages
    (`reader.rs:2093-2105`: it refreshes after every layout, so a window resize and the
    binder sheet opening both reach it). `rinch::window::window_size()` (reactive, as the
    timeline reads it, `timeline.rs:1252`) sees only the window, not the binder, so it is
    not enough alone. `get_click_context().viewport_width` is read only inside an event
    and cannot drive a resize.
  - **web**: a `ResizeObserver` on the stage (window `resize` alone misses the binder
    sheet).
  - The stage's own size must not depend on the panes' (it is `flex: 1; min-width: 0;
    overflow: hidden` in the workspace), or the pixels feed back into what they are
    resolved from. A resize is drawn one frame late at the old sizes; that is accepted.
  - **Grid or flex**: the evidence (§17.3) is a CSS grid with pixel tracks. If P10c draws
    columns as a flex row instead, each pane needs `flex: none` with its pixel width **and**
    `min-width: 0` or a non-`visible` `overflow`, or taffy's flexbox asks the pane for its
    content's minimum size (`compute/flexbox.rs`, `resolved_minimum_main_size`), the same
    kind of question that costs the re-measure. That variant is not measured: re-run the
    desktop check below on it before relying on it.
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
  **As built (P10f, §22):** on unless this device stored "off": a device that never touched
  the switch gets panes, one that turned it off keeps it off.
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

**P10a: the nine-editor spike (nothing merged but results).** Spike 3 only, on a branch:
§9's measurement, web and native, with the curve at one, three, six and nine panes.
Spike 1 is retired by Q3 = (c); spike 2 is P10b's design and its exit is P10b's test
list. **Output:** a results section appended to this doc (numbers, and whether Q8's
read views are needed, and for how many panes), and the harness kept as
`npm run test:perf`. *The author sees:* nothing. **Gate:** P10b starts once the result is
recorded; if it fails, P10b builds the read view beside the editor (Q8 = (a), or (b) if
the curve allows). *Recorded in §17:* it passed in the harness, Q8 unused (subject to
P10c's check on the real page), panes sized in pixels (§4.1); the harness is kept behind
the `perf-harness` feature (§17.8 says why).

**P10b: surfaces (dark: one pane on screen).** The registry (§7.1), `PaneState` and the
page split, the device store keyed by surface (one session per surface, one surface per
document, `claim_surface` refusing a document bound elsewhere), sync registration by
"some surface shows it", `set_view` with `Layout::open`'s focus-existing rule (§8),
`flush_surface` / `flush_all` and every exit moved onto them (§7.4, each named in the PR),
per-pane Back stacks, per-pane font scope and the `#editor-main` ids replaced by per-pane
attributes (`data-pane`, `data-doc`), the layout record and its storage (`v1`, one pane),
repair on load, and the editor's plumbing merged (Q1 = (b): one surface type per pane,
scene and note modes, looking exactly as today). *The author sees:* nothing. *Tests:*
- host: `panes_model` (every operation, the caps, repair of every malformed layout,
  `binder_is_sheet`), **§8.3's property test that no view is ever placed twice**,
  `claim_write` per surface (the existing tests, now per pane), the surface binding
  (`the_latest_attach_owns_the_surface` per pane; two panes never supersede each other; a
  closed pane's continuation abandons; **a document bound to one surface is refused to
  another**), the layout format (round trip, unknown keys kept, a higher `v` set aside);
- e2e: the whole suite unchanged (parity), especially `notes-flush-on-exit`,
  `chapter-body-crosstalk`, `no-save-without-edit`, `editor-title-switch`,
  `two-tabs-store`, `sync-single-writer`, `body-sync`, `account-switch`;
- desktop: open a scene and a note, type, switch, reload; nothing lost.

**P10c: columns and follow (row part a).** Split right, close, 1–3 columns, focus, the
pane header, column resize, the binder sheet and tools rail (§4.1, decision 4), opening
rules (§3.2) with Shift-click, follow mode (§3.3), the open manuscript per focused pane
(§3.4), per-pane fonts, Ctrl+Alt+←/→, the "Split panes" device switch. *The author sees:*
side-by-side panes with the switch on. *Tests:*
- host: opening rules (already open → focus, follow, split, reuse), follow source and
  field resolution, follow onto a document another pane shows (kept, badge), pin on edit;
- e2e `panes.spec.ts`: split (the new pane empty), type in both panes, close each inside
  the 3s and 800ms windows (text kept), retarget a follow pane by changing scene (POV pane
  follows), type in the follow pane (pinned, never retargeted), two manuscripts side by
  side in their own fonts, the binder sheet at 1440px with three columns, the layout
  restored after reload, a node deleted on another device while open in a pane;
- e2e `panes-once.spec.ts` (§8.3): every path of §8.1 available in this slice (click,
  Shift-click, chips beside, follow, Back, tools, Find hit and Replace all, feedback link,
  History) against an open scene and note: one editor per document, the right pane focused;
- desktop: the same, through rinch MCP;
- **desktop layout cost** (§4.1, §17.3): the real book page with 3 columns of 5,000-word
  scenes, words typed into one pane, rinch's per-frame counters read per keystroke:
  `shape_measure_ifc` and `taffy_measure_calls` stay near one paragraph's cost (single
  digits, not ~50, the whole pane) on every keystroke, and layout time stays near 3 ms.
  Timed with the harness's in-process probe (`perf_panes.rs`, its `native` module: it
  injects keys and reads `rinch::perf::windows()`), which P10c lets drive the real page,
  in a release build with `perf-harness` (never `debug-mcp` in a release build; rinch MCP
  `perf_stats` in a debug build can read the counts alone, which do not depend on the
  profile). It is the check that catches `fr` columns creeping back, which neither the
  web suite nor `test:perf` (the harness's own grid) can see. The same run decides §17's
  condition on Q8: the real page's p95 at 3 columns within 16 ms.

**P10d: stacking (part b).** Split down, row resize, short-pane folding, Alt-click,
Ctrl+Alt+↑/↓, closing within a column. *Tests:* host (caps per column, heights); e2e
`panes-stack.spec.ts` (3×3 grid, type in the bottom-right pane, close the middle of a
column inside the debounce, the scene card folded in a short pane); `panes-once` gains
Alt-click; desktop; **desktop layout cost** as in P10c, on a 3×3 grid of 5,000-word
scenes (rows in pixels too).

**P10e: edge drops, shortcuts and presets (part c).** Drop zones (§5.1) from rows, cards
and ticks; the row menu's Open in new pane; every shortcut of §5.3; the preset control and
its fill rules (§5.4); the full-grid reuse toast. *Tests:* host (preset application keeps
panes in reading order, fills, closes with flush), e2e `panes-drop.spec.ts` (drag a row to
the right edge, to the bottom edge, onto the middle; at the cap no edge; a preset with
unsaved text in a pane it closes: text kept; a preset never fills a place with what a
kept pane shows), keyboard-only run of the same; `panes-once` gains the edge drop (no
targets for an open row, the drop focuses its pane) and presets; desktop drag onto an
edge.

**P10f: narrow screens, and on by default (part d).** Tabs (769–999px and when columns do
not fit), the phone switcher (≤768px), the binder sheet rule everywhere, the switcher
hiding while typing, tab/stop a11y; the device switch on by default. *Tests:* host
(drawing mode per width); e2e `panes-narrow.spec.ts` at 1280, 900, 390 and 360 (tabs and
stops from the same layout, switching keeps unsaved text, the binder sheet over a stop, a
POV chip jumping to its stop); `panes-once` run as tabs and as stops (opening what another
tab or stop shows selects it); the full suite with the switch on; desktop window narrowed
to tabs. Cut a desktop release.

**The perf budget** is re-run (§9's harness, kept as `npm run test:perf` and its desktop
half, out of the default suite because CI timing is noisy) at the end of **every slice
from P10b to P10f** (P10b moves the attach path the harness uses; P10e's presets change
layouts), web and desktop, with the desktop at its default pixel tracks, and recorded in
each PR. From P10c on, the desktop layout-cost check on the real page (above) runs beside
it, because the harness's grid is not the page's.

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
- **A path that opens a second editor on one document** (which would bring back two
  writers of one stored document, the class Q3 = (c) rules out). One rule in
  `Layout::open`, behind `set_view`, which every opener uses; the device store refusing a
  second binding as the backstop; §8.3's property test, store test and
  `panes-once.spec.ts`, extended in every slice that adds a path.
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

- **The merged editor's visible half** (one look and toolbar for scenes and notes): Q1 =
  (b) puts only the plumbing in P10b.
- **The same document in two panes**: decided against (Q3 = (c)). Should it ever come
  back, it needs spike 1 and a per-document hub (one session, several handles); nothing in
  P10 forecloses it.
- **Preview in a pane** (Q10), and the reader's composed pages beside the scene.
- **Moving a pane by dragging its header**; until then close and reopen.
- **A pane in its own desktop window.**
- **Named, saved layouts** beyond the presets; a layout per manuscript.
- **Syncing a layout across devices** (decided per device; could be "send this layout to
  my other devices" later).
- **Scroll and caret positions remembered across reloads.**
- **Graph and Search tools** from the mockup's tools strip (they exist only in the mockup).
- **Following the cast** (a pane per cast member) and following a link chain.
- **Rinch: grid track sizing re-measures editors** (a follow-up for the rinch fork, found
  in P10a, §17.3; until it lands panes are sized in pixels, §4.1).
  - *Where*: rinch-dom's grid layout, i.e. its Taffy fork (rev 02d4ac2)
    `compute/grid/track_sizing.rs`, and the per-paragraph inline-layout (IFC) measure
    cache in rinch-dom. With definite free space and `minmax(0, 1fr)` tracks, CSS Grid
    needs no item's content size to size the tracks, yet the fork asks, and each paragraph
    whose text did not change re-shapes instead of answering from its cache.
  - *Repro*: the P10a harness on the desktop, `PLOTWEB_PERF_PANES='…;n=3;tracks=fr'`
    (§17.8): p95 19.4 ms against 5.3 ms with `tracks=px`; or `n=1;tracks=fr` with
    `PLOTWEB_PERF_CSS='.p10a-pane .editor-content { max-width: none; }'` (the text
    column's width then comes from the track): every keystroke slow (p50 16.7 ms). In the frame stats, slow keystrokes show
    `shape_measure_ifc` 49–50 against 5.
  - *Regression test* (in rinch): a three-column `minmax(0, 1fr)` grid holding three
    editors of 50 paragraphs each; type a word into one; per-keystroke `ShapeMeasureIfc`
    must stay near one paragraph's cost (not ~50), on every letter of the word.
  - *Then*: P10 may draw panes with `fr` tracks again, once the desktop layout-cost check
    (§13) passes with them.

---

## 16. Questions for the author (decided 2026-12-18: every recommendation accepted except Q3 = (c))

| Q | Decided |
|---|---|
| Q1 merged editor | (b) plumbing inside P10b; the visible merge later |
| Q2 follow mode | (a) a field of the scene being written; typing pins |
| Q3 same scene twice | **(c) never twice**: opening it focuses the pane that has it (§8) |
| Q4 tools | (b) beside |
| Q5 presets | (a) four |
| Q6 layout memory | (a) per project |
| Q7 narrow screens | (a) tabs on top, phone stops at the bottom |
| Q8 if too slow | (a) read views for unfocused panes, (b) if the curve allows |
| Q9 rollout | (a) device switch, on by default from P10f |
| Q10 Preview in a pane | (a) later |

The questions as they were asked:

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

*Decided: (c).* Every path is in §8.1; Split right/down opens an empty pane listing recent
things (§3.2); spike 1 and the two-editors-per-document design are dropped (§8.2).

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

---

## 17. P10a results (spike 3, measured 2026-12-18)

**Verdict: in the harness, nine live editors fit the budget on both platforms, so Q8's
read views are not needed, on one condition for the desktop: panes must have definite
pixel sizes; and the verdict holds once the real page confirms it at P10c (below).** On
the web a keystroke with nine live 5,000-word editors, sync running and another device
typing into two of them completes its main-thread frame in 6.3 ms at p95 (budget 25). On
the desktop it takes 6.9 ms at p95 to the frame's present when the panes' columns and
rows are sized in pixels, and 22.2 ms (budget 16) when the same grid is sized with
`minmax(0, 1fr)` tracks: rinch's grid then re-measures every paragraph of the edited pane
on about 40% of keystrokes (17.3, "The rinch cost"). That cost does not depend on how many
editors are live: one live editor and eight read views in the same `1fr` grid fail it too
(26.3 ms), so Q8 would not have fixed it. **What P10 takes from this:** panes are drawn at
definite pixel sizes resolved from the stage on resize, never `fr` or content-sized tracks
(§4.1, §4.2, §10; the shares stay in the record), until rinch's fix (§15) lands; P10c and
P10d check it on the desktop (§13); and every pane keeps a live editor (no read views, Q8
unused). The read-view fallback was measured anyway: switching into a read view costs
26–29 ms on the web and 86 ms on the desktop before the editor is there to type in.

**What the verdict rests on.** "Q8 not needed" is conditional on **a re-check on the
real page at P10c** (§13: the desktop layout-cost check, which times typing on the book
page itself at 3 columns), because the harness's workload leaves out:

- **Editing other than typing forward**: spell-flagged typos (the typed text is spelled
  right, so no new squiggle is drawn per word), Backspace, joining paragraphs, marks
  (italic, bold), paste, IME composition. Only Enter (a new paragraph every five
  sentences) changes the structure.
- **The autosave firing while typing**: typing is continuous at 10 keys a second, so the
  3 s debounce (word count, record, "saved") fires only after the run, never inside a
  measured frame. Flushing a pane on leaving it is timed only inside the read-view switch
  (17.5).
- **The book page's chrome**: the binder, tools rail, pane headers and the per-pane scene
  cards (§4.2) are absent; the grid is the whole window (17.7).
- **The book's typography**: the prose was set in rinch's default editor face (a system
  sans), not the book's fonts (17.7).
- **Other hardware**: one fast Linux laptop (17.1); no Windows, macOS or slower machine.

### 17.1 What was measured, and how

**The harness** (committed behind a Cargo feature, see 17.8) is a page that mounts N
panes in a 3-column grid (1, 3, 6 or 9; 1920×1080), each a chapter editor made by the
chapter editor's own `spellchecked_editor()` (spellcheck plugin, find plugin), with the
book page's per-editor effects (entity words from the notes, the user's words, the
spellcheck switch), each attached to **its own stored scene** through the real
`local_store` attach (`attach_body_inner`: adopt or seed, compaction, the `OutboundSink`
that stores every keystroke in IndexedDB or the desktop store and nudges sync), and
registered with the real sync engine, so every pane's document syncs as an open body does
today (1.5 s push debounce after an edit, 20 s poll, 60 s heads sweep, the provenance
check before the first push). Each pane runs the chapter editor's autosave path on change:
dirty flag, "unsaved", the stall veto, the 3 s timer that counts words, records the count
and marks it saved. The book is opened as the book page opens one (`open_page`, the book,
chapters, notes, tree extras, `local_book::enter`, `body_to_open` per chapter). Each run
seeds a fresh project (nine scenes of about 5,000 words, about 45 paragraphs each,
imported over REST) so nothing typed in one run lengthens the next.

**The typing.** A typist clicks into the second paragraph of pane 1, types 50 characters
of warm-up, then 1,200 measured characters at 10 a second on an absolute schedule (five
sentences, then Enter, as prose is written). For N ≥ 3 a second device (another browser
context, signed in to the same account, with its own copy of the harness) types a word into
the last two panes' scenes every 700 ms through the server; the runs check that those words
arrived in the writer's panes and that the writer's typing reached the server.

**Web timing**: Google Chrome 159 (the installed browser, not Playwright's headless
shell) through Playwright 1.61, headless (new headless, full rendering pipeline) and, as a
check, headed inside a nested compositor. Each keystroke is timed from its `keydown`
event's timestamp to a `MessageChannel` task posted from the next `requestAnimationFrame`
callback: **the end of the main-thread frame** (its style, layout and paint recorded and
committed). Rasterising, compositing and showing the frame happen after it on other
threads and the GPU, and are not in the figure (17.7). The frame's begin time (the
rAF timestamp) is kept too: where a key waited for a frame to begin (on battery, 17.4) it
shows how much of the time was that wait. Event Timing (each keydown's handler time) and
long tasks are recorded beside it.

**Desktop timing**: in process. The desktop build is the same page when started with
`PLOTWEB_PERF_PANES`; it injects its own clicks and keys through
`rinch::inject_platform_event`, the queue winit's events take into the event loop, on the
same 100 ms schedule, from a thread. A capture-phase keyboard interceptor
(`rinch_core::set_keyboard_interceptor`, ahead of the editor) pairs each key with its
injection time, and the next frame counter from `rinch::perf::windows()` closes it: the
figure is **injection to the end of the first frame after the key was handled** (style,
layout, paint, and the present **submitted** to the compositor), with that frame's phase
times and rinch's per-frame
counters. That is valid because it is the path a real key takes after winit (event queue,
dispatch, editor, the frame), and it measures the frame the key's change is painted in;
what it leaves out is the OS's input delivery and the compositor's work and scan-out after
the present, which no in-app clock sees. The compositor here was a virtual KWin with no
display; on a physical display its vsync can add up to one more frame (16.7 ms at 60 Hz)
before the key is visible (17.7). rinch MCP's `perf_stats` would read the same counters but needs the
`debug-mcp` feature, which must not be built into a release-like binary; the in-process
clock needs no control port. The window ran inside a nested, headless KWin
(`kwin_wayland --virtual`, 1920×1080), so no window opened in the desktop session; its
scratch data directory was empty at each start. (KWin itself ran with the user's own
config then, and left a `Virtual-0` output in it: 17.8 now gives it its own.)

**Builds** (release-like, as the task asked): web `trunk build --release --features
perf-harness` (wasm-opt `z`, as production); desktop `cargo build --release --features
perf-harness` (no `debug-mcp`); the server a debug build on a scratch data directory
(it serves sync; its speed does not enter a keystroke's time). Everything (builds, the
server, Chrome, the desktop app) ran under `nice -n 19 ionice -c3`.

**Machine**: AMD Ryzen 9 9955HX (16 cores, 32 threads), 30 GB, NVIDIA RTX 5060 Max-Q
beside the Radeon iGPU, Linux 7.0.0-48, KDE Plasma (Wayland). **Load control**: one run at
a time, each after the build it needs (never beside a build); the load average and power
state recorded before and after every run (with its results); no other process was
reniced. Other sessions' work ran on the machine at times (a Godot test at nice 19 kept
one core busy during some desktop runs; the 1-minute load was 0.2 to 3.7 across the
desktop runs and 0.2 to 3.1 across the headless web runs, 2 to 3 during the read-view
runs). Each figure below pools two runs of 1,200 keys (one run for the pixel-track desktop
figures at N = 1, 3 and 6 and with read views), and the per-run p95s are given beside it:
they agree within about 1.5 ms except in the read-view runs (web 10.0 and 6.3, desktop
`1fr` 20.0 and 29.5). **Power matters
more than N**: part of the session ran on battery in the power-saver profile; those runs
are kept apart (17.4) and every figure in 17.2 and 17.3 is on mains, profile
"performance".

### 17.2 Web (mains, headless Chrome)

| N | p50 | p95 | p99 | handler p95 | per-run p95 |
|---|---|---|---|---|---|
| 1 | 3.0 | 4.2 | 10.6 | 2.2 | 4.5, 4.0 |
| 3 | 3.2 | 4.2 | 16.8 | 2.3 | 4.1, 4.2 |
| 6 | 3.3 | 4.6 | 14.9 | 2.8 | 5.1, 4.4 |
| 9 | 3.9 | **6.3** | 13.9 | 3.0 | 6.1, 7.0 |
| 9, read views | 5.3 | 6.6 | 16.2 | 3.2 | 10.0, 6.3 |

Keystroke to its main-thread frame complete, ms (two runs of 1,200 keys each, pooled;
"handler" is the
keydown's own processing time, Event Timing, the larger of the two runs). Nine editors add
under 1 ms at p50 and about 2 ms at p95 over one; the p99s (11–17 ms) are single frames
that land on a sync round or the other device's words arriving, at every N. **Headed**,
inside the nested compositor (a 60 Hz output, so frames follow a display): N = 1 p50 4.1,
p95 6.0; N = 9 p50 4.9, p95 8.9 (one run each; the machine's load rose to 14 during the
N = 9 run from another session's work). Both well inside 25 ms.

### 17.3 Desktop (mains)

Keystroke to its frame's present submitted, ms (1,200 keys a run):

| N | grid tracks | p50 | p95 | p99 | layout p95 | per-run p95 |
|---|---|---|---|---|---|---|
| 1 | `1fr` | 5.3 | 6.6 | 7.4 | 3.3 | 6.3, 6.8 |
| 3 | `1fr` | 6.4 | 19.4 | 20.4 | 16.0 | 19.6, 19.2 |
| 6 | `1fr` | 7.7 | 20.7 | 21.6 | 16.5 | 20.7, 20.7 |
| 9 | `1fr` | 8.9 | **22.2** | 23.7 | 17.1 | 21.1, 22.7 |
| 9, read views | `1fr` | 8.7 | 26.3 | 37.0 | 21.7 | 20.0, 29.5 |
| 1 | px | 3.9 | 4.8 | 5.3 | 1.5 | 4.8 |
| 3 | px | 4.3 | 5.3 | 6.0 | 1.6 | 5.3 |
| 6 | px | 4.9 | 6.1 | 6.6 | 1.9 | 6.1 |
| 9 | px | 5.5 | **6.9** | 7.6 | 2.2 | 6.7, 7.0 |
| 9, read views | px | 4.0 | 4.9 | 5.4 | 1.7 | 4.9 |

(`1fr` = the grid as first written, `repeat(3, minmax(0, 1fr))`, now `tracks=fr`; px =
the same grid with its columns and rows in pixels, then given as `PLOTWEB_PERF_CSS`, now
`tracks=px`, the desktop's default, which draws the same sizes. The pixel runs used, at
1920×1080 with 1px gaps:

```
N=1  .p10a-grid { grid-template-columns: 1920px !important; grid-template-rows: 1080px !important; }
N=3  .p10a-grid { grid-template-columns: 639px 639px 639px !important; grid-template-rows: 1080px !important; }
N=6  .p10a-grid { grid-template-columns: 639px 639px 639px !important; grid-template-rows: 539px 539px !important; }
N=9  .p10a-grid { grid-template-columns: 639px 639px 639px !important; grid-template-rows: 359px 359px 359px !important; }
```

) The queue wait is under 0.1 ms; paint
and present are about 1 ms each; the rest is layout. With pixel tracks the curve is
gentle: nine editors add 1.6 ms at p50 and 2.1 ms at p95 over one. Style stays at 0.3 ms.

**The rinch cost.** With `minmax(0, 1fr)` tracks, when the text column's width comes from
the track (N ≥ 3: a 640 px pane is narrower than the text measure), a keystroke from the
third letter of a word to its end (about 40% of them) re-measures every paragraph laid out
in the edited pane:
`shape_measure_ifc` 49 and `taffy_measure_calls` 50 against 5 and 6 on the other keystrokes,
and 15 ms of layout (`time_taffy_compute_ns` is nearly all of it) against 3 ms. Every other
counter is the same on both kinds of keystroke (style invalidations, restyled elements,
Taffy style changes, paint). It is not the number of editors (one live editor among eight
read views shows it), not PlotWeb's spellcheck (the same with it switched off,
`spell=off`: p95 19.3 against 21.7 ms on battery), and not the pane being narrow as such
(pixel tracks of the same width remove it); and at full width with the text measure removed
(`max-width: none`, N = 1) every keystroke does it (p50 16.7 ms). So it is rinch's grid:
track sizing over `fr` tracks asks the pane for a content size, and answering means
measuring the editor's paragraphs again. **The fix belongs in rinch** (rinch-dom's grid,
its Taffy fork's `compute/grid/track_sizing.rs` and the measure cache rinch-dom keeps per
paragraph): with definite free space and tracks whose minimum is fixed
(`minmax(0, 1fr)`), CSS Grid needs no item's content size to size the tracks, and a
paragraph whose text did not change should answer an intrinsic-size question from its
cache. A test for it: a three-column `minmax(0, 1fr)` grid holding three editors of 50
paragraphs each, type a word into one, and expect the per-keystroke `ShapeMeasureIfc` to
stay near what one paragraph costs. Not changed in this slice. P10 does not wait for it:
definite sizes avoid it.

**Today's single-pane desktop app** is read not to hit this (from the code, not
measured): the book page is a flex row (`.book-workspace`), and the editor's width comes
from flex items with `overflow` containers (`.editor-scroll { flex: 1; overflow-y: auto;
overflow-x: hidden }`) and the text column's `max-width`, not from a grid track.

### 17.4 On battery (power-saver)

The same harness on battery in the power-saver profile (the laptop was unplugged for part
of the session), as a worst case:

- **Desktop** (one run each, 300–400 keys): N = 9 `1fr` p95 21.7 ms, N = 9 read views
  19.4 ms: about what mains gives, since the cost is layout, not clock speed.
- **Web**: handlers 2.6 ms at p95, and from the frame's begin to the painted frame p95 6
  to 14 ms at every N (N = 9: 8–10 ms). But headless Chrome paces its frames differently
  there: for half-second stretches a key waits for the next frame at 60 Hz or 30 Hz (the
  wait before the frame begins is up to 33 ms), so the keystroke-to-paint p95 is about
  **34 ms at every N, one included** (N = 1: 33.6, N = 9: 34.4). That is the browser's
  frame pacing on battery, not the editors, and today's single editor has it too; it is
  not a reason for read views. The web budget on battery in power-saver is not met by one
  editor either.

### 17.5 The read-view fallback (Q8 = (a)), measured anyway

One live editor, eight read views (the scene as static HTML from its document,
`node_to_html`, redrawn when the document changes), the same typing:

- **Typing**: web N = 9 read views p95 6.6 ms (nine live: 6.3); desktop 4.9 ms with pixel
  tracks (nine live: 6.9), 26.3 with `1fr`. Two milliseconds at most, where nine live
  editors are already well inside the budget.
- **Switching into a read pane** (click to the frame that shows its live editor, focus
  placed; the caret is not placed at the click, which a real read view would add): web
  26–29 ms; desktop **86 ms** with pixel tracks (85–89 ms over eight switches; 72 ms of
  it layout: mounting a 5,000-word editor builds about 92 paragraph layouts and measures
  about 185) and 150–200 ms with `1fr`. Typing straight after a switch: web p95
  7.1–7.5 ms, desktop 6.0 ms.

So read views would cost a visible pause on every click into another pane on the desktop
and save nothing measurable while typing. Q8 stays unused; (b) "three live" is moot.

### 17.6 Memory, opening, sync

- **Memory.** Web: wasm memory 9.5 MB with one editor, 13.5 MB with nine (it
  only grows; about 0.5 MB per 5,000-word editor), JS heap 4–7 MB throughout. Desktop
  resident memory 382 MB with one, 409 MB with nine (about 3.4 MB per editor).
- **Opening** (harness start to every pane attached and its first sync exchange done):
  web about 450 ms with one pane, about 550 ms with nine; desktop 0.8 s with one, 1.1 s
  with nine (pixel tracks; 1.6 s with `1fr`), of which 0.6–0.75 s is opening the book.
- **Sync** while typing (web, requests to `/sync/` per minute): 79 with one pane, 91, 109
  and 127 with three, six and nine, the extra being the other panes' polls and the remote
  words' pulls. The harness keeps today's rule (every open body polls); §9's "only the
  focused pane polls" would bring nine back near one.

### 17.7 What was not measured

- **The book page around the panes**: no binder, tools rail, pane headers or timeline;
  the grid is the whole window. The timeline idles when hidden (ffa7cbd) and the binder
  is not rebuilt by a keystroke, so neither should enter a keystroke's frame, but that
  is not measured here.
- **Panes showing other things**: all nine are scene editors; notes use the same editor
  and are not measured separately.
- **A headed browser on a real display at length**: the headed check (17.2) is two
  runs inside a virtual compositor; no physical display's scan-out is in any figure.
- **What happens after the frame**: the web figure ends with the main-thread frame
  (raster, compositing and display not included); the desktop figure ends when the
  present is submitted to a virtual KWin with no display, so no vsync wait. On a physical
  60 Hz display the compositor can add up to one frame (16.7 ms) on either platform
  before the key is visible. The budget is read as the frame done (§9), not as the key on
screen.
- **The book's fonts**: the harness's text is set in rinch's default editor face (its
  `[data-pm-editor]` rule: a system sans, Roboto here, 16px, line height 1.65), because
  the book page's `#editor-main [data-pm-editor] { font-family: inherit }` rule is not in
  the harness; its own `Playwrite DE Grund` and `Macondo Swash Caps` rules never reach
  the prose. The book page sets Playwrite (a script face, likely dearer to shape) at
  line height 1.8. Not measured; P10c's check on the real page covers it.
- **The workload's omissions** listed under "What the verdict rests on" above (typos,
  Backspace, joins, marks, paste, IME, the autosave firing, scene cards).
- **The desktop's sync request rate** (the web's is above; the desktop runs the same
  engine).
- **Windows and macOS**, and a slower machine: everything here is one fast Linux laptop
  (on battery it held: 17.4). A machine three times slower would not fit 16 ms with the
  desktop's pixel-track p95 of 6.9 ms scaled up; that is not measured.
- **Caret placement at the click** in a read view (the fallback measured focuses the
  editor, it does not place the caret).
- With `1fr` tracks the desktop probe timed 5 of the 8 switches in each read-view run
  (the others were not caught); with pixel tracks all 8.

### 17.8 Running it

Every command ran as `nice -n 19 ionice -c3 <cmd>`, one at a time. The defaults are what
§17's figures used (2 runs × 1,200 keys per N; web `tracks=fr`, desktop `tracks=px`).

**Web** (17.2):

```
cd e2e && npm run test:perf                  # N = 1, 3, 6, 9, two runs each
P10A_READ_ONLY=1 npm run test:perf           # the read-view runs (P10A_READ=1: both)
P10A_HEADED=1 P10A_RUNS=1 P10A_NS=1,9 P10A_CHROME_ARGS=--ozone-platform=wayland \
  npm run test:perf                          # the headed check, inside a nested KWin
```

It builds `plotweb-web/dist-perf` (`trunk build --release --features perf-harness`) and the
server, and serves them over a throwaway data dir (`PLOTWEB_E2E_PERF=1
scripts/run-test-server.sh`). Other knobs: `P10A_NS`, `P10A_RUNS`, `P10A_CHARS`,
`P10A_TRACKS=px`, `P10A_OUT`.

**Desktop** (17.3, 17.5), per run:

```
# 1. a server on :3000 serving dist-perf over a throwaway data dir, kept up for the runs
#    (it builds dist-perf and the server, and writes the marker the specs check):
PLOTWEB_E2E_PERF=1 bash e2e/scripts/run-test-server.sh &
# 2. the build (release, no debug-mcp)
cd plotweb-web && cargo build --release --features perf-harness
# 3. a fresh project for this run (writes <out>/seed.json: username, password, book)
cd e2e && P10A_REUSE_SERVER=1 P10A_SEED_ONLY=1 P10A_OUT=<out> \
  npx playwright test -c perf/playwright.perf.config.ts -g "seed only"
# 4. for N >= 3, the other device, typing into the last two panes, in the background
#    (for CHARS/10 + 40 seconds, + 90 with mode=read)
P10A_REUSE_SERVER=1 P10A_SEED=<out>/seed.json P10A_REMOTE_SECONDS=$((CHARS/10 + 40)) \
  P10A_REMOTE_PANES=$((N-2)),$((N-1)) \
  npx playwright test -c perf/playwright.perf.config.ts -g "remote device only" &
sleep 8
# 5. the app, in a nested headless KWin, with scratch XDG dirs (empty each run)
export PLOTWEB_PERF_PANES="book=<book>;n=<N>;chars=1200;user=<username>;pass=<password>;out=<out>/run.json"
#   optional: ;mode=read  ;spell=off  ;tracks=fr  ;width=…;height=…
#   optional: PLOTWEB_PERF_CSS='<css added after the harness's>'
#    KWin gets a config of its own: it writes its virtual output into the one it finds,
#    and takes that output's remembered size over --width and --height.
KDE_DEBUG=1 XDG_CONFIG_HOME=<out>/kwin XDG_STATE_HOME=<out>/kwin XDG_CACHE_HOME=<out>/kwin \
  dbus-run-session -- kwin_wayland --virtual --no-lockscreen --no-global-shortcuts \
  --width 1920 --height 1080 --socket p10a-wl --exit-with-session ./app.sh
```

where `app.sh` sets `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME` and
`XDG_CACHE_HOME` to scratch directories, `PLOTWEB_SERVER=http://127.0.0.1:3000`, and
runs `./target/release/plotweb-web`. The window closes itself once its JSON is written
(KWin may then exit with a crash code, 139, which is harmless; `KDE_DEBUG=1` keeps its
crash dialog off the desktop). The `1fr` desktop rows
were run on the harness's only grid then, `minmax(0, 1fr)` (now `tracks=fr`), and the
pixel rows with the CSS in 17.3 over it; `tracks=px`, now the desktop's default, draws the
same sizes with no CSS. Results are JSON, one file a run. Run
on mains, on an idle machine, and read the load and power state each file records.

**Why the harness is committed** although §13 said P10a merges only results: it is
compiled only with the `perf-harness` feature, which no production or release build turns
on (the deploy and desktop-release builds use the default features), so a normal build has
no `/perf-panes` page, no `PLOTWEB_PERF_PANES` and none of its code. The changes outside
the feature, all inert:

- Rust: three items made visible to the module (`spellchecked_editor`, `DESIGN_TOKENS`,
  `APP_SHELL_CSS`) and `#[cfg(feature = "perf-harness")]` lines in `local_store.rs` and
  `main.rs`;
- `e2e/scripts/run-test-server.sh`: a branch taken only with `PLOTWEB_E2E_PERF=1`
  (`dist-perf/`, the release trunk build, its marker file);
- `e2e/package.json`: the `test:perf` script; `e2e/perf/` (its own config, never in
  `npm test`);
- `.gitignore` (`plotweb-web/dist-perf/`), `e2e/.gitignore` (`perf/results/`) and an
  `e2e/README.md` section.

The suite's `dist/` never holds it, `npm test` does not run it, and the page types only
into accounts it seeded (`p10a_…`, refusing any other). Every slice from P10b to P10f
re-runs the budget with it (§13, §14), which a results-only merge would have to rebuild.

---

## 18. As built (P10b)

P10b shipped dark: the page draws one pane, opened as it always was, and nothing an
author sees changed. Where the build differs from §7, §8 and §13, or chose where they were
silent:

**Code.** `plotweb-web/src/panes_model.rs` (the layout, pure: `open`, splits, close,
repair, the format, §8.3's property test), `pages/book/surface.rs` (`PaneState`, `Mode`,
`set_view`, `show`/`show_in`, `reopen`, `close`, each pane's debounced saves and its one
change hook), `pages/book/panes_store.rs` (the record), `pages/book/flush.rs`
(`flush_surface`, `flush_all`, `flush_on_hide`), and the device store's surface section
(`local_store.rs`, "Which document each editor surface is bound to").

1. **`PaneState`, not `Surface` plus a pane.** §7.1's surface fields and the pane's own
   (view, Back state, scene-card return points, the note heading, the title edit) are one
   `Copy` struct of signals per pane, `state.panes`; `state.focused()` and
   `state.pane(id)` find them. The editor's `SurfaceId` is the pane's id.
2. **The pane's view is still a `BookPane`**, the page's drawn view (`Editor(id)`,
   `NoteEditor(id)`, a tool), mirrored into the layout's `View` by `surface::model_view`
   (which reads the open manuscript for the manuscript view and Beta readers) and kept in
   step by one effect (`keep_layout_in_step`). The model is what `Layout::open` decides
   on; `BookPane` is what the pane draws. P10c can drop the mirror once panes draw from
   the layout.
3. **Back state per pane, as it was, not a `Vec<View>` stack.** The page's four Back
   slots (`note_return`, `calendar_return`, `scene_return`, `timeline_back`, plus the
   timeline's scroll) moved onto each pane unchanged. A stack with "skip what another pane
   shows" (§8.1) comes with the panes that make it matter (P10c: §19.1 item 8).
4. **One editor per pane, two chromes.** Each pane makes one `EditorHandle`
   (`spellchecked_editor()`) for its life. `mode` (Scene / Note) picks which chrome is
   drawn around it, the chapter editor's or the note editor's, by one reactive `if` in the
   page, so the old chrome is gone before the new one mounts the handle (an
   `EditorHandle` lives in one `Editor` at a time). Both chromes look exactly as before.
   What this costs: the undo history of a pane does not survive a switch between a scene
   and a note in that pane (it did when each had its own editor), and going back from a
   chip's note to its scene fetches the scene again (the scroll position is restored once
   it is loaded, `scene_card::scroll_once_loaded`).
5. **One change hook per pane** (`surface::install`), dispatching on what the pane shows:
   the scene's 3s autosave and writing mode, Find's re-search, or the note's 800ms save
   and its sigil menu. Each debounced save captures `(pane, node)` and writes only if the
   pane still shows that node (§7.2).
6. **Page-wide tools act on the focused pane**: Find (its "this chapter", its walk, its
   replace), the spellcheck menu, the sigil menu and keys, the scene card, the feedback
   rail's "go to quote", Ctrl+S, the open manuscript (§3.4) and the chrome's typography.
   Each read of the old `active_pane` is now `pane.view` inside a pane's render, or
   `state.focused()` outside one.
7. **`claim_surface` refuses by logging**, not a debug assertion: a refused claim binds
   nothing and the pane's editor is made read-only (`hold_read_only`), in debug builds
   too, so a test or a developer sees the same thing an author would. Unreachable through
   the layout today (one pane).
8. **Re-opening what the pane already shows is a no-op** (§8: focus, nothing else).
   Before P10b a click on the open chapter's row fetched and reloaded it; now it does not,
   and no request is made. The one deliberate reload is `surface::reopen` (the structure
   arriving late, the right to edit changing), which flushes first.
9. **Late answers are dropped per pane.** Every chapter or note fetch takes a request
   token from its pane (`begin_request`); a callback for an older one, or for a pane that
   no longer shows that node, does nothing. Opening a note keeps today's timing (the pane
   moves to the note when its fetch lands).
10. **A pane on a tool keeps its editor bound** to the node it last held (as the page did
    before: its editors stayed attached under the manuscript view). P10c, where a node
    left in one pane can be opened in another, has to release a pane's binding when it
    leaves a node, or `claim_surface` will refuse the other pane (safe, but read-only). It
   does, with split panes on: §19.1 item 7.
11. **The `#editor-main` / `#note-editor-main` ids are kept** beside the new attributes.
    Each pane's editor carries `data-pane` (on the chrome's root), `data-surface`,
    `data-mode` (`scene` / `note`) and `data-doc` (on `.editor-content`), and the page's
    font rules for a pane's editor are scoped by `[data-pane="N"]` with that pane's own
    manuscript's fonts (`open_ms::fonts_root_of`); the chrome's typography follows the
    focused pane. The e2e suite addresses the editors through the ids about 150 times, so
    dropping them is left to P10c, where two panes make them ambiguous (the selectors move
    to `[data-pane] [data-mode]` then; P10c kept them instead: §19.1 item 19). The scoped rules out-rank `EDITOR_CSS`'s
    aligned-paragraph `text-indent: 0`, so the pane's block repeats that rule after its own.
12. **Deleting a node shown in a pane** flushes that pane and moves it to the manuscript
    view (as before). With several panes that could be "focused elsewhere" (another pane
    shows the manuscript view); P10c needs `Empty` for it (§2.4), and has it: §19.1 item 10.
13. **The layout record is kept, not applied.** Read as the page opens (repaired), written
    500ms after a change and when the page is hidden or left. Every write reads the stored
    record again first (`panes_store::over`): a record with several panes (a later build,
    in another tab or before a reload) is never written over, and this page stops writing;
    one this build cannot read is copied to `….unread` first. `localStorage` on the web,
    the device store on the desktop.
14. **Sync**: no change of who polls. "Only the focused pane's document polls" (§9) is
    left to P10c, where there is more than one (§19.1 item 13).
15. **`close`** exists and is tested on the host (§7.3 rule 4: flush, detach, release,
    drop), but nothing calls it until P10c draws a second pane.
16. **The perf harness uses the real registry**: its panes attach through
    `attach_chapter_doc` on surfaces 1000+n, and stall vetoes are per surface.
17. **A body its editor leaves mid-round is delivered as a closed body** (`sync.rs`,
    `closed_body_left`). Found by the suite: an editor that moved to another scene while its
    body's first exchange was running abandoned that round, and an open book's closed bodies
    wait for the sweep, a minute later. The same code is on main (`binder-reader-places` "a
    second comment" passes there because the old page was slower to switch); with panes it
    is every pane leaving a body, so the gap is closed here: a body whose engine entry is
    dropped because no editor holds it (item 20), and that still holds unsent work, goes to
    `deliver_body` 1.5s later (once its last edits are stored; a 404 then waits for the
    structure as before). Typed into before its first exchange (§D8), it goes the way #131
    made for closed bodies (`carry_then_deliver`): carried onto the server's copy once,
    nothing kept aside. **Not while a provenance claim of this tab's is unanswered**
    (`sync::claim_is_out`): on a chapter no device has synced yet (an imported one) the
    claim puts this device's seeded document in place of the server's, so typing carried
    onto the old copy meanwhile was refused, its seed gone, and stayed on the device. The
    claim's answer starts the delivery instead. `body-sync.spec.ts` leaves a chapter inside
    its first claim and inside its first exchange, another device's and an imported one,
    with and without coming back while the delivery is in flight.
18. **A closed body's carry gives way to a pane opening the body**
    (`local_store::carry_closed_body_in`). #131 asked whether the body was open before it
    took the document's lock, and of the session, which an attach has only after it lets go
    of that lock. An author coming back as the delivery ran could have had the copy their
    editor had just read replaced under it, its seed gone, so what they typed next would
    have been kept aside instead of sent. Item 17 makes that moment 1.5s after leaving, not
    a minute. It asks under the lock now, and of the binding, which the pane takes before
    anything is awaited.
19. **A step that took a pane's editor and then waited asks again before it touches it**
    (`local_store.rs`). The pane may have moved on meanwhile, and the editor then holds
    another document. Checked again after their waits: the attach's load, the attach's own
    compaction, `republish_body`, `adopt_moved_line`, `install_server_body`, and
    `register_body_session`. The first version of this item named only three of them.
    **Review round 1 found the attach's compaction taken on trust**: it folds the edits in
    the stored log into one snapshot read from the editor, several store reads after it
    began, and then sweeps the log. Left in that window, it published the next document's
    text, or the copy without its log, as this scene's, and unsent typing was gone. It came
    in with #117, so main has it, between two chapters or two notes.
    - **What is asked is the claim, not the document** (`Claim::stands`). Each binding of a
      pane is numbered. An author who leaves a scene and comes back has the pane bound to
      the same document again, by another attach: the first one's step would find the right
      name there and an editor that is not its own.
    - **The editor takes no typing until its document is in it** (`open_for_typing`), from
      the moment the page starts to fetch the node (`hold_for_text`): what was typed into the
      text shown meanwhile went with that text. However the attach ends, the editor is opened
      again to what the book allows, unless the pane moved on. A wait over a second says
      "Opening…" where the save line is. A fetch that fails leaves the editor shut: it holds
      nothing of what is shown; opening the node again fetches again. The same holds from the
      moment the editor's copy is taken to be kept aside until another document replaces it
      (`install_server_body`, `adopt_moved_line`): one store write, 1 to 17 ms measured. Known, and left: keys
      pressed while it is shut are dropped, an IME composition under way is abandoned, an
      image whose upload ends then is not inserted, and on a phone a tap may not raise the
      keyboard until the next one.
    - **An install puts the session it replaces on the new line** before it lets go of the
      lock: a key typed before it and stored only after would find the line moved, and take
      the stored document again, with what was typed since set aside or put in another order.
    - **What was typed after that, during the rest of the attach, is stored before the
      document's lock is let go**
      (`OutboundSink::settle`), under the document it was typed into, wherever the pane is by
      then. An attach that brings the author back waits for that lock, so it reads it. It is
      counted unsent when the session registers, or when the attach finds its pane gone,
      and goes as a closed body then (`left_unattached`): nothing counted it before, as the
      engine holds a body only from its registration on.
    - **If another tab replaced the document during the attach** (only where the browser has
      no Web Locks), the line read with the copy no longer matches: nothing is written
      over the other document, what was typed is kept as a rescued copy together with the
      copy it was typed into, and the pane takes the one now stored. Two publishes inside
      each other can still overwrite one another there, as before: that is what the lock is
      for.
    - **An attach that fails** leaves an editor with no document behind it. The save line
      says so now (the seed refusal's "Unsaved"; since P10c in words of its own, §19.1
    item 14), instead of "Saved".
    Tests: `an_editor_takes_*`, `what_is_typed_while_*`, `an_attach_left_*`, `typing_during_an_attach_*`, `typing_into_a_document_replaced_*`,
    `a_superseded_attach_*` and `a_step_whose_pane_moved_on_*` move the pane on at every
    store call of each step; `attach-race.spec.ts` holds one IndexedDB read open in the
    browser.
20. **A scene left for something that registers no body is let go of all the same**
    (`sync::drop_closed_bodies`). Closed bodies used to be noticed only when the next body
    registered (item 17), so one left for a node with no text, or for text that cannot
    start a session, kept its engine entry, and `deliver_body` took that for an editor
    carrying it, even from the sweep. Every claim and release of a pane runs it now, and an
    entry no editor is attached to no longer stops a delivery.
21. **Opening what the pane already holds does nothing only while its editor is attached**
    (`surface::holds`), or being attached. After a failed attach or a read-only hold the row
    opens it again, unless something was typed into it since: that text is in no document,
    and loading the node again would throw it away. **The latest open wins**: opening
    something the pane holds already, or a tool, makes a node still being fetched for that
    pane late.

**Typing latency, measured again** (2026-12-19, commit `b86e5f3`, §17's harness and
machine, `tracks=px`; nothing else of the slice's running, 1-minute load 0.1 to 0.8
throughout). P10a's figures in brackets. The harness draws its own N panes; the page still
draws one.

| | N | keystrokes | p50 | p95 | p99 |
|---|---|---|---|---|---|
| Web | 1 | 2400 | 2.8 (3.0) | 4.5 (4.2) | 13.5 (10.6) |
| Web | 3 | 2400 | 2.8 (3.2) | 3.6 (4.2) | 16.1 (16.8) |
| Web | 6 | 2400 | 2.9 (3.3) | 3.7 (4.6) | 14.4 (14.9) |
| Web | 9 | 2400 | 3.0 (3.9) | 3.8 (6.3) | 13.7 (13.9) |
| Desktop | 1 | 1200, twice | 3.1, 3.1 (3.9) | 3.5, 3.5 (4.8) | 3.8, 3.7 (5.3) |
| Desktop | 3 | 1200, twice | 3.5, 3.8 | 3.9, 4.5 | 4.3, 4.9 |
| Desktop | 6 | 1200 | 4.1 | 4.5 | 4.9 |
| Desktop | 9 | 1200, twice | 5.0, 4.6 (5.5) | 5.9, 5.0 (6.9) | 6.4, 5.4 (7.6) |

Nothing got slower beyond the spread between runs (web N = 1: per-run p95 3.9 and 4.5). The
lower figures are not claimed as a gain: the two sets were taken on different days.

**Every exit, as moved** (§7.4):

| Exit | Now |
|---|---|
| A binder row, a manuscript card, a search hit, a timeline tick, a "Notes here" item, a scene card's link | `do_switch_chapter` / `open_note_row` on the focused pane → `set_view` (flushes that pane) |
| Back (note → chapter, calendar → its origin, timeline → scene, scene → timeline) | `show_in` / `set_view` on the pane |
| Tool buttons (Timeline, Calendar, History, Typography, Beta readers) | `surface::show` → `set_view` on the focused pane |
| The manuscript switcher, a new manuscript opening (P9d), its History | `flush_surface` (focused) then `set_view` |
| Making a manuscript, duplicate, import, history restore | `flush_all` |
| Dashboard, sign-out, Preview (`leave_page`) | `flush_all` and the layout written |
| `pagehide` / hidden | `flush_on_hide` over every pane, and the layout written |
| Delete of a node a pane shows | `flush_surface` on each such pane, then `set_view(Chapters)` |
| Role change / structure arriving / right to edit (`reopen`) | `flush_surface`, reload in place |
| Find's walk to another chapter | `flush_surface` (focused) |

---

## 19. As built (P10c)

Columns and follow mode, behind Settings → This device → **Split panes**, off by default.
With it off the page is drawn by the code it was drawn by, from one pane, and nothing of
this section runs. The switch is read as a project opens (`panes_settings.rs`:
`localStorage["panes/v1/split"]` on the web, the same key in the local store on the
desktop), so a change takes effect at the next project opened.

**Code.** `pages/book/stage.rs` (where something opens, close, split, focus and the
keyboard, Back, the stored layout, the drawing, the strip, the messages),
`pages/book/follow.rs` (follow mode and its badge), `pages/book/views.rs` (the scene, note
and beta reader views, drawn by both pages), `panes_settings.rs` (the switch);
`panes_model.rs` gained the widths in pixels, the sheet rule, "beside", Back's target and
resizing; `surface.rs` the `Move` a view changes by, `let_go` and the last of `close`.

### 19.1 What differs from the spec, or was chosen where it was silent

1. **With one pane there is no strip** (§4.3), so nothing on the page says it can be split.
   The ways to a second pane are Shift-click (Ctrl, Cmd) on a row, a card or a tick,
   Shift+Enter on them, and any chip or link, which opens beside. The switch's own text in
   Settings says so. The row menu's "Open in new pane" is P10e's (§5.3).
2. **Tools** (Q4 = beside): with one pane a tool opens in it, as today; with several it
   opens beside the scene or note, unless the focused pane already shows a tool, whose
   place it takes. A pane that is **empty** is used before a new one is made.
3. **"Beside" with no room**: the follow pane, else an empty one, else a new column, else
   the pane the author was in longest ago (`Layout::beside`, which is what runs). A
   Shift-click asks for a pane of its own, so it does not go to the follow pane first; an
   empty pane takes it, itself included. The message says which pane was taken and why:
   "All three panes are in use, so it opened in *Ines Varga*'s pane." or "There is no room
   for another pane, so it opened in …".
4. **Text that cannot be saved is never taken off the screen.** A pane whose editor holds
   typing that is in no document (its attach failed, or it holds what sync cannot carry)
   refuses to be closed, replaced, retargeted or sent back, and says so, with "Discard
   that text" beside the message as the only way to let it go. With the switch off such a
   pane behaves as before (the text goes with the click; the save line says "Unsaved").
5. **A note's title and colour are written even when its text cannot be** (not fetched yet,
   or not in its document): `flush::flush_heading`. Also with the switch off, where such a
   title used to be dropped.
6. **A note's pane changes at once**, its title shown from the device's project and its
   editor shut until the text is in. With the switch off a note still appears when its
   fetch lands. A title typed in that moment is kept.
7. **A pane that leaves a node lets go of it** (`surface::let_go`): the session ends, the
   device store's binding is released, the editor is emptied and shut. Another pane can
   then open it. A page that opens or closes releases every pane's
   (`local_store::release_page_surfaces`), or a project opened again would be refused its
   own documents. This settles §18 item 10.
8. **Back is a stack per pane** (20 deep), of views with their scroll places. Only what the
   author opened goes on it: a follow pane's changes, a delete and the stored layout do
   not. What another pane shows, or what is in the trash, is passed over. With the switch
   on the in-view back arrows are hidden beside other panes (the strip has the one Back).
9. **Follow never changes the pane the author is in**, even with the focus there and
   nothing typed; its turn comes when the focus leaves. The one exception is the moment it
   is set from the menu. Typing anywhere in the pane (text, title, colour, time, synopsis)
   pins it, before anything is saved. An empty pane offers the three things it could
   follow, as well as what was opened lately. When the pane recorded as the source no
   longer shows a scene, the scene pane the author was in before it is followed
   (`Layout::follow_source`). Of two follow panes, one takes up what the other has just
   left; when each wants what the other shows, both keep theirs and point at each other.
   **When** never turns excluded and cut scenes on, which is the author's choice for the whole
   page: for a scene behind it the badge says "*Cliff* is hidden: excluded and cut scenes
   are not shown", and the timeline goes to its tick once it is turned on. (The *When* chip itself
   still turns it on: there the author asked to be shown that scene.)
10. **Deleted here**, a node leaves an empty pane saying "“Ines” is in the trash." (the
    manuscript's view if it is the only pane, as before). **Deleted elsewhere**, its pane
    stays as it is, with "In the trash" in the strip: what is typed in it is still saved
    with the note, so the pane closes like any other. The project takes no new title or
    colour for a node in the trash: one typed there is not saved, the save line says "Text
    saved — the title or colour couldn't be", and it goes with the pane. Also with the
    switch off, where the line said "Save failed — retry" of text that was saved.
11. **History's restore** beside other panes leaves the History pane where it is; alone it
    returns to the manuscript's view as before.
12. **Find** shows a hit in the pane that has its scene, focuses that pane, and leaves the
    keyboard in its own field. Replace all replaces through the pane that shows each scene;
    the others are walked through the pane the author was in, which is then given back its
    view and its Back stack. A scene that cannot be opened for it is left alone, and its hits stay
    listed.
13. **Only the focused pane's text asks the server for news by itself** (§9). The others
    send what is typed in them, and hear of other devices by the project's own exchange
    and the minute's sweep; a pane polls again as it is focused.
14. **A failed attach says "Unsaved — couldn't be opened for saving. Copy your changes
    and open it again."** (`stall::NOT_OPENED`), instead of borrowing the line for content
    sync cannot carry. Also with the switch off. Before anything is typed the line says
    "This device could not open its copy, so this may be an older one. Open it again."
    (`surface::NOT_READ`), as soon as the attach fails: what is on screen then is the
    server's text, and what this device held beyond it is not in it.
15. **While the author types** beside other panes the chrome fades in place and nothing
    changes size: a collapsing sidebar would move every other pane's prose, and have each
    pane's text laid out again. Alone, a pane's chrome collapses as today.
16. **A pane under 720px** lays its view out as a phone does: the note's rail under its
    text, narrower margins.
17. **A handle pressed twice** within 400ms makes the columns equal (rinch has no
    double-click event); the arrow keys move a focused handle by 32px.
18. **Ctrl+B** toggles the binder only while it is a sheet, and is Bold in the text. With
    the binder a sheet its "moved to the trash" message is drawn on the page, as the sheet
    may be closed. Ctrl+Alt+← and → are heard through rinch's `on_app_key` on both targets,
    which is asked before the focused editor is: the page's own `window` listener never hears
    an arrow the editor takes. The desktop's listener is asked before the editor's Bold too,
    and cannot see what has the keyboard, so each editor notes the keys it is offered
    (`surface::key_in_prose`).
19. **The ids stay** (`#editor-main`, `#scene-card` and the rest), once per pane that draws
    them, so every spec of the one-pane page passes as written. Nothing looks one up on the
    page: the code asks the pane (`PaneState::find`, from the pane's own root), and the
    specs start from `.pane` (`e2e/tests/panes-helpers.ts`). They should go when the switch
    does.
20. **Closing the focused pane gives the keyboard to its neighbour's text**, as Ctrl+Alt+←
    does, and "Close others" to the text of the pane it keeps: that pane looks focused, so
    the next key belongs there. Where touch is how the device is
    worked (`platform::touch_first`) only the pane is focused, as a text would bring up the
    keyboard on the screen.

### 19.2 Where the columns do not fit (until P10f; replaced by §22's tabs and stops)

§6's tabs and phone switcher are P10f's. Until then, when the columns do not fit (a window
under 1000px, three columns under 1244px with the rail, a phone), **only the focused pane is drawn, the
whole width**. The others stay mounted and hidden, as they are: nothing is flushed, closed
or dropped by a window getting narrower, and widening it brings them back. The strip gets
"‹ 2 of 3 ›" to step through them; a row whose node another pane shows brings that pane to
the front; Split right is hidden, and something opened beside takes over the pane the
author was in longest ago, saying so. On a phone the binder is the bottom sheet it was.

### 19.3 The stored layout

Applied once, as the project's binder arrives (it is what says which nodes are there);
until then the page shows one pane. What was opened in that moment (a scene to read while a
slow project loads; on the desktop, where the layout is read from the store, anything
clicked at once) is written out and opened again after, as a click would. Panes the author
has already put side by side win over the stored ones, and text that cannot be saved leaves
the stored layout for the next time. The panes are filled one after another by the path any
open takes, and **nothing follows and nothing is written until the last is filled**
(`BookState::filling`): a follow pane looking at half a layout would take a note that a later
pane is about to show, leave that pane empty and have it stored so. Each pane starts in the
manuscript this device last worked in (`plotweb_open_ms/{book}`, §3.4), which is waited for
(the desktop reads it from the store) rather than taken as the primary and written back.
They are filled only once the page has settled what the project is opened on
(`BookState::opened_as`): a fill in the same flush as its arrival was opened again at once,
a second fetch and attach for every pane at every load.
Something that is not in the project on this device (feedback on a scene another device made
a moment ago) opens nothing: no pane is made for it, and the message says so.
A layout of several panes with the switch **off** is left as it is and not written over;
it returns when the switch is on again. With it **on**, two tabs of one project each keep
their own panes, and the last to change writes the record. A layout with stacked panes (a
later build's) is left alone (P10d, §20, reads it as its own). A pane whose note is gone is empty and says why; a project
the account cannot open is never drawn, and its record is not touched.

### 19.4 What was safe only because there was one pane

- **Two attaches at once seeded over the stored copy.** The session's first attach runs the
  one-time body sweep (`BODY_STORE_VERSION`); a second one that arrived meanwhile was told
  not to adopt what is stored, seeded a new document from the server's text and stored it in
  the old one's place, with every edit that one held and the server did not. A page that
  opens with two panes met it every time it was loaded. With one pane it took two scenes
  opened quickly, one after the other, while the sweep was still reading: the second one's
  unsent edit was lost (it is on `main`, until this slice lands). An attach now
  waits for the sweep (`local_store::body_docs_swept`), and one that ends with a storage
  error is run again by the next, where it used to leave every later attach of the session
  seeding.
- **What a pane needs after the click that made it belonged to what was clicked.** rinch
  ties an editor's hooks, and on the desktop the answer to a request, to the scope they were
  made in. The first pane is made with the page; the others from a binder row, a chip or a
  Split right, all drawn again as soon as what they say changes (a POV, a title, a word
  count). Their editors went on taking text then with nobody told: never "Unsaved", no
  sigil menu, a follow pane not pinned, and text that could not be saved was let go with
  the pane. The hooks are set as the page (`surface::install`, as `BookState::make_pane`
  did for the signals), and so are a pane's fetches (`load_chapter`, `load_note`,
  `stage::fill`). What else runs on those paths was gone through: the timers are unowned and ask
  `state.live()`, and the effects are the page's, or the drawn pane's own.
- The waiting entry of a bodiless note was dropped when another note opened; it stays while
  any pane's editor holds its document (`name_still_wanted`).
- Find's "wait until the chapter is in the editor" and its Replace all, the feedback quote,
  a history restore and the page-leave flush each took "the" editor; they ask which pane
  holds the scene now. The quote also scrolled the page's first text and, its highlight
  over, rejoined the split text of the page's first editor: both are its own pane's now.
- The binder is rebuilt a moment after a write. A follow pane whose note was trashed here
  read the card from the old one and opened the note again in the pane its delete had just
  emptied; a retarget asks the project itself (`stage::still_there`).
- The page's menus, pickers, card and sigil state, the typography preview and the timeline's
  own signals are each pane's (`BookState::at`).
- An effect that writes what it reads is not run again for it (rinch drops that wake-up):
  harmless with one pane, wrong where one pane's change decides another's. The follow
  panes' effect goes round until nothing moves, and the layout record is brought into step
  after the panes' manuscripts are settled, in the same run.
- A word half composed with an input method went with the keyboard into the next pane's
  editor, as the engine types for all of them through one field: it could have been
  committed there, and where the browser does not end it on a press (DevTools' own input;
  no real input method was tried) that editor took no keys at all. A press in another pane
  now ends it first, where it was written (`panes-ime.spec.ts`). Since 2026-12-21 so does
  any press, with one pane too, and any change of what the pane shows
  (`pages/book/composing.rs`; `composing-leave.spec.ts`).
  The panes' own keys do nothing while a word is being composed. On the desktop rinch
  dropped an unfinished composition when its editor lost the keyboard; since the pin with
  `finish_composition` it writes the word where it was begun, as the web does.
- Closing a pane, or a page with several, left its surface bound and its document counted as
  open for good (§18 item 10; 19.1 item 7).

### 19.5 The budget, on the real page

Release builds, this machine, 2026-12-20, the code of b6419f7, as §17.8 runs them (1,200 keys a run at 10 a
second, 5,000-word scenes, another device typing into the last two panes from N = 3).
Load averages (1 minute) were 1.2 to 2.7, but 4.0 as the first run began, just after the
build.

**The book page itself** (`page=real`, new: `perf_panes.rs` signs the app in, turns the
switch on, stores a layout of N columns, opens the project and types into the first pane),
desktop, 1920×1080, milliseconds from the key to the frame presented:

| Run | p50 | p95 | p99 | max | layout p50 / p95 | `shape_measure_ifc` p50 / p95 / max | `taffy_measure_calls` p50 / p95 / max |
|---|---|---|---|---|---|---|---|
| 3 columns, run 1 | 4.1 | **4.9** | 5.6 | 13.0 | 1.3 / 1.6 | 2 / 2 / 4 | 3 / 3 / 7 |
| 3 columns, run 2 | 4.0 | **4.9** | 5.5 | 9.2 | 1.3 / 1.6 | 2 / 2 / 4 | 3 / 3 / 7 |
| 1 pane, switch on | 3.4 | 4.2 | 4.7 | 10.1 | 1.0 / 1.3 | 2 / 2 / 4 | 3 / 3 / 7 |

Three columns cost 0.7 ms more than one pane does, split between painting and layout: a keystroke measures its own paragraph and nothing
else's. So §17's condition on Q8 is met (p95 within 16 ms) and **no read views are needed**.
The text typed and the other device's words were all on the server after each run.

**The harness's own grid**, re-run on this code:

| | N = 1 | N = 3 | N = 6 | N = 9 |
|---|---|---|---|---|
| desktop p95 (one run) | 3.6 | 4.3 | 5.0 | 5.9 |
| desktop `shape_measure_ifc`, p95 | 2 | 2 | 2 | 2 |
| web p95 (two runs) | 4.0, 3.5 | 4.4, 4.0 | 3.9, 4.5 | 7.9, 5.4 |

P10b's were 3.5 / 3.9–4.5 / 4.5 / 5.0–5.9 on the desktop and 4.5 / 3.6 / 3.7 / 3.8 on the
web. On the desktop nothing moved. On the web nine panes were slower here, 7.9 and 5.4
against 3.8, and the two runs differ by as much; all of it is inside the 16 and 25 ms
budgets.

To run the real page: §17.8's desktop steps with `;page=real` added to
`PLOTWEB_PERF_PANES` and `n` from 1 to 3 (P10d added the rows: `n` up to 9, §20.3).

### 19.6 Tests

- **Browser**: `panes.spec.ts` (the columns, opening rules, follow, Back, tools, the stored
  layout, narrow windows, offline and back, two tabs, another tab's sign-in, the switch
  turned off with unsent text), `panes-follow.spec.ts` (a stored layout put back with follow
  panes in it, two following at once, Setting and When, a trashed and a restored target),
  `panes-attach.spec.ts` (panes closed, replaced and retargeted while an attach, or the
  store's first read, is held open; another project opened meanwhile), `panes-ime.spec.ts`
  (a word half composed in one pane, then another pane pressed), `panes-hooks.spec.ts` (a
  pane is heard after the row, chip or button that opened it is drawn again; text that
  cannot be saved, a note in the trash, the keyboard after a close) and `panes-once.spec.ts`
  (every path of §8.1 that exists; P10b's, extended). No other existing spec was changed.
- **Desktop**, by hand through the rinch MCP server, 2026-12-19, debug build against a
  scratch server, three scenes of 5,600 words: the switch; Shift-click to three panes;
  typing in each; Ctrl+Alt+← and the keyboard with it; Ctrl+B as Bold in the text and as
  the binder sheet elsewhere; a handle dragged; follow POV, retargeted by the next scene
  and by a changed chip, pinned by typing; a pane closed and a pane replaced straight
  after a keystroke; a tool beside; Back; the app closed and started again, with its
  columns, widths and text back. All the typing was on the server.
- **Desktop, again**, 2026-12-20, on b6419f7: Ctrl+Alt+← and → across three panes, each
  word in its own; Ctrl+B as Bold in the text; the focused pane closed straight after a
  keystroke (the keystroke kept; the neighbour has the focus, and its text the keyboard
  once it is clicked or Ctrl+Alt+arrow goes there); the project left, and another opened
  and typed in, the moment a third pane was opened; the remembered manuscript with no
  stored layout; and a 600px window with three columns stored (one pane drawn, "2 of 3",
  typing and stepping on).
- **Desktop, a third time**, 2026-12-20, on 4bcd552: a scene opened by Shift-click, its
  status changed (its row drawn again), then typed in: "Unsaved", and on the server; Ctrl+B
  in it Bold, with the binder a sheet too, which stayed shut; the focused pane closed twice
  and typed on at once, each time into the neighbour.
- **Not tried**: a real input method (the composition spec drives Chrome's own events), and
  Firefox. On the desktop an unfinished composition was dropped when its editor lost the
  keyboard, rinch's rule for every editor then (§19.4 says what replaced it).

---

## 20. As built (P10d)

Stacking, behind the same switch (Settings → This device → **Split panes**, off by default).
With it off nothing of this section runs.

**Code.** `panes_model.rs` gained the rows in pixels (`row_px`, beside `column_px`, both from
one `share_px`), every pane's place on the stage (`pane_rects`), `room_for_row`, `Ask` and
`Room` for `beside`, a focus that moves across to the pane level with it and steps in reading
order (`focus_step`), and `take_heights` / `equal_rows`; `stage.rs` the drawing of stacked
panes, the row handles, Split down, Alt-click (`How::Below`) and the short pane
(`stage::is_short`); `panes_store.rs` takes stacked records as the page's own.

### 20.1 What differs from the spec, or was chosen where it was silent

1. **How stacked panes are drawn.** The columns stay the grid's pixel tracks (§19.5's
   measured drawing); the panes of a column share its one cell, each `align-self: start`
   with its own `margin-top` and `height` in whole pixels (`pane_rects`). Never a row track
   left to the layout engine, never `fr` or `auto`. A grid of row lines for every column's
   boundaries would have needed spans; this needs none, and nothing about it is measured
   from content.
2. **Where an Alt-click and a Shift-click go.** Each asks for a pane of its own (§19.1 item
   3): an empty pane first, then a split, then the pane the author was in longest ago. A
   Shift-click splits right, else **down** (no room for a fourth column); an Alt-click down,
   else right (its column full, or its pane too low for two halves of 120px). A link or a
   chip ("beside"): the follow pane, an empty one, right, below, then the oldest (§3.2's
   order, the mockup's `open`). Alt with Shift held is Alt. Alt with Enter on a row or a
   card is Alt-click, as Shift+Enter is Shift-click. So with three columns a Shift-click or a
   chip now opens **below** the pane the author is in, where P10c reused a pane; the message
   "All nine panes are in use, so it opened in …'s pane." comes once nothing can be split
   ("All three…" only where three single columns are too low to stack). A modifier asks for
   a pane of its own, so Alt on a link or a chip skips the follow pane as Shift does there
   (it is not made to keep the plain chip's order: the follow pane first would turn an
   Alt-click into a plain one whenever a pane follows). Where the pane asked from has no
   room beside it the message says so ("There is no room for another pane beside this
   one"): another column may still have room below, and a new pane opens only beside the
   one it was asked from, never in a column the author is not in (round 1 of review).
3. **Room below** is the stage's own height: a pane can be split down while it is drawn at
   least 240px high (two of `ROW_MIN_PX`), in a column of fewer than three, with the panes
   drawn as columns. Split down is hidden otherwise, as Split right is (§4.3).
4. **Ctrl+Alt+← and →** go to the pane in the next column **level with the middle** of the
   focused one (by the shares; on a line between two, the upper), not to the same row
   number. ↑ and ↓ move within the column. Level by the heights **as drawn** (`row_px`),
   so a share drawn at the 120px minimum counts as 120px; by the shares only before the
   stage is measured. Where the panes are drawn one at a time (§19.2)
   the strip's ‹ › step through all of them in reading order (columns, top to bottom).
5. **Row handles**: 6px, `ROW_MIN_PX` = 120px, a press twice within 400ms makes the column's
   panes equal, ↑ and ↓ on a focused handle move it 32px. A pane stored with no share (or
   less than 120px of the column) is drawn at 120px while the column has room for that.
   **When it has not** (a column of n panes in a stage under n × 120px: a window made low
   after rows were dragged to the minimum, or a repaired `[0, 0, 1]` column) every pane of
   that column is drawn the same height, whatever its share, so none is ever drawn at 0px
   and the focused pane, where typing goes, is always seen (`share_px`; round 1 of review:
   it used to hand out the raw shares, `[150, 75, 75]` at 300px and two panes at 0px for
   `[0, 0, 1]`). The shares are kept, and are drawn again once the window is taller.
   A handle drag ends at its release wherever it is heard: on the drag overlay, at a
   `mouseup` anywhere in the window (web; a browser sends a release outside the window to
   the page that had the press), at the first move with no button held (web: a release
   never heard), and on the desktop when the pointer leaves the window (the overlay covers
   it, so a release outside may reach no element).
6. **The short pane** (under `SHORT_PX` = 260px, and only stacked: a column's only pane is
   never short): `is-short` on the pane. Its strip is one 28px line with smaller buttons;
   its toolbar is `display: none` while another pane has the focus (beside, unfolded, it is
   only made invisible, so the prose never moves; a short pane gives the room back, and its
   prose moves when it is focused: in the review's probe it moved **up** 18.8px, not down
   as this item first said);
   its scene card is the phone's one line (`.sc-fold`). Pressed, that line opens the card
   **over the page**, centred, the phone's sheet drawn as a dialog (`.sc-sheet.is-open`),
   closed by its ✕, Escape or the backdrop, and closed by itself, keeping a synopsis being
   typed (`flush_synopsis`), once the pane is short no more (it draws the whole card again;
   off a phone the dialog would otherwise stay open hidden and come back when the pane was
   next short). The editor's own title and save line are left as they are.
7. **The follow badge** names a stacked pane by its place: "… is open in the top pane of
   the left column", "the bottom pane" with one column; a column's only pane is still "the
   left column".
8. **Reaching for a lower pane's strip.** While typing fades the chrome, it came back only
   for a pointer at the window's top 160px or its edges (`chrome_zone`), so a stacked
   pane's strip, in the middle of the window, could not be reached without Escape. Now the
   top 64px of any pane drawn counts too (`chrome_zone::at_a_pane_top`,
   `stage::reaching_for_a_strip`, web and desktop). Found on the desktop by hand. The
   stage's place is measured at the move on the web (`getBoundingClientRect`, as it can
   move without changing size), and taken from the last layout pass on the desktop.
   Since the small-fixes PR after P10f, a pointer over a lone pane's text is not reaching:
   there the chrome takes its room back and moved the line from under a press. It counts
   again pushed past the window's edge (`chrome_zone::is_reaching`). Panes side by side,
   whose chrome fades in place, and a finger's tap are as before.
9. **Old records load as they were**: the format stays `v1` (it always had `h`), a P10c
   record of single-pane columns reads unchanged, and a stacked one is now the page's (P10c
   left it alone, so a downgrade to P10c leaves this build's record untouched).

### 20.2 The budget

Release builds, this machine, 2026-12-20/21, as §17.8 runs them. **On battery, power profile
`power-saver`** (each result file records it), not on mains as §17.8 asks: the latencies
below are not comparable with §19.5's, and should be run again on mains before P10f. The
counters (layout time, `shape_measure_ifc`, `taffy_measure_calls`) do not depend on power.

**The book page itself** (`page=real`), desktop, 1920×1080, milliseconds from the key to
the frame presented, 1,200 keys a run, another device typing into the last two panes from
N = 3:

| Run | p50 | p95 | p99 | max | layout p50 / p95 | `shape_measure_ifc` p50 / p95 / max | `taffy_measure_calls` p50 / p95 / max |
|---|---|---|---|---|---|---|---|
| 3×3 (nine panes), run 1 | 7.0 | **8.7** | 9.7 | 11.7 | 2.3 / 3.3 | 2 / 2 / 2 | 3 / 3 / 5 |
| 3×3, run 2 | 5.9 | **7.4** | 8.3 | 18.0 | 2.1 / 2.8 | 2 / 2 / 2 | 3 / 3 / 5 |
| 3 columns | 5.7 | 6.6 | 7.1 | 11.4 | 1.8 / 2.2 | 2 / 2 / 4 | 3 / 3 / 7 |
| 1 pane, switch on | 3.5 | 4.2 | 4.7 | 5.4 | 1.0 / 1.3 | 2 / 2 / 4 | 3 / 3 / 7 |

A keystroke in a 3×3 grid still measures its own paragraph and nothing else's (two
measures, three taffy calls, as with three columns and one pane): the rows' pixel heights
keep the other eight panes out of it. Nine panes cost about 2 ms more than one, layout
about 1 ms of it. `perf_panes::real` now lays out `n` up to 9 as the grid it would be
(`real_grid`: up to three columns, then rows) and clicks lower in a stacked pane (a pane a
third of the window high is mostly strip, title, toolbar and scene card); the first 3×3
run, clicking where the 3-column runs did, typed into the scene card and measured nothing,
and is not counted.

**The harness's own grid**, desktop, one run each: N = 1 / 3 / 6 / 9 p95 **5.1 / 5.9 /
6.6 / 9.3**, `shape_measure_ifc` p95 2 at every N. A first N = 9 run (p95 229) and a first
real 1-pane run (p95 294) waited 190–200 ms in `present` on most keys from the middle of
the run on, with style, layout and paint as small as in every other run; each was run
again, as above. That is the nested compositor on battery, not the page.

**Web** (`npm run test:perf`, two runs each): p95 25.8, 33.2 / 24.5, 23.7 / 34.4, 25.2 /
34.9, 34.7 for N = 1 / 3 / 6 / 9, against §19.5's 4.0 to 7.9. The harness's web grid draws
nothing of P10d's (it is its own page), and N = 1 is as slow as N = 9: the key waits ~20 ms
for its frame (`split.toFrame` p50 20.1 at N = 1), the browser's frame pacing on battery.
Not a measurement of this code; to be run again on mains.

### 20.3 Tests

- **Host**: `panes_model` (a column holds three and each split halves the one split;
  closing within a column gives the height to the pane above, or below for the top; rows
  are whole pixels that fill the column above the minimum; every pane has a definite place
  and the places tile the stage; room below only for a pane tall enough for two; Shift- and
  Alt-click order; focus up, down and across to the pane level with it; repair keeps rows,
  a P10c record reads as it was, a fourth pane in a column dropped, bad heights repaired),
  `panes_store` (a stacked record is this build's with the switch on, left alone with it
  off), `chrome_zone` (the top of a lower pane reveals). `plotweb-web`: 678 passed;
  workspace `cargo test`: 939 passed. Round 1 of review added: a column too low for its
  panes draws each the same and none at 0px (`row_px`/`pane_rects` under n × 120px with a
  zero share), focus across to the pane level with it **as drawn** and the upper one on a
  line between two, and `stage::tests` for the "no room" message (all three, all nine,
  beside this one); each failed without its fix. `plotweb-web`: 681 passed.
- **Browser**: new `panes-stack.spec.ts`: a 3×3 grid by Alt- and Shift-click (Split down
  hidden at the cap, every slot a pixel height tiling the stage, the tenth Alt-click
  reusing the oldest with "All nine panes…", Ctrl+Alt+arrows round the grid, typing in the
  bottom right reaching the server, a lower pane's strip reached while the chrome is faded,
  the middle of a column closed straight after typing with its text on the server and its
  height to the pane above, a note pane closed inside its save, the top pane closed,
  nothing unsent, the layout stored as 2·2·2 and back after a reload); a row handle dragged
  (never under 120px, ↓ moves it 32px, kept after a reload); a short pane folding (strip
  28px, card one line opening as a dialog, toolbar only while focused, whole again when
  the pane below closes). `panes-once.spec.ts` gains Alt-click and Split down;
  `panes.spec.ts`'s Shift-click with three columns now splits below. The strip-reveal check
  failed with `stage::reaching_for_a_strip` disabled (opacity stayed 0). Round 1 of review
  added: a handle drag ended by a move with no button held and by a release elsewhere in
  the window (failed without the window listeners: the overlay stayed); the card's dialog
  in a short pane closed, its synopsis kept, when the window is made taller, and not back
  when it is low again (failed without the fix: `is-open` stayed); and in `panes.spec.ts`
  three columns in a window too low to stack, "All three panes are in use, so it opened
  in Tomas's pane." again. Full suite after round 1: 354 passed, the same 3 known failures,
  17 skipped.
  Full suite: 354 passed, 3 failed (the known `cutover-degraded-save:54`,
  `cutover-inline-atoms:103`, `text-alignment:78`), 17 skipped; `npm run test:flips`: 16
  passed, 7 skipped.
- **Desktop**, by hand through the rinch MCP server, 2026-12-20, debug build against a
  scratch server, five scenes of 5,600 words: Alt-click below, Shift-click right, to three
  columns; Split down to a 3×3 grid; typing in a lower pane and closing it (its text on the
  server, its height to the pane above); a row handle dragged until the pane above folded
  (28px strip, one-line card, prose shown); Ctrl+Alt+↑; the app closed and started again
  with its eight panes back (drawn one at a time in the narrower window). Found there: a
  lower pane's strip could not be reached while typing faded the chrome (§20.1 item 8,
  fixed; the fix itself was checked in the browser, not again on the desktop). Not tried on
  the desktop: the card's dialog from a folded pane, Alt+Enter on a row.
- **Seen, not changed**: a pane a third of a 1080px window high but over 260px is not
  short, and its prose has almost no room under the strip, title, card and toolbar (§6's
  threshold; a later slice may want it higher, or the card folded sooner).

## 21. As built (P10e)

Edge drops, the panes' keys and the layout presets, behind the same switch (Settings → This
device → **Split panes**, off by default). With it off nothing of this section runs: no row,
card or tick carries a pane drag, the keys are not the panes', there is no Layout tool.

**Code.** `panes_model.rs` gained the presets' fills and their rules (`PRESET_NAMES`,
`Fill`, `preset_fills`, `Layout::preset_closes`, `Layout::apply_preset`, `Layout::preset`)
and the drop targets (`DropZone`, `EDGE_SHARE`, `Layout::drop_zone`), all pure. `stage.rs`
gained `How::Edge`, the drag that panes hear (`PaneDrag`, `drag_started`, `drag_ended`), the
targets drawn over the panes (`render_drops`, `over_pane`, `dropped_on`), the keys
(`pane_key`) and the presets (`use_preset`, `render_presets`). The binder rows, the
manuscript view's cards and the timeline's ticks start the drag; the row ⋯ menu has the
menu equivalents; `mod.rs` the Layout tool in the tools strip and the rail.

### 21.1 What differs from the spec, or was chosen where it was silent

1. **The targets are an overlay.** While something a pane can open is dragged, the stage
   draws one transparent target over each pane, at that pane's place (`pane_rects`), above
   the binder sheet's backdrop and under the sheet itself (z 199 against 200). The pane
   under it is not a drop target, so the timeline's own targets (a tick onto a lane, a bar
   onto a line) are not heard while a pane drag is on, and an editor never sees the drag.
   Which target is under the pointer is `Layout::drop_zone` from the pointer's place in the
   target box (rinch's click context, as the binder's own rows): right while
   `fx > 1 − EDGE_SHARE` and the layout and the stage have room for a column beside it
   (`stage::room`, so also not where the stage is too narrow), else below on the same terms
   for a row, else this pane. Drawn as in the mockup: a teal box over the right or bottom
   45%, or an inset outline for "this pane".
2. **A row some pane shows**: no target is drawn on any pane, that pane is outlined with an
   "Open here" label, and a drop on any pane focuses it (§8) and opens nothing.
3. **Where an edge drop opens** is `How::Edge(below)`: a new pane right of (or below) the
   pane it was dropped on, taking the focus. Dropped on "this pane" it is a plain click in
   that pane. Should the room have gone between the last move and the drop, it is placed as
   a Shift-click (Alt-click) would be, with the same message.
4. **What starts a pane drag.** Every live binder row (scenes, notes, manuscripts), the
   manuscript view's cards and headings, and the timeline's scene ticks. A **trash** row
   does not: it moves out of the trash within the binder only, and does not open on a
   click either (unchanged since P7c), so it opens on no pane. The binder's own drag is the
   same drag: over the binder it moves the row (unchanged), over a pane it opens there and
   the binder's drop is cleared, so nothing in the binder moves. Cards and ticks are
   `draggable` only with the switch on, so a press on them does what it did before.
5. **Pane headers are not draggable** (§5.2's move): deferred, as §15 lists. Close and
   reopen, or a preset, does the same.
6. **The row ⋯ menu** has, with the switch on, *Open in new pane* ▸ **Right** and
   **Below** (each only while there is room beside the focused pane, as Split right and
   Split down), and **Open beside** (the chip's order: follow pane, an empty one, right,
   below, the oldest). On every row that opens, roots (manuscripts) included. The menu's
   items, and its ⋯ button, now take the keyboard (Tab, Enter or Space): they did not
   before, and §5.3 needs a way to every drop without a pointer. Only Open, Open in new
   pane and Open beside act on Enter or Space; the menu's other items (rename, move, cut,
   delete…) are still pointer-only, as before P10e: left as they are. The ⋯ is a Tab stop
   with the switch off too, shown with a focus ring while it has the keyboard (it was an
   invisible stop at first: review round 1).
7. **The keys** are heard through `rinch_core::on_app_key` on **both** targets, as P10d's
   Ctrl+Alt+arrows were (the page's `window` listener is asked after the editor, which
   takes Ctrl+Alt+arrows for itself): Ctrl+Alt+Shift+→ / ↓ split the focused pane (with no
   room, the "no room" message and nothing else), Ctrl+Alt+W closes the focused pane (not
   the only one: the key is then left alone), Ctrl+Alt+F turns the focused pane's POV
   following on, or off if it follows anything (a pane showing the scene being written
   cannot follow it: a message says so). Which letter a Ctrl+Alt press is (`chord_letter`,
   review round 1): the letter it types on a Latin layout (AZERTY's and Dvorak's W are
   where their W is), the key's place (`code`) for another script (a Russian Ctrl+Alt+W
   types `ц`), and **no chord at all** for a sign, a digit, a dead key or a Latin letter
   beyond a to z (`å`, Polish `ł`: AltGr typing; rinch's key event has no `AltGraph`). `code` alone, as
   first built, was not enough: Windows sends AltGr as Ctrl+Alt, and rinch offers app keys
   before the editor's AltGr check, so on a Czech, Slovak, Hungarian or Croatian layout
   AltGr+W (`|`) closed the focused pane and AltGr+F (`[`) toggled following and was
   swallowed: `[` could not be typed in any pane. The arrows type nothing, so they cannot
   be AltGr text. A **held** key acts once (rinch's key event does not say whether a press
   is the system's repeat, rinch #797, so the page goes by fresh presses: a split, close
   or follow key acts again only once it is let go, or once another key is pressed, since
   a repeat only ever repeats the last key pressed; the repeats are taken, so they type
   nothing). The focus moves repeat, as arrows do. GNOME's default Ctrl+Alt+arrows
   (switch workspace) and Ctrl+Alt+Shift+arrows (move the window to one) take the arrow
   chords before the page sees them, so a second set does the same: **Ctrl+Alt+H, J, K, U**
   for left, down, right, up (an inverted T) and **Ctrl+Alt+Shift+K, J** for split right,
   down. Neither GNOME, Windows, macOS, the browsers nor rinch's editor keymap uses them by
   default (L was left out: it locks the screen on several desktops). On Windows, where the
   arrows work, a layout whose AltGr types on these keys keeps typing. Ctrl+B is P10c's.
8. **The preset control** is not in a pane bar (the page has none: each pane has its own
   strip) but a **Layout** tool (grid icon) in the tools strip under the binder, and in the
   rail where the binder is a sheet; it opens a row of the four presets drawn as small grids,
   the one matching the layout marked (`aria-pressed`). Escape, or a press outside, closes
   it; Escape gives the keyboard back to the tool that opened it (review round 1).
9. **Which panes a preset keeps.** The focused pane always; then every pane holding text
   that could not be written out (`stage::cannot_leave`: closing it would lose the text);
   then panes showing something, then empty ones; ties in reading order. Those kept stay in
   **reading order**, not the focused one first. The rest are closed one by one through
   `surface::close`, each flushed first, before the layout changes; if more panes hold text
   that cannot be written out than the preset has places, nothing changes and a message
   says to copy that text first.
10. **What a preset's new places get.** Each place left is given the next item of the
    preset's list that no kept pane (or earlier place) already **shows or follows**: the
    POV follow pane is skipped where a kept pane follows the POV, the timeline (following
    When) where a kept pane shows the timeline or follows When. A POV note that is merely
    open in a kept pane does not skip it (§5.4: the new follow pane's badge points there).
    A place with nothing left is empty. New panes are made as a stored layout is put back
    (P10c): drawn empty, installed, then each filled through `show_view`, with following
    held off from the first pane closed until all are up (review round 1: at first only
    from after the closes, so a follow pane was moved, and its target fetched, for each
    pane closed on the way), so they open through the one path every view takes and the
    focus stays where it was. Widths and heights are made equal, so choosing the preset in
    use again puts back equal sizes after a resize (left as it is: that is what a preset
    is). The stored layout stays v1.
11. **The full grid** (§5.5) is P10d's "All nine panes are in use, so it opened in …'s
    pane"; an edge is not offered then, and a menu's Right / Below are not shown.

12. **A drag is ended by the page** (review round 1). Every element drag's end, dropped or
    cancelled, clears the panes' targets, the binder's drag and the timeline's
    (`stage::hear_drag_ends`, over rinch's `on_element_drag_end`, which both backends call
    whatever became of the source; registered once a thread, it ends the drags of
    whichever page is open and nothing of one that has left). Until then only the
    source's own `ondragend` ended them, and a source drawn again mid-drag (a binder row
    or a card is keyed by what it shows, so another device renaming it replaces the node)
    took that handler with it: the targets stayed over every pane and took every press
    until the next drag or a reload. The binder's own drag had the same gap from P7c.
13. **A drop that cannot open** (gone while it was dragged) is refused by the opener, with
    its message, before the pane it was dropped on is focused: the focus stays put.
14. **A dropped timeline tick** opens exactly as a click on it does with the switch on
    (`binder::open_row`, only `How` differing): with split panes a tick's click sets no
    `scene_return` either, each pane's Back being its own Back stack (`stage::back`, which
    keeps the timeline's scroll place), so a drop loses nothing a click keeps.

15. **The preset buttons** size to their names (found on the desktop by hand: at a fixed
    70px "Side by side" and "Writing + notes" ran into each other).

### 21.2 The budget

Release builds, this machine, 2026-12-21, as §17.8 runs them (1,200 keys a run at 10 a
second, 5,000-word scenes, another device typing into the last two panes from N = 3).
**On mains, power profile `performance`** (read before the runs and again before each
desktop run: adapter online, battery full); one-minute load 0.4 to 1.6. So P10d's 3×3
numbers (§20.2, on battery) are taken again here, on mains, next to P10e's.

**The book page itself** (`page=real`), desktop, 1920×1080, milliseconds from the key to
the frame presented:

| Run | p50 | p95 | p99 | max | layout p50 / p95 | `shape_measure_ifc` p50 / p95 / max | `taffy_measure_calls` p50 / p95 / max |
|---|---|---|---|---|---|---|---|
| 3×3 (nine panes), run 1 | 5.1 | **6.2** | 6.8 | 8.3 | 1.7 / 2.3 | 2 / 2 / 2 | 3 / 3 / 5 |
| 3×3, run 2 | 4.8 | **5.7** | 6.2 | 7.4 | 1.6 / 2.1 | 2 / 2 / 2 | 3 / 3 / 5 |
| 3 columns, run 1 | 4.1 | **4.9** | 5.5 | 7.2 | 1.2 / 1.7 | 2 / 2 / 4 | 3 / 3 / 7 |
| 3 columns, run 2 | 3.8 | **4.4** | 5.1 | 26.5 | 1.2 / 1.3 | 2 / 2 / 4 | 3 / 3 / 7 |
| 1 pane, switch on | 3.2 | 3.7 | 4.2 | 4.9 | 0.9 / 1.0 | 2 / 2 / 4 | 3 / 3 / 7 |

Three columns are where §19.5 had them (p95 4.9 both runs then); the 3×3 grid on mains is
p95 5.7 to 6.2, against 7.4 to 8.7 on battery (§20.2), and still measures only its own
paragraph. Nothing P10e adds runs while typing (the drop targets exist only during a drag,
the presets only while their row is open). In both runs checked, the text typed and the
other device's words were on the server afterwards.

**The harness's own grid**, desktop, one run each: N = 1 / 3 / 6 / 9 p95 **3.8 / 4.1 / 5.0
/ 5.0**, `shape_measure_ifc` p95 2 at every N (§19.5: 3.6 / 4.3 / 5.0 / 5.9).

**Web** (`npm run test:perf`, two runs each): p95 3.5, 3.3 / 3.5, 3.3 / 3.6, 3.5 / 3.9,
3.8 for N = 1 / 3 / 6 / 9 (§19.5: 4.0 to 7.9; §20.2's 24 to 35 were the browser's frame
pacing on battery). All inside the 16 and 25 ms budgets.

### 21.3 Tests

- **Host**: `panes_model` (a preset keeps the focused pane and the others in reading
  order; keeps panes that must not close; fills its places and skips what a kept pane
  shows or follows; refuses when more panes must stay than it has places; a property test
  over random layouts, fills and stuck panes; the edges are targets while there is room,
  never at the caps, and the right one wins), `stage::tests` (a preset closes through the
  panes' own close, the pending edit written first; a preset makes its new panes and fills
  them, and Single closes them again; a pane holding text that cannot be saved keeps the
  layout, with the message, and is kept when there is a place for it). `plotweb-web`: 687
  passed; workspace `cargo test`: 939 passed.
- **Browser**: new `panes-drop.spec.ts`: a row dropped on a pane's right edge, its bottom
  edge and its middle (nothing moved in the binder, the right edge winning over the
  bottom); at three columns no right edge, the bottom one still there; a row some pane
  shows offers no targets, its pane outlined "Open here", the drop focusing it; a preset
  closing a pane straight after typing, its text on the server; Side by side making the
  POV follow pane; a preset never filling a place with what a kept pane follows, and
  making nothing twice when chosen again; and by keyboard alone: Ctrl+Alt+Shift+→,
  Ctrl+Alt+W, the row menu's Open in new pane ▸ Below, Ctrl+Alt+↑, the Layout tool and a
  preset by Enter and Space, Ctrl+Alt+F off and on, each preset's name fitting its button
  (failed with the 70px buttons). `panes-once.spec.ts` gains the edge drop on what is
  shown (no targets, "Open here", the pane focused), the menu's Below and Open beside on
  it, the menu with no Right at three columns, and a preset keeping it without opening it
  again. `panes.spec.ts`: the rail has eleven tools. Every `panes*` spec: 69 passed.
  Full suite: 359 passed, 3 failed (the known `cutover-degraded-save:54`,
  `cutover-inline-atoms:103`, `text-alignment:78`), 17 skipped; `npm run test:flips`: 16
  passed, 7 skipped.
- **Desktop**, by hand through the rinch MCP server, 2026-12-21, debug build against a
  scratch server, five scenes of 3,600 words, window 1200×800 in a nested KWin: a binder
  row dragged onto a pane's right edge (the target drawn, a new pane right of it, nothing
  moved in the binder); a manuscript view's card dragged onto another pane's bottom edge
  (a pane below it); an open row dragged over another pane ("Open here" on the pane that
  has it, the drop focusing it); Ctrl+Alt+W; typing in a pane, then Ctrl+Alt+← and the
  Layout tool's **Single** (the pane closed, its words on the server); Ctrl+Alt+Shift+→
  and Ctrl+Alt+F (an empty pane following the POV: "Harbour has no POV"). Found there: the
  preset names overflowing their buttons (§21.1 item 15, fixed; the fix checked in the
  browser by the test above, not again on the desktop). Not tried on the desktop: a
  timeline tick dragged, three columns (the window was too narrow for a third), the row
  menu's Open in new pane.

### 21.4 Review round 1

One MUST, one SHOULD and the nits, each with a test that failed first (the e2e ones against
the client built from the round's base, `c5a6650`):

- **MUST, the targets stuck over the panes** after a drag whose row was drawn again
  mid-drag: §21.1 item 12. Host `a_drag_ends_on_the_page_even_when_its_source_was_drawn_again`
  (also: two page opens register one listener, and a page that has left is not touched);
  e2e `panes-drop` "a row drawn again mid-drag (renamed on another device) still ends the
  drag" (the reviewer's steps: Cliff carried over a pane, renamed over REST, the redraw
  waited for, let go over the binder's foot; `#pane-drops` stayed, every press landing on
  it). On the desktop, by hand (debug build, scratch server and XDG dirs, nested KWin):
  the same steps, the row redrawn as "Cliff two" under the drag, let go over the binder's
  foot: no target left, and a press then typed into the editor.
- **SHOULD, AltGr text taken as a pane key**: §21.1 item 7. Host
  `altgr_text_is_not_a_pane_key` (`|` and `[` on KeyW/KeyF and a dead key refused; AZERTY's
  `z` on KeyW refused; Dvorak's `w` on Comma and a Russian `ц` on KeyW taken); e2e
  "AltGr text (Windows sends it as Ctrl+Alt) is typed, not taken as a pane key".
- **A held key repeating**: §21.1 item 7 (fresh presses, since rinch does not say which
  press is a repeat). Host `a_held_pane_key_acts_once_until_it_is_let_go`; the e2e
  keyboard run holds Ctrl+Alt+W down through two repeats (one pane closed).
- **The ⋯ as an invisible Tab stop**: `.bmore:focus-visible` (and the menu's items) shown
  with the focus ring. e2e "the keyboard: a row's ⋯ shows while it has it, …" (opacity 0
  before).
- **Escape from the presets** left the keyboard on `<body>`: it goes back to the Layout
  tool (§21.1 item 8). Same e2e.
- **Following during a preset's closes**: held off from the first close (§21.1 item 10).
  Host `nothing_follows_while_a_preset_is_put_up` (every layout change on the way made
  with `filling` set).
- **A refused drop moved the focus**: §21.1 item 13. Host `a_refused_drop_moves_no_focus`.
- **A dropped tick's Back**: nothing to change, §21.1 item 14.
- **Ctrl+Alt+Shift+↓** is now pressed by the e2e keyboard run (a pane below, stored as a
  second pane in its column).
- Left as they are, noted: choosing the preset in use again resets sizes (item 10), the row
  menu's other items are pointer-only (item 6), GNOME's Ctrl+Alt+Shift+←/→ (item 7).

Results: `plotweb-web` host tests 692 passed. Every `panes*` spec: 72 passed.
Full suite: 362 passed, 3 failed (the known `cutover-degraded-save:54`,
`cutover-inline-atoms:103`, `text-alignment:78`), 17 skipped; `npm run test:flips`: 16
passed, 7 skipped.


---

## 22. As built (P10f)

Narrow screens, the switch on by default, and the ids. **Split panes is on** for every
device that has not turned it off (Settings → This device keeps the switch); one layout is
drawn as columns, as tabs or as a phone's stops, by the width alone.

**Code.** `panes_settings.rs`: `is_on` (only a stored `"0"` is off). `panes_model.rs`:
`drawing` (now: more than one pane under 1000px is tabs, a stacked single column included),
`Drawing::one_at_a_time`, `Layout::room` (the splits the record allows as it is drawn),
`BinderAs` and `binder_drawn` over `binder_is_sheet`, `drop_zone_drawn`, `tab_key`.
`stage.rs`: the switcher (`Switcher`, `switcher_shown`, `render_switcher`, `select_tab`,
`press_stop`, `keyboard_is_up`), `binder_as`, `room` against `space`, and the one-at-a-time
paths of `place`, `focus_move`, `over_pane`, `split_focused`, `rect_of` and `place_name`.
`mod.rs` draws the tabs above the stage and the stops below it, hides the Layout tool on a
phone and, on the web, hears the visual viewport for the soft keyboard. `state.rs`:
`keyboard_up`, `stop_press`, `stop_pressed_long`. The "‹ 2 of 3 ›" steps (§19.2) are gone.

### 22.1 What differs from the spec, or was chosen where it was silent

1. **The switch, on by default.** `localStorage["panes/v1/split"]` (web) and the device
   store's key of the same name (desktop) were written `"1"` or `"0"` and only ever by the
   switch, so "never set" is a missing key: on. A device that turned it off has `"0"` and
   stays off; anything else (an empty or unknown value) reads as on. On the desktop it
   is in the device's store, which is asked through an async call but answered before
   `hydrate` returns: natively a store read is a file read, done by the first poll
   (`local_store::spawn`), so no project can open ahead of the setting (host
   `the_desktop_knows_the_switch_as_soon_as_it_has_been_read`; this section said
   otherwise before the review).
2. **Which width draws what** (`panes_model::drawing`): one pane is always drawn as itself
   above a phone's width; at ≤ 768px the panes are stops; under 1000px, two panes or more
   are tabs **whatever their shape** (a column of stacked panes too, which P10d drew as a
   column under 1000px: §6.1's table says tabs, and a 900px window has no room for a
   stack's 260px rows beside the binder anyway); at 1000px and over, tabs where the columns
   do not fit (§4.1), else columns. The binder's form is `binder_drawn` (sidebar, sheet,
   bottom sheet), from `binder_is_sheet` as §6.4 says; the page asks it in one place
   (`stage::binder_as`).
3. **A width change only redraws.** The layout record, every `PaneState`, every editor and
   its unsaved text stay as they are when the window narrows or a tablet turns
   (host `a_width_draws_tabs_or_stops_and_loses_nothing`, `a_width_changes_only_the_drawing`;
   e2e at 1280 → 900 → 390 → 360 → 1280). The panes not in front stay mounted and hidden,
   so a follow pane is retargeted while hidden and shows its new note when selected.
4. **Tabs** (`#pane-tabs`, above the stage): a tab per pane in reading order, saying what
   the pane shows (the crumb's last part, or the tool's name), a dot for a follow pane, a
   close ×. Pressing a tab focuses its pane and puts the keyboard in its text (not on a
   touch-first device). The pane's own strip stays (crumb, Back, ⋯, splits), so every
   pane action is where it was. **A split from a tab is the tab after it**: the record
   gets a column to the right while there are fewer than three, else a pane below
   (`Layout::room` gives the caps only, one at a time: the stage's pixels do not matter
   when one pane is drawn). The strip scrolls sideways and keeps the selected tab in view.
   It fades while the author writes, as the pane strips do.
5. **Stops** (`#pane-stops`, along the bottom, 52px): four to the screen, the rest
   scrolled to; a tap switches; **a long press (550 ms, within 10px) closes** a stop, the
   tap that ends it doing nothing more (a stop that cannot be closed says so, as Close
   does); the browser's own long-press menu is not shown over it. Only the
   pressed stop's own leave calls the press off: a finger lands with no move first, and
   the leave of the stop the pointer was on last comes after it (found on the desktop:
   the long press only selected). **Hidden while the
   author writes** (`editor_writing`, which only a scene's editor sets; a note's editor
   keeps the chrome as it always has) **or while the soft keyboard is up** (web: the
   visual viewport a quarter or more shorter than the window, `keyboard_is_up`; the
   keyboard going down also ends writing mode, so the stops come back with the chrome).
   The desktop has no soft keyboard.
6. **Splitting on a phone is only "Open beside"** (§6.3). `stage::room` is none there, so
   no Split right/down in a strip, no Right/Below in a row's Open in new pane ▸, no edge
   targets; a Shift-, Alt- or edge-opened row opens a stop beside (`How::Beside`); the
   split keys say "Here a pane opens beside what you are reading: from a link, or a row's
   Open beside." A stop opened beside is placed after the stop it was opened from. The POV
   chip (in the card's sheet on a phone) and every other opener jump to the stop that
   shows what they name, never making a second. The phone's layout is the same record as
   the wider screens' (the spec's "the layout is the phone's own" is met per device, as
   every layout is).
7. **Edge drops one at a time** (`drop_zone_drawn`): as tabs only the pane in front is a
   target; its right edge (the outer `EDGE_SHARE`) is **a new tab after it** while the
   caps leave room for one, the rest replaces it. On a phone a drop only replaces the stop
   in front. A drop on what some pane shows still only focuses it ("Open here").
8. **Presets** keep working as tabs (they change the record; the tabs are what it now
   holds). On a phone the Layout tool is hidden (a preset is splits, which a phone does
   not have); a layout made wider is drawn as stops.
9. **Keys.** Ctrl+Alt+arrows step through the panes in reading order when one is drawn
   at a time (any arrow: ← ↑ back, → ↓ on). On the strip (§11, the WAI-ARIA tabs pattern):
   ← → ↑ ↓ move along it with wrap and select as they go, Home and End go to either end,
   Enter or Space puts the keyboard in the pane, Delete or Backspace closes the tab; the
   selected tab is the strip's one Tab stop (roving `tabindex`). Ctrl+Alt+W still closes
   the focused pane.
10. **Accessibility.** The strip is a `tablist` labelled "Panes", each tab a `tab` with
    `aria-selected` and `aria-controls` naming its pane (`id="pane-{id}"`), and each pane
    a `tabpanel` while drawn as a tab or stop (a `region`, as before, otherwise), keeping
    its spoken name. A follow pane's badge says "the second tab" or "the third stop" in
    place of "the right pane" one at a time.
11. **The message line sits above the stops** (found by the phone spec: the split
    message covered the stop it was about, and a press there landed on the message), and
    the binder's own toast likewise.
12. **The ids.** Two panes showing the same kind of view repeated its element ids. Done:
    the scene card's (`#scene-card`, `-fold`, `-sheet`, `-picker`, `-restore`, `-remove`,
    `-syn`, `-syn-sheet` are now the classes `.scene-card`, `.sc-fold`, `.sc-sheet`,
    `.sc-picker`, `.sc-restore`, `.sc-remove` and `.sc-syn[data-syn=card|sheet]`), the
    binder banners (`[data-banner=excluded|inside-excluded|cut|no-text|beyond-stack]`),
    the note facets (`[data-facet=event|entity|pin|when]`), `.sigil-menu` and
    `.binder-children`, the specs moved with them. Left, with reasons:
    `#editor-main` and `#note-editor-main` (the editor's whole typography, some 40 rules
    in `editor_utils.rs`, hangs off the id's weight, and 166 selectors in the specs; as a
    class each rule would lose to rinch's own `[data-pm-editor]` rules of equal weight),
    and the ids inside a tool view (`#timeline-pane`, `#manuscript-view`, `#notes-timeline`,
    `#status-list`, …), which repeat only when two manuscripts' tools are open at once.
    No code looks any of these up outside its pane (each lookup starts at the pane's root,
    §19.4), and no ARIA attribute refers to one, so what is left repeats harmlessly; a
    later change can rename the two editor ids with their rules.
13. **Specs that test the one-pane page now say so.** With the switch on by default a
    link, a chip, a tick or a tool opens **beside** the scene (§3, §19), so a spec whose
    subject is the one-pane page's own Back (the POV chip's return to the scene, a timeline
    tick's Back, a rail link followed in place, a reopen into the last manuscript) turns
    the switch off first (`panes-helpers.ts`, `onePane`), and says why; the panes specs
    cover the same paths with the switch on. Every other spec runs with the default, and
    where the default changes what is on the screen (a tool opening beside, a restored
    layout putting up the last view, the sheet's binder on a phone) the spec now follows
    the page rather than the old one-pane path.
14. **The perf harness**: the `perf-harness` page (`page=real`) learns `width=` under
    1000: the panes are drawn as tabs and the typist types into the one in front (a
    harness-only change).

### 22.2 The budget

Release builds, this machine, 2026-12-21, as §17.8 runs them (1,200 keys a run at 10 a
second, 5,000-word scenes, another device typing into the last two panes from N = 3).
**On mains, power profile `performance`** (read just before and after every desktop run:
adapter online each time; the battery was charging, 41 to 89%); one-minute load 0.2 to 1.4
before each. The build measured is the commit before the one-line `onmouseleave` fix of
item 5.

**The book page itself** (`page=real`), desktop, milliseconds from the key to the frame
presented; the tabs in a 900×1000 window, the rest at 1920×1080:

| Run | p50 | p95 | p99 | max | layout p50 / p95 | `shape_measure_ifc` p50 / p95 / max | `taffy_measure_calls` p50 / p95 / max |
|---|---|---|---|---|---|---|---|
| **tabs**, 3 panes, run 1 | 3.2 | **4.1** | 4.4 | 5.5 | 1.0 / 1.4 | 2 / 2 / 4 | 3 / 3 / 7 |
| **tabs**, 3 panes, run 2 | 3.2 | **4.2** | 4.5 | 5.2 | 1.0 / 1.5 | 2 / 2 / 4 | 3 / 3 / 7 |
| **tabs**, 9 panes, one run | 4.5 | **5.5** | 6.0 | 6.9 | 2.0 / 2.5 | 2 / 2 / 4 | 3 / 3 / 7 |
| 3×3 (nine panes), run 1 | 4.8 | **6.0** | 6.7 | 10.8 | 1.6 / 2.3 | 2 / 2 / 6 | 3 / 3 / 9 |
| 3×3, run 2 | 4.9 | **5.8** | 6.3 | 11.9 | 1.7 / 2.2 | 2 / 2 / 2 | 3 / 3 / 5 |
| 3 columns, run 1 | 4.0 | **4.7** | 5.2 | 6.0 | 1.2 / 1.5 | 2 / 2 / 4 | 3 / 3 / 7 |
| 3 columns, run 2 | 3.6 | **4.3** | 4.9 | 5.4 | 1.1 / 1.3 | 2 / 2 / 4 | 3 / 3 / 7 |
| 1 pane, switch on | 3.0 | 3.5 | 3.9 | 4.6 | 0.9 / 1.1 | 2 / 2 / 4 | 3 / 3 / 7 |

The grids are where §21.2 had them. Tabs draw one pane but keep the others mounted, so
their cost still grows with the panes there are (nine tabs lay out in 2.0 ms against three's
1.0), without shaping more than the paragraph typed in. On the server afterwards, in the
three runs looked at (3 columns, 3×3, nine tabs): the sentences typed, and the scenes the
other device typed into longer by its words.

**The harness's own grid**, desktop, one run each: N = 1 / 3 / 6 / 9 p95 **3.3 / 4.0 / 4.5
/ 5.2**, `shape_measure_ifc` p95 2 at every N (§21.2: 3.8 / 4.1 / 5.0 / 5.0).

**Web** (`npm run test:perf`, on mains, two runs each), p95 for N = 1 / 3 / 6 / 9: 3.4,
3.2 / 3.5, 3.7 / 3.9, 3.8 / 4.0, 3.6 (§21.2: 3.3 to 3.9). N = 1 and 3 are a second take,
with the `onmouseleave` fix in: in the first, the machine ran out of memory during N = 1
run 2 (the kernel's OOM killer at 14:23, load average 312; dozens of `node` processes this
harness does not start), which gave that run a p95 of 97.6 and a stall of 74.6 s; the
others of the first take read 3.8 and 4.2, 4.4. All else is inside the 16 and 25 ms
budgets.

### 22.3 Tests

- **Host**: `panes_settings` (`on_unless_this_device_turned_it_off`); `panes_model`
  (`the_drawing_at_each_width`, 360 to 1440px, either side of each breakpoint and of
  where columns stop fitting; `the_binder_sheet_rule_at_each_width`;
  `a_width_changes_only_the_drawing`; `room_one_at_a_time_is_only_the_caps`;
  `a_drop_as_tabs_is_a_new_tab_or_this_one_and_on_a_phone_only_this_one`;
  `the_tab_keys_go_round_and_to_either_end`; `a_split_as_tabs_is_the_tab_after_it`);
  `stage::tests` (`a_width_draws_tabs_or_stops_and_loses_nothing`,
  `one_pane_has_no_switcher`, `as_tabs_a_split_is_the_tab_after_the_focused_one`,
  `on_a_phone_a_split_is_never_right_or_below`,
  `the_keyboard_is_up_when_the_visible_part_is_a_quarter_shorter`). `plotweb-web`: 705
  passed. Nothing outside `plotweb-web` changed, so the workspace's tests were not re-run.
- **Browser**: new `panes-narrow.spec.ts` (at 1280, 900, 390 and 360): one layout as
  columns, tabs and stops, switching keeping unsaved text and the width losing nothing (the
  text on the server afterwards); as tabs a split is the tab after it, the strip's keys
  (→, Home, End, Enter, Delete, Ctrl+Alt+→; the wrap is the host test's) and its ×; as tabs a follow pane retargeted
  while its tab is hidden, a preset and an edge drop making tabs; on a phone the binder
  sheet over the stop in front, a POV chip jumping to the stop that shows its note, a
  long press closing a stop, begun by a finger while the pointer was last on another
  (failed first), the message line above the stops (failed first: it covered
  the stop); more than four stops scrolling sideways with the one in front in view.
  `panes-once.spec.ts`: opening what another pane shows selects its tab (900) or stop
  (390), never a second; the stored layout test turns the switch off explicitly.
  `panes.spec.ts`: the narrow test is the tabs and stops now, and "never set on this
  device, the switch is on". Every `panes*` spec: 80
  passed. The specs' selectors moved with the ids (`[data-banner=…]`, `[data-facet=…]`, `.sigil-menu`,
  `.binder-children`, `.scene-card`, `.sc-*`). Full suite, on
  one commit in two parts (the machine ran out of memory after test 280 of 390, and the
  files not reached were run after): 370 passed, 3 failed (the known
  `cutover-degraded-save:54`, `cutover-inline-atoms:103`, `text-alignment:78`), 17 skipped;
  `npm run test:flips`: 16 passed, 7 skipped.
- **Desktop**, by hand through the rinch MCP server, 2026-12-21, debug build with
  `debug-mcp` against a scratch server, a fresh device (scratch XDG dirs: nothing stored
  for the switch), a nested KWin at 1200×800, the window resized live by a KWin script:
  the switch on by default (Shift-click opened a column); typed into the right pane, then
  the window narrowed to 900 (two tabs, the text there, the binder still a sidebar);
  a tab pressed put the keyboard in its scene (typed there); Ctrl+Alt+Shift+→ made a tab
  after it (an empty pane, no Split right at the cap); Ctrl+Alt+→ stepped to the next
  tab; a tab's × closed it; widened to 1200 (two columns again, nothing lost); narrowed to
  390 (stops along the bottom, a tap switching, a long press closing one, the release
  doing nothing more; the ≡ binder sheet over the stop; a Shift-click in it opening a stop
  beside); both scenes' words on the server. Found there: a long press on a stop
  with the pointer last on another one only selected it (item 5), fixed, and the same press
  tried again on a build with the fix, where it closed the stop; in that second pass, at
  900, a binder row dropped on the front pane's right edge (the target drawn, a new tab
  after it) and the preset Side by side (three tabs to two). Not tried on the desktop: the
  strip's own arrow keys (the keyboard goes into the pane on a press; the browser test
  covers them), a follow pane as a tab, a real touch screen.

### 22.4 Review round 1

Each fault below was made to fail first in the browser, on the reviewed build
(`panes-narrow-more.spec.ts`), then fixed.

1. **The keyboard goes with the front.** As stops, Ctrl+Alt+arrows brought another pane to
   the front and left the keyboard in the one now hidden, which the next key typed into and
   pulled back. Two rules now. A key that moves the front gives the new pane the keyboard,
   on a phone too (`focus_move`, Enter on the strip: `keyboard_after_press`); only a press
   is kept from bringing a phone's keyboard up (`keyboard_to`, now by `touch_first`, so a
   narrow window with a mouse gets the keyboard as the tabs do). And one at a time, **a pane
   not in front never keeps the keyboard**, whatever brought the other forward: a tap, a
   key, an open, a split, a close, a preset, a narrower window (`hidden_panes_let_go`, one
   effect on which pane is in front).
2. **A press on a stop ends wherever it ends.** A touch the browser takes over
   (`pointercancel`: a swipe, a system gesture) or lets go off the stop with no move first
   left the long press running, and the stop closed under nobody's finger. On the web the
   window hears every release and cancel, once per thread for whichever page is open
   (`hear_stop_releases`, beside `hear_drag_ends`). On the
   desktop the press holds the pointer (a rinch `Drag`, `hold_stop`), so its release is
   heard anywhere, and so is a press taken away with none. That the system cancelled a
   *touch* is told to it only by a rinch that sends `PointerCancel` for one; before that
   the long press can still run out (no touch screen to try).
3. **A long press on another stop goes back** to the pane that was in front as the press
   began, with the keyboard where there is one: a mouse's click selects the stop at the
   press, and its neighbour used to be what was left in front. The stop in front, held,
   gives way to its neighbour as with any close (`close_pressed`).
4. **A tab's × leaves the keyboard where it is** (`data-nofocus`): closing a tab behind the
   one being written in dropped it to the page.
5. **The safe area.** The stops are 52px **and** `env(safe-area-inset-bottom)`, both
   message lines above them move with it, and the stage is measured, so it is shorter by
   as much (tested with a 34px inset).
6. **A stop pressed with a word half composed.** The press ends the word in its own scene,
   which counted as writing, which put the stops away from under the press: the tap was
   lost. #140 (merged here) ends the word at every press and by itself is enough for the
   tabs, which only fade; on a phone the tap was still lost, since the scene is in front as
   the word ends. So an edit the page itself ends as the author leaves a pane is saved like
   any other, but is not the author writing on: it neither hides the chrome nor brings its
   pane to the front (`composing::letting_go`, also round `hidden_panes_let_go`, which runs
   after #140 has given that scene the keyboard back). A press inside the word's own pane
   stays as #140 left it. `composing::watch` starts with no composition under way: one
   ended with the last page (its title field) was still counted.
   On the desktop the engine ends the word, before the page hears of the press, and says
   that the author left it (`rinch::editor::composition_left`), so the same holds there.
7. **Smaller.** Pinch zoom is no keyboard (`keyboard_is_up` counts the viewport's scale). A
   refused long press no longer swallows the next click (`stop_released`). Only the main
   button is a long press. Two stale comments. On Linux a middle click on a tab's ×, which
   leaves the keyboard in the scene (item 4), pasted the selection there: refused
   (`hear_stop_releases`; found by the full suite).

**Noted, not changed.** The × of a tab is inside the `tablist` without being a tab, which
ARIA does not allow for; it is out of the Tab order, and Delete on the tab does the same.

**Asked, and answered.** The desktop's switch: no race (§22.1, item 1). The two
`appears-in` tests that ran out their four minutes with the switch on: the tests' own
assumption, not a fault. They press the *editor's* Back to return to the note, and with the
switch on the entry opened its scene **beside** the note, which never left; that Back is
not drawn (a strip has its own), so the click waited for it until the limit. The same path
with panes is in `panes-once.spec.ts` ("every way of opening…"). Tried now with the
default on, and right without a change: the phone spine's Back; a card and a tick dropped
with one pane open; 1000px and 768px crossed with a sigil menu open and in the middle of a
drag.

**Found, older than this slice, left.** A touch in the text while the chrome is faded, near enough to
an edge to bring it back (56px at the sides, 160px at the top), moves the text down under the finger
before the tap is heard, and the caret lands on another line (seen on `main`, one pane). Choosing a sigil menu's row with the mouse drops
the keyboard (the next word typed goes nowhere until the text is clicked), at any width; and
the menu, opened at the caret, is not held to the window's right edge.

**Results**, on `3b6699d` (this round's last code commit, `main` with #140 merged in):

- `plotweb-web` host tests: 709 passed. Full e2e suite with split panes on, in one run: 394
  passed, 3 failed (the known `cutover-degraded-save:54`, `cutover-inline-atoms:103`,
  `text-alignment:78`), 17 skipped. `npm run test:flips`: 16 passed, 7 skipped.
- Desktop by hand (as §22.3), at 390: a pane key, then typing, went to the pane now in
  front; a long press on another stop closed it and typing went on in the one in front
  before; the stops are still 52px high. At 900, on the round's first commit (the × has not
  changed since on the desktop): a tab behind closed by its ×, and typing went on.
- The keystroke path was touched (one flag read at each edit), so the desktop page was
  measured again, one run each, on mains, profile `performance`, p50 / p95 / p99 / max:
  3 columns 3.5 / **4.2** / 4.5 / 5.0; 3×3 4.7 / **5.7** / 6.2 / 11.3; tabs, 3 panes
  3.1 / **4.1** / 4.7 / 5.7. As §22.2, shaping too. The web was not measured again.
