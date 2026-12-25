//! The manuscript view (phase P, P7c; `docs/phase-p7-binder.md` §1.1, §1.3): what a
//! click on the binder's manuscript row opens. A header (title, words, how many of each
//! role, the goal's progress; Preview, Import, Export) over two halves
//! ([`super::ms_halves`]): **Content**, the outline and its cards, and **Settings**, in
//! groups: the **level stack** and the numbering rule (both the author's, decision 1:
//! nothing rewrites them), how readers see it in pages (§10), its beta links, typography, the word goal,
//! and the project's statuses. It is what `BookPane::Chapters` shows (without a binder,
//! `plain_list`'s page is).

use rinch::prelude::*;
use rinch_core::events::ScrollEvent;

use plotweb_common::tree::Numbering;

use crate::binder_model;
use crate::scene_card_model as model;
use crate::store::AppStore;

use super::super::stage::How;
use super::super::BookPane;
use super::super::state::{BookState, PaneState};
use super::super::tools;
use super::ms_halves::{self, Half, Halves};

/// The open manuscript (P9c, §5.1: `open_ms`) with its settings.
fn manuscript(state: BookState, store: AppStore) -> Option<(String, plotweb_common::tree::ManuscriptMeta)> {
    let root = super::super::open_ms::current(state, store)?;
    store.binder.with(|v| v.as_ref().and_then(|v| v.meta_of(&root).cloned()).map(|meta| (root, meta)))
}

fn stack_text(levels: &[String]) -> String {
    levels.join(" \u{203a} ")
}

/// "Part › Chapter › Scene", "Part, Chapter, Scene" or one per line, into names.
pub(in crate::pages::book) fn parse_stack(text: &str) -> Vec<String> {
    text.split(['\u{203a}', '>', ',', '\n', '/'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let active_pane = pane.view;
    let BookState { binder_levels_text, .. } = state;
    let title = move || {
        manuscript(state, store)
            .and_then(|(id, _)| store.binder.get().and_then(|v| v.row(&id).map(|r| r.title.clone())))
            .unwrap_or_default()
    };
    // Its own words (P9c): never every manuscript's summed.
    let words = move || {
        let root = manuscript(state, store).map(|(root, _)| root).unwrap_or_default();
        store
            .binder
            .get()
            .map(|v| binder_model::words_of(v.included_bodies(&root), &store.word_counts.get()))
            .unwrap_or(0)
    };
    let counts = move || {
        let Some((root, meta)) = manuscript(state, store) else { return String::new() };
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
            binder_model_counts(&p.tree(), &root, &meta)
        })
        .unwrap_or_default()
    };
    // Where a draft came from (P9e, §4.3): provenance only, said once under its stats.
    let copied_from = move || {
        let (root, _) = manuscript(state, store)?;
        store.binder.with(|_| ());
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| binder_model::copied_from_text(&p.tree(), &root, crate::platform::local_date))
            .flatten()
    };
    let levels = move || manuscript(state, store).map(|(_, m)| m.levels).unwrap_or_default();
    let numbering = move || manuscript(state, store).map(|(_, m)| m.numbering).unwrap_or_default();
    let set_numbering = move |n: Numbering| {
        if let Some((root, _)) = manuscript(state, store) {
            crate::local_project::binder_set_numbering(&state.bid_signal.get(), &root, n);
        }
    };
    let page_level = move || manuscript(state, store).map_or(1, |(_, m)| m.page_level());
    let set_page_level = move |level: &str| {
        if let Some((root, _)) = manuscript(state, store) {
            crate::local_project::binder_set_page_level(&state.bid_signal.get(), &root, level);
        }
    };
    let show_titles = move || manuscript(state, store).is_some_and(|(_, m)| m.show_titles);
    let toggle_titles = move || {
        if let Some((root, meta)) = manuscript(state, store) {
            crate::local_project::binder_set_show_titles(&state.bid_signal.get(), &root, !meta.show_titles);
        }
    };
    let spellchecked = move || {
        manuscript(state, store).is_none_or(|(root, _)| store.spelling.with(|s| s.manuscript(&root)))
    };
    let toggle_spellcheck = move || {
        if let Some((root, _)) = manuscript(state, store) {
            crate::local_project::set_spellcheck(&state.bid_signal.get(), &root, !spellchecked());
        }
    };
    let below = move || titles_below(&levels(), page_level());
    let save_levels = move || {
        let wanted = parse_stack(&binder_levels_text.get());
        if let Some((root, _)) = manuscript(state, store)
            && !wanted.is_empty()
            && crate::local_project::binder_set_levels(&state.bid_signal.get(), &root, &wanted)
        {
            binder_levels_text.set(String::new());
        }
    };
    // The outline (P8b, §1.2): headings for what holds others, cards for the rest.
    // Under the manuscript filter (P8d, §5): matches, and the headings on their way.
    let outline = Memo::new(move || {
        let Some(root) = super::super::open_ms::current(state, store) else {
            return Vec::new();
        };
        let rows = super::super::ms_filter::current(state, store);
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| binder_model::outline(p, &root))
            .map(|items| binder_model::filter_outline(items, &rows))
            .unwrap_or_default()
    });
    let filtering = move || super::super::ms_filter::active(state, store);
    // Only the open manuscript's rows (P9c): another's stack is its own business.
    let beyond = move || {
        let root = super::super::open_ms::current(state, store).unwrap_or_default();
        store.binder.get().is_some_and(|v| {
            v.rows.iter().any(|r| r.beyond_stack && r.area == binder_model::Area::Manuscript(root.clone()))
        })
    };
    let no_manuscript = move || store.binder.with(|b| b.as_ref().is_some_and(|v| v.manuscripts.is_empty()));
    let halves = Halves::new(__scope, state, pane);
    let drawn = move || matches!(active_pane.get(), BookPane::Chapters) && store.binder.with(|b| b.is_some()) && !no_manuscript();
    rsx! {
      // Not a `Fragment`: that is a block of its own, as tall as what it holds, and nothing
      // could scroll inside it.
      div {
        style: "display: contents;",
        div {
            class: {move || if halves.wide() { "manuscript-view mv-page is-wide" } else { "manuscript-view mv-page" }},
            id: "manuscript-view",
            style: {move || if drawn() { "" } else { "display:none;" }},
            div { class: "mv-top",
                div { class: "chapters-pane-header mv-header",
                    Title { order: 3, {move || title()} }
                    div { class: "chapters-pane-actions",
                        Button { size: "sm", variant: "subtle", color: "gray", onclick: move || tools::preview(state, store), "Preview" }
                        Button { size: "sm", variant: "subtle", color: "gray", onclick: move || super::super::modals::open_import(state, store), "Import" }
                        Button { size: "sm", variant: "subtle", color: "gray", onclick: move || super::super::modals::open_export(state, store), "Export" }
                    }
                }
                div { class: "mv-stats",
                    span { class: "mv-words", {move || binder_model::words_phrase(words())} }
                    span { class: "mv-counts", {move || counts()} }
                    {super::word_goal::stats(__scope, state, store)}
                }
                if copied_from().is_some() {
                    div { class: "mv-help", id: "copied-from", {move || copied_from().unwrap_or_default()} }
                }
                {ms_halves::render_tabs(__scope, halves)}
            }
            div { class: "mv-halves",
                div {
                    class: "mv-half mv-content",
                    id: {halves.panel_id(Half::Content)},
                    data-half: "content",
                    role: {move || ms_halves::role(halves)},
                    aria-label: Half::Content.label(),
                    style: {move || if halves.shown(Half::Content) { "" } else { "display:none;" }},
                    data-scrolls: {move || if drawn() && halves.main() == Half::Content { "true" } else { "false" }},
                    onscroll: move |_: ScrollEvent| halves.scrolled(Half::Content),
                    div { id: "manuscript-outline",
                        if filtering() {
                            div { class: "mv-filtered", id: "mv-filtered", role: "status",
                                span { {move || format!("Filtered: {}. ", super::super::ms_filter::header_counts(state, store))} }
                                button {
                                    class: "mv-link",
                                    id: "mv-filter-clear",
                                    onclick: move || state.ms_filter.set(Default::default()),
                                    "Clear the filter"
                                }
                            }
                        }
                        for item in outline.get() {
                            div { key: format!("{item:?}"), class: "mv-item",
                                {render_item(__scope, state, store, item.clone())}
                            }
                        }
                        if outline.get().is_empty() && !filtering() {
                            div { class: "bempty", "Nothing here yet: add a chapter with the + on the manuscript's row." }
                        }
                        if outline.get().is_empty() && filtering() {
                            div { class: "bempty", "Nothing in the manuscript matches the filter." }
                        }
                    }
                }
                div {
                    class: "mv-half mv-settings",
                    id: {halves.panel_id(Half::Settings)},
                    data-half: "settings",
                    role: {move || ms_halves::role(halves)},
                    aria-label: Half::Settings.label(),
                    style: {move || if halves.shown(Half::Settings) { "" } else { "display:none;" }},
                    data-scrolls: {move || if drawn() && halves.main() == Half::Settings { "true" } else { "false" }},
                    onscroll: move |_: ScrollEvent| halves.scrolled(Half::Settings),
                    div { class: "mv-group", id: "ms-structure",
                        h4 { class: "mv-group-title", "Structure" }
                        div { class: "mv-section",
                            div { class: "mv-label", "Levels" }
                            div { class: "mv-help",
                                "What each depth of the manuscript is called. A new part takes the name of its depth; nothing already written is renamed when this changes."
                            }
                            div { class: "mv-stack", id: "level-stack", {move || stack_text(&levels())} }
                            div { class: "mv-stack-edit",
                                input {
                                    id: "level-stack-input",
                                    class: "mv-input",
                                    placeholder: "Part \u{203a} Chapter \u{203a} Scene",
                                    value: {move || binder_levels_text.get()},
                                    oninput: move |v: String| binder_levels_text.set(v),
                                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                                        if e.key == "Enter" {
                                            save_levels();
                                            return true;
                                        }
                                        false
                                    },
                                }
                                Button { size: "xs", variant: "light", onclick: move || save_levels(), "Set levels" }
                            }
                            if beyond() {
                                div { class: "mv-hint", id: "level-stack-hint",
                                    "Some parts sit deeper than the stack goes, so they take its last level. Add a level to name them."
                                }
                            }
                        }
                        div { class: "mv-section",
                            div { class: "mv-label", "Numbering" }
                            div { class: "mv-radio",
                                for n in [Numbering::Continuous, Numbering::PerParent] {
                                    div {
                                        key: format!("{n:?}"),
                                        class: {move || if numbering() == n { "mv-opt on" } else { "mv-opt" }},
                                        onclick: move || set_numbering(n),
                                        {binder_model::numbering_label(n)}
                                    }
                                }
                            }
                        }
                    }

                    // With a single level there is nothing to choose: each of it is a page.
                    if levels().len() > 1 {
                        div { class: "mv-group", id: "reader-pages",
                            h4 { class: "mv-group-title", "What readers see" }
                            div { class: "mv-help",
                                "How Preview, beta readers and exports divide the manuscript. What sits below the level you pick reads on within the page; what sits above it gets a title page."
                            }
                            div { class: "mv-radio", id: "page-level",
                                span { "Each" }
                                for (i, level) in levels().into_iter().enumerate() {
                                    div {
                                        key: format!("{i}-{level}"),
                                        class: {move || if page_level() == i + 1 { "mv-opt on" } else { "mv-opt" }},
                                        onclick: {
                                            let level = level.clone();
                                            move || set_page_level(&level)
                                        },
                                        {level.clone()}
                                    }
                                }
                                span { "starts a new page" }
                            }
                            if below().is_some() {
                                div { class: "mv-switch", id: "show-titles",
                                    Switch {
                                        size: "sm",
                                        checked_fn: show_titles,
                                        onchange: toggle_titles,
                                    }
                                    span { onclick: toggle_titles,
                                        {move || format!("Show {} titles to readers", below().unwrap_or_default())}
                                    }
                                }
                            }
                        }
                    }

                    {super::super::beta_links::render_group(__scope, state, store)}

                    div { class: "mv-group", id: "ms-typography",
                        h4 { class: "mv-group-title", "Typography" }
                        div { class: "mv-help", "The fonts, spacing and indents you write in and readers see." }
                        button { class: "mv-link", id: "ms-typography-open", onclick: move || tools::typography(state, store), "Open Typography" }
                    }

                    div { class: "mv-group", id: "ms-spelling",
                        h4 { class: "mv-group-title", "Spelling" }
                        div { class: "mv-help",
                            "Underline misspelled words while you write in this manuscript, and in notes you open while working on it."
                        }
                        div { class: "mv-switch", id: "ms-spellcheck",
                            Switch {
                                size: "sm",
                                label: "Spellcheck",
                                checked_fn: spellchecked,
                                onchange: toggle_spellcheck,
                            }
                        }
                    }

                    {super::word_goal::render(__scope, state, store, pane)}

                    {render_statuses(__scope, state, store)}
                }
            }
        }
        // Every manuscript deleted (P9d, §3.2): P6's card state, and the way back.
        div {
            class: "book-main-scroll",
            id: "no-manuscript",
            style: {move || if matches!(active_pane.get(), BookPane::Chapters) && no_manuscript() { "" } else { "display:none;" }},
            div { class: "chapters-pane manuscript-view",
                Title { order: 3, "No manuscript yet" }
                div { class: "mv-help",
                    "Start one with New manuscript, import a file as one, or restore a deleted one from the trash."
                }
                Space { h: "sm" }
                Group {
                    Button { size: "sm", onclick: move || super::super::manuscripts::open_new(state, store), "New manuscript" }
                    Button { size: "sm", variant: "subtle", color: "gray", onclick: move || super::super::modals::open_import(state, store), "Import" }
                }
            }
        }
      }
    }
}

// ── The status list (P8d) ────────────────────────────────────────────────────

/// Write the list after `edit`, if it changes anything. A refusal (none is expected:
/// the edits keep the list's rule) is said under the list.
/// Make `edit` on the list as the device's copy holds it now, a name still being typed
/// (`status_pending`) saved first, in the same write. A refusal (none is expected: the
/// edits keep the list's rule) is said under the list.
fn edit_statuses(state: BookState, _store: AppStore, edit: model::ListEdit) {
    let pending = state.status_pending.get();
    state.status_pending.set(None);
    change_list(state, move |list| {
        let mut next = list.to_vec();
        if let Some((key, label)) = pending
            && let Some(renamed) = model::edit_list(&next, model::ListEdit::Rename { key, label })
        {
            next = renamed;
        }
        model::edit_list(&next, edit).unwrap_or(next)
    });
}

fn change_list(
    state: BookState,
    change: impl FnOnce(&[plotweb_common::tree::cards::Status]) -> Vec<plotweb_common::tree::cards::Status>,
) {
    let mut why = None;
    let ok = crate::local_project::change_statuses(&state.bid_signal.get(), |list| {
        let next = change(list);
        match plotweb_common::tree::cards::check_status_list(&next) {
            Ok(()) => next,
            Err(e) => {
                why = Some(e.to_string());
                list.to_vec()
            }
        }
    });
    state.status_error.set(why.or_else(|| (!ok).then(|| "The list was not saved.".to_string())));
}

fn add_status(state: BookState, store: AppStore) {
    let label = state.status_new_text.get();
    if label.trim().is_empty() {
        return;
    }
    let held = store.binder.with(|b| b.as_ref().map(model::held_keys).unwrap_or_default());
    edit_statuses(state, store, model::ListEdit::Add { label, held });
    state.status_new_text.set(String::new());
}

/// One status of the list, as the editor shows it.
#[derive(Clone, Debug, PartialEq)]
struct StatusRow {
    key: String,
    label: String,
    tone: &'static str,
    uses: usize,
    first: bool,
    last: bool,
}

/// The list's keys, in order: what the editor's rows are keyed by, so a row (and the
/// label being typed in it) outlives every change but its own removal.
fn status_keys(store: AppStore) -> Vec<String> {
    store.binder.with(|b| b.as_ref().map(|v| v.statuses.iter().map(|s| s.key.clone()).collect()).unwrap_or_default())
}

/// Status `key`'s row now (`None` once it has left the list).
fn status_row(store: AppStore, key: &str) -> Option<StatusRow> {
    status_rows(store).into_iter().find(|r| r.key == key)
}

fn status_rows(store: AppStore) -> Vec<StatusRow> {
    store.binder.with(|b| {
        let Some(v) = b.as_ref() else { return Vec::new() };
        let uses = model::status_uses(v);
        let n = v.statuses.len();
        v.statuses
            .iter()
            .enumerate()
            .map(|(i, s)| StatusRow {
                key: s.key.clone(),
                label: s.label.clone(),
                tone: model::status_view(&v.statuses, &s.key).tone.class(),
                uses: uses.get(&s.key).copied().unwrap_or(0),
                first: i == 0,
                last: i + 1 == n,
            })
            .collect()
    })
}

/// A key scenes hold that the list no longer has: the key, how many hold it, and
/// **Add back**.
fn render_stray(__scope: &mut RenderScope, state: BookState, _store: AppStore, key: String, n: usize) -> NodeHandle {
    let aria = format!("Add {key} back to the list");
    let shown = key.clone();
    let add = move || {
        let key = key.clone();
        change_list(state, move |list| model::add_back(list, &key).unwrap_or_else(|| list.to_vec()));
    };
    rsx! {
        span { class: "mv-stray-in",
            span { class: "sc-pill s-unknown", {shown.clone()} }
            span { class: "mv-help", {format!(" {} ", scenes_phrase(n))} }
            button { class: "mv-link", aria-label: {aria.clone()}, onclick: add, "Add back" }
        }
    }
}

fn stray_rows(store: AppStore) -> Vec<(String, usize)> {
    store.binder.with(|b| b.as_ref().map(model::stray_statuses).unwrap_or_default())
}

fn scenes_phrase(n: usize) -> String {
    match n {
        0 => "no scenes".to_string(),
        1 => "1 scene".to_string(),
        n => format!("{n} scenes"),
    }
}

/// The status list editor (P8d, decision Q2 (c)): the project's statuses in order (a
/// status's colour is its place: first dim, last teal), each renamed in place, moved up
/// or down, or removed; a field to add one; and the keys scenes still hold that the list
/// no longer has, each with **Add back**. Written whole to `meta.statuses` on this
/// device's copy (`local_project::change_statuses`, each edit made on the list as the
/// copy holds it at that moment, a name still being typed saved first). A rename shows on every scene at once
/// (scenes hold the key); a removed status shows its key on the scenes that keep it.
fn render_statuses(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let BookState { status_new_text, status_error, .. } = state;
    let strays = Memo::new(move || stray_rows(store));
    rsx! {
        div { class: "mv-group", id: "status-list",
            h4 { class: "mv-group-title", "Statuses" span { class: "mv-group-of", "for the whole project" } }
            div { class: "mv-help",
                "How far along a scene is. Its colour is its place in the list: the first dim, the last teal. Renaming one renames it on every scene; a scene whose status you remove keeps it, shown as its key, until you give it another."
            }
            ul { class: "mv-statuses", aria-label: "Statuses, in order",
                for key in status_keys(store) {
                    li { key: key.clone(), class: "mv-status",
                        {render_status_row(__scope, state, store, key.clone())}
                    }
                }
            }
            div { class: "mv-stack-edit",
                input {
                    id: "status-new",
                    class: "mv-input",
                    placeholder: "New status",
                    aria-label: "New status",
                    maxlength: "80",
                    value: {move || status_new_text.get()},
                    oninput: move |v: String| status_new_text.set(v),
                    onkeydown: move |e: &rinch::prelude::KeyEventData| {
                        if e.key == "Enter" {
                            add_status(state, store);
                            return true;
                        }
                        false
                    },
                }
                Button { size: "xs", variant: "light", onclick: move || add_status(state, store), "Add status" }
            }
            if !strays.get().is_empty() {
                div { class: "mv-strays", id: "status-strays",
                    span { class: "mv-help", "On scenes, not in the list:" }
                    for stray in strays.get() {
                        span { key: format!("{}|{}", stray.0, stray.1), class: "mv-stray",
                            {render_stray(__scope, state, store, stray.0.clone(), stray.1)}
                        }
                    }
                }
            }
            if status_error.get().is_some() {
                div { class: "mv-hint", role: "alert", {move || status_error.get().unwrap_or_default()} }
            }
        }
    }
}

/// One status: its colour, its label (an input: Enter or leaving it renames, Escape or
/// an empty name puts the saved one back), how many scenes hold it, and ↑ ↓ ✕, each a
/// button with its own name. Keyed by the status's key, and everything it shows is read
/// from the list as it is now, so a sync (a count, a name, a place) updates it in place:
/// the input being typed in, and a button about to be clicked, are never rebuilt.
fn render_status_row(__scope: &mut RenderScope, state: BookState, store: AppStore, key: String) -> NodeHandle {
    let draft = Signal::new(String::new());
    let editing = Signal::new(false);
    let saved = |store: AppStore, key: &str| status_row(store, key).map(|r| r.label).unwrap_or_default();
    let rename = {
        let key = key.clone();
        move || {
            if editing.get() {
                editing.set(false);
                edit_statuses(state, store, model::ListEdit::Rename { key: key.clone(), label: draft.get() });
            }
        }
    };
    let rename_enter = rename.clone();
    let (k_up, k_down, k_rm) = (key.clone(), key.clone(), key.clone());
    // The key as a (Copy) signal, for the closures that read the row as it is now.
    let k = Signal::new(key.clone());
    let shown_key = key.clone();
    rsx! {
        div { class: "mv-status-row", data-key: {key.clone()},
            span { class: {move || format!("bdot {}", status_row(store, &k.get()).map_or("s-unknown", |r| r.tone))}, aria-hidden: "true" }
            input {
                class: "mv-input mv-status-label",
                aria-label: {move || format!("Name of the status {}", saved(store, &k.get()))},
                maxlength: "80",
                value: {move || if editing.get() { draft.get() } else { saved(store, &k.get()) }},
                oninput: move |v: String| {
                    state.status_pending.set(Some((k.get(), v.clone())));
                    draft.set(v);
                    editing.set(true);
                },
                onkeydown: move |e: &rinch::prelude::KeyEventData| {
                    if e.key == "Enter" {
                        rename_enter();
                        return true;
                    }
                    if e.key == "Escape" && editing.get() {
                        editing.set(false);
                        state.status_pending.set(None);
                        return true;
                    }
                    false
                },
                onblur: move || rename(),
            }
            button {
                class: "mv-icon-btn",
                aria-label: {move || format!("Move {} up", saved(store, &k.get()))},
                title: "Move up",
                disabled: {move || status_row(store, &k.get()).is_none_or(|r| r.first)},
                onclick: move || edit_statuses(state, store, model::ListEdit::Move { key: k_up.clone(), by: -1 }),
                "\u{2191}"
            }
            button {
                class: "mv-icon-btn",
                aria-label: {move || format!("Move {} down", saved(store, &k.get()))},
                title: "Move down",
                disabled: {move || status_row(store, &k.get()).is_none_or(|r| r.last)},
                onclick: move || edit_statuses(state, store, model::ListEdit::Move { key: k_down.clone(), by: 1 }),
                "\u{2193}"
            }
            button {
                class: "mv-icon-btn danger",
                aria-label: {move || format!("Remove {}", saved(store, &k.get()))},
                title: "Remove",
                onclick: move || edit_statuses(state, store, model::ListEdit::Remove { key: k_rm.clone() }),
                "\u{2715}"
            }
            span { class: "mv-status-meta",
                if status_row(store, &k.get()).is_some_and(|r| r.label != r.key) {
                    code { class: "mv-status-key", title: "The key scenes store", {shown_key.clone()} }
                }
                span { class: "mv-help mv-status-uses", {move || scenes_phrase(status_row(store, &k.get()).map_or(0, |r| r.uses))} }
            }
        }
    }
}

/// One outline item: a heading (what holds others), or a row of scene cards.
fn render_item(__scope: &mut RenderScope, state: BookState, store: AppStore, item: binder_model::OutlineItem) -> NodeHandle {
    match item {
        binder_model::OutlineItem::Heading(tile) => render_heading(__scope, state, store, tile),
        binder_model::OutlineItem::Cards(tiles) => rsx! {
            div { class: "mv-cards",
                for tile in tiles.clone() {
                    div { key: format!("{tile:?}"), class: "mv-card-slot",
                        {render_tile(__scope, state, store, tile.clone())}
                    }
                }
            }
        },
    }
}

/// A heading: a section that holds others ("Part 1 · The Flats", its words, "3 items").
fn render_heading(__scope: &mut RenderScope, state: BookState, store: AppStore, tile: binder_model::Tile) -> NodeHandle {
    let words = tile.counted.clone();
    let class = format!(
        "mv-head d{}{}{}",
        tile.depth.min(4),
        if tile.dimmed { " ex" } else { "" },
        if tile.muted { " is-muted" } else { "" }
    );
    let label = heading_label(&tile);
    let line = tile.line.clone();
    let has_line = !line.is_empty();
    let data_id = tile.id.clone();
    let (id, opens) = (tile.id.clone(), tile.opens);
    let key_id = id.clone();
    let drag_id = id.clone();
    rsx! {
        div {
            class: {class.clone()},
            data-id: {data_id.clone()},
            // Dropped on a pane, it opens there (P10e, §5.2): split panes only.
            draggable: if state.split { "true" } else { "false" },
            ondragstart: {
                let id = drag_id.clone();
                move || super::super::stage::drag_started(state, &id, opens)
            },
            ondragend: move || super::super::stage::drag_ended(state),
            tabindex: "0",
            role: "button",
            onclick: move || super::super::binder::open_row(state, store, &id, opens, How::pressed()),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    super::super::binder::open_row(state, store, &key_id, opens, How::keyed(e));
                    return true;
                }
                false
            },
            span { class: "mv-head-title", {label.clone()} }
            {render_words(__scope, store, words.clone(), true)}
            if has_line {
                span { class: "mv-head-line", {line.clone()} }
            }
        }
    }
}

/// A scene card in the outline: title, synopsis line, POV, words, status pill. Like a
/// heading, named by its own text (an `aria-label` would hide the rest of it).
fn render_tile(__scope: &mut RenderScope, state: BookState, store: AppStore, tile: binder_model::Tile) -> NodeHandle {
    let class = match (tile.dimmed, tile.muted) {
        (true, true) => "mv-card ex is-muted",
        (true, false) => "mv-card ex",
        (false, true) => "mv-card is-muted",
        (false, false) => "mv-card",
    };
    let data_id = tile.id.clone();
    let (id, opens) = (tile.id.clone(), tile.opens);
    let title = tile_title(&tile);
    let line = tile.line.clone();
    let pov = tile_pov(&tile);
    let pill_class = tile.status.as_ref().map(|s| format!("sc-pill {}", s.tone.class()));
    let has_pill = pill_class.is_some();
    let pill_class = pill_class.unwrap_or_default();
    let pill_label = tile.status.as_ref().map(|s| s.label.clone()).unwrap_or_default();
    let counted = tile.counted.clone();
    let key_id = id.clone();
    let drag_id = id.clone();
    rsx! {
        div {
            class: class,
            data-id: {data_id.clone()},
            // Dropped on a pane, it opens there (P10e, §5.2): split panes only.
            draggable: if state.split { "true" } else { "false" },
            ondragstart: {
                let id = drag_id.clone();
                move || super::super::stage::drag_started(state, &id, opens)
            },
            ondragend: move || super::super::stage::drag_ended(state),
            tabindex: "0",
            role: "button",
            onclick: move || super::super::binder::open_row(state, store, &id, opens, How::pressed()),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    super::super::binder::open_row(state, store, &key_id, opens, How::keyed(e));
                    return true;
                }
                false
            },
            div { class: "mv-card-title", {title.clone()} }
            div { class: "mv-card-syn", {line.clone()} }
            div { class: "mv-card-meta",
                span { class: "mv-card-pov", {pov.clone()} }
                {render_words(__scope, store, counted.clone(), false)}
                if has_pill {
                    span { class: {pill_class.clone()}, {pill_label.clone()} }
                }
            }
        }
    }
}

/// A word count, kept up to date: a heading's "N words", a tile's bare number (empty
/// for none).
fn render_words(__scope: &mut RenderScope, store: AppStore, words: Vec<String>, heading: bool) -> NodeHandle {
    rsx! {
        span { class: if heading { "mv-head-words" } else { "mv-card-words" },
            {move || {
                let n = binder_model::words_of(&words, &store.word_counts.get());
                match (heading, n) {
                    (true, n) => binder_model::words_phrase(n),
                    (false, 0) => String::new(),
                    (false, n) => binder_model::group(n),
                }
            }}
        }
    }
}

/// "3. Marker stones" (a numbered tile), else its title.
fn tile_title(tile: &binder_model::Tile) -> String {
    match tile.numeral {
        Some(n) => format!("{n}. {}", shown_title(&tile.title)),
        None => shown_title(&tile.title),
    }
}

/// The POV's name; "excluded" on a tile left out of the manuscript with none.
fn tile_pov(tile: &binder_model::Tile) -> String {
    match (&tile.pov, tile.dimmed) {
        (Some(p), _) => p.clone(),
        (None, true) => "excluded".to_string(),
        _ => String::new(),
    }
}

/// "Part 1 · The Flats", "Chapter · Untitled".
fn heading_label(tile: &binder_model::Tile) -> String {
    let role = tile.role.clone().unwrap_or_default();
    let named = match tile.numeral {
        Some(n) if role.is_empty() => n.to_string(),
        Some(n) => format!("{role} {n}"),
        None => role,
    };
    if named.is_empty() { shown_title(&tile.title) } else { format!("{named} \u{b7} {}", shown_title(&tile.title)) }
}

/// What flows inside a page, by its names: "scene", "scene and beat"; `None` when the
/// page level is the deepest.
fn titles_below(levels: &[String], page_level: usize) -> Option<String> {
    let names: Vec<String> = levels.iter().skip(page_level).map(|l| l.to_lowercase()).collect();
    let (last, rest) = names.split_last()?;
    Some(if rest.is_empty() { last.clone() } else { format!("{} and {last}", rest.join(", ")) })
}

/// "12 chapters · 31 scenes".
fn binder_model_counts(tree: &plotweb_common::tree::Tree, root: &str, meta: &plotweb_common::tree::ManuscriptMeta) -> String {
    plotweb_crdt::project::binder::role_counts(tree, root, meta)
        .into_iter()
        .map(|(role, n)| format!("{n} {}", plural(&role.to_lowercase(), n)))
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

fn shown_title(title: &str) -> String {
    if title.is_empty() { "Untitled".to_string() } else { title.to_string() }
}

fn plural(word: &str, n: usize) -> String {
    if n == 1 { word.to_string() } else { format!("{word}s") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_titles_toggle_names_what_is_below_the_page_level() {
        let stack = parse_stack("Part, Chapter, Scene, Beat");
        assert_eq!(titles_below(&stack, 2).as_deref(), Some("scene and beat"));
        assert_eq!(titles_below(&stack, 3).as_deref(), Some("beat"));
        assert_eq!(titles_below(&stack, 1).as_deref(), Some("chapter, scene and beat"));
        assert_eq!(titles_below(&stack, 4), None);
        assert_eq!(titles_below(&[], 1), None);
    }

    #[test]
    fn a_level_stack_reads_from_any_separator() {
        assert_eq!(parse_stack("Part › Chapter › Scene"), vec!["Part", "Chapter", "Scene"]);
        assert_eq!(parse_stack("Part, Chapter ,, Scene"), vec!["Part", "Chapter", "Scene"]);
        assert_eq!(parse_stack(" "), Vec::<String>::new());
    }
}
