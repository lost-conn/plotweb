//! Where in its text the passage of a comment is: made when the comment is left, kept in
//! SQLite (`beta_feedback_anchors`), found again when the text is opened.
//!
//! The states a passage can be in, and what each shows, are
//! [`plotweb_common::feedback_place`]'s. What is this module's:
//!
//! - **A row** has the *spot* the reader selected (where, and in which text) and the *anchor*
//!   made from it in the chapter's document, each only if there was one. A row with neither
//!   says that a comment was looked at and matched no single place: it is not asked again.
//! - **Which document.** An anchor goes with the body it was made in ([`Made::doc`]) and that
//!   body's identity ([`identity`]: lineage *and* epoch, since a body rebuilt over a damaged
//!   one keeps its lineage). Of another, it is not looked for. A body no device has synced
//!   yet is claimed as it is, so that the first one to open it joins it, not replaces it.
//! - **A reader** is told places in the very text they are sent, never an anchor: from the
//!   spot while that text is the one it was selected in (a pinned copy always is), else from
//!   the anchor, if the text sent is the document's current one. Asked of one link only, so
//!   nobody else's comments can be in it.
//! - **The author** is sent the anchors, and the editor finds them itself in the text it has.
//! - **Nothing here fails a comment or a page.** What cannot be read is logged, the comment
//!   is there without its place, and one made then is looked at again at the next start.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use plotweb_common::feedback_place::{clear_match, settle, visible, FeedbackAnchor, FeedbackPlace, TextSpot};
use plotweb_common::{BetaFeedback, FeedbackPlaces};
use plotweb_crdt::feedback_anchor::{text_of, AnchoredBody};
use sqlx::SqlitePool;

use crate::rhype::quote;
use crate::routes::{body_target, BodyTarget};
use crate::AppState;

/// An anchor, and the document it is of.
#[derive(Debug, Clone)]
struct Made {
    anchor: FeedbackAnchor,
    doc: String,
    made_in: String,
}

/// Where a comment was left.
pub struct Left<'a> {
    pub feedback_id: &'a str,
    /// Empty for the author's agent's.
    pub link_id: &'a str,
    pub book_id: &'a str,
    pub section_id: &'a str,
    pub quote: &'a str,
    pub spot: Option<&'a TextSpot>,
}

/// Keep where comment `left` was made, and anchor it if its quote clearly matches the text as
/// it is now. The anchor, for the author.
pub async fn on_comment(state: &AppState, left: Left<'_>) -> Option<FeedbackAnchor> {
    if visible(left.quote).is_empty() {
        return None;
    }
    let of = [(left.quote.to_string(), left.spot.cloned())];
    let made = match anchors(state, left.book_id, left.section_id, of.into()).await {
        Ok(made) => made.and_then(|mut m| m.pop().flatten()),
        // No row: it is looked at again at the next start.
        Err(e) => {
            eprintln!("[beta] comment {}: no anchor: {e}", left.feedback_id);
            return None;
        }
    };
    // A spot that cannot be one is not kept: it comes from whoever holds the link.
    let len = visible(left.quote).chars().count();
    let spot = left.spot.filter(|s| s.end.checked_sub(s.start) == Some(len) && s.within.len() == 16);
    if (spot.is_some() || made.is_some())
        && let Err(e) = keep(&state.db, &left, spot, made.as_ref()).await
    {
        eprintln!("[beta] comment {}: where it is was not kept: {e}", left.feedback_id);
        return None;
    }
    made.map(|m| m.anchor)
}

/// The anchors of passages of one section, each a quote and where it was selected. `None`:
/// the section has no text.
async fn anchors(
    state: &AppState,
    book_id: &str,
    section_id: &str,
    of: Vec<(String, Option<TextSpot>)>,
) -> Result<Option<Vec<Option<Made>>>, String> {
    let doc = match body_target(state, book_id, section_id, format!("chapter:{section_id}")).await? {
        BodyTarget::Doc(doc) => doc,
        BodyTarget::NoBody => return Ok(None),
    };
    // The lock an adoption takes: see the claim below.
    let _lock = state.doc_locks.for_doc(&doc).lock_owned().await;
    blocking(state, move |dir| {
        let Some((body, made_in)) = open(dir, &doc)? else { return Ok(None) };
        let one = |(quote, spot): &(String, Option<TextSpot>)| {
            let (start, end) = clear_match(&body.model.text, quote, spot.as_ref())?;
            let anchor = body.anchor(start, end)?;
            Some(Made { anchor, doc: doc.clone(), made_in: made_in.clone() })
        };
        let made: Vec<_> = of.iter().map(one).collect();
        // One no device has synced yet (an import) would be replaced by the first to open it,
        // and the anchors are of this one.
        if made.iter().any(Option::is_some) {
            crate::sync::claim_as_is(dir, &doc).map_err(|e| e.to_string())?;
        }
        Ok(Some(made))
    })
    .await
}

async fn blocking<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let dir = state.crdt_dir.clone();
    tokio::task::spawn_blocking(move || work(&dir)).await.map_err(|e| format!("worker: {e}"))?
}

/// A stored body and which document it is. `None` when nothing is stored.
fn open(dir: &Path, doc: &str) -> Result<Option<(AnchoredBody, String)>, String> {
    // Before the bytes: one rebuilt in between is then taken for the older, and its anchors
    // are not used, rather than the other way about.
    let made_in = identity(dir, doc)?;
    let Some((bytes, _)) = crate::sync::canonical_body(dir, doc).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    Ok(Some((AnchoredBody::load(&bytes).map_err(|e| format!("{doc}: {e}"))?, made_in)))
}

/// Which document body `doc` is.
fn identity(dir: &Path, doc: &str) -> Result<String, String> {
    let manifest = crate::sync::doc_manifest(dir, doc).map_err(|e| e.to_string())?.unwrap_or_default();
    Ok(format!("{}#{}", manifest.lineage.unwrap_or_default(), manifest.epoch))
}

/// Whether an anchor made in document `made_in` is one of `now`. The oldest bodies have no
/// lineage until they are next saved, and are the same document after.
fn is_of(made_in: &str, now: &str) -> bool {
    made_in == now || (made_in.starts_with('#') && now.ends_with(made_in))
}

async fn keep(db: &SqlitePool, left: &Left<'_>, spot: Option<&TextSpot>, made: Option<&Made>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT OR IGNORE INTO beta_feedback_anchors (feedback_id, link_id, book_id, spot, anchor, doc, made_in)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(left.feedback_id)
    .bind(left.link_id)
    .bind(left.book_id)
    .bind(spot.and_then(|s| serde_json::to_string(s).ok()))
    .bind(made.and_then(|m| serde_json::to_string(&m.anchor).ok()))
    .bind(made.map_or("", |m| &m.doc))
    .bind(made.map_or("", |m| &m.made_in))
    .execute(db)
    .await
    .map(|_| ())
}

/// A row's `feedback_id`, `spot`, `anchor`, `doc` and `made_in`.
type Row = (String, Option<String>, Option<String>, String, String);

fn made(anchor: Option<&String>, doc: &str, made_in: &str) -> Option<Made> {
    let anchor = serde_json::from_str(anchor?).ok()?;
    Some(Made { anchor, doc: doc.to_string(), made_in: made_in.to_string() })
}

/// Give the author's list of `book_id` its anchors: those of documents that are still the
/// ones they were made in.
pub async fn attach(state: &AppState, book_id: &str, feedback: &mut [BetaFeedback]) {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT feedback_id, spot, anchor, doc, made_in FROM beta_feedback_anchors WHERE book_id = ? AND anchor IS NOT NULL",
    )
    .bind(book_id)
    .fetch_all(&state.db)
    .await
    .inspect_err(|e| eprintln!("[beta] book {book_id}: its comments' anchors: {e}"))
    .unwrap_or_default();
    let mut anchors: HashMap<String, Made> =
        rows.into_iter().filter_map(|(id, _, anchor, doc, made_in)| Some((id, made(anchor.as_ref(), &doc, &made_in)?))).collect();
    let docs: HashSet<String> = anchors.values().map(|m| m.doc.clone()).collect();
    let now = blocking(state, move |dir| {
        Ok(docs.into_iter().filter_map(|doc| Some((identity(dir, &doc).ok()?, doc))).map(|(id, doc)| (doc, id)).collect::<HashMap<_, _>>())
    })
    .await
    .unwrap_or_default();
    for fb in feedback {
        fb.anchor = anchors.remove(&fb.id).filter(|m| now.get(&m.doc).is_some_and(|now| is_of(&m.made_in, now))).map(|m| m.anchor);
    }
}

/// Where the comments made through `link_id` are in `sections` (id and content), as they are
/// about to be sent.
pub async fn on_page(state: &AppState, link_id: &str, sections: Vec<(String, String)>) -> FeedbackPlaces {
    if link_id.is_empty() {
        return FeedbackPlaces::new();
    }
    let rows: Vec<Row> =
        sqlx::query_as("SELECT feedback_id, spot, anchor, doc, made_in FROM beta_feedback_anchors WHERE link_id = ?")
            .bind(link_id)
            .fetch_all(&state.db)
            .await
            .inspect_err(|e| eprintln!("[beta] link {link_id}: where its comments are: {e}"))
            .unwrap_or_default();
    if rows.is_empty() {
        return FeedbackPlaces::new();
    }
    let mut rows: HashMap<String, Row> = rows.into_iter().map(|r| (r.0.clone(), r)).collect();
    let comments = state
        .rhype
        .find(format!("BetaFeedback.filter(.link_id == {})", quote(link_id)))
        .await
        .unwrap_or_default();
    let mut by_section: HashMap<String, Vec<(Row, String)>> = HashMap::new();
    for comment in comments.iter().filter(|c| !crate::routes::beta::row_is_agent(c)) {
        if let (Some(row), Some(section)) = (comment.str("uuid").and_then(|id| rows.remove(id)), comment.string("chapter_id")) {
            by_section.entry(section).or_default().push((row, comment.string("selected_text").unwrap_or_default()));
        }
    }
    blocking(state, move |dir| {
        let mut places = FeedbackPlaces::new();
        for (section, content) in &sections {
            if let Some(comments) = by_section.get(section) {
                in_section(dir, content, comments, &mut places);
            }
        }
        Ok(places)
    })
    .await
    .unwrap_or_default()
}

fn in_section(dir: &Path, content: &str, comments: &[(Row, String)], places: &mut FeedbackPlaces) {
    let Some(text) = text_of(content) else { return };
    let mut anchored: HashMap<String, Vec<(&str, &str, Made)>> = HashMap::new();
    for ((id, spot, anchor, doc, made_in), quote) in comments {
        let spot = spot.as_ref().and_then(|s| serde_json::from_str::<TextSpot>(s).ok());
        if let Some(spot) = spot.filter(|s| s.holds(&text, quote)) {
            places.insert(id.clone(), FeedbackPlace { spot, changed: false, leads: false });
        } else if let Some(made) = made(anchor.as_ref(), doc, made_in) {
            anchored.entry(doc.clone()).or_default().push((id, quote, made));
        }
    }
    for (doc, comments) in anchored {
        let (body, now) = match open(dir, &doc) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(e) => {
                eprintln!("[beta] where comments are in {doc}: {e}");
                continue;
            }
        };
        // A page of another text (a pinned copy, or a change that came just now).
        if body.model.text.fingerprint() != text.fingerprint() {
            continue;
        }
        let comments: Vec<_> = comments.into_iter().filter(|(_, _, m)| is_of(&m.made_in, &now)).collect();
        let ends = body.ends(&comments.iter().map(|(_, _, m)| &m.anchor).collect::<Vec<_>>());
        for ((id, quote, made), ends) in comments.iter().zip(ends) {
            let Some(ends) = ends else { continue };
            let at = settle(&text, quote, &made.anchor.beside, ends);
            let spot = TextSpot { start: at.start, end: at.end, within: text.fingerprint().to_string() };
            places.insert(id.to_string(), FeedbackPlace { spot, changed: at.changed, leads: at.leads });
        }
    }
}

/// Drop a deleted comment's row.
pub async fn forget(db: &SqlitePool, feedback_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_feedback_anchors WHERE feedback_id = ?").bind(feedback_id).execute(db).await.map(|_| ())
}

/// Drop the rows of a deleted link's comments.
pub async fn forget_link(db: &SqlitePool, link_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_feedback_anchors WHERE link_id = ?").bind(link_id).execute(db).await.map(|_| ())
}

/// Drop the rows of a deleted book's comments, the agent's too.
pub async fn forget_book(db: &SqlitePool, book_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_feedback_anchors WHERE book_id = ?").bind(book_id).execute(db).await.map(|_| ())
}

/// What [`catch_up`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CaughtUp {
    pub anchored: usize,
    /// Looked at, and their quote is not in the text exactly once.
    pub unclear: usize,
    /// Their text could not be read, or there is none: looked at again at the next start.
    pub waiting: usize,
    /// Rows whose comment is gone (deleted by a server from before this table).
    pub dropped: usize,
}

/// At startup, once: anchor the comments that were never looked at (from before anchors, or
/// left on an older server), where there is one possible match.
pub async fn run_boot(state: AppState) {
    match catch_up(&state).await {
        Ok(d) if d == CaughtUp::default() => {}
        Ok(d) => println!(
            "[beta] comments' places: {} anchored, {} without one place, {} left for later, {} dropped",
            d.anchored, d.unclear, d.waiting, d.dropped
        ),
        Err(e) => eprintln!("[beta] comments' places: {e}"),
    }
}

pub async fn catch_up(state: &AppState) -> Result<CaughtUp, String> {
    let mut done = CaughtUp::default();
    // The rows first: a comment left meanwhile is then in the second list.
    let kept: Vec<String> =
        sqlx::query_scalar("SELECT feedback_id FROM beta_feedback_anchors").fetch_all(&state.db).await.map_err(|e| e.to_string())?;
    let links = state.rhype.find("BetaLink").await.map_err(|e| e.to_string())?;
    let comments = state.rhype.find("BetaFeedback").await.map_err(|e| e.to_string())?;
    let all: HashSet<&str> = comments.iter().filter_map(|c| c.str("uuid")).collect();
    for id in kept.iter().filter(|id| !all.contains(id.as_str())) {
        forget(&state.db, id).await.map_err(|e| e.to_string())?;
        done.dropped += 1;
    }
    let kept: HashSet<&str> = kept.iter().map(String::as_str).collect();
    let books: HashMap<&str, &str> = links.iter().filter_map(|l| Some((l.str("uuid")?, l.str("book_id")?))).collect();

    // Section by section: each text is read once.
    let mut sections: HashMap<(&str, &str), Vec<_>> = HashMap::new();
    for comment in comments.iter().filter(|c| c.str("uuid").is_some_and(|id| !kept.contains(id))) {
        let link = comment.str("link_id").unwrap_or_default();
        let book = if link.is_empty() { comment.str("book_id") } else { books.get(link).copied() };
        if let (Some(book), Some(section)) = (book, comment.str("chapter_id"))
            && !visible(comment.str("selected_text").unwrap_or_default()).is_empty()
        {
            sections.entry((book, section)).or_default().push(comment);
        }
    }
    for ((book_id, section_id), comments) in sections {
        let quoted = |c: &crate::rhype::RhypeObject| c.string("selected_text").unwrap_or_default();
        let of = comments.iter().map(|c| (quoted(c), None)).collect();
        let made = match anchors(state, book_id, section_id, of).await {
            Ok(Some(made)) => made,
            Ok(None) => {
                done.waiting += comments.len();
                continue;
            }
            Err(e) => {
                eprintln!("[beta] comments' places in {section_id}: {e}");
                done.waiting += comments.len();
                continue;
            }
        };
        for (comment, made) in comments.iter().zip(made) {
            let feedback_id = comment.str("uuid").unwrap_or_default();
            let link_id = comment.str("link_id").unwrap_or_default();
            let left = Left { feedback_id, link_id, book_id, section_id, quote: "", spot: None };
            keep(&state.db, &left, None, made.as_ref()).await.map_err(|e| e.to_string())?;
            // Deleted while this ran: its row was dropped before it was made.
            let there = format!("BetaFeedback.filter(.uuid == {}).limit(1)", quote(feedback_id));
            if !state.rhype.exists(there).await.unwrap_or(true) {
                forget(&state.db, feedback_id).await.map_err(|e| e.to_string())?;
                continue;
            }
            if made.is_some() { done.anchored += 1 } else { done.unclear += 1 }
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::is_of;

    #[test]
    fn a_document_given_its_lineage_is_the_one_it_was() {
        for (made_in, now, same) in [
            ("a#0", "a#0", true),
            ("a#0", "a#1", false),
            ("a#0", "b#0", false),
            ("#0", "#0", true),
            ("#0", "a#0", true),
            ("#0", "a#10", false),
            ("a#0", "#0", false),
        ] {
            assert_eq!(is_of(made_in, now), same, "{made_in} {now}");
        }
    }
}
