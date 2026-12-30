//! Phase P, slice P0: client identity, the devices list, and the upgrade gate.
//!
//! What these pin down:
//! - the `x-plotweb-client` header is parsed leniently — good, missing and garbage
//!   headers are all served, and only what is readable is recorded;
//! - a device is upserted per `(user, device)` and written at most once a minute unless
//!   what it reports changes; an older client is visible as a `legacy:` row, but only
//!   from its sync requests, and its row is retired once its session identifies itself;
//! - `/api/devices` only ever shows the caller's own devices;
//! - the gate answers `426 {"error":"upgrade_required","required_schema":N}` on every
//!   book-scoped sync endpoint, for every document type, when the book requires more than
//!   the client speaks — and the default configuration refuses nothing.

use crate::common;

use automerge::sync::{State as SyncState, SyncDoc};
use automerge::AutoCommit;
use axum::http::StatusCode;
use common::TestApp;
use plotweb_common::client::CLIENT_SCHEMA;
use serde_json::{json, Value};

const WEB_1: &str = "schema=1; version=0.1.0; platform=web; device=dev-aaaa-1111";
const DESKTOP_1: &str = "schema=1; version=0.1.0; platform=linux; device=dev-bbbb-2222";
const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";

async fn devices(app: &mut TestApp) -> Vec<Value> {
    let r = app.get("/api/devices").await;
    assert_eq!(r.status, StatusCode::OK, "devices: {}", r.json);
    assert_eq!(r.json["current_schema"], json!(CLIENT_SCHEMA));
    r.json["devices"].as_array().cloned().unwrap_or_default()
}

fn device<'a>(list: &'a [Value], id: &str) -> Option<&'a Value> {
    list.iter().find(|d| d["device_id"] == id)
}

fn legacy_rows(list: &[Value]) -> Vec<&Value> {
    list.iter().filter(|d| d["legacy"] == json!(true)).collect()
}

// ── Recording ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn an_identified_client_is_recorded_with_what_it_reports() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    app.get("/api/books").await;

    let list = devices(&mut app).await;
    assert_eq!(list.len(), 1, "{list:?}");
    let d = &list[0];
    assert_eq!(d["device_id"], "dev-aaaa-1111");
    assert_eq!(d["platform"], "web");
    assert_eq!(d["client_version"], "0.1.0");
    assert_eq!(d["schema"], 1);
    assert_eq!(d["legacy"], false);
    assert_eq!(d["this_device"], true);
    // A P0-era client: P3 speaks schema 2, so it shows as needing an update.
    assert_eq!(d["needs_update"], true, "schema 1 is below the current schema");
    assert!(d["first_seen"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(d["last_seen"].as_str().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn a_current_client_does_not_need_an_update() {
    // What Settings → Devices shows once every device runs a P3 build (P4's check).
    let mut app = TestApp::new().await;
    let current = format!("schema={CLIENT_SCHEMA}; version=0.3.0; platform=linux; device=dev-cccc-3333");
    app.set_client(Some(&current));
    app.register("author", "password123").await;
    app.get("/api/books").await;
    let list = devices(&mut app).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["schema"], json!(CLIENT_SCHEMA));
    assert_eq!(list[0]["needs_update"], false);
    assert!(CLIENT_SCHEMA >= plotweb_common::client::PROJECT_SCHEMA);
}

#[tokio::test]
async fn a_client_that_says_nothing_is_not_a_device_outside_sync() {
    // Images, WebSockets and the plain REST calls of an older client carry no header;
    // none of them is evidence of an older *sync* client.
    let mut app = TestApp::new().await;
    app.set_client(None); // an older client: no header (the default unless the suite sets one)
    app.register("author", "password123").await;
    let book_id = app.create_book("Book").await;
    app.get(&format!("/api/books/{book_id}/chapters")).await;
    assert!(devices(&mut app).await.is_empty());
    assert_eq!({ app.state().devices.settle().await; app.state().devices.writes() }, 0);
}

#[tokio::test]
async fn an_older_client_is_visible_as_a_legacy_row_from_its_sync_requests() {
    let mut app = TestApp::new().await;
    app.set_client(None); // an older client: no header (the default unless the suite sets one)
    app.set_header("user-agent", Some(FIREFOX));
    app.register("author", "password123").await;
    let book_id = app.create_book("Book").await;
    let (status, _) = app.get_bytes(&format!("/api/books/{book_id}/sync/heads")).await;
    assert_eq!(status, StatusCode::OK, "an old client is served, not refused");

    let list = devices(&mut app).await;
    let legacy = legacy_rows(&list);
    assert_eq!(legacy.len(), 1, "{list:?}");
    let d = legacy[0];
    assert!(d["device_id"].as_str().unwrap().starts_with("legacy:"));
    assert_eq!(d["schema"], 0);
    assert_eq!(d["platform"], "web");
    assert_eq!(d["client_version"], "");
    assert_eq!(d["user_agent"], FIREFOX);
    assert_eq!(d["needs_update"], true, "schema 0 is below the current schema");
    assert_eq!(d["this_device"], true, "the asking session's own legacy row");
    // The row key is a hash, never the session id itself.
    assert_eq!(d["device_id"].as_str().unwrap().len(), "legacy:".len() + 16);
}

#[tokio::test]
async fn a_garbage_header_is_served_and_treated_as_an_older_client() {
    let mut app = TestApp::new().await;
    app.set_client(Some("this is not; a=valid ;header==="));
    app.register("author", "password123").await;
    let book_id = app.create_book("Book").await;
    let (status, _) = app.get_bytes(&format!("/api/books/{book_id}/sync/heads")).await;
    assert_eq!(status, StatusCode::OK, "a bad header never fails a request in P0");
    let (status, _) = app.get_bytes("/api/sync/user").await;
    assert!(status.is_success(), "user index: {status}");

    let list = devices(&mut app).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["legacy"], true);
    assert_eq!(list[0]["schema"], 0);
    assert_eq!(list[0]["platform"], "unknown", "no user agent to guess from");
}

#[tokio::test]
async fn a_legacy_row_is_retired_when_its_session_identifies_itself() {
    // The tab was reloaded onto a P0 build (or the desktop app updated): same session,
    // same browser profile, same local store — the same device, now updated.
    let mut app = TestApp::new().await;
    app.set_client(None); // an older client: no header (the default unless the suite sets one)
    app.register("author", "password123").await;
    let book_id = app.create_book("Book").await;
    app.get_bytes(&format!("/api/books/{book_id}/sync/heads")).await;
    assert_eq!(legacy_rows(&devices(&mut app).await).len(), 1);

    app.set_client(Some(WEB_1));
    app.get("/api/books").await;
    let list = devices(&mut app).await;
    assert!(legacy_rows(&list).is_empty(), "{list:?}");
    assert!(device(&list, "dev-aaaa-1111").is_some());
}

#[tokio::test]
async fn writes_are_throttled_but_a_changed_report_is_written_at_once() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    for _ in 0..10 {
        app.get("/api/books").await;
    }
    assert_eq!(
        { app.state().devices.settle().await; app.state().devices.writes() },
        1,
        "one write per device per minute, however many requests"
    );

    // The device updated: that must show at once, not a minute later.
    app.set_client(Some("schema=1; version=0.2.0; platform=web; device=dev-aaaa-1111"));
    app.get("/api/books").await;
    app.get("/api/books").await;
    assert_eq!({ app.state().devices.settle().await; app.state().devices.writes() }, 2);
    let list = devices(&mut app).await;
    assert_eq!(list.len(), 1, "an upsert, not a second row: {list:?}");
    assert_eq!(list[0]["client_version"], "0.2.0");
}

#[tokio::test]
async fn an_accounts_list_is_capped_and_a_new_device_replaces_the_oldest() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    app.get("/api/books").await;
    app.state().devices.settle().await;
    // Make WEB_1 the device seen longest ago (rows written within one second tie).
    sqlx::query("UPDATE client_devices SET last_seen = '2000-01-01 00:00:00'")
        .execute(&app.state().db)
        .await
        .unwrap();
    let cap = plotweb_server::client::MAX_DEVICES_PER_USER as usize;
    // WEB_1 plus `cap` more: one past the cap.
    for i in 0..cap {
        let header = format!("schema=1; version=0.1.0; platform=web; device=dev-{i:04}");
        app.set_client(Some(&header));
        let r = app.get("/api/books").await;
        assert_eq!(r.status, StatusCode::OK, "never rejected, however many devices");
    }
    app.state().devices.settle().await;
    let list = devices(&mut app).await;
    assert_eq!(list.len(), cap, "{} rows", list.len());
    let last = format!("dev-{:04}", cap - 1);
    assert!(device(&list, &last).is_some(), "the newest device is listed");
    assert!(
        device(&list, "dev-aaaa-1111").is_none(),
        "the device seen longest ago made room"
    );
}

#[tokio::test]
async fn unauthenticated_requests_record_nothing() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.get("/api/books").await; // 401
    app.get("/api/fonts").await;
    let r = app
        .bearer("GET", "/api/tokens/whoami", Some("Bearer pw_nonsense"), None)
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!({ app.state().devices.settle().await; app.state().devices.writes() }, 0);
}

// ── The devices list ────────────────────────────────────────────────────────

#[tokio::test]
async fn the_devices_list_shows_only_the_callers_devices() {
    let mut app = TestApp::new().await;

    app.set_client(Some(WEB_1));
    app.register("alice", "password123").await;
    app.get("/api/books").await;

    app.logout_local();
    app.set_client(Some(DESKTOP_1));
    app.register("bob", "password123").await;
    app.get("/api/books").await;

    let bobs = devices(&mut app).await;
    assert_eq!(bobs.len(), 1, "{bobs:?}");
    assert_eq!(bobs[0]["device_id"], "dev-bbbb-2222");
    // Bob cannot forget Alice's device either.
    let r = app.delete("/api/devices/dev-aaaa-1111").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    app.logout_local();
    app.set_client(Some(WEB_1));
    app.login("alice", "password123").await;
    let alices = devices(&mut app).await;
    assert_eq!(alices.len(), 1, "{alices:?}");
    assert_eq!(alices[0]["device_id"], "dev-aaaa-1111");

    app.logout_local();
    let r = app.get("/api/devices").await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn this_device_is_marked_and_a_forgotten_device_returns_when_used() {
    let mut app = TestApp::new().await;
    app.set_client(Some(DESKTOP_1));
    app.register("author", "password123").await;
    app.get("/api/books").await;
    app.set_client(Some(WEB_1));
    app.get("/api/books").await;

    let list = devices(&mut app).await;
    assert_eq!(list.len(), 2);
    assert_eq!(device(&list, "dev-aaaa-1111").unwrap()["this_device"], true);
    assert_eq!(device(&list, "dev-bbbb-2222").unwrap()["this_device"], false);

    let r = app.delete("/api/devices/dev-bbbb-2222").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(device(&devices(&mut app).await, "dev-bbbb-2222").is_none());

    // Still in use: its next request records it again, throttle or not.
    app.set_client(Some(DESKTOP_1));
    app.get("/api/books").await;
    assert!(device(&devices(&mut app).await, "dev-bbbb-2222").is_some());
}

#[tokio::test]
async fn devices_survive_a_server_restart() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    app.get("/api/books").await;
    app.restart().await;
    let list = devices(&mut app).await;
    assert!(device(&list, "dev-aaaa-1111").is_some(), "{list:?}");
}

// ── The upgrade gate ────────────────────────────────────────────────────────

/// A book with a chapter and a note, so every document type has a member to ask about.
async fn book_with_documents(app: &mut TestApp) -> (String, String, String) {
    let book_id = app.create_book("Gated Book").await;
    let chapter_id = app.create_chapter(&book_id, "Chapter One").await;
    let r = app
        .post(
            &format!("/api/books/{book_id}/notes"),
            &json!({ "title": "A note", "parent_id": null, "color": null }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "note: {}", r.json);
    (book_id, chapter_id, r.id())
}

fn structure_message() -> Vec<u8> {
    let mut doc = AutoCommit::new();
    doc.sync()
        .generate_sync_message(&mut SyncState::new())
        .expect("a fresh document has something to say")
        .encode()
}

fn empty_state_vector() -> Vec<u8> {
    use yrs::updates::encoder::Encode;
    use yrs::{ReadTxn, Transact};
    yrs::Doc::new().transact().state_vector().encode_v1()
}

fn body_update() -> Vec<u8> {
    use yrs::{Map, ReadTxn, StateVector, Transact};
    let doc = yrs::Doc::new();
    let map = doc.get_or_insert_map("content");
    map.insert(&mut doc.transact_mut(), "k", "v");
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// Every book-scoped sync request a client makes, for every document type:
/// `(label, method, uri, body)`.
fn sync_requests(book: &str, chapter: &str, note: &str) -> Vec<(String, &'static str, String, Vec<u8>)> {
    let mut out = vec![
        ("heads".into(), "GET", format!("/api/books/{book}/sync/heads"), vec![]),
        (
            "book round".into(),
            "POST",
            format!("/api/books/{book}/sync/book:{book}"),
            structure_message(),
        ),
        (
            "book canonical".into(),
            "GET",
            format!("/api/books/{book}/sync/book:{book}"),
            vec![],
        ),
    ];
    for doc in [format!("chapter:{chapter}"), format!("note:{note}")] {
        let base = format!("/api/books/{book}/sync/{doc}");
        out.push((format!("{doc} exchange"), "POST", base.clone(), empty_state_vector()));
        out.push((format!("{doc} update"), "POST", format!("{base}/update"), body_update()));
        out.push((format!("{doc} adopt"), "POST", format!("{base}/adopt"), body_update()));
        out.push((format!("{doc} canonical"), "GET", base, vec![]));
    }
    out
}

async fn send(app: &mut TestApp, method: &str, uri: &str, body: &[u8]) -> (StatusCode, Vec<u8>) {
    match method {
        "GET" => app.get_bytes(uri).await,
        _ => app.post_bytes(uri, body).await,
    }
}

#[tokio::test]
async fn by_default_the_gate_refuses_nothing_old_or_new() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, chapter, note) = book_with_documents(&mut app).await;
    assert!(app.state().client_gate.is_off(), "production default: no rules");

    for client in [None, Some(WEB_1)] {
        app.set_client(client);
        for (label, method, uri, body) in sync_requests(&book, &chapter, &note) {
            let (status, reply) = send(&mut app, method, &uri, &body).await;
            assert!(
                status.is_success(),
                "{label} ({client:?}) answered {status}: {}",
                String::from_utf8_lossy(&reply)
            );
        }
    }
}

#[tokio::test]
async fn a_gated_book_answers_426_on_every_sync_endpoint_for_every_doc_type() {
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    let (book, chapter, note) = book_with_documents(&mut app).await;
    let (other, other_chapter, other_note) = book_with_documents(&mut app).await;

    app.state().client_gate.set_book(&book, CLIENT_SCHEMA + 1);

    // A current client, and an older one that says nothing: both too old for this book.
    for client in [Some(WEB_1), None] {
        app.set_client(client);
        for (label, method, uri, body) in sync_requests(&book, &chapter, &note) {
            let (status, reply) = send(&mut app, method, &uri, &body).await;
            assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{label} ({client:?})");
            let json: Value = serde_json::from_slice(&reply).expect("426 carries JSON");
            assert_eq!(json["error"], "upgrade_required", "{label}");
            assert_eq!(json["required_schema"], json!(CLIENT_SCHEMA + 1), "{label}");
        }
    }

    // Another book is untouched.
    app.set_client(Some(WEB_1));
    for (label, method, uri, body) in sync_requests(&other, &other_chapter, &other_note) {
        let (status, _) = send(&mut app, method, &uri, &body).await;
        assert!(status.is_success(), "ungated {label} answered {status}");
    }

    // A client that speaks the required schema is served.
    let new_enough = format!("schema={}; version=9.0.0; platform=web; device=dev-new", CLIENT_SCHEMA + 1);
    app.set_client(Some(&new_enough));
    for (label, method, uri, body) in sync_requests(&book, &chapter, &note) {
        let (status, _) = send(&mut app, method, &uri, &body).await;
        assert!(status.is_success(), "schema-{} {label} answered {status}", CLIENT_SCHEMA + 1);
    }

    // The user index belongs to no book and is never gated.
    app.set_client(Some(WEB_1));
    let (status, _) = app.get_bytes("/api/sync/user").await;
    assert!(status.is_success(), "user index: {status}");

    // Lifting the gate serves the old client again.
    app.state().client_gate.set_book(&book, 0);
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/heads")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_gate_never_tells_a_stranger_a_book_exists() {
    let mut app = TestApp::new().await;
    app.register("owner", "password123").await;
    let (book, chapter, note) = book_with_documents(&mut app).await;
    app.state().client_gate.set_all(Some(CLIENT_SCHEMA + 1));

    app.logout_local();
    app.register("stranger", "password123").await;
    for (label, method, uri, body) in sync_requests(&book, &chapter, &note) {
        let (status, _) = send(&mut app, method, &uri, &body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{label}: ownership comes first");
    }
}

#[tokio::test]
async fn the_gate_holds_before_a_missing_document_could_unregister_the_client() {
    // A chapter the server has not heard of is a 404, which the client takes as "drop
    // this registration". On a held book the client must hear 426 instead, or it would
    // stop holding that document's unsent work in the upgrade state.
    let mut app = TestApp::new().await;
    app.set_client(Some(WEB_1));
    app.register("author", "password123").await;
    let book = app.create_book("Book").await;
    app.state().client_gate.set_book(&book, CLIENT_SCHEMA + 1);
    let (status, _) = app
        .post_bytes(
            &format!("/api/books/{book}/sync/chapter:not-yet-on-the-server"),
            &empty_state_vector(),
        )
        .await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED);
}
