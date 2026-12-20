//! The timeline page's frame, the filter bar it shares with the binder's Notes, and
//! opening a note.
//!
//! The notes themselves are listed in the binder (P7c), which took over from the Tree
//! view this file used to hold (P7d). What is left here is what the binder does not do:
//! the timeline ([`super::timeline`], and [`super::timeline_spine`] on a phone), under
//! the same filter (`BookState::notes_filter`), so a narrowing made in one shows in the
//! other.

use rinch::prelude::*;
use plotweb_common::{Note, NoteTree};

use crate::api;
use crate::pages::editor_utils;
use crate::store::AppStore;

use super::super::notes_filter::{self, ChipState, Filter, Term, TreeFilter};
use super::super::state::{BookState, PaneState};
use super::super::{stage, surface};
use super::super::BookPane;

/// The filter resolved against the current tree. Recomputed per read rather than cached
/// in a signal: it is a walk over a few hundred notes at most, and a cache would be one
/// more thing that can disagree with the notes it describes.
fn tree_filter(state: BookState, store: AppStore) -> TreeFilter {
    let tree = store.note_tree.get().unwrap_or(NoteTree {
        root_order: Vec::new(),
        children: Default::default(),
        collapsed: Vec::new(),
    });
    notes_filter::apply_to_tree(&store.notes.get(), &tree, &state.notes_filter.get())
}

/// Open a note in `pane`'s editor, in note mode, from whatever names it.
///
/// **This is an exit.** Opening another note ends the editing session of what the pane
/// shows, so the pending debounced edit has to be written out while the pane still names
/// the node the editor model holds (see `pages/book/flush.rs`): first here, and again by
/// [`surface::set_view`] once the note has arrived and the view moves.
///
/// Nothing is shown twice (§8): a note another pane shows is focused there, and one this
/// pane already holds is left as it is.
pub(in crate::pages::book) fn open_note_row(state: BookState, store: AppStore, pane: PaneState, note_id: String) {
    let state = state.at(pane);
    let view = crate::panes_model::View::Node(note_id.clone());
    if let Some(other) = surface::shown_elsewhere(state, pane, &view) {
        stage::shown_there(state, other);
        store.sidebar_open.set(false);
        return;
    }
    if surface::holds(pane, &note_id, surface::Mode::Note) {
        // Still the author's latest open in this pane: another note on its way to it is late.
        pane.begin_request();
        surface::focus(state, pane.id);
        state.notes_selected.set(Some(note_id));
        store.sidebar_open.set(false);
        return;
    }
    if state.split {
        // The pane shows the note at once, as it does a scene: its title and that its text
        // is on the way. (One pane goes on showing what it did until the text is here.)
        if surface::still_shows(pane, &note_id, surface::Mode::Note) {
            super::super::flush::flush_surface(state, store, pane);
        } else if let crate::panes_model::Opened::Refused =
            surface::set_view(state, store, pane, BookPane::NoteEditor(note_id.clone()))
        {
            return;
        }
        state.notes_selected.set(Some(note_id.clone()));
        load_note(state, store, pane, note_id);
        store.sidebar_open.set(false);
        return;
    }
    super::super::flush::flush_surface(state, store, pane);
    state.notes_selected.set(Some(note_id.clone()));
    if surface::still_shows(pane, &note_id, surface::Mode::Note) {
        // Shown already, its editor attached to nothing: the view does not move.
        load_note(state, store, pane, note_id);
    } else {
        load_note_then(state, store, pane, note_id, true);
    }
    store.sidebar_open.set(false);
}

/// Load note `note_id` into `pane`, which shows it already: the structure arrived late,
/// or the right to edit changed ([`surface::reopen`]).
pub(in crate::pages::book) fn load_note(state: BookState, store: AppStore, pane: PaneState, note_id: String) {
    // The pane shows the note, so no save may name it until it is loaded again.
    // Nor may anything be typed: what is fetched replaces it.
    pane.loaded.set(None);
    crate::local_store::hold_for_text(pane.id, &pane.handle.get());
    // The title field is the note's from now on: what is typed in it before the text is here
    // is the note's new title.
    if state.split {
        pane.note_status.set("saved");
    }
    load_note_then(state, store, pane, note_id, false);
}

/// Fetch the note and load it into `pane`. With `show`, the pane is switched to it once it
/// has arrived (today's timing: until then the pane goes on showing what it showed, and
/// its editor goes on holding that, so nothing typed meanwhile is lost); a failed fetch
/// leaves the pane as it was.
fn load_note_then(state: BookState, store: AppStore, pane: PaneState, note_id: String, show: bool) {
    // As the page, for the reason `chapters::load_chapter` gives.
    state.owner.run(|| fetch_note(state, store, pane, note_id, show));
}

fn fetch_note(state: BookState, store: AppStore, pane: PaneState, note_id: String, show: bool) {
    let bid = state.bid_signal.get();
    let request = pane.begin_request();
    let bid_open = bid.clone();
    api::get::<Note>(
        &format!("/api/books/{}/notes/{}", bid, note_id),
        move |result| {
            if !state.live() {
                return;
            }
            // Another open in this pane since, or (P10c) the pane closed: late.
            if !pane.is_request(request) || state.pane(pane.id).is_none() {
                return;
            }
            // A note made on this device (its project not pushed yet), or the server out
            // of reach: open it from what this device has (phase P, P3).
            let result = match result {
                Err(_) if crate::local_book::is_project(&bid_open) => store
                    .notes
                    .get()
                    .into_iter()
                    .find(|n| n.id == note_id)
                    // A chapter-local note (a binder book's, P7c) made here.
                    .or_else(|| crate::local_book::node_as_note(&bid_open, &note_id))
                    .ok_or(()),
                other => other.map_err(|_| ()),
            };
            if result.is_err() {
                crate::local_book::notice(super::chapters::COULD_NOT_OPEN);
                // Unless the pane goes on showing a node of its own, still attaching.
                if pane.loaded.get().is_none() {
                    crate::local_store::text_did_not_come(pane.id);
                }
            }
            if let Ok(note) = result {
                if show {
                    // The view moves now: what the pane showed is written out first.
                    match surface::set_view(state, store, pane, BookPane::NoteEditor(note_id.clone())) {
                        crate::panes_model::Opened::Placed(_) => {}
                        // Another pane shows it by now, or (this pane) it is loaded.
                        _ if pane.loaded.get().as_deref() == Some(note_id.as_str()) => return,
                        crate::panes_model::Opened::Focused(p) if p != pane.id => return,
                        _ => {}
                    }
                } else if !surface::still_shows(pane, &note_id, surface::Mode::Note) {
                    return;
                }
                // This device's project is the truth for both: the server may not have
                // heard of a rename made here yet.
                let (title, color) = crate::local_project::note_heading(&bid_open, &note_id)
                    .unwrap_or((note.title, note.color));
                // Typed in the fields while the text was on its way: that stays, to be saved.
                let saved = pane.note_heading_saved.get();
                let typed = (pane.note_title.get(), pane.note_color.get());
                pane.show_note_heading(title, color);
                if !show {
                    if typed.0 != saved.0 {
                        pane.note_title.set(typed.0);
                    }
                    if typed.1 != saved.1 {
                        pane.note_color.set(typed.1);
                    }
                }

                // Load into the editor model (synchronous). Legacy-tolerant:
                // DocNode JSON if it parses, else the legacy raw-HTML path (notes were
                // stored as HTML).
                pane.dirty.set(false);
                pane.text_edited.set(false);
                pane.loaded.set(Some(note_id.clone()));
                let handle = pane.handle.get();
                editor_utils::load_note_content(&handle, &note.content);
                handle.set_dark_mode(store.dark_mode.get());

                // Local-first (deliverable 2): back this note body with a durable
                // Automerge doc (`note:{id}`) — the body-CRDT mirror of the chapter
                // path. Additive/dual-write.
                crate::local_store::attach_note(
                    pane.id,
                    handle.clone(),
                    bid.clone(),
                    note_id.clone(),
                    note.content.clone(),
                );
                if pane.heading_edited() {
                    surface::schedule_note_save(state, store, pane);
                }
            }
        },
    );
}

// ── The filter bar ───────────────────────────────────────────────────────────

/// One chip, flattened so the `rsx!` loop body is a single element — the macro only
/// carries attributes for a loop whose body is the element itself.
#[derive(Clone, PartialEq)]
struct ChipRow {
    key: String,
    label: String,
    op: &'static str,
    state: &'static str,
    title: String,
    term: Term,
}

fn chip_rows(state: BookState, store: AppStore) -> Vec<ChipRow> {
    let filter = state.notes_filter.get();
    notes_filter::chips_for(&store.notes.get())
        .into_iter()
        .map(|term| {
            let chip = filter.state_of(&term);
            ChipRow {
                key: term.key(),
                label: term.label(),
                op: chip.op(),
                state: chip.css(),
                title: match chip {
                    ChipState::Off => format!("{} — click to require it", term.label()),
                    other => format!("{} {}", other.label(), term.label()),
                },
                term,
            }
        })
        .collect()
}

/// What the filter currently says, in words.
///
/// The chips carry an operator glyph each, which is enough to read one chip and not
/// enough to read five. This is the sentence version — and it is where "any of" earns
/// its name, because it is the only state whose members have to be named together.
fn filter_summary(state: BookState, store: AppStore) -> String {
    let filter = state.notes_filter.get();
    let shown = tree_filter(state, store);
    let total = store.notes.get().len();
    let mut out = if filter.is_empty() {
        format!("{} note{}", total, if total == 1 { "" } else { "s" })
    } else {
        format!("{} of {} notes", shown.matched, total)
    };
    let clause = |label: &str, state: ChipState| {
        let terms = filter.terms_in(state);
        if terms.is_empty() {
            return String::new();
        }
        let names: Vec<String> = terms.iter().map(|t| t.label()).collect();
        format!(" \u{b7} {label} {}", names.join(", "))
    };
    out.push_str(&clause("must", ChipState::Must));
    out.push_str(&clause("any of", ChipState::AnyOf));
    out.push_str(&clause("without", ChipState::Without));
    out
}

pub(in crate::pages::book) fn render_filter_bar(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        div { class: "notes-filter",
            div { class: "notes-filter-chips",
                for row in chip_rows(state, store) {
                    div {
                        key: {row.key.clone()},
                        class: "fchip",
                        data-state: {row.state},
                        title: {row.title.clone()},
                        onclick: {
                            let term = row.term.clone();
                            move || {
                                let next = state.notes_filter.get().cycled(&term);
                                state.notes_filter.set(next);
                            }
                        },
                        span { class: "op", {row.op} }
                        span { class: "lbl", {row.label.clone()} }
                    }
                }
                if !state.notes_filter.get().is_empty() {
                    div {
                        class: "notes-filter-clear",
                        onclick: move || state.notes_filter.set(Filter::cleared()),
                        "clear"
                    }
                }
            }
            div { class: "notes-filter-status", {move || filter_summary(state, store)} }
        }
    }
}

// ── The timeline page ────────────────────────────────────────────────────────

/// Render the timeline page (CSS toggle — every pane stays mounted, see `panes/mod.rs`).
pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let active_pane = pane.view;
    let BookState { ghost_visible, ghost_pos, ghost_label, ghost_color, .. } = state;
    // Anything to draw: a note, or a scene (P8c: a book can have dated scenes and no
    // notes).
    let anything = move || !store.notes.get().is_empty() || super::timeline::has_scenes(state, store);
    let back = move || super::super::scene_nav::back_to_scene(state, store);
    let root = rsx! {
        div {
            class: "notes-pane",
            id: "timeline-pane",
            style: {move || if matches!(active_pane.get(), BookPane::Timeline) { "" } else { "display:none;" }},

            div { class: "notes-pane-header",
                div { class: "notes-pane-title",
                    // Opened from a scene's When chip: back to it (P8c).
                    if super::super::scene_nav::back_title(state, store).is_some() {
                        div {
                            class: "tl-back",
                            id: "timeline-back",
                            role: "button",
                            tabindex: "0",
                            aria-label: {move || format!("Back to {}", super::super::scene_nav::back_title(state, store).unwrap_or_default())},
                            onclick: back,
                            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                                if e.key == "Enter" || e.is_space() {
                                    back();
                                    return true;
                                }
                                false
                            },
                            {move || format!("\u{2190} {}", super::super::scene_nav::back_title(state, store).unwrap_or_default())}
                        }
                    }
                    Title { order: 3, "Timeline" }
                }
                div { class: "notes-pane-header-actions",
                    // The book's calendar lives with the notes it dates. A quiet text
                    // button, because a book on the default calendar never needs it.
                    div { id: "notes-calendar", style: "display: contents;",
                        Button {
                            size: "sm",
                            variant: "subtle",
                            color: "gray",
                            onclick: move || super::calendar::open_calendar(state, store),
                            "Calendar"
                        }
                    }
                }
            }

            {render_filter_bar(__scope, state, store)}

            if !anything() {
                div { class: "notes-empty",
                    Text { color: "dimmed", "No notes yet. Add one with the + beside Notes in the binder; give it a date, and it shows here." }
                }
            }

            // Both the desktop drawing and the phone spine are mounted together; only
            // CSS (`.tl` / `.tl-spine`, the `@media (max-width: 768px)` rule in
            // `pages/book/css.rs`) decides which one shows. See
            // `panes::timeline_spine`'s module header for why this is a CSS flag
            // rather than a Rust-side width check.
            if anything() {
                {super::timeline::render(__scope, state, store)}
                {super::timeline_spine::render(__scope, state, store)}
            }

            // Floating drag ghost — follows the cursor during a drag.
            // Positioned imperatively from ondragmove via signals; a
            // reactive style binding is fine (only node swaps must use
            // if/match). pointer-events:none so it never eats events.
            div {
                class: "note-drag-ghost",
                style: {move || {
                    let (x, y) = ghost_pos.get();
                    let display = if ghost_visible.get() { "block" } else { "none" };
                    format!(
                        "display: {}; left: {}px; top: {}px; --note-color: var(--rinch-color-{}-6);",
                        display, x, y, ghost_color.get(),
                    )
                }},
                {move || ghost_label.get()}
            }
        }
    };
    // Its scroll place and its ticks, for Back and the When chip (P8c).
    super::super::scene_nav::remember_timeline(&root);
    root
}
