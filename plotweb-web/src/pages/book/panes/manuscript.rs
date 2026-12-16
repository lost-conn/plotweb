//! The manuscript view (phase P, P7c; `docs/phase-p7-binder.md` §1.1, §1.3): what a
//! click on the binder's manuscript row opens. Title,
//! words, how many of each role, the **level stack** and the numbering rule (both the
//! author's, decision 1: nothing rewrites them), how readers see it in pages (§10), and
//! the top level as a list, with Import and Export. It is what `BookPane::Chapters` shows
//! (without a binder, `plain_list`'s page is).

use rinch::prelude::*;

use plotweb_common::tree::Numbering;

use crate::binder_model;
use crate::store::AppStore;

use super::super::BookPane;
use super::super::state::BookState;

/// The open manuscript: the first (every project has one until P9).
fn manuscript(store: AppStore) -> Option<(String, plotweb_common::tree::ManuscriptMeta)> {
    store.binder.get().and_then(|v| v.manuscripts.first().cloned())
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

pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let BookState { active_pane, binder_levels_text, .. } = state;
    let title = move || {
        manuscript(store)
            .and_then(|(id, _)| store.binder.get().and_then(|v| v.row(&id).map(|r| r.title.clone())))
            .unwrap_or_default()
    };
    let words = move || {
        store
            .binder
            .get()
            .map(|v| binder_model::words_of(&v.included_bodies, &store.word_counts.get()))
            .unwrap_or(0)
    };
    let counts = move || {
        let Some(view) = store.binder.get() else { return String::new() };
        let Some((root, meta)) = view.manuscripts.first().cloned() else { return String::new() };
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| {
            binder_model_counts(&p.tree(), &root, &meta)
        })
        .unwrap_or_default()
    };
    let levels = move || manuscript(store).map(|(_, m)| m.levels).unwrap_or_default();
    let numbering = move || manuscript(store).map(|(_, m)| m.numbering).unwrap_or_default();
    let set_numbering = move |n: Numbering| {
        if let Some((root, _)) = manuscript(store) {
            crate::local_project::binder_set_numbering(&state.bid_signal.get(), &root, n);
        }
    };
    let page_level = move || manuscript(store).map_or(1, |(_, m)| m.page_level());
    let set_page_level = move |level: &str| {
        if let Some((root, _)) = manuscript(store) {
            crate::local_project::binder_set_page_level(&state.bid_signal.get(), &root, level);
        }
    };
    let show_titles = move || manuscript(store).is_some_and(|(_, m)| m.show_titles);
    let toggle_titles = move || {
        if let Some((root, meta)) = manuscript(store) {
            crate::local_project::binder_set_show_titles(&state.bid_signal.get(), &root, !meta.show_titles);
        }
    };
    let below = move || titles_below(&levels(), page_level());
    let save_levels = move || {
        let wanted = parse_stack(&binder_levels_text.get());
        if let Some((root, _)) = manuscript(store)
            && !wanted.is_empty()
            && crate::local_project::binder_set_levels(&state.bid_signal.get(), &root, &wanted)
        {
            binder_levels_text.set(String::new());
        }
    };
    // The outline (P8b, §1.2): headings for what holds others, cards for the rest.
    let outline = move || {
        let Some(view) = store.binder.get() else { return Vec::new() };
        let Some((root, _)) = view.manuscripts.first().cloned() else { return Vec::new() };
        crate::local_book::with_open_project(&state.bid_signal.get(), |p| binder_model::outline(p, &root))
            .unwrap_or_default()
    };
    let beyond = move || store.binder.get().is_some_and(|v| v.rows.iter().any(|r| r.beyond_stack));
    rsx! {
        div {
            class: "book-main-scroll",
            id: "manuscript-view",
            style: {move || if matches!(active_pane.get(), BookPane::Chapters) && store.binder.with(|b| b.is_some()) { "" } else { "display:none;" }},
            div { class: "chapters-pane manuscript-view",
                div { class: "chapters-pane-header",
                    Title { order: 3, {move || title()} }
                    div { class: "chapters-pane-actions",
                        Button { size: "sm", variant: "subtle", color: "gray", onclick: move || super::super::modals::open_import(state), "Import" }
                        Button { size: "sm", variant: "subtle", color: "gray", onclick: move || super::super::modals::open_export(state, store), "Export" }
                    }
                }
                div { class: "mv-stats",
                    span { class: "mv-words", {move || format!("{} words", binder_model::group(words()))} }
                    span { class: "mv-counts", {move || counts()} }
                }

                div { class: "mv-section",
                    div { class: "mv-label", "Level stack" }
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

                // With a single level there is nothing to choose: each of it is a page.
                if levels().len() > 1 {
                    div { class: "mv-section", id: "reader-pages",
                        div { class: "mv-label", "Reader pages" }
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

                div { class: "mv-section", id: "manuscript-outline",
                    div { class: "mv-label", "Contents" }
                    for item in outline() {
                        div { key: format!("{item:?}"), class: "mv-item",
                            {render_item(__scope, state, store, item.clone())}
                        }
                    }
                    if outline().is_empty() {
                        div { class: "bempty", "Nothing here yet: add a chapter with the + beside Manuscript." }
                    }
                }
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
    let class = format!("mv-head d{}{}", tile.depth.min(4), if tile.dimmed { " ex" } else { "" });
    let label = heading_label(&tile);
    let line = tile.line.clone();
    let has_line = !line.is_empty();
    let data_id = tile.id.clone();
    let (id, opens) = (tile.id.clone(), tile.opens);
    let key_id = id.clone();
    let aria = format!("Open {label}");
    rsx! {
        div {
            class: {class.clone()},
            data-id: {data_id.clone()},
            tabindex: "0",
            role: "button",
            aria-label: {aria.clone()},
            onclick: move || super::super::binder::open_row(state, store, &id, opens),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    super::super::binder::open_row(state, store, &key_id, opens);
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

/// A scene card in the outline: title, synopsis line, POV, words, status pill.
fn render_tile(__scope: &mut RenderScope, state: BookState, store: AppStore, tile: binder_model::Tile) -> NodeHandle {
    let class = if tile.dimmed { "mv-card ex" } else { "mv-card" };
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
    let aria = format!("Open {title}");
    rsx! {
        div {
            class: class,
            data-id: {data_id.clone()},
            tabindex: "0",
            role: "button",
            aria-label: {aria.clone()},
            onclick: move || super::super::binder::open_row(state, store, &id, opens),
            onkeydown: move |e: &rinch::prelude::KeyEventData| {
                if e.key == "Enter" || e.is_space() {
                    super::super::binder::open_row(state, store, &key_id, opens);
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
                    (true, n) => format!("{} words", binder_model::group(n)),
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
