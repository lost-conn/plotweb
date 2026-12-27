//! Note editor pane: the facet strip, the note's prose body with sigil autocomplete,
//! and the context rail that shows what the note is wired to.

use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{LinkTarget, Note};
use plotweb_crdt::project::native::FacetPatch;

use crate::pages::editor_utils;
use crate::rinch_backend::Editor;
use crate::chrome_settings::Bar;
use crate::store::AppStore;

use super::super::sigils::{self, EdgeKind, Offer, Sigil};
use super::super::time_entry;
use super::super::stage;
use super::super::{bars, preset_menu};
use super::super::state::{BookState, PaneState};
use super::super::BookPane;

/// The id of the note the focused pane shows in note mode, if it shows one. The sigil
/// menu, the facet strip and the rail act on the focused pane (one is drawn until P10c).
fn open_note_id(state: BookState) -> Option<String> {
    state.here().note()
}

/// The body document `pane`'s editor holds, for its `data-doc` attribute ("" while it
/// holds none: loading, or no text of its own). One editor per document (§8.3).
pub(in crate::pages::book) fn doc_attr(state: BookState, pane: PaneState) -> String {
    let Some(node) = pane.loaded.get() else { return String::new() };
    let kind = match pane.mode.get() {
        super::super::surface::Mode::Scene => crate::local_store::BodyKind::Chapter,
        super::super::surface::Mode::Note => crate::local_store::BodyKind::Note,
    };
    match crate::local_project::body_to_open(&state.bid_signal.get(), &node, kind) {
        crate::local_project::BodyOpen::Named(doc) | crate::local_project::BodyOpen::NameOnSave(doc) => doc,
        crate::local_project::BodyOpen::NoText => String::new(),
    }
}

/// The note currently open, as the store has it.
fn open_note(state: BookState, store: AppStore) -> Option<Note> {
    let id = open_note_id(state)?;
    store.notes.get().into_iter().find(|n| n.id == id)
}

// ── Sigil autocomplete ───────────────────────────────────────────────────────

/// Re-read the caret after an edit and decide whether a completion menu is owed.
///
/// Called from the editor's `on_change`: a sigil only ever appears by being typed, which is
/// a document change. Moving the caret *into* an existing token deliberately does not reopen
/// the menu, so clicking back into old prose does not pop a list over it.
///
/// On the desktop the caret has no place to read yet here ([`place_sigil_menu`]).
pub(in crate::pages::book) fn refresh_sigil_menu(state: BookState, store: AppStore) {
    let Some(doc) = state.sigil_doc.get() else {
        return;
    };
    let handle = state.here().handle.get();
    let Some(before) = editor_utils::text_before_caret(&handle) else {
        close_sigil_menu(state);
        return;
    };
    let Some(active) = sigils::active_sigil(&before) else {
        close_sigil_menu(state);
        return;
    };
    // A press on a row first writes a word left half composed (`composing`), which narrows the
    // list: the row stays drawn until the press has reached it, or it would reach nothing.
    if state.sigil_active.get().is_some() && row_being_pressed() {
        state.sigil_active.set(Some(active));
        #[cfg(not(target_arch = "wasm32"))]
        redraw_after_press(state, store);
        return;
    }
    let self_id = open_note_id(state).unwrap_or_default();
    let rows = sigils::completions(
        active.sigil,
        &active.query,
        &self_id,
        &store.notes.get(),
        &store.chapters.get(),
    );
    if rows.is_empty() {
        close_sigil_menu(state);
        return;
    }
    state.sigil_caret.set(editor_utils::caret_anchor(&handle, &doc));
    state.sigil_rows.set(rows);
    state.sigil_highlight.set(0);
    state.sigil_active.set(Some(active));
}

thread_local! {
    /// The pointer is down on a row of the menu (web: `sigil_menu_pressed`).
    static ROW_PRESSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the edit being heard is the end of a word that a press on the menu brought about.
/// The desktop engine says only that the press was outside the text, which will do: the
/// press is over once the event is.
fn row_being_pressed() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if rinch::editor::composition_left() {
        return true;
    }
    ROW_PRESSED.with(|p| p.get())
}

/// The page's pointer went down (`on_menu`: on the menu) or up, heard before anything else
/// hears it. A finger's row is chosen as it lifts, so the rows wait for that.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(in crate::pages::book) fn sigil_menu_pressed(state: BookState, store: AppStore, on_menu: bool) {
    if ROW_PRESSED.with(|p| p.replace(on_menu)) && !on_menu {
        redraw_after_press(state, store);
    }
}

/// Draw the menu for what the text says now, once the press under way has done its work, if
/// it did not close the menu.
fn redraw_after_press(state: BookState, store: AppStore) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live() && state.sigil_active.get().is_some() {
                refresh_sigil_menu(state, store);
            }
        })
    });
}

/// Give the menu the caret's place, where [`refresh_sigil_menu`] could not read it: on the
/// desktop the text just typed is laid out after the edit's callbacks, so until then the
/// block has no caret to measure. Called when the caret has been drawn somewhere new, in the
/// same event. A menu that has its place keeps it.
pub(in crate::pages::book) fn place_sigil_menu(state: BookState) {
    if state.sigil_active.get().is_none() || state.sigil_caret.get().is_some() {
        return;
    }
    let Some(doc) = state.sigil_doc.get() else {
        return;
    };
    let caret = editor_utils::caret_anchor(&state.here().handle.get(), &doc);
    if caret.is_some() {
        state.sigil_caret.set(caret);
    }
}

pub(in crate::pages::book) fn close_sigil_menu(state: BookState) {
    if state.sigil_active.get().is_some() {
        state.sigil_active.set(None);
        state.sigil_rows.set(Vec::new());
        state.sigil_highlight.set(0);
    }
}

/// Take the completion at `index`: write the token into the body, and — for "create
/// new" — make the note it names first.
///
/// The edge itself is never written here. It is derived from the body on the next save
/// (`plotweb_common::extract_note_links_in`), which is what keeps the index and the
/// prose from ever disagreeing: this only types what the author would have typed.
fn take_completion(state: BookState, book_id: String, index: usize) {
    let (Some(active), Some(row)) = (
        state.sigil_active.get(),
        state.sigil_rows.get().get(index).cloned(),
    ) else {
        return;
    };
    // "Create new" for `@`/`$` makes the note, so the token resolves on the very next
    // save rather than sitting unresolved until the author remembers to write it.
    if row.offer == Offer::Create && active.sigil != Sigil::Tag {
        // Into the project, so the rail and the next completion list see it at once.
        // `$` makes an entity, or the sigil that created it would not offer it again.
        crate::local_project::create_note(&book_id, &row.label, None, None, active.sigil == Sigil::Reference);
    }

    // `sigil + query` is what is on screen; a trailing space commits the token and
    // closes the menu in one go, which is what the author was about to type anyway.
    let typed = active.query.chars().count() + 1;
    let inserted = format!("{}{} ", active.sigil.char(), row.token);
    editor_utils::replace_before_caret(&state.here().handle.get(), typed, &inserted);
    close_sigil_menu(state);
}

/// Drive the open menu from the keyboard.
///
/// Returns whether the key was consumed. Split out from the listener so the decision is
/// plain logic rather than something only a browser can run.
///
/// Asked by the key listener below on the web and by the editor's own key hook on the
/// desktop (`surface::install`).
pub(in crate::pages::book) fn handle_sigil_key(state: BookState, book_id: &str, key: &str) -> bool {
    let rows = state.sigil_rows.get();
    if state.sigil_active.get().is_none() || rows.is_empty() {
        return false;
    }
    let at = state.sigil_highlight.get();
    match key {
        "ArrowDown" => state.sigil_highlight.set((at + 1) % rows.len()),
        "ArrowUp" => state.sigil_highlight.set((at + rows.len() - 1) % rows.len()),
        "Enter" | "Tab" => take_completion(state, book_id.to_string(), at),
        "Escape" => close_sigil_menu(state),
        _ => return false,
    }
    true
}

/// `left`/`top` for the completion list under a caret at `(x, y)` on a line `line` high,
/// kept inside `window` (width, height; `None` where the host cannot say).
///
/// Where the widest list would not fit to the right of the caret, the list ends at the
/// window's edge instead, and is at least wide enough to reach back to the caret: it needs
/// no measuring, so it never shows in the wrong place first. Its height is an estimate, as
/// the spelling menu's is; where that does not fit under the line the list goes above it, if
/// there is more room there.
fn sigil_menu_place(x: f32, y: f32, line: f32, window: Option<(f32, f32)>, rows: usize) -> String {
    /// `.sigil-menu`'s `min-width` and `max-width`.
    const MIN: f32 = 200.0;
    const MAX: f32 = 320.0;
    const GAP: f32 = 8.0;
    const ROW: f32 = 36.0;
    let under = y + line;
    let Some((w, h)) = window.filter(|(w, h)| *w > 0.0 && *h > 0.0) else {
        return format!("left:{}px; top:{}px;", x.round(), under.round());
    };
    let across = if x + MAX + GAP <= w {
        format!("left:{}px;", x.max(GAP).round())
    } else {
        let back_to_caret = (w - GAP - x).clamp(MIN, MAX).min(w - 2.0 * GAP);
        format!("left:auto; right:{GAP}px; min-width:{}px;", back_to_caret.round())
    };
    let tall = rows as f32 * ROW + 10.0;
    let down = if under + tall + GAP > h && y > h - under {
        format!("top:auto; bottom:{}px;", (h - y).round())
    } else {
        format!("top:{}px;", under.round())
    };
    format!("{across} {down}")
}

/// The completion list.
///
/// Positioned `fixed` at the caret, which rinch can report (see
/// [`editor_utils::caret_anchor`]). Rows are `onclick`, and rinch fires `onclick` on
/// **pointerdown** — which is what makes this work on touch, where a `click` would
/// arrive after the list had already moved under the finger.
fn sigil_menu(__scope: &mut RenderScope, state: BookState, book_id: String) -> NodeHandle {
    let doc = state.sigil_doc;
    rsx! {
        div {
            class: "sigil-menu",
            // A row takes the press, not the keyboard: the author types on after the link.
            // Without this the pane, which can hold the keyboard itself, takes it.
            data-nofocus: "true",
            style: {move || {
                let Some(caret) = state.sigil_caret.get() else {
                    return "display:none;".to_string();
                };
                if state.sigil_active.get().is_none() {
                    return "display:none;".to_string();
                }
                let Some(doc) = doc.get() else {
                    return "display:none;".to_string();
                };
                // Read inside the closure so the runtime's layout pass, which is what
                // fills the block's bounds in, re-runs this and snaps the menu onto the
                // caret rather than leaving it at the viewport origin.
                let (x, y) = editor_utils::caret_viewport_point(&caret, &doc);
                let window = NodeHandle::new(rinch_core::dom::NodeId(caret.block), doc).viewport_size();
                sigil_menu_place(x, y, caret.height, window, state.sigil_rows.get().len())
            }},
            for (i, row) in state.sigil_rows.get().into_iter().enumerate() {
                div {
                    key: {format!("{}-{}", i, row.token)},
                    class: {move || if state.sigil_highlight.get() == i {
                        "sigil-row selected"
                    } else {
                        "sigil-row"
                    }},
                    onclick: {
                        let book_id = book_id.clone();
                        move || take_completion(state, book_id.clone(), i)
                    },
                    span { class: "sigil-row-glyph", {offer_glyph(&row.offer)} }
                    span { class: "sigil-row-label", {row.label.clone()} }
                    span { class: "sigil-row-kind", {offer_hint(&row.offer)} }
                }
            }
        }
    }
}

/// A one-character gutter glyph, matching the facet vocabulary the tree will use.
fn offer_glyph(offer: &Offer) -> &'static str {
    match offer {
        Offer::Note { is_entity: true, .. } => "◆",
        Offer::Note { .. } => "○",
        Offer::Chapter { .. } => "¶",
        Offer::Tag => "#",
        Offer::Create => "+",
    }
}

fn offer_hint(offer: &Offer) -> &'static str {
    match offer {
        Offer::Note { is_entity: true, .. } => "entity",
        Offer::Note { .. } => "note",
        Offer::Chapter { .. } => "chapter",
        Offer::Tag => "tag",
        Offer::Create => "create",
    }
}

// ── Facet strip ──────────────────────────────────────────────────────────────

/// Write a patch of one note's facets (an absent one is left alone) into the project, and
/// show it at once. Nothing is shown if it was not made ([`crate::local_project::edit`]
/// says why).
fn patch_facets(store: AppStore, book_id: &str, note_id: &str, facets: FacetPatch, show: impl FnOnce(&mut Note)) {
    if !crate::local_project::note_facets(book_id, note_id, facets) {
        return;
    }
    store.notes.update(|notes| {
        if let Some(n) = notes.iter_mut().find(|n| n.id == note_id) {
            show(n);
        }
    });
}

/// Nest a note in time under `parent`, or (`None`) take it out — the ribbon's drag.
///
/// Writes `event_parent` and nothing else: the note's place in the binder is
/// a different hierarchy and is not touched, and no span is rewritten — the book's span
/// rule decides how the nesting is *drawn*.
pub(in crate::pages::book) fn write_event_parent(
    store: AppStore,
    book_id: &str,
    note_id: &str,
    parent: Option<String>,
) {
    let facets = FacetPatch { event_parent: Some(parent.clone()), ..Default::default() };
    patch_facets(store, book_id, note_id, facets, |n| n.event_parent = parent);
}

/// What the note's time reads as, in the book's calendar: exactly what the time field
/// would hold for it, or "Undated".
fn time_summary(state: BookState, store: AppStore) -> String {
    let Some(note) = open_note(state, store) else {
        return String::new();
    };
    let notes = store.notes.get();
    let text = time_entry::format_entry_in(
        note.span.as_ref(),
        note.relative.as_ref(),
        &super::calendar::book_calendar(store),
        &notes,
        &super::super::scene_nav::scene_targets(state, store, &notes),
    );
    if text.is_empty() { "Undated".to_string() } else { text }
}

/// Open the time field for the note on screen, prefilled with its time as it would be
/// typed — so an unchanged Enter writes back exactly what was there.
fn open_time_editor(state: BookState, store: AppStore) {
    let Some(note) = open_note(state, store) else { return };
    let notes = store.notes.get();
    state.time_draft.set(time_entry::format_entry_in(
        note.span.as_ref(),
        note.relative.as_ref(),
        &super::calendar::book_calendar(store),
        &notes,
        &super::super::scene_nav::scene_targets(state, store, &notes),
    ));
    state.time_error.set(None);
    state.time_editing.set(Some(note.id));
}

fn time_editor_open(state: BookState) -> bool {
    let editing = state.time_editing.get();
    editing.is_some() && editing == open_note_id(state)
}

/// Commit the time field: the note's whole place in time, both halves at once.
///
/// A note is placed against **notes** only: the ribbon draws nothing placed against a
/// scene, so a scene's title is refused here ("No note is called …"), as before P8c.
/// Scene titles are only *read* in a note's time (a placement made elsewhere), so the
/// field opened on one shows it, and an unchanged Enter on it writes nothing.
///
/// Stored exactly as typed. There is deliberately **no** check against the note's event
/// parent — whether a child may fall outside its parent's span is card 6's open
/// question, so nothing here clamps, stretches or warns.
fn commit_time(state: BookState, store: AppStore, book_id: String, text: String) {
    let Some(note_id) = open_note_id(state) else { return };
    let notes = store.notes.get();
    let cal = super::calendar::book_calendar(store);
    if open_note(state, store).is_some_and(|n| {
        let scenes = super::super::scene_nav::scene_targets(state, store, &notes);
        let shown = time_entry::format_entry_in(n.span.as_ref(), n.relative.as_ref(), &cal, &notes, &scenes);
        !shown.is_empty() && shown == text.trim()
    }) {
        state.time_error.set(None);
        state.time_editing.set(None);
        return;
    }
    let entry = match time_entry::parse_entry(&text, &cal, &notes, &note_id) {
        Ok(entry) => entry,
        Err(e) => {
            state.time_error.set(Some(e));
            return;
        }
    };
    write_note_time(store, &book_id, &note_id, Some(entry.span), Some(entry.relative));
    state.time_error.set(None);
    state.time_editing.set(None);
}

/// Write a note's place in time — **the** write path for it, shared by the facet
/// strip's time field and the timeline's holding rail (a drop onto the line), so there
/// is one place that knows the order and the storage rules.
///
/// Both halves are patches: `None` leaves that facet alone, `Some(None)` clears it.
pub(in crate::pages::book) fn write_note_time(
    store: AppStore,
    book_id: &str,
    note_id: &str,
    span: Option<Option<plotweb_common::TimeSpan>>,
    relative: Option<Option<plotweb_common::RelativeTime>>,
) {
    let facets = FacetPatch { span: span.clone(), relative: relative.clone(), ..Default::default() };
    patch_facets(store, book_id, note_id, facets, |n| {
        if let Some(span) = span {
            n.span = span;
        }
        if let Some(relative) = relative {
            n.relative = relative;
        }
    });
}

/// The line under the field: the state and depth the text reads as, or why it cannot be
/// read. Live, so the author sees "Approximate · known to the Season" before committing.
fn time_preview(state: BookState, store: AppStore) -> (bool, String) {
    if let Some(e) = state.time_error.get() {
        return (true, e);
    }
    let cal = super::calendar::book_calendar(store);
    let self_id = open_note_id(state).unwrap_or_default();
    let notes = store.notes.get();
    let draft = state.time_draft.get();
    // Unchanged from a placement against a scene (made elsewhere): Enter keeps it.
    if let Some(n) = open_note(state, store) {
        let scenes = super::super::scene_nav::scene_targets(state, store, &notes);
        let shown = time_entry::format_entry_in(n.span.as_ref(), n.relative.as_ref(), &cal, &notes, &scenes);
        if !shown.is_empty() && shown == draft.trim() {
            if let Ok(entry) = time_entry::parse_entry_in(&draft, &cal, &notes, &scenes, &self_id) {
                return (false, time_entry::describe(&entry, &cal));
            }
        }
    }
    match time_entry::parse_entry(&draft, &cal, &notes, &self_id) {
        Ok(entry) => (false, time_entry::describe(&entry, &cal)),
        Err(e) => (true, e),
    }
}

/// The book's units, coarsest first — the hint under the field, so an author on an
/// invented calendar can see what the parts of a date are called here.
fn unit_hint(store: AppStore) -> String {
    let cal = super::calendar::book_calendar(store);
    let units: Vec<&str> = cal.units.iter().map(|u| u.name.as_str()).collect();
    format!("Parts, largest first: {}", units.join(" · "))
}

fn time_editor(__scope: &mut RenderScope, state: BookState, store: AppStore, book_id: String) -> NodeHandle {
    let BookState { time_draft, time_error, time_editing, .. } = state;
    let submit_id = book_id.clone();
    let set_id = book_id.clone();
    let clear_id = book_id;
    rsx! {
        div { class: "note-time-editor", id: "note-time-editor",
            div { class: "note-time-row",
                div { class: "note-time-input",
                    TextInput {
                        placeholder: "1206 · ~1206 · 1181 – 1211 · 1198 – · after The Siege",
                        value_fn: move || time_draft.get(),
                        oninput: move |v: String| {
                            stage::author_typed(state, store, state.here());
                            time_draft.set(v);
                            time_error.set(None);
                        },
                        onsubmit: move || commit_time(state, store, submit_id.clone(), time_draft.get()),
                    }
                }
                div { id: "note-time-set", style: "display: contents;",
                    Button {
                        size: "xs",
                        onclick: move || commit_time(state, store, set_id.clone(), time_draft.get()),
                        "Set"
                    }
                }
                div { id: "note-time-clear", style: "display: contents;",
                    Button {
                        size: "xs",
                        variant: "subtle",
                        color: "gray",
                        onclick: move || {
                            time_draft.set(String::new());
                            commit_time(state, store, clear_id.clone(), String::new());
                        },
                        "Undated"
                    }
                }
                div { id: "note-time-cancel", style: "display: contents;",
                    Button {
                        size: "xs",
                        variant: "subtle",
                        color: "gray",
                        onclick: move || {
                            time_error.set(None);
                            time_editing.set(None);
                        },
                        "Cancel"
                    }
                }
            }
            div {
                class: {move || if time_preview(state, store).0 { "note-time-preview is-error" } else { "note-time-preview" }},
                {move || time_preview(state, store).1}
            }
            div { class: "note-time-help",
                span { {move || unit_hint(store)} }
                span {
                    class: "note-time-calendar",
                    id: "note-time-calendar",
                    // Leaves the note: `open_calendar` flushes its pending edit first.
                    onclick: move || super::calendar::open_calendar(state, store),
                    "Calendar…"
                }
            }
        }
    }
}

fn facet_strip(__scope: &mut RenderScope, state: BookState, store: AppStore, book_id: String) -> NodeHandle {
    let pin_book = book_id.clone();
    rsx! {
        div { class: "note-facets-block",
        div { class: "note-facets",
            div {
                class: {move || {
                    let on = open_note(state, store).map(|n| n.is_event()).unwrap_or(false);
                    if on { "note-facet is-on is-button" } else { "note-facet is-button" }
                }},
                data-facet: "event",
                // Event is not a toggle: a note becomes an event by being given a time,
                // so this opens the time field rather than flipping a flag that would
                // leave a note claiming to be an event with nothing to place it by.
                title: "A note becomes an event when it is given a time",
                onclick: move || open_time_editor(state, store),
                span { class: "note-facet-glyph", "◇" }
                "Event"
            }
            div {
                class: {move || {
                    let on = open_note(state, store).map(|n| n.is_entity).unwrap_or(false);
                    if on { "note-facet is-on is-button" } else { "note-facet is-button" }
                }},
                data-facet: "entity",
                onclick: {
                    let book_id = book_id.clone();
                    move || {
                        let Some(note) = open_note(state, store) else { return };
                        let on = !note.is_entity;
                        let facets = FacetPatch { is_entity: Some(on), ..Default::default() };
                        patch_facets(store, &book_id, &note.id, facets, |n| n.is_entity = on);
                    }
                },
                span { class: "note-facet-glyph", "◆" }
                "Entity"
            }
            // Pinned only means something for a dated note: it keeps the timeline from
            // stretching the note's own dates over the events nested inside it.
            if open_note(state, store).is_some_and(|n| n.span.is_some()) {
                div {
                    class: {move || {
                        let on = open_note(state, store).map(|n| n.pinned).unwrap_or(false);
                        if on { "note-facet is-on is-button" } else { "note-facet is-button" }
                    }},
                    data-facet: "pin",
                    title: "Pinned: the timeline draws this event across its own dates, never stretched to fit the events inside it",
                    onclick: {
                        let book_id = pin_book.clone();
                        move || {
                            let Some(note) = open_note(state, store) else { return };
                            let on = !note.pinned;
                            let facets = FacetPatch { pinned: Some(on), ..Default::default() };
                            patch_facets(store, &book_id, &note.id, facets, |n| n.pinned = on);
                        }
                    },
                    span { class: "note-facet-glyph", "\u{22a2}" }
                    {move || if open_note(state, store).is_some_and(|n| n.pinned) { "Pinned" } else { "Pin dates" }}
                }
            }
            div {
                class: "note-facet-span",
                data-facet: "when",
                title: "When this happens — click to change",
                onclick: move || open_time_editor(state, store),
                {move || time_summary(state, store)}
            }
        }
        if time_editor_open(state) {
            {time_editor(__scope, state, store, book_id.clone())}
        }
        }
    }
}

// ── Context rail ─────────────────────────────────────────────────────────────

fn rail_group(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    heading: &'static str,
    class: &'static str,
    rows: impl Fn(&Note, &[Note], &[plotweb_common::Chapter]) -> Vec<sigils::RailLink> + 'static + Copy,
) -> NodeHandle {
    rsx! {
        div { class: {format!("note-rail-group {class}")},
            div { class: "note-rail-heading", {heading} }
            if rail_rows(state, store, rows).is_empty() {
                div { class: "note-rail-empty", "Nothing yet" }
            }
            for row in rail_rows(state, store, rows).into_iter().enumerate().map(rail_row) {
                div {
                    key: {row.key.clone()},
                    class: {if row.openable { "note-rail-row is-openable" } else { "note-rail-row" }},
                    onclick: {
                        let open = row.open.clone();
                        move || {
                            // Only a note can be opened from here — a chapter lives in
                            // the other half of the workspace, and jumping there would
                            // abandon the note mid-edit.
                            if let Some(id) = open.clone() {
                                open_note_by_id(state, store, id);
                            }
                        }
                    },
                    span { class: "note-rail-glyph", {row.glyph} }
                    span { class: "note-rail-label", {row.label.clone()} }
                    if row.missing {
                        span { class: "note-rail-missing", "not written" }
                    }
                }
            }
        }
    }
}

/// One rail row, flattened so the `rsx!` loop body is a single element — the macro
/// only carries attributes for a loop whose body is the element itself.
#[derive(Clone, PartialEq)]
struct RailRow {
    key: String,
    label: String,
    glyph: &'static str,
    openable: bool,
    missing: bool,
    /// The note id to open, or `None` for a chapter or an unwritten target.
    open: Option<String>,
}

fn rail_row((i, link): (usize, sigils::RailLink)) -> RailRow {
    let openable = link.id.is_some() && link.target == LinkTarget::Note;
    RailRow {
        key: format!("{i}-{}", link.label),
        glyph: edge_glyph(link.edge, link.target),
        openable,
        missing: link.id.is_none(),
        open: openable.then(|| link.id.clone()).flatten(),
        label: link.label,
    }
}

fn rail_rows(
    state: BookState,
    store: AppStore,
    rows: impl Fn(&Note, &[Note], &[plotweb_common::Chapter]) -> Vec<sigils::RailLink>,
) -> Vec<sigils::RailLink> {
    let Some(note) = open_note(state, store) else {
        return Vec::new();
    };
    rows(&note, &store.notes.get(), &store.chapters.get())
}

/// `$` and `@` get different glyphs because they mean different things — only `$` will
/// draw a thread through an event — and a chapter gets the paragraph mark it has in the
/// completion list, so the two surfaces read as one vocabulary.
fn edge_glyph(edge: EdgeKind, target: LinkTarget) -> &'static str {
    match (edge, target) {
        (_, LinkTarget::Chapter) => "¶",
        (EdgeKind::Reference, _) => "◆",
        (EdgeKind::Mention, _) => "→",
    }
}

/// Open another note by id, from a rail link, a chip or the chapter editor's "Notes here"
/// strip: beside what is being read, when there are panes (§3.2).
pub(in crate::pages::book) fn open_note_by_id(state: BookState, store: AppStore, note_id: String) {
    close_sigil_menu(state);
    let view = crate::panes_model::View::Node(note_id.clone());
    if let Some(pane) = stage::place(state, store, &view, stage::How::pressed_beside()) {
        super::notes::open_note_row(state, store, pane, note_id);
    }
}

// ── Appears in, and Scenes during this event (P8c) ──────────────────────────

/// One row of a scene group, flattened so the loop body is one element: a manuscript's
/// heading, or a scene that opens.
#[derive(Clone, Debug, PartialEq)]
struct SceneRow {
    key: String,
    /// `None`: a heading.
    scene: Option<String>,
    title: String,
    detail: String,
    aria: String,
    class: String,
}

fn scene_rows(groups: &[crate::scenes_model::RailGroup]) -> Vec<SceneRow> {
    use crate::scenes_model::{Place, RailRow};
    crate::scenes_model::rail_rows(groups)
        .into_iter()
        .enumerate()
        .map(|(i, row)| match row {
            RailRow::Group { title, tone } => SceneRow {
                key: format!("{i}:g:{title}"),
                scene: None,
                class: format!(
                    "note-scenes-ms {}",
                    tone.map_or("is-cut".to_string(), |t| format!("tone-{t}"))
                ),
                title,
                detail: String::new(),
                aria: String::new(),
            },
            RailRow::Scene(s) => SceneRow {
                key: format!("{i}:s:{}:{}", s.scene, s.detail()),
                class: format!(
                    "note-rail-row is-openable note-scene{}",
                    if s.place == Place::Included { "" } else { " is-unread" }
                ),
                aria: s.aria(),
                detail: s.detail(),
                title: s.title,
                scene: Some(s.scene),
            },
        })
        .collect()
}

/// The open note's "Appears in" (§4): looked up in what the binder view worked out for
/// every note at once, never computed per note.
fn appears_now(state: BookState, store: AppStore) -> Option<crate::scenes_model::AppearsView> {
    let id = open_note_id(state)?;
    let bid = state.bid_signal.get();
    store
        .binder
        .with(|b| b.as_ref().filter(|v| v.book_id == bid).and_then(|v| v.appears.get(&id).cloned()))
}

/// The open note's "Scenes during this event" (§4.3): the included scenes dated inside
/// the event as the ribbon draws it, or placed during it (`cards::during_event`). Only
/// for a note that is not an entity (a character's lifespan shows "Appears in").
fn during_now(state: BookState, store: AppStore) -> Vec<crate::scenes_model::RailGroup> {
    use super::super::timeline_layout as tl;
    let Some(id) = open_note_id(state) else { return Vec::new() };
    let notes = store.notes.get();
    if notes.iter().find(|n| n.id == id).is_none_or(|n| n.is_entity) {
        return Vec::new();
    }
    let bid = state.bid_signal.get();
    let Some((scenes, manuscripts)) = store.binder.with(|b| {
        b.as_ref()
            .filter(|v| v.book_id == bid && !v.scenes.is_empty())
            .map(|v| (v.scenes.clone(), v.manuscript_titles.clone()))
    }) else {
        return Vec::new();
    };
    let calendar = super::calendar::book_calendar(store);
    let rib = tl::ribbon_of(&tl::notes_only(&notes, &scenes), &calendar, super::timeline::book_span_rule(store));
    let drawn = rib.drawn.get(&id).map(|d| crate::scenes_model::during_extent(d.start, d.end));
    let ids = crate::local_book::with_open_project(&bid, |p| {
        plotweb_common::tree::cards::during_event(&p.tree(), &id, drawn)
    })
    .unwrap_or_default();
    crate::scenes_model::during_groups(&ids, &scenes, &manuscripts)
}

fn scene_group(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    id: &'static str,
    heading: impl Fn() -> String + 'static,
    rows: impl Fn() -> Vec<SceneRow> + 'static + Copy,
) -> NodeHandle {
    rsx! {
        div { class: "note-rail-group note-scenes", id: id,
            div { class: "note-rail-heading", {heading()} }
            for row in rows() {
                div { key: {row.key.clone()}, style: "display: contents;",
                    {scene_row(__scope, state, store, row.clone())}
                }
            }
        }
    }
}

fn scene_row(__scope: &mut RenderScope, state: BookState, store: AppStore, row: SceneRow) -> NodeHandle {
    let class = row.class.clone();
    let title = row.title.clone();
    let detail = row.detail.clone();
    let has_detail = !detail.is_empty();
    match row.scene.clone() {
        None => rsx! {
            div { class: {class.clone()}, span { class: "note-scenes-dot" } {title.clone()} }
        },
        Some(scene) => {
            let (a, b) = (scene.clone(), scene.clone());
            let aria = row.aria.clone();
            let data_id = scene.clone();
            let open = move |s: &str| {
                if let Some(note) = open_note_id(state) {
                    super::super::scene_nav::open_from_note(state, store, s, &note);
                }
            };
            rsx! {
                div {
                    class: {class.clone()},
                    data-id: {data_id.clone()},
                    role: "button",
                    tabindex: "0",
                    aria-label: {aria.clone()},
                    onclick: move || open(&a),
                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                        if e.key == "Enter" || e.is_space() {
                            open(&b);
                            return true;
                        }
                        false
                    },
                    span { class: "note-rail-label", {title.clone()} }
                    if has_detail {
                        span { class: "note-scene-detail", {detail.clone()} }
                    }
                }
            }
        }
    }
}

fn context_rail(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let appears_rows = move || appears_now(state, store).map(|v| scene_rows(&v.groups)).unwrap_or_default();
    let appears_heading = move || appears_now(state, store).map(|v| v.heading()).unwrap_or_default();
    // Worked out once per change of what it reads, not once per read.
    let during = Memo::new(move || during_now(state, store));
    let during_rows = move || scene_rows(&during.get());
    let rail = rsx! {
        aside { class: "note-rail",
            {rail_group(__scope, state, store, "References", "is-out", sigils::outbound)}
            {rail_group(__scope, state, store, "Mentioned by", "is-in", |n, notes, _| {
                sigils::inbound(n, notes)
            })}
            // Shown only on a note some card names (§4.1).
            if appears_now(state, store).is_some() {
                {scene_group(__scope, state, store, "note-appears", appears_heading, appears_rows)}
            }
            if !during.get().is_empty() {
                {scene_group(__scope, state, store, "note-during", || "Scenes during this event, by date".to_string(), during_rows)}
            }
            div { class: "note-rail-group",
                div { class: "note-rail-heading", "Tags" }
                if open_note(state, store).map(|n| n.links.tags.is_empty()).unwrap_or(true) {
                    div { class: "note-rail-empty", "Nothing yet" }
                }
                div { class: "note-rail-tags",
                    for tag in open_note(state, store).map(|n| n.links.tags.clone()).unwrap_or_default() {
                        span { key: {tag.clone()}, class: "note-rail-tag", {format!("#{tag}")} }
                    }
                }
            }
            div { class: "note-rail-group",
                div { class: "note-rail-heading", "In time" }
                div { class: "note-rail-empty note-rail-when",
                    {move || time_summary(state, store)}
                }
            }
        }
    };
    rail
}

/// Wire Up/Down/Enter/Tab/Escape to the menu.
///
/// A **capture-phase window listener**, because the editor's own key handling is on the
/// document and would otherwise also see the key: Enter would insert a paragraph as
/// well as taking the completion, and the arrows would move the caret out from under
/// the very token the menu is completing. Capture on `window` runs before any document
/// listener, so `stop_propagation` is what makes the menu's claim on those five keys
/// exclusive — and it only claims them while the menu is open, so ordinary typing is
/// untouched.
///
/// Web-only and compiled out elsewhere: constructing a `Closure` *aborts* off-wasm (see
/// `crate::platform`), so this cannot be a runtime guard. The desktop's keys come through
/// the editor's own hook (`surface::install`).
///
/// Installed once per page (P10b: it used to be installed by the note editor's render,
/// which now runs again whenever a pane's editor changes mode).
pub(in crate::pages::book) fn install_sigil_keys(state: BookState, book_id: String) {
    // `forget()`-ed, like the book page's own window listeners: it stays bound for the
    // life of the tab, including after this page's scope is gone. Every signal it
    // touches is freed at that point and `Signal::get()` panics on a freed slot, so it
    // checks `is_alive` first — the same guard, and the same reason.
    let _ = (&state, &book_id);
    crate::web_only! {
        use wasm_bindgen::JsCast;
        let cb = wasm_bindgen::closure::Closure::wrap(Box::new(move |e: web_sys::Event| {
            if !state.sigil_active.is_alive() {
                return;
            }
            let Ok(ev) = e.clone().dyn_into::<web_sys::KeyboardEvent>() else {
                return;
            };
            // The focused pane's menu: the keys go to its editor.
            if handle_sigil_key(state.at(state.focused()), &book_id, &ev.key()) {
                ev.prevent_default();
                ev.stop_propagation();
                ev.stop_immediate_propagation();
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        if let Some(win) = crate::platform::window() {
            let opts = web_sys::AddEventListenerOptions::new();
            opts.set_capture(true);
            win.add_event_listener_with_callback_and_add_event_listener_options(
                "keydown",
                cb.as_ref().unchecked_ref(),
                &opts,
            )
            .ok();
        }
        cb.forget();
    }
}

/// Render the Note Editor pane (CSS toggle).
///
/// The note-mode chrome of `pane`'s editor surface (P10b): drawn while the pane's
/// surface is in note mode, around the pane's one editor.
pub(in crate::pages::book) fn render<GB, SN>(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    book_id: String,
    saved_here_only: impl Fn() -> bool + Copy + 'static,
    go_back_to_notes: GB,
    schedule_note_save: SN,
) -> NodeHandle
where
    GB: Fn() + 'static + Copy,
    SN: Fn() + 'static + Copy,
{
    let active_pane = pane.view;
    let note_editor_title = pane.note_title;
    let note_save_status = pane.note_status;
    let note_editor_color = pane.note_color;
    let note_handle = pane.handle;
    let facet_book = book_id.clone();
    let status = move || super::super::surface::shown_status(pane.id, note_save_status);
    let status_text = move || match super::super::surface::shown_status(pane.id, note_save_status) {
        "opening" => super::super::surface::OPENING.to_string(),
        "not-stored" => super::super::surface::NOT_STORED.to_string(),
        "saved" if saved_here_only() => {
            "Saved on this device".to_string()
        }
        "saved" => "Saved".to_string(),
        "error" => "Save failed — retry".to_string(),
        // Kept on this device until the project loads here
        // (`local_project::queue_note_save`).
        "queued" => "Saved on this device".to_string(),
        // Its text could not be given its body name (phase P,
        // P7b): it is in a rescued copy on this device, not in
        // the note.
        "stranded" => "Not saved here — kept as a rescued copy".to_string(),
        // The note half of the chapter footer's stall state —
        // see `panes::editor` and `pages::book::stall`.
        "unsupported" => "Unsaved — unsupported content".to_string(),
        "not-opened" => super::super::stall::NOT_OPENED.to_string(),
        "not-read" => super::super::surface::NOT_READ.to_string(),
        "not-editable" => super::super::surface::NOT_EDITABLE.to_string(),
        "unreadable" => super::super::surface::missing(pane).status.to_string(),
        // The note is in the trash: its text goes with it, nothing else is
        // written there.
        "heading-refused" => {
            "Text saved \u{2014} the title or colour couldn\u{2019}t be".to_string()
        }
        _ => "Unsaved".to_string(),
    };
    let header = rsx! {
        div { class: "note-editor-topbar",
            div { class: "note-editor-topbar-left",
                ActionIcon {
                    variant: "subtle",
                    onclick: go_back_to_notes,
                    {render_tabler_icon(__scope, TablerIcon::ArrowLeft, TablerIconStyle::Outline)}
                }
                Text { weight: "600", {move || note_editor_title.get()} }
            }
            div {
                style: "display: flex; align-items: center; gap: 8px;",
                div {
                    // Carries the state as a class like the chapter footer's
                    // `.save-indicator` does, so "unsupported" can be styled as
                    // the warning it is rather than reading like ordinary
                    // "Unsaved".
                    class: {|| format!("note-save-indicator {}", super::super::surface::shown_status(pane.id, note_save_status))},
                    {move || status_text()}
                }
            }
        }
    };
    let header = bars::slot(__scope, state, store, pane, Bar::Header, || "", header);
    let presets = preset_menu::render_button(__scope, store, pane);
    let toolbar = editor_utils::editor_toolbar(
        __scope, note_handle.get(), book_id.clone(), schedule_note_save, pane.tools.preset_menu.current, presets,
    );
    let toolbar_style = move || super::super::surface::toolbar_style(pane.id);
    let toolbar = bars::slot(__scope, state, store, pane, Bar::Toolbar, toolbar_style, toolbar);
    // Said whatever is collapsed: that the text is not saved.
    let alarm = move || {
        store.collapsed.get().has(Bar::Header)
            && !matches!(status().as_ref(), "opening" | "saved" | "queued" | "unsaved" | "saving" | "")
    };
    rsx! {
        div {
            style: {move || if matches!(active_pane.get(), BookPane::NoteEditor(_)) { "" } else { "display:none;" }},
            class: "note-editor-pane",
            data-pane: {pane.id.to_string()},

            {preset_menu::render(__scope, state, store, pane, true, schedule_note_save)}
            {header}
            if alarm() {
                div { class: "bar-alarm", role: "status", {move || status_text()} }
            }

            if state.read_only.get() {
                {super::super::plain_list::render_editor_notice(__scope, state, store)}
            }

            div { class: "note-editor-split",
                div { class: "note-editor-body",
                    // A book that can only be read here shows the note and when it
                    // happens, with nothing that would change either (P7d).
                    if state.read_only.get() {
                        div { class: "note-facets",
                            div { class: "note-facet-when-read", {move || time_summary(state, store)} }
                        }
                        div { class: "note-title-read", {move || note_editor_title.get()} }
                    } else {
                        {facet_strip(__scope, state, store, facet_book.clone())}
                        TextInput {
                            label: "Title",
                            value_fn: move || note_editor_title.get(),
                            oninput: move |v: String| {
                                note_editor_title.set(v);
                                schedule_note_save();
                            },
                        }
                    }
                    // Colour and formatting: hidden (CSS, `.is-read-only`) where the book can
                    // only be read.
                    div { class: "note-edit-tools",
                    Space { h: "sm" }
                    Text { size: "sm", weight: "500", "Color" }
                    Space { h: "xs" }
                    div { class: "note-color-picker",
                        for color in ["teal", "blue", "violet", "pink", "red", "orange", "yellow", "green", "gray"] {
                            div {
                                key: color,
                                class: {
                                    let c = color.to_string();
                                    move || {
                                        let selected = note_editor_color.get().as_deref() == Some(&c) ||
                                            (note_editor_color.get().is_none() && c == "teal");
                                        if selected { "note-color-dot selected" } else { "note-color-dot" }
                                    }
                                },
                                style: {
                                    let c = color.to_string();
                                    move || format!("background: var(--rinch-color-{}-6);", c)
                                },
                                onclick: {
                                    let c = color.to_string();
                                    move || {
                                        note_editor_color.set(Some(c.clone()));
                                        schedule_note_save();
                                    }
                                },
                            }
                        }
                    }
                    Space { h: "md" }
                    Text { size: "sm", weight: "500", "Content" }
                    Space { h: "xs" }

                    {toolbar}
                    }

                    {super::super::surface::render_no_text(__scope, pane)}
                    div {
                        class: "editor-content",
                        id: "note-editor-main",
                        data-surface: {pane.id.to_string()},
                        data-mode: "note",
                        data-doc: {move || doc_attr(state, pane)},
                        style: {move || super::super::surface::text_style(
                            pane.id,
                            "min-height: 200px; padding: 12px; border: 1px solid var(--rinch-color-border); border-radius: var(--rinch-radius-sm);",
                        )},
                        Editor {
                            editor: note_handle.get(),
                            content: String::new(),
                        }
                    }
                }

                {context_rail(__scope, state, store)}
            }

            {sigil_menu(__scope, state, book_id)}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_completion_list_stays_in_the_window() {
        let at = |x, y, rows| sigil_menu_place(x, y, 28.0, Some((1000.0, 800.0)), rows);
        assert_eq!(at(300.0, 100.0, 3), "left:300px; top:128px;");
        // Too near the right edge for the widest list: held to it, reaching back to the caret.
        assert_eq!(at(700.0, 100.0, 3), "left:auto; right:8px; min-width:292px; top:128px;");
        assert_eq!(at(980.0, 100.0, 3), "left:auto; right:8px; min-width:200px; top:128px;");
        // No room under the line: above it.
        assert_eq!(at(300.0, 750.0, 3), "left:300px; top:auto; bottom:50px;");
        assert_eq!(sigil_menu_place(30.0, 5.0, 28.0, None, 3), "left:30px; top:33px;");
    }
}
