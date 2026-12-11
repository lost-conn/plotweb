//! What a beta reader sees (phase F, slice F4).
//!
//! A beta link is either **live** — it shows the book as it is now — or **pinned** —
//! it shows the book as it was when the author pinned it, so a reader halfway through
//! a draft is not shifted under their feet by edits.
//!
//! Before F4 both came from git: live links from the working tree (up to thirty
//! seconds behind a book someone is writing in), pinned links from the commit hash in
//! `BetaLink.pinned_commit`. Git is going away (F6), so:
//!
//! - **Live** links read the canonical store through the manuscript walk every reading
//!   surface shares (`crate::manuscript`, phase P, P5): the included sections in tree
//!   order, which for a flat book are exactly its chapters (`list_chapters_inner`).
//! - **Pinned** links read a **frozen copy**: the whole reader-facing book (title,
//!   description, typography, cover, every chapter's title, position and body) written
//!   once, when the pin is made, under `_frozen/beta/{link_id}` in the canonical store.
//!   It is a rendered copy, not a CRDT document, because nothing ever edits it.
//! - Links pinned before F4 hold a git commit and no frozen copy. [`run_boot`]
//!   converts each one from git once (idempotent, logged), keeping the commit hash in
//!   `pinned_commit` for reference; until it has, reads fall back to git at the commit.
//!
//! A new pin's `pinned_commit` is the SHA-256 of its frozen copy (40 hex characters,
//! the width of a commit hash), so the author's "Pinned: abc1234" badge keeps working
//! and still identifies the version.

use std::collections::BTreeMap;

use plotweb_common::{Chapter, FontSettings};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::AppState;

/// The format version written into every frozen copy.
const FROZEN_VERSION: u32 = 1;

/// Everything a beta reader is shown of a book.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderBook {
    #[serde(default)]
    pub version: u32,
    /// When the copy was frozen; empty for a live read.
    #[serde(default)]
    pub frozen_at: String,
    /// `"canonical"`, or `"git:<commit>"` for a copy converted from a pre-F4 pin.
    #[serde(default)]
    pub source: String,
    pub title: String,
    pub description: String,
    pub font_settings: Option<FontSettings>,
    pub cover_image: Option<String>,
    /// In reading order; `sort_order` is each chapter's position.
    pub chapters: Vec<Chapter>,
    /// What a reader's chapter limit counts a section as, where that is not its
    /// `sort_order` (phase P, P5: [`crate::manuscript::Part::limit`], for a section
    /// of a nested manuscript or one after an excluded chapter). Empty for a flat book
    /// and for every copy frozen before P5 (all flat).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limits: BTreeMap<String, i64>,
}

impl ReaderBook {
    /// What a reader's chapter limit counts `chapter` as.
    pub fn limit_of(&self, chapter: &Chapter) -> i64 {
        self.limits.get(&chapter.id).copied().unwrap_or(chapter.sort_order)
    }

    /// The chapters a reader limited to `max_chapter_index` may open, in order.
    pub fn accessible(&self, max_chapter_index: Option<i64>) -> Vec<&Chapter> {
        let mut chapters: Vec<&Chapter> = self
            .chapters
            .iter()
            .filter(|c| within(self.limit_of(c), max_chapter_index))
            .collect();
        chapters.sort_by_key(|c| c.sort_order);
        chapters
    }
}

/// Whether a section a reader's limit counts as `limit` is within `max_chapter_index`.
pub fn within(limit: i64, max_chapter_index: Option<i64>) -> bool {
    max_chapter_index.is_none_or(|max| limit <= max)
}

fn frozen_key(link_id: &str) -> String {
    format!("_frozen/beta/{link_id}")
}

/// The book as it is now, for a live link or a new pin: `Ok(None)` when there is no
/// such book, `Err` when a chapter cannot be read.
pub async fn live_book(state: &AppState, book_id: &str) -> Result<Option<ReaderBook>, String> {
    // A chapter that cannot be read fails the view (and refuses a pin) rather than
    // showing the reader, or freezing, a blank chapter (phase F, F6).
    let parts = crate::manuscript::parts(state, book_id).await?;
    let limits = parts
        .iter()
        .filter(|p| p.limit != p.chapter.sort_order)
        .map(|p| (p.chapter.id.clone(), p.limit))
        .collect();
    let chapters = parts.into_iter().map(|p| p.chapter).collect();
    Ok(live_book_with(state, book_id, chapters, limits).await)
}

async fn live_book_with(
    state: &AppState,
    book_id: &str,
    chapters: Vec<Chapter>,
    limits: BTreeMap<String, i64>,
) -> Option<ReaderBook> {
    let (title, description, font_settings, cover_image) =
        match crate::routes::cutover_structure(state, book_id).await {
            Some(s) => {
                let fonts = match serde_json::from_str(&s.font_settings_json) {
                    Ok(f) => Some(f),
                    Err(_) => match state.live_git() {
                        Some(git) => git.get_book(book_id).await.ok().and_then(|b| b.font_settings),
                        None => None,
                    },
                };
                (s.title, s.description, fonts, s.cover_ref)
            }
            None => {
                let b = state.live_git()?.get_book(book_id).await.ok()?;
                (b.title, b.description, b.font_settings, b.cover_image)
            }
        };
    Some(ReaderBook {
        version: FROZEN_VERSION,
        frozen_at: String::new(),
        source: "canonical".to_string(),
        title,
        description,
        font_settings,
        cover_image,
        chapters,
        limits,
    })
}

/// The book as git recorded it at `commit` — the conversion source for a pre-F4 pin.
pub async fn book_at_commit(state: &AppState, book_id: &str, commit: &str) -> Option<ReaderBook> {
    let book = state.books.get_book_at_commit(book_id, commit).await.ok()?;
    let chapters = state
        .books
        .list_chapters_at_commit(book_id, commit)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| Chapter {
            id: c.id,
            book_id: book_id.to_string(),
            title: c.title,
            content: c.content,
            sort_order: c.sort_order,
            word_count: c.word_count,
            created_at: c.created_at,
            updated_at: c.updated_at,
        })
        .collect();
    Some(ReaderBook {
        version: FROZEN_VERSION,
        frozen_at: String::new(),
        source: format!("git:{commit}"),
        title: book.title,
        description: book.description,
        font_settings: book.font_settings,
        cover_image: book.cover_image,
        chapters,
        limits: BTreeMap::new(),
    })
}

/// A link's frozen copy, if it has one.
pub async fn read_frozen(state: &AppState, link_id: &str) -> Option<ReaderBook> {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    let bytes = tokio::task::spawn_blocking(move || crate::sync::store_get(&crdt_dir, &key))
        .await
        .ok()?
        .inspect_err(|e| eprintln!("[beta] {link_id}: frozen copy unreadable: {e}"))
        .ok()??;
    serde_json::from_slice(&bytes)
        .inspect_err(|e| eprintln!("[beta] {link_id}: frozen copy undecodable: {e}"))
        .ok()
}

/// Freeze `book` as `link_id`'s pinned copy and return the value for `pinned_commit`:
/// the copy's SHA-256 (40 hex characters) — or, when `keep_commit` is given (a copy
/// converted from a git pin), that commit, so the badge the author knows stays put.
pub async fn write_frozen(
    state: &AppState,
    link_id: &str,
    mut book: ReaderBook,
    keep_commit: Option<&str>,
) -> Result<String, String> {
    book.version = FROZEN_VERSION;
    book.frozen_at = crate::sync::now_stamp();
    let bytes = serde_json::to_vec(&book).map_err(|e| format!("encode: {e}"))?;
    let marker = match keep_commit {
        Some(commit) => commit.to_string(),
        None => hex::encode(Sha256::digest(&bytes))[..40].to_string(),
    };
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    tokio::task::spawn_blocking(move || crate::sync::store_put(&crdt_dir, &key, &bytes))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| e.to_string())?;
    Ok(marker)
}

/// Drop a link's frozen copy (unpinned or deleted). Best-effort: a leftover copy is
/// only unreachable bytes.
pub async fn delete_frozen(state: &AppState, link_id: &str) {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    let id = link_id.to_string();
    match tokio::task::spawn_blocking(move || crate::sync::store_delete(&crdt_dir, &key)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("[beta] {id}: could not drop the frozen copy: {e}"),
        Err(e) => eprintln!("[beta] {id}: could not drop the frozen copy: {e}"),
    }
}

/// Pin a link to the book as it is now. Returns the `pinned_commit` value.
pub async fn pin_now(state: &AppState, book_id: &str, link_id: &str) -> Result<String, String> {
    let book = live_book(state, book_id)
        .await?
        .ok_or_else(|| "the book could not be read".to_string())?;
    write_frozen(state, link_id, book, None).await
}

/// Pin a link to an explicit git commit (the pre-F4 API, still accepted while git
/// exists). Returns the `pinned_commit` value: the commit itself.
pub async fn pin_commit(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    commit: &str,
) -> Result<String, String> {
    let book = book_at_commit(state, book_id, commit)
        .await
        .ok_or_else(|| format!("commit {commit} could not be read"))?;
    write_frozen(state, link_id, book, Some(commit)).await
}

/// What the reader behind a link is shown: the frozen copy for a pinned link (git at
/// the pinned commit until [`run_boot`] has converted it), the live book otherwise.
pub async fn reader_book(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    pinned: Option<&str>,
) -> Result<Option<ReaderBook>, String> {
    match pinned.filter(|p| !p.is_empty()) {
        None => live_book(state, book_id).await,
        Some(commit) => Ok(match read_frozen(state, link_id).await {
            Some(book) => Some(book),
            None => book_at_commit(state, book_id, commit).await,
        }),
    }
}

/// One chapter as the reader behind a link sees it, without reading every body for a
/// live link, with what a reader's chapter limit counts it as ([`within`]).
pub async fn reader_chapter(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    pinned: Option<&str>,
    chapter_id: &str,
) -> Result<Option<(Chapter, i64)>, String> {
    if pinned.is_none_or(|p| p.is_empty()) {
        // Its place (`sort_order`) is its place in the manuscript's reading order, as
        // in the live book; its limit, its top-level node's place in the chapter list.
        return Ok(crate::manuscript::part(state, book_id, chapter_id)
            .await?
            .map(|p| (p.chapter, p.limit)));
    }
    Ok(reader_book(state, book_id, link_id, pinned).await?.and_then(|b| {
        let limit = b.chapters.iter().find(|c| c.id == chapter_id).map(|c| b.limit_of(c))?;
        b.chapters.into_iter().find(|c| c.id == chapter_id).map(|c| (c, limit))
    }))
}

/// Counts from one conversion pass, for the boot log and tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConvertSummary {
    pub pinned: usize,
    pub converted: usize,
    pub already: usize,
    pub failed: usize,
}

/// Give every link pinned to a git commit a frozen copy of that commit. Links that
/// already have one are left alone, so this is safe to run on every boot.
pub async fn convert_git_pins(state: &AppState) -> ConvertSummary {
    let mut summary = ConvertSummary::default();
    let rows = state.rhype.find("BetaLink").await.unwrap_or_default();
    for row in rows {
        let Some(commit) = row.string("pinned_commit").filter(|c| !c.is_empty()) else {
            continue;
        };
        summary.pinned += 1;
        let link_id = row.string("uuid").unwrap_or_default();
        let book_id = row.string("book_id").unwrap_or_default();
        if read_frozen(state, &link_id).await.is_some() {
            summary.already += 1;
            continue;
        }
        match pin_commit(state, &book_id, &link_id, &commit).await {
            Ok(_) => {
                summary.converted += 1;
                println!("[beta] link {link_id}: froze pinned commit {commit}");
            }
            Err(e) => {
                summary.failed += 1;
                eprintln!("[beta] link {link_id} (book {book_id}): could not freeze its pin: {e}");
            }
        }
    }
    summary
}

/// The boot hook: convert pre-F4 pins in the background and log the result.
pub async fn run_boot(state: AppState) {
    let s = convert_git_pins(&state).await;
    println!(
        "[beta] {} pinned link(s): {} frozen now, {} already frozen, {} failed",
        s.pinned, s.converted, s.already, s.failed
    );
}
