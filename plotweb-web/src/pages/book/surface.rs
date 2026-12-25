//! The book page's panes and their editors (phase P, P10b; `docs/phase-p10-panes.md` §7).
//!
//! Every pane is a [`PaneState`]: what it shows ([`PaneState::view`]) and **one editor
//! surface** that opens whatever node the pane shows, a scene (a node with a role) in
//! scene mode with the chapter editor's tools, a note in note mode with the note editor's
//! (P7 decision 2; the merged editor's plumbing, Q1 = (b)). One handle, one loaded node,
//! one dirty flag, one debounce timer and one session slot per pane, where the page used
//! to hold two of each, one per editor kind. The pane's id is its surface's id in the
//! device store (`local_store::SurfaceId`).
//!
//! **One function changes what a pane shows: [`set_view`].** It applies the layout's
//! rule that nothing is shown twice (§8: a view another pane shows is focused there,
//! and nothing else changes) and flushes the pane before its view changes (§7.2), so
//! the exits stop naming a pane at all, as 9d1311c made them stop naming an editor.
//! An exit that leaves the page calls `flush::flush_all` instead.

use rinch::prelude::*;
use rinch_core::Signal;

use crate::panes_model::{Opened, PaneId, Placement, View};
use crate::rinch_backend::EditorHandle;
use crate::store::AppStore;

use super::BookPane;
use super::flush::{self, TitleEdit};
use super::state::{BookState, spellchecked_editor};

/// Which editor's tools the pane's surface wears: decided when the pane opens a node
/// (P7 decision 2), never by a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// A node with a role: the chapter editor (title field, scene card, feedback rail,
    /// Find), saved on a 3s debounce.
    Scene,
    /// A role-less node: the note editor (facets, colour, sigils, rail), saved on an
    /// 800ms debounce.
    Note,
}

/// One pane: what it shows, its editor surface, and where its Back arrows go.
///
/// Every field is a signal of the page's scope, so the struct is `Copy` and a callback
/// captures the pane it was started for; it checks the pane still shows what it was
/// started for before acting (§7.3 rule 2).
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct PaneState {
    pub id: PaneId,
    /// What the pane shows, drawn: `Editor` is a node in scene mode, `NoteEditor` one in
    /// note mode, every other variant a view of its own (`panes_model::View`).
    pub view: Signal<BookPane>,

    // ── The surface (§7.1) ───────────────────────────────────────
    /// The pane's prose editor (rinch-editor-view), made once with the pane and reused
    /// for every node it opens, as the page's two editors were.
    pub handle: Signal<EditorHandle>,
    /// That editor's spellcheck switch (`book_page` sets it by the pane's manuscript).
    pub spell: Signal<crate::spell::plugin::Switch>,
    /// Which tools the surface wears: the mode of the node it last opened.
    pub mode: Signal<Mode>,
    /// The node whose text the editor model holds. `None` during the fetch window of a
    /// switch: save-on-leave and the autosave only write when this matches the node the
    /// pane shows, so an editor still holding the previous node can't overwrite another
    /// (was `loaded_chapter_id` / `loaded_note_id`).
    pub loaded: Signal<Option<String>>,
    /// Has the surface been edited since its node was loaded?
    ///
    /// Save-on-leave used to fire unconditionally, so merely opening a chapter or note
    /// and navigating away rewrote it with whatever the editor happened to hold. That is
    /// harmless while the editor holds what is stored, and destroys the stored copy the
    /// moment it doesn't — a divergent canonical copy, a failed load, the chapter
    /// crosstalk bug. A note lost a paragraph in production exactly this way: it was
    /// opened, showed the (blank) canonical copy of a diverged document, and the walk
    /// away wrote that blank over git.
    ///
    /// Set where a save is *requested* (every path that means "something changed" goes
    /// through the schedulers), cleared when a node loads and after a save lands (was
    /// `chapter_dirty` / `note_dirty`).
    pub dirty: Signal<bool>,
    /// Whether the note's text itself was edited since it was loaded, rather than only its
    /// title or colour (which are written without it: `flush::flush_note`).
    pub text_edited: Signal<bool>,
    /// The pending debounced save: 3s for a scene, 800ms for a note.
    pub timer: Signal<Option<rinch_core::TimeoutHandle>>,
    /// Bumped by every open in this pane: a fetch's answer for an earlier one is late.
    pub request: Signal<u64>,
    /// The scene the surface last loaded in scene mode, which the timeline draws as the
    /// open scene's tick (a note opened since does not take it away, as it did not when
    /// scenes and notes had an editor each).
    pub scene_loaded: Signal<Option<String>>,

    // ── Scene mode ───────────────────────────────────────────────
    /// The scene's title, as its title field shows it.
    pub title: Signal<String>,
    pub save_status: Signal<&'static str>,
    pub word_count: Signal<u64>,
    /// The title field's save timer, and what was typed there and is not written yet
    /// (`flush::flush_chapter_title`).
    pub title_timer: Signal<Option<rinch_core::TimeoutHandle>>,
    pub title_edit: Signal<Option<TitleEdit>>,

    // ── Note mode ────────────────────────────────────────────────
    pub note_status: Signal<&'static str>,
    pub note_title: Signal<String>,
    pub note_color: Signal<Option<String>>,
    /// The title and colour the open note was given when it was loaded or last saved. A
    /// save writes each only if the author has changed it since: what the fields hold
    /// otherwise may be older than the note (it was renamed in the binder, or on another
    /// device), and writing it would put the old title back.
    pub note_heading_saved: Signal<(String, Option<String>)>,

    // ── Back, per pane (§3.2) ────────────────────────────────────
    /// Where the note editor's back arrow goes: the timeline if the note was opened from
    /// there, else the manuscript.
    pub note_return: Signal<BookPane>,
    /// Where the calendar screen's back arrow goes: the note it was opened from, or the
    /// timeline.
    pub calendar_return: Signal<BookPane>,
    /// A scene opened from the timeline or a note's rail (P8c): the scene, and where the
    /// chapter editor's back arrow returns while that scene is the one shown.
    pub scene_return: Signal<Option<(String, BookPane)>>,
    /// The timeline was opened from a scene's *When* chip: that scene and the chapter
    /// editor's scroll place, for the timeline's "Back to …" (P8c).
    pub timeline_back: Signal<Option<(String, f64)>>,
    /// How far down the timeline's page was when a tick opened a scene, restored by Back
    /// (the window of time it shows is the page's own: `panes::timeline::TimelineView`).
    pub timeline_scroll: Signal<Option<f64>>,
    /// What the pane showed before, the latest last (P10c, split panes on): Back goes to
    /// the latest that no pane shows now ([`super::stage::back`]).
    pub back: Signal<Vec<super::stage::BackEntry>>,

    // ── With split panes on (P10c) ───────────────────────────────
    /// The manuscript the pane works in (§3.4): its scene's, its manuscript view's, its
    /// tool's. With the switch off, the page's own signal (`BookState::manuscript`).
    pub manuscript: Signal<Option<String>>,
    /// Why the pane is empty, when that was not the author's doing (§2.4).
    pub gone: Signal<Option<String>>,
    /// The pane's root, once drawn: everything looked up in a pane is looked up in here
    /// (`#editor-main` and the rest are on the page once per pane).
    pub root: Signal<Option<rinch::prelude::NodeHandle>>,
    /// Its views' own state ([`BookState::at`]).
    pub tools: super::state::PaneTools,
}

impl PartialEq for PaneState {
    /// The same pane: an id is never given twice in a page (§7.1).
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl PaneState {
    /// A new pane `id` showing the manuscript view, with a fresh editor.
    pub fn new(id: PaneId, manuscript: Signal<Option<String>>) -> Self {
        let (handle, spell) = spellchecked_editor(id);
        PaneState {
            id,
            view: Signal::new(BookPane::Chapters),
            handle: Signal::new(handle),
            spell: Signal::new(spell),
            mode: Signal::new(Mode::Scene),
            loaded: Signal::new(None),
            dirty: Signal::new(false),
            text_edited: Signal::new(false),
            timer: Signal::new(None),
            request: Signal::new(0),
            scene_loaded: Signal::new(None),
            title: Signal::new(String::new()),
            save_status: Signal::new("saved"),
            word_count: Signal::new(0),
            title_timer: Signal::new(None),
            title_edit: Signal::new(None),
            note_status: Signal::new("saved"),
            note_title: Signal::new(String::new()),
            note_color: Signal::new(None),
            note_heading_saved: Signal::new((String::new(), None)),
            note_return: Signal::new(BookPane::Chapters),
            calendar_return: Signal::new(BookPane::Timeline),
            scene_return: Signal::new(None),
            timeline_back: Signal::new(None),
            timeline_scroll: Signal::new(None),
            back: Signal::new(Vec::new()),
            manuscript,
            gone: Signal::new(None),
            root: Signal::new(None),
            tools: super::state::PaneTools::new(),
        }
    }

    /// The scene the pane shows (scene mode), if it shows one.
    pub fn scene(&self) -> Option<String> {
        match self.view.get() {
            BookPane::Editor(id) => Some(id),
            _ => None,
        }
    }

    /// The note the pane shows (note mode), if it shows one.
    pub fn note(&self) -> Option<String> {
        match self.view.get() {
            BookPane::NoteEditor(id) => Some(id),
            _ => None,
        }
    }

    /// The node the pane shows, in either mode.
    pub fn node(&self) -> Option<String> {
        match self.view.get() {
            BookPane::Editor(id) | BookPane::NoteEditor(id) => Some(id),
            _ => None,
        }
    }

    /// The first element matching `selector` in this pane, once it is drawn.
    pub fn find(&self, selector: &str) -> Option<rinch::prelude::NodeHandle> {
        rinch_core::untracked(|| self.root.get()).and_then(|root| root.query_selector(selector))
    }

    /// Whether the open note's title or colour was changed here and not written yet.
    pub fn heading_edited(&self) -> bool {
        (self.note_title.get(), self.note_color.get()) != self.note_heading_saved.get()
    }

    /// Show `title` and `color` as the open note's, as it holds them now.
    pub fn show_note_heading(&self, title: String, color: Option<String>) {
        self.note_title.set(title.clone());
        self.note_color.set(color.clone());
        self.note_heading_saved.set((title, color));
    }

    /// Start a new open in this pane: an answer for an earlier one is now late.
    pub fn begin_request(&self) -> u64 {
        let next = self.request.get().wrapping_add(1);
        self.request.set(next);
        next
    }

    /// Whether `request` is still this pane's latest open.
    pub fn is_request(&self, request: u64) -> bool {
        self.request.get() == request
    }
}

/// The layout's view for what a pane draws (§2.2): a scene and a note are the same node
/// view whatever the mode, and a tool view names the manuscript it is for.
pub(super) fn model_view(state: BookState, store: AppStore, pane: &BookPane) -> View {
    match pane {
        BookPane::Chapters => View::Manuscript(super::open_ms::current(state, store)),
        BookPane::Editor(id) | BookPane::NoteEditor(id) => View::Node(id.clone()),
        BookPane::Typography => View::Typography(state.typography_of.get()),
        BookPane::BetaReaders => View::BetaReaders(super::open_ms::current(state, store)),
        BookPane::Timeline => View::Timeline,
        BookPane::Connections => View::Connections,
        BookPane::History => View::History(state.history_of.get()),
        BookPane::Calendar => View::Calendar,
        BookPane::Empty => View::Empty,
    }
}

/// Show `to` in `pane`: **the one function that changes what a pane shows** (§7.2).
///
/// - If some pane shows that view already (§8), that pane is focused and nothing else
///   changes: no flush, no reload (`Opened::Focused`). The pane itself counts: opening
///   what a pane shows, in that pane, does nothing.
/// - If `pane` shows the same node in the other mode (its role changed), it is shown in
///   the new mode, in the same pane (the "role change" row of §7.4).
/// - Otherwise the pane is flushed first, then shows `to` (`Opened::Placed`).
///
/// Only the view: loading a node's text is the opener's (`panes::chapters`,
/// `panes::notes`), which calls this first.
pub(super) fn set_view(state: BookState, store: AppStore, pane: PaneState, to: BookPane) -> Opened {
    move_view(state, store, pane, to, Move::Open)
}

/// Why a pane's view changes ([`move_view`]). The differences are all about panes beside
/// each other: with one pane every move is [`Move::Open`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Move {
    /// The author opened something: the pane takes the focus, and Back returns to what it
    /// showed.
    Open,
    /// Back, or a stop on Find's walk: as an open, but nothing to come back to.
    Back,
    /// Nobody asked for this pane (a follow pane's scene changed, what it showed was
    /// deleted, the stored layout is being put back): the focus and what the pane follows
    /// stay as they were.
    Quiet,
}

/// [`set_view`], saying why.
pub(super) fn move_view(state: BookState, store: AppStore, pane: PaneState, to: BookPane, why: Move) -> Opened {
    // Whatever was tapped for this is spent, before what it opens is under the finger.
    if why != Move::Quiet {
        super::tap_through::opened();
    }
    // As `pane` has it: the manuscript, and the manuscript of a tool, are the pane's own.
    let state = state.at(pane);
    let view = model_view(state, store, &to);
    let mut next = state.layout.get();
    let (focus, follow) = (next.focus, next.pane(pane.id).and_then(|p| p.follow));
    match next.open(view.clone(), Placement::Here(pane.id)) {
        Opened::Focused(other) if other != pane.id => {
            if why == Move::Quiet {
                return Opened::Focused(other);
            }
            state.layout.set(next);
            super::panes_store::save_soon(state);
            super::stage::shown_there(state, other);
            return Opened::Focused(other);
        }
        Opened::Focused(_) if pane.view.with(|v| *v == to) => {
            if why != Move::Quiet && state.layout.with(|l| l.focus) != pane.id {
                state.layout.set(next);
            }
            return Opened::Focused(pane.id);
        }
        Opened::Refused => return Opened::Refused,
        Opened::Focused(_) | Opened::Placed(_) => {}
    }
    // Leaving what it showed: its pending text is written while the pane still names it.
    flush::flush_surface(state, store, pane);
    if state.split {
        // Text that could not be written out (it is in this editor and nowhere else) is
        // never taken off the screen: the pane stays (P10c).
        if super::stage::stuck(pane) {
            super::stage::say_stuck(state, store, pane);
            return Opened::Refused;
        }
        if why == Move::Open {
            super::stage::remember_place(state, store, pane);
            super::stage::note_opened(state, &view);
        }
        // Another pane may open what this one leaves: its editor lets go of it (§18.10).
        let stays = match &to {
            BookPane::Editor(id) | BookPane::NoteEditor(id) => pane.node().as_deref() == Some(id),
            _ => false,
        };
        if !stays {
            let_go(pane);
        }
        if why == Move::Quiet {
            next.focus = focus;
            next.set_follow(pane.id, follow);
        }
    }
    let new_note = match &to {
        BookPane::NoteEditor(id) if state.split && pane.note().as_deref() != Some(id) => {
            Some(crate::local_project::note_heading(&state.bid_signal.get(), id).unwrap_or_default())
        }
        _ => None,
    };
    // Both at once: what draws the panes, and what follows them, never sees one without
    // the other.
    rinch_core::batch(|| {
        match to {
            BookPane::Editor(_) => pane.mode.set_if_changed(Mode::Scene),
            BookPane::NoteEditor(_) => pane.mode.set_if_changed(Mode::Note),
            _ => {}
        }
        // The fields are this note's from now on, its text still to come.
        if let Some((title, color)) = new_note {
            pane.show_note_heading(title, color);
        }
        state.layout.set(next);
        pane.gone.set(None);
        pane.view.set(to);
        // The author's latest open in this pane: a node on its way to it is late.
        pane.begin_request();
    });
    super::panes_store::save_soon(state);
    Opened::Placed(pane.id)
}

/// Let go of the node `pane`'s editor holds, its text written out: no session, no
/// document, nothing pending. What the editor still has on it belongs to nobody until the
/// next node is loaded, so it takes no typing.
pub(super) fn let_go(pane: PaneState) {
    let handle = pane.handle.get();
    crate::local_store::detach(pane.id, &handle);
    handle.set_read_only(true);
    crate::local_store::text_did_not_come(pane.id);
    // Nor is it left to be read under the next one's title.
    crate::pages::editor_utils::load_note_content(&handle, "");
    pane.loaded.set(None);
    pane.dirty.set(false);
    pane.text_edited.set(false);
}

/// What follows what `pane` shows, for as long as it is drawn: its empty editor's prompt,
/// and its title when the node is renamed elsewhere.
pub(super) fn watch(__scope: &mut rinch::prelude::RenderScope, state: BookState, store: AppStore, pane: PaneState) {
    // A container's own text is optional: say what it is for while there is none.
    __scope.create_effect(move || {
        store.binder.with(|_| ());
        let container = pane.scene().is_some_and(|id| {
            crate::local_book::with_open_project(&state.bid_signal.get(), |p| !p.tree().children(&id).is_empty())
                .unwrap_or(false)
        });
        pane.handle.get().set_placeholder(if container { super::state::CONTAINER_PLACEHOLDER } else { "" });
    });
    // The open chapter's or note's title follows its row when it is renamed elsewhere (the
    // binder, another device), unless the author is typing one here.
    __scope.create_effect(move || {
        store.binder.with(|_| ());
        rinch_core::untracked(|| {
            let bid = state.bid_signal.get();
            match pane.view.get() {
                BookPane::Editor(id) if pane.title_timer.get().is_none() => {
                    if let Some(title) = crate::local_project::node_title(&bid, &id)
                        && title != pane.title.get()
                    {
                        pane.title.set(title);
                    }
                }
                BookPane::NoteEditor(id) if !pane.heading_edited() => {
                    let shown = pane.note_heading_saved.get();
                    if let Some(now) = crate::local_project::note_heading(&bid, &id)
                        && shown != now
                    {
                        pane.show_note_heading(now.0, now.1);
                    }
                }
                _ => {}
            }
        });
    });
}

/// Show `to` in the focused pane (what every page-level opener means: §3.2's click).
pub(super) fn show(state: BookState, store: AppStore, to: BookPane) -> Opened {
    show_in(state, store, state.focused(), to)
}

/// Show `to` in `pane`, by the path that view needs: a node whose text the surface does
/// not hold is opened (fetched and attached), anything else is [`set_view`]. For the Back
/// arrows, which return to a view they name.
pub(super) fn show_in(state: BookState, store: AppStore, pane: PaneState, to: BookPane) -> Opened {
    // Asked of the editor, not of the view: a tool may be drawn over a node it still holds.
    let has = |id: &str, mode: Mode| pane.loaded.get().as_deref() == Some(id) && pane.mode.get() == mode;
    match &to {
        BookPane::Editor(id) if !has(id, Mode::Scene) => {
            super::panes::chapters::do_switch_chapter(state, store, pane, id);
            Opened::Placed(pane.id)
        }
        BookPane::NoteEditor(id) if !has(id, Mode::Note) => {
            super::panes::notes::open_note_row(state, store, pane, id.clone());
            Opened::Placed(pane.id)
        }
        _ => set_view(state, store, pane, to),
    }
}

/// Open again what `pane` shows, on the same pane and document: the structure arrived
/// late, or the right to edit changed (§8.1, last rows: not an "open" for the rule).
pub(super) fn reopen(state: BookState, store: AppStore, pane: PaneState) {
    match pane.view.get() {
        BookPane::Editor(id) => {
            flush::flush_surface(state, store, pane);
            super::panes::chapters::load_chapter(state, store, pane, &id, None);
        }
        BookPane::NoteEditor(id) => {
            flush::flush_surface(state, store, pane);
            super::panes::notes::load_note(state, store, pane, id);
        }
        _ => {}
    }
}

/// Whether `pane` already holds node `id` in `mode`, so that opening it there again has
/// nothing to do: its text is in the editor, and the editor is attached to the text's own
/// document (or is being attached).
///
/// Not if the attach failed or the node is shown read-only: then opening it again is how
/// the author asks to try again. Unless they typed into it meanwhile: that text is in no
/// document, and loading the node again would throw it away.
pub(super) fn holds(pane: PaneState, id: &str, mode: Mode) -> bool {
    still_shows(pane, id, mode)
        && pane.mode.get() == mode
        && pane.loaded.get().as_deref() == Some(id)
        && (pane.dirty.get() || crate::local_store::surface_is_open(pane.id))
}

/// The pane already showing `view`, other than `pane`, if one does: what an opener asks
/// before it fetches anything, so a node shown elsewhere is focused there instead (§8).
pub(super) fn shown_elsewhere(state: BookState, pane: PaneState, view: &View) -> Option<PaneId> {
    state.layout.with(|l| l.find(view)).filter(|&p| p != pane.id)
}

/// Focus pane `id` (§3.1): not an exit, nothing is flushed.
pub(super) fn focus(state: BookState, id: PaneId) {
    if state.layout.with(|l| l.focus) != id {
        if state.split {
            // The chrome comes back: the author looked up from the prose.
            state.editor_writing.set(false);
        }
        state.layout.update(|l| {
            l.focus_pane(id);
        });
        super::panes_store::save_soon(state);
    }
}

/// Whether `pane` still shows node `id` in `mode`: what a late callback asks first.
pub(super) fn still_shows(pane: PaneState, id: &str, mode: Mode) -> bool {
    match (pane.view.get(), mode) {
        (BookPane::Editor(open), Mode::Scene) | (BookPane::NoteEditor(open), Mode::Note) => open == id,
        _ => false,
    }
}

/// Note `pane`'s chapter body in `store.open_body` (the rescue viewer's comparison base):
/// one entry per open body, the pane's previous one dropped once no surface holds it.
pub(super) fn note_open_body(store: AppStore, doc_id: String, text: String) {
    store.open_body.update(|open| {
        open.retain(|doc, _| *doc == doc_id || crate::local_store::body_is_bound(doc));
        open.insert(doc_id, text);
    });
}

// ── Each pane's editor: its saves and its change hook ────────────────────────
//
// What the page used to hold twice, once per editor kind, as closures in `book_page`:
// now once per pane, for whichever mode its surface is in. Every timer captures the pane
// and the node it was started for, and does nothing once the pane shows something else
// (the leave wrote it, `set_view`).

/// What `pane`'s save line says: `status`, unless its editor has been waiting for its text
/// for a while ("opening", `local_store::slow_to_open`). It takes no typing until then, and
/// "Saved" would be about nothing the author can see happen.
///
/// Or unless this device could not open its copy of the body ("not-read"): what is shown is
/// the server's, which may be older, and that is worth knowing before a word is typed into
/// it. Once one is, `status` says what became of it ("not-opened", `super::stall`).
///
/// "Saved" is not said of an edit this device could not store and the server does not have
/// ("not-stored", `crate::unstored::publish_not_stored`).
///
/// Or unless there is no text to show ("unreadable", `crate::unreadable`), or it holds a
/// change this build cannot show and takes no typing ("not-editable").
pub(super) fn shown_status(pane: PaneId, status: Signal<&'static str>) -> &'static str {
    let status = status.get();
    if crate::local_store::slow_to_open(pane) {
        "opening"
    } else if crate::local_store::no_text(pane) {
        "unreadable"
    } else if crate::local_store::cannot_edit(pane) {
        "not-editable"
    } else if status != "not-opened" && crate::local_store::could_not_open(pane) {
        "not-read"
    } else if status == "saved" && not_stored(pane) {
        "not-stored"
    } else {
        status
    }
}

/// Whether what `pane` holds is in no store at all: this device refused it, and the server
/// has not confirmed it.
fn not_stored(pane: PaneId) -> bool {
    let Some(store) = crate::local_book::view_store() else { return false };
    store.not_stored.with(|docs| {
        !docs.is_empty()
            && crate::local_store::doc_on(pane)
                .is_some_and(|doc| docs.iter().any(|d| d.doc_id == doc && !d.on_server))
    })
}

/// The save line's "not-stored" ([`shown_status`]). The banner says the rest.
pub(super) const NOT_STORED: &str = "Not saved yet \u{2014} trying again";

/// The save line's "not-editable" ([`shown_status`], `local_store::check_editable`).
pub(super) const NOT_EDITABLE: &str = "Can\u{2019}t be edited here \u{2014} this version of PlotWeb can\u{2019}t read a \
     newer change to it. What you wrote is kept. Update PlotWeb, then open it again.";

/// The save line's "not-read" ([`shown_status`]).
pub(super) const NOT_READ: &str =
    "This device could not open its copy, so this may be an older one. Open it again.";

/// Why `pane` has no text to show ([`crate::unreadable::missing`]). Reactive.
pub(super) fn missing(pane: PaneState) -> crate::unreadable::Missing {
    crate::unreadable::missing(match pane.view.get() {
        BookPane::Editor(id) | BookPane::NoteEditor(id) => Some(id),
        _ => None,
    }.as_deref())
}

/// Said where `pane`'s text would be, when the server cannot read it (or be asked for it)
/// and this device has no copy. The editor beside it is hidden ([`text_style`]): an empty page would pass for it.
pub(super) fn render_no_text(__scope: &mut RenderScope, pane: PaneState) -> NodeHandle {
    rsx! {
        div {
            class: "text-unreadable",
            role: "status",
            style: {move || if crate::local_store::no_text(pane.id) { "" } else { "display:none;" }},
            div { class: "text-unreadable-title", {move || missing(pane).title.to_string()} }
            div { {move || missing(pane).explained.to_string()} }
        }
    }
}

/// `style` for `pane`'s editor, hidden while it has no text to show ([`render_no_text`]).
pub(super) fn text_style(pane: PaneId, style: &'static str) -> &'static str {
    if crate::local_store::no_text(pane) { "display:none;" } else { style }
}

/// The wrapper's of `pane`'s formatting toolbar: not a box of its own, and nothing at all
/// while there is no text to format ([`render_no_text`]).
pub(super) fn toolbar_style(pane: PaneId) -> &'static str {
    if crate::local_store::no_text(pane) { "display: none;" } else { "display: contents;" }
}

/// The save line's "opening" ([`shown_status`]).
pub(super) const OPENING: &str = "Opening\u{2026}";

/// The author typed: the chrome fades while they write, unless this device turned that
/// off (`store.chrome_fade`). Not for the end of a word the page ended itself: the
/// author has pressed something, and a phone's stops must not go from under the press.
fn start_writing(state: BookState, store: AppStore) {
    if store.chrome_fade.get().fades() && !super::composing::let_go() {
        state.editor_writing.set(true);
    }
}

/// The debounced scene save (and Ctrl+S): settles the scene's state once its editor
/// holds it. Every edit is in the body's own document already; this says so.
pub(super) fn save_scene(state: BookState, pane: PaneState, chapter_id: &str) {
    // Bail if this page instance is no longer current (user navigated away and back)
    if !state.live() {
        return;
    }
    // Only save if this chapter's content is the one currently loaded in the pane's
    // editor model — otherwise the model still holds another node and we'd overwrite
    // the wrong one.
    if pane.loaded.get().as_deref() != Some(chapter_id) {
        return;
    }
    // The edits are about to be written: anything typed from here re-marks the
    // surface through `schedule_scene_save`. Without clearing, the flag stays set for
    // the life of the page and the next switch re-saves content nobody touched — which
    // is the very write this guard exists to prevent.
    pane.dirty.set(false);
    // Sync is the only writer of this body, so if it is stalled "Saved" would be
    // false. Re-mark the surface dirty on the way out: it was cleared above for a write
    // that is now refused, and leaving it clean would hide this text from the later
    // flush that runs once the unsupported content is gone — the same rule `flush.rs`
    // calls "a refused write never marks the surface clean".
    if super::stall::veto_if_stalled(pane.id, &pane.handle.get(), &state.bid_signal.get(), pane.save_status) {
        pane.dirty.set(true);
        return;
    }
    // Every edit is already in the body's own document on this device, which sync
    // carries: there is nothing else to send.
    pane.save_status.set("saved");
}

/// Schedule `pane`'s debounced scene autosave (3s). Called on editor edits and after
/// toolbar formatting actions (via the toolbar's `on_edit`). The model-first editor emits
/// no DOM `input` event (no `contenteditable`), so edits are detected via
/// `EditorHandle::on_change` ([`install`]).
pub(super) fn schedule_scene_save(state: BookState, store: AppStore, pane: PaneState) {
    super::stage::author_typed(state, store, pane);
    pane.dirty.set(true);
    let Some(captured) = pane.scene() else { return };
    pane.save_status.set("unsaved");
    // Asked here, per edit, because this is the one function every scene edit reaches —
    // the `on_change` hook *and* the toolbar's `on_edit` (which is how a blockquote
    // arrives). Doing it now rather than at the end of the 3s debounce means the footer
    // stops claiming anything the moment the document goes out of scope, instead of
    // three seconds later.
    super::stall::veto_if_stalled(pane.id, &pane.handle.get(), &state.bid_signal.get(), pane.save_status);
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
    }
    pane.timer.set(Some(rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(3000, move || {
            if !state.live() {
                return;
            }
            // Fires only if the pane still shows the scene it was started for (§7.2).
            if pane.scene().as_deref() != Some(captured.as_str()) {
                return;
            }
            pane.timer.set(None);
            // Recompute the word count from the model (debounced, not per-keystroke).
            let words = crate::pages::editor_utils::editor_word_count(&pane.handle.get());
            pane.word_count.set(words);
            // Only when the model still holds this chapter (see `save_scene`).
            if pane.loaded.get().as_deref() == Some(captured.as_str()) {
                super::panes::chapters::record_chapter_word_count(store, &state.bid_signal.get(), &captured, words);
            }
            save_scene(state, pane, &captured);
        })
    })));
}

/// Schedule `pane`'s debounced note save (800ms). The debounced save and the
/// save-on-leave are the same write, so they are the same code (`flush::flush_note`).
/// Keeping them separate is what let them disagree: this one used to clear the dirty flag
/// *before* checking the pane, so once any exit had moved the pane on, the timer would
/// mark the note clean and save nothing.
pub(super) fn schedule_note_save(state: BookState, store: AppStore, pane: PaneState) {
    if state.read_only.get() {
        return;
    }
    super::stage::author_typed(state, store, pane);
    pane.dirty.set(true);
    pane.note_status.set("unsaved");
    // Same question as the scene autosave, same reason — a note body travels by sync
    // alone too.
    super::stall::veto_if_stalled(pane.id, &pane.handle.get(), &state.bid_signal.get(), pane.note_status);
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
    }
    let captured = pane.note();
    pane.timer.set(Some(rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(800, move || {
            // Same guard as the scene autosave timer (PR #62): this callback can outlive
            // the page scope, and the first thing the save does is read the dirty flag —
            // `Signal::get()` panics on a freed slot.
            if !state.live() {
                return;
            }
            // Fires only if the pane still shows the note it was started for (§7.2).
            match (pane.note(), captured) {
                (Some(now), Some(was)) if now == was => flush::flush_note(state, pane, now),
                _ => {}
            }
        })
    })));
}

/// The scene title field of `pane` was typed in: written a second after the last key
/// (`flush::flush_chapter_title`), or by the next exit.
pub(super) fn title_typed(state: BookState, store: AppStore, pane: PaneState, new_title: String) {
    super::stage::author_typed(state, store, pane);
    pane.title.set(new_title.clone());
    if let Some(h) = pane.title_timer.get() {
        rinch_core::clear_timeout(h);
    }
    let Some(chapter) = pane.scene() else { return };
    let over = crate::local_project::node_title(&state.bid_signal.get(), &chapter);
    pane.title_edit.set(Some(TitleEdit { chapter, title: new_title, over }));
    pane.title_timer.set(Some(rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(1000, move || {
            // Bail if this page instance is stale (user navigated away and back)
            if !state.live() {
                return;
            }
            flush::flush_chapter_title(state, store, pane);
        })
    })));
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// The key being dispatched was pressed in an editor's text ([`install`]).
    static KEY_IN_PROSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the key an app-wide listener is being asked about was pressed in an editor's
/// text. Answers once for each key: ask for every one (desktop).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn key_in_prose() -> bool {
    KEY_IN_PROSE.with(|k| k.take())
}

/// Wire `pane`'s editor up: its change hook (autosave, the chrome fade, the sigil menu,
/// Find's counts), once, when the pane is made.
///
/// As the page, like the pane's signals ([`BookState::make_pane`]): an editor calls a hook
/// only while the scope it was set in lives, and a pane is made from a click, in the scope
/// of a row, a chip or a button that is drawn again as soon as what it says changes. Its
/// editor would go on taking text then and tell nobody: nothing marked unsaved, nothing
/// refused, no follow pane pinned.
pub(super) fn install(state: BookState, store: AppStore, pane: PaneState) {
    // The pane's own menus and card, whichever pane is focused when the edit comes.
    state.owner.run(|| hooks(state.at(pane), store, pane));
}

fn hooks(state: BookState, store: AppStore, pane: PaneState) {
    super::recount::install(state, store, pane);
    // Ctrl+B is Bold in the text and the binder elsewhere. The desktop's app-wide key
    // listener is asked before the editor's own keys and cannot see what has the keyboard;
    // this is asked before it, and only while this editor has it.
    //
    // The sigil menu's keys come here too: taken, they do nothing in the text.
    #[cfg(not(target_arch = "wasm32"))]
    pane.handle.get().on_key(move |key| {
        let taken = state.live()
            && super::panes::note_editor::handle_sigil_key(state, &state.bid_signal.get(), key.key);
        // A key taken here is not asked about again, so nothing would clear the mark.
        KEY_IN_PROSE.with(|k| k.set(!taken));
        taken
    });
    #[cfg(target_arch = "wasm32")]
    if rinch_core::untracked(|| store.editor_columns.get()) {
        pane.handle.get().on_key(move |key| state.live() && super::columns::key(pane.id, key));
    }
    // Auto-save on edit, and mark the editor "writing" so the chrome collapses.
    // Cross-platform: the editor notifies us after any local edit (typing/paste/IME/
    // commands), and deliberately not for selection-only changes or for `load_doc`, so
    // opening a node can't re-trigger a save or a collapse.
    pane.handle.get().on_change(move || {
        if !state.live() {
            return;
        }
        match pane.view.get() {
            BookPane::Editor(id) => {
                if !state.read_only.get() {
                    crate::word_goals::typed(&state.bid_signal.get(), &id, &pane.handle.get(), store);
                    schedule_scene_save(state, store, pane);
                    start_writing(state, store);
                }
                // An open find panel is a question about the document, so an edit is a
                // new answer: typing (or undoing a replace) has to move the counts.
                // Debounced, like the autosave beside it.
                //
                // Not while a whole-book replace is walking, though — it is switching
                // chapters underneath this, and its own final re-search is the one that
                // should have the last word. The empty transaction the highlighter uses
                // to repaint changes no document, so it never reaches here and there is
                // no loop to break.
                if super::panes::find::is_open(state) && state.find_busy.get().is_none() {
                    super::panes::find::schedule_search(state, store);
                }
            }
            BookPane::NoteEditor(_) => {
                pane.text_edited.set(true);
                schedule_note_save(state, store, pane);
                // A sigil only ever arrives by being typed, so the edit notification is
                // also the completion menu's trigger.
                super::panes::note_editor::refresh_sigil_menu(state, store);
            }
            _ => {}
        }
    });
    // After the layout, which on the desktop comes after the hook above.
    pane.handle.get().on_caret_moved(move || {
        if state.live() {
            super::panes::note_editor::place_sigil_menu(state);
        }
    });
}

/// Keep the layout record saying what each pane shows as what that view names moves
/// under it: the open manuscript changes (the manuscript view, Beta readers), a node
/// is reopened in the other mode. Not an open (nothing is focused, flushed or refused):
/// the record follows the page. Written only when it differs.
pub(super) fn keep_layout_in_step(__scope: &mut rinch::prelude::RenderScope, state: BookState, store: AppStore) {
    __scope.create_effect(move || {
        // First, and the record after it in the same run: an effect is not run again for
        // what it writes itself.
        if state.split {
            store.binder.with(|_| ());
            state.open_ms_read.get();
            rinch_core::untracked(|| super::stage::drop_gone_manuscripts(state, store));
        }
        let shown: Vec<(PaneId, View)> =
            state.all_panes().iter().map(|p| (p.id, model_view(state.at(*p), store, &p.view.get()))).collect();
        rinch_core::untracked(|| {
            let mut next = state.layout.get();
            let mut changed = false;
            for (id, view) in shown {
                if let Some(pane) = next.columns.iter_mut().flat_map(|c| c.panes.iter_mut()).find(|p| p.id == id)
                    && pane.view != view
                {
                    pane.view = view;
                    changed = true;
                }
            }
            if changed {
                state.layout.set(next);
                super::panes_store::save_soon(state);
            }
        });
    });
}

/// Close `pane` (§7.3 rule 4): written out first, then its editor detached and its
/// binding released, then taken out of the layout. Its id is never given again. The last
/// pane is not closed (the layout empties it instead): `false`.
///
/// Nor is one holding text that could not be written out ([`super::stage::stuck`]): that
/// text is in its editor and nowhere else.
pub(super) fn close(state: BookState, store: AppStore, pane: PaneState) -> bool {
    if state.panes.with(|p| p.len()) <= 1 {
        return false;
    }
    flush::flush_surface(state, store, pane);
    if super::stage::stuck(pane) {
        super::stage::say_stuck(state, store, pane);
        return false;
    }
    if let Some(h) = pane.title_timer.get() {
        rinch_core::clear_timeout(h);
        pane.title_timer.set(None);
    }
    let_go(pane);
    // Whatever was on its way to the pane is late.
    pane.begin_request();
    let mut next = state.layout.get();
    next.close(pane.id);
    rinch_core::batch(|| {
        state.layout.set(next);
        state.panes.update(|panes| panes.retain(|p| p.id != pane.id));
        state.recent.update(|r| r.retain(|id| *id != pane.id));
    });
    super::panes_store::save_soon(state);
    true
}

/// Per-pane flush on every exit that changes a pane (§7.2, §7.4), on the real page state:
/// what was typed in a pane inside its debounce is written before the pane changes, by
/// the pane's own signals, and a pane that is merely focused again writes nothing.
///
/// The scene arm only: the note arm's write goes to the device's project store (it is
/// covered by `flush::claim_write_tests` and e2e `notes-flush-on-exit`).
#[cfg(test)]
mod flush_exit_tests {
    use super::*;
    use crate::panes_model::Opened;

    fn page() -> (BookState, AppStore) {
        (BookState::new("book-flush-tests", 0), AppStore::new())
    }

    /// `pane` shows scene `id` (opened through `set_view`), loaded, with an edit inside
    /// its debounce.
    fn typing_in(state: BookState, store: AppStore, pane: PaneState, id: &str) {
        set_view(state, store, pane, BookPane::Editor(id.to_string()));
        pane.loaded.set(Some(id.to_string()));
        pane.dirty.set(true);
        pane.save_status.set("unsaved");
    }

    #[test]
    fn replacing_what_a_pane_shows_writes_it_first() {
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "scene-a");
        assert!(matches!(set_view(state, store, pane, BookPane::Editor("scene-b".into())), Opened::Placed(_)));
        assert!(!pane.dirty.get(), "the edit to scene-a was written (claimed) before the pane moved");
        assert_eq!(pane.save_status.get(), "saved");
        assert_eq!(pane.view.get(), BookPane::Editor("scene-b".into()));
    }

    #[test]
    fn moving_a_pane_to_a_tool_or_a_note_writes_it_first() {
        for to in [BookPane::Timeline, BookPane::Chapters, BookPane::NoteEditor("note-n".into())] {
            let (state, store) = page();
            let pane = state.focused();
            typing_in(state, store, pane, "scene-a");
            set_view(state, store, pane, to.clone());
            assert!(!pane.dirty.get(), "{to:?}: the edit was written before the pane moved");
            assert_eq!(pane.view.get(), to);
        }
    }

    #[test]
    fn the_same_node_in_the_other_mode_is_written_and_reopened_in_place() {
        // A role change: same node, same pane, other mode (§7.4's last row).
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "node-x");
        assert!(matches!(set_view(state, store, pane, BookPane::NoteEditor("node-x".into())), Opened::Placed(_)));
        assert!(!pane.dirty.get());
        assert_eq!(pane.mode.get(), Mode::Note);
    }

    #[test]
    fn opening_what_the_pane_shows_is_not_an_exit() {
        // §8: focus, nothing else: the edit stays pending for its own debounce.
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "scene-a");
        let again = set_view(state, store, pane, BookPane::Editor("scene-a".into()));
        assert_eq!(again, Opened::Focused(pane.id));
        assert!(pane.dirty.get(), "nothing was written: the pane did not change");
        assert_eq!(pane.save_status.get(), "unsaved");
    }

    /// Review round 1 (P10b): opening what the pane holds has nothing to do only while its
    /// editor is attached. After a failed attach or a read-only hold the row opens it again,
    /// unless something was typed into it: loading it again would throw that away.
    #[test]
    fn a_pane_holds_a_node_only_while_its_editor_is_attached() {
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "scene-a");
        assert!(holds(pane, "scene-a", Mode::Scene), "typed into: never loaded over");
        pane.dirty.set(false);
        assert!(!holds(pane, "scene-a", Mode::Scene), "attached to nothing: opening it tries again");
        assert!(crate::local_store::bind_for_test(pane.id, "chapter:scene-a"));
        assert!(holds(pane, "scene-a", Mode::Scene), "being attached: left alone");
        assert!(!holds(pane, "scene-a", Mode::Note) && !holds(pane, "scene-b", Mode::Scene));
        crate::local_store::release_surface(pane.id);
    }

    /// Review round 1 (P10b): whatever the author opens last in a pane wins: a node still
    /// being fetched for it is late, also when what they opened was in the pane already.
    #[test]
    fn opening_what_the_pane_holds_makes_a_fetch_for_it_late() {
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "scene-a");
        let fetching = pane.begin_request();
        super::super::panes::chapters::do_switch_chapter(state, store, pane, "scene-a");
        assert!(!pane.is_request(fetching), "a held scene");
        assert!(pane.dirty.get(), "and nothing else happened to it");

        let fetching = pane.begin_request();
        set_view(state, store, pane, BookPane::Timeline);
        assert!(!pane.is_request(fetching), "a tool");

        set_view(state, store, pane, BookPane::NoteEditor("note-n".into()));
        pane.loaded.set(Some("note-n".into()));
        pane.dirty.set(true);
        let fetching = pane.begin_request();
        super::super::panes::notes::open_note_row(state, store, pane, "note-n".into());
        assert!(!pane.is_request(fetching), "a held note");
    }

    #[test]
    fn a_pane_still_loading_writes_nothing_under_the_new_id() {
        // The fetch window of a switch: the view names the new scene, the editor still
        // holds the old one. Leaving now must not write the old text as the new scene.
        let (state, store) = page();
        let pane = state.focused();
        typing_in(state, store, pane, "scene-a");
        pane.view.set(BookPane::Editor("scene-b".into()));
        pane.loaded.set(None);
        set_view(state, store, pane, BookPane::Timeline);
        assert!(pane.dirty.get(), "refused, so still pending: never marked clean");
    }

    #[test]
    fn closing_a_pane_writes_it_first_then_releases_it() {
        let (state, store) = page();
        let first = state.focused();
        // A second pane, as P10c's split makes one.
        let mut layout = state.layout.get();
        let id = layout.split_right(first.id).expect("room for a column");
        state.layout.set(layout);
        let second = state.make_pane(id);
        typing_in(state, store, second, "scene-b");
        assert!(close(state, store, second));
        assert!(!second.dirty.get(), "written before it went");
        assert!(state.pane(id).is_none());
        assert!(state.layout.with(|l| l.pane(id).is_none()));
        assert!(!close(state, store, first), "the last pane is never closed");
    }
}
