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
//! - **Only the index, only of that body's notes.** `reindex_body` writes nothing but
//!   `links`, and only on the live nodes the note editor writes (`native::edits_as_note`:
//!   no role, not included), in a change of its own (no relink: that would re-resolve
//!   every node against the server's copy). An edge the server's copy leaves unresolved
//!   keeps the id the stored index gives it (the device knew a node that has not arrived);
//!   the rest of the index is written.
//!   Where the index is already in step nothing is written, so the project moves only when
//!   a device's index was lost or is still on its way (the quiet period is longer than a
//!   device's save plus its push, so in the usual case the device's own index has arrived
//!   first; and a device keeps its save until its project is stored, making it again at
//!   the next open if it went: `local_project::keep_until_stored` in the client).
//! - **Nothing for prose.** The project is read first; unless a live note names the body,
//!   the body is not read and nothing is written.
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
//!   quiet moments cost no project read either while the project has not moved.
//! - **Restores too.** A checkpoint restore rewrites bodies but carries no `links`, so
//!   every body it rewrote is marked like a synced update (`checkpoint`).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// How many times the pass has read a project, and a body's text (for tests: a
    /// chapter's quiet moment reads no text and, once its project is known, no project).
    project_loads: Arc<AtomicU64>,
    body_reads: Arc<AtomicU64>,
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

    /// Projects read by the pass so far, in this process.
    pub fn project_loads(&self) -> u64 {
        self.project_loads.load(Ordering::Relaxed)
    }

    /// Body texts read by the pass so far, in this process.
    pub fn body_reads(&self) -> u64 {
        self.body_reads.load(Ordering::Relaxed)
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
/// not be done (an unreadable project, body or owner, a failed project write).
///
/// Cheapest first: a body known to be no note's costs nothing; otherwise the project is
/// read (under its lock) and, unless a live note names the body, that is all: the body is
/// not read and nothing is written. Only then is the text read and the index derived.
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

    let (st, book, doc) = (state.clone(), book_id.to_string(), doc_id.to_string());
    let step = tokio::task::spawn_blocking(move || step_blocking(&st, &book, &doc))
        .await
        .map_err(|e| format!("index worker failed: {e}"))?;
    // Read with the lock still held: no other write of the project can count in between.
    let writes = crate::sync::project_writes(&crate::projects::doc_id(book_id));
    drop(decision);

    let (bodies, written) = match step {
        Step::Unreadable(e) => return Err(e),
        Step::Done { bodies, outcome: Err(e) } => {
            // What was read still says which bodies are notes'.
            state.note_index.remember(book_id, writes, bodies);
            return Err(e);
        }
        Step::Done { bodies, outcome: Ok(written) } => (bodies, written),
    };
    state.note_index.remember(book_id, writes, bodies);
    let Some(notes) = written else {
        return Ok(Reindexed::Unchanged);
    };
    let project = crate::projects::doc_id(book_id);
    if let Some(target) = crate::mirror::target_of_doc(&project) {
        state.mirror.mark(book_id, &project, target);
    }
    Ok(Reindexed::Written(notes))
}

/// What [`step_blocking`] came to.
enum Step {
    /// The project could not be read.
    Unreadable(String),
    /// The project was read: its notes' body documents, and `Ok(Some(notes))` when the
    /// index of `notes` was written, `Ok(None)` when nothing was (no note's body, no text
    /// of this book's, or in step already).
    Done { bodies: BTreeSet<String>, outcome: Result<Option<Vec<String>>, String> },
}

/// The work of [`reindex`] past its lock: blocking, **the caller holds the project lock**.
fn step_blocking(state: &AppState, book_id: &str, doc_id: &str) -> Step {
    state.note_index.project_loads.fetch_add(1, Ordering::Relaxed);
    let mut project = match crate::projects::load_blocking(&state.crdt_dir, book_id) {
        Ok(Some((project, _))) => project,
        Ok(None) => return Step::Unreadable(format!("{}: no project document", crate::projects::doc_id(book_id))),
        Err(e) => return Step::Unreadable(e),
    };
    let bodies = plotweb_crdt::project::native::note_bodies(&project.tree());
    if !bodies.contains(doc_id) {
        // A chapter's prose (or a body no live note names): not read, nothing written.
        return Step::Done { bodies, outcome: Ok(None) };
    }
    state.note_index.body_reads.fetch_add(1, Ordering::Relaxed);
    let content = match crate::routes::read_canonical_body(state, book_id, doc_id) {
        crate::routes::BodyRead::Content(c) => c,
        // Another book's body, or none: nothing of this book's to derive from.
        crate::routes::BodyRead::Absent => return Step::Done { bodies, outcome: Ok(None) },
        crate::routes::BodyRead::Unreadable(e) => return Step::Done { bodies, outcome: Err(e) },
    };
    let mut notes = Vec::new();
    // A change of its own, not `native::apply`: its relink would re-resolve every node's
    // edges against this copy (`reindex_body`'s docs).
    let outcome = crate::projects::write_loaded_blocking(&state.crdt_dir, book_id, &mut project, |p| {
        notes = p.change(|p| plotweb_crdt::project::native::reindex_body(p, doc_id, &content))?;
        Ok(())
    });
    use crate::projects::Outcome;
    let outcome = match outcome {
        Outcome::Applied(true) => Ok(Some(notes)),
        Outcome::Applied(false) => Ok(None),
        Outcome::Refused(e) | Outcome::Conflict(e) | Outcome::Failed(e) => Err(e),
    };
    Step::Done { bodies, outcome }
}

/// Derive the index again for every body quiet for `quiet`. Returns how many project
/// writes that made. `quiet` is a parameter so a test can take everything at once.
pub async fn flush(state: &AppState, quiet: Duration) -> usize {
    let mut written = 0;
    for (book_id, doc_id) in state.note_index.take_due(quiet) {
        match reindex(state, &book_id, &doc_id).await {
            Ok(Reindexed::Written(notes)) => {
                written += 1;
                println!("[links] book {book_id}: {doc_id}: index derived again for {}", described(&notes));
            }
            Ok(Reindexed::Unchanged) => {}
            // Not queued again: the body's next update tries again, and a store that
            // cannot be read would otherwise be read every half second.
            Err(e) => eprintln!("[links] book {book_id}: {doc_id}: index not derived: {e}"),
        }
    }
    written
}

/// `notes` for a log line.
fn described(notes: &[String]) -> String {
    match notes {
        [] => "no note".to_string(),
        [one] => format!("note {one}"),
        many => format!("notes {}", many.join(", ")),
    }
}

/// The background pass. Quiet books cost nothing.
pub async fn run(state: AppState) {
    loop {
        tokio::time::sleep(TICK).await;
        flush(&state, QUIET).await;
    }
}
