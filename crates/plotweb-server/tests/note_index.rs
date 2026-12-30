//! A note's link index, derived again on the server from the note's synced text
//! (`note_index`). A device that stored the text but never delivered the index (a reload
//! within its save's delay) must not leave the book without the note's edges.

use crate::common;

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

/// How many times the book's project has been written in this process.
fn writes(book: &str) -> u64 {
    sync::project_writes(&projects::doc_id(book))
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
    let (written, reads) = (writes(&book), app.state().note_index.body_reads());
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    // It was looked at (the text read and derived), and found in step: nothing written.
    assert_eq!(app.state().note_index.body_reads(), reads + 1, "the note's text was read and derived");
    assert_eq!(writes(&book), written, "an index in step is not written");
    assert_eq!(sync::canonical_snapshot(app.crdt_dir(), &projects::doc_id(&book)).unwrap(), before);
    assert!(names(&links(&mut app, &book, &note).await, "chapter", &chapter));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapters_quiet_moment_never_reads_its_text_or_writes_the_project() {
    let (mut app, book, chapter, note) = book(true).await;
    let chapter_doc = body_of(&app, &book, &chapter);
    let note_doc = body_of(&app, &book, &note);
    // A second note whose stored index resolves a chapter this copy does not have (a
    // device made it; its structure has not arrived): a relink would unresolve it, so any
    // write of the project through the usual path would show here.
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Elsewhere", "parent_id": null, "color": null }))
        .await;
    assert!(r.status.is_success(), "{}: {}", r.status, r.json);
    let other = r.json["id"].as_str().unwrap().to_string();
    let resolved = plotweb_common::NoteLinks {
        mentions: vec![plotweb_common::NoteLink {
            text: "Ghost".into(),
            target: LinkTarget::Chapter,
            id: Some("c-not-here-yet".into()),
        }],
        ..Default::default()
    };
    edit_project(&app, &book, |p| {
        p.change(|p| {
            p.set_fields(&plotweb_common::tree::NodeId::from(other.as_str()), |r| {
                r.facets.links = Some(resolved.clone())
            })
        })
        .unwrap();
    });

    type_into(&mut app, &book, &chapter_doc, "the siege of @The-siege").await;
    let (written, loads, reads) =
        (writes(&book), app.state().note_index.project_loads(), app.state().note_index.body_reads());
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    assert_eq!(writes(&book), written, "a chapter's quiet moment never writes the project");
    assert_eq!(app.state().note_index.project_loads(), loads + 1, "the project was read to learn whose body it is");
    assert_eq!(app.state().note_index.body_reads(), reads, "a chapter's text is never read");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().record(&chapter).unwrap().facets.links, None);
    assert_eq!(project.tree().record(&note).unwrap().facets.links, None);
    assert_eq!(project.tree().record(&other).unwrap().facets.links, Some(resolved.clone()));

    // Known now, while the project has not moved: not even the project is read next time.
    type_into(&mut app, &book, &chapter_doc, "the siege of @The-siege, again").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    assert_eq!(app.state().note_index.project_loads(), loads + 1, "no project read for a known chapter");
    assert_eq!(writes(&book), written);

    // The same flush does derive a note's index (so the zeros above are the guard's), and
    // writes that note's index only: the other note keeps what its device resolved.
    type_into(&mut app, &book, &note_doc, "dramatised in @Three-Doors").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    assert_eq!(writes(&book), written + 1);
    assert!(names(&links(&mut app, &book, &note).await, "chapter", &chapter));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().record(&other).unwrap().facets.links, Some(resolved));
    assert_eq!(project.tree().record(&chapter).unwrap().facets.links, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_not_served_from_its_project_is_left_alone() {
    let (mut app, book, chapter, note) = book(false).await;
    let doc = format!("note:{note}");
    // A `book:`-served book: its device writes the index into `book:` itself.
    let content = common::paragraph_doc("dramatised in @Three-Doors");
    common::write_body(&app, &book, &doc, &content);
    let book_doc = format!("book:{book}");
    let before = sync::canonical_snapshot(app.crdt_dir(), &book_doc).unwrap();
    app.state().note_index.mark(&book, &doc);
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 0);
    assert!(projects::load_blocking(app.crdt_dir(), &book).unwrap().is_none(), "no project made");
    assert_eq!(app.state().note_index.project_loads(), 0, "nothing read");
    assert_eq!(app.state().note_index.body_reads(), 0);
    assert_eq!(sync::canonical_snapshot(app.crdt_dir(), &book_doc).unwrap(), before, "book: untouched");

    // Served from its project, the same body's index is derived: the zeros were the guard's.
    app.flag_projects("*");
    app.state().note_index.mark(&book, &doc);
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    assert!(names(&links(&mut app, &book, &note).await, "chapter", &chapter));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_books_pending_bodies_are_dropped() {
    let (mut app, book, _chapter, note) = book(true).await;
    let doc = body_of(&app, &book, &note);
    // Another book of the same author, with a note waiting too.
    let kept = app.create_book("Kept").await;
    let kept_chapter = app.create_chapter(&kept, "Three Doors").await;
    let r = app
        .post(&format!("/api/books/{kept}/notes"), &json!({ "title": "Kept note", "parent_id": null, "color": null }))
        .await;
    assert!(r.status.is_success(), "{}: {}", r.status, r.json);
    let kept_note = r.json["id"].as_str().unwrap().to_string();
    let kept_doc = body_of(&app, &kept, &kept_note);

    type_into(&mut app, &book, &doc, "dramatised in @Three-Doors").await;
    type_into(&mut app, &kept, &kept_doc, "dramatised in @Three-Doors").await;
    assert_eq!(app.state().note_index.len(), 2);
    let r = app.delete(&format!("/api/books/{book}")).await;
    assert!(r.status.is_success(), "{}", r.status);
    assert_eq!(app.state().note_index.len(), 1, "the deleted book's body is dropped, the other kept");

    let loads = app.state().note_index.project_loads();
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    assert_eq!(app.state().note_index.project_loads(), loads + 1, "only the kept book's project was read");
    assert!(names(&links(&mut app, &kept, &kept_note).await, "chapter", &kept_chapter));
}

/// Whether node `id`'s index, in the stored project, has an `@` edge to `chapter` (a
/// chapter-local note is not in REST's notes list).
fn points_at_chapter(app: &TestApp, book: &str, id: &str, chapter: &str) -> bool {
    let (project, _) = projects::load_blocking(app.crdt_dir(), book).unwrap().unwrap();
    let links = project.tree().record(id).expect("the node").facets.links.clone();
    links.is_some_and(|l| l.mentions.iter().any(|e| e.points_at(LinkTarget::Chapter, chapter)))
}

/// A restore puts a note's text back but carries no link index: the bodies it rewrote are
/// derived again, as after a synced update.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_brought_back_by_a_restore_gets_its_index_again() {
    let (mut app, book, chapter, _note) = book(true).await;
    // A chapter-local note (role-less, excluded, inside the manuscript): written in the
    // note editor, and part of every checkpoint.
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| {
            plotweb_crdt::project::binder::create(
                p,
                "margin",
                "Margin",
                &chapter,
                0,
                plotweb_crdt::project::binder::NewNode::Note,
            )
            .map(|_| ())
        })
        .unwrap();
    });
    let doc = body_of(&app, &book, "margin");

    type_into(&mut app, &book, &doc, "seen from @Three-Doors").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    assert!(points_at_chapter(&app, &book, "margin", &chapter));
    plotweb_server::checkpoint::flush(app.state(), Duration::ZERO, Duration::ZERO).await;
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let version = r.json.as_array().unwrap().iter().find_map(|e| {
        let oid = e["oid"].as_str()?;
        oid.starts_with("cp-").then(|| oid.to_string())
    });
    let version = version.expect("a checkpoint with the sigil");

    type_into(&mut app, &book, &doc, "seen from nowhere").await;
    assert_eq!(note_index::flush(app.state(), Duration::ZERO).await, 1);
    plotweb_server::checkpoint::flush(app.state(), Duration::ZERO, Duration::ZERO).await;
    assert!(!points_at_chapter(&app, &book, "margin", &chapter));
    assert!(app.state().note_index.is_empty());

    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(app.state().note_index.len() >= 1, "the restored note's body was marked");
    note_index::flush(app.state(), Duration::ZERO).await;
    assert!(points_at_chapter(&app, &book, "margin", &chapter), "the index is derived again");
}
