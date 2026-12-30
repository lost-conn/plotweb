//! `/api/reports`: problems and ideas users send, and the inbox only named accounts read.

use crate::common;

use axum::http::StatusCode;
use common::{Resp, TestApp};
use serde_json::{json, Value};

const PASSWORD: &str = "hunter2hunter2";

async fn sign_in(app: &mut TestApp, username: &str) {
    app.logout_local();
    assert_eq!(app.login(username, PASSWORD).await.status, StatusCode::OK);
}

async fn send(app: &mut TestApp, kind: &str, text: &str) -> Resp {
    app.post("/api/reports", &json!({ "kind": kind, "text": text })).await
}

/// `alice` (sender), `bob` (another user) and `owner` (the inbox account), one report from
/// alice. Signed in as alice. Returns the report's id.
async fn alice_reports(app: &mut TestApp) -> String {
    let owner = app.register("owner", PASSWORD).await;
    app.state().inbox.set(&owner);
    app.register("bob", PASSWORD).await;
    app.register("alice", PASSWORD).await;
    app.set_client(Some("schema=6; version=0.2.0; platform=linux; device=d-1"));
    let r = send(app, "bug", "  The fog\r\nwill not lift <b>x</b>  ").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.id()
}

async fn mine(app: &mut TestApp) -> Vec<Value> {
    let r = app.get("/api/reports").await;
    assert_eq!(r.status, StatusCode::OK);
    r.json.as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sender_reads_their_own_reports_and_nobody_elses() {
    let mut app = TestApp::new().await;
    let id = alice_reports(&mut app).await;
    let list = mine(&mut app).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["text"], "The fog\nwill not lift <b>x</b>", "kept as plain text");
    assert_eq!(list[0]["status"], "new");
    assert_eq!(list[0]["reply"], Value::Null);
    assert_eq!(list[0]["changed"], false);

    sign_in(&mut app, "bob").await;
    assert_eq!(mine(&mut app).await, Vec::<Value>::new());
    // Marking another's report as seen is taken, and does nothing (checked below).
    let r = app.post("/api/reports/seen", &json!([{ "id": id, "changes": 9 }])).await;
    let made_up = app.post("/api/reports/seen", &json!([{ "id": "nope", "changes": 9 }])).await;
    assert_eq!((r.status, r.json), (made_up.status, made_up.json));

    sign_in(&mut app, "owner").await;
    let r = app.put(&format!("/api/reports/inbox/{id}"), &json!({ "status": "planned" })).await;
    assert_eq!(r.status, StatusCode::OK);
    sign_in(&mut app, "bob").await;
    app.post("/api/reports/seen", &json!([{ "id": id, "changes": 9 }])).await;
    assert_eq!(app.get("/api/reports/summary").await.json, json!({ "changed": 0 }));
    sign_in(&mut app, "alice").await;
    assert_eq!(app.get("/api/reports/summary").await.json, json!({ "changed": 1 }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everyone_but_an_inbox_account_is_told_there_is_nothing_there() {
    let mut app = TestApp::new().await;
    let id = alice_reports(&mut app).await;
    let real = format!("/api/reports/inbox/{id}");
    // The sender as much as anyone else.
    for user in ["alice", "bob"] {
        sign_in(&mut app, user).await;
        let mut answers = vec![
            app.get("/api/reports/inbox").await,
            app.get("/api/reports/inbox?status=nonsense").await,
            app.get("/api/reports/inbox?kind=bug").await,
        ];
        for path in [real.as_str(), "/api/reports/inbox/made-up"] {
            answers.push(app.put(path, &json!({ "status": "done", "reply": "hi" })).await);
            // Refused before the body is looked at.
            answers.push(app.put(path, &json!({ "status": "nonsense" })).await);
        }
        for a in answers {
            assert_eq!((a.status, a.json), (StatusCode::NOT_FOUND, json!({ "error": "not found" })), "{user}");
        }
        assert!(app.get("/api/reports/summary").await.json.get("inbox_new").is_none());
    }
    sign_in(&mut app, "alice").await;
    assert_eq!(mine(&mut app).await[0]["status"], "new", "nothing was changed");

    // Signed out, nothing at all; and a token opens none of it.
    let token = app.post("/api/tokens", &json!({ "label": "t", "book_ids": null })).await.json["token"]
        .as_str()
        .unwrap()
        .to_string();
    app.logout_local();
    for path in ["/api/reports", "/api/reports/summary", "/api/reports/inbox"] {
        assert_eq!(app.get(path).await.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            app.bearer("GET", path, Some(&format!("Bearer {token}")), None).await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert_eq!(send(&mut app, "bug", "x").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.put(&real, &json!({ "status": "done" })).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_inbox_account_sorts_and_answers_and_the_sender_sees_it_once() {
    let mut app = TestApp::new().await;
    let bug = alice_reports(&mut app).await;
    let idea = send(&mut app, "idea", "A dark cover").await.id();

    sign_in(&mut app, "owner").await;
    assert_eq!(app.get("/api/reports/summary").await.json, json!({ "changed": 0, "inbox_new": 2 }));
    let all = app.get("/api/reports/inbox").await.json;
    assert_eq!(all["total"], 2);
    let ids: Vec<&str> = all["reports"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [idea.as_str(), bug.as_str()], "newest first");
    let (i, b) = (&all["reports"][0], &all["reports"][1]);
    assert_eq!((&b["sender"], &b["client_version"], &b["platform"]), (&json!("alice"), &json!("0.2.0"), &json!("linux")));
    assert_eq!((&i["client_version"], &i["platform"]), (&Value::Null, &Value::Null), "sent with a bug only");

    let path = format!("/api/reports/inbox/{bug}");
    let r = app.put(&path, &json!({ "status": "planned", "reply": " Looking into it. " })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!((&r.json["status"], &r.json["reply"]), (&json!("planned"), &json!("Looking into it.")));
    assert!(r.json["replied_at"].is_string());
    // The same again is no change.
    app.put(&path, &json!({ "status": "planned", "reply": "Looking into it." })).await;
    let planned = app.get("/api/reports/inbox?status=planned&kind=bug").await.json;
    assert_eq!((&planned["total"], &planned["reports"][0]["id"]), (&json!(1), &json!(bug)));
    assert_eq!(app.get("/api/reports/inbox?status=planned&kind=idea").await.json["total"], 0);
    assert_eq!(app.get("/api/reports/inbox?offset=1").await.json["reports"].as_array().unwrap().len(), 1);
    assert_eq!(app.put(&path, &json!({})).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.put("/api/reports/inbox/nope", &json!({ "status": "done" })).await.status, StatusCode::NOT_FOUND);

    sign_in(&mut app, "alice").await;
    assert_eq!(app.get("/api/reports/summary").await.json, json!({ "changed": 1 }));
    let list = mine(&mut app).await;
    let told = list.iter().find(|r| r["id"] == json!(bug)).unwrap();
    assert_eq!(
        (&told["status"], &told["reply"], &told["changed"], &told["changes"]),
        (&json!("planned"), &json!("Looking into it."), &json!(true), &json!(1))
    );
    // A change made after the list was read is not marked seen with it.
    let shown = json!([{ "id": bug, "changes": told["changes"] }]);
    sign_in(&mut app, "owner").await;
    let r = app.put(&path, &json!({ "reply": "" })).await.json;
    assert_eq!((&r["reply"], &r["replied_at"], &r["status"]), (&Value::Null, &Value::Null, &json!("planned")));
    sign_in(&mut app, "alice").await;
    app.post("/api/reports/seen", &shown).await;
    assert_eq!(app.get("/api/reports/summary").await.json["changed"], 1);
    app.post("/api/reports/seen", &json!([{ "id": bug, "changes": 99 }])).await;
    assert_eq!(app.get("/api/reports/summary").await.json["changed"], 0);
    // Reports outlive a restart, and applying the migration again changes nothing.
    app.restart().await;
    assert_eq!(mine(&mut app).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_in_the_setting_lets_nobody_in() {
    let mut app = TestApp::new().await;
    // Named before anyone holds it, and still named once somebody does.
    app.state().inbox.set("boss, bob *");
    app.register("bob", PASSWORD).await;
    assert_eq!(app.get("/api/reports/inbox").await.status, StatusCode::NOT_FOUND, "a registered name");
    let boss = app.register("boss", PASSWORD).await;
    assert_eq!(app.get("/api/reports/inbox").await.status, StatusCode::NOT_FOUND, "a name taken after boot");
    plotweb_server::reports::log_boot(app.state()).await;
    assert_eq!(app.get("/api/reports/inbox").await.status, StatusCode::NOT_FOUND, "nor after the next one");
    app.state().inbox.set(&format!("unknown,{boss}"));
    assert_eq!(app.get("/api/reports/inbox").await.status, StatusCode::OK, "its id does, beside a wrong entry");
    app.state().inbox.set("");
    assert_eq!(app.get("/api/reports/inbox").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_is_limited_in_length_and_number() {
    let mut app = TestApp::new().await;
    app.register("alice", PASSWORD).await;
    assert_eq!(send(&mut app, "bug", " \n ").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(send(&mut app, "rant", "x").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = send(&mut app, "bug", &"é".repeat(5_001)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json["error"].as_str().unwrap().contains("too long"), "{}", r.json);
    assert_eq!(send(&mut app, "bug", &"é".repeat(5_000)).await.status, StatusCode::CREATED);

    // The same thing sent again is the report already there, and counts once.
    let first = send(&mut app, "bug", "again").await.id();
    assert_eq!(send(&mut app, "bug", "again").await.id(), first);
    assert_eq!(mine(&mut app).await.len(), 2);

    // The rest at once: no more than the limit get through.
    let sent: Vec<_> = (0..25)
        .map(|n| app.detached("POST", "/api/reports", Some(json!({ "kind": "idea", "text": format!("n{n}") })), None))
        .collect();
    let mut taken = 0;
    for s in sent {
        match s.await.unwrap().0 {
            StatusCode::CREATED => taken += 1,
            other => assert_eq!(other, StatusCode::TOO_MANY_REQUESTS),
        }
    }
    assert_eq!(taken, 18);
    let r = send(&mut app, "bug", "one more").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.json["error"].as_str().unwrap().contains("try again tomorrow"), "{}", r.json);

    // Another account has its own count, and a day later so does this one.
    sqlx::query("UPDATE reports SET created_at = '2020-01-01 00:00:00'")
        .execute(&app.state().db)
        .await
        .unwrap();
    assert_eq!(send(&mut app, "bug", "one more").await.status, StatusCode::CREATED);
}
