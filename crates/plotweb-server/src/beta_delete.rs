//! Deleting beta links, with everything that hangs off them.
//!
//! A link is a row in rhypedb. What readers left through it (feedback, replies, bookmarks),
//! its frozen copy and its download setting are kept apart, in three stores, and any of
//! them can fail. **The row goes first**: until it has gone nothing of the link is touched,
//! so a failure leaves it whole; once it has gone nothing can reach the rest, since every
//! reader's route starts from the row's token and the author's feedback list from the
//! book's rows. Emptying a link that is still open is the one thing that must not happen.
//!
//! What a later failure leaves behind has no row to be found by, so before the row goes a
//! note of the link (`_deleting/beta/{link_id}`, the book's id) is written to the canonical
//! store, and it is taken away last. Deleting the link again, deleting its book, or the next
//! start of the server finishes whatever a note names. A note whose link still has its row
//! deletes nothing.

use crate::AppState;
use crate::rhype::quote;

const NOTES: &str = "_deleting/beta/";

fn note_key(link_id: &str) -> String {
    format!("{NOTES}{link_id}")
}

/// Run one step on the canonical store off the async runtime.
async fn store<T: Send + 'static>(
    state: &AppState,
    step: impl FnOnce(&std::path::Path) -> Result<T, crate::sync::SyncError> + Send + 'static,
) -> Result<T, String> {
    let crdt_dir = state.crdt_dir.clone();
    tokio::task::spawn_blocking(move || step(&crdt_dir))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| e.to_string())
}

/// Delete link `link_id` of `book_id`, or finish deleting it. A link of another book, or
/// one that never was, is left alone. `Err`: it is either as it was, or gone with some of
/// what hung off it left to remove; asked again, this finishes.
pub async fn delete_link(state: &AppState, book_id: &str, link_id: &str) -> Result<(), String> {
    let _writes = crate::beta_frozen::LINK_WRITES.lock().await;
    delete_held(state, book_id, link_id).await
}

/// [`delete_link`], under [`crate::beta_frozen::LINK_WRITES`].
async fn delete_held(state: &AppState, book_id: &str, link_id: &str) -> Result<(), String> {
    let row = format!("BetaLink.filter(.uuid == {})", quote(link_id));
    let found = state.rhype.find_one(format!("{row}.limit(1)")).await.map_err(|e| e.to_string())?;
    let key = note_key(link_id);
    match found {
        Some(link) if link.str("book_id") != Some(book_id) => return Ok(()),
        Some(_) => {
            let (key, book) = (key.clone(), book_id.as_bytes().to_vec());
            store(state, move |dir| crate::sync::store_put(dir, &key, &book)).await?;
            state.rhype.exec(format!("{row}.delete()")).await.map_err(|e| e.to_string())?;
        }
        None => {
            let key = key.clone();
            let noted = store(state, move |dir| crate::sync::store_get(dir, &key)).await?;
            if noted.as_deref() != Some(book_id.as_bytes()) {
                return Ok(());
            }
        }
    }

    delete_feedback(state, &format!(".link_id == {}", quote(link_id))).await?;
    state
        .rhype
        .exec(format!("BetaBookmark.filter(.link_id == {}).delete()", quote(link_id)))
        .await
        .map_err(|e| e.to_string())?;
    crate::beta_downloads::forget(&state.db, link_id).await.map_err(|e| e.to_string())?;
    crate::beta_limits::forget(&state.db, link_id).await.map_err(|e| e.to_string())?;
    crate::beta_anchors::forget_link(&state.db, link_id).await.map_err(|e| e.to_string())?;
    crate::beta_frozen::drop_frozen(state, link_id).await?;
    store(state, move |dir| crate::sync::store_delete(dir, &key)).await
}

/// Delete the feedback `filter` names, each comment's replies before the comment they are
/// found by.
async fn delete_feedback(state: &AppState, filter: &str) -> Result<(), String> {
    let threads = format!("BetaFeedback.filter({filter})");
    for row in state.rhype.find(threads.clone()).await.map_err(|e| e.to_string())? {
        if let Some(id) = row.str("uuid") {
            state
                .rhype
                .exec(format!("BetaReply.filter(.feedback_id == {}).delete()", quote(id)))
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    state.rhype.exec(format!("{threads}.delete()")).await.map_err(|e| e.to_string())
}

/// Delete every beta link of a book, then the author's agent's review comments, which hang
/// off the book itself. The caller deletes the book's row only once this has succeeded, so
/// that a failure can be tried again.
pub async fn delete_for_book(state: &AppState, book_id: &str) -> Result<(), String> {
    let links = state
        .rhype
        .find(format!("BetaLink.filter(.book_id == {})", quote(book_id)))
        .await
        .map_err(|e| e.to_string())?;
    let mut ids: Vec<String> = links.iter().filter_map(|l| l.string("uuid")).collect();
    // And those an earlier attempt left unfinished.
    ids.extend(noted(state).await?.into_iter().filter(|(_, book)| book == book_id).map(|(link, _)| link));
    for id in ids {
        delete_link(state, book_id, &id).await.map_err(|e| format!("beta link {id}: {e}"))?;
    }
    crate::beta_downloads::forget_book(&state.db, book_id).await.map_err(|e| e.to_string())?;
    crate::beta_limits::forget_book(&state.db, book_id).await.map_err(|e| e.to_string())?;
    crate::beta_anchors::forget_book(&state.db, book_id).await.map_err(|e| e.to_string())?;
    delete_feedback(state, &format!(".book_id == {}", quote(book_id))).await
}

/// The links whose deletion was begun and not finished: `(link, book)`.
async fn noted(state: &AppState) -> Result<Vec<(String, String)>, String> {
    store(state, |dir| {
        let mut out = Vec::new();
        for key in crate::sync::store_list(dir, NOTES)? {
            if let Some(link) = key.strip_prefix(NOTES)
                && let Some(book) = crate::sync::store_get(dir, &key)?
            {
                out.push((link.to_string(), String::from_utf8_lossy(&book).into_owned()));
            }
        }
        Ok(out)
    })
    .await
}

/// At startup: finish what an earlier run began. A link that still has its row was never
/// deleted (the author was told so, or the server stopped before it): only its note goes.
pub async fn finish(state: &AppState) {
    let notes = match noted(state).await {
        Ok(notes) => notes,
        Err(e) => return eprintln!("[beta] unfinished link deletions could not be listed: {e}"),
    };
    for (link, book) in notes {
        let _writes = crate::beta_frozen::LINK_WRITES.lock().await;
        let alive = state.rhype.exists(format!("BetaLink.filter(.uuid == {}).limit(1)", quote(&link))).await;
        let done = match alive {
            Ok(true) => {
                let key = note_key(&link);
                store(state, move |dir| crate::sync::store_delete(dir, &key)).await
            }
            Ok(false) => delete_held(state, &book, &link).await,
            Err(e) => Err(e.to_string()),
        };
        match done {
            Ok(()) => println!("[beta] link {link}: its deletion is settled"),
            Err(e) => eprintln!("[beta] link {link}: its deletion could not be finished: {e}"),
        }
    }
}
