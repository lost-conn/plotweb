//! How far each beta link reads: where that is kept, and what keeps it true.
//!
//! What a limit opens is [`plotweb_common::link_limit`]'s one rule. This module says which
//! limit a link has ([`of`], asked by `routes::beta::open_link` for every route a reader
//! has), changes it ([`Change`]) and keeps up what is stored of it ([`refresh`]).
//!
//! A limit is in two places: the count every build knows, `BetaLink.max_chapter_index` in
//! rhypedb, and, for one that stops at a chosen chapter or scene, a row in SQLite
//! (`migrations/010_beta_link_limits.sql`) naming it. **The count beside a row never opens
//! more than the row**, so a server rolled back to one that does not know the table shows
//! less, and so does this one when it cannot read it.
//!
//! | state | rhypedb count | row | the limit |
//! |---|---|---|---|
//! | none | absent | – | all |
//! | a count (every link from before) | `n` | – | the first `n + 1` of the top level, as ever |
//! | a node | the row's `count` | yes | the row's |
//! | being changed, or the change stopped halfway | the row's `count_was` | yes | the row's |
//! | the count was changed by a server that does not know the row | anything else, or absent | yes | the count's; the row is dropped |
//! | the row cannot be read | `n` | ? | the count's |
//!
//! **The node moves, goes, comes back**: nothing is written for a reader to be held to the
//! rule; [`refresh`] writes what the row remembers of the manuscript (the sections before
//! the node, its title) and the count, which a change of the manuscript can make too
//! large. It runs soon after every write of a book's structure and once at startup
//! ([`run`]), and whenever the author lists the links. While the node is gone nothing is
//! remembered anew, so whatever happens then, its return finds the limit as it was.
//!
//! **A pinned link** is held to its copy: the places, the count and what is remembered are
//! the copy's, and change only with the pin.
//!
//! **Order of writes** ([`Change`]): the count is lowered to the smaller of old and new,
//! then the row, then the new count. Stopped after any of them, or failing with the undoing
//! failing too, the link opens no more than the old limit or the new one does.
//!
//! **An older client** sends the count it was given with every save of its dialog
//! ([`Ask::of`]). That one is no change, nor is a larger one the link had before (a list
//! fetched before the manuscript or the limit changed): read as a new limit it would open
//! what the author closed. A smaller one, or one never given, is the author's, and replaces
//! the node; `null` is no limit, as it always was.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plotweb_common::link_limit::{self, Limit, Place, Stop, UpTo};
use plotweb_common::{LinkLimit, LinkPlace};
use sqlx::{Row as _, SqlitePool};

use crate::AppState;
use crate::beta_frozen::{LINK_WRITES, LinkRoot};
use crate::rhype::{Fields, RhypeObject, quote};

/// A manuscript, or a pin's copy of one, as limits are set and told on it.
#[derive(Debug, Clone, Default)]
pub struct Outline {
    pub places: Vec<Place>,
    /// By node id, those a reader sees and the ones excluded where they are known.
    pub titles: HashMap<String, String>,
}

impl Outline {
    fn title(&self, id: &str) -> String {
        let title = self.titles.get(id).map(String::as_str).unwrap_or_default();
        if title.trim().is_empty() { "Untitled".to_string() } else { title.to_string() }
    }

    /// The places the author may choose from.
    pub fn choices(&self) -> Vec<LinkPlace> {
        self.places
            .iter()
            .filter(|p| p.shown && p.depth > 0)
            .map(|p| LinkPlace { id: p.id.clone(), title: self.title(&p.id), depth: p.depth })
            .collect()
    }
}

/// A row of `beta_link_limits`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    node: String,
    title: String,
    before: Vec<String>,
    count: i64,
    count_was: Option<i64>,
    given: Vec<i64>,
}

impl Stored {
    fn new(outline: &Outline, node: &str) -> Option<Stored> {
        let before = link_limit::before(&outline.places, node)?;
        let mut stored = Stored {
            node: node.to_string(),
            title: outline.title(node),
            before,
            count: 0,
            count_was: None,
            given: Vec::new(),
        };
        stored.count = link_limit::count_within(&outline.places, &stored.limit());
        Some(stored)
    }

    fn limit(&self) -> Limit {
        Limit::UpTo(UpTo { node: self.node.clone(), before: self.before.clone() })
    }

    /// This row as `outline` has it now.
    fn on(&self, outline: &Outline) -> Stored {
        let mut now = match Stored::new(outline, &self.node) {
            Some(here) => here,
            None => Stored { count: link_limit::count_within(&outline.places, &self.limit()), ..self.clone() },
        };
        now.count_was = None;
        now.given = with(&self.given, [self.count, now.count]);
        now
    }

    /// Whether it says how far a link with `count` in rhypedb reads.
    fn stands(&self, count: Option<i64>) -> bool {
        count.is_some_and(|n| n == self.count || Some(n) == self.count_was)
    }
}

fn with(given: &[i64], more: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut all = given.to_vec();
    all.extend(more);
    all.sort_unstable();
    all.dedup();
    all
}

fn count_of(link: &RhypeObject) -> Option<i64> {
    link.i64("max_chapter_index")
}

fn first(count: Option<i64>) -> Limit {
    count.map_or(Limit::All, Limit::First)
}

fn row_of(row: &sqlx::sqlite::SqliteRow) -> Result<Stored, String> {
    let get = |e: sqlx::Error| e.to_string();
    let list = |json: String| serde_json::from_str::<serde_json::Value>(&json).map_err(|e| e.to_string());
    let before = list(row.try_get("before_ids").map_err(get)?)?;
    let given = list(row.try_get("given").map_err(get)?)?;
    Ok(Stored {
        node: row.try_get("node_id").map_err(get)?,
        title: row.try_get("title").map_err(get)?,
        before: serde_json::from_value(before).map_err(|e| e.to_string())?,
        count: row.try_get("count").map_err(get)?,
        count_was: row.try_get("count_was").map_err(get)?,
        given: serde_json::from_value(given).map_err(|e| e.to_string())?,
    })
}

async fn stored(db: &SqlitePool, link_id: &str) -> Result<Option<Stored>, String> {
    sqlx::query("SELECT * FROM beta_link_limits WHERE link_id = ?")
        .bind(link_id)
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?
        .as_ref()
        .map(row_of)
        .transpose()
}

async fn put(state: &AppState, book_id: &str, link_id: &str, row: &Stored) -> Result<(), String> {
    let json = |v: serde_json::Result<String>| v.map_err(|e| e.to_string());
    sqlx::query(
        "INSERT OR REPLACE INTO beta_link_limits \
         (link_id, book_id, node_id, title, before_ids, count, count_was, given) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(link_id)
    .bind(book_id)
    .bind(&row.node)
    .bind(&row.title)
    .bind(json(serde_json::to_string(&row.before))?)
    .bind(row.count)
    .bind(row.count_was)
    .bind(json(serde_json::to_string(&row.given))?)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    state.beta_limits.watch(book_id);
    Ok(())
}

/// Drop a link's row (another limit, or the link deleted).
pub async fn forget(db: &SqlitePool, link_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_link_limits WHERE link_id = ?").bind(link_id).execute(db).await.map(|_| ())
}

/// Drop the rows of every link of a deleted book.
pub async fn forget_book(db: &SqlitePool, book_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_link_limits WHERE book_id = ?").bind(book_id).execute(db).await.map(|_| ())
}

/// The count's write in rhypedb has landed.
async fn settle(state: &AppState, link_id: &str) {
    let done = sqlx::query("UPDATE beta_link_limits SET count_was = NULL WHERE link_id = ?")
        .bind(link_id)
        .execute(&state.db)
        .await;
    if let Err(e) = done {
        eprintln!("[beta] link {link_id}: its limit could not be settled: {e}");
    }
}

async fn put_count(state: &AppState, link_id: &str, count: Option<i64>) -> Result<(), String> {
    let fields = match count {
        Some(n) => Fields::new().int("max_chapter_index", n),
        None => Fields::new().null("max_chapter_index"),
    };
    state
        .rhype
        .exec(format!("BetaLink.filter(.uuid == {}).update({})", quote(link_id), fields.render()))
        .await
        .map_err(|e| e.to_string())
}

/// How far `link` reads.
pub async fn of(state: &AppState, link: &RhypeObject) -> Limit {
    let count = count_of(link);
    // With no count there is no row that stands.
    if count.is_none() {
        return Limit::All;
    }
    let link_id = link.str("uuid").unwrap_or_default();
    match stored(&state.db, link_id).await {
        Ok(row) => row.filter(|r| r.stands(count)).map_or(first(count), |r| r.limit()),
        Err(e) => {
            eprintln!("[beta] link {link_id}: its limit could not be read; going by its count: {e}");
            first(count)
        }
    }
}

/// A limited link's stop, for its author's card. `outline`: what it reads, `None` when that
/// cannot be told (its manuscript is in the trash, or could not be read).
pub async fn told(state: &AppState, link: &RhypeObject, outline: Option<&Outline>) -> Option<LinkLimit> {
    let count = count_of(link)?;
    let row = stored(&state.db, link.str("uuid").unwrap_or_default()).await.ok().flatten();
    let row = row.filter(|r| r.stands(Some(count)));
    let node = row.as_ref().map(|r| r.node.clone());
    let Some(outline) = outline else {
        return Some(LinkLimit { node, after: row.map(|r| r.title), gone: None });
    };
    let limit = row.as_ref().map_or(Limit::First(count), Stored::limit);
    let (after, gone) = match limit.reach(&outline.places).stop {
        // A pinned link's copy has no titles for what was excluded.
        Stop::After(id) => match (&row, outline.titles.contains_key(&id)) {
            (Some(row), false) => (Some(row.title.clone()), None),
            (None, false) => (None, None),
            _ => (Some(outline.title(&id)), None),
        },
        Stop::Gone(last) => (last.map(|id| outline.title(&id)), row.map(|r| r.title)),
        Stop::End | Stop::Nothing => (None, None),
    };
    Some(LinkLimit { node, after, gone })
}

/// What a request says of a link's limit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    Keep,
    All,
    First(i64),
    UpTo(String),
}

impl Ask {
    /// `node`, `count`: the request's; `has`: the link's count, and its row while it stands.
    fn of(node: Option<&str>, count: Option<Option<i64>>, has: Option<i64>, row: Option<&Stored>) -> Ask {
        if let Some(node) = node.map(str::trim).filter(|n| !n.is_empty()) {
            return if row.is_some_and(|r| r.node == node) { Ask::Keep } else { Ask::UpTo(node.to_string()) };
        }
        match count {
            None => Ask::Keep,
            Some(None) if has.is_none() => Ask::Keep,
            Some(None) => Ask::All,
            Some(n) if n == has => Ask::Keep,
            Some(Some(n)) => {
                let had = row.is_some_and(|r| r.given.contains(&n) && has.is_some_and(|has| n > has));
                if had { Ask::Keep } else { Ask::First(n) }
            }
        }
    }
}

/// Why a limit was not changed.
pub enum Refused {
    /// The chapter asked for is not in what the link reads.
    NotThere,
    Failed(String),
}

/// A change of a link's limit, made under [`LINK_WRITES`]: [`Change::begin`], then the
/// caller writes [`Change::count`] with the rest of the link's row in rhypedb, then
/// [`Change::settle`] or [`Change::undo`].
pub struct Change {
    book_id: String,
    link_id: String,
    old_count: Option<i64>,
    old_row: Option<Stored>,
    pub count: Option<i64>,
    row: Option<Stored>,
}

/// The one that opens less; `None` is no limit.
fn less(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl Change {
    /// What `node` and `count` of a request change of `link`, read on `outline` (what it
    /// will read once the request is done, asked for only if needed); `None` for nothing.
    /// `repinned`: the request changes which text the link reads. An outline of `None` (its
    /// manuscript is in the trash) leaves the limit as it is.
    pub async fn of_request(
        state: &AppState,
        link: &RhypeObject,
        node: Option<&str>,
        count: Option<Option<i64>>,
        repinned: bool,
        outline: impl AsyncFnOnce() -> Result<Option<Outline>, String>,
    ) -> Result<Option<Change>, Refused> {
        let link_id = link.string("uuid").unwrap_or_default();
        let old_count = count_of(link);
        let old_row = stored(&state.db, &link_id).await.map_err(Refused::Failed)?;
        let standing = old_row.as_ref().filter(|r| r.stands(old_count));
        let (count, row) = match (Ask::of(node, count, old_count, standing), standing) {
            (Ask::Keep, Some(row)) if repinned => {
                let Some(outline) = outline().await.map_err(Refused::Failed)? else { return Ok(None) };
                let row = row.on(&outline);
                (Some(row.count), Some(row))
            }
            (Ask::Keep, _) => return Ok(None),
            (Ask::All, _) => (None, None),
            (Ask::First(n), _) => (Some(n), None),
            (Ask::UpTo(node), standing) => {
                let outline = outline().await.map_err(Refused::Failed)?.ok_or(Refused::NotThere)?;
                let mut row = Stored::new(&outline, &node).ok_or(Refused::NotThere)?;
                let given = standing.map(|r| r.given.clone()).unwrap_or_default();
                row.given = with(&given, old_count.into_iter().chain([row.count]));
                (Some(row.count), Some(row))
            }
        };
        let book_id = link.string("book_id").unwrap_or_default();
        Ok(Some(Change { book_id, link_id, old_count, old_row, count, row }))
    }

    /// A new link's, before its row is made.
    pub fn of_new(book_id: &str, link_id: &str, outline: &Outline, node: &str) -> Result<Change, Refused> {
        let mut row = Stored::new(outline, node).ok_or(Refused::NotThere)?;
        row.given = vec![row.count];
        Ok(Change {
            book_id: book_id.to_string(),
            link_id: link_id.to_string(),
            // There is no count to lower yet.
            old_count: Some(row.count),
            old_row: None,
            count: Some(row.count),
            row: Some(row),
        })
    }

    pub async fn begin(&self, state: &AppState) -> Result<(), String> {
        let narrow = less(self.old_count, self.count);
        if narrow != self.old_count {
            put_count(state, &self.link_id, narrow).await?;
        }
        let written = match &self.row {
            Some(row) => {
                let row = Stored { count_was: narrow.filter(|n| *n != row.count), ..row.clone() };
                put(state, &self.book_id, &self.link_id, &row).await
            }
            None if self.old_row.is_some() => forget(&state.db, &self.link_id).await.map_err(|e| e.to_string()),
            None => Ok(()),
        };
        if written.is_err() {
            self.undo(state).await;
        }
        written
    }

    /// The caller's write of the count has landed.
    pub async fn settle(&self, state: &AppState) {
        if self.row.is_some() {
            settle(state, &self.link_id).await;
        }
    }

    /// Put back what was, as far as that goes: what fails leaves less open, never more. The
    /// row first, standing beside whichever count is there: it is the store the caller's
    /// write did not just fail in.
    pub async fn undo(&self, state: &AppState) {
        let back = async {
            match self.old_row.as_ref().filter(|r| r.stands(self.old_count)) {
                Some(row) => {
                    let row = Stored { count_was: self.count.filter(|n| *n != row.count), ..row.clone() };
                    put(state, &self.book_id, &self.link_id, &row).await?;
                }
                None => forget(&state.db, &self.link_id).await.map_err(|e| e.to_string())?,
            }
            put_count(state, &self.link_id, self.old_count).await?;
            settle(state, &self.link_id).await;
            Ok::<_, String>(())
        };
        if let Err(e) = back.await {
            eprintln!("[beta] link {}: its limit could not be put back: {e}", self.link_id);
        }
    }
}

/// Bring what is stored of the limits of `book_id`'s links up to the manuscript as it is.
pub async fn refresh(state: &AppState, book_id: &str) -> Result<(), String> {
    let ids = async || {
        sqlx::query_scalar::<_, String>("SELECT link_id FROM beta_link_limits WHERE book_id = ?")
            .bind(book_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| e.to_string())
    };
    if ids().await?.is_empty() {
        return Ok(());
    }
    let _writes = LINK_WRITES.lock().await;
    let mut outlines: HashMap<String, Outline> = HashMap::new();
    let mut failed = Ok(());
    for link_id in ids().await? {
        if let Err(e) = refresh_one(state, book_id, &link_id, &mut outlines).await {
            failed = Err(format!("link {link_id}: {e}"));
        }
    }
    failed
}

async fn refresh_one(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    outlines: &mut HashMap<String, Outline>,
) -> Result<(), String> {
    let Some(row) = stored(&state.db, link_id).await? else { return Ok(()) };
    let drop_row = async || forget(&state.db, link_id).await.map_err(|e| e.to_string());
    let link = state
        .rhype
        .find_one(format!("BetaLink.filter(.uuid == {}).limit(1)", quote(link_id)))
        .await
        .map_err(|e| e.to_string())?;
    let Some(link) = link else { return drop_row().await };
    let count = count_of(&link);
    if !row.stands(count) {
        println!("[beta] link {link_id}: its limit was changed by an older server; that one stands");
        return drop_row().await;
    }
    let pinned = link.string("pinned_commit").is_some_and(|p| !p.is_empty());
    let now = if pinned {
        Stored { count_was: None, ..row.clone() }
    } else {
        let field = link.string("manuscript_id").unwrap_or_default();
        let LinkRoot::Reads(root) = crate::beta_frozen::link_root(state, book_id, &field, false).await else {
            return Ok(());
        };
        if !outlines.contains_key(&root) {
            let which = crate::beta_frozen::link_manuscript(&root);
            let Some(outline) = crate::manuscript::outline(state, book_id, which).await? else { return Ok(()) };
            outlines.insert(root.clone(), outline);
        }
        row.on(&outlines[&root])
    };
    // The row first: while it is written the count beside it is either one it knows.
    if now != row {
        let half = Stored { count_was: count.filter(|n| *n != now.count), ..now.clone() };
        put(state, book_id, link_id, &half).await?;
    }
    if count != Some(now.count) {
        put_count(state, link_id, Some(now.count)).await?;
        settle(state, link_id).await;
    }
    Ok(())
}

/// The books with a row, each with its structure's writes when it was last kept up.
#[derive(Clone, Default)]
pub struct Watch(Arc<Mutex<HashMap<String, Option<u64>>>>);

impl Watch {
    fn watch(&self, book_id: &str) {
        let mut books = self.0.lock().unwrap_or_else(|e| e.into_inner());
        books.entry(book_id.to_string()).or_insert(None);
    }

    /// Those whose structure was written since, with its writes now.
    fn moved(&self) -> Vec<(String, u64)> {
        let books = self.0.lock().unwrap_or_else(|e| e.into_inner());
        books
            .iter()
            .map(|(book, at)| (book, at, writes(book)))
            .filter(|(_, at, now)| **at != Some(*now))
            .map(|(book, _, now)| (book.clone(), now))
            .collect()
    }

    fn kept_up(&self, book_id: String, at: u64) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(book_id, Some(at));
    }
}

fn writes(book_id: &str) -> u64 {
    let of = |kind: &str| crate::sync::doc_writes(&format!("{kind}:{book_id}"));
    of("project") + of("book")
}

const TICK: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(60);

/// The background pass: every book with a row at startup, then each soon after its
/// structure is written.
pub async fn run(state: AppState) {
    loop {
        let books = sqlx::query_scalar::<_, String>("SELECT DISTINCT book_id FROM beta_link_limits");
        match books.fetch_all(&state.db).await {
            Ok(books) => {
                books.iter().for_each(|b| state.beta_limits.watch(b));
                break;
            }
            Err(e) => eprintln!("[beta] the links with a limit could not be listed: {e}"),
        }
        tokio::time::sleep(RETRY).await;
    }
    let mut failed: HashMap<String, Instant> = HashMap::new();
    loop {
        for (book, at) in state.beta_limits.moved() {
            if failed.get(&book).is_some_and(|t| t.elapsed() < RETRY) {
                continue;
            }
            match refresh(&state, &book).await {
                Ok(()) => {
                    failed.remove(&book);
                    state.beta_limits.kept_up(book, at);
                }
                Err(e) => {
                    eprintln!("[beta] book {book}: its links' limits could not be kept up: {e}");
                    failed.insert(book, Instant::now());
                }
            }
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(count: i64, was: Option<i64>, given: &[i64]) -> Stored {
        Stored {
            node: "c".into(),
            title: "C".into(),
            before: Vec::new(),
            count,
            count_was: was,
            given: given.to_vec(),
        }
    }

    #[test]
    fn a_row_stands_beside_its_own_count_only() {
        assert!(row(2, None, &[]).stands(Some(2)));
        assert!(row(2, Some(5), &[]).stands(Some(5)), "while the count is being written");
        assert!(!row(2, None, &[2, 5]).stands(Some(5)), "an older server's");
        assert!(!row(2, None, &[]).stands(None), "an older server's");
    }

    #[test]
    fn what_an_older_client_sends_back_is_no_change() {
        let r = row(2, None, &[2, 5]);
        let ask = |count| Ask::of(None, count, Some(2), Some(&r));
        assert_eq!(ask(None), Ask::Keep);
        assert_eq!(ask(Some(Some(2))), Ask::Keep);
        assert_eq!(ask(Some(Some(5))), Ask::Keep, "given before the limit was changed");
        assert_eq!(ask(Some(Some(1))), Ask::First(1));
        assert_eq!(ask(Some(Some(7))), Ask::First(7));
        assert_eq!(ask(Some(None)), Ask::All);
        // A link with a count alone.
        assert_eq!(Ask::of(None, Some(Some(5)), Some(2), None), Ask::First(5));
        assert_eq!(Ask::of(None, Some(Some(2)), Some(2), None), Ask::Keep);
        // This client names the node, whatever count goes with it.
        assert_eq!(Ask::of(Some("c"), Some(Some(9)), Some(2), Some(&r)), Ask::Keep);
        assert_eq!(Ask::of(Some("d"), Some(Some(9)), Some(2), Some(&r)), Ask::UpTo("d".into()));
    }

    #[test]
    fn less_is_what_opens_less() {
        assert_eq!(less(None, Some(3)), Some(3));
        assert_eq!(less(Some(-1), Some(3)), Some(-1));
        assert_eq!(less(None, None), None);
    }
}
