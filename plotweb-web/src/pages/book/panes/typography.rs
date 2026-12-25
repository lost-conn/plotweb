//! Typography pane: font pickers, spacing/indent selects, and the live preview.

use rinch::prelude::*;
use plotweb_common::FontSettings;

use crate::chrome_settings::ChromeFade;
use crate::fonts;
use crate::store::AppStore;

use super::super::BookPane;
use super::super::state::{BookState, PaneState};

const SPACING_OPTIONS: &[(f64, &str)] = &[
    (0.0, "None"),
    (4.0, "Tight"),
    (8.0, "Normal"),
    (16.0, "Relaxed"),
    (24.0, "Loose"),
];

const INDENT_OPTIONS: &[(f64, &str)] = &[
    (0.0, "None"),
    (16.0, "Small"),
    (24.0, "Medium"),
    (32.0, "Large"),
    (48.0, "Extra"),
];

/// Current family stored for a font slot, or "" if unset (the default shows via placeholder).
fn slot_family(fs: &FontSettings, slot: &str) -> String {
    match slot {
        "h1" => fs.h1.clone(),
        "h2" => fs.h2.clone(),
        "h3" => fs.h3.clone(),
        "body" => fs.body.clone(),
        "quote" => fs.quote.clone(),
        "code" => fs.code.clone(),
        _ => None,
    }
    .unwrap_or_default()
}

/// Write a font slot on the settings (`None` = reset to default).
fn set_slot(fs: &mut FontSettings, slot: &str, value: Option<String>) {
    match slot {
        "h1" => fs.h1 = value,
        "h2" => fs.h2 = value,
        "h3" => fs.h3 = value,
        "body" => fs.body = value,
        "quote" => fs.quote = value,
        "code" => fs.code = value,
        _ => {}
    }
}

/// Fonts from the catalog matching `category` (empty = any) and `query`
/// (empty = all), capped at 50. Reads `font_catalog()`, so calling it inside a
/// reactive `for`/`if` scrutinee makes that block refresh when the async catalog
/// arrives or the query changes.
fn filtered_fonts(category: &str, query: &str) -> Vec<fonts::FontInfo> {
    let q = query.to_lowercase();
    fonts::font_catalog()
        .get()
        .into_iter()
        .filter(|f| {
            if !category.is_empty() && f.category != category {
                return false;
            }
            q.is_empty() || f.family.to_lowercase().contains(&q)
        })
        .take(50)
        .collect()
}

/// Persist font settings: the signal, the current book, and the project (which syncs
/// them). `load_book_fonts` is a documented no-op on native (glyph registration is
/// Phase 3), so the choice round-trips and saves but the desktop glyphs won't change yet.
///
/// The open manuscript's (P9c, §2.4): the primary's is the book's, as before; another's
/// is written to that manuscript alone (`MetaEdit.manuscript`) and read back from the
/// project.
pub(super) fn save_font_settings(fs: FontSettings, state: BookState, store: AppStore) {
    let BookState { font_settings, bid_signal, font_status, .. } = state;
    // The manuscript the pane was opened for, never whichever is open by now; one that is
    // no longer live (trashed elsewhere meanwhile) takes nothing, and nothing goes to
    // another in its place.
    let target = match font_write_target(store, state.typography_of.get().as_deref()) {
        Ok(target) => target,
        Err(why) => {
            font_status.set(Some(why.to_string()));
            return;
        }
    };
    // This choice with every manuscript's (P9c): never unloading another's.
    let mut all = super::super::open_ms::all_fonts(store);
    all.push(fs.clone());
    fonts::load_fonts(&all);
    font_settings.set(fs.clone());
    let made = crate::local_project::set_font_settings(&bid_signal.get(), &fs, target.as_deref());
    if target.is_none() {
        store.current_book.update(|book| {
            if let Some(b) = book {
                b.font_settings = Some(fs);
            }
        });
    }
    font_status.set(super::calendar::native_status(made));
}

/// Where a typography change made in the pane opened for manuscript `root` is written:
/// `Ok(None)` the book's (the primary's, or no binder), `Ok(Some(root))` that manuscript's
/// own; refused once `root` is no longer a live manuscript, and never written to another
/// in its place (P9c review).
fn font_write_target(store: AppStore, root: Option<&str>) -> Result<Option<String>, &'static str> {
    if super::super::open_ms::gone(store, root) {
        return Err(MANUSCRIPT_GONE);
    }
    Ok(super::super::open_ms::fonts_target(store, root))
}

/// What a change says when the manuscript the pane was opened for has left the project.
pub(in crate::pages::book) const MANUSCRIPT_GONE: &str =
    "Not saved: this manuscript is no longer in the project. Open Typography again from the one you want.";

/// Show the open manuscript's typography in the pane (P9c), as it opens: the pane is
/// that manuscript's until it is opened again.
pub(in crate::pages::book) fn show_open_manuscripts(state: BookState, store: AppStore) {
    show_manuscripts(state, store, super::super::open_ms::current(state, store));
}

/// Show manuscript `root`'s typography ([`show_open_manuscripts`]; the stored layout and
/// Back name the one they had).
pub(in crate::pages::book) fn show_manuscripts(state: BookState, store: AppStore, root: Option<String>) {
    state.typography_of.set(root.clone());
    if state.font_status.get().as_deref() == Some(MANUSCRIPT_GONE) {
        state.font_status.set(None);
    }
    let fs = super::super::open_ms::fonts_of(store, root.as_deref());
    // Every manuscript's stay loaded (the page's set, P9c).
    fonts::load_fonts(&super::super::open_ms::all_fonts(store));
    state.font_settings.set(fs);
}

/// One searchable font dropdown for a single slot — fully reactive rsx, so it
/// works on web and native alike. `open_slot` holds the slot whose dropdown is
/// currently shown; only one picker opens at a time and selecting/opening
/// another dismisses the rest (this is also our click-outside substitute — there
/// is no `onblur` to race the option click, which rinch fires on pointer-down).
#[allow(clippy::too_many_arguments)]
fn font_picker(
    __scope: &mut RenderScope,
    slot_name: &'static str,
    default_family: &'static str,
    category: &'static str,
    state: BookState,
    store: AppStore,
) -> NodeHandle {
    let BookState { font_settings, open_slot, .. } = state;
    let query = Signal::new(slot_family(&font_settings.get(), slot_name));
    // Keep the input in sync when `font_settings` changes externally (book load,
    // reset). `set_if_changed` no-ops on the initial run and while the user types
    // (only `query` changes then, not `font_settings`), so it never clobbers the
    // in-progress search text.
    __scope.create_effect(move || {
        query.set_if_changed(slot_family(&font_settings.get(), slot_name));
    });

    let apply = move |family: String| {
        if !family.is_empty() {
            fonts::load_single_font(&family);
        }
        let mut fs = font_settings.get();
        let value = if family.is_empty() { None } else { Some(family.clone()) };
        set_slot(&mut fs, slot_name, value);
        save_font_settings(fs, state, store);
        query.set(family);
        open_slot.set("");
    };

    let placeholder = format!("Search fonts... (default: {})", default_family);

    rsx! {
        div { class: "font-picker", data-font-slot: slot_name,
            input {
                r#type: "text",
                autocomplete: "off",
                placeholder: placeholder,
                value: {move || query.get()},
                oninput: move |v: String| { query.set(v); open_slot.set(slot_name); },
                onclick: move || open_slot.set(slot_name),
            }
            if open_slot.get() == slot_name {
                div { class: "font-dropdown open",
                    div {
                        class: "font-option-default",
                        data-font-value: "",
                        onclick: move || apply(String::new()),
                        {"Reset to default"}
                    }
                    for f in filtered_fonts(category, &query.get()) {
                        {font_option(__scope, f.family.clone(), f.category.clone(), apply)}
                    }
                    if fonts::font_catalog().get().is_empty() {
                        div { class: "font-loading",
                            {|| if fonts::catalog_failed() {
                                "The list of fonts could not be fetched. Check your connection and open the project again."
                            } else {
                                "Loading fonts..."
                            }}
                        }
                    } else if filtered_fonts(category, &query.get()).is_empty() {
                        div { class: "font-empty", {"No fonts found"} }
                    }
                }
            }
        }
    }
}

/// One font option row inside a picker dropdown. Takes owned strings so each
/// consumer (the `data-font-value` attr effect, the click handler, the label
/// text) gets its own copy without fighting rsx's move-capture.
fn font_option(
    __scope: &mut RenderScope,
    family: String,
    category: String,
    apply: impl Fn(String) + 'static,
) -> NodeHandle {
    let fam_attr = family.clone();
    let fam_click = family.clone();
    rsx! {
        div {
            class: "font-option",
            data-font-value: fam_attr,
            onclick: move || apply(fam_click.clone()),
            span { {family} }
            span { class: "font-category", {category} }
        }
    }
}

/// A reactive `<select>` for a spacing/indent setting. Native `<select>` (not the
/// `Select` component) so the e2e tests' `selectOption`/`#pw-…` locators keep
/// working; rinch delivers its `change` as an `oninput`-style `Fn(String)`.
fn typo_select(
    __scope: &mut RenderScope,
    id: &'static str,
    options: &'static [(f64, &'static str)],
    current: impl Fn() -> f64 + Copy + 'static,
    apply: impl Fn(f64) + 'static,
) -> NodeHandle {
    rsx! {
        select {
            id: id,
            class: "pw-typo-select",
            value: {move || format!("{}", current())},
            onchange: move |v: String| apply(v.parse().unwrap_or(0.0)),
            for opt in options {
                option { key: format!("{}", opt.0), value: format!("{}", opt.0), {opt.1} }
            }
        }
    }
}

/// Render the Typography pane (CSS toggle, always in DOM).
pub(in crate::pages::book) fn render(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
) -> NodeHandle {
    let active_pane = pane.view;
    let BookState { font_settings, bid_signal, font_status, .. } = state;
    rsx! {
        div {
            class: "book-main-scroll",
            style: {move || if matches!(active_pane.get(), BookPane::Typography) { "" } else { "display:none;" }},

            div { class: "chapters-pane",
                Title { order: 3, "Typography" }
                // Whose typography, once there are several manuscripts (P9c, §2.4).
                if store.binder.with(|b| b.as_ref().is_some_and(|v| v.several())) {
                    div { class: "typography-of", id: "typography-of",
                        Text { size: "sm", color: "dimmed",
                            {move || {
                                let root = state.typography_of.get().unwrap_or_default();
                                let title = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))).unwrap_or_default();
                                format!("The typography of {title}.")
                            }}
                        }
                    }
                }
                span { class: "typography-status", id: "typography-status",
                    {move || super::calendar::status_text(store, &bid_signal.get(), font_status.get())}
                }
                Space { h: "md" }
                div { class: "typography-section",
                    Text { weight: "600", size: "sm", "Fonts" }
                    Space { h: "xs" }
                    div { class: "font-selector-grid", id: "font-selector-grid",
                        span { class: "font-selector-label", "Heading 1" }
                        {font_picker(__scope, "h1", "Macondo Swash Caps", "", state, store)}
                        span { class: "font-selector-label", "Heading 2" }
                        {font_picker(__scope, "h2", "Macondo Swash Caps", "", state, store)}
                        span { class: "font-selector-label", "Heading 3+" }
                        {font_picker(__scope, "h3", "Macondo Swash Caps", "", state, store)}
                        span { class: "font-selector-label", "Body Text" }
                        {font_picker(__scope, "body", "Playwrite DE Grund", "", state, store)}
                        span { class: "font-selector-label", "Blockquote" }
                        {font_picker(__scope, "quote", "inherit", "", state, store)}
                        span { class: "font-selector-label", "Code" }
                        {font_picker(__scope, "code", "monospace", "monospace", state, store)}
                    }
                    Space { h: "lg" }
                    Text { weight: "600", size: "sm", "Spacing" }
                    Space { h: "xs" }
                    div { class: "font-selector-grid", id: "spacing-selector-grid",
                        span { class: "font-selector-label", "Paragraph" }
                        {typo_select(__scope, "pw-paragraph-spacing", SPACING_OPTIONS,
                            move || font_settings.get().paragraph_spacing.unwrap_or(8.0),
                            move |val: f64| {
                                let mut fs = font_settings.get();
                                fs.paragraph_spacing = if (val - 8.0).abs() < 0.01 { None } else { Some(val) };
                                save_font_settings(fs, state, store);
                            })}
                        span { class: "font-selector-label", "Body Indent" }
                        {typo_select(__scope, "pw-paragraph-indent", INDENT_OPTIONS,
                            move || font_settings.get().paragraph_indent.unwrap_or(0.0),
                            move |val: f64| {
                                let mut fs = font_settings.get();
                                fs.paragraph_indent = if val.abs() < 0.01 { None } else { Some(val) };
                                save_font_settings(fs, state, store);
                            })}
                        span { class: "font-selector-label", "Heading Indent" }
                        {typo_select(__scope, "pw-heading-indent", INDENT_OPTIONS,
                            move || font_settings.get().heading_indent.unwrap_or(0.0),
                            move |val: f64| {
                                let mut fs = font_settings.get();
                                fs.heading_indent = if val.abs() < 0.01 { None } else { Some(val) };
                                save_font_settings(fs, state, store);
                            })}
                    }
                    Space { h: "lg" }
                    Text { weight: "600", size: "sm", "Writing" }
                    Space { h: "xs" }
                    // Per *device*, not per account — a manuscript proofread on a
                    // laptop and drafted on a phone wants different answers. See
                    // `crate::spell::settings`.
                    div { class: "typo-switch-row", id: "pw-spellcheck",
                        Switch {
                            label: "Spellcheck",
                            description: "Underline misspelled words while you write. Remembered on this device.",
                            checked_fn: move || store.spellcheck_enabled.get(),
                            onchange: move || {
                                let next = !store.spellcheck_enabled.get();
                                store.spellcheck_enabled.set(next);
                                crate::spell::settings::persist(next);
                            },
                        }
                    }
                    // Per *device*, not per account — see `crate::chrome_settings`.
                    // Changing it while the chrome is mid-collapse reveals everything
                    // (`editor_writing.set(false)`) rather than leaving something
                    // collapsed that the new choice has no way back to.
                    div { class: "typo-switch-row",
                        span { class: "font-selector-label", "While writing, hide" }
                        select {
                            id: "pw-chrome-fade",
                            class: "pw-typo-select",
                            value: {move || store.chrome_fade.get().value().to_string()},
                            onchange: move |v: String| {
                                let next = ChromeFade::from_value(v.as_bytes());
                                store.chrome_fade.set(next);
                                crate::chrome_settings::persist(next);
                                state.editor_writing.set(false);
                            },
                            option { value: "1", "Sidebar and toolbar" }
                            option { value: "sidebar", "Sidebar only" }
                            option { value: "0", "Nothing" }
                        }
                        Text { size: "xs", color: "dimmed", "Remembered on this device." }
                    }
                    Space { h: "lg" }
                    Text { size: "sm", color: "dimmed", "Preview:" }
                    div { class: "font-preview-box", id: "font-preview",
                        h3 {
                            style: {move || {
                                let fs = font_settings.get();
                                format!("font-family: '{}', cursive; text-indent: {}px",
                                    fs.h1.as_deref().unwrap_or("Macondo Swash Caps"),
                                    fs.heading_indent.unwrap_or(0.0))
                            }},
                            {"Chapter Title"}
                        }
                        h4 {
                            style: {move || {
                                let fs = font_settings.get();
                                format!("font-family: '{}', cursive; text-indent: {}px",
                                    fs.h2.as_deref().unwrap_or("Macondo Swash Caps"),
                                    fs.heading_indent.unwrap_or(0.0))
                            }},
                            {"Scene Heading"}
                        }
                        p {
                            class: "preview-body",
                            style: {move || {
                                let fs = font_settings.get();
                                format!("font-family: '{}', serif; margin-bottom: {}px; text-indent: {}px",
                                    fs.body.as_deref().unwrap_or("Playwrite DE Grund"),
                                    fs.paragraph_spacing.unwrap_or(8.0),
                                    fs.paragraph_indent.unwrap_or(0.0))
                            }},
                            {"The quick brown fox jumps over the lazy dog. She stared out the window, watching the rain trace paths down the glass."}
                        }
                        p {
                            class: "preview-body",
                            style: {move || {
                                let fs = font_settings.get();
                                format!("font-family: '{}', serif; margin-bottom: {}px; text-indent: {}px",
                                    fs.body.as_deref().unwrap_or("Playwrite DE Grund"),
                                    fs.paragraph_spacing.unwrap_or(8.0),
                                    fs.paragraph_indent.unwrap_or(0.0))
                            }},
                            {"The next morning, she found the letter on the doorstep, its edges curled and damp from the night air."}
                        }
                        blockquote {
                            style: {move || {
                                let fs = font_settings.get();
                                format!("font-family: '{}', serif", fs.quote.as_deref().unwrap_or("inherit"))
                            }},
                            {"\u{201c}All that glitters is not gold.\u{201d}"}
                        }
                        p {
                            code {
                                style: {move || {
                                    let fs = font_settings.get();
                                    format!("font-family: '{}', monospace", fs.code.as_deref().unwrap_or("monospace"))
                                }},
                                {"const story = new Adventure();"}
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_common::tree::{ManuscriptMeta, NodeId, PosKey, after};
    use plotweb_crdt::BookStructure;
    use plotweb_crdt::project::{binder, native::apply, project_from_book};

    /// P9c review gap: a change in a Typography pane opened for a manuscript that has
    /// since gone to the trash is refused with its notice, and written nowhere else; the
    /// primary's goes to the book, another live one's to its own settings.
    #[test]
    fn a_typography_change_for_a_manuscript_no_longer_live_is_refused() {
        let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
        b.chapters = vec![("c1".into(), "One".into())];
        let mut p = project_from_book("b", &b).unwrap().project;
        let primary = p.tree().manuscripts()[0].0.clone();
        let meta = ManuscriptMeta { levels: vec!["Chapter".into()], ..Default::default() };
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, after(&PosKey::first())).unwrap();
        let store = AppStore::new();
        store.binder.set(Some(crate::binder_model::build("b", &p)));
        assert_eq!(font_write_target(store, Some(primary.as_str())), Ok(None), "the primary's is the book's");
        assert_eq!(font_write_target(store, Some("ms2")), Ok(Some("ms2".to_string())));
        assert_eq!(font_write_target(store, None), Ok(None));

        apply(&mut p, |p| binder::delete(p, "ms2")).unwrap();
        store.binder.set(Some(crate::binder_model::build("b", &p)));
        assert_eq!(font_write_target(store, Some("ms2")), Err(MANUSCRIPT_GONE), "never the primary in its place");
        assert_eq!(font_write_target(store, Some(primary.as_str())), Ok(None));
        apply(&mut p, |p| binder::restore(p, "ms2").map(|_| ())).unwrap();
        store.binder.set(Some(crate::binder_model::build("b", &p)));
        assert_eq!(font_write_target(store, Some("ms2")), Ok(Some("ms2".to_string())), "back once restored");
    }
}
