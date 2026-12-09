//! Canonical metadata reads (phase F, slice F3).
//!
//! Before F3, a cut-over book's titles and order came from the canonical store but
//! everything else a list shows — bodies, word counts, timestamps, and whether a
//! chapter or note exists at all — still came from git, which lags the canonical copy
//! by the mirror's debounce. Each test makes the canonical copy move without git (a
//! device's sync, or a direct canonical body write standing in for one), checks git
//! has **not** caught up, and then reads through the API.

mod common;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use automerge::transaction::Transactable;
use automerge::{AutoCommit, ObjId, ReadDoc, ROOT};
use axum::http::StatusCode;
use common::TestApp;
use plotweb_crdt::BodyKind;
use serde_json::json;

/// A device holding the book's structure document, kept in step over sync.
struct BookDevice {
    doc: AutoCommit,
    uri: String,
}

impl BookDevice {
    async fn pull(app: &mut TestApp, book_id: &str) -> Self {
        let mut device = BookDevice {
            doc: AutoCommit::new(),
            uri: format!("/api/books/{book_id}/sync/book:{book_id}"),
        };
        device.sync(app).await;
        assert!(device.doc.get(ROOT, "chapters").unwrap().is_some());
        device
    }

    async fn sync(&mut self, app: &mut TestApp) {
        let mut state = SyncState::new();
        for _ in 0..20 {
            let Some(msg) = self.doc.sync().generate_sync_message(&mut state) else {
                return;
            };
            let (status, reply) = app.post_bytes(&self.uri, &msg.encode()).await;
            assert_eq!(status, StatusCode::OK, "sync round failed");
            if reply.is_empty() {
                return;
            }
            let reply = SyncMessage::decode(&reply).expect("decodable reply");
            self.doc
                .sync()
                .receive_sync_message(&mut state, reply)
                .expect("integrate reply");
        }
        panic!("sync did not converge");
    }

    fn obj(&self, parent: &ObjId, key: &str) -> ObjId {
        self.doc.get(parent, key).unwrap().expect(key).1
    }

    fn set_title(&mut self, title: &str) {
        let meta = self.obj(&ROOT, "meta");
        self.doc.put(&meta, "title", title).unwrap();
    }

    fn append_chapter(&mut self, id: &str, title: &str) {
        let (list, titles) = (self.obj(&ROOT, "chapters"), self.obj(&ROOT, "chapter_titles"));
        let at = self.doc.length(&list);
        self.doc.insert(&list, at, id).unwrap();
        self.doc.put(&titles, id, title).unwrap();
    }

    fn add_root_note(&mut self, id: &str, title: &str) {
        let notes = self.obj(&ROOT, "notes");
        let (titles, root) = (self.obj(&notes, "titles"), self.obj(&notes, "root_order"));
        self.doc.put(&titles, id, title).unwrap();
        let at = self.doc.length(&root);
        self.doc.insert(&root, at, id).unwrap();
    }
}

/// A cut-over book with one chapter.
async fn cut_over_book(app: &mut TestApp) -> (String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("Canonical Reads").await;
    app.cut_over(&book).await;
    let chapter = app.create_chapter(&book, "Alpha").await;
    (book, chapter)
}

/// Write a body into the canonical store only, as a device's sync would: git is not
/// touched until the mirror runs, and tests never run the mirror.
fn write_canonical_body(app: &TestApp, doc_id: &str, doc_type: &str, content: &str, kind: BodyKind) {
    plotweb_server::sync::apply_body_content(app.crdt_dir(), doc_id, doc_type, content, kind)
        .expect("canonical body write");
}

const EDITED: &str = "<p>one two three four five six seven</p>";

#[tokio::test]
async fn chapter_list_and_get_serve_the_canonical_body_and_count() {
    let mut app = TestApp::new().await;
    let (book, chapter) = cut_over_book(&mut app).await;
    write_canonical_body(&app, &format!("chapter:{chapter}"), "chapter", EDITED, BodyKind::Chapter);

    let git = app.state().books.get_chapter(&book, &chapter).await.unwrap();
    assert_eq!(git.word_count, 0, "precondition: git has not caught up");

    let list = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(list.status, StatusCode::OK);
    let listed = &list.json[0];
    assert!(listed["content"].as_str().unwrap().contains("seven"), "{listed}");
    assert_eq!(listed["word_count"], 7, "{listed}");

    let one = app.get(&format!("/api/books/{book}/chapters/{chapter}")).await;
    assert_eq!(one.status, StatusCode::OK);
    assert_eq!(one.json["word_count"], 7, "{}", one.json);
}

#[tokio::test]
async fn book_word_count_and_updated_at_follow_the_canonical_bodies() {
    let mut app = TestApp::new().await;
    let (book, chapter) = cut_over_book(&mut app).await;
    let before = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(before.json["word_count"], 0);

    // Stamps have one-second resolution; make sure the edit lands in a later second.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    write_canonical_body(&app, &format!("chapter:{chapter}"), "chapter", EDITED, BodyKind::Chapter);

    let after = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(after.status, StatusCode::OK);
    assert_eq!(after.json["word_count"], 7, "{}", after.json);
    assert!(
        after.json["updated_at"].as_str().unwrap() > before.json["updated_at"].as_str().unwrap(),
        "a chapter edit should move the book's updated_at: {} -> {}",
        before.json["updated_at"],
        after.json["updated_at"]
    );

    // The dashboard list agrees with the book page.
    let list = app.get("/api/books").await;
    let row = list.json.as_array().unwrap().iter().find(|b| b["id"] == book).unwrap();
    assert_eq!(row["word_count"], 7, "{row}");
    assert_eq!(row["updated_at"], after.json["updated_at"]);
}

#[tokio::test]
async fn book_list_and_get_serve_a_device_title_git_has_not_heard_of() {
    let mut app = TestApp::new().await;
    let (book, _) = cut_over_book(&mut app).await;
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.set_title("Renamed On The Phone");
    device.sync(&mut app).await;
    assert_eq!(
        app.state().books.get_book(&book).await.unwrap().title,
        "Canonical Reads",
        "precondition: git has not caught up"
    );

    let list = app.get("/api/books").await;
    let row = list.json.as_array().unwrap().iter().find(|b| b["id"] == book).unwrap();
    assert_eq!(row["title"], "Renamed On The Phone", "{row}");
    let one = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(one.json["title"], "Renamed On The Phone");
}

#[tokio::test]
async fn a_chapter_only_the_canonical_copy_has_can_be_read() {
    let mut app = TestApp::new().await;
    let (book, _) = cut_over_book(&mut app).await;
    let new_id = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.append_chapter(&new_id, "Written Offline");
    device.sync(&mut app).await;
    write_canonical_body(&app, &format!("chapter:{new_id}"), "chapter", EDITED, BodyKind::Chapter);
    assert!(
        app.state().books.get_chapter(&book, &new_id).await.is_err(),
        "precondition: git has not caught up"
    );

    let one = app.get(&format!("/api/books/{book}/chapters/{new_id}")).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.json);
    assert_eq!(one.json["title"], "Written Offline");
    assert_eq!(one.json["sort_order"], 1);
    assert_eq!(one.json["word_count"], 7);
}

#[tokio::test]
async fn a_chapter_deleted_on_a_device_is_gone_before_git_drops_it() {
    let mut app = TestApp::new().await;
    let (book, chapter) = cut_over_book(&mut app).await;
    let mut device = BookDevice::pull(&mut app, &book).await;
    let list = device.obj(&ROOT, "chapters");
    device.doc.delete(&list, 0).unwrap();
    device.sync(&mut app).await;
    assert!(app.state().books.get_chapter(&book, &chapter).await.is_ok(), "precondition");

    let one = app.get(&format!("/api/books/{book}/chapters/{chapter}")).await;
    assert_eq!(one.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn notes_serve_canonical_bodies_and_device_created_notes() {
    let mut app = TestApp::new().await;
    let (book, _) = cut_over_book(&mut app).await;
    let made = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Mira" }))
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.json);
    let note = made.id();
    write_canonical_body(&app, &format!("note:{note}"), "note", "<p>tall and patient</p>", BodyKind::Note);

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.add_root_note(&offline, "Harbour");
    device.sync(&mut app).await;
    assert!(app.state().books.get_note(&book, &offline).await.is_err(), "precondition");

    let list = app.get(&format!("/api/books/{book}/notes")).await;
    let notes = list.json["notes"].as_array().unwrap();
    let mira = notes.iter().find(|n| n["id"] == note).unwrap();
    assert!(mira["content"].as_str().unwrap().contains("patient"), "{mira}");
    assert!(notes.iter().any(|n| n["id"] == offline.as_str()), "{}", list.json);

    let one = app.get(&format!("/api/books/{book}/notes/{offline}")).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.json);
    assert_eq!(one.json["title"], "Harbour");
}

#[tokio::test]
async fn export_reads_the_canonical_copy() {
    let mut app = TestApp::new().await;
    let (book, chapter) = cut_over_book(&mut app).await;
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.set_title("Exported Title");
    device.sync(&mut app).await;
    write_canonical_body(&app, &format!("chapter:{chapter}"), "chapter", EDITED, BodyKind::Chapter);

    let uri = format!("/api/books/{book}/export?format=markdown");
    let (status, bytes) = app.get_bytes(&uri).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("seven"), "the canonical body: {text}");
    // Markdown leaves the book title out of the file; it names the file instead.
    let (_, headers) = app.get_bytes_with_headers(&uri).await;
    let disposition = headers["content-disposition"].to_str().unwrap();
    assert!(disposition.contains("exported-title"), "{disposition}");
}

#[tokio::test]
async fn saves_stamp_times_and_an_unchanged_save_leaves_them() {
    let mut app = TestApp::new().await;
    let (_, chapter) = cut_over_book(&mut app).await;
    let doc_id = format!("chapter:{chapter}");
    write_canonical_body(&app, &doc_id, "chapter", EDITED, BodyKind::Chapter);
    let (created, updated) = plotweb_server::sync::doc_times(app.crdt_dir(), &doc_id).unwrap();
    let (created, updated) = (created.expect("created_at"), updated.expect("updated_at"));

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    write_canonical_body(&app, &doc_id, "chapter", EDITED, BodyKind::Chapter);
    let same = plotweb_server::sync::doc_times(app.crdt_dir(), &doc_id).unwrap();
    assert_eq!(same, (Some(created.clone()), Some(updated.clone())), "nothing changed");

    write_canonical_body(&app, &doc_id, "chapter", "<p>different now</p>", BodyKind::Chapter);
    let (c2, u2) = plotweb_server::sync::doc_times(app.crdt_dir(), &doc_id).unwrap();
    assert_eq!(c2.as_deref(), Some(created.as_str()), "created_at never moves");
    assert!(u2.unwrap() > updated, "a content change moves updated_at");
}

#[tokio::test]
async fn the_times_backfill_fills_only_what_is_missing_and_is_idempotent() {
    let mut app = TestApp::new().await;
    let (book, chapter) = cut_over_book(&mut app).await;
    let doc_id = format!("chapter:{chapter}");
    write_canonical_body(&app, &doc_id, "chapter", EDITED, BodyKind::Chapter);

    // Strip the stamps, as on a document that predates F3.
    let path = app
        .crdt_dir()
        .join(format!("{doc_id}/manifest").replace(':', "%3A").replace('/', "%2F"));
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("manifest file")).unwrap();
    let kept_updated = manifest["updated_at"].clone();
    manifest.as_object_mut().unwrap().remove("created_at");
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let first = plotweb_server::doc_times::backfill_times(app.state()).await;
    assert!(first.filled >= 1, "{first:?}");
    let git = app.state().books.get_chapter(&book, &chapter).await.unwrap();
    let (created, updated) = plotweb_server::sync::doc_times(app.crdt_dir(), &doc_id).unwrap();
    assert_eq!(created.as_deref(), Some(git.created_at.as_str()), "filled from git");
    assert_eq!(
        updated.as_deref(),
        kept_updated.as_str(),
        "a stamp the manifest already had is never overwritten"
    );

    let second = plotweb_server::doc_times::backfill_times(app.state()).await;
    assert_eq!(second.filled, 0, "{second:?}");
}
