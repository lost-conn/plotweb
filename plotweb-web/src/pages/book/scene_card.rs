//! The scene card in the manuscript editor (phase P, P8b; `docs/phase-p8-scene-card.md`
//! §1.1, §1.3), in its header at the right of the title: a row of chips (POV, Where, When,
//! one With per cast member, the status pill, Words, **+ With**) and under them the
//! synopsis, on one line until it is pressed. In a pane without the room it is under the
//! title, and what gives way is `scene_card_model::header_place`'s. On a phone (≤768px, CSS
//! only) and in a short stacked pane it folds to one line, and a tap opens it whole as a
//! sheet. The sheet and the pickers are drawn outside the header, which can be collapsed
//! ([`in_use`]).
//!
//! A chip's **value** opens what it names (the POV note: Back returns to the scene at
//! the same scroll place, [`go_back`]); its **▾** opens a picker (any note without a
//! card of its own, entities first, with search and "New note: …"; the status list;
//! the time field). An empty field is a dim **+** chip.
//!
//! Every write is `crate::local_project::set_card` (one `card::set` in one native
//! change on this device's copy, through `local_book::edit_native`; a refusal rolls
//! back and shows the structure notice there) with a patch from
//! `crate::scene_card_model`, which names only what changed: nothing is written when
//! a pick, a status, a time or a synopsis says what the card already holds. Opening a
//! node writes nothing. The card is drawn only for a book with its binder on
//! (`state.read_only` is false); a book that can only be read here shows none.
//!
//! Built as its own component, handed the open node only through what the focused pane
//! shows, so the merged editor can take it over. Since P10b (`docs/phase-p10-panes.md`)
//! each pane has one editor surface in scene or note mode; the card's state stays one per
//! page and acts on the focused pane (one pane is drawn until P10c).

use rinch::prelude::*;

use crate::scene_card_model::{self as model, CardView, Field, Named};
use crate::store::AppStore;

use super::state::BookState;
use super::BookPane;

/// After how long without typing the synopsis is saved (the note title's debounce).
const SYNOPSIS_PAUSE_MS: u32 = 800;

/// How many notes a picker lists at once (the search narrows the rest).
const PICKER_ROWS: usize = 60;

/// The card's own state, part of [`BookState`].
#[derive(Clone, Copy)]
pub struct CardState {
    /// The synopsis being typed: the node it is for, and the text.
    synopsis: Signal<Option<(String, String)>>,
    /// What the synopsis said when the field was opened (Escape puts it back).
    synopsis_was: Signal<Option<String>>,
    /// What this field session last wrote (`None`: nothing yet). Escape puts `was` back
    /// only over exactly this.
    synopsis_saved: Signal<Option<Option<String>>>,
    synopsis_timer: Signal<Option<rinch_core::TimeoutHandle>>,
    /// The open picker: the node and which part of its card.
    picker: Signal<Option<(String, Field)>>,
    query: Signal<String>,
    when_draft: Signal<String>,
    /// The *When* as the picker opened with it: Set on it unchanged writes nothing.
    when_initial: Signal<String>,
    when_error: Signal<Option<String>>,
    /// The phone's bottom sheet is open.
    sheet: Signal<bool>,
    /// Where Back goes after a chip opened a note: the scene, and its scroll place.
    back: Signal<Option<(String, f64)>>,
}

/// Whether a picker or the sheet of the card in `state`'s pane is open: drawn outside the
/// header they were opened from, which must not go meanwhile (`bars`).
pub(super) fn in_use(state: BookState, store: AppStore) -> bool {
    picker_now(state, store).is_some() || (state.card.sheet.get() && card_now(state, store).is_some())
}

impl CardState {
    pub fn new() -> Self {
        CardState {
            synopsis: Signal::new(None),
            synopsis_was: Signal::new(None),
            synopsis_saved: Signal::new(None),
            synopsis_timer: Signal::new(None),
            picker: Signal::new(None),
            query: Signal::new(String::new()),
            when_draft: Signal::new(String::new()),
            when_initial: Signal::new(String::new()),
            when_error: Signal::new(None),
            sheet: Signal::new(false),
            back: Signal::new(None),
        }
    }
}

/// The first element matching `selector` in the pane `state` speaks for: the card, its
/// sheet and its picker are on the page once per pane showing a scene.
fn in_pane(state: BookState, selector: &str) -> Option<NodeHandle> {
    state.here().find(selector)
}

fn editor_scroller(state: BookState) -> Option<NodeHandle> {
    in_pane(state, ".editor-scroll")
}

fn bid(state: BookState) -> String {
    state.bid_signal.get()
}

/// The node the chapter editor shows, if it has a card here (a binder book only).
fn open_id(state: BookState) -> Option<String> {
    match state.here().view.get() {
        BookPane::Editor(id) if !state.read_only.get() => Some(id),
        _ => None,
    }
}

/// The open node's card, as the binder view holds it (redrawn when it changes).
fn card_now(state: BookState, store: AppStore) -> Option<CardView> {
    let id = open_id(state)?;
    store.binder.with(|b| b.as_ref().filter(|v| v.book_id == bid(state)).and_then(|v| model::view(v, &id)))
}

fn data_of(state: BookState, store: AppStore, id: &str) -> Option<model::CardData> {
    store.binder.with(|b| {
        b.as_ref().filter(|v| v.book_id == bid(state)).and_then(|v| v.cards.get(id).cloned())
    })
}

/// What a scene's *When* may be placed against: the notes, then the scenes by title
/// (§2.3: "after *Dawn at the marker stones*"; P8c), which a name both share does not
/// reach ([`super::time_entry::parse_entry_in`]).
fn when_targets(state: BookState, store: AppStore) -> (Vec<plotweb_common::Note>, Vec<plotweb_common::Note>) {
    let notes = store.notes.get();
    let scenes = super::scene_nav::scene_targets(state, store, &notes);
    (notes, scenes)
}

/// The *When* as the time field writes it ("" when there is none), naming a scene it is
/// placed against by its title too.
fn when_text(state: BookState, store: AppStore, data: &model::CardData) -> String {
    let (notes, scenes) = when_targets(state, store);
    let text = super::time_entry::format_entry_in(
        data.span.as_ref(),
        data.relative.as_ref(),
        &super::panes::calendar::book_calendar(store),
        &notes,
        &scenes,
    );
    match &data.relative {
        Some(rel) if !notes.iter().chain(&scenes).any(|n| n.id == rel.note_id) => {
            let named = store.binder.with(|b| b.as_ref().and_then(|v| v.named.get(&rel.note_id).cloned()));
            match named {
                Some(Named::Live(t)) | Some(Named::Trashed(t)) => text.replace("another note", &t),
                _ => text,
            }
        }
        _ => text,
    }
}

/// Write `patch` to node `id`'s card, if there is anything to write.
fn write(state: BookState, id: &str, patch: Option<plotweb_crdt::project::card::CardPatch>) {
    if let Some(patch) = patch {
        crate::local_project::set_card(&bid(state), id, patch);
    }
}

// ── The synopsis ─────────────────────────────────────────────────────────────

fn start_synopsis(state: BookState, id: &str, text: &str) {
    state.card.synopsis_was.set(Some(text.to_string()));
    state.card.synopsis_saved.set(None);
    state.card.synopsis.set(Some((id.to_string(), text.to_string())));
}

/// A key that presses what has the keyboard (`role="button"`): Enter or Space.
fn presses(e: &rinch::prelude::KeyEventData) -> bool {
    e.key == "Enter" || e.is_space()
}

/// Give the keyboard back to the synopsis line once the field has closed (Enter,
/// Escape): the one in the sheet while the sheet is open, else the card's.
fn focus_synopsis_line(state: BookState) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if !state.live() {
                return;
            }
            let id = if state.card.sheet.get() { ".sc-syn[data-syn=sheet]" } else { ".sc-syn[data-syn=card]" };
            if let Some(el) = in_pane(state, id) {
                el.focus();
            }
        })
    });
}

fn cancel_timer(state: BookState) {
    if let Some(h) = state.card.synopsis_timer.get() {
        rinch_core::clear_timeout(h);
        state.card.synopsis_timer.set(None);
    }
}

/// Save the synopsis being typed, if it differs from the card's (the field stays open).
/// A text over the limit keeps its first 2,000 characters, and says so (the browser's
/// `maxlength` stops typing there; the desktop app's field does not).
fn save_synopsis(state: BookState, store: AppStore) {
    cancel_timer(state);
    let Some((id, text)) = state.card.synopsis.get() else { return };
    let (text, cut) = model::cap_synopsis(&text);
    if cut {
        state.card.synopsis.set(Some((id.clone(), text.clone())));
        crate::local_book::notice(model::SYNOPSIS_CUT_NOTICE);
    }
    if let Some(data) = data_of(state, store, &id).filter(|d| d.live) {
        let patch = model::synopsis_patch(&data, &text);
        if let Some(wrote) = patch.as_ref().and_then(|p| p.synopsis.clone()) {
            state.card.synopsis_saved.set(Some(wrote));
        }
        write(state, &id, patch);
    }
}

/// The page is being hidden or left (`flush::flush_on_hide`): save what is typed, and
/// keep the field open for when the author comes back.
pub(super) fn save_synopsis_now(state: BookState, store: AppStore) {
    if state.card.synopsis.get().is_some() {
        save_synopsis(state, store);
    }
}

/// Escape: close the field and put back what the synopsis said when it was opened,
/// undoing a save made by a pause in this edit, but only while the card still holds
/// what this edit wrote and shows no conflict ([`model::escape_patch`]): a text another
/// device wrote meanwhile is never overwritten.
fn cancel_synopsis(state: BookState, store: AppStore) {
    cancel_timer(state);
    let Some((id, _)) = state.card.synopsis.get() else { return };
    state.card.synopsis.set(None);
    let was = state.card.synopsis_was.get().unwrap_or_default();
    let saved = state.card.synopsis_saved.get();
    if let Some(data) = data_of(state, store, &id).filter(|d| d.live) {
        write(state, &id, model::escape_patch(&data, &was, saved.as_ref()));
    }
}

/// Keep `text` as the synopsis (a conflict between two devices' texts). The field is
/// closed first, unsaved: left open, its blur, Enter or pause would write its own text
/// back over the one kept.
fn keep_text(state: BookState, store: AppStore, id: &str, text: &str) {
    cancel_timer(state);
    state.card.synopsis.set(None);
    if data_of(state, store, id).is_some_and(|d| d.live) && card_now(state, store).is_some_and(|c| c.editable && c.id == id) {
        write(state, id, Some(model::keep_synopsis(text)));
    }
}

/// Every exit from the editor (`flush::flush_surface`), a blur and Enter: save the
/// synopsis being typed and close the field.
pub(super) fn flush_synopsis(state: BookState, store: AppStore) {
    if state.card.synopsis.get().is_none() {
        return;
    }
    save_synopsis(state, store);
    state.card.synopsis.set(None);
}

fn typed(state: BookState, store: AppStore, text: String) {
    let Some((id, _)) = state.card.synopsis.get() else { return };
    super::stage::author_typed(state, store, state.here());
    state.card.synopsis.set(Some((id, text)));
    cancel_timer(state);
    let handle = rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(SYNOPSIS_PAUSE_MS, move || {
            if !state.live() {
                return;
            }
            state.card.synopsis_timer.set(None);
            let Some((id, _)) = state.card.synopsis.get() else { return };
            if data_of(state, store, &id).is_some_and(|d| model::pause_saves(&d)) {
                save_synopsis(state, store);
            }
        })
    });
    state.card.synopsis_timer.set(Some(handle));
}

/// The synopsis field, focused once it is in the document (Enter or a click away saves,
/// Shift+Enter is a new line, Escape closes it and puts back what the synopsis said
/// when it was opened).
fn synopsis_field(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    // As tall as what it opens with: typing in it moves nothing.
    let text = untracked(|| state.card.synopsis.get()).map(|(_, t)| t).unwrap_or_default();
    let shown = [".sc-sheet .sc-chips", ".scene-card .sc-chips"];
    let width = shown.iter().find_map(|at| in_pane(state, at)?.bounding_rect().filter(|r| r.width > 0.0));
    let rows = model::field_rows(&text, width.map_or(0.0, |r| r.width));
    let field = rsx! {
        textarea {
            class: "sc-syn-input",
            rows: rows.to_string(),
            maxlength: "2000",
            placeholder: "A line or two: what happens here",
            value: {move || state.card.synopsis.get().map(|(_, t)| t).unwrap_or_default()},
            oninput: move |v: String| typed(state, store, v),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" && !e.shift {
                    flush_synopsis(state, store);
                    focus_synopsis_line(state);
                    return true;
                }
                if e.key == "Escape" {
                    cancel_synopsis(state, store);
                    focus_synopsis_line(state);
                    return true;
                }
                false
            },
            onblur: move || flush_synopsis(state, store),
        }
    };
    // Focused at once if it can be (keys typed in the same instant land in it), and
    // again once it is surely in the document.
    field.focus();
    let target = field.clone();
    rinch_core::set_timeout(0, move || target.focus());
    field
}

// ── Opening what a chip names, and Back ──────────────────────────────────────

/// A chip's value: open the note it names. Back ([`go_back`]) returns to this scene at
/// the same scroll place.
fn open_note(state: BookState, store: AppStore, scene: &str, note: &str) {
    flush_synopsis(state, store);
    let top = editor_scroller(state).map_or(0.0, |s| super::columns::place_of(&s));
    state.card.sheet.set(false);
    state.card.picker.set(None);
    state.card.back.set(Some((scene.to_string(), top)));
    state.here().note_return.set(BookPane::Editor(scene.to_string()));
    super::panes::note_editor::open_note_by_id(state, store, note.to_string());
}

/// The note editor's back arrow: where it came from. A scene a card chip left is shown
/// again at the scroll place it was left at (reopened first if the editor has since
/// loaded something else).
pub(super) fn go_back(state: BookState, store: AppStore) {
    let pane = state.here();
    let to = pane.note_return.get();
    let back = state.card.back.get();
    state.card.back.set(None);
    match (to, back) {
        (BookPane::Editor(scene), Some((left, top))) if left == scene => {
            pane.note_return.set(BookPane::Chapters);
            return_to_scene(state, store, &scene, top);
        }
        // `show_in` opens a scene the pane's editor no longer holds (it held the note
        // since: one editor per pane, P10b), and only shows anything else.
        (to, _) => {
            super::surface::show_in(state, store, pane, to);
        }
    }
}

/// Show scene `scene` again at scroll place `top` (reopened first if the editor has
/// since loaded something else): Back from a chip's note, and the timeline's "Back to …"
/// (P8c).
pub(super) fn return_to_scene(state: BookState, store: AppStore, scene: &str, top: f64) {
    let pane = state.here();
    if pane.loaded.get().as_deref() == Some(scene) && pane.mode.get() == super::surface::Mode::Scene {
        super::open_ms::follow(state, store, scene);
        super::surface::set_view(state, store, pane, BookPane::Editor(scene.to_string()));
    } else {
        // The pane's one editor held the note since (P10b): the scene is opened again.
        super::panes::chapters::do_switch_chapter(state, store, pane, scene);
    }
    // Once laid out, and again once a reopened chapter has its text (checked until it
    // has: the scene may have to be fetched again).
    scroll_once_loaded(state, pane, scene.to_string(), top, 0);
}

/// Put the scene's scroll place back: now, and again once `pane` holds `scene` (tried for
/// about two seconds).
fn scroll_once_loaded(state: BookState, pane: super::state::PaneState, scene: String, top: f64, attempt: u32) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(if attempt == 0 { 0 } else { 50 }, move || {
            if !state.live() {
                return;
            }
            if let Some(s) = editor_scroller(state) {
                super::columns::go_to_place(&s, top);
            }
            let loaded = pane.loaded.get().as_deref() == Some(scene.as_str());
            if loaded {
                // Once more after the text is laid out.
                rinch_core::reactive::unowned(|| {
                    rinch_core::set_timeout(100, move || {
                        if state.live()
                            && let Some(s) = editor_scroller(state)
                        {
                            super::columns::go_to_place(&s, top);
                        }
                    })
                });
            } else if attempt < 40 {
                scroll_once_loaded(state, pane, scene, top, attempt + 1);
            }
        })
    });
}

/// Give the keyboard back to the *When* chip once the scene shows again (the timeline's
/// "Back to …", P8c): its value on the desktop card, or the phone's fold line, which
/// holds it. Both are tried, the fold line first: the one the screen hides takes no
/// focus in a browser.
pub(super) fn focus_when(state: BookState, store: AppStore) {
    super::scene_nav::focus_once_drawn(state, move || {
        // Away with its header: to the text.
        if super::bars::collapsed(state, store, crate::chrome_settings::Bar::Header) {
            super::stage::keyboard_to(state, state.here().id, true);
            return true;
        }
        let mut found = false;
        for selector in [".sc-fold", ".scene-card .sc-full .sc-chip[data-field=when] [tabindex=\"0\"]"] {
            if let Some(el) = in_pane(state, selector) {
                el.focus();
                found = true;
            }
        }
        found
    });
}

/// A dated *When* chip's value: the timeline, at this scene's tick (§1.1, §3.1).
fn open_when(state: BookState, store: AppStore) {
    let Some(scene) = open_id(state) else { return };
    flush_synopsis(state, store);
    state.card.sheet.set(false);
    state.card.picker.set(None);
    let top = editor_scroller(state).map_or(0.0, |s| super::columns::place_of(&s));
    super::scene_nav::open_timeline_at(state, store, &scene, top);
}

// ── Pickers ──────────────────────────────────────────────────────────────────

pub(super) fn open_picker(state: BookState, store: AppStore, id: &str, field: Field) {
    flush_synopsis(state, store);
    state.card.query.set(String::new());
    state.card.when_error.set(None);
    if field == Field::When {
        let text = data_of(state, store, id).map(|d| when_text(state, store, &d)).unwrap_or_default();
        state.card.when_initial.set(text.clone());
        state.card.when_draft.set(text);
    }
    state.card.picker.set(Some((id.to_string(), field)));
    // The keyboard goes to the picker: its field, or (the status list) its first row.
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if !state.live() {
                return;
            }
            let picker = in_pane(state, ".sc-picker");
            if let Some(el) = picker.and_then(|p| p.query_selector("input").or_else(|| p.query_selector(".sc-opt"))) {
                el.focus();
            }
        })
    });
}

/// Close the picker and give the keyboard back to the chip that opened it.
fn close_picker(state: BookState) {
    let field = state.card.picker.get().map(|(_, f)| f);
    state.card.picker.set(None);
    if let Some(field) = field {
        focus_in_card(state, opener(&field));
    }
}

/// Where the keyboard goes back to when a picker for `field` closes, best first: the
/// chip it was opened from (a cast member's ▾, or + With), else the field's first stop
/// (a member taken off has no chip any more: + With).
fn opener(field: &Field) -> Vec<String> {
    let first = |name: &str| format!(".sc-chip[data-field={name}] [tabindex=\"0\"]");
    match field {
        Field::Pov => vec![first("pov")],
        Field::Setting => vec![first("setting")],
        Field::Cast(Some(member)) => {
            vec![format!(".sc-chip[data-key=\"cast:{member}\"] .sc-edit"), ".sc-chip[data-key=\"cast:+\"] .sc-add".into()]
        }
        Field::Cast(None) => vec![".sc-chip[data-key=\"cast:+\"] .sc-add".into()],
        Field::Status => vec![first("status")],
        Field::When => vec![first("when")],
    }
}

/// Once drawn, give the keyboard to the first stop matching one of `selectors` (tried in
/// order) in the card being seen: in the sheet while it is open, else in the editor's
/// card.
fn focus_in_card(state: BookState, selectors: Vec<String>) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if !state.live() {
                return;
            }
            let scope = if state.card.sheet.get() { ".sc-sheet" } else { ".scene-card" };
            let el = in_pane(state, scope).and_then(|scope| selectors.iter().find_map(|sel| scope.query_selector(sel)));
            // The picker can be opened from elsewhere (`follow`) over a card that is folded, or
            // away with its header.
            match el.filter(|el| el.is_rendered()).or_else(|| in_pane(state, ".sc-fold").filter(|el| el.is_rendered())) {
                Some(el) => el.focus(),
                None => super::stage::keyboard_to(state, state.here().id, true),
            }
        })
    });
}

/// Once drawn, give the keyboard to the element `#id` (the fold line, after its sheet).
fn focus_id(state: BookState, id: &'static str) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if !state.live() {
                return;
            }
            if let Some(el) = in_pane(state, id) {
                el.focus();
            }
        })
    });
}

/// The open picker, while its node is still the one on screen and can be edited.
fn picker_now(state: BookState, store: AppStore) -> Option<(String, Field, model::CardData)> {
    let (id, field) = state.card.picker.get()?;
    if open_id(state).as_deref() != Some(id.as_str()) {
        return None;
    }
    let data = data_of(state, store, &id).filter(|d| d.live)?;
    Some((id, field, data))
}

fn pick(state: BookState, store: AppStore, note: &str) {
    let Some((id, field, data)) = picker_now(state, store) else { return };
    close_picker(state);
    write(state, &id, model::pick_patch(&data, &field, note));
}

fn pick_new(state: BookState, store: AppStore, title: &str) {
    let Some((id, field, _)) = picker_now(state, store) else { return };
    close_picker(state);
    crate::local_project::set_card_to_new_note(&bid(state), &id, &field, title);
}

fn remove(state: BookState, store: AppStore) {
    let Some((id, field, data)) = picker_now(state, store) else { return };
    close_picker(state);
    write(state, &id, model::remove_patch(&data, &field));
}

fn set_status(state: BookState, store: AppStore, key: Option<String>) {
    let Some((id, _, data)) = picker_now(state, store) else { return };
    close_picker(state);
    write(state, &id, model::status_patch(&data, key.as_deref()));
}

fn commit_when(state: BookState, store: AppStore) {
    let Some((id, _, data)) = picker_now(state, store) else { return };
    // Set on the time as the picker showed it: nothing changed, nothing written (its
    // text, read back, need not give exactly what the card holds).
    if state.card.when_draft.get() == state.card.when_initial.get() {
        close_picker(state);
        return;
    }
    let cal = super::panes::calendar::book_calendar(store);
    let (notes, scenes) = when_targets(state, store);
    match super::time_entry::parse_entry_in(&state.card.when_draft.get(), &cal, &notes, &scenes, &id) {
        Ok(entry) => {
            close_picker(state);
            write(state, &id, model::when_patch(&data, entry.span, entry.relative));
        }
        Err(e) => state.card.when_error.set(Some(e)),
    }
}

fn when_preview(state: BookState, store: AppStore) -> (bool, String) {
    if let Some(e) = state.card.when_error.get() {
        return (true, e);
    }
    let cal = super::panes::calendar::book_calendar(store);
    let self_id = state.card.picker.get().map(|(id, _)| id).unwrap_or_default();
    let (notes, scenes) = when_targets(state, store);
    match super::time_entry::parse_entry_in(&state.card.when_draft.get(), &cal, &notes, &scenes, &self_id) {
        Ok(entry) => (false, super::time_entry::describe(&entry, &cal)),
        Err(e) => (true, e),
    }
}

/// The note the open picker's field names now, and what it is (for Restore).
fn picker_target(state: BookState, store: AppStore) -> Option<(String, Named)> {
    let (_, field, data) = picker_now(state, store)?;
    let target = field.current(&data)?.clone();
    let named = store.binder.with(|b| b.as_ref().and_then(|v| v.named.get(&target).cloned()))?;
    Some((target, named))
}

/// One row of a picker's list, flattened for the loop.
#[derive(Clone, Debug, PartialEq)]
struct PickRow {
    key: String,
    label: String,
    class: String,
    what: PickWhat,
}

#[derive(Clone, Debug, PartialEq)]
enum PickWhat {
    Note(String),
    New(String),
    Status(Option<String>),
}

fn pick_rows(state: BookState, store: AppStore) -> Vec<PickRow> {
    let Some((id, field, data)) = picker_now(state, store) else { return Vec::new() };
    match field {
        Field::Status => {
            let statuses = store.binder.with(|b| b.as_ref().map(|v| v.statuses.clone())).unwrap_or_default();
            let mut rows: Vec<PickRow> = statuses
                .iter()
                .map(|s| {
                    let tone = model::status_view(&statuses, &s.key).tone;
                    let on = data.status.as_deref() == Some(s.key.as_str());
                    PickRow {
                        key: s.key.clone(),
                        label: s.label.clone(),
                        class: format!("sc-opt sc-status {}{}", tone.class(), if on { " on" } else { "" }),
                        what: PickWhat::Status(Some(s.key.clone())),
                    }
                })
                .collect();
            rows.push(PickRow {
                key: "~none".into(),
                label: "No status".into(),
                class: format!("sc-opt sc-status{}", if data.status.is_none() { " on" } else { "" }),
                what: PickWhat::Status(None),
            });
            rows
        }
        Field::When => Vec::new(),
        field => {
            let query = state.card.query.get();
            let current = field.current(&data).cloned();
            let found = crate::local_book::with_open_project(&bid(state), |p| {
                model::candidates(&p.tree(), &id, &query)
            })
            .unwrap_or_default();
            let new = model::offers_new(&query, &found);
            let mut rows: Vec<PickRow> = found
                .into_iter()
                .take(PICKER_ROWS)
                .map(|c| PickRow {
                    key: c.id.clone(),
                    class: format!(
                        "sc-opt{}{}",
                        if c.entity { " entity" } else { "" },
                        if current.as_deref() == Some(c.id.as_str()) { " on" } else { "" }
                    ),
                    label: if c.title.is_empty() { "Untitled".into() } else { c.title },
                    what: PickWhat::Note(c.id),
                })
                .collect();
            if let Some(name) = new {
                rows.push(PickRow {
                    key: "~new".into(),
                    label: format!("New note: {name}"),
                    class: "sc-opt new".into(),
                    what: PickWhat::New(name),
                });
            }
            rows
        }
    }
}

/// One row of a picker's list: a keyboard stop, chosen by click, Enter or Space.
fn render_pick_row(__scope: &mut RenderScope, state: BookState, store: AppStore, row: PickRow) -> NodeHandle {
    let class = row.class.clone();
    let label = row.label.clone();
    let aria = row.label.clone();
    let (w1, w2) = (row.what.clone(), row.what.clone());
    rsx! {
        div {
            class: {class.clone()},
            tabindex: "0",
            role: "button",
            aria-label: {aria.clone()},
            onclick: move || choose(state, store, w1.clone()),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if presses(e) {
                    choose(state, store, w2.clone());
                    return true;
                }
                false
            },
            {label.clone()}
        }
    }
}

/// A picker row chosen, by click or key.
fn choose(state: BookState, store: AppStore, what: PickWhat) {
    match what {
        PickWhat::Note(n) => pick(state, store, &n),
        PickWhat::New(t) => pick_new(state, store, &t),
        PickWhat::Status(k) => set_status(state, store, k),
    }
}

/// The picker's Restore: the trashed note its field names comes back.
fn restore_target(state: BookState, store: AppStore) {
    if let Some((target, _)) = picker_target(state, store) {
        close_picker(state);
        crate::local_project::binder_restore(&bid(state), &target);
    }
}

fn picker_title(state: BookState) -> String {
    match state.card.picker.get().map(|(_, f)| f) {
        Some(Field::Cast(None)) => "Add to the cast".into(),
        Some(f) => f.label().to_string(),
        None => String::new(),
    }
}

/// The picker: a centred dialog on a desktop, a full-height sheet on a phone (CSS).
pub(super) fn render_picker(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let shown = move || picker_now(state, store).is_some();
    let is_when = move || matches!(state.card.picker.get(), Some((_, Field::When)));
    let is_status = move || matches!(state.card.picker.get(), Some((_, Field::Status)));
    let can_remove = move || {
        picker_now(state, store).is_some_and(|(_, field, data)| model::remove_patch(&data, &field).is_some())
    };
    rsx! {
        Fragment {
            div {
                class: "sc-picker-backdrop",
                style: {move || if shown() { "" } else { "display:none;" }},
                onclick: move || close_picker(state),
            }
            div {
                class: "sc-picker",
                role: "dialog",
                aria-modal: "true",
                aria-label: {move || picker_title(state)},
                data-trap-focus: {move || if shown() { "true" } else { "false" }},
                style: {move || if shown() { "" } else { "display:none;" }},
                onkeydown: move |e: &rinch::prelude::KeyEventData| {
                    if e.key == "Escape" {
                        close_picker(state);
                        return true;
                    }
                    false
                },
                div { class: "sc-picker-head",
                    span { {move || picker_title(state)} }
                    span {
                        class: "sc-picker-x",
                        tabindex: "0",
                        role: "button",
                        aria-label: "Close",
                        onclick: move || close_picker(state),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if presses(e) {
                                close_picker(state);
                                return true;
                            }
                            false
                        },
                        "\u{2715}"
                    }
                }
                if picker_target(state, store).is_some_and(|(_, n)| matches!(n, Named::Trashed(_))) {
                    div { class: "sc-picker-gone",
                        span {
                            {move || match picker_target(state, store) {
                                Some((_, Named::Trashed(t))) => format!("\u{201c}{}\u{201d} is in the trash. ", if t.is_empty() { "Untitled".to_string() } else { t }),
                                _ => String::new(),
                            }}
                        }
                        span {
                            class: "sc-picker-act sc-restore",
                            tabindex: "0",
                            role: "button",
                            onclick: move || restore_target(state, store),
                            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                                if presses(e) {
                                    restore_target(state, store);
                                    return true;
                                }
                                false
                            },
                            "Restore"
                        }
                    }
                }
                if is_when() {
                    div { class: "sc-when",
                        TextInput {
                            class: "sc-when-input",
                            placeholder: "Y.T. 14 · ~1206 · 1181 – 1211 · after Dawn",
                            value_fn: move || state.card.when_draft.get(),
                            oninput: move |v: String| {
                                state.card.when_draft.set(v);
                                state.card.when_error.set(None);
                            },
                            onsubmit: move || commit_when(state, store),
                        }
                        div {
                            class: {move || if when_preview(state, store).0 { "sc-when-preview is-error" } else { "sc-when-preview" }},
                            {move || when_preview(state, store).1}
                        }
                        div { class: "sc-when-actions",
                            Button { size: "xs", onclick: move || commit_when(state, store), "Set" }
                        }
                    }
                }
                if !is_when() && !is_status() {
                    div { class: "sc-search",
                        TextInput {
                            class: "sc-search-input",
                            placeholder: "Search notes, or type a new name",
                            value_fn: move || state.card.query.get(),
                            oninput: move |v: String| state.card.query.set(v),
                            onsubmit: move || {
                                if let Some(row) = pick_rows(state, store).into_iter().next() {
                                    match row.what {
                                        PickWhat::Note(n) => pick(state, store, &n),
                                        PickWhat::New(t) => pick_new(state, store, &t),
                                        PickWhat::Status(_) => {}
                                    }
                                }
                            },
                        }
                    }
                }
                div { class: "sc-picker-list",
                    for row in pick_rows(state, store) {
                        div { key: format!("{row:?}"), class: "sc-opt-slot",
                            {render_pick_row(__scope, state, store, row.clone())}
                        }
                    }
                }
                if can_remove() {
                    div {
                        class: "sc-opt sc-remove",
                        tabindex: "0",
                        role: "button",
                        onclick: move || remove(state, store),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if presses(e) {
                                remove(state, store);
                                return true;
                            }
                            false
                        },
                        "Remove"
                    }
                }
            }
        }
    }
}

// ── The card ─────────────────────────────────────────────────────────────────

/// What a *When* chip's value opens: not a note, the timeline (P8c).
const OPENS_TIMELINE: &str = "\u{0}timeline";

/// One chip, flattened so the loop body is a single element.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChipRow {
    key: String,
    /// `data-field`: pov, setting, when, cast, status, words.
    name: &'static str,
    label: &'static str,
    value: String,
    class: String,
    /// An empty field: the whole chip is "+ label".
    add: bool,
    /// The status pill's tone class.
    pill: Option<&'static str>,
    /// The note its value opens.
    opens: Option<String>,
    field: Option<Field>,
}

fn chip_rows(state: BookState, store: AppStore, card: &CardView) -> Vec<ChipRow> {
    let editable = card.editable;
    let mut rows = Vec::new();
    let named = |name: &'static str, label: &'static str, chip: &Option<model::Chip>, field: Field, rows: &mut Vec<ChipRow>| {
        match chip {
            Some(c) => rows.push(ChipRow {
                key: format!("{name}:{}", c.id),
                name,
                label,
                value: c.shown(),
                class: format!("sc-chip{}", c.class()),
                add: false,
                pill: None,
                opens: c.opens().then(|| c.id.clone()),
                field: editable.then_some(field),
            }),
            None if editable => rows.push(ChipRow {
                key: format!("{name}:+"),
                name,
                label,
                value: String::new(),
                class: "sc-chip add".into(),
                add: true,
                pill: None,
                opens: None,
                field: Some(field),
            }),
            None => {}
        }
    };
    named("pov", "POV", &card.pov, Field::Pov, &mut rows);
    named("setting", "Where", &card.setting, Field::Setting, &mut rows);
    let when = when_text(state, store, &card.data);
    if !when.is_empty() || editable {
        rows.push(ChipRow {
            key: format!("when:{when}"),
            name: "when",
            label: "When",
            value: when.clone(),
            class: if when.is_empty() { "sc-chip add".into() } else { "sc-chip".into() },
            add: when.is_empty(),
            pill: None,
            // A scene the timeline ticks: its value opens the timeline at the tick (P8c);
            // its ▾ edits. One placed against nothing drawn has no tick: its value edits.
            opens: (!when.is_empty() && super::scene_nav::tick_place(state, store, &card.id).is_some())
                .then(|| OPENS_TIMELINE.to_string()),
            field: editable.then_some(Field::When),
        });
    }
    for member in &card.cast {
        named("cast", "With", &Some(member.clone()), Field::Cast(Some(member.id.clone())), &mut rows);
    }
    match &card.status {
        Some(s) => rows.push(ChipRow {
            key: format!("status:{}", s.key),
            name: "status",
            label: "Status",
            value: s.label.clone(),
            class: "sc-chip status".into(),
            add: false,
            pill: Some(s.tone.class()),
            opens: None,
            field: editable.then_some(Field::Status),
        }),
        None if editable => rows.push(ChipRow {
            key: "status:+".into(),
            name: "status",
            label: "Status",
            value: String::new(),
            class: "sc-chip add".into(),
            add: true,
            pill: None,
            opens: None,
            field: Some(Field::Status),
        }),
        None => {}
    }
    let words = store
        .binder
        .with(|b| b.as_ref().and_then(|v| v.row(&card.id).map(|r| r.counted.clone())))
        .map(|docs| crate::binder_model::words_of(&docs, &store.word_counts.get()))
        .unwrap_or_else(|| state.here().word_count.get() as u64);
    // Not known, which is not none.
    let words = if words == 0 && crate::unreadable::is(&card.id) {
        "\u{2014}".to_string()
    } else {
        crate::binder_model::group(words)
    };
    rows.push(ChipRow {
        key: format!("words:{words}"),
        name: "words",
        label: "Words",
        value: words,
        class: "sc-chip words".into(),
        add: false,
        pill: None,
        opens: None,
        field: None,
    });
    if editable {
        rows.push(ChipRow {
            key: "cast:+".into(),
            name: "cast",
            label: "With",
            value: String::new(),
            class: "sc-chip add".into(),
            add: true,
            pill: None,
            opens: None,
            field: Some(Field::Cast(None)),
        });
    }
    rows
}

/// The card's chips, worked out once for all that shows them.
pub(super) fn chips(state: BookState, store: AppStore) -> Memo<Vec<ChipRow>> {
    Memo::new(move || card_now(state, store).map(|c| chip_rows(state, store, &c)).unwrap_or_default())
}

/// Where the card stands in the header of `state`'s pane; `None`: it has none.
pub(super) fn header_place(state: BookState, store: AppStore, chips: Memo<Vec<ChipRow>>) -> Memo<Option<model::HeaderPlace>> {
    let pane = state.here();
    Memo::new(move || {
        let card = card_now(state, store)?;
        let width = super::stage::drawn_width(state, pane.id).unwrap_or(0.0);
        let widths: Vec<f32>;
        let shape = if super::stage::is_short(state, pane.id) {
            model::CardShape::Folded
        } else if !card.also.is_empty() {
            model::CardShape::Conflict
        } else {
            widths = chips.get().iter().map(|r| {
                let edit = !r.add && r.field.is_some();
                model::chip_px(r.label, if r.add { "+ " } else { &r.value }, edit)
            }).collect();
            model::CardShape::Whole(&widths)
        };
        Some(model::header_place(width, &pane.title.get(), shape))
    })
}

/// What a chip's value does when pressed: open the note it names, else edit (a time,
/// a status, a trashed or missing note: as its ▾ does).
fn press_value(state: BookState, store: AppStore, opens: Option<String>, field: Option<Field>) {
    let open = open_id(state).unwrap_or_default();
    match (opens, field) {
        (Some(t), _) if t == OPENS_TIMELINE => open_when(state, store),
        (Some(note), _) => open_note(state, store, &open, &note),
        (None, Some(f)) => open_picker(state, store, &open, f),
        (None, None) => {}
    }
}

fn press_edit(state: BookState, store: AppStore, field: Option<Field>) {
    if let Some(f) = field {
        open_picker(state, store, &open_id(state).unwrap_or_default(), f);
    }
}

/// One chip: "+ POV" for an empty field; else its label, its value (which opens the
/// note it names, or edits when there is none) and its ▾. Every part that does
/// something is a keyboard stop (`role="button"`, Enter or Space) with a spoken name.
fn render_chip(__scope: &mut RenderScope, state: BookState, store: AppStore, row: ChipRow) -> NodeHandle {
    let class = row.class.clone();
    let row_key = row.key.clone();
    let name = row.name;
    let add = row.add;
    let has_edit = row.field.is_some();
    let add_text = format!("+ {}", row.label);
    let add_aria = format!("Add {}", if row.label == "With" { "a cast member" } else { row.label });
    let label = row.label.to_string();
    let value = row.value.clone();
    let value_class = match row.pill {
        Some(tone) => format!("sc-val sc-pill {tone}"),
        None => "sc-val".to_string(),
    };
    let value_acts = row.opens.is_some() || row.field.is_some();
    let value_aria = match &row.opens {
        Some(t) if t == OPENS_TIMELINE => format!("Show on the timeline: {}", row.value),
        Some(_) => format!("Open {}: {}", row.label, row.value),
        None => format!("Change {}: {}", row.label, row.value),
    };
    let edit_aria = format!("Change {}", row.label);
    let (f1, f2, f3, f4, f5, f6) =
        (row.field.clone(), row.field.clone(), row.field.clone(), row.field.clone(), row.field.clone(), row.field.clone());
    let (o1, o2) = (row.opens.clone(), row.opens.clone());
    rsx! {
        span {
            class: {class.clone()},
            data-field: name,
            data-key: {row_key.clone()},
            if add {
                span {
                    class: "sc-add",
                    tabindex: "0",
                    role: "button",
                    aria-label: {add_aria.clone()},
                    onclick: move || press_edit(state, store, f1.clone()),
                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                        if presses(e) {
                            press_edit(state, store, f2.clone());
                            return true;
                        }
                        false
                    },
                    {add_text.clone()}
                }
            } else {
                em { {label.clone()} }
                if value_acts {
                    span {
                        class: {value_class.clone()},
                        tabindex: "0",
                        role: "button",
                        aria-label: {value_aria.clone()},
                        onclick: move || press_value(state, store, o1.clone(), f3.clone()),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if presses(e) {
                                press_value(state, store, o2.clone(), f4.clone());
                                return true;
                            }
                            false
                        },
                        {value.clone()}
                    }
                } else {
                    span { class: {value_class.clone()}, {value.clone()} }
                }
                if has_edit {
                    span {
                        class: "sc-edit",
                        title: "Change",
                        tabindex: "0",
                        role: "button",
                        aria-label: {edit_aria.clone()},
                        onclick: move || press_edit(state, store, f5.clone()),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if presses(e) {
                                press_edit(state, store, f6.clone());
                                return true;
                            }
                            false
                        },
                        "\u{25be}"
                    }
                }
            }
        }
    }
}

/// The other texts a synopsis conflict holds (none without a card).
fn also_texts(card: Option<CardView>) -> Vec<String> {
    card.map(|c| c.also).unwrap_or_default()
}

/// The whole card: chips and synopsis. Drawn in the header, its synopsis cut to a line, and
/// again in the sheet (`in_sheet`).
fn render_full(__scope: &mut RenderScope, state: BookState, store: AppStore, chips: Memo<Vec<ChipRow>>, in_sheet: bool) -> NodeHandle {
    let card = move || card_now(state, store);
    let open = move || open_id(state).unwrap_or_default();
    // The field is drawn only where the card is seen: in the sheet while it is open,
    // else in the editor (one textarea, never two).
    let editing = move || {
        let id = open();
        state.card.sheet.get() == in_sheet
            && state.card.synopsis.get().is_some_and(|(s, _)| s == id)
            && card().is_some_and(|c| c.editable)
    };
    // The node whose synopsis is shown whole though it cannot be edited: pressed to read it.
    let reading: Signal<Option<String>> = Signal::new(None);
    let press_synopsis = move || match card() {
        Some(c) if c.editable => start_synopsis(state, &c.id, c.synopsis.as_deref().unwrap_or("")),
        Some(c) if c.synopsis.is_some() => reading.update(|r| *r = r.take().is_none().then_some(c.id)),
        _ => {}
    };
    let pressed_does = move || card().is_some_and(|c| c.editable || c.synopsis.is_some());
    // "Keep the one above": the text being typed there, if the field is open.
    let keep_mine = move || {
        if let Some(c) = card().filter(|c| c.editable) {
            let typed = state.card.synopsis.get().filter(|(s, _)| *s == c.id).map(|(_, t)| t);
            let text = typed.or_else(|| c.synopsis.clone()).unwrap_or_default();
            keep_text(state, store, &c.id, &text);
        }
    };
    let also = move || -> Vec<String> { card().map(|c| c.also).unwrap_or_default() };
    rsx! {
        div { class: if in_sheet { "sc-full in-sheet" } else { "sc-full" },
            div { class: "sc-chips",
                for row in chips.get() {
                    span { key: {row.key.clone()}, class: "sc-chip-slot",
                        {render_chip(__scope, state, store, row.clone())}
                    }
                }
            }
            if editing() {
                {synopsis_field(__scope, state, store)}
            } else {
                div {
                    class: {move || match card() {
                        // Both texts of a conflict are there to be read.
                        Some(c) if !c.also.is_empty() || reading.get().is_some_and(|r| r == c.id) => "sc-syn whole",
                        Some(c) if c.synopsis.is_some() => if c.editable { "sc-syn" } else { "sc-syn read" },
                        Some(c) if c.editable => "sc-syn empty",
                        _ => "sc-syn empty read",
                    }},
                    data-syn: if in_sheet { "sheet" } else { "card" },
                    tabindex: {move || if pressed_does() { "0" } else { "-1" }},
                    role: "button",
                    aria-label: {move || match card() {
                        Some(c) if c.editable && c.synopsis.is_some() => "Edit the synopsis".to_string(),
                        Some(c) if c.editable => "Add a synopsis".to_string(),
                        Some(c) if c.synopsis.is_some() => "Read the synopsis".to_string(),
                        _ => "Synopsis".to_string(),
                    }},
                    onclick: move || press_synopsis(),
                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                        if presses(e) {
                            press_synopsis();
                            return true;
                        }
                        false
                    },
                    {move || match card() {
                        Some(c) => c.synopsis.unwrap_or_else(|| if c.editable { "+ Synopsis".to_string() } else { String::new() }),
                        None => String::new(),
                    }}
                }
            }
            if !also().is_empty() {
                div { class: "sc-also",
                    div { class: "sc-also-head", "Also written on another device:" }
                    for text in also_texts(card()) {
                        div { key: {text.clone()}, class: "sc-also-item",
                            div { class: "sc-also-text", {format!("{text}")} }
                            span {
                                class: "sc-also-keep",
                                tabindex: "0",
                                role: "button",
                                aria-label: "Keep this synopsis",
                                onclick: {
                                    let text = String::clone(&text);
                                    move || keep_text(state, store, &open(), &text)
                                },
                                onkeydown: {
                                    let text = String::clone(&text);
                                    move |e: &rinch::prelude::KeyEventData| {
                                        if presses(e) {
                                            keep_text(state, store, &open(), &text);
                                            return true;
                                        }
                                        false
                                    }
                                },
                                "Keep this one"
                            }
                        }
                    }
                    span {
                        class: "sc-also-keep mine",
                        tabindex: "0",
                        role: "button",
                        aria-label: "Keep the synopsis above",
                        onclick: move || keep_mine(),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if presses(e) {
                                keep_mine();
                                return true;
                            }
                            false
                        },
                        "Keep the one above"
                    }
                }
            }
        }
    }
}

/// The card in the header, whole and as its folded line; the styles show one.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, chips: Memo<Vec<ChipRow>>) -> NodeHandle {
    let card = move || card_now(state, store);
    let folded = move || {
        card()
            .map(|c| {
                let when = when_text(state, store, &c.data);
                model::folded(&c, &when)
            })
            .unwrap_or_default()
    };
    let pill = move || card().and_then(|c| c.status);
    // The keyboard goes into the sheet when it opens, and back to the fold line when it
    // closes.
    let open_sheet = move || {
        flush_synopsis(state, store);
        state.card.sheet.set(true);
        focus_in_card(state, vec![".sc-picker-x".to_string()]);
    };
    rsx! {
        div {
            class: "scene-card",
            style: {move || if card().is_some() { "" } else { "display:none;" }},
            {render_full(__scope, state, store, chips, false)}
            div {
                class: "sc-fold",
                tabindex: "0",
                role: "button",
                aria-label: "Open the scene card",
                onclick: move || open_sheet(),
                onkeydown: move |e: &rinch::prelude::KeyEventData| {
                    if presses(e) {
                        open_sheet();
                        return true;
                    }
                    false
                },
                if folded().is_empty() && pill().is_none() {
                    span { class: "sc-fold-empty", "+ Scene card" }
                }
                for part in folded() {
                    span { key: format!("{}:{}", part.0, part.1), class: "sc-fold-part",
                        em { {part.0.to_string()} }
                        {part.1.clone()}
                    }
                }
                if pill().is_some() {
                    span {
                        class: {move || format!("sc-pill {}", pill().map(|s| s.tone.class()).unwrap_or(""))},
                        {move || pill().map(|s| s.label).unwrap_or_default()}
                    }
                }
                span { class: "sc-fold-more", "\u{25be}" }
            }
        }
    }
}

/// The folded card's sheet: the phone's, and a short pane's.
pub(super) fn render_sheet(__scope: &mut RenderScope, state: BookState, store: AppStore, chips: Memo<Vec<ChipRow>>) -> NodeHandle {
    let card = move || card_now(state, store);
    let close_sheet = move || {
        flush_synopsis(state, store);
        state.card.sheet.set(false);
        focus_id(state, ".sc-fold");
    };
    // Another node opened: a picker or sheet left open for the last one closes (not
    // to come back when that node is opened again).
    let shown_for: std::rc::Rc<std::cell::RefCell<Option<String>>> = Default::default();
    __scope.create_effect(move || {
        let now = open_id(state);
        let mut last = shown_for.borrow_mut();
        if *last != now {
            if last.is_some() {
                state.card.picker.set(None);
                state.card.sheet.set(false);
            }
            *last = now;
        }
    });
    // Off a phone the sheet is only the folded card's dialog, in a short pane (P10d): a
    // pane that is short no more shows the whole card, and the dialog closes, keeping what
    // was typed in it, so it never waits hidden to come back when the pane is short again.
    __scope.create_effect(move || {
        let wide = state.split && state.workspace_px.get() > crate::panes_model::PHONE_MAX_PX;
        if wide && state.card.sheet.get() && !super::stage::is_short(state, state.here().id) {
            untracked(|| {
                flush_synopsis(state, store);
                state.card.sheet.set(false);
            });
        }
    });
    rsx! {
        Fragment {
        div {
            // `is-open`: what a short stacked pane draws it over the page by (P10d).
            class: {move || if state.card.sheet.get() && card().is_some() { "sc-sheet-backdrop is-open" } else { "sc-sheet-backdrop" }},
            style: {move || if state.card.sheet.get() && card().is_some() { "" } else { "display:none;" }},
            onclick: move || close_sheet(),
        }
        div {
            class: {move || if state.card.sheet.get() && card().is_some() { "sc-sheet is-open" } else { "sc-sheet" }},
            role: "dialog",
            aria-modal: "true",
            aria-label: "Scene card",
            data-trap-focus: {move || if state.card.sheet.get() && card().is_some() { "true" } else { "false" }},
            style: {move || if state.card.sheet.get() && card().is_some() { "" } else { "display:none;" }},
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                // Escape in the synopsis field is the field's own (it stops there).
                if e.key == "Escape" && state.card.picker.get().is_none() {
                    close_sheet();
                    return true;
                }
                false
            },
            div { class: "sheet-grab" }
            div { class: "sc-sheet-head",
                span { "Scene card" }
                span {
                    class: "sc-picker-x",
                    tabindex: "0",
                    role: "button",
                    aria-label: "Close",
                    onclick: move || close_sheet(),
                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                        if presses(e) {
                            close_sheet();
                            return true;
                        }
                        false
                    },
                    "\u{2715}"
                }
            }
            {render_full(__scope, state, store, chips, true)}
        }
        }
    }
}
