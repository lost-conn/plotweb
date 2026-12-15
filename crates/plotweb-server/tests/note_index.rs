//! A note's link index, derived again on the server from the note's synced text
//! (`note_index`). A device that stored the text but never delivered the index (a reload
//! within its save's delay) must not leave the book without the note's edges.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{edit_project, TestApp, SCHEMA_2_CLIENT};
use plotweb_common::LinkTarget;
use plotweb_server::note_index::{self, Reindexed};
use plotweb_server::{projects, sync};
use serde_json::{json, Value};

/// A project-backed (or, with `project == false`, a `book:`-served) book with a chapter
/// "Three Doors" and a note "The siege": `(app, book, chapter, note)`.
async fn book(project: bool) -> (TestApp, String, String, String) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects(if project { "*" } else { "" });
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Both Ways").await;
    let chapter = app.create_chapter(&book, "Three Doors").await;
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "The siege", "parent_id": null, "color": null }))
        .await;
    assert!(r.status.is_success(), "{}: {}", r.status, r.json);
    let note = r.json["id"].as_str().expect("a note id").to_string();
    (app, book, chapter, note)
}

/// The body document a node's record names in the book's project.
fn body_of(app: &TestApp, book: &str, node: &str) -> String {
    let (project, _) = projects::load_blocking(app.crdt_dir(), book).unwrap().expect("a project");
    let body = project.tree().record(node).expect("the node").body.clone();
    body.expect("the node names a body")
}

/// Push `text` into body `doc` the way a device's editor does: a yrs update over sync,
/// with no write of the project beside it.
async fn type_into(app: &mut TestApp, book: &str, doc: &str, text: &str) {
    let content = common::paragraph_doc(text);
    let update = match sync::canonical_snapshot(app.crdt_dir(), doc).unwrap() {
        Some(canonical) => plotweb_crdt::apply_content(&canonical, &content, plotweb_crdt::BodyKind::Note).unwrap(),
        None => plotweb_crdt::project_body(&content, plotweb_crdt::BodyKind::Note).unwrap(),
    };
    let (status, reply) = app.post_bytes(&format!("/api/books/{book}/sync/{doc}/update"), &update).await;
    assert_eq!(status, StatusCode::OK, "{doc} update: {}", String::from_utf8_lossy(&reply));
}

/// The note's index as REST serves it.
async fn links(app: &mut TestApp, book: &str, note: &str) -> Value {
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::OK);
    let notes = r.json["notes"].as_array().unwrap();
    let n = notes.iter().find(|n| n["id"] == note).expect("the note is listed");
    n["links"].clone()
}

fn names(links: &Value, kind: &str, id: &str) -> bool {
    links["mentions"]
        .as_array()
        .is_some_and(|m| m.iter().any(|e| e["target"] == kind && e["id"] == id))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_body_with_a_sigil_and_no_index_gets_its_index_on_the_server() {
    let (mut app, book, chapter, note) = book(true).await;
    let doc = body_of(&app, &book, &note);

    // The device's text arrives; its index never does.
    type_into(&mut app, &book, &doc, "dramatised in @Three-Doors").await;
    assert!(!names(&links(&mut app, &book, &note).await, "chapter", &chapter), "no index yet");
    assert_eq!(app.state().note_index.len(), 1, "the body update was marked");

    // Not before the body is quiet.
    assert_eq!(note_index::flush(app.state(), Duration::from_secs(3600)).await, 0);
    assert_eq!(app.state().note_index.len(), 1);

    // Once it is: the very index a device's save would have written.
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    let got = links(&mut app, &book, &note).await;
    assert!(names(&got, "chapter", &chapter), "{got}");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let device = plotweb_common::extract_note_links_in(
        &common::paragraph_doc("dramatised in @Three-Doors"),
        &plotweb_crdt::project::link_index(&project),
    );
    assert_eq!(
        project.tree().record(&note).unwrap().facets.links,
        Some(device),
        "the server derives exactly what a device's save does"
    );
    let edge = project.tree().record(&note).unwrap().facets.links.clone().unwrap();
    assert!(edge.mentions.iter().any(|e| e.points_at(LinkTarget::Chapter, &chapter)));

    // In step now: deriving again writes nothing.
    assert_eq!(note_index::reindex(app.state(), &book, &doc).await, Ok(Reindexed::Unchanged));
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);

    // The sigil deleted: the index goes with it, as a save would do.
    type_into(&mut app, &book, &doc, "no longer dramatised").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    assert!(!names(&links(&mut app, &book, &note).await, "chapter", &chapter));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_the_device_delivered_is_not_written_again() {
    let (mut app, book, chapter, note) = book(true).await;
    let doc = body_of(&app, &book, &note);
    let text = "dramatised in @Three-Doors";
    // The usual order: the device's save writes the index, its project push lands.
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| {
            plotweb_crdt::project::native::set_note_links(p, &note, &common::paragraph_doc(text))
        })
        .unwrap();
    });
    type_into(&mut app, &book, &doc, text).await;
    let before = sync::canonical_snapshot(app.crdt_dir(), &projects::doc_id(&book)).unwrap();
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    assert_eq!(sync::canonical_snapshot(app.crdt_dir(), &projects::doc_id(&book)).unwrap(), before);
    assert!(names(&links(&mut app, &book, &note).await, "chapter", &chapter));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapters_prose_is_never_scanned_for_sigils() {
    let (mut app, book, chapter, note) = book(true).await;
    let doc = body_of(&app, &book, &chapter);
    type_into(&mut app, &book, &doc, "the siege of @The-siege").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().record(&chapter).unwrap().facets.links, None);
    assert_eq!(project.tree().record(&note).unwrap().facets.links, None);

    // Known now, while the project has not moved: no project read at all next time.
    type_into(&mut app, &book, &doc, "the siege of @The-siege, again").await;
    assert_eq!(note_index::reindex(app.state(), &book, &doc).await, Ok(Reindexed::Unchanged));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_not_served_from_its_project_is_left_alone() {
    let (mut app, book, _chapter, note) = book(false).await;
    let doc = format!("note:{note}");
    // A `book:`-served book: its device writes the index into `book:` itself.
    let content = common::paragraph_doc("dramatised in @Three-Doors");
    common::write_body(&app, &book, &doc, &content);
    app.state().note_index.mark(&book, &doc);
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    assert!(projects::load_blocking(app.crdt_dir(), &book).unwrap().is_none(), "no project made");
    let _ = links(&mut app, &book, &note).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_books_pending_bodies_are_dropped() {
    let (mut app, book, _chapter, note) = book(true).await;
    let doc = body_of(&app, &book, &note);
    type_into(&mut app, &book, &doc, "dramatised in @Three-Doors").await;
    assert_eq!(app.state().note_index.len(), 1);
    let r = app.delete(&format!("/api/books/{book}")).await;
    assert!(r.status.is_success(), "{}", r.status);
    assert!(app.state().note_index.is_empty());
}
