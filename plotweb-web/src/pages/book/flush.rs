//! Save-on-leave for every prose surface in the book workspace.
//!
//! Both editors autosave on a debounce (3s for a chapter, 800ms for a note), so at any
//! moment up to that much typing is not settled: the note's title, colour and links are
//! not in the project yet, and the chapter's word count is behind. (The prose itself is in
//! its own document, edit by edit; see `crate::local_store`.) Whatever ends the
//! editing session — a sidebar entry, a back arrow, opening another document, signing
//! out — has to write that pending text out *before* it changes what the pane shows, because
//! both debounce callbacks check the pane and skip the save once it has moved on. Miss
//! one exit and the author loses their last few seconds of writing with no indication
//! that anything happened.
//!
//! PR #62 fixed this for the chapter editor with a `flush_editor_if_active` closure
//! called from each exit, and the note editor — added later, with its own timer and its
//! own dirty flag — was never added to it. The fix is the same one generalised: a single
//! flush that dispatches on what is shown, so an exit calls *one* thing and a new prose
//! surface is a new match arm here rather than a new call to add at every exit. That is
//! the property that keeps a third editor from regressing this the same way: exits no
//! longer name a specific editor.
//!
//! Since phase P, P10b (`docs/phase-p10-panes.md` §7.2) the page has panes, each with one
//! editor surface, and the same property is taken one step further: exits no longer name
//! a pane either. [`flush_surface`] writes one pane out and is what
//! [`super::surface::set_view`] runs before it changes what the pane shows, so an exit that
//! changes a view is flushed by changing it; [`flush_all`] writes every pane out, for the
//! exits that leave the page or act on the whole book (sign-out, back to the dashboard,
//! duplicate, a new manuscript, Find's walk). A debounced save carries the pane and node
//! it was started for and does nothing once that pane shows something else (the leave
//! wrote it).
//!
//! Every arm has the same four-step shape, and each step is load-bearing:
//!
//! 1. **Cancel the pending debounce timer** — it would otherwise fire against a pane
//!    that has already moved on and, worse, re-save stale model content to whatever
//!    document is open by then.
//! 2. **Only save if the model holds *this* document** (`loaded_*_id` == the pane's id).
//!    During the fetch window of a switch the model still holds the previous document;
//!    writing it under the new id is the document-crosstalk bug.
//! 3. **Only save if it was actually edited** (`*_dirty`). Saving a document that was
//!    merely opened rewrites it with whatever the editor was handed — which is exactly
//!    how a note lost a paragraph in production (see `state.rs`'s `chapter_dirty` docs):
//!    it was opened, showed a blank canonical copy of a diverged document, and the walk
//!    away wrote that blank over git.
//! 4. **Clear the dirty flag only once the write is actually issued** — never before.
//!    The old `save_note_content` cleared it at the top and *then* checked the pane, so
//!    a save that never happened still left the surface looking clean: the edit was
//!    unrecoverable even though a later exit would have flushed it.

use rinch_core::Signal;

use crate::store::AppStore;

use super::panes;
use super::stall;
use super::state::{BookState, PaneState};
use super::BookPane;

/// Decide whether `target` may be written from the shared editor model, and if so mark
/// the surface clean. Returns `true` exactly when the caller should go on to write.
///
/// Both arms share this because both need the identical two guards in the identical
/// order, and getting that order wrong is the whole bug: the old note path cleared
/// `dirty` *before* deciding, so a skipped write still marked the note clean and the
/// author's text became unrecoverable. Here `dirty` is cleared only on the `true` path —
/// a skip always leaves the edit pending so a later, better-placed flush can still save
/// it.
///
/// Kept signal-only (no editor handle, no network) so this — the part that regressed —
/// is unit-testable on the host target.
fn claim_write(loaded: Signal<Option<String>>, dirty: Signal<bool>, target: &str) -> bool {
    // The model is shared across documents of this kind. Mid-switch it still holds the
    // one we are leaving, so writing it under `target` would overwrite a different
    // document with this one's text.
    if loaded.get().as_deref() != Some(target) {
        return false;
    }
    // Never rewrite a document that was only looked at: that turns a failed or diverged
    // load into a destructive save (see the module header).
    if !dirty.get() {
        return false;
    }
    dirty.set(false);
    true
}

/// A chapter's title typed in its editor's title field and not written yet: its save
/// waits a second.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::pages::book) struct TitleEdit {
    /// The chapter it was typed for, whatever is open by the time it is written.
    pub chapter: String,
    pub title: String,
    /// The chapter's title when it was typed.
    pub over: Option<String>,
}

impl TitleEdit {
    /// The chapter was renamed elsewhere (its row, another device) since this was typed:
    /// that is the newer title, and this one is not written over it.
    fn overtaken(&self, now: Option<&str>) -> bool {
        now != self.over.as_deref()
    }

    /// Write it, unless it was overtaken: then the title the chapter has now.
    pub(in crate::pages::book) fn write(self, book_id: &str, store: AppStore) -> Result<(), String> {
        let now = crate::local_project::node_title(book_id, &self.chapter);
        if self.overtaken(now.as_deref()) {
            return Err(now.unwrap_or_default());
        }
        if crate::local_project::rename_chapter(book_id, &self.chapter, &self.title) {
            store.chapters.update(|chapters| {
                if let Some(c) = chapters.iter_mut().find(|c| c.id == self.chapter) {
                    c.title = self.title;
                }
            });
        }
        Ok(())
    }
}

/// Write the chapter title still waiting for its save in `pane`, if any: from its timer,
/// and from every exit. The title is in the project, not in the chapter's text, so it goes
/// on its own: whether the text was edited, loaded, or can be synced has no say in it.
pub(in crate::pages::book) fn flush_chapter_title(state: BookState, store: AppStore, pane: PaneState) {
    if let Some(h) = pane.title_timer.get() {
        rinch_core::clear_timeout(h);
        pane.title_timer.set(None);
    }
    let Some(edit) = pane.title_edit.get() else { return };
    pane.title_edit.set(None);
    let open = pane.view.get() == BookPane::Editor(edit.chapter.clone());
    if let Err(now) = edit.write(&state.bid_signal.get(), store)
        && open
    {
        pane.title.set(now);
    }
}

/// Write out `pane`'s pending debounced edit, whatever its surface shows (§7.2).
///
/// [`super::surface::set_view`] runs this before the pane's view changes, so an exit that
/// changes what a pane shows needs nothing more. Safe to call when nothing is pending or
/// no editor is open — it no-ops. The synopsis being typed in the pane's scene card is
/// written too.
pub(in crate::pages::book) fn flush_surface(state: BookState, store: AppStore, pane: PaneState) {
    let state = state.at(pane);
    // First: a word still being composed is an edit of what the pane shows now.
    super::composing::end_in(pane);
    super::scene_card::flush_synopsis(state, store);
    flush_chapter_title(state, store, pane);
    match pane.view.get() {
        BookPane::Editor(id) => flush_chapter(state, store, pane, id),
        BookPane::NoteEditor(id) => flush_note(state, pane, id),
        _ => {}
    }
}

/// Write out every pane's pending edits: the exits that leave the page, or act on the
/// book as a whole (a copy, a new manuscript, Find's walk), whatever pane they came from.
pub(in crate::pages::book) fn flush_all(state: BookState, store: AppStore) {
    for pane in state.all_panes() {
        flush_surface(state, store, pane);
    }
    crate::word_goals::fold();
}

/// The page is going away or out of sight (`pagehide`, or `visibilitychange` to hidden):
/// write what is waiting for the project now, while the page can still issue writes. Only
/// the structure's own writes (a chapter title, an open note's save, a synopsis being typed), and what was
/// typed in the last moments and is still on its way into its document's store; a chapter's save
/// on the debounce stays where it is. The note's save
/// is kept in `localStorage` in the same moment (`local_project::keep_until_stored`): an
/// IndexedDB write issued here does not survive the page going. Every pane's.
pub(in crate::pages::book) fn flush_on_hide(state: BookState, store: AppStore) {
    // A synopsis being typed is saved too; its field stays open for the author's return.
    for pane in state.all_panes() {
        // A word half composed as the author switches apps goes into its document too.
        super::composing::end_in(pane);
        super::scene_card::save_synopsis_now(state.at(pane), store);
        flush_chapter_title(state, store, pane);
        if let BookPane::NoteEditor(id) = pane.view.get() {
            flush_note(state, pane, id);
        }
    }
    crate::word_goals::fold();
    // Last, with everything above in the documents: the edits their store has not taken yet
    // (`crate::unstored`). An append issued as the page goes is lost with it too.
    crate::unstored::keep_now();
}

/// The scene half, also what the debounced save and Ctrl+S run — PR #62's `flush_editor_if_active`, plus the dirty guard that
/// `do_switch_chapter_inner` already applied to the very same save-on-leave write.
pub(in crate::pages::book) fn flush_chapter(state: BookState, store: AppStore, pane: PaneState, chapter_id: String) {
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
        pane.timer.set(None);
    }
    // Step 2.5, between "may this be written" and "write it": *can* it be written?
    // Sync alone carries the body, so with sync stalled this
    // would report a save that persisted nothing. Asked before `claim_write` so the
    // surface stays dirty — this is exactly the "a refused write never marks the
    // surface clean" rule the module header is about, applied to a new refusal.
    if stall::veto_if_stalled(pane.id, &pane.handle.get(), &state.bid_signal.get(), pane.save_status) {
        return;
    }
    if !claim_write(pane.loaded, pane.dirty, &chapter_id) {
        return;
    }
    // The debounced count may not have fired for the last few edits; the list must
    // not keep the pre-edit number after the author leaves.
    panes::chapters::record_chapter_word_count(
        store,
        &state.bid_signal.get(),
        &chapter_id,
        crate::pages::editor_utils::editor_word_count(&pane.handle.get()),
    );
    // Every edit is already in the body's own document on this device, which sync
    // carries: there is nothing else to send.
    pane.save_status.set("saved");
}

/// The title and colour a note save writes: each only if it is not what the note was
/// `saved` (or loaded) with.
fn heading_edits(
    saved: &(String, Option<String>),
    title: &str,
    color: Option<&str>,
) -> (Option<String>, Option<String>) {
    let changed = |now: Option<&str>, was: Option<&str>| now.filter(|n| was != Some(*n)).map(str::to_string);
    (changed(Some(title), Some(&saved.0)), changed(color, saved.1.as_deref()))
}

/// The note half — the arm that did not exist, and whose absence meant every exit
/// except the back arrow discarded the last ~800ms of a note.
///
/// This is also the body of the debounced save itself (`save_note_content` calls
/// straight through), so the timer path and the leave path cannot drift apart: there is
/// one place that decides whether a note may be written, and one place that clears
/// `note_dirty`.
pub(in crate::pages::book) fn flush_note(state: BookState, pane: PaneState, note_id: String) {
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
        pane.timer.set(None);
    }
    // The note half of the same veto — see `flush_chapter`. Its title and colour are not in
    // its text: they are written all the same, and so they are while the text is still on
    // its way (the view moved to the note before it arrived, P10c).
    if stall::veto_if_stalled(pane.id, &pane.handle.get(), &state.bid_signal.get(), pane.note_status)
        || pane.loaded.get().as_deref() != Some(note_id.as_str())
    {
        flush_heading(state, pane, &note_id);
        return;
    }
    if !claim_write(pane.loaded, pane.dirty, &note_id) {
        return;
    }
    let typed = pane.text_edited.get();
    pane.text_edited.set(false);
    let content =
        crate::pages::editor_utils::editor_content_json(&pane.handle.get()).unwrap_or_default();
    let bid = state.bid_signal.get();
    let title_val = pane.note_title.get();
    let color_val = pane.note_color.get();

    // The title and colour go into the book's structure, and only those the author changed
    // here: an unchanged field may be older than the note (`PaneState::note_heading_saved`).
    let heading_saved = pane.note_heading_saved.get();
    let (title_edit, color_edit) = heading_edits(&heading_saved, &title_val, color_val.as_deref());
    // What the note holds before this save, so a save made again later (below) writes
    // only what nobody has changed since.
    let before = crate::local_project::project_heads(&bid);
    let was = crate::local_project::note_was(&bid, &note_id);
    let meta = crate::local_project::note_meta(&bid, &note_id, title_edit.as_deref(), color_edit.as_deref());
    // And the link index derived from the body just serialized. It lives in the
    // project so the timeline can be drawn without opening every note, and it is refreshed
    // here because this device is the only one holding the new text until sync carries it.
    let links = crate::local_project::note_links(&bid, &note_id, &content);
    // These native writes (phase P, P7b) are the save; say only what they came to.
    use crate::local_project::NoteSave;
    let (heading_edited, indexed) = (title_edit.is_some() || color_edit.is_some(), links == NoteSave::Saved);
    match meta.and(links) {
        NoteSave::Saved => {
            // The project is stored a moment later, in several round trips: until it is,
            // the save is also kept in `localStorage`, written now, so a reload in between
            // makes it again (`local_project::keep_until_stored`).
            if let (Some(before), Some(was)) = (before, was) {
                crate::local_project::keep_until_stored(
                    &bid,
                    &note_id,
                    &before,
                    crate::local_project::QueuedNoteSave::new(title_edit, color_edit, was),
                );
            }
            pane.note_heading_saved.set((title_val, color_val));
            pane.note_status.set("saved");
        }
        // The project has not loaded here yet (`Structure::Waiting`, which lasts the
        // session): nothing failed and nothing could be written. The save is kept on
        // this device and made when the book is next opened with its project
        // (`local_project::queue_note_save`); the body itself is in its own document
        // already. No retry timer: this runs on every exit, leaving the book included,
        // and a timer would outlive the page whose signals it reads.
        NoteSave::Waiting => {
            // The project is not here, so what the note held is what this editor showed
            // (its index is not known: it is derived from the stored text when made).
            let (shown_title, shown_color) = heading_saved;
            let was = crate::local_project::Was::one(shown_title, shown_color, None);
            crate::local_project::queue_note_save(
                &bid,
                &note_id,
                crate::local_project::QueuedNoteSave::new(title_edit, color_edit, was),
            );
            pane.note_status.set("queued");
        }
        // Refused while the text is in its own document, where every key put it (a note in
        // the trash: §19.1 item 10). The text is not what could not be saved, so it holds no
        // pane open (`stage::stuck`); a changed title or colour stays pending, and is said.
        NoteSave::Refused if crate::local_store::surface_is_open(pane.id) => {
            pane.dirty.set(heading_edited || !indexed);
            pane.note_status.set(match (indexed, heading_edited) {
                (true, false) => "saved",
                (true, true) => "heading-refused",
                (false, _) => "error",
            });
        }
        // Refused, with no document behind the editor: nothing written; stays dirty for the
        // next save.
        NoteSave::Refused => {
            pane.dirty.set(true);
            pane.text_edited.set(typed);
            pane.note_status.set("error");
        }
        // The text could not be given its body name: it is kept as a rescued copy, not
        // in the note, and the editor is held read-only. Nothing more to save here.
        NoteSave::Stranded => {
            pane.note_status.set("stranded");
        }
    }
}

/// Write the title and colour typed for note `note_id`, its text not being writable now
/// (not here yet, or not in its document: [`flush_note`]). Nothing is said of the text: the
/// save line goes on saying what is wrong with it.
fn flush_heading(state: BookState, pane: PaneState, note_id: &str) {
    if !pane.heading_edited() {
        return;
    }
    let bid = state.bid_signal.get();
    let now = (pane.note_title.get(), pane.note_color.get());
    let saved = pane.note_heading_saved.get();
    let (title, color) = heading_edits(&saved, &now.0, now.1.as_deref());
    let before = crate::local_project::project_heads(&bid);
    let was = crate::local_project::note_was(&bid, note_id);
    use crate::local_project::{NoteSave, QueuedNoteSave};
    match crate::local_project::note_meta(&bid, note_id, title.as_deref(), color.as_deref()) {
        NoteSave::Saved => {
            if let (Some(before), Some(was)) = (before, was) {
                crate::local_project::keep_until_stored(&bid, note_id, &before, QueuedNoteSave::new(title, color, was));
            }
        }
        NoteSave::Waiting => {
            let was = crate::local_project::Was::one(saved.0, saved.1, None);
            crate::local_project::queue_note_save(&bid, note_id, QueuedNoteSave::new(title, color, was));
        }
        NoteSave::Refused | NoteSave::Stranded => return,
    }
    pane.note_heading_saved.set(now);
    // Pending for its heading alone, the pane has nothing left to write.
    if !pane.text_edited.get() {
        pane.dirty.set(false);
        if pane.note_status.get() == "unsaved" {
            pane.note_status.set("saved");
        }
    }
}

/// `claim_write` is the whole of the fix that can be tested without a browser: the two
/// guards, their order, and — the part that lost a writing session — the rule that a
/// refused write never marks the surface clean.
///
/// These run against the note signals by name, but `claim_write` is the same code the
/// chapter arm calls, so they pin the behaviour for every prose surface at once.
#[cfg(test)]
mod claim_write_tests {
    use super::{claim_write, heading_edits, TitleEdit};
    use rinch_core::Signal;

    /// A save writes a title or colour only if the author changed it here: the field may
    /// hold one older than the note's.
    #[test]
    fn an_unchanged_title_is_not_saved_back() {
        let saved = ("Cast".to_string(), Some("teal".to_string()));
        assert_eq!(heading_edits(&saved, "Cast", Some("teal")), (None, None));
        assert_eq!(heading_edits(&saved, "The crew", Some("teal")), (Some("The crew".into()), None));
        assert_eq!(heading_edits(&saved, "Cast", Some("red")), (None, Some("red".into())));
        assert_eq!(heading_edits(&("Cast".into(), None), "Cast", None), (None, None));
    }

    /// P7d review: the title waiting for its save goes to the chapter it was typed for,
    /// and never over a rename made since.
    #[test]
    fn a_waiting_title_gives_way_to_a_rename_made_since() {
        let edit = TitleEdit { chapter: "c".into(), title: "The Storm".into(), over: Some("Draft".into()) };
        assert!(!edit.overtaken(Some("Draft")));
        assert!(edit.overtaken(Some("Renamed on the phone")));
        assert!(edit.overtaken(None), "the chapter is gone");
    }

    fn open(id: &str, dirty: bool) -> (Signal<Option<String>>, Signal<bool>) {
        (Signal::new(Some(id.to_string())), Signal::new(dirty))
    }

    /// The ordinary case every exit depends on: the note the model holds was edited, so
    /// it is written and only then marked clean.
    #[test]
    fn an_edited_note_is_written_and_then_marked_clean() {
        let (loaded, dirty) = open("note-a", true);
        assert!(claim_write(loaded, dirty, "note-a"));
        assert!(!dirty.get(), "dirty is cleared once the write is committed to");
    }

    /// The regression. The old `save_note_content` cleared `note_dirty` at the top and
    /// *then* checked the pane, so leaving via the sidebar left the note clean with the
    /// edit never sent — and because it looked clean, no later flush could rescue it.
    /// A refused write must leave the edit pending.
    #[test]
    fn a_refused_write_leaves_the_edit_pending() {
        // Refused because the model holds a different note (mid-switch).
        let (loaded, dirty) = open("note-a", true);
        assert!(!claim_write(loaded, dirty, "note-b"));
        assert!(
            dirty.get(),
            "a skipped write must not mark the surface clean — that is how the edit \
             became unrecoverable"
        );

        // Still pending, so the correctly-targeted flush that follows saves it.
        assert!(claim_write(loaded, dirty, "note-a"));
    }

    /// The crosstalk guard: during the fetch window of a note switch the model still
    /// holds the outgoing note, and writing it under the incoming id would overwrite a
    /// note the author never touched.
    #[test]
    fn a_note_still_loading_is_never_written() {
        let loaded: Signal<Option<String>> = Signal::new(None);
        let dirty = Signal::new(true);
        assert!(!claim_write(loaded, dirty, "note-b"));
        assert!(dirty.get());
    }

    /// Opening a note and walking away must not rewrite it. This is the production
    /// note-loss guard documented on `state.rs`'s dirty flags: a blank canonical copy of
    /// a diverged document was written over git by a save-on-leave that never asked
    /// whether anything had been typed.
    #[test]
    fn a_note_merely_opened_is_never_written() {
        let (loaded, dirty) = open("note-a", false);
        assert!(!claim_write(loaded, dirty, "note-a"));
    }

    /// Flushing is idempotent, which is what lets exits layer safely — `open_chapter`
    /// flushes and then `do_switch_chapter` runs its own save-on-leave, and exactly one
    /// write goes out.
    #[test]
    fn a_second_flush_with_no_new_edits_writes_nothing() {
        let (loaded, dirty) = open("note-a", true);
        assert!(claim_write(loaded, dirty, "note-a"));
        assert!(
            !claim_write(loaded, dirty, "note-a"),
            "nothing was typed in between, so there is nothing to write"
        );
    }
}
