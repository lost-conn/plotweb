//! The page's tools, each where it is used (the sidebar's title row, the binder's headers
//! and rows, the strip under them) and all of them on the tools rail, which stands in for
//! the sidebar while the binder is a sheet. What each does is here once.
//!
//! Each shows its view in the focused pane (`surface::set_view`, which writes the pane out
//! first, and focuses a pane that shows it already, §8.1); with split panes on it opens by
//! the rules of §3.2 (`stage::open_tool`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::binder_model;
use crate::panes_model::{Opened, View};
use crate::router;
use crate::store::{AppStore, Route};

use super::BookPane;
use super::stage::{self, How};
use super::state::BookState;
use super::{flush, open_ms, panes, panes_store, surface};

/// Leaving the book page: every pane is written out (`flush::flush_all`, §7.4), and the
/// layout record with them. An edit of the last few seconds would be lost otherwise.
pub(super) fn leave_page(state: BookState, store: AppStore) {
    flush::flush_all(state, store);
    panes_store::save_now(state);
}

pub(super) fn all_projects(state: BookState, store: AppStore) {
    leave_page(state, store);
    router::navigate(Route::Dashboard);
}

pub(super) fn sign_out(state: BookState, store: AppStore) {
    leave_page(state, store);
    crate::logout::sign_out(store);
}

pub(super) fn toggle_theme(store: AppStore) {
    store.dark_mode.update(|d| *d = !*d);
}

pub(super) fn toggle_presets(state: BookState) {
    state.presets_open.update(|open| *open = !*open);
}

/// The open manuscript's typography (P9c), shown unless a pane shows it already.
pub(super) fn typography(state: BookState, store: AppStore) {
    if state.split {
        stage::open_tool(state, store, BookPane::Typography, How::pressed());
        return;
    }
    let root = open_ms::current(state, store);
    let previous = state.typography_of.get();
    state.typography_of.set(root.clone());
    match surface::show(state, store, BookPane::Typography) {
        Opened::Placed(_) => panes::typography::show_open_manuscripts(state, store),
        _ => {
            if previous != root {
                state.typography_of.set(previous);
            }
        }
    }
    store.sidebar_open.set(false);
}

/// The beta readers of manuscript `root` (its row's button), which becomes the open one: a
/// link made there reads it. `None`: of the open manuscript, as the rail opens them.
pub(super) fn beta_readers(state: BookState, store: AppStore, root: Option<&str>) {
    if state.split {
        match root {
            Some(root) => {
                stage::open_tool_view(state, store, View::BetaReaders(Some(root.to_string())), How::pressed())
            }
            None => stage::open_tool(state, store, BookPane::BetaReaders, How::pressed()),
        }
        return;
    }
    if let Some(root) = root {
        // Written out before the open manuscript changes under it (its fonts, §5.2).
        flush::flush_surface(state, store, state.focused());
        open_ms::open(state, store, root);
    }
    surface::show(state, store, BookPane::BetaReaders);
    store.sidebar_open.set(false);
}

/// The open manuscript's versions (P9c), named only when there are several.
pub(super) fn history(state: BookState, store: AppStore) {
    if state.split {
        stage::open_tool(state, store, BookPane::History, How::pressed());
        return;
    }
    let root = open_ms::current(state, store);
    let previous = state.history_of.get();
    state.history_of.set(root.clone());
    store.sidebar_open.set(false);
    match surface::show(state, store, BookPane::History) {
        Opened::Placed(_) => state.history.reload(&state.bid_signal.get(), open_ms::param(state, store)),
        _ => {
            if previous != root {
                state.history_of.set(previous);
            }
        }
    }
}

pub(super) fn timeline(state: BookState, store: AppStore) {
    if state.split {
        stage::open_tool(state, store, BookPane::Timeline, How::pressed());
        return;
    }
    if let Opened::Placed(_) = surface::show(state, store, BookPane::Timeline) {
        state.focused().timeline_back.set(None);
    }
    store.sidebar_open.set(false);
}

/// Who is joined to whom, from the note last open. A page some pane shows already is only
/// focused, as it was left.
pub(super) fn connections(state: BookState, store: AppStore) {
    if state.split {
        if state.layout.with(|l| l.find(&View::Connections)).is_none() {
            panes::connections::start(state, store);
        }
        stage::open_tool(state, store, BookPane::Connections, How::pressed());
        return;
    }
    if !matches!(state.focused().view.get(), BookPane::Connections) {
        panes::connections::start(state, store);
    }
    surface::show(state, store, BookPane::Connections);
    store.sidebar_open.set(false);
}

/// The open manuscript's pages (P9c), named only when there are several.
pub(super) fn preview(state: BookState, store: AppStore) {
    let manuscript = open_ms::param(state, store);
    open_preview(state, store, manuscript, None);
}

/// The preview of `section`'s own manuscript, opened at it.
pub(super) fn preview_at(state: BookState, store: AppStore, section: &str) {
    let manuscript = store.binder.with(|b| {
        b.as_ref().filter(|v| v.several()).and_then(|v| v.manuscript_of.get(section).cloned())
    });
    open_preview(state, store, manuscript, Some(section.to_string()));
}

pub(super) fn open_preview(state: BookState, store: AppStore, manuscript: Option<String>, section: Option<String>) {
    leave_page(state, store);
    router::navigate(Route::ReaderPreview(state.bid_signal.get(), manuscript, section));
}

// ── Feedback waiting for the author ──────────────────────────────────────────

type Waiting = Rc<BTreeMap<String, usize>>;

thread_local! {
    static WAITING: Cell<Option<Memo<Waiting>>> = const { Cell::new(None) };
}

/// Count each manuscript's waiting feedback once per change of the feedback, the links or
/// the structure, never per row (once per book page).
pub(super) fn install(state: BookState, store: AppStore) {
    let memo = Memo::new(move || {
        let (feedback, links) = (state.beta_feedback.get(), state.beta_links.get());
        let book = state.bid_signal.get();
        store.binder.with(|b| {
            Rc::new(
                b.as_ref()
                    .filter(|v| v.book_id == book)
                    .map(|v| binder_model::feedback_waiting(v, &feedback, &links))
                    .unwrap_or_default(),
            )
        })
    });
    WAITING.with(|w| w.set(Some(memo)));
}

/// How much feedback waits on manuscript `root`; `None`: in the whole project (a book
/// without a binder lists its manuscripts as one).
fn waiting(state: BookState, root: Option<&str>) -> usize {
    match root {
        Some(root) => WAITING
            .with(Cell::get)
            .filter(|memo| memo.is_alive())
            .map_or(0, |memo| memo.get().get(root).copied().unwrap_or(0)),
        None => state.beta_feedback.with(|f| f.iter().filter(|f| !f.resolved).count()),
    }
}

// ── Buttons ──────────────────────────────────────────────────────────────────

/// Enter or Space: a button's click by keyboard.
pub(super) fn activates(e: &KeyEventData) -> bool {
    e.key == "Enter" || e.is_space()
}

/// One tool of the strip or the rail.
pub(super) fn tool(
    __scope: &mut RenderScope,
    tip: &'static str,
    icon: TablerIcon,
    act: impl Fn() + Copy + 'static,
) -> NodeHandle {
    rsx! {
        div {
            class: "tool", role: "button", tabindex: "0",
            data-tip: tip, aria-label: tip,
            onclick: act,
            onkeydown: move |e: &KeyEventData| activates(e) && { act(); true },
            {render_tabler_icon(__scope, icon, TablerIconStyle::Outline)}
        }
    }
}

/// A button on a header of the sidebar (`id`).
pub(super) fn header_button(
    __scope: &mut RenderScope,
    id: &'static str,
    tip: &'static str,
    icon: TablerIcon,
    act: impl Fn() + Copy + 'static,
) -> NodeHandle {
    rsx! {
        span {
            class: "bsec-add", id: id, role: "button", tabindex: "0",
            title: tip, aria-label: tip,
            onclick: act,
            onkeydown: move |e: &KeyEventData| activates(e) && { act(); true },
            {render_tabler_icon(__scope, icon, TablerIconStyle::Outline)}
        }
    }
}

/// The Beta readers button of manuscript `root`, named `title` (`None`: a book without a
/// binder), with how much feedback waits there.
pub(super) fn readers_button(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    manuscript: Option<(String, String)>,
) -> NodeHandle {
    let (root, title) = manuscript.unzip();
    let root = Signal::new(root);
    let count = move || root.with(|r| waiting(state, r.as_deref()));
    let name = match title {
        Some(title) => format!("Beta readers of {title}"),
        None => "Beta readers".to_string(),
    };
    let act = move || beta_readers(state, store, root.get().as_deref());
    rsx! {
        span {
            class: "bact breaders", role: "button", tabindex: "0",
            title: {move || binder_model::waiting_text("Beta readers", count())},
            aria-label: {move || binder_model::waiting_text(&name, count())},
            onclick: act,
            onkeydown: move |e: &KeyEventData| activates(e) && { act(); true },
            {render_tabler_icon(__scope, TablerIcon::Users, TablerIconStyle::Outline)}
            if count() > 0 {
                span { class: "badge", aria-hidden: "true",
                    {move || match count() { n if n > 99 => "99+".to_string(), n => n.to_string() }}
                }
            }
        }
    }
}

/// The button that opens the preview at a chapter or scene (`title`).
pub(super) fn preview_button(
    __scope: &mut RenderScope,
    title: &str,
    act: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let name = format!("Preview {title} as reader");
    rsx! {
        span {
            class: "bact bprev", role: "button", tabindex: "0",
            title: "Preview as reader", aria-label: name,
            onclick: act,
            onkeydown: move |e: &KeyEventData| activates(e) && { act(); true },
            {render_tabler_icon(__scope, TablerIcon::Eye, TablerIconStyle::Outline)}
        }
    }
}
