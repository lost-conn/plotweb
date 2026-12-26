//! The collapse buttons of the sidebar, the header and the toolbar, the slim handles left
//! where a collapsed one was, and the bar brought up over the text from there. The states
//! and their rules are `bars_model`'s; this hears the pointer and the keyboard, draws, keeps
//! the place in the text when a bar's room comes or goes, and sees that the keyboard is never
//! left in something that is no longer shown.
//!
//! A bar is `.bar` in a [`slot`], beside its `.bar-handle`; the sidebar, which can also be a
//! sheet, is its own. Whatever is put in a header or a toolbar goes in the node its slot is
//! given; if it opens something drawn outside the bar, [`in_use`] has to say so.

use std::cell::Cell;

use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::chrome_settings::{self, Bar};
use crate::store::AppStore;

use super::bars_model::{Event, PAGE, Place};
use super::state::{BookState, PaneState};
use super::{columns, scene_card, stage, tap_through, tools};

/// How long the pointer rests on a handle before the bar comes up: one passing over, on its
/// way to a line of the text, brings nothing up between it and the line.
const REST_MS: u32 = 120;
/// How long it may be off the bar before the bar goes.
const LEAVE_MS: u32 = 220;

pub(super) const SIDEBAR: Place = (Bar::Sidebar, PAGE);

thread_local! {
    /// The pointer last heard of is a finger, or a mouse with a button held: neither hovers.
    static NOT_HOVERING: Cell<bool> = const { Cell::new(false) };
    /// What was last used on a bar is the pointer, not the keyboard.
    static BY_POINTER: Cell<bool> = const { Cell::new(false) };
    /// The handle the page itself is giving the keyboard to.
    static QUIET: Cell<Option<Place>> = const { Cell::new(None) };
}

/// Whether `bar` is collapsed. The sidebar never is while the binder is a sheet; on a phone,
/// where it always is one, the styles see to it whatever the panes.
pub(super) fn collapsed(state: BookState, store: AppStore, bar: Bar) -> bool {
    store.collapsed.get().has(bar) && !(bar == Bar::Sidebar && stage::sheet(state))
}

fn up(state: BookState, at: Place) -> bool {
    state.bars.with(|b| b.up(at).is_some())
}

/// `base` with what the styles need to know of the bar at `at`.
pub(super) fn class(state: BookState, store: AppStore, at: Place, base: &str) -> String {
    let mut class = base.to_string();
    if collapsed(state, store, at.0) {
        class.push_str(" is-away");
        if up(state, at) {
            class.push_str(" is-up");
        }
    }
    class
}

/// Whether something opened from `bar` is still open, away from the bar itself (what has the
/// keyboard in the bar needs no saying).
fn in_use(state: BookState, store: AppStore, (bar, pane): Place) -> bool {
    match bar {
        Bar::Sidebar => {
            state.binder_menu.with(|m| m.is_some())
                || state.binder_renaming.with(|r| r.is_some())
                || state.binder_move_to.with(|m| m.is_some())
                || state.binder_drag.with(|d| d.is_some())
                || state.pane_drag.with(|d| d.is_some())
                || state.presets_open.get()
                || state.new_ms_open.get()
                || state.delete_ms.with(|m| m.is_some())
                || state.dup_ms.with(|m| m.is_some())
                || state.show_book_settings_modal.get()
        }
        // The scene card's pickers, and its sheet.
        Bar::Header => state.pane(pane).is_some_and(|p| scene_card::in_use(state.at(p), store)),
        // The list of text presets.
        Bar::Toolbar => state.pane(pane).is_some_and(|p| p.tools.preset_menu.is_open()),
    }
}

/// Once per page, before anything is drawn: Escape asks what is drawn later first.
pub(super) fn install(__scope: &mut RenderScope, state: BookState, store: AppStore) {
    let on_escape = rinch_core::push_dismiss_handler(0, move || state.live() && escape(state, store));
    __scope.on_cleanup(move || drop(on_escape));
    let_go_unused(__scope, state, store, SIDEBAR);
    // A sheet is not a bar that is up.
    let away = Memo::new(move || collapsed(state, store, Bar::Sidebar));
    __scope.create_effect(move || {
        if !away.get() {
            untracked(|| state.bars.update(|b| b.settled(Bar::Sidebar)));
        }
    });
    watch(state, store);
}

/// Once what was opened from the bar at `at` is closed, it may be nothing holds it up.
fn let_go_unused(__scope: &mut RenderScope, state: BookState, store: AppStore, at: Place) {
    let used = Memo::new(move || in_use(state, store, at));
    __scope.create_effect(move || {
        if !used.get() {
            keyboard_moved(state, store, at);
        }
    });
}

/// Follow what kind of pointer it is (web; the desktop has a mouse). Before rinch says that
/// it entered anything.
fn watch(state: BookState, store: AppStore) {
    use wasm_bindgen::JsCast;
    NOT_HOVERING.with(|n| n.set(false));
    let Some(window) = crate::platform::window() else { return };
    let heard = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
        // Never taken off the window, so it outlives this page (see `book_page`).
        if !state.live() {
            return;
        }
        let Some(pointer) = event.dyn_ref::<web_sys::PointerEvent>() else { return };
        let finger = pointer.pointer_type() == "touch";
        NOT_HOVERING.with(|n| n.set(finger || pointer.buttons() != 0));
        // A finger down anywhere else: the mouse that held a bar up is not in use.
        if finger && event.type_() == "pointerdown" {
            let on = event
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|el| el.closest("[data-bar]").ok().flatten())
                .and_then(|el| el.get_attribute("data-bar"));
            for at in untracked(|| state.bars.with(|b| b.places())) {
                if on.as_deref() != Some(key(at).as_str()) {
                    hear(state, store, at, Event::PointerLeft);
                }
            }
        }
    }) as Box<dyn FnMut(_)>);
    for name in ["pointerdown", "pointermove", "pointerup"] {
        window.add_event_listener_with_callback_and_bool(name, heard.as_ref().unchecked_ref(), true).ok();
    }
    heard.forget();
}

fn hear(state: BookState, store: AppStore, at: Place, event: Event) -> bool {
    untracked(|| {
        if !collapsed(state, store, at.0) {
            return false;
        }
        let mut bars = state.bars.get();
        let changed = bars.hear(at, event, in_use(state, store, at));
        if changed {
            // Not left in what is no longer shown: a button pressed there had it.
            let let_go = event != Event::Escape && bars.up(at).is_none() && keyboard_in(state, at) == Some(Part::Bar);
            state.bars.set(bars);
            if let_go {
                to_text(state, at);
            }
        }
        changed
    })
}

/// Do `f` in `ms`, unless the pointer comes to or leaves `at` before that.
fn unless_moved(state: BookState, at: Place, ms: u32, f: impl Fn() + 'static) {
    let turn = pointer_moved(state, at);
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(ms, move || {
            if state.live() && untracked(|| state.bar_turns.with(|t| t.get(&at) == Some(&turn))) {
                f();
            }
        })
    });
}

fn pointer_moved(state: BookState, at: Place) -> u64 {
    let turn = untracked(|| state.bar_turns.with(|t| t.get(&at).copied())).unwrap_or(0) + 1;
    state.bar_turns.update(|t| {
        t.insert(at, turn);
    });
    turn
}

pub(super) fn pointer_came(state: BookState, store: AppStore, at: Place) {
    if untracked(|| up(state, at)) {
        pointer_moved(state, at);
        BY_POINTER.with(|p| p.set(true));
        hear(state, store, at, Event::PointerCame);
    } else if !NOT_HOVERING.with(Cell::get) {
        unless_moved(state, at, REST_MS, move || {
            if !NOT_HOVERING.with(Cell::get) {
                BY_POINTER.with(|p| p.set(true));
                hear(state, store, at, Event::PointerCame);
            }
        });
    }
}

pub(super) fn pointer_left(state: BookState, store: AppStore, at: Place) {
    unless_moved(state, at, LEAVE_MS, move || {
        // A field of it pressed and not said yet: the desktop tells of the keyboard only
        // while its window is in front.
        if in_field(state) && keyboard_in(state, at) == Some(Part::Bar) {
            hear(state, store, at, Event::KeyboardCame(false));
        }
        hear(state, store, at, Event::PointerLeft);
    });
}

pub(super) fn keyboard_came(state: BookState, store: AppStore, at: Place, on_handle: bool) {
    if on_handle && QUIET.with(|q| q.take()) == Some(at) {
        return;
    }
    // A press on a button gives it the keyboard too, which is no reason to stay once the
    // pointer has left. A field pressed is.
    if on_handle {
        BY_POINTER.with(|p| p.set(false));
    } else if BY_POINTER.with(Cell::get) && !in_field(state) {
        return;
    }
    hear(state, store, at, Event::KeyboardCame(on_handle));
}

/// A key pressed in the bar: it is the keyboard that is in use there, however it came.
pub(super) fn key_pressed(state: BookState, store: AppStore, at: Place, e: &KeyEventData) {
    if e.key != "Escape" {
        BY_POINTER.with(|p| p.set(false));
        hear(state, store, at, Event::KeyboardCame(false));
    }
}

/// Whether the keyboard is in something typed into.
fn in_field(state: BookState) -> bool {
    untracked(|| state.workspace.get())
        .and_then(|w| w.active_element())
        .and_then(|el| el.tag_name())
        .is_some_and(|tag| matches!(tag.to_ascii_lowercase().as_str(), "input" | "textarea" | "select"))
}

/// The keyboard left something of the bar at `at`, or what was opened from it closed: once
/// it has arrived where it is going, does it still hold the bar up?
pub(super) fn keyboard_moved(state: BookState, store: AppStore, at: Place) {
    if untracked(|| !up(state, at)) {
        return;
    }
    let ask = move || {
        if state.live() {
            let gone = keyboard_in(state, at).is_none();
            hear(state, store, at, if gone { Event::KeyboardLeft } else { Event::Unused });
        }
    };
    // Two turns: what closes (a picker, the synopsis' field) gives the keyboard back in the
    // first.
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            rinch_core::reactive::unowned(|| rinch_core::set_timeout(0, ask));
        })
    });
}

fn escape(state: BookState, store: AppStore) -> bool {
    let mut taken = false;
    for at in untracked(|| state.bars.with(|b| b.places())) {
        let was = untracked(|| state.bars.with(|b| b.up(at)));
        let keyboard = keyboard_in(state, at);
        if !hear(state, store, at, Event::Escape) {
            continue;
        }
        taken = true;
        match keyboard {
            None | Some(Part::Handle) => {}
            Some(Part::Bar) if was.is_some_and(|w| w.tabbed) => to_handle(state, at),
            Some(Part::Bar) => to_text(state, at),
        }
    }
    taken
}

/// Expand or collapse `at`'s bar, for good and in every pane; `by_key`: with the keyboard on
/// the button, which goes on to the button that undoes it.
fn set(state: BookState, store: AppStore, at: Place, to_collapsed: bool, by_key: bool) {
    // The handle, or the text, is under the finger next.
    tap_through::opened();
    let keyboard = keyboard_in(state, at);
    keep_the_place(state, || {
        rinch_core::batch(|| {
            let next = store.collapsed.get().with(at.0, to_collapsed);
            store.collapsed.set(next);
            state.bars.update(|b| b.settled(at.0));
            chrome_settings::persist(next);
        });
    });
    pointer_moved(state, at);
    if by_key {
        if to_collapsed {
            to_handle(state, at);
        } else {
            give_keyboard(state, at, "[aria-expanded]:not(.bar-handle)");
        }
    } else if to_collapsed && keyboard.is_some() {
        to_text(state, at);
    }
}

/// The keyboard to the handle, which does not bring the bar up again.
fn to_handle(state: BookState, at: Place) {
    if keyboard_in(state, at) != Some(Part::Handle) {
        QUIET.with(|q| q.set(Some(at)));
        give_keyboard(state, at, ".bar-handle");
    }
}

/// The keyboard to the text of the pane `at` is in; for the sidebar, of the focused one.
fn to_text(state: BookState, at: Place) {
    let pane = if at.1 == PAGE { state.focused().id } else { at.1 };
    stage::keyboard_to(state, pane, true);
}

/// Once what was just shown is drawn.
fn give_keyboard(state: BookState, at: Place, which: &'static str) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live()
                && let Some(page) = state.workspace.get()
            {
                // A pane has a scene's and a note's, one of them shown.
                let all = page.query_selector_all(&format!("[data-bar=\"{}\"]{which}", key(at)));
                if let Some(el) = all.iter().find(|el| el.is_rendered()) {
                    el.focus();
                }
            }
        })
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Handle,
    Bar,
}

/// Where in the bar at `at` the keyboard is, if it is.
fn keyboard_in(state: BookState, at: Place) -> Option<Part> {
    let mut node = untracked(|| state.workspace.get())?.active_element();
    while let Some(el) = node {
        if el.get_attribute("data-bar").is_some_and(|k| k == key(at)) {
            let handle = el.get_attribute("class").is_some_and(|c| c.contains("bar-handle"));
            return Some(if handle { Part::Handle } else { Part::Bar });
        }
        node = el.parent_node();
    }
    None
}

/// `data-bar` of everything that is `at`'s.
pub(super) fn key((bar, pane): Place) -> String {
    format!("{}:{pane}", bar.name())
}

// ── The place in the text ────────────────────────────────────────────────────

/// How long the panes may take to be drawn at their new size.
pub(super) const DRAWN_MS: u32 = 80;

/// Do `change`, which gives the text more room or less, and show the same text again in every
/// pane. A scene in columns sees to itself (`columns`), as for any other change of size.
pub(super) fn keep_the_place(state: BookState, change: impl FnOnce()) {
    let kept: Vec<Kept> = untracked(|| state.all_panes().into_iter().filter_map(Kept::of).collect());
    change();
    kept.iter().for_each(Kept::put_back);
    let kept = std::rc::Rc::new(kept);
    rinch_core::reactive::unowned(|| {
        for ms in [0, DRAWN_MS] {
            let kept = kept.clone();
            rinch_core::set_timeout(ms, move || {
                if state.live() {
                    kept.iter().filter(|k| k.pane.loaded.get() == k.node).for_each(Kept::put_back);
                }
            });
        }
    });
}

/// What one pane showed.
struct Kept {
    pane: PaneState,
    node: Option<String>,
    scroller: NodeHandle,
    /// The first block in sight, and how far its top was under the pane's: in px, or as a
    /// share of the block, where it began above.
    block: Option<(NodeHandle, f32)>,
    caret_seen: bool,
}

impl Kept {
    fn of(pane: PaneState) -> Option<Self> {
        pane.node()?;
        let scroller = stage::scroller(pane)?;
        if columns::in_columns(&scroller) {
            return None;
        }
        let edge = scroller.bounding_rect()?;
        // At its very top it stays there.
        let block = (scroller.scroll_top() > 0.0)
            .then(|| {
                scroller.query_selector("[data-pm-editor]")?.children().into_iter().find_map(|block| {
                    let r = block.bounding_rect().filter(|r| r.height > 0.0 && r.width > 0.0)?;
                    let from = r.y - edge.y;
                    (r.y + r.height > edge.y + 1.0).then(|| (block, if from < 0.0 { from / r.height } else { from }))
                })
            })
            .flatten();
        Some(Kept { pane, node: pane.loaded.get(), caret_seen: caret_seen(pane, &scroller), scroller, block })
    }

    fn put_back(&self) {
        if columns::in_columns(&self.scroller) {
            return;
        }
        if let Some((block, from)) = &self.block
            && let (Some(edge), Some(r)) = (self.scroller.bounding_rect(), block.bounding_rect())
            && r.height > 0.0
        {
            let wanted = if *from < 0.0 { from * r.height } else { *from };
            let off = r.y - edge.y - wanted;
            if off.abs() >= 1.0 {
                self.scroller.set_scroll_top(self.scroller.scroll_top() + off as f64);
            }
        }
        if self.caret_seen && !caret_seen(self.pane, &self.scroller) {
            let handle = self.pane.handle.get();
            let at = handle.selection().head();
            handle.scroll_into_view(at, at);
        }
    }
}

fn caret_seen(pane: PaneState, scroller: &NodeHandle) -> bool {
    let handle = pane.handle.get();
    let (Some(caret), Some(edge)) = (handle.caret_rect(handle.selection().head()), scroller.bounding_rect()) else {
        return false;
    };
    caret.y >= edge.y && caret.y + caret.height <= edge.y + edge.height
}

// ── Drawing ──────────────────────────────────────────────────────────────────

/// `bar`, the header or the toolbar of `pane`, with its collapse button and its handle.
/// `style`: of the whole of it.
pub(super) fn slot(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    bar: Bar,
    style: impl Fn() -> &'static str + Copy + 'static,
    content: NodeHandle,
) -> NodeHandle {
    let at = (bar, pane.id);
    __scope.on_cleanup(move || {
        if state.bars.is_alive() && untracked(|| up(state, at)) {
            state.bars.update(|b| b.gone(at));
        }
    });
    let_go_unused(__scope, state, store, at);
    let base = format!("bar-slot {}-slot", bar.name());
    rsx! {
        div {
            class: {move || class(state, store, at, &base)},
            style: {move || style()},
            {handle(__scope, state, store, at)}
            div {
                class: "bar",
                data-bar: key(at),
                onmouseenter: move || pointer_came(state, store, at),
                onmouseleave: move || pointer_left(state, store, at),
                onfocusin: move || keyboard_came(state, store, at, false),
                onfocusout: move || keyboard_moved(state, store, at),
                onkeydown: move |e: &KeyEventData| { key_pressed(state, store, at, e); false },
                {content}
                {toggle(__scope, state, store, at, "bar-toggle")}
            }
        }
    }
}

/// What is left of a collapsed bar, and what brings it back: pressed, for good.
pub(super) fn handle(__scope: &mut RenderScope, state: BookState, store: AppStore, at: Place) -> NodeHandle {
    let expand = move |by_key| set(state, store, at, false, by_key);
    rsx! {
        div {
            class: "bar-handle", role: "button", tabindex: "0",
            data-bar: key(at),
            // A press leaves the keyboard in the text.
            data-nofocus: "true",
            aria-label: {format!("Expand {}", at.0.name())},
            aria-expanded: "false",
            onmouseenter: move || pointer_came(state, store, at),
            onmouseleave: move || pointer_left(state, store, at),
            onfocusin: move || keyboard_came(state, store, at, true),
            onfocusout: move || keyboard_moved(state, store, at),
            onclick: move || expand(false),
            onkeydown: move |e: &KeyEventData| tools::activates(e) && { expand(true); true },
            div { class: "bar-grip" }
        }
    }
}

/// The bar's own button: collapses it, or, while it is up, expands it.
pub(super) fn toggle(__scope: &mut RenderScope, state: BookState, store: AppStore, at: Place, class: &'static str) -> NodeHandle {
    let away = move || collapsed(state, store, at.0);
    let label = move || format!("{} {}", if away() { "Expand" } else { "Collapse" }, at.0.name());
    let press = move |by_key| set(state, store, at, !untracked(away), by_key);
    let (collapse, expand) = match at.0 {
        Bar::Sidebar => (TablerIcon::LayoutSidebarLeftCollapse, TablerIcon::LayoutSidebarLeftExpand),
        _ => (TablerIcon::LayoutNavbarCollapse, TablerIcon::LayoutNavbarExpand),
    };
    rsx! {
        div {
            class: class, role: "button", tabindex: "0",
            data-bar: key(at),
            data-nofocus: "true",
            title: {move || label()},
            aria-label: {move || label()},
            aria-expanded: {move || if away() { "false" } else { "true" }},
            onclick: move || press(false),
            onkeydown: move |e: &KeyEventData| tools::activates(e) && { press(true); true },
            if away() {
                {render_tabler_icon(__scope, expand, TablerIconStyle::Outline)}
            } else {
                {render_tabler_icon(__scope, collapse, TablerIconStyle::Outline)}
            }
        }
    }
}

/// The handles and the bars of a scene's and a note's page, and the sidebar's.
pub(super) const BARS_CSS: &str = r#"
.bar-slot { position: relative; flex-shrink: 0; }
.bar {
    display: flex; align-items: center;
    background: var(--pw-color-deep); border-bottom: 1px solid var(--rinch-color-border);
}
.bar > :first-child { flex: 1; min-width: 0; }
/* The header is as tall as the scene card makes it: its button stays on the title's line. */
.header-slot > .bar { align-items: flex-start; }
.header-slot > .bar > .bar-toggle { margin-top: 11px; }
.bar-toggle {
    flex: none; display: flex; align-items: center; justify-content: center;
    width: 28px; height: 28px; margin-right: 10px;
    border-radius: var(--pw-radius-sm); color: var(--rinch-color-placeholder); cursor: pointer;
}
.bar-toggle svg { width: 18px; height: 18px; }
.bar-toggle:hover { background: var(--pw-hairline); color: var(--rinch-color-text); }
.bar-toggle:focus-visible { outline: none; box-shadow: var(--pw-focus-ring); }

.bar-handle { display: none; align-items: center; justify-content: center; box-sizing: border-box; cursor: pointer; background: var(--pw-color-deep); }
.bar-slot.is-away > .bar-handle { display: flex; height: 12px; border-bottom: 1px solid var(--pw-hairline); }
.bar-grip { width: 36px; height: 3px; border-radius: 2px; background: var(--rinch-color-placeholder); opacity: .6; }
.bar-handle:hover .bar-grip { background: var(--rinch-color-teal-6); opacity: 1; }
.bar-handle:focus-visible { outline: none; box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6); }
.bar-slot.is-away > .bar { display: none; }
/* Up: over the text, beside its handle. The header's over the toolbar's. */
.bar-slot.is-away.is-up > .bar {
    display: flex; position: absolute; top: 100%; left: 0; right: 0; z-index: 24; box-shadow: var(--pw-shadow-2);
}
.bar-slot.header-slot.is-away.is-up > .bar { z-index: 25; }

@media (max-width: 768px) { .sidebar-toggle { display: none; } }
@media (min-width: 769px) {
    .book-workspace.sidebar-away { position: relative; }
    .book-workspace.sidebar-away > .bar-handle { display: flex; flex: none; width: 12px; border-right: 1px solid var(--rinch-color-border); }
    .book-workspace.sidebar-away > .bar-handle > .bar-grip { width: 3px; height: 36px; }
    .book-sidebar.is-away { display: none; }
    .book-sidebar.is-away.is-up {
        display: flex; position: absolute; left: 12px; top: 0; bottom: 0; z-index: 200; box-shadow: 8px 0 30px rgba(0, 0, 0, .3);
    }
}
/* What a collapsed note's header has to say about text that is not saved. */
.bar-alarm {
    position: absolute; top: 0; right: 12px; z-index: 23; padding: 0 8px; pointer-events: none;
    font-size: 12px; font-weight: 600; line-height: 18px; color: var(--rinch-color-red-6, #e03131);
    background: var(--pw-color-deep); border-radius: 0 0 var(--pw-radius-sm) var(--pw-radius-sm);
}
/* A finger's: there is no hover to help it. */
@media (any-pointer: coarse) {
    .bar-slot.is-away > .bar-handle { height: 28px; }
    .bar-toggle { width: 36px; height: 36px; }
    .header-slot > .bar > .bar-toggle { margin-top: 7px; }
    .bar-grip { width: 48px; height: 4px; }
}
@media (hover: none) { .bar-handle:hover .bar-grip { background: var(--rinch-color-placeholder); opacity: .6; } }
@media (min-width: 769px) and (any-pointer: coarse) {
    .book-workspace.sidebar-away > .bar-handle { width: 28px; }
    .book-workspace.sidebar-away > .bar-handle > .bar-grip { width: 4px; height: 48px; }
    .book-sidebar.is-away.is-up { left: 28px; }
}
"#;
