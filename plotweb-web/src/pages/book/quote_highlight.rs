//! A comment's quote, highlighted in the open scene for a moment.
//!
//! The highlight is a decoration, as Find's marks are (`crate::find::plugin`): the editor
//! draws it, and nothing else ever touches the editor's DOM. Wrapping the words in elements
//! of our own (as this did until 2026-12) leaves the editor updating text nodes that are no
//! longer on the page.
//!
//! Unlike Find's, the range is kept, in the plugin's own state, because the words may be
//! typed into while they are highlighted: it is carried through every edit, and gone with
//! the document (a load builds the state afresh, so another scene never shows it).

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use rinch_editor_core::{Attrs, Decoration, DecorationSet, EditorState, Node, Plugin, PluginKey, Pos, Transaction};

use crate::rinch_backend::EditorHandle;

const KEY: PluginKey = PluginKey("plotweb-quote");
/// How long a highlight lasts: what `.feedback-highlight`'s fade takes (`css.rs`).
const LASTS_MS: u32 = 2000;
/// An edit to highlighted text draws it anew, which would start its fade again: the new one
/// starts this many ms in, or a multiple (`.feedback-highlight-1` …, `css.rs`).
const STEP_MS: u64 = 250;

/// What is highlighted.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    from: usize,
    to: usize,
    /// Where words were, with none left to highlight: `from` is `to`.
    spot: bool,
    /// Which highlight this is: the end of an earlier one is not this one's.
    no: u64,
    since: u64,
    /// How far the fade had come at the last edit, in [`STEP_MS`].
    step: u64,
}

/// What a transaction asks of the plugin, as its meta under [`KEY`].
#[derive(Clone, Copy)]
enum Ask {
    Show { from: Pos, to: Pos, no: u64 },
    End,
}

struct QuoteHighlight;

impl Plugin for QuoteHighlight {
    fn key(&self) -> PluginKey {
        KEY
    }

    fn apply(&self, tr: &Transaction, _: &EditorState, _: &Node, prev: Option<&dyn Any>) -> Option<Rc<dyn Any>> {
        let next = match tr.get_meta_as(KEY.0) {
            Some(Ask::Show { from, to, no }) => Shown { from: from.0, to: to.0, spot: from == to, no, since: tr.time(), step: 0 },
            Some(Ask::End) => return None,
            None => {
                let shown = *prev?.downcast_ref::<Shown>()?;
                if tr.doc_changed() {
                    Shown {
                        // Typing at either edge stays outside it.
                        from: tr.mapping().map(shown.from, 1),
                        to: tr.mapping().map(shown.to, -1),
                        step: (tr.time().saturating_sub(shown.since) / STEP_MS).max(shown.step),
                        ..shown
                    }
                } else {
                    shown
                }
            }
        };
        // A spot stays one; words that are gone are not one of their own accord.
        (next.spot || next.from < next.to).then(|| Rc::new(next) as Rc<dyn Any>)
    }

    fn decorations(&self, state: &EditorState) -> DecorationSet {
        let Some(shown) = state.plugin_state::<Shown>(KEY) else { return DecorationSet::empty() };
        if shown.spot {
            return DecorationSet::new(spot(&state.doc, shown.from).into_iter().collect());
        }
        let class = match shown.step {
            0 => "feedback-highlight".to_string(),
            step => format!("feedback-highlight feedback-highlight-{}", step.min(7)),
        };
        DecorationSet::new(vec![Decoration::inline(Pos(shown.from), Pos(shown.to), Attrs::new().with("class", class))])
    }
}

/// Register the highlighter on a freshly created editor, as `find::plugin::register` is and
/// for its reason.
pub(super) fn register(handle: &EditorHandle) {
    handle.add_plugin(Rc::new(QuoteHighlight));
}

/// Highlight `from..to` in `handle`'s document, in place of whatever was highlighted. Not an
/// edit: the document, its history, the caret and the save state stay as they are. The same
/// place twice is a spot between words, which is marked there.
pub(super) fn show(handle: &EditorHandle, from: Pos, to: Pos) {
    thread_local!(static LAST: Cell<u64> = const { Cell::new(0) });
    let no = LAST.get() + 1;
    LAST.set(no);
    handle.update(|state| Some(asking(state, Ask::Show { from, to, no })));
    let handle = handle.clone();
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(LASTS_MS, move || {
            handle.update(|state| ending(state, no));
        })
    });
}

fn asking(state: &EditorState, ask: Ask) -> Transaction {
    let mut tr = state.tr();
    tr.set_meta(KEY.0, ask);
    tr
}

/// The end of highlight `no`, if that is the one shown.
fn ending(state: &EditorState, no: u64) -> Option<Transaction> {
    state.plugin_state::<Shown>(KEY).filter(|shown| shown.no == no)?;
    Some(asking(state, Ask::End))
}

/// A spot between words, which has nothing of its own to draw on: an edge of the character
/// beside it, before it if its paragraph has one there.
fn spot(doc: &Node, at: usize) -> Option<Decoration> {
    let in_text = |from: usize| {
        let mut is = false;
        doc.nodes_between(from, from + 1, &mut |node, _, _| {
            is |= node.is_text();
            true
        });
        is
    };
    let (from, class) = match at.checked_sub(1) {
        Some(before) if in_text(before) => (before, "feedback-spot-after"),
        _ if at < doc.content_size() && in_text(at) => (at, "feedback-spot-before"),
        _ => return None,
    };
    Some(Decoration::inline(Pos(from), Pos(from + 1), Attrs::new().with("class", class)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rinch_editor_core::{Schema, Selection};

    fn find(doc: &Node, quote: &str, context: &str) -> Option<(Pos, Pos)> {
        let model = plotweb_crdt::feedback_anchor::ModelText::of(doc);
        crate::pages::book::passages::search(&model, quote, context).map(|f| (f.from, f.to))
    }

    fn editing(html: &str) -> EditorState {
        let schema = Rc::new(plotweb_text::schema());
        let slice = rinch_editor_core::serialize::slice_from_html(&schema, html).unwrap();
        let doc = schema.branch("doc", slice.content).unwrap();
        let mut plugins = rinch_editor_core::default_plugins();
        plugins.push(Rc::new(QuoteHighlight));
        EditorState::create(schema, doc, plugins)
    }

    /// The text of `from..to`, a `|` between its blocks.
    fn text(state: &EditorState, from: usize, to: usize) -> String {
        let mut out = String::new();
        state.doc.nodes_between(from, to, &mut |node, pos, _| {
            match node.text() {
                Some(run) => {
                    let (skip, end) = (from.saturating_sub(pos), to - pos);
                    out.extend(run.chars().take(end).skip(skip));
                }
                None if !out.is_empty() && !node.is_inline() => out.push('|'),
                None => {}
            }
            true
        });
        out
    }

    fn found(html: &str, quote: &str, context: &str) -> Option<String> {
        let state = editing(html);
        find(&state.doc, quote, context).map(|(from, to)| text(&state, from.0, to.0))
    }

    /// What is highlighted, and the class it is drawn with.
    fn drawn(state: &EditorState) -> Option<(String, String)> {
        let set = state.decorations();
        let deco = set.iter().find(|d| d.inline_class().is_some())?;
        let (from, to) = deco.range();
        Some((text(state, from.0, to.0), deco.inline_class()?.to_string()))
    }

    fn shown(state: &EditorState, quote: &str, no: u64) -> EditorState {
        let (from, to) = find(&state.doc, quote, "").unwrap();
        state.apply(asking(state, Ask::Show { from, to, no }))
    }

    fn typed(state: &EditorState, at: usize, text: &str, time: u64) -> EditorState {
        let mut tr = state.tr();
        tr.set_selection(Selection::cursor(Pos(at)));
        tr.insert_text(text).unwrap();
        tr.set_time(time);
        state.apply(tr)
    }

    #[test]
    fn a_quote_is_found_wherever_it_runs() {
        let html = "<p>\u{201c}\u{c9}t\u{e9},\u{201d} she said.</p><p>One <strong>two</strong> <em>three</em> four.<br>Five.</p>";
        for (quote, is) in [
            ("\u{201c}\u{c9}t\u{e9},\u{201d} she", "\u{201c}\u{c9}t\u{e9},\u{201d} she"),
            ("One", "One"),
            ("two", "two"),
            ("ne two three f", "ne two three f"),
            ("said.\n\nOne two", "said.|One two"),
            ("four.\nFive.", "four.Five."),
            ("  she   said. ", "she said."),
        ] {
            assert_eq!(found(html, quote, "").as_deref(), Some(is), "{quote}");
        }
        assert_eq!(found(html, "nowhere", ""), None);
        assert_eq!(found(html, "", ""), None);
        assert_eq!(found("<p></p>", "One", ""), None);
    }

    #[test]
    fn a_repeated_quote_is_the_one_in_its_context() {
        let state = editing("<p>The bell rang at noon.</p><p>Then the bell rang at midnight.</p>");
        let at = |context| find(&state.doc, "bell rang", context).unwrap().0.0;
        assert!(at("Then the bell rang at midnight.") > at("The bell rang at noon."));
    }

    #[test]
    fn the_highlight_follows_the_words_and_is_not_an_edit() {
        let before = typed(&editing("<p>The silver lake.</p>"), 1, "Oh. ", 100);
        let mut caret = before.tr();
        caret.set_selection(Selection::cursor(Pos(3)));
        let before = before.apply(caret);
        let state = shown(&before, "silver", 1);
        assert_eq!(drawn(&state), Some(("silver".into(), "feedback-highlight".into())));
        assert!(state.doc.same_ref(&before.doc));
        assert_eq!(state.selection, before.selection);

        let state = typed(&state, 1, "So: ", 600); // before it
        assert_eq!(drawn(&state).unwrap().0, "silver");
        let (from, to) = find(&state.doc, "silver", "").unwrap();
        let state = typed(&typed(&state, to.0, "y", 600), from.0, "x", 600); // at its edges
        assert_eq!(drawn(&state).unwrap().0, "silver");
        let state = typed(&state, from.0 + 4, "-", 600); // in it
        assert_eq!(drawn(&state).unwrap().0, "sil-ver");

        let state = state.apply(ending(&state, 1).unwrap());
        assert_eq!(drawn(&state), None);
        // Undoing goes through the edits and nothing else.
        let mut state = state;
        while let Some(undone) = state.run("undo") {
            state = undone;
        }
        assert_eq!(text(&state, 0, state.doc.content_size()), "The silver lake.");
    }

    #[test]
    fn an_edit_does_not_start_the_fade_again() {
        let state = shown(&editing("<p>The silver lake.</p>"), "silver", 1);
        let class = |state: &EditorState| drawn(state).unwrap().1;
        let state = typed(&state, 1, "a", 800);
        assert_eq!(class(&state), "feedback-highlight feedback-highlight-3");
        // Only an edit draws it anew: a caret that moves leaves it alone.
        let mut caret = state.tr();
        caret.set_selection(Selection::cursor(Pos(2)));
        caret.set_time(1600);
        let state = state.apply(caret);
        assert_eq!(class(&state), "feedback-highlight feedback-highlight-3");
        assert_eq!(class(&typed(&state, 1, "b", 9000)), "feedback-highlight feedback-highlight-7");
    }

    #[test]
    fn deleting_the_words_ends_it() {
        let state = shown(&editing("<p>The silver lake.</p>"), "silver", 1);
        let mut tr = state.tr();
        tr.delete(2, 14).unwrap();
        let state = state.apply(tr);
        assert_eq!(drawn(&state), None);
        assert!(ending(&state, 1).is_none());
    }

    #[test]
    fn a_spot_is_an_edge_of_what_is_beside_it() {
        let shown = |html: &str, at: usize| {
            let state = editing(html);
            state.apply(asking(&state, Ask::Show { from: Pos(at), to: Pos(at), no: 1 }))
        };
        let state = shown("<p>The lake.</p><p></p>", 5);
        assert_eq!(drawn(&state), Some((" ".into(), "feedback-spot-after".into())));
        // It moves with the text, and ends by itself like any other.
        let state = typed(&state, 1, "Oh. ", 100);
        assert_eq!(drawn(&state).unwrap().0, " ");
        assert_eq!(drawn(&state.apply(ending(&state, 1).unwrap())), None);
        assert_eq!(drawn(&shown("<p>The lake.</p>", 1)), Some(("T".into(), "feedback-spot-before".into())));
        assert_eq!(drawn(&shown("<p>The lake.</p><p></p>", 12)), None, "an empty paragraph has nothing to draw on");
    }

    #[test]
    fn an_earlier_highlights_end_is_not_a_later_ones() {
        let state = shown(&editing("<p>The silver lake.</p>"), "silver", 1);
        let state = shown(&state, "lake", 2);
        assert_eq!(drawn(&state).unwrap().0, "lake");
        assert!(ending(&state, 1).is_none());
        assert!(ending(&state, 2).is_some());
    }

    #[test]
    fn another_document_has_no_highlight() {
        let handle = crate::rinch_backend::create_editor();
        register(&handle);
        handle.load_html("<p>The silver lake.</p>");
        let (from, to) = find(&handle.doc(), "silver", "").unwrap();
        show(&handle, from, to);
        assert!(drawn(&handle.state()).is_some());
        handle.load_html("<p>The silver lake.</p>");
        assert_eq!(drawn(&handle.state()), None);
    }
}
