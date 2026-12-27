//! The project's text presets in the Typography pane: where they are made, changed, put in
//! order and deleted (`plotweb_common::text_preset`). The rules of an edit that meets another
//! device's are `text_preset::list`'s; the words, `crate::preset_model`'s.
//!
//! # A row
//!
//! Keyed by the preset's id and read from the list as it is now, so a sync updates it in place
//! and never takes the keyboard or what is half typed:
//!
//! | meanwhile | the row being typed in |
//! | --- | --- |
//! | nothing | shows what is typed; Enter or leaving it keeps the name, Escape puts it back |
//! | the preset is changed on another device | the name typed stays, the rest is updated |
//! | it is deleted on another device | stays until it is left, then says that it was |
//! | another button of the list is pressed | the name is kept first |
//!
//! Offline nothing differs: the list is this device's copy, and the pane's status says "Saved
//! on this device". A refused push carries what was done here (`local_book::rescue`).
//!
//! # A delete
//!
//! At once, with what it did and an Undo in the place of the row's list, which brings back the
//! same id, so its passages are in it again. The Undo stays until the next delete or until the
//! page goes, and goes by itself when the preset is there again.

use plotweb_common::text_preset::{self, MAX_NAME, Preset, list::Change};
use rinch::prelude::*;

use super::super::state::{BookState, PaneState};
use super::typography::{catalog_line, filtered_fonts, font_option};
use crate::store::AppStore;
use crate::{fonts, preset_model as model};

/// What a pane's list keeps while it is worked in.
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct PresetEdits {
    /// The new preset's name, being typed.
    new_name: Signal<String>,
    /// A preset's name being typed and not kept yet (id, text).
    typed: Signal<Option<(String, String)>>,
    /// The rows drawn: the list, and one being typed in that is gone from it.
    rows: Signal<Vec<String>>,
    /// The preset whose fonts are open.
    pub fonts_of: Signal<Option<String>>,
    /// Why the last edit was not made.
    error: Signal<Option<String>>,
    /// The last one deleted here.
    deleted: Signal<Option<Preset>>,
}

impl PresetEdits {
    pub fn new() -> Self {
        PresetEdits {
            new_name: Signal::new(String::new()),
            typed: Signal::new(None),
            rows: Signal::new(Vec::new()),
            fonts_of: Signal::new(None),
            error: Signal::new(None),
            deleted: Signal::new(None),
        }
    }
}

fn preset(store: AppStore, id: &str) -> Option<Preset> {
    store.preset_list.with(|list| list.iter().find(|p| p.id == id).cloned())
}

/// Make one edit of the list; what it could not do is said under it.
fn edit<T>(
    state: BookState,
    edits: PresetEdits,
    op: impl FnOnce(&mut plotweb_crdt::project::Project) -> Result<T, plotweb_crdt::project::native::NativeError>,
) -> Option<T> {
    match crate::local_project::edit_presets(&state.bid_signal.get(), op) {
        Ok(value) => {
            edits.error.set(None);
            state.font_status.set(super::calendar::native_status(true));
            Some(value)
        }
        Err(why) => {
            edits.error.set(why);
            None
        }
    }
}

/// Keep the name being typed, if any. An empty one puts back what it was.
fn keep_name(state: BookState, store: AppStore, edits: PresetEdits) {
    let Some((id, typed)) = edits.typed.get() else { return };
    edits.typed.set(None);
    let name = model::clean_name(&typed);
    if name.is_empty() {
        return;
    }
    change(state, store, edits, &id, Change::Name(name));
}

fn change(state: BookState, _store: AppStore, edits: PresetEdits, id: &str, change: Change) {
    let kept = edit(state, edits, |p| plotweb_crdt::project::presets::change(p, id, change));
    if kept == Some(false) {
        edits.error.set(Some(model::GONE.to_string()));
    }
}

fn add(state: BookState, store: AppStore, edits: PresetEdits) {
    keep_name(state, store, edits);
    let name = model::clean_name(&edits.new_name.get());
    if name.is_empty() {
        edits.error.set(Some(model::NAMELESS.to_string()));
        return;
    }
    let id = uuid::Uuid::new_v4().to_string();
    if edit(state, edits, |p| plotweb_crdt::project::presets::add(p, &id, &name, Default::default())).is_some() {
        edits.new_name.set(String::new());
    }
}

fn shift(state: BookState, store: AppStore, edits: PresetEdits, id: &str, up: bool) {
    keep_name(state, store, edits);
    edit(state, edits, |p| plotweb_crdt::project::presets::shift(p, id, up));
}

fn delete(state: BookState, store: AppStore, pane: PaneState, id: &str) {
    let edits = pane.tools.presets;
    if edits.typed.with(|t| t.as_ref().is_some_and(|(typed, _)| typed == id)) {
        edits.typed.set(None);
    }
    keep_name(state, store, edits);
    let Some(Some(gone)) = edit(state, edits, |p| plotweb_crdt::project::presets::remove(p, id)) else { return };
    edits.deleted.set(Some(gone));
    // The button pressed is gone with its row.
    super::super::scene_nav::focus_once_drawn(state, move || {
        let undo = pane.find(".tp-undo").filter(|undo| undo.is_rendered());
        undo.inspect(NodeHandle::focus).is_some()
    });
}

fn undo_delete(state: BookState, edits: PresetEdits) {
    let Some(gone) = edits.deleted.get() else { return };
    if edit(state, edits, |p| plotweb_crdt::project::presets::put_back(p, &gone)).is_some() {
        edits.deleted.set(None);
    }
}

/// The section of `pane`'s Typography page.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let edits = pane.tools.presets;
    let PresetEdits { new_name, typed, rows, error, deleted, .. } = edits;
    __scope.create_effect(move || {
        let listed: Vec<String> = store.preset_list.with(|l| l.iter().map(|p| p.id.clone()).collect());
        let held = typed.with(|t| t.as_ref().map(|(id, _)| id.clone()));
        let next = model::rows(&listed, &untracked(|| rows.get()), held.as_deref());
        rows.set_if_changed(next);
    });
    // Each is shown in its look here, whether a text uses it or not.
    __scope.create_effect(move || {
        if matches!(pane.view.get(), super::super::BookPane::Typography) {
            store.text_presets.with(|looks| fonts::load_presets(looks.values()));
        }
    });
    let undoable = move || deleted.get().filter(|gone| preset(store, &gone.id).is_none());
    rsx! {
        section { class: "typography-section tp-section", id: "text-presets", tabindex: "-1", aria-label: "Text presets",
            h4 { class: "mv-group-title", "Text presets" span { class: "mv-group-of", "for the whole project" } }
            p { class: "tp-help",
                "A look with a name, for a letter, a sign or a ship's log. Put text in one from the toolbar; change the preset here and all its text changes. Deleting one deletes no text: what was in it shows as normal text."
            }
            ul { class: "tp-list", aria-label: "Text presets, in order",
                for id in rows.get() {
                    li { key: id.clone(), class: "tp-item",
                        if state.read_only.get() {
                            {sample(__scope, state, store, id.clone(), true)}
                        } else {
                            {row(__scope, state, store, pane, id.clone())}
                        }
                    }
                }
            }
            if !state.read_only.get() {
                if undoable().is_some() {
                    div { class: "tp-deleted", role: "status",
                        span { {move || undoable().map(|gone| model::deleted_text(&gone.name)).unwrap_or_default()} }
                        button { class: "tp-undo", r#type: "button", onclick: move || undo_delete(state, edits), "Undo" }
                    }
                }
                div { class: "tp-add",
                    input {
                        class: "tp-input tp-new",
                        placeholder: "New preset, such as Letter",
                        aria-label: "Name of a new text preset",
                        maxlength: {MAX_NAME.to_string()},
                        value: {move || new_name.get()},
                        oninput: move |v: String| new_name.set(v),
                        onkeydown: move |e: &KeyEventData| {
                            if e.key == "Enter" {
                                add(state, store, edits);
                                return true;
                            }
                            false
                        },
                    }
                    Button { size: "xs", variant: "light", onclick: move || add(state, store, edits), "Add preset" }
                }
                if error.get().is_some() {
                    div { class: "tp-error", role: "alert", {move || error.get().unwrap_or_default()} }
                }
            }
        }
    }
}

/// A line of text in the preset `id`, as it looks in the manuscript's body text.
fn sample(__scope: &mut RenderScope, state: BookState, store: AppStore, id: String, named: bool) -> NodeHandle {
    let class = text_preset::class(&id).unwrap_or_default();
    // As a (Copy) signal, for the closures.
    let k = Signal::new(id);
    let name = move || preset(store, &k.get()).map(|p| p.name).unwrap_or_default();
    rsx! {
        div {
            class: "tp-sample",
            style: {move || {
                let body = state.font_settings.with(|fs| fs.body.clone()).unwrap_or_else(|| "Playwrite DE Grund".into());
                format!("font-family: '{body}', serif; --pw-text-font: '{body}', serif;")
            }},
            span { class: {class.clone()},
                {move || if named { name() } else { "The tide came in without a sound.".to_string() }}
            }
        }
    }
}

fn row(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, id: String) -> NodeHandle {
    let edits = pane.tools.presets;
    let typed = edits.typed;
    // As a (Copy) signal, for the closures.
    let k = Signal::new(id);
    let saved = move || preset(store, &k.get()).map(|p| p.name).unwrap_or_default();
    let shown = move || {
        typed.with(|t| t.as_ref().filter(|(id, _)| *id == k.get()).map(|(_, text)| text.clone())).unwrap_or_else(saved)
    };
    let gone = move || preset(store, &k.get()).is_none();
    let first = move || store.preset_list.with(|l| l.first().is_none_or(|p| p.id == k.get()));
    let last = move || store.preset_list.with(|l| l.last().is_none_or(|p| p.id == k.get()));
    rsx! {
        div { class: "tp-row",             div { class: "tp-line",
                input {
                    class: "tp-input tp-name",
                    aria-label: {move || format!("Name of the text preset {}", saved())},
                    maxlength: {MAX_NAME.to_string()},
                    value: {move || shown()},
                    oninput: move |v: String| {
                        if typed.with(|t| t.as_ref().is_some_and(|(id, _)| *id != k.get())) {
                            keep_name(state, store, edits);
                        }
                        typed.set(Some((k.get(), v)));
                    },
                    onkeydown: move |e: &KeyEventData| {
                        if e.key == "Enter" {
                            keep_name(state, store, edits);
                            return true;
                        }
                        if e.key == "Escape" && typed.with(|t| t.is_some()) {
                            typed.set(None);
                            return true;
                        }
                        false
                    },
                    onblur: move || keep_name(state, store, edits),
                }
                button {
                    class: "tp-btn", r#type: "button", title: "Move up",
                    aria-label: {move || format!("Move {} up", saved())},
                    disabled: {move || first() || gone()},
                    onclick: move || shift(state, store, edits, &k.get(), true),
                    "\u{2191}"
                }
                button {
                    class: "tp-btn", r#type: "button", title: "Move down",
                    aria-label: {move || format!("Move {} down", saved())},
                    disabled: {move || last() || gone()},
                    onclick: move || shift(state, store, edits, &k.get(), false),
                    "\u{2193}"
                }
                button {
                    class: "tp-btn danger", r#type: "button", title: "Delete (its text stays, as normal text)",
                    aria-label: {move || format!("Delete the text preset {}", saved())},
                    disabled: {move || gone()},
                    onclick: move || delete(state, store, pane, &k.get()),
                    "\u{2715}"
                }
            }
            div { class: "tp-line",
                {font_field(__scope, state, store, pane, k)}
                select {
                    class: "pw-typo-select tp-size",
                    aria-label: {move || format!("Size of {}", saved())},
                    value: {move || preset(store, &k.get()).and_then(|p| p.look.step().map(|s| s.key.to_string())).unwrap_or_default()},
                    onchange: move |v: String| {
                        keep_name(state, store, edits);
                        change(state, store, edits, &k.get(), Change::Size(Some(v).filter(|v| !v.is_empty())));
                    },
                    for size in model::SIZES {
                        option { key: size.0, value: size.0, {size.1} }
                    }
                }
            }
            {sample(__scope, state, store, k.get(), false)}
        }
    }
}

/// The preset's font: a search over the catalog, or as the text around it.
fn font_field(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState, k: Signal<String>) -> NodeHandle {
    let edits = pane.tools.presets;
    let fonts_of = edits.fonts_of;
    let open = move || fonts_of.with(|f| f.as_ref() == Some(&k.get()));
    let saved = Memo::new(move || preset(store, &k.get()).and_then(|p| p.look.font).unwrap_or_default());
    let query = Signal::new(saved.get());
    __scope.create_effect(move || {
        let font = saved.get();
        // Not over what is being searched for.
        if !untracked(open) {
            query.set_if_changed(font);
        }
    });
    let close = move || {
        fonts_of.set(None);
        query.set(saved.get());
    };
    let choose = move |family: String| {
        keep_name(state, store, edits);
        change(state, store, edits, &k.get(), Change::Font(Some(family).filter(|f| !f.is_empty())));
        close();
    };
    let show = move || {
        state.open_slot.set("");
        fonts_of.set(Some(k.get()));
    };
    // What is there is the font it has, not a search yet.
    let searched = move || Some(query.get()).filter(|q| *q != saved.get()).unwrap_or_default();
    rsx! {
        div { class: "font-picker tp-font",
            input {
                r#type: "text",
                autocomplete: "off",
                aria-label: "Font",
                placeholder: "Font: as the text around it",
                value: {move || query.get()},
                oninput: move |v: String| { query.set(v); show(); },
                onclick: show,
                onkeydown: move |e: &KeyEventData| {
                    if !open() {
                        return false;
                    }
                    match e.key.as_str() {
                        "Enter" => {
                            let typed = query.get();
                            let found = filtered_fonts("", &typed);
                            let exact = found.iter().find(|f| f.family.eq_ignore_ascii_case(typed.trim()));
                            if typed.trim().is_empty() {
                                choose(String::new());
                            } else if let Some(font) = exact.or(found.first()) {
                                choose(font.family.clone());
                            }
                            true
                        }
                        "Escape" => {
                            close();
                            true
                        }
                        _ => false,
                    }
                },
                // Later than the press on one of the fonts, which `data-nofocus` keeps from
                // taking the keyboard, but a finger's may.
                onblur: move || rinch_core::reactive::unowned(|| {
                    rinch_core::set_timeout(250, move || {
                        if state.live() && k.is_alive() && open() {
                            close();
                        }
                    });
                }),
            }
            if open() {
                div { class: "font-dropdown open", data-nofocus: "true",
                    div { class: "font-option-default", onclick: move || choose(String::new()), "As the text around it" }
                    for f in filtered_fonts("", &searched()) {
                        {font_option(__scope, f.family.clone(), f.category.clone(), choose)}
                    }
                    {catalog_line(__scope, "", searched)}
                }
            }
        }
    }
}
