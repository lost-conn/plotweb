//! Sessions are renewed as they are used, at most once a day each.
//!
//! tower-sessions writes a session, and sends its cookie, only when a request changed it,
//! and nothing changes one after the sign-in: "30 days of inactivity" would be 30 days in
//! all. Its `always_save` would renew on every request, a database write each, and by an
//! upsert: a request answered while the author signs out would put the session back.
//!
//! So [`renew`] runs between the session layer and the routes. What it needs is in the
//! session itself ([`Lease`], written at the sign-in), which the request has read already;
//! only a session last renewed over a day ago costs a write. That write is an `UPDATE` of
//! the row as it was read: a session signed out of, replaced at a sign-in, or renewed by
//! another request meanwhile matches nothing, so it is never made again and its cookie never
//! sent. It runs after the route, as late as it can.
//!
//! "Remember me" off: the browser's cookie has no date and must not get one, so only the
//! server's own record is kept going, for as long as that browser stays open and in use.

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tower_sessions::cookie::time::{Duration, OffsetDateTime};
use tower_sessions::cookie::{Cookie, SameSite};
use tower_sessions::session::{Id, Record};
use tower_sessions::Session;

/// How long a remembered session lasts without use.
pub const REMEMBERED: Duration = Duration::days(30);
/// How long the server keeps one that ends with the browser (tower-sessions' own default).
const UNTIL_CLOSED: Duration = Duration::weeks(2);
/// A session renewed less than this ago is left alone.
const EVERY: Duration = Duration::days(1);

/// Where the session's data holds its [`Lease`].
pub const LEASE_KEY: &str = "lease";

/// What a session says of its own time. Sessions from before this was written have none.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lease {
    /// Signed in with "Remember me": the cookie outlives the browser.
    pub remembered: bool,
    /// When it was last renewed (or signed in), in unix seconds.
    pub at: i64,
}

impl Lease {
    pub fn new(remembered: bool) -> Self {
        Lease { remembered, at: OffsetDateTime::now_utc().unix_timestamp() }
    }

    fn due(&self, now: OffsetDateTime) -> bool {
        now.unix_timestamp() - self.at >= EVERY.whole_seconds()
    }

    fn lasts(&self) -> Duration {
        if self.remembered { REMEMBERED } else { UNTIL_CLOSED }
    }
}

/// Around the routes, inside the session layer.
pub async fn renew(State(db): State<SqlitePool>, req: Request, next: Next) -> Response {
    // (Not for the page's own files, which read no session.)
    let api = req.uri().path().starts_with("/api/");
    let session = req.extensions().get::<Session>().filter(|_| api).cloned();
    let mut res = next.run(req).await;
    if let Some(session) = session
        && let Some(cookie) = renewed(&db, &session).await
        && let Ok(cookie) = HeaderValue::from_str(&cookie)
    {
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    res
}

/// Renew `session` if it is due. The cookie to send, if the browser's own has a date.
async fn renewed(db: &SqlitePool, session: &Session) -> Option<String> {
    // A request with no session, one the route ended, or one it changed (a sign-in), which
    // the session layer writes and sends itself.
    let id = session.id()?;
    if session.is_modified() {
        return None;
    }
    // Only a session somebody is signed in with.
    session.get::<String>(crate::auth::USER_ID_KEY).await.ok()??;
    let now = OffsetDateTime::now_utc();
    if let Some(lease) = session.get::<Lease>(LEASE_KEY).await.ok().flatten()
        && !lease.due(now)
    {
        return None;
    }
    let done = async {
        let Some(row) = Row::read(db, id, now).await? else { return Ok(None) };
        row.renew(db, now).await
    };
    match done.await {
        Ok(Some(lease)) => lease.remembered.then(|| cookie(id)),
        Ok(None) => None,
        Err(e) => {
            // The next request tries again.
            eprintln!("[session] could not be renewed: {e}");
            None
        }
    }
}

/// The cookie of a remembered session, as the session layer writes it at the sign-in.
fn cookie(id: Id) -> String {
    Cookie::build((crate::auth::SESSION_COOKIE, id.to_string()))
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(true)
        .path("/")
        .max_age(REMEMBERED)
        .build()
        .to_string()
}

/// A stored session, as `tower_sessions_sqlx_store::SqliteStore` keeps it.
struct Row {
    id: String,
    data: Vec<u8>,
    expiry_date: OffsetDateTime,
}

impl Row {
    async fn read(db: &SqlitePool, id: Id, now: OffsetDateTime) -> Result<Option<Row>, sqlx::Error> {
        let id = id.to_string();
        let row: Option<(Vec<u8>, OffsetDateTime)> =
            sqlx::query_as("SELECT data, expiry_date FROM tower_sessions WHERE id = ? AND expiry_date > ?")
                .bind(&id)
                .bind(now)
                .fetch_optional(db)
                .await?;
        Ok(row.map(|(data, expiry_date)| Row { id, data, expiry_date }))
    }

    /// Write it with a new lease, unless it is no longer as it was read: `None`.
    async fn renew(self, db: &SqlitePool, now: OffsetDateTime) -> anyhow::Result<Option<Lease>> {
        let mut record: Record = rmp_serde::from_slice(&self.data)?;
        let before = record.data.get(LEASE_KEY).and_then(|v| serde_json::from_value::<Lease>(v.clone()).ok());
        let remembered = match before {
            Some(lease) => lease.remembered,
            // From before leases. One that was to end with the browser never had more than
            // `UNTIL_CLOSED` to go; with less left than that it may be either, and is taken
            // for one: its record goes on, and its cookie keeps the date it has, if any.
            None => self.expiry_date - now > UNTIL_CLOSED,
        };
        let lease = Lease { remembered, at: now.unix_timestamp() };
        record.data.insert(LEASE_KEY.into(), serde_json::to_value(lease)?);
        // Never shorter than it was.
        record.expiry_date = self.expiry_date.max(now + lease.lasts());
        let done = sqlx::query("UPDATE tower_sessions SET data = ?, expiry_date = ? WHERE id = ? AND data = ?")
            .bind(rmp_serde::to_vec(&record)?)
            .bind(record.expiry_date)
            .bind(&self.id)
            .bind(&self.data)
            .execute(db)
            .await?;
        Ok((done.rows_affected() == 1).then_some(lease))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_sessions::SessionStore;
    use tower_sessions_sqlx_store::SqliteStore;

    async fn stored() -> (SqlitePool, SqliteStore, Record) {
        // One connection: each has a memory database of its own.
        let db = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        let store = SqliteStore::new(db.clone());
        store.migrate().await.unwrap();
        let mut record = Record {
            id: Id::default(),
            data: Default::default(),
            expiry_date: OffsetDateTime::now_utc() + Duration::days(20),
        };
        store.create(&mut record).await.unwrap();
        (db, store, record)
    }

    /// A sign-out, or another request's renewal, between the read and the write.
    #[tokio::test]
    async fn a_row_that_moved_on_since_it_was_read_is_left_alone() {
        let (db, store, record) = stored().await;
        let now = OffsetDateTime::now_utc();
        let first = Row::read(&db, record.id, now).await.unwrap().unwrap();
        let second = Row::read(&db, record.id, now).await.unwrap().unwrap();
        let third = Row::read(&db, record.id, now).await.unwrap().unwrap();
        assert!(first.renew(&db, now).await.unwrap().is_some_and(|l| l.remembered));
        assert!(second.renew(&db, now).await.unwrap().is_none(), "renewed once");
        store.delete(&record.id).await.unwrap();
        assert!(third.renew(&db, now).await.unwrap().is_none());
        assert!(store.load(&record.id).await.unwrap().is_none(), "a renewal never revives a session");
        assert!(Row::read(&db, record.id, now).await.unwrap().is_none());
    }
}
