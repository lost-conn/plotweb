//! Which client is asking, and which devices each account syncs from (phase P, P0).
//!
//! Every request from a P0-or-later client carries `x-plotweb-client` (see
//! [`plotweb_common::client`]). [`track`] — a middleware over the whole `/api` router —
//! parses it once, leaves the result in the request's extensions for the handlers that
//! care (the sync gate, via the [`Client`] extractor), and records the device against
//! the signed-in account.
//!
//! # What is recorded
//!
//! - **A client that names its device**, on any session-authenticated request: one row
//!   per `(user, device)` with platform, version, schema, first and last seen.
//! - **An older client that names nothing** (every build before P0), but only on a
//!   **sync** request: one `legacy:<hash>` row per *session*, holding the user agent
//!   so the author can tell the rows apart. Sync is the one thing every older client
//!   does constantly on a cut-over book, and the one thing P4 will refuse it — so it
//!   is exactly the population that has to be visible. Other header-less requests are
//!   not evidence of an old client at all: a browser fetches `<img>` sources and opens
//!   WebSockets without any custom header, new client or old.
//! - Nothing else: no session (beta readers, the MCP agent's bearer token, curl) means
//!   no account to record against.
//!
//! The session is the best key an older client offers: a session cookie belongs to one
//! browser profile or one desktop install, which is also where that client's unsent
//! work lives. Only a hash of the session id is stored — the id itself is a credential.
//! When the same session later shows up *with* an identity (the tab was reloaded, the
//! app updated), its legacy row is retired: that device has updated.
//!
//! # Throttled
//!
//! A device is written at most once a minute ([`THROTTLE`]) unless what it reports
//! changes, so an editing session's stream of sync requests costs one SQLite write a
//! minute, not one per keystroke burst. The memory is in-process; a restart simply
//! writes each device once more.
//!
//! # Off the request path, and bounded
//!
//! The write runs in its own task: a busy or locked database delays the devices list,
//! never the request that was observed. A failed write keeps its throttle slot, so a
//! database in trouble is asked again a minute later rather than on every request. The
//! throttle's memory is capped ([`MAX_REMEMBERED`], oldest evicted first), and so is
//! each account's list ([`MAX_DEVICES_PER_USER`]): a new device past the cap replaces the
//! one seen longest ago. Nothing here ever rejects a request.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap};
use axum::middleware::Next;
use axum::response::Response;
use plotweb_common::client::{ClientInfo, CLIENT_HEADER, CLIENT_QUERY};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tower_sessions::Session;

use crate::AppState;

/// How often a device that reports nothing new is written.
pub const THROTTLE: Duration = Duration::from_secs(60);

/// Prefix of a legacy (header-less) client's device id.
pub const LEGACY_PREFIX: &str = "legacy:";

/// Longest user agent kept for a legacy row.
const MAX_USER_AGENT: usize = 200;

/// Above this many remembered devices the throttle forgets the ones it has not seen
/// for a full interval (they would be written on their next request anyway), and if
/// that frees nothing, the one it saw longest ago.
const MAX_REMEMBERED: usize = 10_000;

/// Most devices one account's list keeps. A new device past this replaces the one seen
/// longest ago (a long-dead browser profile, in practice); the request is served either
/// way.
pub const MAX_DEVICES_PER_USER: i64 = 50;

/// Longest the devices list waits for writes still in flight (see
/// [`DeviceTracker::settle`]).
const SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

/// The client's identity, from the header or (for a transport that cannot set one) the
/// [`CLIENT_QUERY`] parameter. Anything missing or unreadable is an unknown, schema-0
/// client; this never fails.
pub fn client_info(headers: &HeaderMap, query: Option<&str>) -> ClientInfo {
    if let Some(value) = headers.get(CLIENT_HEADER).and_then(|v| v.to_str().ok()) {
        return ClientInfo::parse(value);
    }
    if let Some(query) = query {
        for pair in query.split('&') {
            if let Some((key, value)) = pair.split_once('=')
                && key == CLIENT_QUERY
            {
                return ClientInfo::parse(&percent_decode(value));
            }
        }
    }
    ClientInfo::unknown()
}

/// Minimal `application/x-www-form-urlencoded` decoding (`+` and `%XX`). Invalid
/// escapes are kept as written; the parser that follows drops whatever it cannot read.
fn percent_decode(value: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push(hi << 4 | lo);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The asking client, for handlers. Reads what [`track`] parsed, or parses the request
/// itself when the middleware is not in front of it. Infallible.
pub struct Client(pub ClientInfo);

impl<S: Send + Sync> FromRequestParts<S> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let info = parts
            .extensions
            .get::<ClientInfo>()
            .cloned()
            .unwrap_or_else(|| client_info(&parts.headers, parts.uri.query()));
        Ok(Client(info))
    }
}

/// A stable, non-reversible key for a session: the first 16 hex digits of the SHA-256
/// of its id. `None` for a request without a session.
pub fn session_key(session: &Session) -> Option<String> {
    let id = session.id()?;
    let digest = Sha256::digest(id.to_string().as_bytes());
    Some(hex::encode(&digest[..8]))
}

/// The device id of an older client's row for this session.
pub fn legacy_device_id(session_key: &str) -> String {
    format!("{LEGACY_PREFIX}{session_key}")
}

/// Whether `path` is a sync endpoint (`/api/sync/…` or `/api/books/{id}/sync/…`).
pub fn is_sync_path(path: &str) -> bool {
    if path.starts_with("/api/sync/") || path == "/api/sync" {
        return true;
    }
    let mut parts = path.split('/');
    // "", "api", "books", "{id}", "sync", …
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(""), Some("api"), Some("books"), Some(_), Some("sync"))
    )
}

/// A rough platform for an older client, from its user agent. Desktop builds before P0
/// make their requests through `ureq`, browsers all say `Mozilla`.
fn legacy_platform(user_agent: Option<&str>) -> &'static str {
    match user_agent {
        Some(ua) if ua.starts_with("ureq") => "desktop",
        Some(ua) if ua.contains("Mozilla") => "web",
        _ => "unknown",
    }
}

/// One observation of a client, as the middleware saw it.
pub struct Observation<'a> {
    pub user_id: &'a str,
    pub info: &'a ClientInfo,
    /// [`session_key`] of the request's session.
    pub session_key: Option<String>,
    pub user_agent: Option<&'a str>,
    /// Whether the request was a sync request (only those record a legacy client).
    pub is_sync: bool,
}

struct Seen {
    at: Instant,
    /// What the device reported last time; a change is written straight away.
    fingerprint: String,
}

struct Inner {
    seen: Mutex<HashMap<(String, String), Seen>>,
    interval: Duration,
    writes: AtomicU64,
    /// Writes spawned and not yet finished, and a wake-up for [`DeviceTracker::settle`].
    inflight: AtomicUsize,
    settled: tokio::sync::Notify,
    /// Held across one write's count, eviction and insert ([`make_room`] and the upsert),
    /// so two writes near the cap cannot both count 49 and leave 51 rows. Writes are
    /// throttled to one a minute per device, so one lock for the process costs nothing.
    write_lock: tokio::sync::Mutex<()>,
}

/// One device row to upsert, owned so it can move into the write task.
struct Write {
    user_id: String,
    device_id: String,
    platform: String,
    version: String,
    schema: i64,
    user_agent: Option<String>,
    /// A legacy row this write retires (the same session, now identified).
    retire: Option<String>,
}

/// Records devices, at most once per [`THROTTLE`] each.
#[derive(Clone)]
pub struct DeviceTracker {
    inner: Arc<Inner>,
}

impl Default for DeviceTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceTracker {
    pub fn new() -> Self {
        Self::with_interval(THROTTLE)
    }

    pub fn with_interval(interval: Duration) -> Self {
        Self {
            inner: Arc::new(Inner {
                seen: Mutex::new(HashMap::new()),
                interval,
                writes: AtomicU64::new(0),
                inflight: AtomicUsize::new(0),
                settled: tokio::sync::Notify::new(),
                write_lock: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// How many device rows this tracker has written (for tests of the throttle).
    pub fn writes(&self) -> u64 {
        self.inner.writes.load(Ordering::Relaxed)
    }

    /// Wait (briefly) for writes still in flight, so the devices list includes the
    /// request that asked for it. Gives up after [`SETTLE_TIMEOUT`]: a stuck database
    /// makes the list stale, not the page hang.
    pub async fn settle(&self) {
        let wait = async {
            loop {
                let notified = self.inner.settled.notified();
                if self.inner.inflight.load(Ordering::Acquire) == 0 {
                    return;
                }
                notified.await;
            }
        };
        let _ = tokio::time::timeout(SETTLE_TIMEOUT, wait).await;
    }

    /// Forget a device, so its next request is written at once (after "forget" in
    /// Settings, a device that is still in use must reappear).
    pub fn forget(&self, user_id: &str, device_id: &str) {
        if let Ok(mut seen) = self.inner.seen.lock() {
            seen.remove(&(user_id.to_string(), device_id.to_string()));
        }
    }

    /// Whether this device is due a write, claiming it if so.
    fn claim(&self, user_id: &str, device_id: &str, fingerprint: &str) -> bool {
        let Ok(mut seen) = self.inner.seen.lock() else {
            return true;
        };
        let key = (user_id.to_string(), device_id.to_string());
        if let Some(prev) = seen.get(&key)
            && prev.fingerprint == fingerprint
            && prev.at.elapsed() < self.inner.interval
        {
            return false;
        }
        if !seen.contains_key(&key) && seen.len() >= MAX_REMEMBERED {
            let interval = self.inner.interval;
            seen.retain(|_, s| s.at.elapsed() < interval);
            // Everything is recent: drop the oldest, so the map stays bounded.
            while seen.len() >= MAX_REMEMBERED {
                let Some(oldest) = seen.iter().min_by_key(|(_, s)| s.at).map(|(k, _)| k.clone())
                else {
                    break;
                };
                seen.remove(&oldest);
            }
        }
        seen.insert(
            key,
            Seen {
                at: Instant::now(),
                fingerprint: fingerprint.to_string(),
            },
        );
        true
    }

    /// How many devices the throttle remembers (for tests of its bound).
    pub fn remembered(&self) -> usize {
        self.inner.seen.lock().map(|s| s.len()).unwrap_or(0)
    }

    /// Record what one request said about its client, in the background. Never fails or
    /// delays the request: the write runs in its own task, and an error is logged with
    /// the throttle slot kept, so the next attempt is a full interval later.
    pub fn observe(&self, db: &SqlitePool, obs: Observation<'_>) {
        let info = obs.info;
        let (device_id, platform, version, user_agent, retire) = if let Some(device) = &info.device {
            (
                device.clone(),
                info.platform.clone().unwrap_or_else(|| "unknown".into()),
                info.version.clone().unwrap_or_default(),
                None,
                // This session has an identity now: any legacy row it left is the same
                // install before it updated.
                obs.session_key.as_deref().map(legacy_device_id),
            )
        } else if obs.is_sync && let Some(key) = obs.session_key.as_deref() {
            let ua = obs.user_agent.map(|ua| {
                let mut ua = ua.to_string();
                if ua.len() > MAX_USER_AGENT {
                    let mut end = MAX_USER_AGENT;
                    while !ua.is_char_boundary(end) {
                        end -= 1;
                    }
                    ua.truncate(end);
                }
                ua
            });
            (
                legacy_device_id(key),
                legacy_platform(obs.user_agent).to_string(),
                String::new(),
                ua,
                None,
            )
        } else {
            return;
        };

        let fingerprint = format!(
            "{}|{}|{}|{}|{}",
            info.schema,
            version,
            platform,
            user_agent.as_deref().unwrap_or(""),
            retire.as_deref().unwrap_or("")
        );
        if !self.claim(obs.user_id, &device_id, &fingerprint) {
            return;
        }

        let write = Write {
            user_id: obs.user_id.to_string(),
            device_id,
            platform,
            version,
            schema: info.schema as i64,
            user_agent,
            retire,
        };
        let tracker = self.clone();
        let db = db.clone();
        self.inner.inflight.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            tracker.write(&db, write).await;
            if tracker.inner.inflight.fetch_sub(1, Ordering::AcqRel) == 1 {
                tracker.inner.settled.notify_waiters();
            }
        });
    }

    async fn write(&self, db: &SqlitePool, w: Write) {
        let Write {
            user_id,
            device_id,
            platform,
            version,
            schema,
            user_agent,
            retire,
        } = w;
        let _serial = self.inner.write_lock.lock().await;
        if let Err(e) = make_room(db, &user_id, &device_id).await {
            eprintln!("[devices] could not make room for {device_id}: {e}");
        }
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let result = sqlx::query(
            "INSERT INTO client_devices \
                 (user_id, device_id, platform, client_version, schema, user_agent, first_seen, last_seen) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(user_id, device_id) DO UPDATE SET \
                 platform = excluded.platform, \
                 client_version = excluded.client_version, \
                 schema = excluded.schema, \
                 user_agent = excluded.user_agent, \
                 last_seen = excluded.last_seen",
        )
        .bind(&user_id)
        .bind(&device_id)
        .bind(&platform)
        .bind(&version)
        .bind(schema)
        .bind(&user_agent)
        .bind(&now)
        .bind(&now)
        .execute(db)
        .await;
        if let Err(e) = result {
            // The throttle slot stays claimed: back off for an interval rather than
            // retrying on every request against a database that is struggling.
            eprintln!("[devices] could not record {device_id}: {e}");
            return;
        }
        self.inner.writes.fetch_add(1, Ordering::Relaxed);

        if let Some(legacy) = retire
            && let Err(e) = sqlx::query("DELETE FROM client_devices WHERE user_id = ? AND device_id = ?")
                .bind(&user_id)
                .bind(&legacy)
                .execute(db)
                .await
        {
            eprintln!("[devices] could not retire {legacy}: {e}");
        }
    }
}

/// Keep `user_id`'s list under [`MAX_DEVICES_PER_USER`]: before a *new* device's row
/// is added to a full list, drop the rows seen longest ago. A known device is only ever
/// updated, so it needs no room.
async fn make_room(db: &SqlitePool, user_id: &str, device_id: &str) -> sqlx::Result<()> {
    let known: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM client_devices WHERE user_id = ? AND device_id = ?")
            .bind(user_id)
            .bind(device_id)
            .fetch_optional(db)
            .await?;
    if known.is_some() {
        return Ok(());
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_devices WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(db)
        .await?;
    let excess = count - MAX_DEVICES_PER_USER + 1;
    if excess > 0 {
        sqlx::query(
            "DELETE FROM client_devices WHERE user_id = ? AND device_id IN \
                 (SELECT device_id FROM client_devices WHERE user_id = ? \
                  ORDER BY last_seen ASC, device_id ASC LIMIT ?)",
        )
        .bind(user_id)
        .bind(user_id)
        .bind(excess)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Middleware over the `/api` router: parse the client's identity, hand it to the
/// handlers, and record the device for a signed-in session. Never rejects anything.
pub async fn track(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let info = client_info(req.headers(), req.uri().query());
    let session = req.extensions().get::<Session>().cloned();
    if let Some(session) = session
        && let Ok(Some(user_id)) = session.get::<String>(crate::auth::USER_ID_KEY).await
    {
        let user_agent = req
            .headers()
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok());
        state.devices.observe(
            &state.db,
            Observation {
                user_id: &user_id,
                info: &info,
                session_key: session_key(&session),
                user_agent,
                is_sync: is_sync_path(req.uri().path()),
            },
        );
    }
    req.extensions_mut().insert(info);
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_paths_are_recognised() {
        assert!(is_sync_path("/api/sync/user"));
        assert!(is_sync_path("/api/books/b1/sync/book:b1"));
        assert!(is_sync_path("/api/books/b1/sync/heads"));
        assert!(is_sync_path("/api/books/b1/sync/chapter:c/update"));
        assert!(!is_sync_path("/api/books/b1/chapters"));
        assert!(!is_sync_path("/api/books/b1/images/x.png"));
        assert!(!is_sync_path("/api/books"));
        assert!(!is_sync_path("/api/devices"));
    }

    #[test]
    fn the_query_parameter_stands_in_for_the_header() {
        let headers = HeaderMap::new();
        let info = client_info(
            &headers,
            Some("x=1&plotweb_client=schema%3D1%3B%20device%3Dabc-1%3B%20platform%3Dweb"),
        );
        assert_eq!(info.schema, 1);
        assert_eq!(info.device.as_deref(), Some("abc-1"));
        assert_eq!(info.platform.as_deref(), Some("web"));
        assert_eq!(client_info(&headers, None), ClientInfo::unknown());
        assert_eq!(client_info(&headers, Some("plotweb_client=%zz")), ClientInfo::unknown());
    }

    #[test]
    fn the_header_wins_over_the_query() {
        let mut headers = HeaderMap::new();
        headers.insert(CLIENT_HEADER, "schema=3; device=hdr".parse().unwrap());
        let info = client_info(&headers, Some("plotweb_client=schema%3D1%3Bdevice%3Dq"));
        assert_eq!(info.schema, 3);
        assert_eq!(info.device.as_deref(), Some("hdr"));
    }

    #[test]
    fn the_throttle_memory_stays_bounded_even_when_every_entry_is_recent() {
        let tracker = DeviceTracker::with_interval(Duration::from_secs(3600));
        for i in 0..MAX_REMEMBERED + 25 {
            assert!(tracker.claim("u", &format!("d{i}"), "fp"));
        }
        assert!(tracker.remembered() <= MAX_REMEMBERED, "{}", tracker.remembered());
        // The newest is still remembered (and throttled); the oldest was evicted.
        assert!(!tracker.claim("u", &format!("d{}", MAX_REMEMBERED + 24), "fp"));
        assert!(tracker.claim("u", "d0", "fp"), "the oldest was the one let go");
    }

    #[test]
    fn legacy_platform_is_a_guess_from_the_user_agent() {
        assert_eq!(legacy_platform(Some("ureq/2.12.1")), "desktop");
        assert_eq!(legacy_platform(Some("Mozilla/5.0 (X11; Linux x86_64)")), "web");
        assert_eq!(legacy_platform(None), "unknown");
    }
}
