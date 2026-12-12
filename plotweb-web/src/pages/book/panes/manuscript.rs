//! The manuscript view (phase P, P7c; `docs/phase-p7-binder.md` §1.1, §1.3): what a
//! click on a binder book's manuscript row opens, the chapters pane grown up. Title,
//! words, how many of each role, the **level stack** and the numbering rule (both the
//! author's, decision 1: nothing rewrites them), and the top level as a list. Shown in
//! place of the chapters pane (`BookPane::Chapters`) when the binder is on.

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
    let save_levels = move || {
        let wanted = parse_stack(&binder_levels_text.get());
        if let Some((root, _)) = manuscript(store)
            && !wanted.is_empty()
            && crate::local_project::binder_set_levels(&state.bid_signal.get(), &root, &wanted)
        {
            binder_levels_text.set(String::new());
        }
    };
    let top_level = move || {
        let Some(view) = store.binder.get() else { return Vec::new() };
        let root = view.manuscripts.first().map(|(m, _)| m.clone()).unwrap_or_default();
        view.rows
            .into_iter()
            .filter(|r| r.depth == 1 && r.area == binder_model::Area::Manuscript(root.clone()))
            .collect::<Vec<_>>()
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

                div { class: "mv-section",
                    div { class: "mv-label", "Contents" }
                    for row in top_level() {
                        div {
                            key: format!("{row:?}"),
                            class: if row.dimmed { "mv-row ex" } else { "mv-row" },
                            onclick: {
                                let id = row.id.clone();
                                let opens = row.opens;
                                move || super::super::binder::open_row(state, store, &id, opens)
                            },
                            span { class: "bnum", {row.numeral.map(|n| n.to_string()).unwrap_or_default()} }
                            span { class: "mv-row-title", {shown_title(&row.title)} }
                            span { class: "mv-row-role", {row.role.clone().unwrap_or_default()} }
                        }
                    }
                    if top_level().is_empty() {
                        div { class: "bempty", "Nothing here yet: add a chapter with the + beside Manuscript." }
                    }
                }
            }
        }
    }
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
    fn a_level_stack_reads_from_any_separator() {
        assert_eq!(parse_stack("Part › Chapter › Scene"), vec!["Part", "Chapter", "Scene"]);
        assert_eq!(parse_stack("Part, Chapter ,, Scene"), vec!["Part", "Chapter", "Scene"]);
        assert_eq!(parse_stack(" "), Vec::<String>::new());
    }
}
