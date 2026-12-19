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

use crate::rinch_backend::EditorHandle;

use super::BookPane;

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
/// whether or not spellcheck is switched on — the switch lives in the plugin's
/// shared state (see `crate::spell::plugin`), so flipping it costs a repaint
/// rather than the author's undo stack.
pub(super) fn spellchecked_editor() -> EditorHandle {
    let handle = crate::rinch_backend::create_editor();
    crate::spell::plugin::register(&handle);
    // The find panel's highlighter, registered here for exactly the same reason
    // and at exactly the same moment: `add_plugin` rebuilds the editor state and
    // discards the undo history, so both plugins go on before there is any.
    // Distinct `PluginKey`s, so neither displaces the other, and a decoration
    // from each over the same word lands as one span carrying both classes.
    crate::find::plugin::register(&handle);
    // And the empty-editor prompt, for the same reason: its first non-empty text is what
    // installs it. Nothing shows until `book_page` gives it a text to show.
    handle.set_placeholder(CONTAINER_PLACEHOLDER);
    handle.set_placeholder("");
    handle
}

/// What a container's empty editor says: its body is optional, and comes before what it
/// contains.
pub(super) const CONTAINER_PLACEHOLDER: &str =
    "Text before what this contains: an epigraph, an introduction (optional)";

#[derive(Clone, Copy)]
pub(super) struct BookState {
    // ── Book / chapter editor state ─────────────────────────────
    pub active_pane: Signal<BookPane>,
    pub chapter_title: Signal<String>,
    pub save_status: Signal<&'static str>,
    pub editor_word_count: Signal<u64>,
    /// The chapter id whose content is currently loaded in the editor model. `None`
    /// during the fetch window of a chapter switch — save-on-leave / autosave only
    /// persist when this matches the target chapter, so a not-yet-loaded editor
    /// (still holding the previous chapter) can't overwrite the wrong chapter.
    pub loaded_chapter_id: Signal<Option<String>>,
    /// Has this surface been edited since the document was loaded?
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
    /// through the schedulers), cleared when a document loads and after a save lands.
    pub chapter_dirty: Signal<bool>,
    pub note_dirty: Signal<bool>,
    /// The note id whose content is currently loaded in the note editor model — the
    /// note-side twin of `loaded_chapter_id`, and needed for the same reason: one
    /// editor model is reused for every note, so save-on-leave must confirm the model
    /// holds the note it is about to write before writing it. Set by both note-open
    /// paths (`panes::notes`' card click and `panes::note_editor::open_note_by_id`),
    /// and cleared the moment a load is started so a flush landing mid-switch can't
    /// write the outgoing note's text under the incoming note's id.
    pub loaded_note_id: Signal<Option<String>>,
    pub auto_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,

    /// True while the author is actively typing in the chapter editor — sidebar,
    /// editor header/toolbar/"Notes here" row and feedback rail fade (and on
    /// desktop, the sidebar, chrome rows and feedback rail also collapse to zero
    /// width/height) while this is set. Set on `EditorHandle::on_change` (a real
    /// content edit — cross-platform, unlike guessing at DOM `keydown` on a
    /// surface that isn't `contenteditable`), but only when
    /// `store.chrome_fade_enabled` is on (the per-device off switch — see
    /// `crate::chrome_settings` — makes this a no-op); cleared on Escape or a
    /// pointer move into a reveal zone (`chrome_zone::in_reveal_zone`) — no idle
    /// timeout, and a move over the prose itself does not count, so the chrome
    /// stays collapsed for as long as the author keeps looking at the page.
    pub editor_writing: Signal<bool>,

    /// Model-first prose editors (rinch-editor-view), one per prose surface. Stored in
    /// Signals so the (Copy) save/switch closures can grab a clone via `.get()`.
    pub chapter_handle: Signal<EditorHandle>,
    pub note_handle: Signal<EditorHandle>,

    /// The spellcheck suggestion menu, when one is open. See [`SpellMenu`].
    pub spell_menu: Signal<Option<SpellMenu>>,

    // ── Find and replace (see `panes::find`) ─────────────────────
    /// Whether the find panel is on screen. It is a floating overlay rather than
    /// a pane, so this — not `active_pane` — is what mounts it.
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

    /// The inline chapter title's save timer.
    pub chapter_title_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    /// What was typed there and is not written yet (`flush::flush_chapter_title`).
    pub chapter_title_edit: Signal<Option<super::flush::TitleEdit>>,

    // ── Typography state ─────────────────────────────────────────
    pub font_settings: Signal<FontSettings>,
    /// What the last typography save came to (`panes::calendar::status_text`).
    pub font_status: Signal<Option<String>>,
    /// The manuscript the Typography pane was opened for (P9c): every change in it is
    /// written there, never to whichever is open by then (`None`: no binder).
    pub typography_of: Signal<Option<String>>,
    /// Which font slot's dropdown is currently open ("" = none). Shared across the
    /// six pickers so only one is open at a time.
    pub open_slot: Signal<&'static str>,

    // ── Beta reader state ────────────────────────────────────────
    pub beta_links: Signal<Vec<BetaReaderLink>>,
    pub beta_feedback: Signal<Vec<BetaFeedback>>,
    pub show_beta_link_modal: Signal<bool>,
    pub new_beta_reader_name: Signal<String>,
    pub new_beta_max_chapter: Signal<Option<i64>>,
    pub show_feedback_sidebar: Signal<bool>,

    /// Per-feedback author reply drafts, keyed by feedback id. The reply
    /// textareas are controlled off this map (`value:` + `oninput:`) so
    /// submitting reads state, not the DOM (the DOM read no-oped on native).
    pub reply_drafts: Signal<HashMap<String, String>>,

    /// Pending feedback scroll target: (selected_text, context_block)
    pub pending_feedback_scroll: Signal<Option<(String, String)>>,

    // Edit beta link signals
    pub editing_beta_link: Signal<Option<BetaReaderLink>>,
    pub edit_beta_reader_name: Signal<String>,
    pub edit_beta_max_chapter: Signal<Option<i64>>,
    /// Raw text of the "Max chapters" number inputs. Bound to the inputs with
    /// `value:` + `oninput:` and parsed on submit, so the value comes from state
    /// rather than a DOM read (which no-oped on native).
    pub new_beta_max_chapter_text: Signal<String>,
    pub edit_beta_max_chapter_text: Signal<String>,
    pub new_beta_pin_version: Signal<bool>,
    pub edit_beta_pinned: Signal<bool>,
    pub new_beta_username: Signal<String>,
    pub edit_beta_username: Signal<String>,
    pub beta_link_error: Signal<Option<String>>,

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

    // ── Notes state ───────────────────────────────────────────────
    pub note_save_status: Signal<&'static str>,
    pub note_save_timer_id: Signal<Option<rinch_core::TimeoutHandle>>,
    pub note_editor_title: Signal<String>,
    pub note_editor_color: Signal<Option<String>>,
    /// The title and colour the open note was given when it was loaded or last saved. A
    /// save writes each only if the author has changed it since: what the fields hold
    /// otherwise may be older than the note (it was renamed in the binder, or on another
    /// device), and writing it would put the old title back.
    pub note_heading_saved: Signal<(String, Option<String>)>,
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
    /// Where the calendar screen's back arrow goes: the note it was opened from, or the
    /// timeline.
    pub calendar_return: Signal<BookPane>,
    /// Where the note editor's back arrow goes: the timeline if the note was opened from
    /// there, else the manuscript.
    pub note_return: Signal<BookPane>,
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
    /// The holding-rail note being dragged onto the line.
    pub timeline_dragging: Signal<Option<String>>,
    /// Where on the plot a drag is hovering, as a fraction of its width — what a drop
    /// turns into a date. `None` off the plot.
    pub timeline_drop: Signal<Option<f32>>,
    /// Which timeline zones are on (card 6). The pane keeps at least one on.
    pub timeline_ribbon: Signal<bool>,
    pub timeline_lanes: Signal<bool>,
    /// The Manuscripts zone's "Show excluded and cut" (P8c, §3.3): off by default.
    pub timeline_unread: Signal<bool>,
    /// The timeline was opened from a scene's *When* chip: that scene and the chapter
    /// editor's scroll place, for the timeline's "Back to …" (P8c).
    pub timeline_back: Signal<Option<(String, f64)>>,
    /// A scene opened from the timeline or a note's rail (P8c): the scene, and where the
    /// chapter editor's back arrow returns while that scene is the one shown.
    pub scene_return: Signal<Option<(String, BookPane)>>,
    /// The timeline's place when a tick opened a scene (its page's scroll, and the
    /// drawing's sideways scroll), restored by Back.
    pub timeline_scroll: Signal<Option<(f64, f64)>>,
    /// The ribbon bar being dragged by its handle, to nest it or take it out.
    pub ribbon_dragging: Signal<Option<String>>,
    /// What that drag is over: `Some(Some(id))` a bar, `Some(None)` the empty ribbon.
    pub ribbon_over: Signal<Option<Option<String>>>,
    /// Why the last drop was refused, shown until the next drag starts.
    pub ribbon_refusal: Signal<Option<String>>,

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
    /// The timeline's open "+N" list (P8d): the key of the target it belongs to.
    pub timeline_more: Signal<Option<String>>,

    // ── Book settings modal ──────────────────────────────────────
    pub show_book_settings_modal: Signal<bool>,
    pub edit_book_title: Signal<String>,
    pub edit_book_desc: Signal<String>,
    pub edit_book_cover: Signal<Option<String>>,
}

impl BookState {
    /// Show `title` and `color` as the open note's, as it holds them now.
    pub fn show_note_heading(&self, title: String, color: Option<String>) {
        self.note_editor_title.set(title.clone());
        self.note_editor_color.set(color.clone());
        self.note_heading_saved.set((title, color));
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
    /// * `is_alive` catches *scope disposal*, exactly that case. `active_pane` is the
    ///   canary: every signal here belongs to the same scope, so if it is gone they all
    ///   are.
    pub fn live(&self) -> bool {
        crate::open_page::is_current(self.page) && self.active_pane.is_alive()
    }

    /// The state of `book_id`'s page, opened as `page` ([`crate::open_page::begin`]).
    pub fn new(book_id: &str, page: u64) -> Self {
        Self {
            page,
            active_pane: Signal::new(BookPane::Chapters),
            chapter_title: Signal::new(String::new()),
            save_status: Signal::new("saved"),
            editor_word_count: Signal::new(0),
            loaded_chapter_id: Signal::new(None),
            chapter_dirty: Signal::new(false),
            note_dirty: Signal::new(false),
            loaded_note_id: Signal::new(None),
            auto_save_timer_id: Signal::new(None),

            editor_writing: Signal::new(false),

            chapter_handle: Signal::new(spellchecked_editor()),
            note_handle: Signal::new(spellchecked_editor()),

            spell_menu: Signal::new(None),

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
            manuscript: Signal::new(None),

            read_only: Signal::new(true),
            load_failed: Signal::new(false),
            load_refused: Signal::new(false),
            load_slow: Signal::new(false),
            notes_failed: Signal::new(false),

            chapter_title_save_timer_id: Signal::new(None),
            chapter_title_edit: Signal::new(None),

            font_settings: Signal::new(FontSettings::default()),
            font_status: Signal::new(None),
            typography_of: Signal::new(None),
            open_slot: Signal::new(""),

            beta_links: Signal::new(Vec::new()),
            beta_feedback: Signal::new(Vec::new()),
            show_beta_link_modal: Signal::new(false),
            new_beta_reader_name: Signal::new(String::new()),
            new_beta_max_chapter: Signal::new(None),
            show_feedback_sidebar: Signal::new(false),

            reply_drafts: Signal::new(HashMap::new()),

            pending_feedback_scroll: Signal::new(None),

            editing_beta_link: Signal::new(None),
            edit_beta_reader_name: Signal::new(String::new()),
            edit_beta_max_chapter: Signal::new(None),
            new_beta_max_chapter_text: Signal::new(String::new()),
            edit_beta_max_chapter_text: Signal::new(String::new()),
            new_beta_pin_version: Signal::new(false),
            edit_beta_pinned: Signal::new(false),
            new_beta_username: Signal::new(String::new()),
            edit_beta_username: Signal::new(String::new()),
            beta_link_error: Signal::new(None),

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

            note_save_status: Signal::new("saved"),
            note_save_timer_id: Signal::new(None),
            note_editor_title: Signal::new(String::new()),
            note_editor_color: Signal::new(None),
            note_heading_saved: Signal::new((String::new(), None)),
            sigil_active: Signal::new(None),
            sigil_caret: Signal::new(None),
            sigil_rows: Signal::new(Vec::new()),
            sigil_highlight: Signal::new(0),
            sigil_doc: Signal::new(None),
            time_editing: Signal::new(None),
            time_draft: Signal::new(String::new()),
            time_error: Signal::new(None),
            calendar_name_draft: Signal::new(String::new()),
            calendar_rows: Signal::new(Vec::new()),
            calendar_row_ids: Signal::new(Vec::new()),
            calendar_status: Signal::new(None),
            span_rule_status: Signal::new(None),
            calendar_return: Signal::new(BookPane::Timeline),
            note_return: Signal::new(BookPane::Chapters),
            card: super::scene_card::CardState::new(),
            notes_filter: Signal::new(super::notes_filter::Filter::default()),
            notes_selected: Signal::new(None),
            timeline_order: Signal::new(Default::default()),
            timeline_dragging: Signal::new(None),
            timeline_drop: Signal::new(None),
            timeline_ribbon: Signal::new(true),
            timeline_lanes: Signal::new(true),
            timeline_unread: Signal::new(false),
            timeline_back: Signal::new(None),
            scene_return: Signal::new(None),
            timeline_scroll: Signal::new(None),
            ribbon_dragging: Signal::new(None),
            ribbon_over: Signal::new(None),
            ribbon_refusal: Signal::new(None),
            ghost_visible: Signal::new(false),
            ghost_pos: Signal::new((0.0, 0.0)),
            ghost_label: Signal::new(String::new()),
            ghost_color: Signal::new("teal".to_string()),

            history: super::panes::history::HistoryLists::new(),
            history_preview_commit: Signal::new(None),
            history_preview_chapters: Signal::new(Vec::new()),
            history_preview_content: Signal::new(None),
            history_diff: Signal::new(None),
            show_restore_confirm: Signal::new(None),
            restore_error: Signal::new(None),
            restore_busy: Signal::new(false),
            history_aside: Signal::new(None),

            binder_drag: Signal::new(None),
            binder_drop: Signal::new(None),
            binder_menu: Signal::new(None),
            binder_move_to: Signal::new(None),
            binder_toast: Signal::new(None),
            binder_toast_gen: Signal::new(0),
            binder_trash_open: Signal::new(false),
            binder_renaming: Signal::new(None),
            binder_rename_text: Signal::new(String::new()),
            binder_levels_text: Signal::new(String::new()),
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
            status_new_text: Signal::new(String::new()),
            status_error: Signal::new(None),
            status_pending: Signal::new(None),
            timeline_more: Signal::new(None),

            show_book_settings_modal: Signal::new(false),
            edit_book_title: Signal::new(String::new()),
            edit_book_desc: Signal::new(String::new()),
            edit_book_cover: Signal::new(None),
        }
    }
}
