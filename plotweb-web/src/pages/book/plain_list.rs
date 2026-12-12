//! A book that has no binder here (phase P, P7d; `docs/phase-p7-binder.md`, "P7d: the
//! binder for every book").
//!
//! The binder is the only sidebar, and it needs two things: the server's word that the
//! book's binder is on (`Book::binder`), and the book's project open on this device. A
//! book that lacks either still opens, **read-only**: everything it holds is listed in
//! one plain column, each line opens in the editor it would, and a notice says why
//! nothing can be changed. Read-only is the whole safety argument: nothing is written
//! that could be lost, or that another writer of the book's old document would undo
//! (`local_book::edit_native` refuses, and the editors take no text). Text an earlier
//! session left unsent here is still in its body's document, shown, and sent.
//!
//! [`opening`] decides, and [`project_rows`] / [`listed_rows`] say what is listed: pure,
//! and tested on the host.

use std::collections::HashMap;

use rinch::prelude::*;

use plotweb_common::{Chapter, Note, NoteTree};
use plotweb_crdt::project::Project;

use crate::binder_model::{self, Opens};
use crate::local_book::Structure;
use crate::store::AppStore;

use super::BookPane;
use super::state::BookState;

/// How long a book may take to open before its page stops saying only "Opening…".
pub(super) const SLOW_MS: u32 = 10_000;

/// What the book page shows as its sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opening {
    /// Not decided yet: the book is loading.
    Loading,
    Binder,
    /// The plain list, read-only.
    Plain(Why),
}

/// Why a book opens read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// The server has no binder for it: it could not be made a project, its backup
    /// failed, it was rolled back, or the server is older than this build.
    Off,
    /// Its project could not be fetched to this device.
    NotLoaded,
    /// The server could not be reached, and did not send the book.
    Unreachable,
    /// Still opening, for longer than [`SLOW_MS`].
    Slow,
}

/// What to show: `binder` is whether the binder's rows are there (`AppStore::binder`),
/// `structure` the document the book is open on (`None`: not yet), `failed` that the
/// server did not send the book.
pub(super) fn opening(binder: bool, structure: Option<Structure>, failed: bool, slow: bool) -> Opening {
    match structure {
        _ if binder => Opening::Binder,
        Some(Structure::Waiting) => Opening::Plain(Why::NotLoaded),
        Some(Structure::Book | Structure::Project) => Opening::Plain(Why::Off),
        None if failed => Opening::Plain(Why::Unreachable),
        None if slow => Opening::Plain(Why::Slow),
        None => Opening::Loading,
    }
}

/// [`opening`] for the open page, reactively.
pub(super) fn now(state: BookState, store: AppStore) -> Opening {
    let book = state.bid_signal.get();
    let structure = store.opened.get().filter(|(id, _)| *id == book).map(|(_, s)| s);
    opening(
        store.binder.with(|b| b.is_some()),
        structure,
        state.load_failed.get(),
        state.load_slow.get(),
    )
}

impl Why {
    /// The notice: a title, and what it means for the author.
    pub(super) fn words(self) -> (&'static str, &'static str) {
        match self {
            Why::Off => (
                "This project opens read-only for now",
                "The server has not switched it to the binder, the list PlotWeb now edits \
                 projects with. Everything you wrote is here to read and export; nothing is \
                 lost. It can be edited again once the server has switched it.",
            ),
            Why::NotLoaded => (
                "This project has not loaded on this device",
                "Its chapters and notes are listed as the server last sent them, to read only. \
                 Connect to the internet and reload the page to write.",
            ),
            Why::Unreachable => (
                "This project could not be loaded",
                "The server could not be reached. Nothing is lost: reload the page when you \
                 are back online.",
            ),
            Why::Slow => (
                "Still opening\u{2026}",
                "This is taking longer than usual. Until it has opened, what has arrived can \
                 be read, not changed.",
            ),
        }
    }
}

/// One line of the plain list.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PlainRow {
    pub id: String,
    pub title: String,
    pub depth: usize,
    pub opens: Opens,
    /// In the notes part of the list (else the manuscript's).
    pub note: bool,
}

fn title_or_untitled(title: &str) -> String {
    if title.is_empty() { "Untitled".to_string() } else { title.to_string() }
}

/// Every live node of a project, as its own tree has them: each manuscript's contents
/// (nested, excluded and chapter-local ones too), then the notes.
pub(super) fn project_rows(project: &Project) -> Vec<PlainRow> {
    use plotweb_common::tree::{NodeId, Tree};
    fn walk(tree: &Tree, id: &NodeId, depth: usize, note: bool, out: &mut Vec<PlainRow>) {
        let Some(record) = tree.record(id.as_str()) else { return };
        out.push(PlainRow {
            id: id.0.clone(),
            title: title_or_untitled(&record.title),
            depth,
            opens: binder_model::opens_of(tree, id.as_str()).unwrap_or(Opens::Note),
            note,
        });
        for child in tree.children(id.as_str()) {
            walk(tree, child, depth + 1, note, out);
        }
    }
    let tree = project.tree();
    let mut out = Vec::new();
    for root in tree.manuscripts() {
        for child in tree.children(root.as_str()) {
            walk(&tree, child, 0, false, &mut out);
        }
    }
    for id in tree.top_notes() {
        walk(&tree, id, 0, true, &mut out);
    }
    out
}

/// The rows of a book whose tree is not on this device, from what the server listed:
/// its chapters, with the nested sections (`/sections`) it has beside them, and its
/// notes. A note the tree does not place is listed last, never left out.
pub(super) fn listed_rows(chapters: &[Chapter], sections: &[Chapter], notes: &[Note], tree: Option<&NoteTree>) -> Vec<PlainRow> {
    let mut out: Vec<PlainRow> = merge_reading_order(chapters, sections)
        .into_iter()
        .map(|c| PlainRow {
            id: c.id.clone(),
            title: title_or_untitled(&c.title),
            depth: 0,
            opens: Opens::Chapter,
            note: false,
        })
        .collect();

    let by_id: HashMap<&str, &Note> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut placed = std::collections::HashSet::new();
    fn walk(
        id: &str,
        depth: usize,
        by_id: &HashMap<&str, &Note>,
        tree: &NoteTree,
        placed: &mut std::collections::HashSet<String>,
        out: &mut Vec<PlainRow>,
    ) {
        let Some(note) = by_id.get(id) else { return };
        if !placed.insert(id.to_string()) {
            return;
        }
        out.push(PlainRow {
            id: id.to_string(),
            title: title_or_untitled(&note.title),
            depth,
            opens: Opens::Note,
            note: true,
        });
        for child in tree.children.get(id).into_iter().flatten() {
            walk(child, depth + 1, by_id, tree, placed, out);
        }
    }
    if let Some(tree) = tree {
        for id in &tree.root_order {
            walk(id, 0, &by_id, tree, &mut placed, &mut out);
        }
    }
    let empty = NoteTree { root_order: Vec::new(), children: Default::default(), collapsed: Vec::new() };
    for note in notes {
        walk(&note.id, 0, &by_id, &empty, &mut placed, &mut out);
    }
    out
}

/// `chapters` (every top-level one, excluded ones included) with the `sections` it lacks
/// (nested ones), each after the section it follows when the manuscript is read.
pub(super) fn merge_reading_order(chapters: &[Chapter], sections: &[Chapter]) -> Vec<Chapter> {
    let mut out = chapters.to_vec();
    let mut before: Option<&str> = None;
    for section in sections {
        if !out.iter().any(|c| c.id == section.id) {
            let at = before
                .and_then(|id| out.iter().position(|c| c.id == id))
                .map_or(0, |i| i + 1);
            out.insert(at, section.clone());
        }
        before = Some(&section.id);
    }
    out
}

fn rows_now(state: BookState, store: AppStore) -> Vec<PlainRow> {
    let book = state.bid_signal.get();
    // Read so a merged sync round redraws the list.
    let (chapters, notes, tree) = (store.chapters.get(), store.notes.get(), store.note_tree.get());
    let _ = store.opened.get();
    crate::local_book::with_open_project(&book, project_rows)
        .unwrap_or_else(|| listed_rows(&chapters, &store.sections.get(), &notes, tree.as_ref()))
}

/// One part of the list: the notes, or the manuscript.
fn rows_in(state: BookState, store: AppStore, note: bool) -> Vec<PlainRow> {
    rows_now(state, store).into_iter().filter(|r| r.note == note).collect()
}

/// The sidebar of a book without a binder: what it holds, to read.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        div { class: "plain-list", id: "plain-list",
            if now(state, store) == Opening::Loading {
                div { class: "plain-opening", "Opening\u{2026}" }
            }
            if matches!(now(state, store), Opening::Plain(_)) {
                div { class: "plain-why",
                    {move || match now(state, store) {
                        Opening::Plain(why) => why.words().0.to_string(),
                        _ => String::new(),
                    }}
                }
                div { class: "bsec", span { class: "bsec-label", "Manuscript" } }
                for row in rows_in(state, store, false) {
                    div { key: {format!("{row:?}")}, style: "display: contents;", {row_node(__scope, state, store, row.clone())} }
                }
                if rows_in(state, store, false).is_empty() {
                    div { class: "bempty", {move || nothing_listed(state, store, "chapters")} }
                }
                div { class: "bsec", span { class: "bsec-label", "Notes" } }
                for row in rows_in(state, store, true) {
                    div { key: {format!("{row:?}")}, style: "display: contents;", {row_node(__scope, state, store, row.clone())} }
                }
                if rows_in(state, store, true).is_empty() {
                    div { class: "bempty", {move || nothing_listed(state, store, "notes")} }
                }
            }
        }
    }
}

/// What stands where a part of the list has no rows: "none" only when that is known.
fn nothing_listed(state: BookState, store: AppStore, what: &str) -> String {
    match now(state, store) {
        Opening::Plain(Why::Unreachable | Why::Slow) => format!("The {what} have not been loaded."),
        _ if what == "notes" && state.notes_failed.get() => "The notes have not been loaded.".to_string(),
        _ => format!("No {what}."),
    }
}

fn row_node(__scope: &mut RenderScope, state: BookState, store: AppStore, row: PlainRow) -> NodeHandle {
    let PlainRow { id, title, depth, opens, .. } = row;
    let (data_id, open_id) = (id.clone(), id.clone());
    let is_open = std::rc::Rc::new(move || match state.active_pane.get() {
        BookPane::Editor(open) | BookPane::NoteEditor(open) => open == open_id,
        _ => false,
    });
    let indent = format!("padding-left: {}px;", 10 + depth * 14);
    rsx! {
        div {
            class: {
                let is_open = is_open.clone();
                move || if is_open() { "plain-row sel" } else { "plain-row" }
            },
            data-id: {data_id.clone()},
            style: {indent.clone()},
            onclick: {
                let id = id.clone();
                move || super::binder::open_row(state, store, &id, opens)
            },
            {title.clone()}
        }
    }
}

/// The main pane before anything is open, for a book without a binder: the notice, and
/// the export.
pub(super) fn render_pane(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        div {
            class: "book-main-scroll",
            id: "plain-view",
            style: {move || {
                let shown = matches!(state.active_pane.get(), BookPane::Chapters)
                    && matches!(now(state, store), Opening::Plain(_));
                if shown { "" } else { "display:none;" }
            }},
            div { class: "chapters-pane",
                Title { order: 3, {move || store.current_book.get().map(|b| b.title).unwrap_or_default()} }
                div { class: "plain-notice", id: "plain-notice", role: "status",
                    div { class: "plain-notice-title",
                        {move || match now(state, store) {
                            Opening::Plain(why) => why.words().0.to_string(),
                            _ => String::new(),
                        }}
                    }
                    {move || match now(state, store) {
                        Opening::Plain(why) => why.words().1.to_string(),
                        _ => String::new(),
                    }}
                }
                if matches!(now(state, store), Opening::Plain(Why::Off | Why::NotLoaded)) {
                    div { class: "plain-actions",
                        Button {
                            size: "sm",
                            variant: "light",
                            onclick: move || super::modals::open_export(state, store),
                            "Export"
                        }
                    }
                }
            }
        }
    }
}

/// The line above an editor that takes no text, saying why.
pub(super) fn render_editor_notice(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    rsx! {
        div { class: "binder-banners",
            div { class: "binder-banner", role: "status",
                {move || match now(state, store) {
                    Opening::Plain(why) => format!("Read only. {}.", why.words().0.trim_end_matches('\u{2026}')),
                    _ => "Opening\u{2026}".to_string(),
                }}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_common::tree::NOTES_ROOT;
    use plotweb_crdt::project::binder::{self, NewNode};
    use plotweb_crdt::project::native::apply;

    #[test]
    fn a_book_without_a_binder_says_why_and_never_just_waits() {
        use Structure::*;
        assert_eq!(opening(true, Some(Project), false, false), Opening::Binder);
        // The server has no binder for it: refused, not backed up, rolled back, older.
        assert_eq!(opening(false, Some(Project), false, false), Opening::Plain(Why::Off));
        assert_eq!(opening(false, Some(Book), false, false), Opening::Plain(Why::Off));
        assert_eq!(opening(false, Some(Waiting), false, false), Opening::Plain(Why::NotLoaded));
        // Nothing to show yet, and then why.
        assert_eq!(opening(false, None, false, false), Opening::Loading);
        assert_eq!(opening(false, None, false, true), Opening::Plain(Why::Slow));
        assert_eq!(opening(false, None, true, false), Opening::Plain(Why::Unreachable));
        assert_eq!(opening(false, None, true, true), Opening::Plain(Why::Unreachable));
        // It opened after all, late.
        assert_eq!(opening(false, Some(Project), true, true), Opening::Plain(Why::Off));
    }

    fn chapter(id: &str) -> Chapter {
        Chapter {
            id: id.into(),
            book_id: "b".into(),
            title: format!("title {id}"),
            content: String::new(),
            sort_order: 0,
            word_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn note(id: &str) -> Note {
        serde_json::from_value(serde_json::json!({
            "id": id, "book_id": "b", "title": "", "content": "", "created_at": "", "updated_at": ""
        }))
        .unwrap()
    }

    fn ids(rows: &[Chapter]) -> Vec<&str> {
        rows.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn nested_sections_are_listed_where_they_are_read() {
        let chapters = [chapter("p1"), chapter("cut"), chapter("p2")];
        let sections = [chapter("p1"), chapter("s1"), chapter("s2"), chapter("p2"), chapter("s3")];
        assert_eq!(ids(&merge_reading_order(&chapters, &sections)), ["p1", "s1", "s2", "cut", "p2", "s3"]);
        assert_eq!(ids(&merge_reading_order(&chapters, &[])), ["p1", "cut", "p2"]);
        assert_eq!(ids(&merge_reading_order(&[], &sections)), ["p1", "s1", "s2", "p2", "s3"]);
    }

    #[test]
    fn every_listed_note_has_a_row_whatever_the_tree_says() {
        let tree = NoteTree {
            root_order: vec!["a".into(), "gone".into()],
            children: [("a".to_string(), vec!["b".to_string(), "a".to_string()])].into_iter().collect(),
            collapsed: vec!["a".into()],
        };
        let rows = listed_rows(&[chapter("c")], &[], &[note("stray"), note("b"), note("a")], Some(&tree));
        let shown: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.depth, r.note)).collect();
        assert_eq!(shown, [("c", 0, false), ("a", 0, true), ("b", 1, true), ("stray", 0, true)]);
        assert_eq!(rows[1].title, "Untitled");
        assert_eq!(listed_rows(&[], &[], &[note("a")], None).len(), 1, "no tree at all");
    }

    #[test]
    fn a_project_lists_every_live_node() {
        let mut b = plotweb_crdt::BookStructure { title: "Salt".into(), ..Default::default() };
        b.chapters = vec![("c1".into(), "One".into())];
        b.add_note("n1", "Cast", None, None);
        let mut p = plotweb_crdt::project::project_from_book("b", &b).unwrap().project;
        let root = p.tree().manuscripts()[0].0.clone();
        apply(&mut p, |p| {
            binder::create(p, "part", "Part", &root, 1, NewNode::Section)?;
            binder::create(p, "scene", "Scene", "part", 0, NewNode::Section)?;
            binder::create(p, "aside", "Aside", "part", 1, NewNode::Note)?;
            binder::create(p, "lore", "", NOTES_ROOT, 0, NewNode::Note)?;
            binder::set_excluded(p, "scene", true)?;
            binder::set_collapsed(p, "part", true)
        })
        .unwrap();
        let rows = project_rows(&p);
        let of = |id: &str| rows.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is not listed"));
        assert_eq!((of("part").depth, of("part").opens), (0, Opens::Chapter));
        // Folded in the binder, excluded, or a note inside a part: listed all the same.
        assert_eq!((of("scene").depth, of("scene").opens, of("scene").note), (1, Opens::Chapter, false));
        assert_eq!((of("aside").depth, of("aside").opens), (1, Opens::Note));
        assert!(of("lore").note);
        assert!(!rows.iter().any(|r| r.id == root), "the manuscript itself is the list");
        assert!(of("n1").note && !of("c1").note);
        apply(&mut p, |p| binder::delete(p, "scene")).unwrap();
        assert!(!project_rows(&p).iter().any(|r| r.id == "scene"), "the trash is not listed");
    }
}
