//! The binder (phase P, P7c/P7d; `docs/phase-p7-binder.md` §1): the sidebar of every book
//! (`Book::binder`; one whose binder is not on opens read-only, `plain_list`). One tree of manuscripts and notes, with the
//! trash at the bottom. Rows open by role (decision 2), drag with the notes tree's
//! geometry (`binder_model::zone_at`), and every row has a ⋯ menu with **Move to…**, so
//! nothing needs a gesture. On a phone the sidebar is a bottom sheet (`css.rs`).
//!
//! Every write is a `crate::local_project::binder_*` op on this device's copy of the
//! project; the view re-renders from `store.binder`, which `local_book` rebuilds after
//! each one.
//!
//! Interactive controls (twist, ⋯, menu) are siblings of the draggable row, never
//! inside it: rinch dispatches a click inside a draggable on the drag source (see
//! `panes/notes.rs`).

use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use plotweb_common::tree::NOTES_ROOT;
use plotweb_crdt::project::binder::NewNode;

use crate::binder_model::{self, Area, BinderRow, Drop, NoDrop, Opens, Target, Zone};
use crate::panes_model::View;
use crate::store::AppStore;

use super::stage::{self, How};
use super::state::{BookState, PaneState};
use super::surface::Move;
use super::BookPane;

/// The toast under the binder: what a move or delete did, with its Undo.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Toast {
    pub text: String,
    pub undo: Option<Undo>,
}

/// How to take back the last binder edit.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Undo {
    /// Move `id` back to `index` under `parent`, and take off the roles the move gave
    /// (`roles`: [`plotweb_crdt::project::binder::Moved::roles_given`]; only those still
    /// held as given), in one change.
    MoveBack { id: String, parent: String, index: usize, roles: crate::local_project::GivenRoles },
    /// Bring `id` back out of the trash.
    Restore { id: String },
    /// Put `id` back in the trash (it was restored, by Restore or a drag), and take off
    /// the roles the restore gave (still held as given), in one change.
    Delete { id: String, roles: crate::local_project::GivenRoles },
    /// Give a note, or a scene, the date it had before the timeline gave it another.
    NoteWhen { id: String, was: Option<plotweb_common::TimeSpan> },
    SceneWhen { id: String, was: Option<plotweb_common::TimeSpan> },
    /// Put an event back in the one it was in (or in none).
    EventParent { id: String, was: Option<String> },
}

const TOAST_MS: u32 = 8000;

fn bid(state: BookState) -> String {
    state.bid_signal.get()
}

/// Say `text` in the binder's toast (replacing any), with an Undo if given.
pub(super) fn toast(state: BookState, text: String, undo: Option<Undo>) {
    state.binder_toast.set(Some(Toast { text, undo }));
    state.binder_toast_gen.update(|g| *g += 1);
    let toast_gen = state.binder_toast_gen.get();
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(TOAST_MS, move || {
            if state.binder_toast_gen.is_alive() && state.binder_toast_gen.get() == toast_gen {
                state.binder_toast.set(None);
            }
        })
    });
}

fn run_undo(state: BookState, store: AppStore, undo: Undo) {
    let b = bid(state);
    state.binder_toast.set(None);
    match undo {
        Undo::MoveBack { id, parent, index, roles } => {
            crate::local_project::binder_move_back(&b, &id, &parent, index, &roles);
        }
        Undo::NoteWhen { id, was } => {
            super::panes::note_editor::write_note_time(store, &b, &id, Some(was), None);
        }
        Undo::SceneWhen { id, was } => {
            super::panes::timeline::set_scene_when(state, &id, was);
        }
        Undo::EventParent { id, was } => {
            super::panes::note_editor::write_event_parent(store, &b, &id, was);
        }
        Undo::Restore { id } => {
            crate::local_project::binder_restore(&b, &id);
        }
        Undo::Delete { id, roles } => {
            crate::local_project::binder_delete_back(&b, &id, &roles);
        }
    }
}

/// Where `id` sits now (parent, index), for an Undo.
fn place_of(book: &str, id: &str) -> Option<(String, usize)> {
    crate::local_book::with_open_project(book, |p| {
        let tree = p.tree();
        let parent = tree.parent(id)?.clone();
        let index = tree.children(parent.as_str()).iter().position(|c| c.as_str() == id)?;
        Some((parent.0, index))
    })
    .flatten()
}

fn is_trashed(book: &str, id: &str) -> bool {
    crate::local_book::with_open_project(book, |p| p.tree().is_deleted(id)).unwrap_or(false)
}

/// The words a row carries (its included text), for the "Moved out" toast.
fn row_words(store: AppStore, row: &BinderRow) -> u64 {
    binder_model::words_of(&row.counted, &store.word_counts.get())
}

fn manuscript_title(store: AppStore) -> impl Fn(&plotweb_common::tree::NodeId) -> String {
    let view = store.binder.get();
    move |id| {
        view.as_ref()
            .and_then(|v| v.row(id.as_str()).map(|r| r.title.clone()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "the manuscript".to_string())
    }
}

/// Move `id` under `parent` at `index` and tell the author what it did (§1.6).
pub(super) fn move_and_tell(state: BookState, store: AppStore, id: &str, parent: &str, index: usize) {
    let b = bid(state);
    let before = place_of(&b, id);
    let was_trashed = is_trashed(&b, id);
    let row = store.binder.get().and_then(|v| v.row(id).cloned());
    let words = row.as_ref().map(|r| row_words(store, r)).unwrap_or(0);
    let Some(moved) = crate::local_project::binder_move(&b, id, parent, index) else {
        return;
    };
    let roles = crate::local_project::given_roles(&moved.roles_given);
    let undo = if was_trashed {
        Some(Undo::Delete { id: id.to_string(), roles })
    } else {
        before.map(|(parent, index)| Undo::MoveBack { id: id.to_string(), parent, index, roles })
    };
    // A move within the manuscript says nothing (§1.6).
    if let Some(text) = binder_model::move_message(&moved, words, manuscript_title(store)) {
        toast(state, text, undo);
    }
}

/// Delete `id` to the trash, with an Undo (decision 3: no confirmation).
pub(super) fn delete_and_tell(state: BookState, store: AppStore, id: &str) {
    let b = bid(state);
    let title = store
        .binder
        .get()
        .and_then(|v| v.row(id).map(|r| r.title.clone()))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled".to_string());
    // Whatever is open from inside it is saved first (its pending text would otherwise
    // be written after its node is in the trash), then closed with it.
    let leaving: Vec<_> = state.all_panes().into_iter().filter(|p| open_inside(state, *p, id)).collect();
    for pane in &leaving {
        super::flush::flush_surface(state, store, *pane);
    }
    if crate::local_project::binder_delete(&b, id) {
        // Each pane that showed it goes back to the manuscript view (written out above).
        // (with several, its pane is empty and says why: §2.4).
        for pane in leaving {
            stage::after_delete(state, store, pane, &title);
        }
        toast(state, format!("{title} moved to the trash."), Some(Undo::Restore { id: id.to_string() }));
    }
}

fn restore_and_tell(state: BookState, id: &str) {
    let b = bid(state);
    if let Some(roles) = crate::local_project::binder_restore(&b, id) {
        toast(state, "Restored.".to_string(), Some(Undo::Delete { id: id.to_string(), roles }));
    }
}

/// Whether `pane`'s editor shows `id` or something under it.
fn open_inside(state: BookState, pane: super::state::PaneState, id: &str) -> bool {
    let Some(open) = pane.node() else { return false };
    open == id
        || crate::local_book::with_open_project(&bid(state), |p| p.tree().is_descendant(&open, id)).unwrap_or(false)
}

/// Open a row: the manuscript view, the chapter editor (a node with a role) or the note
/// editor (none), decision 2.
///
/// Where `how` says (§3.2), through the openers, which flush the pane first and open
/// nothing twice (§8).
pub(super) fn open_row(state: BookState, store: AppStore, id: &str, opens: Opens, how: How) {
    state.binder_menu.set(None);
    let view = match opens {
        Opens::Manuscript => View::Manuscript(Some(id.to_string())),
        Opens::Chapter | Opens::Note => View::Node(id.to_string()),
    };
    let Some(pane) = stage::place(state, store, &view, how) else { return };
    let state = state.at(pane);
    // Opened from here, the editor's back arrow goes where it always did (a caller that
    // opens a scene from the timeline or a note sets its own return after, P8c).
    pane.scene_return.set(None);
    match opens {
        Opens::Manuscript if state.split => {
            stage::show_view(state, store, pane, &view, Move::Open);
            store.sidebar_open.set(false);
        }
        Opens::Manuscript => {
            // Written out before the open manuscript changes under it (its fonts, §5.2).
            super::flush::flush_surface(state, store, pane);
            // This manuscript's view (P9c, §5.1): it is the open one now.
            super::open_ms::open(state, store, id);
            super::surface::set_view(state, store, pane, BookPane::Chapters);
            store.sidebar_open.set(false);
        }
        Opens::Chapter => {
            super::panes::chapters::do_switch_chapter(state, store, pane, id);
            // Desktop: give the prose the keyboard once the chapter is opened.
            // Nothing else does, so typing straight after picking a chapter went
            // to the list row that was clicked and was dropped until the author
            // also clicked into the text. A tick later so the pane switch has
            // landed; skipped on web, where focusing the editor would raise the
            // soft keyboard on a phone just for opening a chapter.
            #[cfg(not(target_arch = "wasm32"))]
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(0, move || {
                    if state.live() && pane.scene().is_some() && state.focused().id == pane.id {
                        pane.handle.get().focus();
                    }
                })
            });
        }
        Opens::Note => {
            store.sidebar_open.set(false);
            pane.note_return.set(BookPane::Chapters);
            super::panes::notes::open_note_row(state, store, pane, id.to_string());
        }
    }
}

/// Make a node and start renaming it.
fn create_and_rename(state: BookState, store: AppStore, parent: &str, what: NewNode, title: &str) {
    let b = bid(state);
    if let Some(id) = crate::local_project::binder_create(&b, parent, usize::MAX, title, what) {
        // Unfold the parent so the new row shows.
        if parent != NOTES_ROOT {
            crate::local_project::binder_set_collapsed(&b, parent, false);
        }
        state.binder_rename_text.set(title.to_string());
        state.binder_renaming.set(Some(id));
        let _ = store;
    }
}

fn commit_rename(state: BookState, store: AppStore) {
    let Some(id) = state.binder_renaming.get() else { return };
    state.binder_renaming.set(None);
    let title = state.binder_rename_text.get().trim().to_string();
    if title.is_empty() {
        return;
    }
    let b = bid(state);
    crate::local_project::binder_rename(&b, &id, &title);
    // The open editor's title follows (in whichever pane shows it), and a title typed
    // there a moment ago, its save still waiting, is not written over this one.
    for pane in state.all_panes() {
        match pane.view.get() {
            BookPane::Editor(open) if open == id => {
                if let Some(h) = pane.title_timer.get() {
                    rinch_core::clear_timeout(h);
                    pane.title_timer.set(None);
                }
                pane.title_edit.set(None);
                pane.title.set(title.clone());
            }
            BookPane::NoteEditor(open) if open == id => {
                pane.note_title.set(title.clone());
                pane.note_heading_saved.update(|saved| saved.0 = title.clone());
            }
            _ => {}
        }
    }
    let _ = store;
}

// ── Drag and drop ────────────────────────────────────────────────────────────

fn drop_now(state: BookState, store: AppStore) {
    let dragged = state.binder_drag.get();
    let target = state.binder_drop.get();
    state.binder_drag.set(None);
    state.binder_drop.set(None);
    let (Some(dragged), Some(target)) = (dragged, target) else { return };
    let b = bid(state);
    // While the manuscript filter is on, a drop among its rows is refused (§5).
    let filtering = super::ms_filter::active(state, store);
    let plan = crate::local_book::with_open_project(&b, |p| {
        binder_model::plan_drop_filtered(&p.tree(), &dragged, &target, filtering)
    });
    match plan {
        Some(Ok(Drop::Move { parent, index })) => move_and_tell(state, store, &dragged, &parent, index),
        Some(Ok(Drop::Delete)) => delete_and_tell(state, store, &dragged),
        Some(Err(NoDrop(Some(text)))) => toast(state, text.to_string(), None),
        _ => {}
    }
}

/// Whether a drop on `target` would be shown (into itself shows nothing, and nor does a
/// row of the manuscript while the filter is on: the drop is refused).
fn highlight(state: BookState, store: AppStore, target: &Target) -> bool {
    let Some(dragged) = state.binder_drag.get() else { return false };
    let filtering = super::ms_filter::active(state, store);
    crate::local_book::with_open_project(&bid(state), |p| {
        let plan = binder_model::plan_drop_filtered(&p.tree(), &dragged, target, filtering);
        !matches!(plan, Err(NoDrop(None))) && !(filtering && plan == Err(NoDrop(Some(binder_model::FILTER_DRAG))))
    })
    .unwrap_or(false)
}

fn row_class(state: BookState, store: AppStore, row: &BinderRow) -> String {
    let mut cls = String::from("brow-wrap");
    if row.opens == Opens::Manuscript {
        cls.push_str(" ms");
    }
    if row.dimmed {
        cls.push_str(" ex");
    }
    if row.area == Area::Trash {
        cls.push_str(" gone");
    }
    // What the focused pane shows (§3.1: the binder marks the focused pane's node).
    let open = match state.focused().view.get() {
        BookPane::Editor(id) | BookPane::NoteEditor(id) => Some(id),
        // Only the open manuscript's row (P9c): the view shows that one alone.
        BookPane::Chapters => store_root(row).filter(|root| super::open_ms::is_open(state, store, root)),
        _ => None,
    };
    if open.as_deref() == Some(row.id.as_str()) {
        cls.push_str(" sel");
    } else if state.split && shown_beside(state, row) {
        cls.push_str(" beside");
    }
    if state.binder_drag.get().as_deref() == Some(row.id.as_str()) {
        cls.push_str(" dragging");
    }
    if let Some(Target::Row(id, zone)) = state.binder_drop.get()
        && id == row.id
        && highlight(state, store, &Target::Row(id.clone(), zone))
    {
        cls.push_str(match zone {
            Zone::Before => " db",
            Zone::After => " da",
            Zone::Into => " di",
        });
    }
    cls
}

/// Whether a pane other than the focused one shows `row` (§3.4: every row some pane shows
/// is marked, the focused pane's strongly).
fn shown_beside(state: BookState, row: &BinderRow) -> bool {
    let view = match row.opens {
        Opens::Manuscript => View::Manuscript(Some(row.id.clone())),
        Opens::Chapter | Opens::Note => View::Node(row.id.clone()),
    };
    state.layout.with(|l| l.find(&view)).is_some()
}

fn store_root(row: &BinderRow) -> Option<String> {
    (row.opens == Opens::Manuscript).then(|| row.id.clone())
}

/// What an event's mark says on hover: when it happens, in the project's calendar.
fn event_tip(store: AppStore, id: &str) -> String {
    let notes = store.notes.get();
    let calendar = super::panes::calendar::book_calendar(store);
    notes
        .iter()
        .find(|n| n.id == id)
        .and_then(|n| super::notes_filter::span_label(n, &notes, &calendar))
        .unwrap_or_else(|| "Event".to_string())
}

fn icon_for(row: &BinderRow) -> TablerIcon {
    match row.opens {
        Opens::Manuscript => TablerIcon::Book,
        _ if row.has_children => TablerIcon::Folder,
        Opens::Chapter => TablerIcon::FileText,
        Opens::Note => TablerIcon::File,
    }
}

// ── Rows ─────────────────────────────────────────────────────────────────────

fn render_row(__scope: &mut RenderScope, state: BookState, store: AppStore, row: BinderRow) -> NodeHandle {
    let id = row.id.clone();
    let rid = Signal::new(row.id.clone());
    let row_sig = Signal::new(row.clone());
    let indent = 8 + row.depth * 14;
    let opens = row.opens;
    let counted = row.counted.clone();
    let show_words = row.included || row.opens == Opens::Manuscript;
    let numeral = row.numeral.map(|n| n.to_string()).unwrap_or_default();
    let tip = row.recovered.clone().map(|why| format!("Recovered: {why}")).unwrap_or_default();
    let role_tip = match (&row.role, row.beyond_stack) {
        (Some(role), true) => format!(
            "{role}: nested deeper than the level stack goes, so it takes its last level. Set the levels in the manuscript view."
        ),
        (Some(role), false) => role.clone(),
        (None, _) => String::new(),
    };
    // Role, then the card's status and POV (P8b, Q6 (a)).
    let row_tip = row.tip();
    let dot = row.status.as_ref().map(|s| format!("bdot {}", s.tone.class()));
    let dot_aria = row.status.as_ref().map(|s| format!("Status: {}", s.label)).unwrap_or_default();
    let in_trash = row.area == Area::Trash;
    let has_children = row.has_children;
    let collapsed = row.collapsed;
    let twist = if has_children && !in_trash { if collapsed { "\u{25b8}" } else { "\u{25be}" } } else { "" };
    // Every row drags, the manuscript root too: dropping it anywhere is refused with
    // its reason (§1.6), and a trashed row dragged out is restored.
    let draggable = "true";
    let title_text = if row.title.is_empty() { "Untitled".to_string() } else { row.title.clone() };
    let more_label = format!("More: {title_text}");
    rsx! {
        div {
            class: {move || row_class(state, store, &row_sig.get())},
            style: {format!("--ind: {indent}px;")},
            data-id: {id.clone()},

            span {
                class: "btw",
                onclick: move || {
                    if has_children && !in_trash {
                        crate::local_project::binder_set_collapsed(&bid(state), &rid.get(), !collapsed);
                    }
                },
                {twist}
            }

            if state.binder_renaming.get().as_deref() == Some(rid.get().as_str()) {
                {super::panes::chapters::inline_title_input(
                    __scope,
                    "Title",
                    state.binder_rename_text,
                    move || commit_rename(state, store),
                    move || state.binder_renaming.set(None),
                )}
            } else {
                div {
                    class: "brow",
                    title: {row_tip.clone()},
                    draggable: draggable,
                    ondragstart: move || {
                        state.binder_menu.set(None);
                        state.binder_drag.set(Some(rid.get()));
                        // The same drag opens the row on a pane (P10e, §5.2); a trashed one
                        // only comes out of the trash.
                        if !in_trash {
                            stage::drag_started(state, &rid.get(), opens);
                        }
                    },
                    ondragover: move || {
                        let ctx = rinch_core::events::get_click_context();
                        let zone = binder_model::zone_at(ctx.relative_y() as f64, ctx.element_height as f64);
                        let target = Target::Row(rid.get(), zone);
                        if state.binder_drop.get().as_ref() != Some(&target) {
                            state.binder_drop.set(Some(target));
                        }
                    },
                    ondragenter: move || {
                        state.binder_drop.set(Some(Target::Row(rid.get(), Zone::Into)));
                    },
                    ondragleave: move || {
                        if matches!(state.binder_drop.get(), Some(Target::Row(ref r, _)) if *r == rid.get()) {
                            state.binder_drop.set(None);
                        }
                    },
                    ondrop: move || drop_now(state, store),
                    ondragend: move || {
                        state.binder_drag.set(None);
                        state.binder_drop.set(None);
                        stage::drag_ended(state);
                    },
                    onclick: move || {
                        if !in_trash {
                            open_row(state, store, &rid.get(), opens, How::pressed());
                        }
                    },

                    span { class: "bico", {render_tabler_icon(__scope, icon_for(&row), TablerIconStyle::Outline)} }
                    span { class: "bnum", {numeral.clone()} }
                    span { class: "btitle", {title_text.clone()} }
                    if row.beyond_stack {
                        span { class: "bhint", title: {role_tip.clone()}, "\u{2193}" }
                    }
                    if row.entity {
                        span { class: "bfacet entity", title: "Entity", "\u{25cf}" }
                    }
                    if row.event {
                        span { class: "bfacet event", title: {move || event_tip(store, &rid.get())}, "\u{2501}" }
                    }
                    if row.recovered.is_some() {
                        span { class: "bpill", title: {tip.clone()}, "recovered" }
                    }
                    if dot.is_some() {
                        span { class: {dot.clone().unwrap_or_default()}, title: {row_tip.clone()}, role: "img", aria-label: {dot_aria.clone()} }
                    }
                    if show_words {
                        span { class: "bw",
                            {move || {
                                let n = binder_model::words_of(&counted, &store.word_counts.get());
                                super::panes::chapters::abbreviate_word_count(n)
                            }}
                        }
                    }
                }
            }

            if in_trash {
                // A manuscript's versions can be read while it is in the trash (P9d, §3.2).
                if opens == Opens::Manuscript {
                    span {
                        class: "brestore",
                        title: "History",
                        onclick: move || super::manuscripts::open_history(state, store, &rid.get()),
                        "History"
                    }
                }
                span {
                    class: "brestore",
                    title: "Restore",
                    onclick: move || restore_and_tell(state, &rid.get()),
                    "Restore"
                }
            } else {
                span {
                    class: "bmore",
                    title: "More",
                    // Its way into the panes is by keyboard too (P10e, §5.3).
                    role: "button",
                    tabindex: "0",
                    aria-label: {more_label.clone()},
                    onclick: move || toggle_menu(state, &rid.get()),
                    onkeydown: move |e: &KeyEventData| activates(e) && { toggle_menu(state, &rid.get()); true },
                    {render_tabler_icon(__scope, TablerIcon::Dots, TablerIconStyle::Outline)}
                }
            }

            if state.binder_menu.get().as_deref() == Some(rid.get().as_str()) {
                {render_menu(__scope, state, store, row_sig.get())}
            }
        }
    }
}

/// Open row `id`'s ⋯ menu, or close it.
fn toggle_menu(state: BookState, id: &str) {
    state.binder_menu.update(|m| {
        *m = if m.as_deref() == Some(id) { None } else { Some(id.to_string()) };
    });
}

/// A menu item's key: Enter or Space is its click.
fn activates(e: &KeyEventData) -> bool {
    e.key == "Enter" || e.is_space()
}

/// The ⋯ menu (§1.2, §1.6, §1.7).
fn render_menu(__scope: &mut RenderScope, state: BookState, store: AppStore, row: BinderRow) -> NodeHandle {
    let rid = Signal::new(row.id.clone());
    let is_root = row.opens == Opens::Manuscript;
    let in_manuscript = matches!(row.area, Area::Manuscript(_));
    let levels = store.binder.get().map(|v| v.levels_for(&row.id)).unwrap_or_default();
    let role = row.role.clone();
    let excluded = row.excluded;
    let numbered = row.numbered;
    let recovered = row.recovered.is_some();
    let opens = row.opens;
    let close = move || state.binder_menu.set(None);
    let exclude_label = if excluded { "Include" } else { "Exclude" };
    let number_label = if numbered { "Don't number" } else { "Number" };
    let none_class = if role.is_none() { "bmi sub on" } else { "bmi sub" };
    let has_role = role.is_some();
    // An included node always has a role (the ops refuse to take it off): no "None".
    let may_drop_role = !row.included;
    let role_items: Vec<(String, bool)> = levels
        .iter()
        .map(|l| (l.clone(), role.as_deref() == Some(l.as_str())))
        .collect();
    let section_label = if in_manuscript || is_root {
        levels.get(if is_root { 0 } else { (row.depth).min(levels.len().saturating_sub(1)) })
            .map(|l| format!("New {} inside", l.to_lowercase()))
            .unwrap_or_else(|| "New inside".to_string())
    } else {
        "New note inside".to_string()
    };
    // Every drop on a pane has its way here too (P10e, §5.3): a new pane beside the focused
    // one while there is room for it, or beside what is being written.
    let room = if state.split { stage::room(state, state.focused().id) } else { Default::default() };
    let open_in = move |how: How| {
        close();
        open_row(state, store, &rid.get(), opens, how);
    };
    let menu = rsx! {
        div { class: "bmenu", role: "menu",
            if !is_root {
                div {
                    class: "bmi", role: "menuitem", tabindex: "0",
                    onclick: move || { close(); open_row(state, store, &rid.get(), opens, How::pressed()); },
                    onkeydown: move |e: &KeyEventData| activates(e) && { open_in(How::keyed(e)); true },
                    "Open"
                }
            }
            if state.split && (room.right || room.below) {
                div { class: "bmh", "Open in new pane" }
                if room.right {
                    div {
                        class: "bmi sub", role: "menuitem", tabindex: "0", aria-label: "Open in new pane: right",
                        onclick: move || open_in(How::Edge(false)),
                        onkeydown: move |e: &KeyEventData| activates(e) && { open_in(How::Edge(false)); true },
                        "Right"
                    }
                }
                if room.below {
                    div {
                        class: "bmi sub", role: "menuitem", tabindex: "0", aria-label: "Open in new pane: below",
                        onclick: move || open_in(How::Edge(true)),
                        onkeydown: move |e: &KeyEventData| activates(e) && { open_in(How::Edge(true)); true },
                        "Below"
                    }
                }
            }
            if state.split {
                div {
                    class: "bmi", role: "menuitem", tabindex: "0",
                    onclick: move || open_in(How::Beside),
                    onkeydown: move |e: &KeyEventData| activates(e) && { open_in(How::Beside); true },
                    "Open beside"
                }
            }
            div {
                class: "bmi",
                onclick: move || {
                    close();
                    let r = rid.get();
                    let title = store.binder.get().and_then(|v| v.row(&r).map(|x| x.title.clone())).unwrap_or_default();
                    state.binder_rename_text.set(title);
                    state.binder_renaming.set(Some(r));
                },
                "Rename"
            }
            div {
                class: "bmi",
                onclick: move || {
                    close();
                    let what = if in_manuscript || is_root { NewNode::Section } else { NewNode::Note };
                    create_and_rename(state, store, &rid.get(), what, "Untitled");
                },
                {section_label}
            }
            if in_manuscript && !is_root {
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        create_and_rename(state, store, &rid.get(), NewNode::Note, "Note");
                    },
                    "New note here"
                }
            }
            if !is_root {
                div { class: "bmi", onclick: move || { close(); state.binder_move_to.set(Some(rid.get())); }, "Move to\u{2026}" }
            }
            if in_manuscript && !is_root {
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        move_and_tell(state, store, &rid.get(), NOTES_ROOT, usize::MAX);
                    },
                    "Cut to notes"
                }
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        crate::local_project::binder_set_excluded(&bid(state), &rid.get(), !excluded);
                    },
                    {exclude_label}
                }
            }
            if !is_root {
                div { class: "bmh", "Role" }
                for item in role_items.clone() {
                    div {
                        key: item.0.clone(),
                        class: if item.1 { "bmi sub on" } else { "bmi sub" },
                        onclick: {
                            let level = item.0.clone();
                            move || {
                                close();
                                crate::local_project::binder_set_role(&bid(state), &rid.get(), Some(&level));
                            }
                        },
                        {item.0.clone()}
                    }
                }
                if may_drop_role {
                    div {
                        class: none_class,
                        onclick: move || {
                            close();
                            crate::local_project::binder_set_role(&bid(state), &rid.get(), None);
                        },
                        "None (a note)"
                    }
                }
            }
            if in_manuscript && !is_root && has_role {
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        crate::local_project::binder_set_numbered(&bid(state), &rid.get(), !numbered);
                    },
                    {number_label}
                }
            }
            if recovered {
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        crate::local_project::binder_keep_here(&bid(state), &rid.get());
                    },
                    "Keep here"
                }
            }
            if !is_root {
                div {
                    class: "bmi danger",
                    onclick: move || {
                        close();
                        delete_and_tell(state, store, &rid.get());
                    },
                    "Delete"
                }
            }
            // A manuscript (P9d, §3.1, §3.2): another beside it, or this one to the trash,
            // asked first (its beta links stop until it is restored, Q9).
            if is_root {
                div { class: "bmi", onclick: move || { close(); super::manuscripts::open_new(state, store); }, "New manuscript\u{2026}" }
                // A copy of it as a new draft (P9e, §4), its text as the server holds it.
                div {
                    class: "bmi",
                    onclick: move || {
                        close();
                        super::duplicate::open(state, store, &rid.get());
                    },
                    {move || format!("{}\u{2026}", super::duplicate::label(state, &rid.get()))}
                }
                div {
                    class: "bmi danger",
                    onclick: move || {
                        close();
                        super::manuscripts::ask_delete(state, &rid.get());
                    },
                    "Delete manuscript\u{2026}"
                }
            }
        }
    };
    // Escape and a press anywhere else close it, as rinch's own menus do: an entry on
    // the dismiss stack for as long as the menu is mounted, and an invisible backdrop
    // over the window, under the menu. The menu is mounted only while it is open, but
    // the binder around it can be hidden (the phone sheet): then Escape is not its.
    let shown = menu.clone();
    let on_escape = rinch_core::push_dismiss_handler_within(&menu, move || {
        if !state.binder_menu.is_alive() || !shown.is_rendered() {
            return false;
        }
        state.binder_menu.set(None);
        true
    });
    __scope.on_cleanup(move || drop(on_escape));
    let backdrop = rsx! { div { class: "bmenu-backdrop", onclick: close } };
    // A press of any button outside closes it, not only a left one.
    backdrop.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
    rsx! {
        Fragment {
            {backdrop}
            {menu}
        }
    }
}

fn rows_in(store: AppStore, pick: impl Fn(&Area) -> bool) -> Vec<BinderRow> {
    store
        .binder
        .get()
        .map(|v| v.rows.into_iter().filter(|r| pick(&r.area)).collect())
        .unwrap_or_default()
}

/// The rows of `pick`'s area as if nothing were collapsed: what a filter narrows, so a
/// match under a collapsed row shows (and the collapse state is left as it is).
fn open_rows_in(store: AppStore, pick: impl Fn(&Area) -> bool) -> Vec<BinderRow> {
    store
        .binder
        .get()
        .map(|v| v.open_rows.into_iter().filter(|r| pick(&r.area)).collect())
        .unwrap_or_default()
}

/// The notes rows the notes filter keeps (Q6: notes only), and whether a row is only the
/// way to a match (drawn faint).
fn filtered_notes(state: BookState, store: AppStore) -> Vec<(BinderRow, bool)> {
    let filter = state.notes_filter.get();
    if filter.is_empty() {
        return rows_in(store, |a| *a == Area::Notes).into_iter().map(|r| (r, false)).collect();
    }
    let rows = open_rows_in(store, |a| *a == Area::Notes);
    let tree = store.note_tree.get().unwrap_or(plotweb_common::NoteTree {
        root_order: Vec::new(),
        children: Default::default(),
        collapsed: Vec::new(),
    });
    let shown = super::notes_filter::apply_to_tree(&store.notes.get(), &tree, &filter);
    rows.into_iter()
        .filter(|r| shown.is_shown(&r.id))
        .map(|r| {
            let muted = shown.is_muted(&r.id);
            (r, muted)
        })
        .collect()
}

/// The manuscript rows the manuscript filter keeps (P8d, §5), and whether a row is only
/// the way to a match (drawn faint). Read from the filter's memo: nothing is worked out
/// per row.
fn filtered_manuscript(state: BookState, store: AppStore) -> Vec<(BinderRow, bool)> {
    let shown = super::ms_filter::current(state, store);
    if !shown.active {
        return rows_in(store, |a| matches!(a, Area::Manuscript(_))).into_iter().map(|r| (r, false)).collect();
    }
    let rows = open_rows_in(store, |a| matches!(a, Area::Manuscript(_)));
    rows.into_iter()
        .filter(|r| shown.is_shown(&r.id))
        .map(|r| {
            let muted = shown.is_muted(&r.id);
            (r, muted)
        })
        .collect()
}

fn row_key(row: &BinderRow) -> String {
    format!("{row:?}")
}

/// What the binder's manuscript section lists: rows, and (P9c, with several manuscripts)
/// the header of every manuscript after the first, before its rows.
use binder_model::MsLine as MsItem;

fn ms_item_key(item: &MsItem) -> String {
    match item {
        MsItem::Row(row, muted) => format!("{}|{}", row_key(row), muted),
        MsItem::Header(h) => format!("header|{h:?}"),
    }
}

/// The binder is built and lists no manuscript (every one deleted, P9d); a binder not
/// built yet is not that.
fn no_manuscript(store: AppStore) -> bool {
    store.binder.with(|b| b.as_ref().is_some_and(|v| v.manuscripts.is_empty()))
}

/// The first manuscript's header (the one above the section).
fn first_header(store: AppStore) -> Option<binder_model::MsHeader> {
    store.binder.with(|b| b.as_ref().and_then(|v| v.headers().into_iter().next()))
}

/// [`filtered_manuscript`], each manuscript's rows under its own header: the first's under
/// the section's (above), each later one's after its own, which is shown whether or not
/// the filter leaves it any rows (so a row never sits under another manuscript's **+**).
fn filtered_manuscript_with_headers(state: BookState, store: AppStore) -> Vec<MsItem> {
    let headers = store.binder.with(|b| b.as_ref().map(|v| v.headers()).unwrap_or_default());
    binder_model::under_headers(&headers, filtered_manuscript(state, store))
}

fn render_ms_item(__scope: &mut RenderScope, state: BookState, store: AppStore, item: MsItem) -> NodeHandle {
    match item {
        MsItem::Row(row, _) => render_row(__scope, state, store, row),
        MsItem::Header(h) => {
            let (root, title) = (h.root.clone(), h.new_title.clone());
            rsx! {
                div { class: "bsec bsec-ms", data-root: {h.root.clone()},
                    span { class: "bsec-label", "Manuscript" }
                    span {
                        class: "bsec-add",
                        title: {h.add_title.clone()},
                        onclick: move || create_and_rename(state, store, &root, NewNode::Section, &title),
                        {render_tabler_icon(__scope, TablerIcon::Plus, TablerIconStyle::Outline)}
                    }
                }
            }
        }
    }
}

// ── The sidebar ──────────────────────────────────────────────────────────────

/// The binder: Manuscript, Notes (with the notes filter, Q6) and Trash sections.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let notes_drop = move || {
        if state.binder_drop.get() == Some(Target::NotesHeader) && highlight(state, store, &Target::NotesHeader) {
            "bsec di"
        } else {
            "bsec"
        }
    };
    let trash_drop = move || {
        if state.binder_drop.get() == Some(Target::TrashHeader) && highlight(state, store, &Target::TrashHeader) {
            "bsec trash di"
        } else {
            "bsec trash"
        }
    };
    rsx! {
        div { class: "binder", id: "binder",
            div { class: "bsec",
                span { class: "bsec-label", "Manuscript" }
                {super::ms_filter::render_toggle(__scope, state, store)}
                // The first manuscript's +: with one manuscript the header there always
                // was ("New chapter"); with several, each later one has its own (P9c).
                // With no manuscript at all (every one deleted, P9d), it makes one.
                span {
                    class: "bsec-add",
                    // (A binder not built yet is not "none": its + stays "New chapter" and
                    // does nothing, as before P9d.)
                    title: {move || match first_header(store) {
                        Some(h) => h.add_title,
                        None if no_manuscript(store) => "New manuscript".to_string(),
                        None => "New chapter".to_string(),
                    }},
                    onclick: move || {
                        match first_header(store) {
                            Some(h) => create_and_rename(state, store, &h.root, NewNode::Section, &h.new_title),
                            None if no_manuscript(store) => super::manuscripts::open_new(state, store),
                            None => {}
                        }
                    },
                    {render_tabler_icon(__scope, TablerIcon::Plus, TablerIconStyle::Outline)}
                }
            }
            // While a filter is on the header says how much of the manuscript shows (§5).
            if super::ms_filter::active(state, store) {
                div { class: "bsec-sub", id: "ms-filter-counts", aria-live: "polite",
                    {move || super::ms_filter::header_counts(state, store)}
                }
            }
            {super::ms_filter::render_bar(__scope, state, store)}
            div { class: "brows", id: "binder-manuscript-rows",
                for item in filtered_manuscript_with_headers(state, store).into_iter().map(|i| (ms_item_key(&i), matches!(i, MsItem::Row(_, true)), i)) {
                    div {
                        key: item.0.clone(),
                        class: if item.1 { "is-muted" } else { "" },
                        style: "display: contents;",
                        {render_ms_item(__scope, state, store, item.2.clone())}
                    }
                }
                if no_manuscript(store) {
                    div { class: "bempty", id: "binder-no-manuscript", "No manuscript yet." }
                }
                if super::ms_filter::active(state, store) && super::ms_filter::current(state, store).matched_shown == 0 {
                    div { class: "bempty", id: "ms-filter-empty", "Nothing in the manuscript matches the filter." }
                }
            }

            div {
                class: {move || notes_drop()},
                ondragover: move || {
                    if state.binder_drop.get() != Some(Target::NotesHeader) {
                        state.binder_drop.set(Some(Target::NotesHeader));
                    }
                },
                ondragenter: move || state.binder_drop.set(Some(Target::NotesHeader)),
                ondrop: move || drop_now(state, store),
                span { class: "bsec-label", "Notes" }
                span { class: "bsec-count", {move || store.binder.get().map(|v| v.notes_count.to_string()).unwrap_or_default()} }
                span {
                    class: "bsec-add",
                    title: "New note",
                    onclick: move || create_and_rename(state, store, NOTES_ROOT, NewNode::Note, "Untitled note"),
                    {render_tabler_icon(__scope, TablerIcon::Plus, TablerIconStyle::Outline)}
                }
            }
            {super::panes::notes::render_filter_bar(__scope, state, store)}
            div { class: "brows",
                for item in filtered_notes(state, store) {
                    div {
                        key: format!("{item:?}"),
                        class: if item.1 { "is-muted" } else { "" },
                        style: "display: contents;",
                        {render_row(__scope, state, store, item.0.clone())}
                    }
                }
            }

            div {
                class: {move || trash_drop()},
                id: "binder-trash",
                ondragover: move || {
                    if state.binder_drop.get() != Some(Target::TrashHeader) {
                        state.binder_drop.set(Some(Target::TrashHeader));
                    }
                },
                ondragenter: move || state.binder_drop.set(Some(Target::TrashHeader)),
                ondrop: move || drop_now(state, store),
                onclick: move || state.binder_trash_open.update(|o| *o = !*o),
                span { class: "btw", {move || if state.binder_trash_open.get() { "\u{25be}" } else { "\u{25b8}" }} }
                span { class: "bsec-label", "Trash" }
                span { class: "bsec-count", {move || store.binder.get().map(|v| v.trash_count.to_string()).unwrap_or_default()} }
            }
            if state.binder_trash_open.get() {
                div { class: "brows",
                    for row in rows_in(store, |a| *a == Area::Trash) {
                        div { key: row_key(&row), style: "display: contents;",
                            {render_row(__scope, state, store, row.clone())}
                        }
                    }
                    if store.binder.get().is_some_and(|v| v.trash_count == 0) {
                        div { class: "bempty", "Nothing in the trash." }
                    }
                }
            }
        }
    }
}

/// The toast (under the binder, over the page on a phone).
pub(super) fn render_toast(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        div {
            // Above a phone's switcher, never over it (P10f).
            class: {move || match (state.split, super::stage::switcher_shown(state, store, super::stage::Switcher::Stops)) {
                (false, false) => "binder-toast",
                (false, true) => "binder-toast above-stops",
                // The page's own, over the panes: with split panes on it is not in the binder.
                (true, false) => "binder-toast of-page",
                (true, true) => "binder-toast of-page above-stops",
            }},
            role: "status",
            style: {move || if state.binder_toast.get().is_some() { "" } else { "display:none;" }},
            span { class: "binder-toast-text", {move || state.binder_toast.get().map(|t| t.text).unwrap_or_default()} }
            span {
                class: "binder-toast-undo",
                style: {move || if state.binder_toast.get().is_some_and(|t| t.undo.is_some()) { "" } else { "display:none;" }},
                onclick: move || {
                    if let Some(undo) = state.binder_toast.get().and_then(|t| t.undo) {
                        run_undo(state, store, undo);
                    }
                },
                "Undo"
            }
            span {
                class: "binder-toast-x",
                onclick: move || state.binder_toast.set(None),
                "\u{2715}"
            }
        }
    }
}

// ── Move to… ─────────────────────────────────────────────────────────────────

/// One place a node can be moved into.
#[derive(Clone, Debug, PartialEq)]
struct Dest {
    id: String,
    label: String,
    depth: usize,
    ok: bool,
}

fn destinations(state: BookState, store: AppStore, moving: &str) -> Vec<Dest> {
    let b = bid(state);
    let Some(view) = store.binder.get() else { return Vec::new() };
    crate::local_book::with_open_project(&b, |p| {
        let tree = p.tree();
        let ok = |id: &str| {
            binder_model::plan_drop(&tree, moving, &Target::Row(id.to_string(), Zone::Into)).is_ok()
        };
        let mut out = Vec::new();
        // Every live node, expanded (the binder's rows hide collapsed children).
        fn walk(tree: &plotweb_common::tree::Tree, id: &plotweb_common::tree::NodeId, depth: usize, out: &mut Vec<(String, String, usize)>) {
            let title = tree.record(id.as_str()).map(|r| r.title.clone()).unwrap_or_default();
            out.push((id.0.clone(), title, depth));
            for c in tree.children(id.as_str()) {
                walk(tree, c, depth + 1, out);
            }
        }
        let mut all = Vec::new();
        for m in tree.manuscripts() {
            walk(&tree, m, 0, &mut all);
        }
        for (id, title, depth) in all {
            out.push(Dest { ok: ok(&id), id, label: if title.is_empty() { "Untitled".into() } else { title }, depth });
        }
        out.push(Dest {
            id: NOTES_ROOT.to_string(),
            label: "Notes (top level)".to_string(),
            depth: 0,
            ok: binder_model::plan_drop(&tree, moving, &Target::NotesHeader).is_ok(),
        });
        let mut notes = Vec::new();
        for n in tree.top_notes() {
            walk(&tree, n, 1, &mut notes);
        }
        for (id, title, depth) in notes {
            out.push(Dest { ok: ok(&id), id, label: if title.is_empty() { "Untitled".into() } else { title }, depth });
        }
        let _ = &view;
        out
    })
    .unwrap_or_default()
}

/// The Move to… dialog: pick where a node goes (into the chosen place, at its end).
pub(super) fn render_move_to(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        Fragment {
        div {
            class: "binder-moveto-backdrop",
            style: {move || if state.binder_move_to.get().is_some() { "" } else { "display:none;" }},
            onclick: move || state.binder_move_to.set(None),
        }
        div {
            class: "binder-moveto",
            role: "dialog",
            style: {move || if state.binder_move_to.get().is_some() { "" } else { "display:none;" }},
            div { class: "binder-moveto-head",
                span {
                    {move || {
                        let id = state.binder_move_to.get().unwrap_or_default();
                        let title = store.binder.get().and_then(|v| v.row(&id).map(|r| r.title.clone())).unwrap_or_default();
                        format!("Move \u{201c}{}\u{201d} to\u{2026}", if title.is_empty() { "Untitled".to_string() } else { title })
                    }}
                }
                span { class: "binder-moveto-x", onclick: move || state.binder_move_to.set(None), "\u{2715}" }
            }
            div { class: "binder-moveto-list",
                for dest in state.binder_move_to.get().map(|m| destinations(state, store, &m)).unwrap_or_default() {
                    div {
                        key: format!("{dest:?}"),
                        class: if dest.ok { "bdest" } else { "bdest no" },
                        style: {format!("padding-left: {}px;", 12 + dest.depth * 14)},
                        onclick: {
                            let dest = dest.clone();
                            move || {
                                if !dest.ok {
                                    return;
                                }
                                let Some(moving) = state.binder_move_to.get() else { return };
                                state.binder_move_to.set(None);
                                move_and_tell(state, store, &moving, &dest.id, usize::MAX);
                            }
                        },
                        {dest.label.clone()}
                    }
                }
            }
        }
        }
    }
}

// ── The editor's banners (§1.4, §1.5) ────────────────────────────────────────

/// The binder row of whatever the chapter editor has open, on a binder book (`None`
/// while it is hidden under a folded row).
fn open_row_now(store: AppStore, pane: PaneState) -> Option<BinderRow> {
    let id = pane.scene()?;
    store.binder.get()?.row(&id).cloned()
}

/// What the banner above the chapter editor says, if anything.
#[derive(Clone, Debug, PartialEq)]
enum Banner {
    Excluded,
    InsideExcluded,
    Cut,
    NoText,
    BeyondStack(String),
}

fn banner_now(state: BookState, store: AppStore, pane: PaneState) -> Option<Banner> {
    let id = pane.scene()?;
    store.binder.with(|b| b.is_some()).then_some(())?;
    let b = bid(state);
    if crate::local_project::body_to_open(&b, &id, crate::local_store::BodyKind::Chapter)
        == crate::local_project::BodyOpen::NoText
    {
        return Some(Banner::NoText);
    }
    crate::local_book::with_open_project(&b, |p| {
        let tree = p.tree();
        let record = tree.record(&id)?;
        let in_manuscript = binder_model_manuscript(&tree, &id);
        if in_manuscript && !tree.included(&id) {
            return Some(if record.excluded { Banner::Excluded } else { Banner::InsideExcluded });
        }
        if !in_manuscript && !tree.is_deleted(&id) {
            return Some(Banner::Cut);
        }
        let row = open_row_now(store, pane)?;
        row.beyond_stack.then(|| Banner::BeyondStack(row.role.unwrap_or_default()))
    })
    .flatten()
}

fn binder_model_manuscript(tree: &plotweb_common::tree::Tree, id: &str) -> bool {
    plotweb_crdt::project::binder::manuscript_of(tree, id).is_some()
}

/// The banner above the chapter editor on a binder book: excluded (with **Include
/// it**), cut to the notes, no text of its own yet (with **Add text**), or nested
/// beyond the level stack (Q1's hint).
pub(super) fn render_editor_banner(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let shown = move |want: fn(&Banner) -> bool| banner_now(state, store, pane).is_some_and(|b| want(&b));
    rsx! {
        div { class: "binder-banners",
            div {
                class: "binder-banner",
                data-banner: "excluded",
                style: {move || if shown(|b| *b == Banner::Excluded) { "" } else { "display:none;" }},
                span { "Excluded: kept in place, but not counted, exported or shown to beta readers. " }
                span {
                    class: "binder-banner-act",
                    onclick: move || {
                        if let Some(id) = pane.scene() {
                            crate::local_project::binder_set_excluded(&bid(state), &id, false);
                        }
                    },
                    "Include it"
                }
            }
            div {
                class: "binder-banner",
                data-banner: "inside-excluded",
                style: {move || if shown(|b| *b == Banner::InsideExcluded) { "" } else { "display:none;" }},
                "Inside an excluded part: not counted, exported or shown to beta readers."
            }
            div {
                class: "binder-banner",
                data-banner: "cut",
                style: {move || if shown(|b| *b == Banner::Cut) { "" } else { "display:none;" }},
                "Not in the manuscript. Drag it back into a chapter to restore it."
            }
            div {
                class: "binder-banner",
                data-banner: "no-text",
                style: {move || if shown(|b| *b == Banner::NoText) { "" } else { "display:none;" }},
                span { "This has no text of its own yet. " }
                span {
                    class: "binder-banner-act",
                    onclick: move || {
                        if let Some(id) = pane.scene()
                            && crate::local_project::give_text(&bid(state), &id).is_some()
                        {
                            // Open it again, in its pane: now it names a body, the editor
                            // takes text.
                            super::surface::reopen(state, store, pane);
                        }
                    },
                    "Add text"
                }
            }
            div {
                class: "binder-banner hint",
                data-banner: "beyond-stack",
                style: {move || if shown(|b| matches!(b, Banner::BeyondStack(_))) { "" } else { "display:none;" }},
                span {
                    {move || match banner_now(state, store, pane) {
                        Some(Banner::BeyondStack(role)) => format!(
                            "This sits deeper than the level stack goes, so it took the role {role}. "
                        ),
                        _ => String::new(),
                    }}
                }
                span {
                    class: "binder-banner-act",
                    // The stack this scene's role came from: its own manuscript's view.
                    onclick: move || {
                        let root = super::open_ms::of_active(state, store).unwrap_or_default();
                        open_row(state, store, &root, Opens::Manuscript, How::pressed())
                    },
                    "Set the levels"
                }
            }
        }
    }
}

/// The children of the open node, below the chapter editor (§1.4: a container opens
/// its own body; what it contains is listed after it).
pub(super) fn render_children(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let children = move || -> Vec<(String, String, Opens)> {
        let Some(id) = pane.scene() else { return Vec::new() };
        if store.binder.with(|b| b.is_none()) {
            return Vec::new();
        }
        crate::local_book::with_open_project(&bid(state), |p| {
            let tree = p.tree();
            tree.children(&id)
                .iter()
                .filter_map(|c| {
                    let r = tree.record(c.as_str())?;
                    let opens = binder_model::opens_of(&tree, c.as_str())?;
                    Some((c.0.clone(), if r.title.is_empty() { "Untitled".to_string() } else { r.title.clone() }, opens))
                })
                .collect()
        })
        .unwrap_or_default()
    };
    rsx! {
        div {
            class: "binder-children",
            style: {move || if children().is_empty() { "display:none;" } else { "" }},
            span { class: "binder-children-label", "Contains" }
            for child in children() {
                button {
                    key: format!("{child:?}"),
                    class: "binder-child",
                    onclick: {
                        let (id, opens) = (child.0.clone(), child.2);
                        move || open_row(state, store, &id, opens, How::pressed())
                    },
                    {child.1.clone()}
                }
            }
        }
    }
}
