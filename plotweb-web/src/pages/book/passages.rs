//! Where the passages of comments are in the scene an editor has open: what a comment's
//! quote leads to, and which of them say that they have changed.
//!
//! The server sends a comment with the anchor of its passage while the document it was made
//! in is still the scene's; the editor finds that in its own copy, unsent typing and all
//! (`plotweb_common::feedback_place` has the states). With none, or in another document, the
//! quote is searched for.
//!
//! Nothing is worked out while the author types: a highlight follows the words by itself
//! (`quote_highlight`), and which comments say "changed" is looked at once the text has been
//! still for a moment ([`SETTLE_MS`]).

use std::any::Any;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use plotweb_common::feedback_place::{Ends, FeedbackAnchor, settle};
use plotweb_common::BetaFeedback;
use plotweb_crdt::feedback_anchor::{ModelText, find};
use rinch_core::Effect;
use rinch_editor_core::{EditorState, Node, Plugin, PluginKey, Pos, Transaction};

use crate::pages::quote_match;
use crate::rinch_backend::EditorHandle;

use super::state::{BookState, PaneState};

const SETTLE_MS: u32 = 600;

/// What a comment is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Passage {
    pub quote: String,
    /// The start of its paragraph, to tell one of several apart in a search.
    pub context: String,
    pub anchor: Option<FeedbackAnchor>,
}

impl Passage {
    pub fn of(fb: &BetaFeedback) -> Passage {
        Passage { quote: fb.selected_text.clone(), context: fb.context_block.clone(), anchor: fb.anchor.clone() }
    }
}

/// Where a passage is in a document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Found {
    /// The same twice: the spot it was at, with nothing of it left.
    pub from: Pos,
    pub to: Pos,
    /// These are not the words that were selected.
    pub changed: bool,
}

/// Where each of `passages` is in `handle`'s document. `None`: nowhere it could be said to be.
pub(super) fn locate(handle: &EditorHandle, passages: &[Passage]) -> Vec<Option<Found>> {
    let model = ModelText::of(&handle.doc());
    let anchors: Vec<&FeedbackAnchor> = passages.iter().filter_map(|p| p.anchor.as_ref()).collect();
    let ends = match anchors.is_empty() {
        true => Vec::new(),
        false => find(&model, &anchors, |anchors| handle.collab_locate_sticky_many(anchors)),
    };
    let mut ends = ends.into_iter();
    passages.iter().map(|p| found(&model, p, p.anchor.as_ref().and_then(|_| ends.next().flatten()))).collect()
}

fn found(model: &ModelText, passage: &Passage, ends: Option<Ends>) -> Option<Found> {
    if let (Some(anchor), Some(ends)) = (&passage.anchor, ends) {
        let at = settle(&model.text, &passage.quote, &anchor.beside, ends);
        let (from, to) = match model.range(at.start, at.end) {
            Some(range) => range,
            None => model.spot(at.start, at.leads).map(|spot| (spot, spot))?,
        };
        return Some(Found { from, to, changed: at.changed });
    }
    search(model, &passage.quote, &passage.context)
}

/// Where the document reads `quote`, the place most like `context` if it does more than once
/// ([`quote_match::find_quote_or_start`]).
pub(super) fn search(model: &ModelText, quote: &str, context: &str) -> Option<Found> {
    let text = model.text.raw();
    let whole = quote_match::find_quote(text, quote, context);
    let (start, end) = whole.or_else(|| quote_match::find_quote_or_start(text, quote, context))?;
    let (from, to) = model.range(model.text.before(start), model.text.before(end))?;
    Some(Found { from, to, changed: whole.is_none() })
}

/// Says that the document changed, whoever changed it. Called inside the editor: it may not
/// read it.
struct Changes<F>(F);

impl<F: Fn() + 'static> Plugin for Changes<F> {
    fn key(&self) -> PluginKey {
        PluginKey("plotweb-passages")
    }

    fn init_state(&self, _: &Node) -> Option<Rc<dyn Any>> {
        (self.0)();
        None
    }

    fn apply(&self, _: &Transaction, old: &EditorState, new_doc: &Node, _: Option<&dyn Any>) -> Option<Rc<dyn Any>> {
        if !old.doc.same_ref(new_doc) {
            (self.0)();
        }
        None
    }
}

/// Keep `pane.tools.changed_passages` right. Called as the pane is made.
pub(super) fn install(state: BookState, pane: PaneState) {
    let watch = Watch { changes: Rc::new(Cell::new(0)), waiting: Rc::new(Cell::new(false)) };
    let handle = rinch_core::untracked(|| pane.handle.get());
    let edited = watch.clone();
    handle.add_plugin(Rc::new(Changes(move || edited.changed(state, pane))));
    let _ = Effect::new(move || {
        state.beta_feedback.with(|_| ());
        pane.loaded.with(|_| ());
        watch.changed(state, pane);
    });
}

#[derive(Clone)]
struct Watch {
    changes: Rc<Cell<u32>>,
    waiting: Rc<Cell<bool>>,
}

impl Watch {
    fn changed(&self, state: BookState, pane: PaneState) {
        self.changes.set(self.changes.get().wrapping_add(1));
        if !self.waiting.replace(true) {
            self.clone().soon(state, pane);
        }
    }

    fn soon(self, state: BookState, pane: PaneState) {
        let seen = self.changes.get();
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(SETTLE_MS, move || {
                if !state.live() || !pane.loaded.is_alive() {
                    return;
                }
                // Still being typed in, or this device's own copy is on its way into it.
                if self.changes.get() != seen || crate::local_store::waits_for_text(pane.id) {
                    return self.soon(state, pane);
                }
                self.waiting.set(false);
                look(state, pane);
            })
        });
    }
}

fn look(state: BookState, pane: PaneState) {
    let scene = pane.scene().filter(|id| pane.loaded.get().as_ref() == Some(id));
    let (ids, passages): (Vec<String>, Vec<Passage>) = state.beta_feedback.with(|all| {
        all.iter()
            .filter(|f| scene.as_ref() == Some(&f.chapter_id) && !f.selected_text.trim().is_empty())
            .map(|f| (f.id.clone(), Passage::of(f)))
            .unzip()
    });
    // A text nobody can read has not changed: nothing is known of it.
    let changed: BTreeSet<String> = if ids.is_empty() || crate::local_store::no_text(pane.id) {
        BTreeSet::new()
    } else {
        let found = locate(&pane.handle.get(), &passages);
        ids.into_iter().zip(found).filter(|(_, f)| f.is_none_or(|f| f.changed)).map(|(id, _)| id).collect()
    };
    if pane.tools.changed_passages.get() != changed {
        pane.tools.changed_passages.set(changed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "<p>The bell rang. The bell rang.</p><p>On the silver lake at dawn.</p>";

    /// An editor on a shared document, and the stored bytes a server would have of it.
    fn editing(html: &str) -> (EditorHandle, Vec<u8>) {
        let handle = crate::rinch_backend::create_editor();
        handle.load_html(html);
        let stored = handle.start_collaboration_host(|_| {}).unwrap();
        (handle, stored)
    }

    fn passage(stored: &[u8], quote: &str, start: usize) -> Passage {
        let body = plotweb_crdt::feedback_anchor::AnchoredBody::load(stored).unwrap();
        let len = plotweb_common::feedback_place::visible(quote).chars().count();
        Passage { quote: quote.into(), context: String::new(), anchor: body.anchor(start, start + len) }
    }

    fn words(handle: &EditorHandle, found: Option<Found>) -> Option<(String, bool)> {
        let f = found?;
        let model = ModelText::of(&handle.doc());
        let (from, to) = model.text.bytes(model.before(f.from), model.before(f.to))?;
        Some((model.text.raw()[from..to].to_string(), f.changed))
    }

    #[test]
    fn an_anchor_is_found_in_the_editors_own_copy() {
        let (handle, stored) = editing(TEXT);
        // The second bell; the lake; and the first bell, by a search.
        let bell = passage(&stored, "bell", 15);
        let lake = passage(&stored, "silver lake", 29);
        let old = Passage { anchor: None, ..bell.clone() };
        let gone = Passage { quote: "never there".into(), ..Passage::default() };
        let all = [bell, old, gone, lake];
        let at = |handle: &EditorHandle| locate(handle, &all);
        let found = at(&handle);
        assert!(found[0].unwrap().from.0 > found[1].unwrap().from.0);
        assert_eq!(found[2], None);
        assert_eq!(words(&handle, found[3]), Some(("silver lake".into(), false)));

        // Typed here and sent nowhere yet.
        let lake = found[3].unwrap();
        handle.set_selection(rinch_editor_core::Selection::text(Pos(lake.from.0 + 7), lake.to));
        handle.insert_text("sea");
        let found = at(&handle);
        assert_eq!(words(&handle, found[3]), Some(("silver sea".into(), true)));
        let all_of_it = found[3].unwrap();
        handle.set_selection(rinch_editor_core::Selection::text(all_of_it.from, all_of_it.to));
        handle.command("deleteSelection");
        let spot = at(&handle)[3].unwrap();
        assert_eq!((spot.from, spot.changed), (spot.to, true));

        // Another document of the same text: nothing of the anchor is taken from it.
        let (other, _) = editing(TEXT);
        let found = locate(&other, &all);
        assert_eq!(found[0], found[1], "searched for");
    }

    #[test]
    fn half_a_quote_still_there_has_changed() {
        let handle = crate::rinch_backend::create_editor();
        handle.load_html(TEXT);
        let quote = "On the silver lake at dusk, or thereabouts";
        let found = locate(&handle, &[Passage { quote: quote.into(), ..Passage::default() }])[0];
        assert_eq!(words(&handle, found), Some(("On the silver lake at d".into(), true)));
    }
}
