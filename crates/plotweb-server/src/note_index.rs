//! A note's link index, derived again from its body on the server.
//!
//! A note's edges (`$`, `@`, `#`) are derived from its text, but the two live in
//! different documents: the text in the note's body document, saved on the device at
//! every keystroke and synced on its own, the index in the book's project, written by the
//! note's save (a short debounce, or leaving the note) and pushed with the project's next
//! sync. A reload, a closed tab or a killed app between the two keeps the text and loses
//! the index, and before this nothing derived it again until the note's next edit: the
//! chapter's "Notes here" strip, the note's rail and the timeline were wrong on every
//! device meanwhile.
//!
//! So the server, which receives every body, derives it too. A body update that moved a
//! body document marks it ([`NoteIndexQueue::mark`], from `routes::sync`); once that body
//! has been quiet for [`QUIET`], the background pass ([`run`]) reads its canonical text and
//! runs [`plotweb_crdt::project::native::reindex_body`] on the project, the very derivation
//! a device's save runs, so two writers that saw the same text write the same value and
//! their merge holds it. Rules:
//!
//! - **Only the index.** `reindex_body` writes nothing but `links`, and only on the live
//!   nodes the note editor writes (`native::edits_as_note`: no role, not included); a
//!   chapter's prose is never scanned. Where the index is already in step nothing is
//!   written, so the project moves only when a device's index was lost or is still on its
//!   way (the quiet period is longer than a device's save plus its push, so in the usual
//!   case the device's own index has arrived first).
//! - **Under the project lock**, through [`crate::projects::decide`] and
//!   [`crate::projects::edit_native`], like every other server write of the structure, and
//!   only for a book served from its project. The pass runs on its own task and never
//!   inside a sync request: marking takes no lock but the queue's own.
//! - **This book's bodies only.** The text is read as REST reads it
//!   (`routes::read_canonical_body`): a body another book owns reads as absent and is
//!   skipped, an unreadable owner record is an error (logged, and tried again at the
//!   body's next update), never a guess.
//! - **No checkpoint.** The index is not manuscript text; a checkpoint is owed (and was
//!   marked) for the body update itself.
//! - **Cheap for prose.** Which bodies are notes' is remembered per book with the
//!   project's write count it was read at (`sync::project_writes`), so a chapter body's
//!   quiet moments cost no project read while the project has not moved.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::AppState;

/// How long a body must be quiet before its notes' index is derived again. Longer than a
/// device's note save (0.8 s) plus its project push (1.5 s), so a device that keeps its
/// index usually delivers it first and the server finds nothing to write.
pub const QUIET: Duration = Duration::from_secs(5);
/// How often the background pass looks for quiet bodies.
const TICK: Duration = Duration::from_millis(500);

/// Body documents that moved, waiting to go quiet; and, per book, which bodies are notes'.
#[derive(Clone, Default)]
pub struct NoteIndexQueue {
    /// `(book id, body doc id)` → the last update.
    pending: Arc<StdMutex<HashMap<(String, String), Instant>>>,
    /// Book id → (the project's write count when read, its notes' body documents).
    note_bodies: Arc<StdMutex<HashMap<String, (u64, BTreeSet<String>)>>>,
}

impl NoteIndexQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Body document `doc_id` of `book_id` moved.
    pub fn mark(&self, book_id: &str, doc_id: &str) {
        self.pending
            .lock()
            .unwrap()
            .insert((book_id.to_string(), doc_id.to_string()), Instant::now());
    }

    pub fn len(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop everything held for `book_id` (the book is being deleted).
    pub fn forget(&self, book_id: &str) {
        self.pending.lock().unwrap().retain(|(book, _), _| book != book_id);
        self.note_bodies.lock().unwrap().remove(book_id);
    }

    fn take_due(&self, quiet: Duration) -> Vec<(String, String)> {
        let now = Instant::now();
        let mut pending = self.pending.lock().unwrap();
        let due: Vec<(String, String)> = pending
            .iter()
            .filter(|(_, last)| now.duration_since(**last) >= quiet)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &due {
            pending.remove(key);
        }
        due
    }

    /// Whether `doc_id` is known to be no note's body, as of the project's current write.
    fn known_not_a_note(&self, book_id: &str, doc_id: &str) -> bool {
        let writes = crate::sync::project_writes(&crate::projects::doc_id(book_id));
        self.note_bodies
            .lock()
            .unwrap()
            .get(book_id)
            .is_some_and(|(at, bodies)| *at == writes && !bodies.contains(doc_id))
    }

    fn remember(&self, book_id: &str, writes: u64, bodies: BTreeSet<String>) {
        self.note_bodies.lock().unwrap().insert(book_id.to_string(), (writes, bodies));
    }
}

/// What deriving one body's notes' index again came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Reindexed {
    /// The project was written: these notes' index had not been in step with the text.
    Written(Vec<String>),
    /// Nothing to write (in step, no note's body, not a project-backed book, no text).
    Unchanged,
}

/// Derive the index of `doc_id`'s notes from its canonical text, now. `Err` when it could
/// not be done (an unreadable body or owner, a failed project write).
pub async fn reindex(state: &AppState, book_id: &str, doc_id: &str) -> Result<Reindexed, String> {
    if !crate::sync::is_body_doc(doc_id) || !state.is_project_book(book_id) {
        return Ok(Reindexed::Unchanged);
    }
    if state.note_index.known_not_a_note(book_id, doc_id) {
        return Ok(Reindexed::Unchanged);
    }
    // Every write of a book's structure decides, and writes, under its project lock.
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        crate::projects::Mode::Project => {}
        crate::projects::Mode::Book => return Ok(Reindexed::Unchanged),
        crate::projects::Mode::Unavailable(e) => return Err(format!("cannot tell which structure is live: {e}")),
    }

    let content = {
        let (st, book, doc) = (state.clone(), book_id.to_string(), doc_id.to_string());
        match tokio::task::spawn_blocking(move || crate::routes::read_canonical_body(&st, &book, &doc)).await {
            Ok(crate::routes::BodyRead::Content(c)) => c,
            // Another book's body, or none: nothing of this book's to derive from.
            Ok(crate::routes::BodyRead::Absent) => return Ok(Reindexed::Unchanged),
            Ok(crate::routes::BodyRead::Unreadable(e)) => return Err(e),
            Err(e) => return Err(format!("read worker failed: {e}")),
        }
    };

    let found: Arc<StdMutex<(BTreeSet<String>, Vec<String>)>> = Arc::default();
    let out = found.clone();
    let doc = doc_id.to_string();
    let outcome = crate::projects::edit_native(state, book_id, move |p| {
        let bodies = plotweb_crdt::project::native::note_bodies(&p.tree());
        let notes = plotweb_crdt::project::native::reindex_body(p, &doc, &content)?;
        *out.lock().unwrap() = (bodies, notes);
        Ok(())
    })
    .await;
    // Read with the lock still held: no other write of the project can count in between.
    let writes = crate::sync::project_writes(&crate::projects::doc_id(book_id));
    let (bodies, notes) = std::mem::take(&mut *found.lock().unwrap());
    drop(decision);

    use crate::projects::Outcome;
    match outcome {
        Outcome::Applied(changed) => {
            state.note_index.remember(book_id, writes, bodies);
            if !changed {
                return Ok(Reindexed::Unchanged);
            }
            let project = crate::projects::doc_id(book_id);
            if let Some(target) = crate::mirror::target_of_doc(&project) {
                state.mirror.mark(book_id, &project, target);
            }
            Ok(Reindexed::Written(notes))
        }
        Outcome::Refused(e) | Outcome::Conflict(e) | Outcome::Failed(e) => Err(e),
    }
}

/// Derive the index again for every body quiet for `quiet`. Returns how many project
/// writes that made. `quiet` is a parameter so a test can take everything at once.
pub async fn flush(state: &AppState, quiet: Duration) -> usize {
    let mut written = 0;
    for (book_id, doc_id) in state.note_index.take_due(quiet) {
        match reindex(state, &book_id, &doc_id).await {
            Ok(Reindexed::Written(notes)) => {
                written += 1;
                println!(
                    "[links] book {book_id}: index of note(s) {} derived again from {doc_id}",
                    notes.join(", ")
                );
            }
            Ok(Reindexed::Unchanged) => {}
            // Not queued again: the body's next update tries again, and a store that
            // cannot be read would otherwise be read every half second.
            Err(e) => eprintln!("[links] book {book_id}: {doc_id}: index not derived: {e}"),
        }
    }
    written
}

/// The background pass. Quiet books cost nothing.
pub async fn run(state: AppState) {
    loop {
        tokio::time::sleep(TICK).await;
        flush(&state, QUIET).await;
    }
}
