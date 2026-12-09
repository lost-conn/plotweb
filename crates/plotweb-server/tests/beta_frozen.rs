//! Beta readers from the canonical store, and frozen pins (phase F, slice F4).
//!
//! Live links used to read git's working tree and pinned links git at a commit. Now a
//! live link reads the canonical store and a pinned link a frozen copy written when
//! the pin was made; links pinned before F4 are converted from git once.

mod common;

use axum::http::StatusCode;
use common::TestApp;
use plotweb_crdt::BodyKind;
use plotweb_server::rhype::{quote, Fields};
use serde_json::json;

/// A cut-over book with two chapters.
async fn book(app: &mut TestApp) -> (String, String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("Shared Novel").await;
    app.cut_over(&book).await;
    let a = app.create_chapter(&book, "One").await;
    let b = app.create_chapter(&book, "Two").await;
    (book, a, b)
}

/// A body written into the canonical store only, as a device's sync would.
fn canonical_body(app: &TestApp, chapter: &str, content: &str) {
    plotweb_server::sync::apply_body_content(
        app.crdt_dir(),
        &format!("chapter:{chapter}"),
        "chapter",
        content,
        BodyKind::Chapter,
    )
    .expect("canonical body write");
}

/// Create a link; returns (link id, token, pinned_commit).
async fn link(app: &mut TestApp, book: &str, body: serde_json::Value) -> (String, String, Option<String>) {
    let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "create link: {}", r.json);
    (
        r.json["id"].as_str().unwrap().to_string(),
        r.json["token"].as_str().unwrap().to_string(),
        r.json["pinned_commit"].as_str().map(str::to_string),
    )
}

async fn reader_text(app: &mut TestApp, token: &str, chapter: &str) -> (StatusCode, String) {
    let r = app.get(&format!("/api/beta/{token}/chapters/{chapter}")).await;
    (r.status, r.json["content"].as_str().unwrap_or_default().to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_link_reads_the_canonical_copy() {
    let mut app = TestApp::new().await;
    let (book, a, _) = book(&mut app).await;
    let (_, token, _) = link(&mut app, &book, json!({ "reader_name": "Rae" })).await;
    canonical_body(&app, &a, "<p>written on the phone</p>");
    let git = app.state().books.get_chapter(&book, &a).await.unwrap();
    assert!(!git.content.contains("phone"), "precondition: git has not caught up");

    let (status, text) = reader_text(&mut app, &token, &a).await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("written on the phone"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_link_lists_a_chapter_only_the_canonical_copy_has() {
    let mut app = TestApp::new().await;
    let (book, _, b) = book(&mut app).await;
    let (_, token, _) = link(&mut app, &book, json!({ "reader_name": "Rae" })).await;
    // Rename through the canonical structure only — the view must follow it.
    plotweb_server::sync::edit_structure(app.crdt_dir(), &book, |s| {
        s.chapters.iter_mut().find(|(id, _)| id == &b).unwrap().1 = "Renamed".into();
        Ok::<_, ()>(Vec::new())
    })
    .unwrap();
    let view = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(view.status, StatusCode::OK);
    assert_eq!(view.json["chapters"][1]["title"], "Renamed", "{}", view.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_freezes_the_book_as_it_was() {
    let mut app = TestApp::new().await;
    let (book, a, _) = book(&mut app).await;
    canonical_body(&app, &a, "<p>first draft</p>");
    let (_, token, pinned) =
        link(&mut app, &book, json!({ "reader_name": "Rae", "pinned_commit": "HEAD" })).await;
    let pinned = pinned.expect("pinned");
    assert_eq!(pinned.len(), 40, "a commit-width marker: {pinned}");
    assert!(pinned.chars().all(|c| c.is_ascii_hexdigit()), "{pinned}");

    // The author keeps writing: the canonical copy and the structure move on.
    canonical_body(&app, &a, "<p>second draft</p>");
    app.put(&format!("/api/books/{book}/chapters/{a}"), &json!({ "title": "One, revised" }))
        .await;

    let (status, text) = reader_text(&mut app, &token, &a).await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("first draft"), "the pinned reader keeps the old text: {text}");
    let view = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(view.json["chapters"][0]["title"], "One", "{}", view.json);

    // A chapter added after the pin is not part of the pinned book.
    let c = app.create_chapter(&book, "Three").await;
    let (status, _) = reader_text(&mut app, &token, &c).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinning_and_unpinning_an_existing_link() {
    let mut app = TestApp::new().await;
    let (book, a, _) = book(&mut app).await;
    let (id, token, _) = link(&mut app, &book, json!({ "reader_name": "Rae" })).await;
    canonical_body(&app, &a, "<p>at pin time</p>");

    let r = app
        .put(&format!("/api/books/{book}/beta-links/{id}"), &json!({ "pinned_commit": "HEAD" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    canonical_body(&app, &a, "<p>after the pin</p>");
    assert!(reader_text(&mut app, &token, &a).await.1.contains("at pin time"));

    let r = app
        .put(&format!("/api/books/{book}/beta-links/{id}"), &json!({ "pinned_commit": null }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(reader_text(&mut app, &token, &a).await.1.contains("after the pin"), "live again");
    assert!(plotweb_server::beta_frozen::read_frozen(app.state(), &id).await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frozen_pin_still_honours_the_chapter_limit() {
    let mut app = TestApp::new().await;
    let (book, a, b) = book(&mut app).await;
    let (_, token, _) = link(
        &mut app,
        &book,
        json!({ "reader_name": "Rae", "pinned_commit": "HEAD", "max_chapter_index": 0 }),
    )
    .await;
    assert_eq!(reader_text(&mut app, &token, &a).await.0, StatusCode::OK);
    assert_eq!(reader_text(&mut app, &token, &b).await.0, StatusCode::FORBIDDEN);
    let view = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(view.json["chapters"].as_array().unwrap().len(), 1, "{}", view.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_author_cannot_pin_another_books_link() {
    let mut app = TestApp::new().await;
    let (book, _, _) = book(&mut app).await;
    let (id, _, _) = link(&mut app, &book, json!({ "reader_name": "Rae" })).await;
    let other = app.create_book("Another").await;

    let r = app
        .put(&format!("/api/books/{other}/beta-links/{id}"), &json!({ "pinned_commit": "HEAD" }))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(plotweb_server::beta_frozen::read_frozen(app.state(), &id).await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pre_f4_git_pin_is_served_from_git_then_frozen_once() {
    let mut app = TestApp::new().await;
    let (book, a, _) = book(&mut app).await;
    // The git era: content committed to git, the link pinned to that commit.
    let r = app
        .put(&format!("/api/books/{book}/chapters/{a}"), &json!({ "content": "<p>git era text</p>" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let commit = app.state().books.get_head_oid(&book).await.unwrap();
    let (id, token, _) = link(&mut app, &book, json!({ "reader_name": "Rae" })).await;
    app.state()
        .rhype
        .exec(format!(
            "BetaLink.filter(.uuid == {}).update({})",
            quote(&id),
            Fields::new().str("pinned_commit", &commit).render()
        ))
        .await
        .unwrap();
    canonical_body(&app, &a, "<p>much later</p>");

    // Before conversion: git at the commit.
    assert!(reader_text(&mut app, &token, &a).await.1.contains("git era"));

    let first = plotweb_server::beta_frozen::convert_git_pins(app.state()).await;
    assert_eq!((first.pinned, first.converted, first.failed), (1, 1, 0), "{first:?}");
    let frozen = plotweb_server::beta_frozen::read_frozen(app.state(), &id).await.unwrap();
    assert_eq!(frozen.source, format!("git:{commit}"));
    assert!(reader_text(&mut app, &token, &a).await.1.contains("git era"), "same text after");

    let links = app.get(&format!("/api/books/{book}/beta-links")).await;
    assert_eq!(links.json[0]["pinned_commit"], commit.as_str(), "the commit is kept");

    let second = plotweb_server::beta_frozen::convert_git_pins(app.state()).await;
    assert_eq!((second.converted, second.already), (0, 1), "idempotent: {second:?}");
}
