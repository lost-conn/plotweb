//! Reports: problems and ideas users send to whoever runs this server, and who may read
//! them. (*Feedback*, everywhere else, is a comment on a manuscript.)
//!
//! A sender reads only their own ([`mine`]); there is no way to name another's. The whole
//! inbox is for the accounts listed in [`ENV`] and nobody else ([`InboxAccounts`]), through
//! the app (`routes::reports`) or an MCP token that is not limited to some books
//! (`crate::mcp`). Everyone else is answered as if the inbox did not exist.
//!
//! Stored in SQLite (`migrations/008_reports.sql`). A report's text is never logged.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use plotweb_common::client::ClientInfo;
use plotweb_common::reports::{
    InboxPage, InboxReport, MyReport, ReportKind, ReportStatus, SeenReport, MAX_REPORT_CHARS,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::rhype::quote;
use crate::AppState;

/// Who may read the inbox: account **ids**, comma- or space-separated, or `@/path` to a
/// file of them (read at every check). Unset, or a file that cannot be read: nobody.
pub const ENV: &str = "PLOTWEB_INBOX_ACCOUNTS";

/// How many reports one account may send in [`DAY`].
pub const DAILY_LIMIT: i64 = 20;
const DAY: chrono::Duration = chrono::Duration::days(1);

/// Most reports a sender's own list shows, newest first.
const MINE_MAX: i64 = 200;
/// Most reports in one page of the inbox.
pub const PAGE_MAX: i64 = 50;

const TIME_FMT: &str = "%Y-%m-%d %H:%M:%S";

// ── Who may read the inbox ──────────────────────────────────────────────────

/// The accounts [`ENV`] names, by id only. A username is never accepted: whoever holds the
/// name decides, so one nobody has registered yet (or a typing mistake) would hand the
/// inbox to whoever registers it. An id is made by the server and never given out twice.
#[derive(Clone, Default)]
pub struct InboxAccounts {
    spec: Arc<RwLock<String>>,
}

impl InboxAccounts {
    pub fn from_env() -> Self {
        let accounts = Self::default();
        accounts.set(&std::env::var(ENV).unwrap_or_default());
        accounts
    }

    /// As the variable would say it. Shared by every clone.
    pub fn set(&self, spec: &str) {
        *self.spec.write().unwrap_or_else(|e| e.into_inner()) = spec.to_string();
    }

    fn entries(&self) -> Vec<String> {
        let spec = self.spec.read().unwrap_or_else(|e| e.into_inner()).clone();
        let list = match spec.trim().trim_matches(['"', '\'']).strip_prefix('@') {
            // Anything wrong with the file lets nobody in.
            Some(path) => std::fs::read_to_string(path).unwrap_or_default(),
            None => spec,
        };
        list.split(|c: char| c == ',' || c.is_whitespace())
            .map(|e| e.trim_matches(['"', '\'']))
            .filter(|e| !e.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// Whether the account with this id may read the whole inbox.
    pub fn contains(&self, user_id: &str) -> bool {
        !user_id.is_empty() && self.entries().iter().any(|e| e == user_id)
    }
}

/// Say at boot which entries of [`ENV`] name an account.
pub async fn log_boot(state: &AppState) {
    let entries = state.inbox.entries();
    if entries.is_empty() {
        println!("[reports] nobody can read the reports inbox ({ENV} names no account)");
        return;
    }
    for entry in entries {
        println!("[reports] {}", describe(state, &entry).await);
    }
}

async fn describe(state: &AppState, entry: &str) -> String {
    let find = |field: &str| format!("User.filter(.{field} == {}).limit(1)", quote(entry));
    match state.rhype.find_one(find("uuid")).await {
        Ok(Some(user)) => {
            return format!(
                "{ENV}: {entry} is the account {:?}, which can read the reports inbox",
                user.string("username").unwrap_or_default()
            );
        }
        Ok(None) => {}
        Err(e) => return format!("{ENV}: {entry:?} could not be looked up: {e}"),
    }
    match state.rhype.find_one(find("username")).await {
        Ok(Some(user)) => format!(
            "{ENV}: {entry:?} is IGNORED: it is a username, and only account ids are accepted. \
             The account of that name was made {} and its id is {}: use that if it is the one you mean",
            user.string("created_at").unwrap_or_default(),
            user.string("uuid").unwrap_or_default(),
        ),
        _ => format!("{ENV}: {entry:?} is IGNORED: it is no account's id"),
    }
}

// ── Reports ─────────────────────────────────────────────────────────────────

/// Why a report or reply was not taken; each has a plain message for the user.
#[derive(Debug)]
pub enum Refused {
    Invalid(String),
    TooMany,
    NotFound,
    Store(sqlx::Error),
}

impl From<sqlx::Error> for Refused {
    fn from(e: sqlx::Error) -> Self {
        Self::Store(e)
    }
}

impl Refused {
    pub fn message(&self) -> String {
        match self {
            Self::Invalid(why) => why.clone(),
            Self::TooMany => format!("You've sent {DAILY_LIMIT} in the last day, which is the limit. Please try again tomorrow."),
            Self::NotFound => "not found".into(),
            Self::Store(_) => "could not be saved".into(),
        }
    }
}

fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

/// Plain text as it is kept: `\n` line ends, no other control characters but tab, trimmed.
pub(crate) fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn check_len(what: &str, text: &str) -> Result<(), Refused> {
    if text.chars().count() > MAX_REPORT_CHARS {
        return Err(Refused::Invalid(format!("{what} is too long (at most {MAX_REPORT_CHARS} characters).")));
    }
    Ok(())
}

/// Keep a report from `user_id`. The same text sent again within a day (an answer that
/// never arrived, a second press) is the report already kept.
pub async fn create(
    db: &SqlitePool,
    user_id: &str,
    kind: ReportKind,
    text: &str,
    client: &ClientInfo,
) -> Result<MyReport, Refused> {
    let text = clean(text);
    if text.is_empty() {
        return Err(Refused::Invalid("Write something first.".into()));
    }
    check_len("That", &text)?;
    let at = now();
    let since = (at - DAY).format(TIME_FMT).to_string();
    let at = at.format(TIME_FMT).to_string();

    let same = sqlx::query("SELECT * FROM reports WHERE user_id = ? AND created_at > ? AND kind = ? AND text = ? LIMIT 1")
        .bind(user_id)
        .bind(&since)
        .bind(kind.key())
        .bind(&text)
        .fetch_optional(db)
        .await?;
    if let Some(row) = same {
        return Ok(my_report(&row));
    }

    let (version, platform) = match kind {
        ReportKind::Bug => (client.version.clone(), client.platform.clone()),
        ReportKind::Idea => (None, None),
    };
    // Counted and written in one statement, so reports sent at once cannot pass the limit.
    let row = sqlx::query(
        "INSERT INTO reports (id, user_id, kind, text, status, client_version, platform, created_at, updated_at) \
         SELECT ?1, ?2, ?3, ?4, 'new', ?5, ?6, ?7, ?7 \
         WHERE (SELECT COUNT(*) FROM reports WHERE user_id = ?2 AND created_at > ?8) < ?9 \
         RETURNING *",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(kind.key())
    .bind(&text)
    .bind(version)
    .bind(platform)
    .bind(&at)
    .bind(&since)
    .bind(DAILY_LIMIT)
    .fetch_optional(db)
    .await?;
    row.as_ref().map(my_report).ok_or(Refused::TooMany)
}

/// `user_id`'s own reports, newest first.
pub async fn mine(db: &SqlitePool, user_id: &str) -> Result<Vec<MyReport>, sqlx::Error> {
    let rows = sqlx::query("SELECT * FROM reports WHERE user_id = ? ORDER BY created_at DESC, rowid DESC LIMIT ?")
        .bind(user_id)
        .bind(MINE_MAX)
        .fetch_all(db)
        .await?;
    Ok(rows.iter().map(my_report).collect())
}

/// The sender has been shown these. Only their own rows, and only as far as they saw.
pub async fn mark_seen(db: &SqlitePool, user_id: &str, seen: &[SeenReport]) -> Result<(), sqlx::Error> {
    for s in seen.iter().take(MINE_MAX as usize) {
        sqlx::query("UPDATE reports SET seen = MAX(seen, MIN(changes, ?)) WHERE id = ? AND user_id = ?")
            .bind(s.changes)
            .bind(&s.id)
            .bind(user_id)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// How many of `user_id`'s reports changed since they were last shown.
pub async fn changed_count(db: &SqlitePool, user_id: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM reports WHERE user_id = ? AND changes > seen")
        .bind(user_id)
        .fetch_one(db)
        .await
}

// The functions below read or change anybody's report: the caller has checked that the
// account is an inbox account.

/// How many reports in the inbox are still `new`.
pub async fn new_count(db: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM reports WHERE status = 'new'")
        .fetch_one(db)
        .await
}

/// One page of the inbox, newest first.
pub async fn inbox(
    state: &AppState,
    status: Option<ReportStatus>,
    kind: Option<ReportKind>,
    offset: i64,
    limit: i64,
) -> Result<InboxPage, sqlx::Error> {
    const MATCHING: &str = "FROM reports WHERE (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR kind = ?2)";
    let (status, kind) = (status.map(ReportStatus::key), kind.map(ReportKind::key));
    let total = sqlx::query_scalar(&format!("SELECT COUNT(*) {MATCHING}"))
        .bind(status)
        .bind(kind)
        .fetch_one(&state.db)
        .await?;
    let rows = sqlx::query(&format!(
        "SELECT * {MATCHING} ORDER BY created_at DESC, rowid DESC LIMIT ?3 OFFSET ?4"
    ))
    .bind(status)
    .bind(kind)
    .bind(limit.clamp(1, PAGE_MAX))
    .bind(offset.max(0))
    .fetch_all(&state.db)
    .await?;
    let mut names = HashMap::new();
    let mut reports = Vec::with_capacity(rows.len());
    for row in &rows {
        reports.push(inbox_report(state, row, &mut names).await);
    }
    Ok(InboxPage { reports, total })
}

/// One report of the inbox.
pub async fn read(state: &AppState, id: &str) -> Result<InboxReport, Refused> {
    let row = sqlx::query("SELECT * FROM reports WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(Refused::NotFound)?;
    Ok(inbox_report(state, &row, &mut HashMap::new()).await)
}

/// Set a report's status, its reply (replacing the one before; empty takes it back), or
/// both. Counts as a change the sender is shown only if something differs.
pub async fn update(
    state: &AppState,
    id: &str,
    status: Option<ReportStatus>,
    reply: Option<&str>,
) -> Result<InboxReport, Refused> {
    let reply = reply.map(clean);
    if status.is_none() && reply.is_none() {
        return Err(Refused::Invalid("Nothing to change: give a status, a reply or both.".into()));
    }
    if let Some(reply) = &reply {
        check_len("The reply", reply)?;
    }
    sqlx::query(
        "UPDATE reports SET \
            status = COALESCE(?2, status), \
            replied_at = CASE WHEN ?3 IS NULL OR NULLIF(?3, '') IS reply THEN replied_at \
                              WHEN ?3 = '' THEN NULL ELSE ?4 END, \
            reply = CASE WHEN ?3 IS NULL THEN reply ELSE NULLIF(?3, '') END, \
            updated_at = ?4, \
            changes = changes + 1 \
         WHERE id = ?1 AND ((?2 IS NOT NULL AND status <> ?2) \
                         OR (?3 IS NOT NULL AND NULLIF(?3, '') IS NOT reply))",
    )
    .bind(id)
    .bind(status.map(ReportStatus::key))
    .bind(reply)
    .bind(now().format(TIME_FMT).to_string())
    .execute(&state.db)
    .await?;
    read(state, id).await
}

// ── Rows ────────────────────────────────────────────────────────────────────

/// A kind or status a later build added reads as the plainest one, rather than failing.
fn kind_of(row: &SqliteRow) -> ReportKind {
    ReportKind::from_key(row.get("kind")).unwrap_or(ReportKind::Idea)
}

fn status_of(row: &SqliteRow) -> ReportStatus {
    ReportStatus::from_key(row.get("status")).unwrap_or(ReportStatus::New)
}

fn my_report(row: &SqliteRow) -> MyReport {
    let changes: i64 = row.get("changes");
    MyReport {
        id: row.get("id"),
        kind: kind_of(row),
        text: row.get("text"),
        status: status_of(row),
        reply: row.get("reply"),
        created_at: row.get("created_at"),
        changes,
        changed: changes > row.get::<i64, _>("seen"),
    }
}

/// `names`: usernames already looked up, by account id.
async fn inbox_report(
    state: &AppState,
    row: &SqliteRow,
    names: &mut HashMap<String, Option<String>>,
) -> InboxReport {
    let user_id: String = row.get("user_id");
    let sender = match names.get(&user_id) {
        Some(name) => name.clone(),
        None => {
            let name = state
                .rhype
                .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(&user_id)))
                .await
                .ok()
                .flatten()
                .and_then(|u| u.string("username"));
            names.insert(user_id, name.clone());
            name
        }
    };
    InboxReport {
        id: row.get("id"),
        kind: kind_of(row),
        text: row.get("text"),
        status: status_of(row),
        reply: row.get("reply"),
        replied_at: row.get("replied_at"),
        sender,
        client_version: row.get("client_version"),
        platform: row.get("platform"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_reads_the_inbox_unless_named_by_id() {
        let accounts = InboxAccounts::default();
        assert!(!accounts.contains("a-1"));
        assert!(!accounts.contains(""));
        for nobody in ["", "  ", "*", ",,", "@/no/such/file"] {
            accounts.set(nobody);
            assert!(!accounts.contains("a-1"), "{nobody:?}");
            assert!(!accounts.contains(""), "{nobody:?}");
        }
        for named in ["a-1", " b-2, a-1 ", "\"a-1\"", "b-2 a-1"] {
            accounts.set(named);
            assert!(accounts.contains("a-1"), "{named:?}");
            assert!(!accounts.contains("a-"), "{named:?}");
        }
    }

    #[test]
    fn a_file_is_read_at_every_check_and_lets_nobody_in_once_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox");
        let accounts = InboxAccounts::default();
        accounts.set(&format!("@{}", path.display()));
        assert!(!accounts.contains("a-1"));
        std::fs::write(&path, "a-1\n").unwrap();
        assert!(accounts.contains("a-1"));
        std::fs::write(&path, "").unwrap();
        assert!(!accounts.contains("a-1"));
        std::fs::remove_file(&path).unwrap();
        assert!(!accounts.contains("a-1"));
    }

    #[test]
    fn text_is_kept_plain() {
        assert_eq!(clean("  a\r\nb\u{0}\u{1b}[31m\tc \n"), "a\nb[31m\tc");
        assert_eq!(clean("<b>x</b>"), "<b>x</b>");
    }
}
