//! Carry git's timestamps into the canonical store (phase F, F3).
//!
//! Every save now stamps `created_at` / `updated_at` into a document's manifest, but
//! documents that predate F3 have neither, and git is the only place their history is
//! recorded. This pass copies git's values into any manifest that lacks them, once,
//! while git still exists — after F6 there is nothing left to copy from.
//!
//! It never overwrites a timestamp the manifest already has: a stamp from a real save
//! is newer and truer than a file mtime. Reads fall back to git's value per field
//! until this has run, so its timing does not matter; it runs in the background at
//! boot and is idempotent, writing nothing on a second run.

use std::path::PathBuf;

use crate::AppState;

/// Counts from one pass, for the boot log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TimesSummary {
    pub books: usize,
    pub filled: usize,
    pub errors: usize,
}

/// Backfill every cut-over book's document timestamps from git.
pub async fn backfill_times(state: &AppState) -> TimesSummary {
    let mut summary = TimesSummary::default();
    let base = state.books.base_dir().clone();
    let mut book_ids: Vec<String> = std::fs::read_dir(&base)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("manuscript").join("book.json").is_file())
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    book_ids.sort();

    for book_id in book_ids {
        if !state.cutover.is_cut_over(&book_id) {
            continue;
        }
        summary.books += 1;
        let mut docs: Vec<(String, String, String)> = Vec::new();
        // A project-backed book's `book:` document is frozen (phase P, P2): nothing
        // writes it, its manifest included. Its project stamps its own times.
        if crate::projects::has_project(&state.crdt_dir, &book_id) {
            println!("[times] book:{book_id}: skipped, the book has a project document");
        } else if let Ok(book) = state.books.get_book(&book_id).await {
            docs.push((format!("book:{book_id}"), book.created_at, book.updated_at));
        }
        for ch in state.books.list_chapters(&book_id).await.unwrap_or_default() {
            docs.push((format!("chapter:{}", ch.id), ch.created_at, ch.updated_at));
        }
        if let Ok((notes, _)) = state.books.list_notes(&book_id).await {
            for n in notes {
                docs.push((format!("note:{}", n.id), n.created_at, n.updated_at));
            }
        }
        for (doc_id, created_at, updated_at) in docs {
            match fill(state, &doc_id, created_at, updated_at).await {
                Ok(true) => summary.filled += 1,
                Ok(false) => {}
                Err(e) => {
                    summary.errors += 1;
                    eprintln!("[times] {doc_id}: {e}");
                }
            }
        }
    }
    summary
}

/// Fill one document's missing timestamps, under its lock (a manifest write is the
/// same commit point a save uses).
async fn fill(
    state: &AppState,
    doc_id: &str,
    created_at: String,
    updated_at: String,
) -> Result<bool, String> {
    let lock = state.doc_locks.for_doc(doc_id);
    let _guard = lock.lock().await;
    let crdt_dir: PathBuf = state.crdt_dir.clone();
    let doc = doc_id.to_string();
    tokio::task::spawn_blocking(move || {
        crate::sync::backfill_doc_times(&crdt_dir, &doc, &created_at, &updated_at)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("worker failed: {e}"))?
}

/// The boot hook: run the pass once in the background and log what it did.
pub async fn run_boot(state: AppState) {
    let summary = backfill_times(&state).await;
    println!(
        "[times] {} cut-over book(s): filled timestamps on {} document(s), {} error(s)",
        summary.books, summary.filled, summary.errors
    );
}
