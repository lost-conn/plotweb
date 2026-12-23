//! A word being composed with an input method (an IME, and most soft keyboards, which
//! compose nearly every word) belongs to the document it was begun in.
//!
//! Until its composition ends, that word is in no document: the engine draws it over the
//! text and writes it into **whatever its editor holds when the browser ends the
//! composition**. Three things in the page got in between, and the word was lost or, worse,
//! written into another scene:
//!
//! - the pane's editor was given another document (a binder row takes no focus, so nothing
//!   ended the composition);
//! - a press on a text field (the title) makes the engine let go of the editor before the
//!   browser ends the composition, which then reaches no editor at all;
//! - a press elsewhere in the same text empties the hidden field the word is typed in, and
//!   the editor took no keys afterwards.
//!
//! So the page ends the composition itself, before any press is anything else's ([`watch`]),
//! and before a pane is written out ([`end_in`], from `flush`): the word is then an edit
//! like any other, in the document it was written in.
//!
//! On the desktop the engine does the first of these itself: a press, the keyboard leaving
//! the editor or the window, and the window's close button all write the word where it was
//! begun before the page hears of them. The second is the page's on both platforms: a pane
//! that changes for any other reason (a shortcut, a layout) ends it here.

//!
//! A mark pressed before the word (Bold, then a word) is the page's to put on it too, on the
//! web: the engine sets the caret where it already is before it writes a composed word, which
//! drops the marks waiting for the next character ([`note_marks`], [`give_marks`]).

use std::cell::{Cell, RefCell};

use rinch_editor_core::{Mark, Node, Pos};

use super::state::{BookState, PaneState};
use crate::pages::editor_utils::text_before_caret;
use crate::rinch_backend::EditorHandle;

thread_local! {
    /// A composition is under way, in an editor or any other field.
    static COMPOSING: Cell<bool> = const { Cell::new(false) };
    /// The page is taking the keyboard from an editor ([`letting_go`]).
    static LETTING_GO: Cell<bool> = const { Cell::new(false) };
    /// The editors with marks waiting, as a composition ends ([`note_marks`]).
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

/// Marks pressed with nothing selected, for the next text written at the caret.
struct Waiting {
    handle: EditorHandle,
    marks: Vec<Mark>,
    doc: Node,
    at: Pos,
    before: String,
}

/// Run `f`, which takes the keyboard from an editor. A word left half composed is written as
/// it goes: an edit, saved like any other, but not the author writing on. They have pressed
/// something outside the pane, or gone to another, and neither the chrome nor the pane in front may
/// change under that ([`let_go`]).
pub(super) fn letting_go(f: impl FnOnce()) {
    let before = LETTING_GO.with(|l| l.replace(true));
    f();
    LETTING_GO.with(|l| l.set(before));
}

/// Whether the edit being heard is the end of a word the page itself ended, or, on the
/// desktop, the engine did as the author left it.
pub(super) fn let_go() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if rinch::editor::composition_left() {
        return true;
    }
    LETTING_GO.with(|l| l.get())
}

/// Follow the page's compositions, and end one before a press does anything else. On the
/// window's capture phase: the engine listens on the document, so it hears the press after.
pub(super) fn watch(state: BookState) {
    use wasm_bindgen::JsCast;
    // The last page's listener stopped hearing as that page closed: a composition that ended
    // with it, or after it, would still count as under way here.
    COMPOSING.with(|c| c.set(false));
    let Some(window) = crate::platform::window() else { return };
    let watch = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
        // Never taken off the window, so it outlives this page (see `book_page`).
        if !state.live() {
            return;
        }
        match event.type_().as_str() {
            "compositionstart" => COMPOSING.with(|c| c.set(true)),
            "compositionend" => {
                COMPOSING.with(|c| c.set(false));
                note_marks(state.all_panes().iter().map(|p| p.handle.get()));
            }
            _ => pressed(state, &event),
        }
    }) as Box<dyn FnMut(_)>);
    for name in ["compositionstart", "compositionend", "pointerdown"] {
        window.add_event_listener_with_callback_and_bool(name, watch.as_ref().unchecked_ref(), true).ok();
    }
    watch.forget();
    // After the engine, whose own listener is on the field itself, has written the word.
    let written = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
        let waiting = WAITING.with(|w| w.take());
        if state.live() {
            let word = js_sys::Reflect::get(&event, &"data".into()).ok().and_then(|d| d.as_string()).unwrap_or_default();
            waiting.iter().for_each(|w| give_marks(w, &word));
        }
    }) as Box<dyn FnMut(_)>);
    window.add_event_listener_with_callback("compositionend", written.as_ref().unchecked_ref()).ok();
    written.forget();
}

/// A composition is ending and its word is about to be written: note the marks waiting for it.
fn note_marks(handles: impl Iterator<Item = EditorHandle>) {
    let waiting = handles.filter_map(|handle| {
        let state = handle.state();
        let marks = state.stored_marks.clone().filter(|_| state.selection.is_empty())?;
        let before = text_before_caret(&handle)?;
        Some(Waiting { handle, marks, doc: state.doc.clone(), at: state.selection.head(), before })
    });
    WAITING.with(|w| w.replace(waiting.collect()));
}

/// Put the marks that waited on the `word` written since, and take off any other it was
/// given by the text before it. Nothing if it went in as anything but itself at the caret
/// (the input method rewrote an earlier word).
fn give_marks(waited: &Waiting, word: &str) {
    let Waiting { handle, marks, doc, at, before } = waited;
    let length = word.chars().count();
    let state = handle.state();
    if length == 0
        || state.doc.same_ref(doc)
        || state.selection.head().0 != at.0 + length
        || text_before_caret(handle).as_deref() != Some(&format!("{before}{word}"))
    {
        return;
    }
    let (from, to) = (at.0, at.0 + length);
    let Ok(given) = state.doc.resolve(Pos(to)).map(|r| r.marks()) else { return };
    if given == *marks {
        return;
    }
    handle.update(|state| {
        let mut tr = state.tr();
        for mark in given.iter().filter(|m| !marks.contains(m)) {
            tr.remove_mark(from, to, mark.clone()).ok()?;
        }
        for mark in marks.iter().filter(|m| !given.contains(m)) {
            tr.add_mark(from, to, mark.clone()).ok()?;
        }
        Some(tr)
    });
}

/// A press anywhere: the word being composed is written first. The editor keeps the
/// keyboard (a toolbar button acts on it, a tap in the text goes on typing), except when
/// the press is in another pane, which is about to take it.
fn pressed(state: BookState, press: &web_sys::Event) {
    use wasm_bindgen::JsCast;
    if !COMPOSING.with(|c| c.get()) {
        return;
    }
    let pressed = press
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest("[data-pane]").ok().flatten())
        .and_then(|el| el.get_attribute("data-pane"));
    for pane in state.all_panes() {
        let here = pressed.as_ref().is_some_and(|id| *id == pane.id.to_string());
        let word = || end(pane, here || pressed.is_none());
        // In the word's own pane the author writes on; anywhere else they have left it.
        if here {
            word();
        } else {
            letting_go(word);
        }
    }
}

/// End the composition under way in `pane`'s editor, if there is one: its word is written
/// into the document the editor holds now. Another pane's, or another field's, goes on.
pub(super) fn end_in(pane: PaneState) {
    letting_go(|| end(pane, true));
}

fn end(pane: PaneState, keep_keyboard: bool) {
    // Only the web: nothing on the desktop tells the page of a composition.
    if cfg!(not(target_arch = "wasm32")) {
        pane.handle.get().finish_composition();
        return;
    }
    if !COMPOSING.with(|c| c.get()) || !engine_has_keyboard() {
        return;
    }
    // The browser ends a composition when its field loses the focus, and the engine lets
    // go only of the editor it is typing for: for any other pane's this does nothing.
    let handle = pane.handle.get();
    if keep_keyboard && handle.finish_composition() {
        COMPOSING.with(|c| c.set(false));
        return;
    }
    // To another pane, or a composition with no text yet, which the engine does not count.
    handle.blur();
    if engine_has_keyboard() {
        return;
    }
    COMPOSING.with(|c| c.set(false));
    if keep_keyboard {
        handle.focus();
    }
}

/// Whether the engine's one hidden field, which every editor of the page types through,
/// has the browser's focus.
fn engine_has_keyboard() -> bool {
    crate::platform::document()
        .and_then(|d| d.active_element())
        .is_some_and(|el| el.has_attribute("data-pm-capture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "old ", with the caret after it, `pressed` waiting, and `word` written as the engine
    /// writes a composed one: the caret set where it is first.
    fn composed(html: &str, pressed: &str, word: &str) -> EditorHandle {
        let handle = crate::rinch_backend::create_editor();
        handle.load_html(html);
        let end = rinch_editor_core::Selection::at_end(&handle.doc());
        handle.set_selection(end.clone());
        handle.command(pressed);
        note_marks(std::iter::once(handle.clone()));
        handle.set_selection(end);
        handle.insert_text(word);
        WAITING.with(|w| w.take()).iter().for_each(|w| give_marks(w, "new"));
        handle
    }

    fn html(handle: &EditorHandle) -> String {
        handle.command("selectAll");
        handle.selection_clipboard().map(|(html, _)| html).unwrap_or_default()
    }

    #[test]
    fn a_composed_word_takes_the_mark_pressed_before_it() {
        let on = html(&composed("<p>old</p>", "toggleBold", "new"));
        assert!(on.contains("old<strong>new</strong>"), "{on}");
        let off = html(&composed("<p><strong>old</strong></p>", "toggleBold", "new"));
        assert!(off.contains("<strong>old</strong>new"), "{off}");
    }

    #[test]
    fn a_mark_is_not_put_on_text_that_is_not_the_word() {
        let other = html(&composed("<p>old</p>", "toggleBold", "news"));
        assert!(!other.contains("strong"), "{other}");
    }

    #[test]
    fn a_page_does_not_start_with_the_last_ones_composition() {
        // Left behind by a page closed with a word half composed in its title field.
        COMPOSING.with(|c| c.set(true));
        watch(BookState::make("composing-tests", 0, true));
        assert!(!COMPOSING.with(|c| c.get()));
    }
}
