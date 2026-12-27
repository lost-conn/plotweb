//! Putting text in a preset, and taking it out: what the toolbar's list and a paste do. Pure,
//! over an editor's state.
//!
//! As a mark button does ([`put`]): with something selected, the selected text; with nothing,
//! the next characters typed, and then no text changes. Asking for what is so already is no
//! transaction, so there is nothing to undo or to save.
//!
//! | the text | asked for a preset | asked for normal text |
//! | --- | --- | --- |
//! | in none | in it | nothing to do |
//! | in it | nothing to do | in none |
//! | in others, or partly | all of it in it | all of it in none |
//! | in one the project does not list | in it | in none: the leftover mark goes |
//! | code (which has no marks), or a picture | nothing to do | nothing to do |

use std::cell::Cell;
use std::collections::BTreeSet;

use plotweb_common::text_preset::{ATTR, MARK, id_of_class, is_id};
use rinch_editor_core::commands::{marks_at, table_ops};
use rinch_editor_core::serialize::{PasteEnd, slice_from_pasted_html_ending};
use rinch_editor_core::{AttrValue, Attrs, EditorState, Mark, MarkType, PasteContent, Selection, Transaction};

/// What the selected text, or the next character typed, is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Current {
    /// One preset, listed or not; `None`: normal text.
    One(Option<String>),
    /// Not all of it in the same.
    Several,
}

fn id_of(marks: &[Mark]) -> Option<String> {
    let mark = marks.iter().find(|m| m.type_name() == MARK)?;
    mark.attrs.get_str(ATTR).filter(|id| is_id(id)).map(str::to_string)
}

/// The marks of the next character typed.
fn next_marks(state: &EditorState) -> Vec<Mark> {
    state.stored_marks.clone().unwrap_or_else(|| marks_at(state, state.selection.from().0))
}

/// The marks of each run of text selected that could be in a preset.
fn selected(state: &EditorState) -> Vec<Vec<Mark>> {
    let mut runs = Vec::new();
    for (from, to) in state.selection.ranges(&state.doc) {
        state.doc.nodes_between(from.0, to.0, &mut |node, _, parent| {
            if node.is_text() && parent.is_some_and(|p| p.node_type().spec().marks.allows(MARK)) {
                runs.push(node.marks().to_vec());
            }
            true
        });
    }
    runs
}

pub fn current(state: &EditorState) -> Current {
    if state.selection.is_empty() {
        return Current::One(id_of(&next_marks(state)));
    }
    let mut ids: Vec<Option<String>> = selected(state).iter().map(|marks| id_of(marks)).collect();
    ids.dedup();
    match ids.len() {
        0 => Current::One(None),
        1 => Current::One(ids.remove(0)),
        _ => Current::Several,
    }
}

/// The mark of the preset `id`.
fn mark(kind: &MarkType, id: &str) -> Mark {
    Mark::new(kind.clone(), Attrs::from_iter([(ATTR, AttrValue::from(id))]))
}

/// Put the selected text, or with nothing selected the next characters typed, in the preset
/// `id`; `None`: in none. `None` for what is no id, or when there is nothing to do.
pub fn put(state: &EditorState, id: Option<&str>) -> Option<Transaction> {
    if id.is_some_and(|id| !is_id(id)) {
        return None;
    }
    let kind = state.schema().mark_type(MARK)?.clone();
    let mut tr = state.tr();
    if state.selection.is_empty() {
        let here = state.doc.resolve(state.selection.from()).ok()?;
        let held = next_marks(state).into_iter().find(|m| m.typ == kind);
        if !here.parent().node_type().spec().marks.allows(MARK) || held.as_ref().and_then(|m| m.attrs.get_str(ATTR)) == id {
            return None;
        }
        match id {
            Some(id) => tr.add_stored_mark(mark(&kind, id)),
            None => tr.remove_stored_mark(&held?),
        };
        return Some(tr);
    }
    // Every mark there, one whose id is none included.
    let mut held: Vec<Mark> = Vec::new();
    for found in selected(state).into_iter().flatten().filter(|m| m.typ == kind) {
        if !held.contains(&found) {
            held.push(found);
        }
    }
    for (from, to) in state.selection.ranges(&state.doc) {
        match id {
            Some(id) => {
                tr.add_mark(from.0, to.0, mark(&kind, id)).ok()?;
            }
            None => {
                for mark in &held {
                    tr.remove_mark(from.0, to.0, mark.clone()).ok()?;
                }
            }
        }
    }
    tr.doc_changed().then_some(tr)
}

thread_local! {
    /// Our own passages are being pasted ([`paste`]): the only time HTML makes a mark.
    static PASTING: Cell<bool> = const { Cell::new(false) };
}

/// The schema's reader of a `<span>`.
pub(crate) fn read(attrs: &[(String, String)]) -> Option<Attrs> {
    if !PASTING.get() {
        return None;
    }
    let class = attrs.iter().find(|(name, _)| name == "class")?;
    Some(Attrs::from_iter([(ATTR, AttrValue::from(id_of_class(&class.1)?))]))
}

/// A paste of text copied from PlotWeb that is partly in a preset, which it stays in: the
/// editor's own default paste in every other respect. `None` for any other paste, which is
/// left to the default. The presets it names come with it.
///
/// A passage of another project's preset shows as normal text here: ids are random, so none
/// is another project's by chance.
pub fn paste(state: &EditorState, paste: &PasteContent) -> Option<(Transaction, BTreeSet<String>)> {
    let html = paste.html.as_deref().filter(|html| html.contains("pw-preset-"))?;
    let at = state.doc.resolve(state.selection.from()).ok()?;
    if at.parent().node_type().spec().code {
        return None;
    }
    let cells = matches!(state.selection, Selection::Cell(_));
    let end = if cells { PasteEnd::Ended } else { PasteEnd::at(&state.doc, state.selection.to()) };
    PASTING.set(true);
    let slice = slice_from_pasted_html_ending(state.schema(), html, end);
    PASTING.set(false);
    let slice = slice.ok().filter(|slice| slice.content.child_count() > 0)?;
    let mut named = BTreeSet::new();
    slice.content.children().iter().for_each(|node| named.extend(crate::presets(node)));
    if named.is_empty() {
        return None;
    }
    let mut tr = if cells { table_ops::clear_cells(state)? } else { state.tr() };
    tr.replace_selection(slice).ok()?;
    Some((tr, named))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rinch_editor_core::Pos;
    use rinch_editor_core::serialize::{node_to_html, slice_from_html};
    use std::rc::Rc;

    fn state(html: &str, from: usize, to: usize) -> EditorState {
        let schema = crate::schema();
        PASTING.set(true);
        let content = slice_from_html(&schema, html).unwrap().content;
        PASTING.set(false);
        let doc = schema.branch("doc", content).unwrap();
        select(EditorState::create(Rc::new(schema), doc, vec![]), from, to)
    }

    fn select(state: EditorState, from: usize, to: usize) -> EditorState {
        let mut tr = state.tr();
        tr.set_selection(Selection::text(Pos(from), Pos(to)));
        state.apply(tr)
    }

    fn html(state: &EditorState) -> String {
        node_to_html(&state.doc)
    }

    const LOG: &str = r#"<p>One <span class="pw-preset-log">two</span> three</p>"#;

    fn after(before: &EditorState, id: Option<&str>) -> String {
        html(&before.apply(put(before, id).expect("something to do")))
    }

    #[test]
    fn the_selected_text_is_put_in_and_taken_out() {
        let plain = state("<p>One two three</p>", 5, 8);
        assert_eq!(current(&plain), Current::One(None));
        assert_eq!(after(&plain, Some("log")), LOG);
        assert!(put(&plain, None).is_none());

        let two = state(LOG, 5, 8);
        assert_eq!(current(&two), Current::One(Some("log".into())));
        assert_eq!(after(&two, None), "<p>One two three</p>");
        assert!(put(&two, Some("log")).is_none(), "in it already");
        assert!(put(&two, Some("A b")).is_none());

        let all = state(LOG, 1, 14);
        assert_eq!(current(&all), Current::Several);
        assert_eq!(after(&all, Some("sign")), r#"<p><span class="pw-preset-sign">One two three</span></p>"#);
        assert_eq!(after(&all, None), "<p>One two three</p>");
        // Beside another mark, which stays.
        let bold = state("<p><strong>One</strong></p>", 1, 4);
        let marked = after(&bold, Some("log"));
        assert!(marked.contains("<strong>") && marked.contains("pw-preset-log"), "{marked}");
    }

    #[test]
    fn with_nothing_selected_it_is_the_next_characters() {
        let caret = state("<p>One</p>", 4, 4);
        let tr = put(&caret, Some("log")).unwrap();
        assert!(!tr.doc_changed(), "nothing to save");
        let on = caret.apply(tr);
        assert_eq!(current(&on), Current::One(Some("log".into())));
        assert!(put(&on, Some("log")).is_none());
        let mut typed = on.tr();
        typed.insert_text("!").unwrap();
        assert_eq!(html(&on.apply(typed)), r#"<p>One<span class="pw-preset-log">!</span></p>"#);
        let off = on.apply(put(&on, None).unwrap());
        assert_eq!(current(&off), Current::One(None));
        // At the end of a passage typing goes on in it, until told otherwise.
        let end = state(LOG, 8, 8);
        assert_eq!(current(&end), Current::One(Some("log".into())));
        assert_eq!(current(&end.apply(put(&end, None).unwrap())), Current::One(None));
    }

    #[test]
    fn code_is_in_no_preset() {
        let code = state("<p>One</p><pre><code>let x</code></pre>", 6, 9);
        assert!(put(&code, Some("log")).is_none());
        assert!(put(&select(code.clone(), 7, 7), Some("log")).is_none());
        // Over both, the paragraph alone.
        let both = select(code, 1, 9);
        let marked = both.apply(put(&both, Some("log")).unwrap());
        assert_eq!(html(&marked).matches("pw-preset-log").count(), 1);
        assert_eq!(current(&marked), Current::One(Some("log".into())));
    }

    #[test]
    fn a_paste_of_ours_stays_in_its_preset_and_no_other_makes_one() {
        let into = state("<p>Here: .</p>", 7, 7);
        let of = |html: &str| paste(&into, &PasteContent::new(Some("two".into()), Some(html.into())));
        let (tr, named) = of(r#"<span class="pw-preset-log">two</span>"#).unwrap();
        assert_eq!(html(&into.apply(tr)), r#"<p>Here: <span class="pw-preset-log">two</span>.</p>"#);
        assert_eq!(named.into_iter().collect::<Vec<_>>(), ["log"]);
        for theirs in [
            "<p>two</p>",
            r#"<span style="font-family:Arial" class="big">two</span>"#,
            r#"<span class="pw-preset-A b">two</span>"#,
            r#"<span class="pw-preset-log big">two</span>"#,
            r#"<p>the class pw-preset-log</p>"#,
        ] {
            assert!(of(theirs).is_none(), "{theirs}");
        }
        assert!(paste(&into, &PasteContent::text("pw-preset-log")).is_none());
        // As text, by the default paste.
        let code = state("<pre><code>let x</code></pre>", 2, 2);
        let ours = PasteContent::new(Some("two".into()), Some(r#"<span class="pw-preset-log">two</span>"#.into()));
        assert!(paste(&code, &ours).is_none());
        // Over a selection of several paragraphs, with paragraphs.
        let over = state("<p>One</p><p>Two</p>", 2, 8);
        let (tr, _) = paste(&over, &PasteContent::new(None, Some(format!("{LOG}<p>End</p>")))).unwrap();
        assert_eq!(html(&over.apply(tr)), format!("<p>O{}<p>Endo</p>", LOG.trim_start_matches("<p>")));
    }
}
