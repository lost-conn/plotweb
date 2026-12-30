use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use serde_json::json;

/// Set up an author with a book and two chapters, plus a beta link limited to
/// the first chapter (max_chapter_index = 0). Returns (book, ch1, ch2, token).
async fn setup_beta(app: &mut TestApp) -> (String, String, String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("Shared Novel").await;
    let ch1 = app.create_chapter(&book, "Chapter One").await;
    let ch2 = app.create_chapter(&book, "Chapter Two").await;

    let link = app
        .post(
            &format!("/api/books/{book}/beta-links"),
            &json!({ "reader_name": "Reader", "max_chapter_index": 0 }),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED, "create link: {}", link.json);
    let token = link.json["token"].as_str().unwrap().to_string();
    (book, ch1, ch2, token)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reader_view_respects_max_chapter_index() {
    let mut app = TestApp::new().await;
    let (_book, _ch1, _ch2, token) = setup_beta(&mut app).await;

    let view = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(view.status, StatusCode::OK, "{}", view.json);
    // Only the first chapter (sort_order 0) is visible.
    assert_eq!(view.json["chapters"].as_array().unwrap().len(), 1);
    assert_eq!(view.json["chapters"][0]["title"], "Chapter One");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reader_can_read_allowed_chapter_but_not_restricted() {
    let mut app = TestApp::new().await;
    let (_book, ch1, ch2, token) = setup_beta(&mut app).await;

    let ok = app.get(&format!("/api/beta/{token}/chapters/{ch1}")).await;
    assert_eq!(ok.status, StatusCode::OK);

    let blocked = app.get(&format!("/api/beta/{token}/chapters/{ch2}")).await;
    assert_eq!(blocked.status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_books_reports_read_progress() {
    let mut app = TestApp::new().await;

    // Author with a book and three chapters, no max_chapter_index (all reachable).
    app.register("author", "password123").await;
    let book = app.create_book("Shared Novel").await;
    let ch1 = app.create_chapter(&book, "Chapter One").await;
    let _ch2 = app.create_chapter(&book, "Chapter Two").await;
    let ch3 = app.create_chapter(&book, "Chapter Three").await;

    // Attach the link to "reader" at creation so /api/shared-books has something
    // to list once we log in as them.
    let link = app
        .post(
            &format!("/api/books/{book}/beta-links"),
            &json!({ "reader_name": "Reader", "username": "author" }),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED, "{}", link.json);
    let token = link.json["token"].as_str().unwrap().to_string();

    // No progress yet → everything unread.
    let shared = app.get("/api/shared-books").await;
    assert_eq!(shared.status, StatusCode::OK, "{}", shared.json);
    let entry = &shared.json.as_array().unwrap()[0];
    assert_eq!(entry["chapter_count"], 3);
    assert_eq!(entry["unread_count"], 3);

    // Progress partway (read through chapter 1 of 3) → 2 remain.
    let prog = app
        .put(
            &format!("/api/beta/{token}/progress"),
            &json!({ "chapter_id": ch1, "page": 0 }),
        )
        .await;
    assert_eq!(prog.status, StatusCode::OK, "{}", prog.json);

    let shared = app.get("/api/shared-books").await;
    let entry = &shared.json.as_array().unwrap()[0];
    assert_eq!(entry["chapter_count"], 3);
    assert_eq!(entry["unread_count"], 2);

    // Progress at the final chapter → 0 remain.
    let prog = app
        .put(
            &format!("/api/beta/{token}/progress"),
            &json!({ "chapter_id": ch3, "page": 0 }),
        )
        .await;
    assert_eq!(prog.status, StatusCode::OK, "{}", prog.json);

    let shared = app.get("/api/shared-books").await;
    let entry = &shared.json.as_array().unwrap()[0];
    assert_eq!(entry["chapter_count"], 3);
    assert_eq!(entry["unread_count"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_feedback_roundtrip() {
    let mut app = TestApp::new().await;
    let (book, ch1, _ch2, token) = setup_beta(&mut app).await;

    // Reader submits feedback on the allowed chapter.
    let fb = app
        .post(
            &format!("/api/beta/{token}/feedback"),
            &json!({
                "chapter_id": ch1,
                "selected_text": "some prose",
                "context_block": "the paragraph",
                "comment": "I love this line"
            }),
        )
        .await;
    assert_eq!(fb.status, StatusCode::CREATED, "{}", fb.json);
    let fb_id = fb.json["id"].as_str().unwrap().to_string();

    // Author sees it.
    let list = app.get(&format!("/api/books/{book}/feedback")).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list
        .json
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["id"] == fb_id && f["comment"] == "I love this line"));

    // Author replies.
    let reply = app
        .post(
            &format!("/api/books/{book}/feedback/{fb_id}/replies"),
            &json!({ "content": "Thank you!" }),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);

    // Resolve it.
    let res = app
        .put(
            &format!("/api/books/{book}/feedback/{fb_id}/resolve"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
}

// ── Updating a link is a patch ──────────────────────────────────────────────

/// An author with a link that has everything a save could lose: a username, a chapter
/// limit and a pinned copy. Returns (book, link id).
async fn setup_full_link(app: &mut TestApp) -> (String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("Shared Novel").await;
    app.create_chapter(&book, "Chapter One").await;
    let link = app
        .post(
            &format!("/api/books/{book}/beta-links"),
            &json!({ "reader_name": "Reader", "username": "author",
                     "max_chapter_index": 0, "pinned_commit": "HEAD" }),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED, "{}", link.json);
    let id = link.json["id"].as_str().unwrap().to_string();
    (book, id)
}

async fn update(app: &mut TestApp, book: &str, id: &str, body: serde_json::Value) -> serde_json::Value {
    let r = app.put(&format!("/api/books/{book}/beta-links/{id}"), &body).await;
    assert_eq!(r.status, StatusCode::OK, "{body}: {}", r.json);
    let links = app.get(&format!("/api/books/{book}/beta-links")).await;
    links.json[0].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_other_fields_keeps_what_the_request_does_not_mention() {
    let mut app = TestApp::new().await;
    let (book, id) = setup_full_link(&mut app).await;

    for body in [json!({ "reader_name": "Renamed" }), json!({ "active": false }), json!({ "active": true })] {
        let link = update(&mut app, &book, &id, body.clone()).await;
        assert_eq!(link["username"], "author", "{body}");
        assert_eq!(link["max_chapter_index"], 0, "{body}");
        assert!(link["pinned_commit"].is_string(), "{body}: {link}");
    }
}

/// Clients installed before this fix send every field, `null` for what did not change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_clients_nulls_keep_the_username_and_the_pin() {
    let mut app = TestApp::new().await;
    let (book, id) = setup_full_link(&mut app).await;

    // Its pause and resume.
    for active in [false, true] {
        let body = json!({ "reader_name": null, "max_chapter_index": null, "active": active,
                           "pinned_commit": null, "username": null });
        let link = update(&mut app, &book, &id, body).await;
        assert_eq!(link["active"], active);
        assert_eq!(link["username"], "author");
        assert_eq!(link["max_chapter_index"], 0);
        assert!(link["pinned_commit"].is_string(), "{link}");
    }

    // Its dialog save, which always says the limit (null: all chapters).
    let body = json!({ "reader_name": "Renamed", "max_chapter_index": null, "active": null,
                       "pinned_commit": null, "username": null });
    let link = update(&mut app, &book, &id, body).await;
    assert_eq!(link["reader_name"], "Renamed");
    assert!(link["max_chapter_index"].is_null(), "{link}");
    assert_eq!(link["username"], "author");
    assert!(link["pinned_commit"].is_string(), "{link}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_clear_still_clears() {
    let mut app = TestApp::new().await;
    let (book, id) = setup_full_link(&mut app).await;

    // What the dialog sends now: only what it means.
    let body = json!({ "reader_name": "Reader", "max_chapter_index": null,
                       "pinned_commit": null, "username": null });
    let link = update(&mut app, &book, &id, body).await;
    assert!(link["username"].is_null(), "{link}");
    assert!(link["user_id"].is_null(), "{link}");
    assert!(link["max_chapter_index"].is_null(), "{link}");
    assert!(link["pinned_commit"].is_null(), "{link}");
}
