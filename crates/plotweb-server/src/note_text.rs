//! The one way the server itself writes in a note that is already there: an edit asked for
//! by the author's agent (`crate::mcp`, `edit_note_text`).
//!
//! Everything else that changes a body's text is a device, by sync: a REST save of a text
//! that has a document is dropped for that reason (`routes::canonical_is_authoritative`),
//! and it must stay so, because a client that syncs a body and also saves it over REST
//! would write twice. An agent has no copy of its own to sync, so here the server makes the edit, on
//! the stored document and as one more change in its history
//! ([`plotweb_crdt::edit_note_text`]). Devices receive it like any other device's typing,
//! at their next exchange, and what they had not sent yet merges with it.
//!
//! The locks are those every body write that also reads the structure takes: the project's
//! (`projects::decide`) for the whole of it, so the note cannot become part of a manuscript
//! between the check and the write, then the body's own.

use plotweb_common::tree::{agent_may, AgentEdit};
use plotweb_crdt::project::native;
use plotweb_crdt::{NoteTextEdit, NoteTextRefusal};

use crate::projects::{Mode, Outcome};
use crate::ws::WsMessage;
use crate::AppState;

/// The most a note may hold once an agent has added to it, in characters.
pub const MAX_NOTE_CHARS: usize = 100_000;

/// What was written, said only once it is stored.
#[derive(Debug)]
pub struct Written {
    /// For a replacement: the paragraph it is in, as it reads now.
    pub paragraph: Option<String>,
}

const TRY_AGAIN: &str = "nothing was changed: this note could not be written just now; try again";

/// Make `edit` on `note_id` of `book_id`, for the agent whose token is called `by`. `Err`
/// is what to tell the agent; nothing was changed then.
///
/// Runs to its end even if the caller goes away meanwhile (an agent that hung up): the
/// locks are never let go with a write half made, nor a body left stored that its note
/// does not name.
pub async fn edit(state: &AppState, book_id: &str, note_id: &str, edit: NoteTextEdit, by: &str) -> Result<Written, String> {
    let (state, book, note, by) = (state.clone(), book_id.to_string(), note_id.to_string(), by.to_string());
    let work = tokio::spawn(async move {
        let (written, title, doc) = write(&state, &book, &note, edit).await?;
        // The note's links follow its text, as after a device's edit; now rather than once
        // the note is quiet, since nobody is typing on the agent's behalf.
        if let Err(e) = crate::note_index::reindex(&state, &book, &doc).await {
            eprintln!("[note-text] book {book}: {doc}: links not derived yet: {e}");
            state.note_index.mark(&book, &doc);
        }
        state.broadcaster.broadcast(
            &crate::ws::author_channel(&book),
            &WsMessage::NoteWrittenByAgent { note_id: note, title, by },
        );
        Ok(written)
    });
    work.await.unwrap_or_else(|e| {
        eprintln!("[note-text] book {book_id}: note {note_id}: the write failed: {e}");
        // It may have got as far as the store: not said to have changed nothing.
        Err("the write failed part way; read the note again before anything else".to_string())
    })
}

/// The write itself: the note's title and body document beside what was written.
async fn write(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    edit: NoteTextEdit,
) -> Result<(Written, String, String), String> {
    let failed = |e: String| {
        eprintln!("[note-text] book {book_id}: note {note_id}: {e}");
        TRY_AGAIN.to_string()
    };
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        Mode::Project => {}
        Mode::Book => {
            return Err("nothing was changed: the notes of this book cannot be edited here".to_string());
        }
        Mode::Unavailable(e) => return Err(failed(format!("cannot tell which structure is live: {e}"))),
    }

    // The rule, on the tree as it is now and stays until this is done.
    let (crdt_dir, book) = (state.crdt_dir.clone(), book_id.to_string());
    let project = match tokio::task::spawn_blocking(move || crate::projects::load_blocking(&crdt_dir, &book)).await {
        Ok(Ok(Some((project, _)))) => project,
        Ok(Ok(None)) => return Err(failed("no project document".into())),
        Ok(Err(e)) => return Err(failed(e)),
        Err(e) => return Err(failed(format!("read worker failed: {e}"))),
    };
    let tree = project.tree();
    agent_may(&tree, AgentEdit::WriteBody { node: note_id }).map_err(|refusal| refusal.to_string())?;
    let Some(record) = tree.record(note_id).filter(|_| native::is_note(&tree, note_id)) else {
        return Err("note not found".to_string());
    };
    let title = record.title.clone();
    let named = record.body.clone();
    // The name every writer gives a note's first body (`native::ensure_body`).
    let doc = named.clone().unwrap_or_else(|| format!("note:{note_id}"));

    match crate::owners::claim(&state.crdt_dir, &doc, book_id, "write") {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("[owners] {doc}: owned by another book; book {book_id}'s write refused");
            return Err("nothing was changed: this note's text belongs to another book".to_string());
        }
        Err(e) => return Err(failed(format!("{doc}: owner unreadable: {e}"))),
    }

    let edited = {
        let lock = state.doc_locks.for_doc(&doc);
        let _guard = lock.lock().await;
        let (crdt_dir, d) = (state.crdt_dir.clone(), doc.clone());
        tokio::task::spawn_blocking(move || crate::sync::edit_note_body(&crdt_dir, &d, &edit, MAX_NOTE_CHARS)).await
    };
    let edited = match edited {
        Ok(Ok(Ok(edited))) => edited,
        Ok(Ok(Err(refusal))) => {
            if let NoteTextRefusal::Failed(why) = &refusal {
                eprintln!("[note-text] book {book_id}: {doc}: {why}");
            }
            return Err(told(&refusal));
        }
        Ok(Err(crate::sync::SyncError::Damaged(why))) => {
            eprintln!("[note-text] book {book_id}: {why}");
            return Err("nothing was changed: this note's stored text could not be read".to_string());
        }
        Ok(Err(e)) => return Err(failed(format!("{doc}: {e}"))),
        Err(e) => return Err(failed(format!("{doc}: write worker failed: {e}"))),
    };

    if named.is_none() {
        let id = note_id.to_string();
        let outcome = crate::projects::edit_native(state, book_id, move |p| native::ensure_body(p, &id).map(|_| ())).await;
        if let Outcome::Refused(e) | Outcome::Conflict(e) | Outcome::Failed(e) = outcome {
            // Text no note names would be stored and never read. One that was there before
            // is not this write's to remove.
            if edited.created {
                crate::routes::discard_body(state, book_id, &doc, "[note-text]").await;
            }
            return Err(failed(format!("{doc} could not be named on its note: {e}")));
        }
    }
    crate::routes::sync::note_canonical_change(state, book_id, &doc);
    drop(decision);
    Ok((Written { paragraph: edited.paragraph }, title, doc))
}

/// A refusal as the agent reads it: that nothing changed, why, and what to do.
fn told(refusal: &NoteTextRefusal) -> String {
    let why = match refusal {
        NoteTextRefusal::NotFound => {
            "the quote is not in this note; copy it exactly from read_note, without the \"- \", \"# \" or \"> \" \
             that read_note puts before a list item, heading or quotation"
                .to_string()
        }
        NoteTextRefusal::Ambiguous(n) => {
            format!("the quote is in this note {n} times; quote more of the text around the one you mean")
        }
        NoteTextRefusal::AcrossParagraphs => {
            "the quote runs over more than one paragraph; quote from one paragraph, heading or list item at a time"
                .to_string()
        }
        NoteTextRefusal::WholeText => {
            "the quote is all the text the note has, and a note cannot be rewritten whole: its old text could \
             not be got back; replace a part of it, or append"
                .to_string()
        }
        NoteTextRefusal::AlreadyThere => {
            "the note already holds this text, so it was most likely written by an earlier call; read the note \
             again with read_note"
                .to_string()
        }
        NoteTextRefusal::Nothing => "there is no text to add, or the replacement is the same as the quote".to_string(),
        NoteTextRefusal::TooLong(max) => format!("the note would be longer than {max} characters"),
        NoteTextRefusal::Failed(_) => {
            "this note cannot take the edit; if it has a task list or an uneven table, use paragraphs or a plain \
             list instead"
                .to_string()
        }
    };
    format!("nothing was changed: {why}")
}
