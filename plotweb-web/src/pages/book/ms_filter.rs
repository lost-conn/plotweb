//! The manuscript filter (phase P, P8d; `docs/phase-p8-scene-card.md` §5): the chip bar
//! under the binder's Manuscript header, by status and POV, with the notes filter's three
//! states (`binder_model::SceneFilter`). It narrows the binder's manuscript rows, the
//! manuscript view's cards and the timeline's Manuscripts zone; the header says how much
//! of the manuscript is showing. On this device only (`BookState::ms_filter`).
//!
//! What it does ([`binder_model::filter_rows`]) is worked out **once per write of the
//! project or change of the filter**, in a memo installed with the book page
//! ([`install`]); every row, card and tick reads it ([`current`]), never recomputing.

use std::cell::Cell;
use std::rc::Rc;

use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::binder_model::{self, SceneRows, SceneTerm};
use crate::store::AppStore;

use super::notes_filter::{ChipState, ChipTerm};
use super::state::BookState;

thread_local! {
    static ROWS: Cell<Option<Memo<Rc<SceneRows>>>> = const { Cell::new(None) };
}

/// Work the filter out from scratch (what the memo runs).
fn compute(state: BookState, store: AppStore) -> Rc<SceneRows> {
    let bid = state.bid_signal.get();
    let filter = state.ms_filter.get();
    store.binder.with(|b| {
        Rc::new(
            b.as_ref()
                .filter(|v| v.book_id == bid)
                .map(|v| binder_model::filter_rows(v, &filter))
                .unwrap_or_default(),
        )
    })
}

/// Make the memo the page's readers share (once per book page).
pub(super) fn install(state: BookState, store: AppStore) {
    let memo = Memo::new(move || compute(state, store));
    ROWS.with(|r| r.set(Some(memo)));
}

/// What the filter does now: the memo's answer (a cheap clone), or worked out afresh
/// outside a page.
pub(super) fn current(state: BookState, store: AppStore) -> Rc<SceneRows> {
    match ROWS.with(Cell::get) {
        Some(memo) if memo.is_alive() => memo.get(),
        _ => compute(state, store),
    }
}

/// Whether a filter is on (drags among the manuscript's rows are refused then).
pub(super) fn active(state: BookState, store: AppStore) -> bool {
    current(state, store).active
}

/// Clear the filter. The bar stays open (it may have been showing only because a filter
/// was on), so the keyboard is not left on a control that vanished.
fn clear(state: BookState) {
    state.ms_filter_open.set(true);
    state.ms_filter.set(Default::default());
}

/// One chip, flattened for the `rsx!` loop (as the notes bar's).
#[derive(Clone, PartialEq)]
struct ChipRow {
    key: String,
    label: String,
    op: &'static str,
    state: &'static str,
    aria: String,
    term: SceneTerm,
}

fn chip_rows(state: BookState, store: AppStore, statuses: bool) -> Vec<ChipRow> {
    let filter = state.ms_filter.get();
    let bid = state.bid_signal.get();
    let chips = store.binder.with(|b| {
        b.as_ref().filter(|v| v.book_id == bid).map(binder_model::scene_chips).unwrap_or_default()
    });
    chips
        .into_iter()
        .filter(|t| t.is_status() == statuses)
        .map(|term| {
            let chip = filter.state_of(&term);
            let label = term.label();
            let what = if statuses { "Status" } else { "POV" };
            ChipRow {
                key: term.key(),
                aria: match chip {
                    ChipState::Off => format!("{what} {label}: off. Press to require it."),
                    other => format!("{what} {label}: {}. Press to change.", other.label()),
                },
                label,
                op: chip.op(),
                state: chip.css(),
                term,
            }
        })
        .collect()
}

/// What the filter says, in words, after the counts: "must draft · without Ines Varga".
fn summary(state: BookState, store: AppStore) -> String {
    let filter = state.ms_filter.get();
    let bid = state.bid_signal.get();
    let chips = store.binder.with(|b| {
        b.as_ref().filter(|v| v.book_id == bid).map(binder_model::scene_chips).unwrap_or_default()
    });
    // The chip's label now (a status renamed since it was switched on reads as renamed).
    let label = |t: &SceneTerm| {
        chips.iter().find(|c| c.key() == t.key()).map(ChipTerm::label).unwrap_or_else(|| t.label())
    };
    let mut parts = Vec::new();
    for state in [ChipState::Must, ChipState::AnyOf, ChipState::Without] {
        let names: Vec<String> = filter
            .terms_in(state)
            .into_iter()
            .filter(|t| chips.iter().any(|c| c.key() == t.key()))
            .map(label)
            .collect();
        if !names.is_empty() {
            parts.push(format!("{} {}", state.label(), names.join(", ")));
        }
    }
    parts.join(" \u{b7} ")
}

/// "12 of 48 chapters · 31,200 of 86,000 words" while a filter is on (§5), so a filtered
/// list is never taken for the book; "" with none.
pub(super) fn header_counts(state: BookState, store: AppStore) -> String {
    let rows = current(state, store);
    if !rows.active {
        return String::new();
    }
    let counts = store.word_counts.get();
    let total = binder_model::words_of(&rows.total_bodies, &counts);
    let shown = binder_model::words_of(&rows.matched_bodies, &counts);
    format!(
        "{} \u{b7} {} of {} words",
        rows.count_text(),
        binder_model::group(shown),
        binder_model::group(total)
    )
}

/// The filter's toggle in the Manuscript header: a button, pressed while the bar is
/// open, marked while a filter is on (a dot as well as the colour).
pub(super) fn render_toggle(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let toggle = move || state.ms_filter_open.set(!state.ms_filter_open.get());
    rsx! {
        span {
            class: {move || {
                let mut c = String::from("bsec-add bsec-filter");
                if state.ms_filter_open.get() {
                    c.push_str(" open");
                }
                if active(state, store) {
                    c.push_str(" on");
                }
                c
            }},
            id: "ms-filter-toggle",
            role: "button",
            tabindex: "0",
            aria-pressed: {move || state.ms_filter_open.get().to_string()},
            aria-label: {move || if active(state, store) { "Filter the manuscript (a filter is on)" } else { "Filter the manuscript" }},
            title: "Filter the manuscript by status and POV",
            onclick: toggle,
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    toggle();
                    return true;
                }
                false
            },
            {render_tabler_icon(__scope, TablerIcon::Filter, TablerIconStyle::Outline)}
            if active(state, store) {
                span { class: "bsec-filter-dot", aria-hidden: "true" }
            }
        }
    }
}

fn chip_node(__scope: &mut RenderScope, state: BookState, row: ChipRow) -> NodeHandle {
    let term = row.term.clone();
    let key_term = row.term.clone();
    let (aria, title, key, label) = (row.aria.clone(), row.aria.clone(), row.key.clone(), row.label.clone());
    let (op, chip_state) = (row.op, row.state);
    rsx! {
        div {
            class: "fchip",
            data-state: {chip_state},
            data-key: {key.clone()},
            role: "button",
            tabindex: "0",
            aria-label: {aria.clone()},
            title: {title.clone()},
            onclick: move || state.ms_filter.set(state.ms_filter.get().cycled(&term)),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    state.ms_filter.set(state.ms_filter.get().cycled(&key_term));
                    return true;
                }
                false
            },
            span { class: "op", aria-hidden: "true", {op} }
            span { class: "lbl", {label.clone()} }
        }
    }
}

/// The status chips, or the POV ones, for the timeline's Filter menu.
pub(super) fn render_chips(__scope: &mut RenderScope, state: BookState, store: AppStore, statuses: bool) -> NodeHandle {
    rsx! {
        div { class: "notes-filter-chips",
            for row in chip_rows(state, store, statuses) {
                div { key: {row.key.clone()}, style: "display: contents;",
                    {chip_node(__scope, state, row.clone())}
                }
            }
        }
    }
}

/// The chip bar (shown while open, or while a filter is on so it can be cleared): the
/// status chips, the POV chips, **clear**, and the counts.
pub(super) fn render_bar(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let shown = move || state.ms_filter_open.get() || active(state, store);
    rsx! {
        div {
            class: "notes-filter ms-filter",
            id: "ms-filter",
            role: "group",
            aria-label: "Filter the manuscript",
            style: {move || if shown() { "" } else { "display:none;" }},
            div { class: "notes-filter-chips", id: "ms-filter-status",
                span { class: "ms-filter-lbl", "Status" }
                for row in chip_rows(state, store, true) {
                    div { key: {row.key.clone()}, style: "display: contents;",
                        {chip_node(__scope, state, row.clone())}
                    }
                }
            }
            div { class: "notes-filter-chips", id: "ms-filter-pov",
                span { class: "ms-filter-lbl", "POV" }
                for row in chip_rows(state, store, false) {
                    div { key: {row.key.clone()}, style: "display: contents;",
                        {chip_node(__scope, state, row.clone())}
                    }
                }
                if active(state, store) {
                    div {
                        class: "notes-filter-clear",
                        id: "ms-filter-clear",
                        role: "button",
                        tabindex: "0",
                        aria-label: "Clear the manuscript filter",
                        onclick: move || clear(state),
                        onkeydown: move |e: &rinch::prelude::KeyEventData| {
                            if e.key == "Enter" || e.is_space() {
                                clear(state);
                                return true;
                            }
                            false
                        },
                        "clear"
                    }
                }
            }
            // What the filter says in words (the counts are in the header above).
            div { class: "ms-filter-said", id: "ms-filter-status-line", role: "status",
                {move || {
                    let said = summary(state, store);
                    if said.is_empty() { "Nothing filtered".to_string() } else { said }
                }}
            }
        }
    }
}
