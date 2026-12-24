//! The open scene's word count, when its text changes without the author typing here.
//!
//! A scene opens on the server's text and the server's count, and then this device's own
//! copy takes its place in the editor: it may hold typing the server has not had, another
//! tab's, or what an earlier page kept as it went. Later, another device's edits are merged
//! in. None of that is an edit (`EditorHandle::on_change` says nothing), so the count under
//! the text, the binder row's and the card's went on saying what the server last knew.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use rinch_editor_core::{EditorState, Node, Plugin, PluginKey, Transaction};

use crate::pages::editor_utils::editor_word_count;
use crate::store::AppStore;

use super::panes::chapters::record_chapter_word_count;
use super::state::{BookState, PaneState};

/// How long the text has to stay as it is: a document is opened and its later changes
/// merged one by one.
const SETTLE_MS: u32 = 200;

/// Calls `changed` when a document is put in the editor, or a change from elsewhere merged
/// into it; never for an edit made here. Called inside the editor: it may not read it.
struct TakenIn<F>(F);

impl<F: Fn() + 'static> Plugin for TakenIn<F> {
    fn key(&self) -> PluginKey {
        PluginKey("plotweb-recount")
    }

    fn init_state(&self, _doc: &Node) -> Option<Rc<dyn Any>> {
        (self.0)();
        None
    }

    fn apply(&self, tr: &Transaction, old: &EditorState, new_doc: &Node, _prev: Option<&dyn Any>) -> Option<Rc<dyn Any>> {
        let remote = tr.get_meta_as::<bool>(rinch_editor_collab::ORIGIN_REMOTE).unwrap_or(false);
        if remote && !old.doc.same_ref(new_doc) {
            (self.0)();
        }
        None
    }
}

/// Keep `pane`'s count right for text that was not typed in it. Called as the pane is made.
pub(super) fn install(state: BookState, store: AppStore, pane: PaneState) {
    let waiting = Rc::new(Cell::new(false));
    let handle = rinch_core::untracked(|| pane.handle.get());
    handle.add_plugin(Rc::new(TakenIn(move || {
        if !waiting.replace(true) {
            soon(state, store, pane, waiting.clone());
        }
    })));
}

fn soon(state: BookState, store: AppStore, pane: PaneState, waiting: Rc<Cell<bool>>) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(SETTLE_MS, move || {
            if !state.live() {
                return;
            }
            // Loaded is not opened yet: this device's copy is still on its way in, and the
            // server's count is no better than the one shown.
            if pane.loaded.get().is_some() && crate::local_store::waits_for_text(pane.id) {
                soon(state, store, pane, waiting);
                return;
            }
            waiting.set(false);
            recount(state, store, pane);
        })
    });
}

fn recount(state: BookState, store: AppStore, pane: PaneState) {
    // Only while the editor holds the scene the pane shows (see `flush`).
    let Some(scene) = pane.scene().filter(|id| pane.loaded.get().as_ref() == Some(id)) else { return };
    // An empty editor in place of a text nobody can read is not a text of no words.
    if rinch_core::untracked(|| crate::local_store::no_text(pane.id)) {
        return;
    }
    let words = editor_word_count(&pane.handle.get());
    if pane.word_count.get() != words {
        pane.word_count.set(words);
    }
    record_chapter_word_count(store, &state.bid_signal.get(), &scene, words);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_put_in_or_merged_into_is_heard_and_typing_is_not() {
        let heard = Rc::new(Cell::new(0));
        let count = heard.clone();
        let editor = crate::rinch_backend::create_editor();
        editor.add_plugin(Rc::new(TakenIn(move || count.set(count.get() + 1))));
        editor.load_html("<p>Before.</p>");
        let deltas: Rc<std::cell::RefCell<Vec<Vec<u8>>>> = Rc::default();
        let out = deltas.clone();
        let snapshot = editor.start_collaboration_host(move |d| out.borrow_mut().push(d)).expect("plain text");

        let other = crate::rinch_backend::create_editor();
        let there = Rc::new(Cell::new(0));
        let count = there.clone();
        other.add_plugin(Rc::new(TakenIn(move || count.set(count.get() + 1))));
        let before = there.get();
        other.start_collaboration_guest(&snapshot, |_| {}).expect("joins");
        assert!(there.get() > before, "a stored copy put in the editor");

        let (typed, merged) = (heard.get(), there.get());
        editor.insert_text(" And more.");
        assert_eq!(heard.get(), typed, "the author's own typing has its own count");
        for delta in deltas.borrow().iter() {
            other.collab_receive(delta);
        }
        assert!(there.get() > merged, "another device's change");
        assert_eq!(editor_word_count(&other), editor_word_count(&editor));
    }
}
