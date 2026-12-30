//! A session is renewed as it is used (`src/session_renewal.rs`). Time passes here by moving
//! the stored session back, never by waiting.

use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use plotweb_server::session_renewal::{Lease, LEASE_KEY};
use serde_json::json;
use tower_sessions::cookie::time::{Duration, OffsetDateTime};
use tower_sessions::cookie::Cookie;
use tower_sessions::session::{Id, Record};
use tower_sessions::SessionStore;
use tower_sessions_sqlx_store::SqliteStore;

fn store(app: &TestApp) -> SqliteStore {
    SqliteStore::new(app.state().db.clone())
}

fn id(app: &TestApp) -> Id {
    app.session_cookie().unwrap().strip_prefix("id=").unwrap().parse().unwrap()
}

async fn record(app: &TestApp) -> Option<Record> {
    store(app).load(&id(app)).await.unwrap()
}

/// `days` go by with the app not used.
async fn days_pass(app: &TestApp, days: i64) {
    let mut r = record(app).await.expect("a live session");
    r.expiry_date -= Duration::days(days);
    if let Some(v) = r.data.get(LEASE_KEY).cloned() {
        let mut lease: Lease = serde_json::from_value(v).unwrap();
        lease.at -= days * 86_400;
        r.data.insert(LEASE_KEY.into(), serde_json::to_value(lease).unwrap());
    }
    store(app).save(&r).await.unwrap();
}

/// The stored session as a build from before leases left it.
async fn from_before(app: &TestApp) {
    let mut r = record(app).await.unwrap();
    r.data.remove(LEASE_KEY).expect("a sign-in writes a lease");
    store(app).save(&r).await.unwrap();
}

async fn days_left(app: &TestApp) -> f64 {
    (record(app).await.unwrap().expiry_date - OffsetDateTime::now_utc()).as_seconds_f64() / 86_400.0
}

fn about(have: f64, want: f64) -> bool {
    (have - want).abs() < 0.1
}

async fn ok(app: &mut TestApp) {
    let me = app.get("/api/auth/me").await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.json);
}

async fn sign_in(app: &mut TestApp, remember: bool) {
    app.logout_local();
    let r = app
        .post("/api/auth/login", &json!({"username": "alice", "password": "hunter2hunter2", "remember_me": remember}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
}

async fn alice() -> TestApp {
    let mut app = TestApp::new().await;
    app.register("alice", "hunter2hunter2").await;
    app
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_in_use_outlives_thirty_days_and_is_renewed_once_a_day() {
    let mut app = alice().await;
    sign_in(&mut app, true).await;
    let at_sign_in = Cookie::parse(app.last_set_cookies()[0].clone()).unwrap();
    let was = id(&app);
    ok(&mut app).await;
    assert!(app.last_set_cookies().is_empty(), "not on the day of the sign-in");

    // Every other week for months.
    for _ in 0..8 {
        days_pass(&app, 14).await;
        ok(&mut app).await;
        // One cookie, the same session's, as at the sign-in.
        let [sent] = app.last_set_cookies() else { panic!("{:?}", app.last_set_cookies()) };
        assert_eq!(Cookie::parse(sent.clone()).unwrap(), at_sign_in);
        assert!(about(days_left(&app).await, 30.0));
        // The rest of that day costs nothing.
        let stored = record(&app).await;
        for _ in 0..3 {
            ok(&mut app).await;
            assert!(app.last_set_cookies().is_empty());
        }
        assert_eq!(record(&app).await, stored, "not written again");
    }
    assert_eq!(id(&app), was);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_nobody_uses_for_thirty_days_ends() {
    let mut app = alice().await;
    sign_in(&mut app, true).await;
    days_pass(&app, 31).await;
    assert_eq!(app.get("/api/auth/me").await.status, StatusCode::UNAUTHORIZED);
    assert!(app.last_set_cookies().is_empty(), "{:?}", app.last_set_cookies());
}

/// Its cookie must go with the browser: it has no date, and is never sent with one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_remember_me_only_the_servers_record_goes_on() {
    let mut app = alice().await;
    sign_in(&mut app, false).await;
    assert_eq!(Cookie::parse(app.last_set_cookies()[0].clone()).unwrap().max_age(), None);
    for _ in 0..4 {
        days_pass(&app, 10).await;
        ok(&mut app).await;
        assert!(app.last_set_cookies().is_empty(), "{:?}", app.last_set_cookies());
        assert!(about(days_left(&app).await, 14.0));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_from_before_leases_go_on() {
    let mut app = alice().await;
    // Over two weeks to go: only a remembered one has that.
    sign_in(&mut app, true).await;
    from_before(&app).await;
    days_pass(&app, 5).await;
    ok(&mut app).await;
    assert_eq!(app.last_set_cookies().len(), 1);
    days_pass(&app, 25).await;
    ok(&mut app).await;
    assert_eq!(app.last_set_cookies().len(), 1, "remembered from then on, however little is left");

    // Less: it may be either, so its cookie is left as it is; the session goes on.
    sign_in(&mut app, true).await;
    from_before(&app).await;
    days_pass(&app, 20).await;
    ok(&mut app).await;
    assert!(app.last_set_cookies().is_empty());
    assert!(about(days_left(&app).await, 14.0));

    // One that was to end with the browser never gets a date.
    sign_in(&mut app, false).await;
    from_before(&app).await;
    ok(&mut app).await;
    assert!(app.last_set_cookies().is_empty());
    let r = record(&app).await.unwrap();
    assert_eq!(r.data[LEASE_KEY]["remembered"], false);
}

/// Many at once, one of them the sign-out: whatever order they are served in, the session
/// is over afterwards. (Between the read and the write: the unit test in the module.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renewal_beside_a_sign_out_never_revives_the_session() {
    let mut app = alice().await;
    for _ in 0..10 {
        sign_in(&mut app, true).await;
        days_pass(&app, 2).await;
        let all: Vec<_> = (0..8)
            .map(|i| match i {
                4 => app.detached("POST", "/api/auth/logout", None, None),
                _ => app.detached("GET", "/api/auth/me", None, None),
            })
            .collect();
        for one in all {
            one.await.unwrap();
        }
        assert!(record(&app).await.is_none(), "revived");
        assert_eq!(app.get("/api/auth/me").await.status, StatusCode::UNAUTHORIZED);
    }
}
