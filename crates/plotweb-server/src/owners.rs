//! Which book owns each body document (phase P, P2 review).
//!
//! A chapter or note body (`chapter:{id}`, `note:{id}`, `node:{id}`) belongs to exactly
//! one book. Before this, membership was only "the book's structure names it", and a
//! structure document is client-written: a device could put another book's
//! `chapter:<id>` into its own `book:` (or `project:`) document, then read and write
//! that body through sync, read it through REST, export and beta, and have it archived
//! and **deleted** along with its own book. Body ids are not secret (beta URLs carry
//! them), so this was reachable.
//!
//! # The index
//!
//! One small record per body, in the canonical store beside the documents:
//! `_owners/{doc_id}` = `{"book": id, "since": stamp, "how": why}`. Keys under a
//! `_`-prefixed root are never doc ids, so no sync, sweep or backfill path touches them,
//! and the F6/deleted-book backups copy them with the store.
//!
//! Why the store rather than SQLite or rhypedb: every reader of a body (the REST and
//! beta body reads, word counts, timestamps, checkpoints) is a synchronous store read,
//! and the owner check has to sit in those same functions; the store is also where the
//! bodies live, so a restored or copied store carries its owners with it. Why not the
//! body's own manifest: a body is claimed *before* it exists (a device names a new
//! chapter, then pushes its first update), and a manifest is rewritten by every save
//! path, each of which would have to carry the field.
//!
//! # Claims
//!
//! The first claim wins, and a claim never moves a body from one existing book to
//! another (only [`backfill`] repairs a record naming a book that no longer exists).
//! Claims are made:
//!
//! - at boot, for every body every book's current structure names ([`backfill`]),
//!   books in creation order, so a body two books name today stays with the older one
//!   (logged, never fatal);
//! - after every server-side structure write of a book (the REST seams), for every body
//!   the book now names that nobody owns yet: what the server itself created;
//! - by sync membership: a body the book's structure names and nobody owns yet (a new
//!   chapter made on a device, pushed for the first time).
//!
//! A body owned by another book is treated as **not a member**: sync answers 404 (as for
//! any non-member), reads see no canonical copy, writes are refused, checkpoints skip
//! it, and a book delete neither archives nor deletes it.

use std::path::Path;
use std::sync::Mutex;

use crate::AppState;

/// Serializes read-then-write claims within the process (the store has no
/// compare-and-swap; the server is the only writer).
static CLAIMS: Mutex<()> = Mutex::new(());

/// The owner record's key for `doc_id`.
pub fn key(doc_id: &str) -> String {
    format!("_owners/{doc_id}")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    book: String,
    #[serde(default)]
    since: String,
    #[serde(default)]
    how: String,
}

/// The book that owns `doc_id`, if any book has claimed it. An unreadable record is an
/// error, never "unowned".
pub fn owner(crdt_dir: &Path, doc_id: &str) -> Result<Option<String>, String> {
    let k = key(doc_id);
    match crate::sync::store_get(crdt_dir, &k).map_err(|e| format!("{k}: {e}"))? {
        None => Ok(None),
        Some(bytes) => serde_json::from_slice::<Record>(&bytes)
            .map(|r| Some(r.book))
            .map_err(|e| format!("{k}: unreadable: {e}")),
    }
}

/// Whose `doc_id` is, as far as `book_id` is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ownership {
    /// `book_id`'s, or nobody's yet.
    Mine,
    /// A readable record names another book: not `book_id`'s, which reads it as absent.
    Foreign,
    /// The record (or the store) cannot be read. **Never absent**: a reader reports an
    /// unreadable body (an error, not `""`), and claims and writes are refused.
    Unreadable(String),
}

/// See [`Ownership`].
pub fn ownership(crdt_dir: &Path, doc_id: &str, book_id: &str) -> Ownership {
    match owner(crdt_dir, doc_id) {
        Ok(Some(owner)) if owner != book_id => Ownership::Foreign,
        Ok(_) => Ownership::Mine,
        Err(e) => {
            eprintln!("[owners] {doc_id}: {e}");
            Ownership::Unreadable(e)
        }
    }
}

fn put(crdt_dir: &Path, doc_id: &str, book_id: &str, how: &str) -> Result<(), String> {
    let record = Record {
        book: book_id.to_string(),
        since: crate::sync::now_stamp(),
        how: how.to_string(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| format!("encode: {e}"))?;
    crate::sync::store_put(crdt_dir, &key(doc_id), &bytes).map_err(|e| format!("{}: {e}", key(doc_id)))
}

/// Claim `doc_id` for `book_id` unless another book owns it. `Ok(true)`: `book_id` owns
/// it now (it already did, or this claim won).
pub fn claim(crdt_dir: &Path, doc_id: &str, book_id: &str, how: &str) -> Result<bool, String> {
    let _serial = CLAIMS.lock().unwrap_or_else(|e| e.into_inner());
    match owner(crdt_dir, doc_id)? {
        Some(owner) => Ok(owner == book_id),
        None => {
            put(crdt_dir, doc_id, book_id, how)?;
            Ok(true)
        }
    }
}

/// [`claim`] every body in `doc_ids` nobody owns yet, for a book whose structure the
/// server itself just wrote. Bodies other books own are left alone (silently: a
/// structure naming them is served without them). Errors are logged, not returned.
pub fn claim_named(crdt_dir: &Path, book_id: &str, doc_ids: impl IntoIterator<Item = String>) {
    for doc_id in doc_ids {
        if let Err(e) = claim(crdt_dir, &doc_id, book_id, "write") {
            eprintln!("[owners] {doc_id}: could not claim it for book {book_id}: {e}");
        }
    }
}

/// Drop the owner records of `doc_ids` that `book_id` owns (its delete). Records of
/// bodies other books own are untouched.
pub fn release(crdt_dir: &Path, book_id: &str, doc_ids: &[String]) -> Result<(), String> {
    let _serial = CLAIMS.lock().unwrap_or_else(|e| e.into_inner());
    for doc_id in doc_ids {
        if owner(crdt_dir, doc_id)?.as_deref() == Some(book_id) {
            crate::sync::store_delete(crdt_dir, &key(doc_id)).map_err(|e| format!("{}: {e}", key(doc_id)))?;
        }
    }
    Ok(())
}

/// The body documents a book's current structure names, from the store or (only while
/// git is live and the book has no canonical structure) git. Blocking-free async: the
/// store reads are small. A current project names its nodes' bodies, trashed included.
pub async fn named_bodies(state: &AppState, book_id: &str) -> Result<Vec<String>, String> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let from_store = tokio::task::spawn_blocking(move || -> Result<Option<Vec<String>>, String> {
        if crate::projects::has_project(&crdt_dir, &book) {
            return Ok(crate::projects::load_blocking(&crdt_dir, &book)?
                .map(|(project, _)| crate::projects::bodies(&project).into_keys().collect()));
        }
        let book_doc = format!("book:{book}");
        match crate::sync::canonical_snapshot(&crdt_dir, &book_doc).map_err(|e| format!("{book_doc}: {e}"))? {
            None => Ok(None),
            Some(bytes) => {
                let s = plotweb_crdt::materialize_book_structure(&bytes)
                    .map_err(|e| format!("{book_doc}: unreadable: {e}"))?;
                Ok(Some(structure_bodies(&s)))
            }
        }
    })
    .await
    .map_err(|e| format!("worker: {e}"))??;
    if let Some(docs) = from_store {
        return Ok(docs);
    }
    let Some(git) = state.live_git() else {
        return Ok(Vec::new());
    };
    let mut docs = Vec::new();
    if let Ok(chapters) = git.list_chapters(book_id).await {
        docs.extend(chapters.iter().map(|c| format!("chapter:{}", c.id)));
    }
    if let Ok((notes, _)) = git.list_notes(book_id).await {
        docs.extend(notes.iter().map(|n| format!("note:{}", n.id)));
    }
    Ok(docs)
}

/// The body documents a book-shaped structure names.
pub fn structure_bodies(s: &plotweb_crdt::BookStructure) -> Vec<String> {
    s.chapters
        .iter()
        .map(|(id, _)| format!("chapter:{id}"))
        .chain(s.note_titles.keys().map(|id| format!("note:{id}")))
        .collect()
}

/// Counts from [`backfill`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BackfillSummary {
    pub books: usize,
    pub claimed: usize,
    pub already: usize,
    /// Bodies named by more than one book: kept by the first owner.
    pub contested: usize,
    /// Records naming a book that no longer exists, handed to the book naming it now.
    pub reassigned: usize,
    /// Unreadable records rewritten for the one book naming the body.
    pub repaired: usize,
    pub errors: usize,
}

/// Claim every body each book's current structure names, books in creation order
/// (oldest first), at every boot before the server opens. Idempotent; never fails the
/// boot. A body two books name is logged and stays with its first owner. An unreadable
/// owner record is rewritten when exactly one existing book names the body, and left
/// (counted as an error, logged) when none or several do.
pub async fn backfill(state: &AppState) -> BackfillSummary {
    let mut s = BackfillSummary::default();
    let mut books: Vec<(String, String)> = state
        .rhype
        .find("Book")
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| Some((r.string("created_at").unwrap_or_default(), r.string("uuid")?)))
        .collect();
    // Oldest first; equal stamps (one-second resolution) keep the metadata store's own
    // order, which is the order the books were created in. A stable sort, on purpose.
    books.sort_by(|a, b| a.0.cmp(&b.0));
    let known: std::collections::HashSet<String> = books.iter().map(|(_, id)| id.clone()).collect();

    // What every book names, first: repairing an unreadable record needs to know every
    // book that names the body.
    let mut named: Vec<(String, Vec<String>)> = Vec::with_capacity(books.len());
    for (_, book_id) in &books {
        s.books += 1;
        match named_bodies(state, book_id).await {
            Ok(docs) => named.push((book_id.clone(), docs)),
            Err(e) => {
                s.errors += 1;
                eprintln!("[owners] book {book_id}: could not read what it names: {e}");
            }
        }
    }
    let mut namers: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (book, docs) in &named {
        for doc in docs {
            let list = namers.entry(doc.clone()).or_default();
            if !list.contains(book) {
                list.push(book.clone());
            }
        }
    }

    let crdt_dir = state.crdt_dir.clone();
    let one = tokio::task::spawn_blocking(move || {
        let mut s = BackfillSummary::default();
        let mut unreadable_seen = std::collections::HashSet::new();
        for (book, docs) in named {
            for doc_id in docs {
                let _serial = CLAIMS.lock().unwrap_or_else(|e| e.into_inner());
                match owner(&crdt_dir, &doc_id) {
                    Ok(Some(o)) if o == book => s.already += 1,
                    Ok(Some(o)) if known.contains(&o) => {
                        s.contested += 1;
                        eprintln!(
                            "[owners] {doc_id} is named by book {book} but owned by book {o}; \
                             keeping {o} (book {book} no longer reads, writes or deletes it)"
                        );
                    }
                    Ok(other) => {
                        if let Some(gone) = &other {
                            s.reassigned += 1;
                            eprintln!(
                                "[owners] {doc_id}: its owner {gone} no longer exists; now book {book}'s"
                            );
                        }
                        match put(&crdt_dir, &doc_id, &book, "backfill") {
                            Ok(()) => s.claimed += 1,
                            Err(e) => {
                                s.errors += 1;
                                eprintln!("[owners] {doc_id}: {e}");
                            }
                        }
                    }
                    Err(e) => {
                        if !unreadable_seen.insert(doc_id.clone()) {
                            continue;
                        }
                        let by = namers.get(&doc_id).cloned().unwrap_or_default();
                        if by.len() == 1 {
                            match put(&crdt_dir, &doc_id, &by[0], "repaired") {
                                Ok(()) => {
                                    s.repaired += 1;
                                    eprintln!(
                                        "[owners] {doc_id}: its owner record was unreadable ({e}); \
                                         rewritten for book {}, the only book naming it",
                                        by[0]
                                    );
                                }
                                Err(e2) => {
                                    s.errors += 1;
                                    eprintln!("[owners] {doc_id}: {e2}");
                                }
                            }
                        } else {
                            s.errors += 1;
                            eprintln!(
                                "[owners] {doc_id}: its owner record is unreadable ({e}) and {} \
                                 book(s) name it; left as it is (it stays unavailable until \
                                 someone decides)",
                                by.len()
                            );
                        }
                    }
                }
            }
        }
        s
    })
    .await;
    match one {
        Ok(one) => {
            s.claimed += one.claimed;
            s.already += one.already;
            s.contested += one.contested;
            s.reassigned += one.reassigned;
            s.repaired += one.repaired;
            s.errors += one.errors;
        }
        Err(e) => {
            s.errors += 1;
            eprintln!("[owners] backfill worker failed: {e}");
        }
    }
    println!(
        "[owners] boot: {} book(s): {} body owner(s) recorded now, {} already, {} named by two \
         books (kept by the first), {} reassigned from deleted books, {} unreadable record(s) \
         repaired, {} error(s)",
        s.books, s.claimed, s.already, s.contested, s.reassigned, s.repaired, s.errors
    );
    s
}
