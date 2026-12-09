//! Canonical-first structure writes (phase F, slice F2).
//!
//! Before F2, a REST structure write to a cut-over book wrote git and then copied git's
//! *whole* structure into the canonical `book:` document. Git lags the document by the
//! mirror's debounce, so anything a device had synced and the mirror had not yet carried
//! was reverted by the next unrelated write from the web, and a chapter git had not heard
//! of could not be renamed, reordered or deleted from the web at all.
//!
//! Each test sets up exactly that lag: a device edits the book document through sync,
//! the test checks git has **not** caught up (so the precondition is real), and then a
//! REST write lands.

mod common;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use automerge::transaction::Transactable;
use automerge::{AutoCommit, ObjId, ReadDoc, ROOT};
use axum::http::StatusCode;
use common::TestApp;
use serde_json::json;

/// A device holding the book's structure document, kept in step over sync.
struct BookDevice {
    doc: AutoCommit,
    uri: String,
}

impl BookDevice {
    /// Pull the canonical document, so later edits descend from it.
    async fn pull(app: &mut TestApp, book_id: &str) -> Self {
        let mut device = BookDevice {
            doc: AutoCommit::new(),
            uri: format!("/api/books/{book_id}/sync/book:{book_id}"),
        };
        device.sync(app).await;
        assert!(
            device.doc.get(ROOT, "chapters").unwrap().is_some(),
            "the device should hold the canonical book document"
        );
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

    fn list(&self) -> ObjId {
        self.doc.get(ROOT, "chapters").unwrap().expect("chapters").1
    }

    fn titles(&self) -> ObjId {
        self.doc.get(ROOT, "chapter_titles").unwrap().expect("titles").1
    }

    fn rename(&mut self, id: &str, title: &str) {
        let titles = self.titles();
        self.doc.put(&titles, id, title).unwrap();
    }

    fn notes(&self, key: &str) -> ObjId {
        let notes = self.doc.get(ROOT, "notes").unwrap().expect("notes").1;
        self.doc.get(&notes, key).unwrap().expect(key).1
    }

    fn rename_note(&mut self, id: &str, title: &str) {
        let titles = self.notes("titles");
        self.doc.put(&titles, id, title).unwrap();
    }

    /// File a new note at the end of the root, as a device's notes tree would.
    fn add_root_note(&mut self, id: &str, title: &str) {
        let (titles, root) = (self.notes("titles"), self.notes("root_order"));
        self.doc.put(&titles, id, title).unwrap();
        let at = self.doc.length(&root);
        self.doc.insert(&root, at, id).unwrap();
    }

    fn append(&mut self, id: &str, title: &str) {
        let (list, titles) = (self.list(), self.titles());
        let at = self.doc.length(&list);
        self.doc.insert(&list, at, id).unwrap();
        self.doc.put(&titles, id, title).unwrap();
    }
}

/// `(id, title)` in order, as the API serves them.
async fn chapters(app: &mut TestApp, book_id: &str) -> Vec<(String, String)> {
    let r = app.get(&format!("/api/books/{book_id}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK);
    r.json
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_string(),
                c["title"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The chapters git holds, in order — the mirror's copy.
async fn git_chapters(app: &TestApp, book_id: &str) -> Vec<(String, String)> {
    app.state()
        .books
        .list_chapters(book_id)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.id, c.title))
        .collect()
}

/// A cut-over book with two chapters and a canonical document.
async fn cut_over_book(app: &mut TestApp) -> (String, String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("Canonical First").await;
    app.cut_over(&book).await;
    let a = app.create_chapter(&book, "Alpha").await;
    let b = app.create_chapter(&book, "Beta").await;
    (book, a, b)
}

fn rename_req(title: &str) -> serde_json::Value {
    json!({ "title": title })
}

#[tokio::test]
async fn a_web_rename_does_not_revert_a_device_rename_of_another_chapter() {
    let mut app = TestApp::new().await;
    let (book, a, b) = cut_over_book(&mut app).await;

    let mut device = BookDevice::pull(&mut app, &book).await;
    device.rename(&a, "Alpha, revised on the train");
    device.sync(&mut app).await;
    assert_eq!(
        git_chapters(&app, &book).await[0].1,
        "Alpha",
        "precondition: git has not caught up with the device's rename"
    );

    let r = app
        .put(&format!("/api/books/{book}/chapters/{b}"), &rename_req("Beta, from the web"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);

    assert_eq!(
        chapters(&mut app, &book).await,
        vec![
            (a, "Alpha, revised on the train".to_string()),
            (b, "Beta, from the web".to_string()),
        ],
        "both renames survive: the web write changed only its own chapter"
    );
}

#[tokio::test]
async fn a_web_settings_change_does_not_revert_a_device_rename() {
    let mut app = TestApp::new().await;
    let (book, a, b) = cut_over_book(&mut app).await;

    let mut device = BookDevice::pull(&mut app, &book).await;
    device.rename(&a, "Renamed elsewhere");
    device.sync(&mut app).await;

    let r = app
        .put(&format!("/api/books/{book}"), &json!({ "description": "new blurb" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);

    assert_eq!(
        chapters(&mut app, &book).await,
        vec![(a, "Renamed elsewhere".to_string()), (b, "Beta".to_string())]
    );
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.json["description"], "new blurb");
}

#[tokio::test]
async fn a_chapter_created_on_a_device_can_be_renamed_from_the_web_before_git_has_it() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.append(&offline, "Written offline");
    device.sync(&mut app).await;
    assert!(
        !git_chapters(&app, &book).await.iter().any(|(id, _)| *id == offline),
        "precondition: git has never heard of this chapter"
    );

    let r = app
        .put(&format!("/api/books/{book}/chapters/{offline}"), &rename_req("Named on the web"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    assert!(
        chapters(&mut app, &book)
            .await
            .contains(&(offline, "Named on the web".to_string()))
    );
}

#[tokio::test]
async fn a_stale_reorder_keeps_a_chapter_it_did_not_know_about() {
    let mut app = TestApp::new().await;
    let (book, a, b) = cut_over_book(&mut app).await;

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.append(&offline, "Written offline");
    device.sync(&mut app).await;

    // A browser a sync behind swaps the two chapters it knows about.
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/reorder"),
            &json!({ "chapter_ids": [b.clone(), a.clone()] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);

    let ids: Vec<String> = chapters(&mut app, &book).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec![b, a, offline], "swapped, and the offline chapter kept its place");
}

#[tokio::test]
async fn a_chapter_created_on_a_device_can_be_deleted_from_the_web_before_git_has_it() {
    let mut app = TestApp::new().await;
    let (book, a, b) = cut_over_book(&mut app).await;

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.append(&offline, "Second thoughts");
    device.sync(&mut app).await;

    let r = app.delete(&format!("/api/books/{book}/chapters/{offline}")).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let ids: Vec<String> = chapters(&mut app, &book).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec![a, b]);
}

#[tokio::test]
async fn renaming_a_chapter_the_book_does_not_have_is_a_404() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/no-such-chapter"), &rename_req("Ghost"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// Git is still written as the mirror, so turning cutover off loses nothing.
#[tokio::test]
async fn web_structure_writes_still_reach_git() {
    let mut app = TestApp::new().await;
    let (book, a, b) = cut_over_book(&mut app).await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{a}"), &rename_req("Alpha Prime"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/reorder"),
            &json!({ "chapter_ids": [b.clone(), a.clone()] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        git_chapters(&app, &book).await,
        vec![(b, "Beta".to_string()), (a, "Alpha Prime".to_string())]
    );
}

// ── notes (F2b) ─────────────────────────────────────────────────────────────

async fn create_note(app: &mut TestApp, book: &str, title: &str, parent: Option<&str>) -> String {
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": title, "parent_id": parent }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json);
    r.json["id"].as_str().unwrap().to_string()
}

/// The notes list as the API serves it: `(titles by id, tree)`.
async fn notes(app: &mut TestApp, book: &str) -> (std::collections::BTreeMap<String, serde_json::Value>, serde_json::Value) {
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::OK);
    let by_id = r.json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap().to_string(), n.clone()))
        .collect();
    (by_id, r.json["tree"].clone())
}

#[tokio::test]
async fn a_web_note_edit_does_not_revert_a_device_chapter_rename() {
    let mut app = TestApp::new().await;
    let (book, a, _b) = cut_over_book(&mut app).await;
    let note = create_note(&mut app, &book, "Characters", None).await;

    let mut device = BookDevice::pull(&mut app, &book).await;
    device.rename(&a, "Alpha, from the device");
    device.sync(&mut app).await;

    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "title": "Cast" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    assert_eq!(chapters(&mut app, &book).await[0].1, "Alpha, from the device");
    assert_eq!(notes(&mut app, &book).await.0[&note]["title"], "Cast");
}

#[tokio::test]
async fn a_web_note_rename_does_not_revert_a_device_rename_of_another_note() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let n1 = create_note(&mut app, &book, "Places", None).await;
    let n2 = create_note(&mut app, &book, "People", None).await;

    let mut device = BookDevice::pull(&mut app, &book).await;
    device.rename_note(&n1, "Locations");
    device.sync(&mut app).await;

    let r = app
        .put(&format!("/api/books/{book}/notes/{n2}"), &json!({ "color": "teal" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let (by_id, _) = notes(&mut app, &book).await;
    assert_eq!(by_id[&n1]["title"], "Locations");
    assert_eq!(by_id[&n2]["color"], "teal");
}

#[tokio::test]
async fn a_note_filed_on_a_device_can_parent_move_and_delete_from_the_web() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let older = create_note(&mut app, &book, "Older", None).await;

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.add_root_note(&offline, "Written offline");
    device.sync(&mut app).await;

    // File a child under the note git has never heard of.
    let child = create_note(&mut app, &book, "Child", Some(&offline)).await;
    let (_, tree) = notes(&mut app, &book).await;
    assert_eq!(tree["children"][&offline], json!([child.clone()]));

    // Move it to the front of the root.
    let r = app
        .put(
            &format!("/api/books/{book}/notes/move"),
            &json!({ "note_id": offline, "new_parent_id": null, "index": 0 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let (_, tree) = notes(&mut app, &book).await;
    assert_eq!(tree["root_order"], json!([offline.clone(), older.clone()]));

    // Deleting it takes the child too.
    let r = app.delete(&format!("/api/books/{book}/notes/{offline}")).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let (by_id, tree) = notes(&mut app, &book).await;
    assert_eq!(by_id.keys().cloned().collect::<Vec<_>>(), vec![older.clone()]);
    assert_eq!(tree["root_order"], json!([older]));
}

#[tokio::test]
async fn moving_a_note_into_its_own_subtree_is_still_refused() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let parent = create_note(&mut app, &book, "Parent", None).await;
    let child = create_note(&mut app, &book, "Child", Some(&parent)).await;
    let r = app
        .put(
            &format!("/api/books/{book}/notes/move"),
            &json!({ "note_id": parent, "new_parent_id": child, "index": 0 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_stale_tree_save_keeps_a_note_filed_on_a_device() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let n1 = create_note(&mut app, &book, "One", None).await;
    let n2 = create_note(&mut app, &book, "Two", None).await;

    let offline = uuid::Uuid::new_v4().to_string();
    let mut device = BookDevice::pull(&mut app, &book).await;
    device.add_root_note(&offline, "Written offline");
    device.sync(&mut app).await;

    // A browser a sync behind swaps the two notes it knows and collapses nothing.
    let r = app
        .put(
            &format!("/api/books/{book}/notes/tree"),
            &json!({ "tree": { "root_order": [n2.clone(), n1.clone()], "children": {}, "collapsed": [] } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let (by_id, tree) = notes(&mut app, &book).await;
    assert!(by_id.contains_key(&offline));
    assert_eq!(tree["root_order"], json!([n2, n1, offline]));
}

#[tokio::test]
async fn renaming_a_note_re_points_the_links_that_name_it() {
    let mut app = TestApp::new().await;
    let (book, _a, _b) = cut_over_book(&mut app).await;
    let target = create_note(&mut app, &book, "Alice", None).await;
    let r = app
        .post(
            &format!("/api/books/{book}/notes"),
            &json!({ "title": "Scene" }),
        )
        .await;
    let scene = r.json["id"].as_str().unwrap().to_string();
    let body = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"$Alice meets $Bob"}]}]}"#;
    let r = app
        .put(&format!("/api/books/{book}/notes/{scene}"), &json!({ "content": body }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json);
    let refs = |n: &serde_json::Value| -> Vec<Option<String>> {
        n["links"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.get("id").and_then(|i| i.as_str()).map(str::to_string))
            .collect()
    };
    assert_eq!(refs(&notes(&mut app, &book).await.0[&scene]), vec![Some(target.clone()), None]);

    let r = app
        .put(&format!("/api/books/{book}/notes/{target}"), &json!({ "title": "Bob" }))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        refs(&notes(&mut app, &book).await.0[&scene]),
        vec![None, Some(target)],
        "$Alice names nothing now; $Bob is the renamed note"
    );
}
