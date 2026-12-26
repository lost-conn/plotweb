//! `BookState` — the book page's signals, grouped by concern.
//!
//! `book_page` used to declare ~89 `Signal::new` locals directly in its body and
//! thread the ones each helper needed through long parameter lists (`render_note_card`
//! alone took 20). Rinch signals are `Copy`, so bundling them into one `Clone, Copy`
//! struct (mirroring `AppStore` in `store.rs`) lets every pane/modal/helper function
//! just take `state: BookState` instead. This file only relocates the declarations —
//! every comment below carries the same reasoning it did inline in `book_page`, moved
//! with the field it documents.

use std::collections::{HashMap, HashSet};

use plotweb_common::{
    BetaFeedback, BetaReaderLink, Chapter, CommitDiff, FontSettings,
    ImportChapter, ImportPreviewChapter,
};
use rinch_core::Signal;
use rinch_core::reactive::Owner;

use super::beta_links::LinkForm;
use crate::rinch_backend::EditorHandle;

pub(super) use super::surface::PaneState;

/// The open spellcheck suggestion menu: what was right-clicked, what to offer, and
/// where to draw it.
///
/// `None` is the resting state, and every way out of the menu (a suggestion, a
/// dictionary add, an ignore, a click on the backdrop) sets it back. Held as one
/// value rather than a handful of parallel signals because the parts are only ever
/// meaningful together — a position with no word is a menu that cannot act.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SpellMenu {
    /// Viewport coordinates of the press that opened it.
    pub x: f64,
    pub y: f64,
    /// Viewport size at that moment, so the menu can be kept on screen without
    /// re-reading it (and without a browser-only API on the native build).
    pub viewport_w: f64,
    pub viewport_h: f64,
    /// The misspelled word's range in the document.
    pub from: usize,
    pub to: usize,
    /// The word itself — what "Add to dictionary" and "Ignore" act on.
    pub word: String,
    /// Up to five repairs, best first.
    pub suggestions: Vec<String>,
}

/// A fresh prose editor with the spellchecker registered.
///
/// Registration has to happen *here* rather than after the editor is mounted:
/// adding a plugin rebuilds the editor state, which discards the undo history,
/// and this is the one moment there is none to lose. The plugin stays registered
/// whether or not spellcheck is switched on: flipping the switch handed back with the
/// editor (see `crate::spell::plugin`) costs a repaint rather than the author's undo
/// stack.
pub(super) fn spellchecked_editor(pane: crate::panes_model::PaneId) -> (EditorHandle, crate::spell::plugin::Switch) {
    let handle = crate::rinch_backend::create_editor();
    let spell = crate::spell::plugin::register(&handle);
    // The find panel's highlighter, registered here for exactly the same reason
    // and at exactly the same moment: `add_plugin` rebuilds the editor state and
    // discards the undo history, so both plugins go on before there is any.
    // Distinct `PluginKey`s, so neither displaces the other, and a decoration
    // from each over the same word lands as one span carrying both classes.
    crate::find::plugin::register(&handle, pane);
    // The word tally, off until the project has a word goal (`crate::word_goals`).
    crate::word_goals::register(&handle);
    // And the empty-editor prompt, for the same reason: its first non-empty text is what
    // installs it. Nothing shows until `book_page` gives it a text to show.
    handle.set_placeholder(CONTAINER_PLACEHOLDER);
    handle.set_placeholder("");
    super::quote_highlight::register(&handle);
    crate::fonts::follow_text(&handle);
    (handle, spell)
}

/// What a container's empty editor says: its body is optional, and comes before what it
/// contains.
pub(super) const CONTAINER_PLACEHOLDER: &str =
    "Text before what this contains: an epigraph, an introduction (optional)";

/// What each pane has of its own besides its editor (phase P, P10c): the state of the
/// views a pane draws, which the page used to hold once because it drew one of each. Two
/// panes can show two scenes (two cards), two notes (two time fields, two sigil menus),
/// or History and Typography of two manuscripts.
///
/// The fields have the names [`BookState`] gives them: [`BookState::at`] puts a pane's in
/// their place, so a pane's drawing code reads `state.card` and gets its own.
#[derive(Clone, Copy)]
pub(super) struct PaneTools {
    pub spell_menu: Signal<Option<SpellMenu>>,
    pub font_settings: Signal<FontSettings>,
    pub font_status: Signal<Option<String>>,
    pub typography_of: Signal<Option<String>>,
    pub history_of: Signal<Option<String>>,
    pub open_slot: Signal<&'static str>,
    pub show_feedback_sidebar: Signal<bool>,
    /// The comments on the open scene whose passage is not as it was ([`super::passages`]).
    pub changed_passages: Signal<std::collections::BTreeSet<String>>,
    pub sigil_active: Signal<Option<super::sigils::ActiveSigil>>,
    pub sigil_caret: Signal<Option<crate::pages::editor_utils::CaretAnchor>>,
    pub sigil_rows: Signal<Vec<super::sigils::Completion>>,
    pub sigil_highlight: Signal<usize>,
    pub time_editing: Signal<Option<String>>,
    pub time_draft: Signal<String>,
    pub time_error: Signal<Option<String>>,
    pub card: super::scene_card::CardState,
    pub history: super::panes::history::HistoryLists,
    pub history_preview_commit: Signal<Option<String>>,
    pub history_preview_chapters: Signal<Vec<Chapter>>,
    pub history_preview_content: Signal<Option<Chapter>>,
    pub history_diff: Signal<Option<CommitDiff>>,
    pub history_aside: Signal<Option<(String, Vec<super::panes::history::AsidePassage>)>>,
    pub binder_levels_text: Signal<String>,
    pub status_new_text: Signal<String>,
    pub status_error: Signal<Option<String>>,
    pub status_pending: Signal<Option<(String, String)>>,
    /// The manuscript page's half in front where it is drawn as tabs; `None` until this
    /// pane has shown the page ([`BookState::ms_half`] then says).
    pub ms_half: Signal<Option<super::panes::ms_halves::Half>>,
    /// The Typography page's text presets, as they are worked on, and the toolbar's list.
    pub presets: super::panes::text_presets::PresetEdits,
    pub preset_menu: super::preset_menu::PresetMenu,
}

impl PaneTools {
    pub fn new() -> Self {
        PaneTools {
            spell_menu: Signal::new(None),
            font_settings: Signal::new(FontSettings::default()),
            font_status: Signal::new(None),
            typography_of: Signal::new(None),
            history_of: Signal::new(None),
            open_slot: Signal::new(""),
            show_feedback_sidebar: Signal::new(false),
            changed_passages: Signal::new(Default::default()),
            sigil_active: Signal::new(None),
            sigil_caret: Signal::new(None),
            sigil_rows: Signal::new(Vec::new()),
            sigil_highlight: Signal::new(0),
            time_editing: Signal::new(None),
            time_draft: Signal::new(String::new()),
            time_error: Signal::new(None),
            card: super::scene_card::CardState::new(),
            history: super::panes::history::HistoryLists::new(),
            history_preview_commit: Signal::new(None),
            history_preview_chapters: Signal::new(Vec::new()),
            history_preview_content: Signal::new(None),
            history_diff: Signal::new(None),
            history_aside: Signal::new(None),
            binder_levels_text: Signal::new(String::new()),
            status_new_text: Signal::new(String::new()),
            status_error: Signal::new(None),
            status_pending: Signal::new(None),
            ms_half: Signal::new(None),
            presets: super::panes::text_presets::PresetEdits::new(),
            preset_menu: super::preset_menu::PresetMenu::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct BookState {
    // ── The panes (phase P, P10b; `docs/phase-p10-panes.md` §2, §7.1) ─
    /// This device's layout of the project: which pane shows what, and which has the
    /// focus. What each pane holds besides (its editor, its Back) is in [`Self::panes`].
    pub layout: Signal<crate::panes_model::Layout>,
    /// One [`PaneState`] per pane of the layout (one, while P10b draws one).
    pub panes: Signal<Vec<PaneState>>,
    /// Split panes are on, on this device, for as long as this page is open
    /// (`crate::panes_settings`; phase P, P10c). Off: one pane, drawn as the page always
    /// was, and the stored layout of a page that had several is left as it is.
    pub split: bool,
    /// The pane this copy of the page's state speaks for ([`BookState::at`]), if any.
    pub own: Option<PaneState>,
    /// The page's scope: what a pane opened from an event makes its signals in
    /// ([`BookState::make_pane`]).
    pub owner: PageOwner,
    /// The panes by when they last had the focus, the latest first: where "beside" opens
    /// when every pane is in use (§3.2).
    pub recent: Signal<Vec<crate::panes_model::PaneId>>,
    /// The pane whose teal line flashes (it already showed what was opened, §8), and a
    /// number that moves each time so the same pane can flash again.
    pub flash: Signal<Option<(crate::panes_model::PaneId, u64)>>,
    /// The width of the whole page, and of the part the panes are drawn in: measured, and
    /// what every column's width in pixels comes from (§4.1).
    pub workspace_px: Signal<f32>,
    pub stage_px: Signal<f32>,
    /// The stage's height: what every stacked pane's height in pixels comes from (§4.2).
    pub stage_h: Signal<f32>,
    /// What the page says about its panes (one was reused, a follow pane was pinned).
    /// With the pane it is about, when that pane holds text that could not be saved (the
    /// message then offers the way out: `stage::say_stuck`).
    pub pane_toast: Signal<Option<(String, Option<crate::panes_model::PaneId>)>>,
    pub pane_toast_gen: Signal<u64>,
    /// The History pane whose version the restore dialog is asking about.
    pub restore_in: Signal<crate::panes_model::PaneId>,
    /// Until when (a number that moves, see `stage`) only this pane may take the focus
    /// from the keyboard: an opener has just put it there.
    pub focus_guard: Signal<Option<(crate::panes_model::PaneId, u64)>>,
    /// The things opened lately, the latest first: what an empty pane offers (§3.2).
    pub opened: Signal<Vec<crate::panes_model::View>>,
    /// The pane whose ⋯ menu is open.
    pub pane_menu: Signal<Option<crate::panes_model::PaneId>>,
    /// The layout presets are open (§5.4).
    pub presets_open: Signal<bool>,
    /// A phone's keyboard on the screen is up (web: the visual viewport is much shorter
    /// than the window): the stops' switcher is put away meanwhile (P10f, §6.3).
    pub keyboard_up: Signal<bool>,
    /// The stop being pressed, for a long press closing it (§6.3): the stop, where the
    /// press began, and a number that moves with each press.
    pub stop_press: Signal<Option<(crate::panes_model::PaneId, (f32, f32), u64)>>,
    /// The stop a long press has just closed: the click that ends that press is not a tap.
    pub stop_pressed_long: Signal<Option<crate::panes_model::PaneId>>,
    /// A row, card or tick being dragged, which a pane opens where it is dropped (§5.1),
    /// and the pane it is over with where on it it would open (`None`: no targets, as a pane
    /// shows it already).
    pub pane_drag: Signal<Option<super::stage::PaneDrag>>,
    pub pane_drop: Signal<Option<(crate::panes_model::PaneId, Option<crate::panes_model::DropZone>)>>,
    /// The stored layout, until the binder is here to check what it names.
    pub layout_wanted: Signal<Option<crate::panes_model::Layout>>,
    /// A handle between columns, or between stacked panes, being dragged.
    pub resizing: Signal<Option<super::stage::Resizing>>,
    /// Whether the layout may be written over this device's stored record
    /// (`panes_store`), and its pending write.
    pub layout_writes: Signal<super::panes_store::Writes>,
    /// The stored layout is being put up, a pane at a time (`stage::apply_wanted`): what is
    /// open where is not known until it is all there, so no pane follows anything yet.
    pub filling: Signal<bool>,
    /// The manuscript this device last worked in has been looked for (`open_ms::restore`).
    pub open_ms_read: Signal<bool>,
    /// The structure, and whether read-only, that what is open was last opened on (the
    /// page's own effect keeps it, after opening again whatever was open on another).
    pub opened_as: Signal<(Option<crate::local_book::Structure>, bool)>,
    pub layout_timer: Signal<Option<rinch_core::TimeoutHandle>>,
    /// The author is writing in a scene: on a phone the row of pane stops is out of the way
    /// (`stage::switcher_shown`). Set by a real edit (`EditorHandle::on_change`), cleared by
    /// a tap, Escape, the soft keyboard going down or another pane in front. Nothing else
    /// hides by itself.
    pub editor_writing: Signal<bool>,
    /// The page's `.book-workspace`, once drawn.
    pub workspace: Signal<Option<rinch::prelude::NodeHandle>>,
    /// The collapsed bars that are up over the text (`bars_model`), and a count per bar of
    /// the pointer's comings and goings, for what waits on it (`bars`).
    pub bars: Signal<super::bars_model::Bars>,
    pub bar_turns: Signal<std::collections::BTreeMap<super::bars_model::Place, u64>>,

    /// The spellcheck suggestion menu, when one is open. See [`SpellMenu`].
    pub spell_menu: Signal<Option<SpellMenu>>,

    // ── Find and replace (see `panes::find`) ─────────────────────
    /// Whether the find panel is on screen. It is a floating overlay rather than
    /// a pane, so this — not what a pane shows — is what mounts it.
    pub find_open: Signal<bool>,
    pub find_query: Signal<String>,
    pub find_replace: Signal<String>,
    pub find_match_case: Signal<bool>,
    pub find_whole_word: Signal<bool>,
    /// `true` searches every chapter, `false` only the one in the editor. Set by
    /// which shortcut opened the panel (Ctrl+Shift+F / Ctrl+F) and by the scope
    /// switch inside it, so neither is a mode the author is stuck in.
    pub find_book_scope: Signal<bool>,
    /// With several manuscripts (P9c, Q10), whether the wide scope is "All manuscripts"
    /// (`true`) or "This manuscript", the open one (`false`). With one it is unused: the
    /// wide scope is the whole book, as before.
    pub find_all_manuscripts: Signal<bool>,
    /// The results, grouped by chapter, in book order.
    pub find_results: Signal<Vec<super::panes::find::ChapterHits>>,
    /// Which hit Prev/Next is standing on, as `(chapter_id, index within that
    /// chapter)`. An **index**, never a document position: a hit in an unopened
    /// chapter was found in a stored copy, and the position it had there is not
    /// a promise about the document that chapter will load as.
    pub find_current: Signal<Option<(String, usize)>>,
    pub find_debounce_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    /// Progress while "Replace all in book" walks the chapters, or `None` when
    /// it is not running. Doubles as the disable flag for every button in the
    /// panel — the walk switches chapters underneath the author, and a second
    /// one started midway would be replacing in a chapter the first had left.
    pub find_busy: Signal<Option<String>>,
    /// Whether the whole-book replace confirm is open.
    pub find_confirm: Signal<bool>,

    pub bid_signal: Signal<String>,
    /// The manuscript the author is working in (phase P, P9c, §5.1; see `super::open_ms`):
    /// as asked for, so a manuscript no longer live reads as the primary
    /// (`open_ms::current` resolves it).
    pub manuscript: Signal<Option<String>>,
    /// This opening of the page ([`crate::open_page`]); see [`BookState::live`].
    pub page: u64,

    // ── Opening the book (`plain_list`, P7d) ─────────────────────
    /// Nothing in this book can be changed here: its binder is not on screen (still
    /// opening, or the book has none). Starts true, so nothing is editable before the
    /// book's structure is known. A signal of its own, not a read of `AppStore::binder`,
    /// because an editor drawn under that would be redrawn by every change to the tree.
    pub read_only: Signal<bool>,
    /// The server did not send the book or its chapters.
    pub load_failed: Signal<bool>,
    /// And said this account cannot have it (`plain_list::Why::Refused`).
    pub load_refused: Signal<bool>,
    /// The book has been opening for longer than `plain_list::SLOW_MS`.
    pub load_slow: Signal<bool>,
    /// The server did not send the notes (the list says so rather than "No notes").
    pub notes_failed: Signal<bool>,

    // ── Typography state ─────────────────────────────────────────
    pub font_settings: Signal<FontSettings>,
    /// What the last typography save came to (`panes::calendar::status_text`).
    pub font_status: Signal<Option<String>>,
    /// The manuscript the Typography pane was opened for (P9c): every change in it is
    /// written there, never to whichever is open by then (`None`: no binder).
    pub typography_of: Signal<Option<String>>,
    /// The manuscript the History pane lists (`None`: the book's, or no binder). Set by
    /// whatever opens it, before it is shown: it is part of what the pane shows (§2.2).
    pub history_of: Signal<Option<String>>,
    /// Which font slot's dropdown is currently open ("" = none). Shared across the
    /// six pickers so only one is open at a time.
    pub open_slot: Signal<&'static str>,

    // ── Beta reader state ────────────────────────────────────────
    pub beta_links: Signal<Vec<BetaReaderLink>>,
    pub beta_feedback: Signal<Vec<BetaFeedback>>,
    pub show_beta_link_modal: Signal<bool>,
    /// The sheet a new link is made in, and the manuscript it was opened for.
    pub new_link: LinkForm,
    pub new_link_root: Signal<Option<String>>,
    pub show_feedback_sidebar: Signal<bool>,

    /// Per-feedback author reply drafts, keyed by feedback id. The reply
    /// textareas are controlled off this map (`value:` + `oninput:`) so
    /// submitting reads state, not the DOM (the DOM read no-oped on native).
    pub reply_drafts: Signal<HashMap<String, String>>,

    /// The passage to show once the scene it is in is open.
    pub pending_feedback_scroll: Signal<Option<super::passages::Passage>>,

    /// The link being edited, and its sheet.
    pub editing_beta_link: Signal<Option<BetaReaderLink>>,
    pub edit_link: LinkForm,
    /// Why the link in the open sheet was not made or saved.
    pub beta_link_error: Signal<Option<String>>,
    /// Why the pause, resume or delete of a link (its id) did not happen: said wherever
    /// that link is listed.
    pub beta_list_error: Signal<Option<(String, String)>>,
    /// The links could not be fetched, so none listed does not mean that there are none.
    pub beta_links_unknown: Signal<bool>,
    /// The link last copied (its id) and whether it got to the clipboard: said wherever
    /// that link is listed. `beta_copies` counts the presses, so only the last one's
    /// "Copied" is taken down.
    pub beta_copy: Signal<Option<(String, bool)>>,
    pub beta_copies: Signal<u32>,

    // ── Import/export state ──────────────────────────────────────
    pub show_import_modal: Signal<bool>,
    pub import_preview: Signal<Vec<ImportPreviewChapter>>,
    pub import_filename: Signal<String>,
    pub import_loading: Signal<bool>,
    pub import_error: Signal<Option<String>>,
    pub import_file: Signal<Option<web_sys::File>>,
    /// Full chapter content stored separately (preview only has truncated text)
    pub import_full_chapters: Signal<Vec<ImportChapter>>,
    /// Where the import goes (P9d, Q1 (c)): a manuscript, or a new one. Set as the sheet
    /// opens, to the manuscript it was opened from.
    pub import_into: Signal<crate::binder_model::ImportInto>,

    pub show_export_modal: Signal<bool>,
    pub export_format: Signal<&'static str>,
    pub export_selected: Signal<HashSet<String>>,
    pub export_loading: Signal<bool>,
    pub export_error: Signal<Option<String>>,
    /// Where the desktop app saved the last export. On web the browser says so itself.
    pub export_saved: Signal<Option<String>>,
    /// Sending this device's unsent work before asking for the file.
    pub export_sending: Signal<bool>,
    /// Which press of the export button is waiting: a later opening ends an earlier one.
    pub export_run: Signal<u32>,

    // ── Notes state ───────────────────────────────────────────────
    /// The sigil token the caret is sitting at the end of, and where the caret is, so
    /// the completion menu can hang off it. `None` closes the menu — which is also what
    /// typing a space does, since the token ends there.
    pub sigil_active: Signal<Option<super::sigils::ActiveSigil>>,
    pub sigil_caret: Signal<Option<crate::pages::editor_utils::CaretAnchor>>,
    pub sigil_rows: Signal<Vec<super::sigils::Completion>>,
    /// Which row Enter would take. Reset to 0 whenever the rows change, so a keystroke
    /// that narrows the list cannot leave the highlight pointing past the end.
    pub sigil_highlight: Signal<usize>,
    /// The document handle `caret_anchor` needs, captured from the render scope — an
    /// event handler has no render scope of its own to ask.
    pub sigil_doc: Signal<Option<crate::pages::editor_utils::DocRef>>,
    // ── Time and the calendar (notes card 4) ────────────────────
    /// The note whose time is open for editing in the facet strip. An id rather than a
    /// flag, so opening another note closes the editor by no longer matching.
    pub time_editing: Signal<Option<String>>,
    /// The time field's text, as typed. See [`super::time_entry`].
    pub time_draft: Signal<String>,
    /// Why the last commit of the time field was refused, until the next keystroke.
    pub time_error: Signal<Option<String>>,
    /// The calendar screen's form: the calendar's name and one row per unit.
    pub calendar_name_draft: Signal<String>,
    pub calendar_rows: Signal<Vec<super::calendar_form::UnitDraft>>,
    /// One key per row, changing only when a row is added or removed. The row loop is
    /// driven by this rather than by `calendar_rows`, so typing into a field (which
    /// rewrites `calendar_rows`) never re-renders the row it is typing into.
    pub calendar_row_ids: Signal<Vec<u32>>,
    pub calendar_status: Signal<Option<String>>,
    /// The span rule's save state, beside the calendar's.
    pub span_rule_status: Signal<Option<String>>,
    /// The scene card's state (P8b): the synopsis being typed, the open picker, the
    /// phone's sheet, where Back returns to.
    pub card: super::scene_card::CardState,
    /// The shared filter: chips cycling off / must / any of / without, applied
    /// identically by every notes view. See [`super::notes_filter`].
    pub notes_filter: Signal<super::notes_filter::Filter>,
    /// The note the timeline is highlighting. Distinct from `BookPane::NoteEditor`'s id: a
    /// selection survives leaving the editor.
    pub notes_selected: Signal<Option<String>>,
    /// Floating drag ghost, positioned from ondragmove (see `panes::timeline`).
    pub ghost_visible: Signal<bool>,
    pub ghost_pos: Signal<(f32, f32)>,
    pub ghost_label: Signal<String>,
    pub ghost_color: Signal<String>,
    // ── The timeline (notes card 5) ─────────────────────────────
    /// How the entity lanes are stacked. Here rather than in the timeline so it survives
    /// leaving it and coming back, like the filter.
    pub timeline_order: Signal<super::timeline_layout::LaneOrder>,
    /// The undated scene or note being dragged onto the line.
    pub timeline_dragging: Signal<Option<String>>,
    /// Where on the plot that drag is, in pixels: what a drop turns into a date. `None`
    /// off the plot.
    pub timeline_drop: Signal<Option<f32>>,
    /// The window it shows, what is folded, followed or open in it.
    pub timeline: super::panes::timeline::TimelineView,
    /// Whose connections are shown, and what is open in them.
    pub connections: super::panes::connections::ConnectionsView,
    /// Whether excluded and cut scenes show too (P8c, §3.3): off by default.
    pub timeline_unread: Signal<bool>,
    /// The event being dragged, to nest it or take it out.
    pub ribbon_dragging: Signal<Option<String>>,
    /// What that drag is over: `Some(Some(id))` an event, `Some(None)` the empty row.
    pub ribbon_over: Signal<Option<Option<String>>>,

    // ── History state ─────────────────────────────────────────────
    /// The history list: recent versions and the archive, each paged on its own.
    pub history: super::panes::history::HistoryLists,
    pub history_preview_commit: Signal<Option<String>>,
    pub history_preview_chapters: Signal<Vec<Chapter>>,
    pub history_preview_content: Signal<Option<Chapter>>,
    pub history_diff: Signal<Option<CommitDiff>>,
    pub show_restore_confirm: Signal<Option<String>>,
    /// Why the last restore did not happen (a binder book's restore dialog says so,
    /// P7c), and whether one is in flight.
    pub restore_error: Signal<Option<String>>,
    pub restore_busy: Signal<bool>,
    /// Passages a restore kept aside, by checkpoint (`GET …/history/{cp}/aside`):
    /// fetched when the author expands them.
    pub history_aside: Signal<Option<(String, Vec<super::panes::history::AsidePassage>)>>,

    // ── The binder (phase P, P7c) ────────────────────────────────
    pub binder_drag: Signal<Option<String>>,
    pub binder_drop: Signal<Option<crate::binder_model::Target>>,
    /// The row whose ⋯ menu is open.
    pub binder_menu: Signal<Option<String>>,
    /// The node the Move to… dialog is moving.
    pub binder_move_to: Signal<Option<String>>,
    pub binder_toast: Signal<Option<super::binder::Toast>>,
    pub binder_toast_gen: Signal<u64>,
    pub binder_trash_open: Signal<bool>,
    /// The row being renamed inline, and its text.
    pub binder_renaming: Signal<Option<String>>,
    pub binder_rename_text: Signal<String>,
    /// The manuscript view's level-stack field.
    pub binder_levels_text: Signal<String>,
    /// The New manuscript sheet (P9d, §3.1): whether it is open, its title and
    /// level-stack fields, the manuscript whose settings it copies (the one the author
    /// was in when it opened; `None`: there is none), and why the last try was not made.
    pub new_ms_open: Signal<bool>,
    pub new_ms_title: Signal<String>,
    pub new_ms_levels: Signal<String>,
    pub new_ms_from: Signal<Option<String>>,
    pub new_ms_error: Signal<Option<String>>,
    /// A manuscript just made (here, or by an import) to open once the binder shows it.
    pub new_ms_pending: Signal<Option<super::manuscripts::PendingOpen>>,
    /// The manuscript whose Delete confirm is open (P9d, §3.2, Q9).
    pub delete_ms: Signal<Option<String>>,
    /// The Duplicate as draft sheet (P9e, §4): the manuscript it copies (`None`: closed),
    /// the new title, what it is doing now, and why the last try was not made.
    pub dup_ms: Signal<Option<String>>,
    pub dup_title: Signal<String>,
    pub dup_phase: Signal<super::duplicate::DupPhase>,
    pub dup_error: Signal<Option<String>>,
    /// The new manuscript's id, minted when the sheet opens: asking again (its answer
    /// lost) gets the copy already made, never a second one.
    pub dup_id: Signal<String>,
    /// The source's title when the sheet opened (kept while it closes).
    pub dup_source: Signal<String>,
    /// The manuscript filter (P8d, §5): chips by status and POV, on this device only,
    /// like the notes filter. What it does is worked out once per change
    /// (`super::ms_filter`).
    pub ms_filter: Signal<crate::binder_model::SceneFilter>,
    /// Its chip bar is open under the binder's Manuscript header.
    pub ms_filter_open: Signal<bool>,
    /// The manuscript view's "Add a status" field (P8d).
    pub status_new_text: Signal<String>,
    /// Why the status list editor's last write was not made.
    pub status_error: Signal<Option<String>>,
    /// A status name being typed and not yet saved (key, text): every edit of the list
    /// saves it first, so a click on ↑ ↓ ✕ (rinch fires it on press, before the field's
    /// blur) never loses it.
    pub status_pending: Signal<Option<(String, String)>>,
    /// The tab of the manuscript page chosen last (`panes::ms_halves`): what a pane that
    /// has not shown the page yet opens it on, while the project is open.
    pub ms_half: Signal<super::panes::ms_halves::Half>,

    // ── Book settings modal ──────────────────────────────────────
    pub show_book_settings_modal: Signal<bool>,
    /// Why the open project settings were not saved, or their cover not taken.
    pub book_settings_error: Signal<Option<String>>,
    pub edit_book_title: Signal<String>,
    pub edit_book_desc: Signal<String>,
    pub edit_book_cover: Signal<Option<String>>,
}

/// The scope the book page's signals belong to (itself one of them, so that the page's
/// state stays `Copy`).
#[derive(Clone, Copy)]
pub(super) struct PageOwner(Signal<Option<Owner>>);

impl PageOwner {
    fn here() -> Self {
        PageOwner(Signal::new(rinch_core::reactive::current_owner()))
    }

    /// Run `f` as the page: what it creates lives as long as the page does.
    pub fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        match rinch_core::untracked(|| self.0.get()) {
            Some(owner) => owner.run(f),
            None => f(),
        }
    }
}

impl BookState {
    /// The focused pane: what the tools, Find, the open manuscript and the keyboard
    /// shortcuts act on (§3.1, §3.4). While P10b draws one pane, the only one.
    pub fn focused(&self) -> PaneState {
        let focus = self.layout.with(|l| l.focus);
        self.panes.with(|panes| {
            panes.iter().find(|p| p.id == focus).or_else(|| panes.first()).copied().expect("a page has a pane")
        })
    }

    /// The page's state as `pane` has it (P10c): everything a pane keeps for itself (its
    /// card, its menus, its History, its manuscript) in place of the page's. What draws a
    /// pane, and what a pane's own controls do, is given this one, so it never asks which
    /// pane is focused.
    ///
    /// The page's own copy is for what is the page's. Reading a pane's field from it reads
    /// the first pane's: with split panes on, anything that acts for the focused pane says
    /// `state.at(state.focused())`.
    pub fn at(&self, pane: PaneState) -> BookState {
        BookState {
            own: Some(pane),
            manuscript: pane.manuscript,
            spell_menu: pane.tools.spell_menu,
            font_settings: pane.tools.font_settings,
            font_status: pane.tools.font_status,
            typography_of: pane.tools.typography_of,
            history_of: pane.tools.history_of,
            open_slot: pane.tools.open_slot,
            show_feedback_sidebar: pane.tools.show_feedback_sidebar,
            sigil_active: pane.tools.sigil_active,
            sigil_caret: pane.tools.sigil_caret,
            sigil_rows: pane.tools.sigil_rows,
            sigil_highlight: pane.tools.sigil_highlight,
            time_editing: pane.tools.time_editing,
            time_draft: pane.tools.time_draft,
            time_error: pane.tools.time_error,
            card: pane.tools.card,
            history: pane.tools.history,
            history_preview_commit: pane.tools.history_preview_commit,
            history_preview_chapters: pane.tools.history_preview_chapters,
            history_preview_content: pane.tools.history_preview_content,
            history_diff: pane.tools.history_diff,
            history_aside: pane.tools.history_aside,
            binder_levels_text: pane.tools.binder_levels_text,
            status_new_text: pane.tools.status_new_text,
            status_error: pane.tools.status_error,
            status_pending: pane.tools.status_pending,
            ..*self
        }
    }

    /// The pane this state speaks for: its own ([`Self::at`]), else the focused one.
    pub fn here(&self) -> PaneState {
        self.own.unwrap_or_else(|| self.focused())
    }

    /// Make pane `id`, its signals the page's: a pane is opened from an event, in no
    /// scope, or in that of a row about to be redrawn, and has to live as long as the page
    /// does (a late answer may still name it after it is closed).
    pub fn make_pane(&self, id: crate::panes_model::PaneId) -> PaneState {
        let pane = self.owner.run(|| PaneState::new(id, Signal::new(None)));
        self.panes.update(|panes| panes.push(pane));
        pane
    }

    /// Pane `id`, while it exists (a closed pane's id is never given again).
    pub fn pane(&self, id: crate::panes_model::PaneId) -> Option<PaneState> {
        self.panes.with(|panes| panes.iter().find(|p| p.id == id).copied())
    }

    /// Whether several panes are open side by side.
    pub fn beside(&self) -> bool {
        self.split && self.layout.with(|l| l.pane_count()) > 1
    }

    /// Every pane, in no particular order.
    pub fn all_panes(&self) -> Vec<PaneState> {
        self.panes.get()
    }

    /// Whether this opening of the book page is still the one on screen. Asked first by
    /// everything that runs later (a request's answer, a timer, a `window` listener),
    /// which can outlive the scope owning the signals it touches: `Signal::get()` *panics*
    /// on a freed slot, and the store's signals belong to whichever page is open now.
    ///
    /// Both halves are needed:
    ///
    /// * `open_page` catches a *remount of this same page*: opening another book. It
    ///   cannot catch navigation *away*, because leaving for the reader or the dashboard
    ///   opens no book.
    /// * `is_alive` catches *scope disposal*, exactly that case. `layout` is the
    ///   canary: every signal here, the panes' included, belongs to the same scope, so if
    ///   it is gone they all are.
    pub fn live(&self) -> bool {
        crate::open_page::is_current(self.page) && self.layout.is_alive()
    }

    /// The state of `book_id`'s page, opened as `page` ([`crate::open_page::begin`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(book_id: &str, page: u64) -> Self {
        Self::make(book_id, page, false)
    }

    /// [`Self::new`], with split panes on or off for as long as the page is open
    /// (`crate::panes_settings`).
    pub fn make(book_id: &str, page: u64, split: bool) -> Self {
        let manuscript = Signal::new(None);
        // With the switch off the page has one pane and the two are the same signals, as
        // they were; with it on, each pane has its own (`PaneState::manuscript`).
        let first = if split { PaneState::new(1, Signal::new(None)) } else { PaneState::new(1, manuscript) };
        let tools = first.tools;
        Self {
            page,
            split,
            own: None,
            owner: PageOwner::here(),
            // One pane, showing the manuscript view: today's page (§2.4). The layout this
            // device kept is read once the page is built (`panes_store::restore`).
            layout: Signal::new(crate::panes_model::Layout::single(crate::panes_model::View::Manuscript(None))),
            panes: Signal::new(vec![first]),
            recent: Signal::new(vec![1]),
            flash: Signal::new(None),
            workspace_px: Signal::new(0.0),
            stage_px: Signal::new(0.0),
            stage_h: Signal::new(0.0),
            pane_toast: Signal::new(None),
            pane_toast_gen: Signal::new(0),
            restore_in: Signal::new(1),
            focus_guard: Signal::new(None),
            opened: Signal::new(Vec::new()),
            pane_menu: Signal::new(None),
            presets_open: Signal::new(false),
            keyboard_up: Signal::new(false),
            stop_press: Signal::new(None),
            stop_pressed_long: Signal::new(None),
            pane_drag: Signal::new(None),
            pane_drop: Signal::new(None),
            layout_wanted: Signal::new(None),
            resizing: Signal::new(None),
            layout_writes: Signal::new(super::panes_store::Writes::NotRead),
            filling: Signal::new(false),
            open_ms_read: Signal::new(false),
            opened_as: Signal::new((None, true)),
            layout_timer: Signal::new(None),

            editor_writing: Signal::new(false),
            workspace: Signal::new(None),
            bars: Signal::new(Default::default()),
            bar_turns: Signal::new(Default::default()),

            spell_menu: tools.spell_menu,

            find_open: Signal::new(false),
            find_query: Signal::new(String::new()),
            find_replace: Signal::new(String::new()),
            find_match_case: Signal::new(false),
            find_whole_word: Signal::new(false),
            find_book_scope: Signal::new(true),
            find_all_manuscripts: Signal::new(false),
            find_results: Signal::new(Vec::new()),
            find_current: Signal::new(None),
            find_debounce_timer_id: Signal::new(None),
            find_busy: Signal::new(None),
            find_confirm: Signal::new(false),

            bid_signal: Signal::new(book_id.to_string()),
            manuscript,

            read_only: Signal::new(true),
            load_failed: Signal::new(false),
            load_refused: Signal::new(false),
            load_slow: Signal::new(false),
            notes_failed: Signal::new(false),

            font_settings: tools.font_settings,
            font_status: tools.font_status,
            typography_of: tools.typography_of,
            history_of: tools.history_of,
            open_slot: tools.open_slot,

            beta_links: Signal::new(Vec::new()),
            beta_feedback: Signal::new(Vec::new()),
            show_beta_link_modal: Signal::new(false),
            new_link: LinkForm::new(),
            new_link_root: Signal::new(None),
            show_feedback_sidebar: tools.show_feedback_sidebar,

            reply_drafts: Signal::new(HashMap::new()),

            pending_feedback_scroll: Signal::new(None),

            editing_beta_link: Signal::new(None),
            edit_link: LinkForm::new(),
            beta_link_error: Signal::new(None),
            beta_list_error: Signal::new(None),
            beta_links_unknown: Signal::new(false),
            beta_copy: Signal::new(None),
            beta_copies: Signal::new(0),

            show_import_modal: Signal::new(false),
            import_preview: Signal::new(Vec::new()),
            import_filename: Signal::new(String::new()),
            import_loading: Signal::new(false),
            import_error: Signal::new(None),
            import_file: Signal::new(None),
            import_into: Signal::new(crate::binder_model::ImportInto::New),
            import_full_chapters: Signal::new(Vec::new()),

            show_export_modal: Signal::new(false),
            export_format: Signal::new("md"),
            export_selected: Signal::new(HashSet::new()),
            export_loading: Signal::new(false),
            export_error: Signal::new(None),
            export_saved: Signal::new(None),
            export_sending: Signal::new(false),
            export_run: Signal::new(0),

            sigil_active: tools.sigil_active,
            sigil_caret: tools.sigil_caret,
            sigil_rows: tools.sigil_rows,
            sigil_highlight: tools.sigil_highlight,
            sigil_doc: Signal::new(None),
            time_editing: tools.time_editing,
            time_draft: tools.time_draft,
            time_error: tools.time_error,
            calendar_name_draft: Signal::new(String::new()),
            calendar_rows: Signal::new(Vec::new()),
            calendar_row_ids: Signal::new(Vec::new()),
            calendar_status: Signal::new(None),
            span_rule_status: Signal::new(None),
            card: tools.card,
            notes_filter: Signal::new(super::notes_filter::Filter::default()),
            notes_selected: Signal::new(None),
            timeline_order: Signal::new(Default::default()),
            timeline_dragging: Signal::new(None),
            timeline_drop: Signal::new(None),
            timeline: super::panes::timeline::TimelineView::new(),
            connections: super::panes::connections::ConnectionsView::new(),
            timeline_unread: Signal::new(false),
            ribbon_dragging: Signal::new(None),
            ribbon_over: Signal::new(None),
            ghost_visible: Signal::new(false),
            ghost_pos: Signal::new((0.0, 0.0)),
            ghost_label: Signal::new(String::new()),
            ghost_color: Signal::new("teal".to_string()),

            history: tools.history,
            history_preview_commit: tools.history_preview_commit,
            history_preview_chapters: tools.history_preview_chapters,
            history_preview_content: tools.history_preview_content,
            history_diff: tools.history_diff,
            show_restore_confirm: Signal::new(None),
            restore_error: Signal::new(None),
            restore_busy: Signal::new(false),
            history_aside: tools.history_aside,

            binder_drag: Signal::new(None),
            binder_drop: Signal::new(None),
            binder_menu: Signal::new(None),
            binder_move_to: Signal::new(None),
            binder_toast: Signal::new(None),
            binder_toast_gen: Signal::new(0),
            binder_trash_open: Signal::new(false),
            binder_renaming: Signal::new(None),
            binder_rename_text: Signal::new(String::new()),
            binder_levels_text: tools.binder_levels_text,
            new_ms_open: Signal::new(false),
            new_ms_title: Signal::new(String::new()),
            new_ms_levels: Signal::new(String::new()),
            new_ms_from: Signal::new(None),
            new_ms_error: Signal::new(None),
            new_ms_pending: Signal::new(None),
            delete_ms: Signal::new(None),
            dup_ms: Signal::new(None),
            dup_title: Signal::new(String::new()),
            dup_phase: Signal::new(super::duplicate::DupPhase::Asking),
            dup_error: Signal::new(None),
            dup_id: Signal::new(String::new()),
            dup_source: Signal::new(String::new()),
            ms_filter: Signal::new(Default::default()),
            ms_filter_open: Signal::new(false),
            status_new_text: tools.status_new_text,
            status_error: tools.status_error,
            status_pending: tools.status_pending,
            ms_half: Signal::new(Default::default()),

            show_book_settings_modal: Signal::new(false),
            book_settings_error: Signal::new(None),
            edit_book_title: Signal::new(String::new()),
            edit_book_desc: Signal::new(String::new()),
            edit_book_cover: Signal::new(None),
        }
    }
}
