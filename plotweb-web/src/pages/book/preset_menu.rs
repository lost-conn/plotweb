//! The toolbar's text presets: a button, and the list it opens, each preset drawn in its look.
//! What choosing one does to the text is `plotweb_text::edit`'s; the presets are made in the
//! Typography pane (`panes::text_presets`).
//!
//! # The list
//!
//! Drawn beside the toolbar and not in it, which scrolls sideways and clips; it holds its bar
//! up while it is open (`bars::in_use`).
//!
//! | opened by | the keyboard while open | after a choice | Escape, or a press elsewhere |
//! | --- | --- | --- | --- |
//! | a press | stays in the text, with the selection | in the text | as it was |
//! | a key on the button | in the list, at the current one | on the button | on the button |
//!
//! | meanwhile | the list |
//! | --- | --- |
//! | a preset is made, changed or deleted, here or on another device | follows at once |
//! | the text is in one that was deleted | marks *Normal text*, which is how it looks; choosing that takes the leftover mark off |
//! | the pane shows something else | closes |
//!
//! With no presets it offers to make the first. *Edit presets…* opens the Typography page at
//! them, which is also how it is said that there is such a place.

use plotweb_common::text_preset;
use plotweb_text::edit::{self, Current};
use rinch::prelude::*;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use super::state::{BookState, PaneState};
use super::{BookPane, tools};
use crate::fonts;
use crate::store::AppStore;

/// A pane's list.
#[derive(Clone, Copy)]
pub(super) struct PresetMenu {
    /// Open, and where.
    pub at: Signal<Option<Place>>,
    /// What the text at the selection is in, as the toolbar last looked.
    pub current: Signal<Current>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    left: f32,
    top: f32,
    /// The room below, down to the soft keyboard if there is one.
    room: f32,
    /// By a key on the button.
    keyed: bool,
}

impl PresetMenu {
    pub fn new() -> Self {
        PresetMenu { at: Signal::new(None), current: Signal::new(Current::One(None)) }
    }

    pub fn is_open(&self) -> bool {
        self.at.with(|at| at.is_some())
    }
}

const WIDTH: f32 = 264.0;

/// Where the list goes under a button at `(x, bottom)` in a window `w` by `h`.
fn place(x: f32, bottom: f32, w: f32, h: f32, keyed: bool) -> Place {
    let top = bottom + 4.0;
    Place { left: x.min(w - WIDTH - 8.0).max(8.0), top, room: (h - top - 8.0).max(120.0), keyed }
}

/// The button of the toolbar on show: a pane has a scene's tools and a note's.
fn button(pane: PaneState) -> Option<NodeHandle> {
    let root = untracked(|| pane.root.get())?;
    root.query_selector_all(".preset-button").into_iter().find(NodeHandle::is_rendered)
}

/// Whether the keyboard is on the button (it came by Tab: a press leaves it where it was).
fn on_button(pane: PaneState) -> bool {
    button(pane).is_some_and(|b| b.active_element().is_some_and(|on| on.node_id() == b.node_id()))
}

fn toggle(pane: PaneState) {
    let menu = pane.tools.preset_menu;
    if menu.is_open() {
        menu.at.set(None);
        return;
    }
    // A text still opening, or one only to read, takes no preset.
    if pane.handle.get().is_read_only() {
        return;
    }
    let Some(at) = button(pane).and_then(|b| b.bounding_rect()) else { return };
    let click = get_click_context();
    let (mut w, mut h) = (click.viewport_width, click.viewport_height);
    if let Some(window) = crate::platform::window() {
        let px = |v: Result<wasm_bindgen::JsValue, _>| v.ok().and_then(|v| v.as_f64()).map(|v| v as f32);
        w = px(window.inner_width()).unwrap_or(w);
        // A phone's keyboard covers the page's foot without making the page smaller.
        h = window.visual_viewport().map(|v| v.height() as f32).or(px(window.inner_height())).unwrap_or(h);
    }
    menu.current.set(edit::current(&pane.handle.get().state()));
    menu.at.set(Some(place(at.x, at.y + at.height, w.max(280.0), h, on_button(pane))));
}

/// Close it, and give the keyboard back to the button if the list had it.
fn close(pane: PaneState) {
    let was = pane.tools.preset_menu.at.get();
    pane.tools.preset_menu.at.set(None);
    if was.is_some_and(|at| at.keyed)
        && let Some(button) = button(pane)
    {
        button.focus();
    }
}

fn choose(pane: PaneState, id: Option<String>, on_edit: impl Fn()) {
    let keyed = pane.tools.preset_menu.at.get().is_some_and(|at| at.keyed);
    let handle = pane.handle.get();
    let before = handle.doc();
    if handle.update(|state| edit::put(state, id.as_deref())) {
        fonts::text_names(id.into_iter().collect());
    }
    pane.tools.preset_menu.current.set(edit::current(&handle.state()));
    if !handle.doc().same_ref(&before) {
        on_edit();
    }
    close(pane);
    if !keyed && !handle.is_read_only() {
        handle.focus();
    }
}

/// To the presets in the Typography page.
fn edit_presets(state: BookState, store: AppStore, pane: PaneState) {
    pane.tools.preset_menu.at.set(None);
    tools::typography(state, store);
    super::scene_nav::focus_once_drawn(state, move || {
        let shown = state.all_panes().into_iter().filter(|p| matches!(p.view.get(), BookPane::Typography));
        let Some(section) = shown.filter_map(|p| p.find("#text-presets")).find(NodeHandle::is_rendered) else {
            return false;
        };
        section.scroll_into_view();
        // Straight to the first one's name; a finger's keyboard would cover what it is for.
        let first = store.preset_list.with(Vec::is_empty) && !crate::platform::touch_first();
        first.then(|| section.query_selector(".tp-new")).flatten().unwrap_or(section).focus();
        true
    });
}

/// The toolbar's button, lit while the text is in a preset.
pub(super) fn render_button(__scope: &mut RenderScope, store: AppStore, pane: PaneState) -> NodeHandle {
    let menu = pane.tools.preset_menu;
    let class = |variant: &str| {
        let button = ActionIcon { variant: variant.into(), size: "sm".into(), ..Default::default() };
        format!("{} preset-button", button.class_string())
    };
    let (lit, plain) = (class("light"), class("subtle"));
    let in_one = move || match menu.current.get() {
        Current::One(id) => id.is_some_and(|id| store.text_presets.with(|p| p.contains_key(&id))),
        Current::Several => true,
    };
    rsx! {
        button {
            r#type: "button",
            title: "Text preset",
            aria-label: "Text preset",
            aria-haspopup: "menu",
            aria-expanded: {move || if menu.is_open() { "true" } else { "false" }},
            class: {move || if in_one() { lit.clone() } else { plain.clone() }},
            onclick: move || toggle(pane),
            {render_tabler_icon(__scope, TablerIcon::Typography, TablerIconStyle::Outline)}
        }
    }
}

/// The keyboard to the row `step` places on from the one that has it.
fn walk(list: &NodeHandle, step: isize) {
    let rows = list.query_selector_all(".tpm-row");
    let on = list.active_element().and_then(|on| rows.iter().position(|r| r.node_id() == on.node_id()));
    let at = match (on, step) {
        (_, isize::MIN) => 0,
        (_, isize::MAX) => rows.len().saturating_sub(1),
        (Some(on), step) => on.saturating_add_signed(step).min(rows.len().saturating_sub(1)),
        (None, _) => 0,
    };
    if let Some(row) = rows.get(at) {
        row.focus();
    }
}

/// The list, in one of `pane`'s two pages (`note`: a note's) and outside its bars. `on_edit`:
/// the text was changed.
pub(super) fn render(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    note: bool,
    on_edit: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let menu = pane.tools.preset_menu;
    let shown = Memo::new(move || {
        let here = match pane.view.get() {
            BookPane::Editor(_) => !note,
            BookPane::NoteEditor(_) => note,
            _ => false,
        };
        here && menu.is_open() && !state.read_only.get()
    });
    // What the pane shows next has its own text.
    let node = Memo::new(move || pane.node());
    __scope.create_effect(move || {
        node.get();
        untracked(|| menu.at.set(None));
    });
    __scope.on_cleanup(move || {
        if menu.at.is_alive() {
            menu.at.set(None);
        }
    });
    rsx! {
        Fragment {
            if shown.get() {
                {render_open(__scope, state, store, pane, on_edit)}
            }
        }
    }
}

fn render_open(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    on_edit: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let menu = pane.tools.preset_menu;
    __scope.create_effect(move || store.text_presets.with(|looks| fonts::load_presets(looks.values())));
    let listed = move |id: &str| store.text_presets.with(|p| p.contains_key(id));
    let ids = move || store.preset_list.with(|l| l.iter().map(|p| p.id.clone()).collect::<Vec<_>>());
    let normal = move || match menu.current.get() {
        Current::One(id) => !id.is_some_and(|id| listed(&id)),
        Current::Several => false,
    };
    let list = rsx! {
        div {
            class: "tpm",
            role: "menu",
            aria-label: "Text preset",
            data-nofocus: "true",
            style: {move || menu.at.get().map(|at| {
                format!("left:{:.0}px;top:{:.0}px;max-height:{:.0}px;width:{WIDTH}px;", at.left, at.top, at.room.min(420.0))
            }).unwrap_or_default()},
            if store.preset_list.with(Vec::is_empty) {
                div { class: "tpm-none",
                    "No presets yet. A preset is a font and a size with a name, for a letter, a sign or a ship's log."
                }
            }
            {item(__scope, normal, move || choose(pane, None, on_edit), |__scope| rsx! { span { class: "tpm-name", "Normal text" } })}
            for id in ids() {
                div { key: id.clone(), class: "tpm-slot",
                    {preset_item(__scope, store, pane, id.clone(), on_edit)}
                }
            }
            div { class: "tpm-line" }
            div {
                class: "tpm-row tpm-edit",
                role: "menuitem",
                tabindex: "-1",
                onclick: move || edit_presets(state, store, pane),
                onkeydown: move |e: &KeyEventData| tools::activates(e) && { edit_presets(state, store, pane); true },
                {move || if store.preset_list.with(Vec::is_empty) { "Make the first preset\u{2026}" } else { "Edit presets\u{2026}" }}
            }
        }
    };
    let walked = list.clone();
    let on_key = move |e: &KeyEventData| {
        match e.key.as_str() {
            "ArrowDown" => walk(&walked, 1),
            "ArrowUp" => walk(&walked, -1),
            "Home" => walk(&walked, isize::MIN),
            "End" => walk(&walked, isize::MAX),
            "Tab" => close(pane),
            _ => return false,
        }
        true
    };
    let escaped = rinch_core::push_dismiss_handler_within(&list, move || {
        let open = menu.at.is_alive() && menu.is_open();
        if open {
            close(pane);
        }
        open
    });
    __scope.on_cleanup(move || drop(escaped));
    // Opened by a key: the keyboard to the current one.
    let first = list.clone();
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, move || {
            if state.live() && menu.at.get().is_some_and(|at| at.keyed) {
                let on = first.query_selector(".tpm-row[aria-checked=\"true\"]").or_else(|| first.query_selector(".tpm-row"));
                if let Some(on) = on {
                    on.focus();
                }
            }
        })
    });
    let backdrop = rsx! { div { class: "tpm-backdrop", data-nofocus: "true", onclick: move || close(pane) } };
    backdrop.set_attribute(rinch_core::events::BACKDROP_ATTRIBUTE, "");
    rsx! {
        div { class: "tpm-holder", onkeydown: on_key,
            {backdrop}
            {list}
        }
    }
}

/// One line of the list that puts text in something.
fn item(
    __scope: &mut RenderScope,
    current: impl Fn() -> bool + Copy + 'static,
    act: impl Fn() + Clone + 'static,
    label: impl FnOnce(&mut RenderScope) -> NodeHandle,
) -> NodeHandle {
    let label = label(__scope);
    let keyed = act.clone();
    rsx! {
        div {
            class: "tpm-row",
            role: "menuitemradio",
            tabindex: "-1",
            aria-checked: {move || if current() { "true" } else { "false" }},
            onclick: move || act(),
            onkeydown: move |e: &KeyEventData| tools::activates(e) && { keyed(); true },
            span { class: "tpm-tick", aria-hidden: "true", {move || if current() { "\u{2713}" } else { "" }} }
            {label}
        }
    }
}

fn preset_item(
    __scope: &mut RenderScope,
    store: AppStore,
    pane: PaneState,
    id: String,
    on_edit: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let k = Signal::new(id.clone());
    let current = move || matches!(pane.tools.preset_menu.current.get(), Current::One(Some(on)) if on == k.get());
    let name = move || {
        store.preset_list.with(|l| l.iter().find(|p| p.id == k.get()).map(|p| p.name.clone())).unwrap_or_default()
    };
    let class = format!("tpm-name {}", text_preset::class(&id).unwrap_or_default());
    item(__scope, current, move || choose(pane, Some(k.get()), on_edit), |__scope| {
        rsx! { span { class: {class.clone()}, title: {move || name()}, {move || name()} } }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_stays_in_the_window() {
        assert_eq!(place(300.0, 100.0, 1280.0, 800.0, false), Place { left: 300.0, top: 104.0, room: 688.0, keyed: false });
        assert_eq!(place(1200.0, 100.0, 1280.0, 800.0, false).left, 1008.0);
        assert_eq!(place(200.0, 100.0, 390.0, 800.0, false).left, 118.0);
        assert_eq!(place(-30.0, 100.0, 390.0, 800.0, false).left, 8.0);
        // Over a phone's keyboard with next to nothing left, still something to press.
        assert_eq!(place(0.0, 300.0, 390.0, 320.0, true).room, 120.0);
    }
}
