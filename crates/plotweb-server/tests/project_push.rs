//! What a schema-2 client may push into a project document, how REST announces a
//! project-backed book, and the frozen `book:` the legacy replay reads (phase P, P3).
//!
//! Every refused push answers `409 {"error":"invalid_project_write"}` and leaves the
//! stored project byte-for-byte as it was.

use crate::common;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use automerge::transaction::Transactable;
use automerge::{ObjType, ReadDoc, ROOT};
use axum::http::StatusCode;
use common::{TestApp, SCHEMA_2_CLIENT};
use plotweb_common::tree::{self, Kind, Loc, NodeId, NodeRecord, PosKey};
use plotweb_crdt::project::{legacy_view, Project};
use plotweb_server::{owners, projects, sync};
use serde_json::{json, Value};

const SCHEMA_1_CLIENT: &str = "schema=1; version=0.1.0; platform=web; device=dev-old-1";

fn doc_json(text: &str) -> String {
    format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
    )
}

/// A frozen server, a schema-2 author, and a book with two chapters and a note, created
/// before it is flagged (as every production book is), then flagged and booted.
async fn project_book() -> (TestApp, String, Vec<String>, String) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Project Book").await;
    let one = app.create_chapter(&book, "One").await;
    let two = app.create_chapter(&book, "Two").await;
    let r = app
        .post(
            &format!("/api/books/{book}/notes"),
            &json!({ "title": "Cast", "parent_id": null, "color": null }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let note = r.id();
    app.flag_projects(&book);
    app.boot_projects().await;
    (app, book, vec![one, two], note)
}

/// The stored project's bytes (to show a refusal changed nothing).
fn stored(app: &TestApp, book: &str) -> Vec<u8> {
    sync::canonical_snapshot(app.crdt_dir(), &projects::doc_id(book))
        .expect("store")
        .expect("a project")
}

/// The device's copy: the canonical project, fetched as a client does.
async fn fetch(app: &mut TestApp, book: &str) -> Project {
    let doc = projects::doc_id(book);
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/sync/{doc}")).await;
    assert_eq!(status, StatusCode::OK);
    Project::load(&bytes).expect("a project document")
}

/// Sync `device` with the server until done or refused: the last status and reply.
///
/// As the real client does (`plotweb-web/src/sync.rs`, `round`): an exchange of at most
/// [`MAX_ROUNDS`] rounds with one sync state, and one that does not settle is started
/// again with a fresh state. The server is stateless, so a change its Bloom filter
/// wrongly claims to have (a false positive: about 1 exchange in 100, by the random change
/// hashes) is held back by the client's state as already sent, while the server, which
/// cannot apply its descendants without it, never keeps them: that exchange never
/// settles, and the next one, starting fresh, sends them.
async fn push(app: &mut TestApp, book: &str, device: &mut Project) -> (StatusCode, Vec<u8>) {
    const MAX_ROUNDS: usize = 12;
    const EXCHANGES: usize = 5;
    let uri = format!("/api/books/{book}/sync/{}", projects::doc_id(book));
    for exchange in 0..EXCHANGES {
        if exchange > 0 {
            eprintln!("push: exchange {exchange} did not settle; starting again with a fresh sync state");
        }
        let mut state = SyncState::new();
        let mut last = (StatusCode::OK, Vec::new());
        for _ in 0..MAX_ROUNDS {
            let Some(msg) = device.doc_mut().sync().generate_sync_message(&mut state) else {
                return last;
            };
            let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
            if status != StatusCode::OK || reply.is_empty() {
                return (status, reply);
            }
            device
                .doc_mut()
                .sync()
                .receive_sync_message(&mut state, SyncMessage::decode(&reply).unwrap())
                .unwrap();
            last = (status, reply);
        }
    }
    panic!("sync did not converge in {EXCHANGES} exchanges");
}

/// Push `edit` made on a fresh copy and assert it is refused whole.
async fn assert_refused(app: &mut TestApp, book: &str, what: &str, edit: impl FnOnce(&mut Project)) {
    let before = stored(app, book);
    let mut device = fetch(app, book).await;
    edit(&mut device);
    device.doc_mut().commit();
    let (status, reply) = push(app, book, &mut device).await;
    assert_eq!(status, StatusCode::CONFLICT, "{what}: {}", String::from_utf8_lossy(&reply));
    let json: Value = serde_json::from_slice(&reply).expect("a JSON refusal");
    assert_eq!(json["error"], "invalid_project_write", "{what}");
    assert!(json["reason"].as_str().is_some_and(|r| !r.is_empty()), "{what}: {json}");
    assert!(stored(app, book) == before, "{what}: the stored project must not change");
}

fn node_obj(p: &Project, id: &str) -> automerge::ObjId {
    let nodes = match p.doc().get(ROOT, "nodes").unwrap() {
        Some((_, obj)) => obj,
        None => panic!("no nodes"),
    };
    match p.doc().get(&nodes, id).unwrap() {
        Some((_, obj)) => obj,
        None => panic!("no node {id}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correct_clients_structure_edits_are_accepted() {
    let (mut app, book, chapters, note) = project_book().await;
    let mut device = fetch(&mut app, &book).await;
    // A legacy edit (what P3's flat UI makes): reorder, rename, add, delete.
    let before = legacy_view(&device);
    let mut after = before.clone();
    after.chapters.reverse();
    after.chapters[0].1 = "Renamed".into();
    after.chapters.push(("c-new".into(), "Added".into()));
    after.chapters.retain(|(c, _)| c != &chapters[0]);
    after.remove_note_subtree(&note);
    assert!(plotweb_crdt::project::apply_legacy_edit(&mut device, &before, &after).unwrap());
    let (status, reply) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&reply));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(legacy_view(&project), after);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_that_deletes_a_node_key_is_refused() {
    let (mut app, book, chapters, _) = project_book().await;
    let gone = chapters[1].clone();
    assert_refused(&mut app, &book, "a deleted node", |p| {
        let nodes = match p.doc().get(ROOT, "nodes").unwrap() {
            Some((_, obj)) => obj,
            None => panic!(),
        };
        p.doc_mut().delete(&nodes, gone.as_str()).unwrap();
    })
    .await;
    // Replacing the node's map drops its history just the same.
    let replaced = chapters[0].clone();
    assert_refused(&mut app, &book, "a replaced node", |p| {
        let nodes = match p.doc().get(ROOT, "nodes").unwrap() {
            Some((_, obj)) => obj,
            None => panic!(),
        };
        let fresh = p.doc_mut().put_object(&nodes, replaced.as_str(), ObjType::Map).unwrap();
        p.doc_mut().put(&fresh, "title", "Imposter").unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_location_without_took_is_refused() {
    let (mut app, book, _, note) = project_book().await;
    assert_refused(&mut app, &book, "trash without took", |p| {
        let loc = Loc {
            parent: NodeId::trash_root(),
            pos: PosKey::first(),
            stamp: p.next_stamp(),
            prev: None,
        };
        let obj = node_obj(p, &note);
        p.doc_mut().put(&obj, "loc", loc.to_json()).unwrap();
    })
    .await;
    // The real delete writes `took`, and is accepted.
    let mut device = fetch(&mut app, &book).await;
    device.delete_subtree(&NodeId::from(note.as_str())).unwrap();
    let (status, _) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_naming_another_books_body_is_refused() {
    let (mut app, book, _, _) = project_book().await;
    // Another book of the same author, whose chapter has an owner record.
    let other = app.create_book("Other").await;
    let victim = app.create_chapter(&other, "Theirs").await;
    let r = app
        .put(
            &format!("/api/books/{other}/chapters/{victim}"),
            &json!({ "content": doc_json("their words") }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let body = format!("chapter:{victim}");
    assert_eq!(
        owners::ownership(app.crdt_dir(), &body, &book),
        owners::Ownership::Foreign,
        "the test needs an owned body"
    );
    let named = body.clone();
    assert_refused(&mut app, &book, "a foreign body", move |p| {
        let mut r = NodeRecord::new("n-thief", Kind::Node);
        r.body = Some(named);
        p.create_at(r, &NodeId::notes_root(), 0).unwrap();
    })
    .await;
    // Not a body document at all.
    assert_refused(&mut app, &book, "not a body", |p| {
        let mut r = NodeRecord::new("n-odd", Kind::Node);
        r.body = Some(format!("user:someone"));
        p.create_at(r, &NodeId::notes_root(), 0).unwrap();
    })
    .await;
    // And the body stays the other book's: syncing it from this book is no membership.
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/{body}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A newly named body whose owner record cannot be read is a read error (P2's rule),
/// not a foreign body: the push answers 500, so the device retries with nothing set
/// aside, instead of the 409 that makes it replace its copy. Nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_owner_record_is_a_500_never_a_refusal() {
    let (mut app, book, _, _) = project_book().await;
    let body = "note:n-unknown-owner".to_string();
    sync::store_put(app.crdt_dir(), &owners::key(&body), b"{not an owner record").unwrap();
    assert!(owners::owner(app.crdt_dir(), &body).is_err(), "precondition: unreadable");
    let before = stored(&app, &book);
    let mut device = fetch(&mut app, &book).await;
    let mut r = NodeRecord::new("n-unknown-owner", Kind::Node);
    r.title = "Unknown owner".into();
    r.body = Some(body);
    device.create_at(r, &NodeId::notes_root(), 0).unwrap();
    let (status, _) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "a read error, retryable");
    assert_eq!(stored(&app, &book), before, "nothing stored");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_or_over_cap_location_is_refused() {
    let (mut app, book, chapters, _) = project_book().await;
    let target = chapters[0].clone();
    let base = {
        let device = fetch(&mut app, &book).await;
        device.tree().get(&target).unwrap().record.loc.clone().unwrap()
    };
    let cases: Vec<(&str, String)> = vec![
        ("not JSON", "{oops".to_string()),
        ("over-cap counter", {
            let mut v = serde_json::to_value(&base).unwrap();
            v["stamp"]["counter"] = json!(tree::MAX_COUNTER + 1);
            v.to_string()
        }),
        ("over-long key", {
            let mut v = serde_json::to_value(&base).unwrap();
            v["pos"] = json!("V".repeat(tree::MAX_KEY_LEN + 1));
            v.to_string()
        }),
        ("a parent nobody wrote", {
            let mut loc = base.clone();
            loc.parent = NodeId::from("never-written");
            loc.stamp.counter += 1000;
            loc.to_json()
        }),
    ];
    for (what, raw) in cases {
        let t = target.clone();
        assert_refused(&mut app, &book, what, move |p| {
            let obj = node_obj(p, &t);
            p.doc_mut().put(&obj, "loc", raw).unwrap();
        })
        .await;
    }
}

// ── How REST announces it ───────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_says_which_document_carries_the_structure() {
    let (mut app, book, _, _) = project_book().await;
    let plain = app.create_book("Plain").await;
    app.flag_projects(&book); // creating `plain` while flagged-off; keep only `book`

    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["model"], "project", "{}", r.json);
    let r = app.get(&format!("/api/books/{plain}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.json.get("model").is_none(), "absent for a book book: {}", r.json);

    let r = app.get("/api/books").await;
    let list = r.json.as_array().unwrap();
    let model = |id: &str| {
        list.iter()
            .find(|b| b["id"] == id)
            .map(|b| b.get("model").cloned())
            .unwrap()
    };
    assert_eq!(model(&book), Some(json!("project")));
    assert_eq!(model(&plain), None);

    // An older client parses it as an unknown field (serde ignores it); one built
    // before the field existed reads a book without it as `book`.
    let parsed: plotweb_common::Book = serde_json::from_value(json!({
        "id": "x", "title": "t", "description": "", "created_at": "", "updated_at": "",
        "chapter_count": null,
    }))
    .unwrap();
    assert!(parsed.model.is_book());
}

// ── The frozen book: ─────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_frozen_book_is_served_read_only_and_only_for_a_project_book() {
    let (mut app, book, _, _) = project_book().await;
    let frozen = sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}"))
        .unwrap()
        .unwrap();
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/sync/frozen-book")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, frozen, "exactly the stored book: document");
    // POST is no route (read-only).
    let (status, _) = app.post_bytes(&format!("/api/books/{book}/sync/frozen-book"), b"x").await;
    assert_ne!(status, StatusCode::OK);
    assert_eq!(
        sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}")).unwrap().unwrap(),
        frozen
    );

    // A book on book: has no frozen copy: its document is live.
    let plain = app.create_book("Plain").await;
    app.flag_projects(&book);
    let (status, _) = app.get_bytes(&format!("/api/books/{plain}/sync/frozen-book")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Someone else's book: not found. An older client: held, like every sync route.
    app.set_client(Some(SCHEMA_1_CLIENT));
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/frozen-book")).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED);
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.post("/api/auth/logout", &json!({})).await;
    app.register("intruder", "password123").await;
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/frozen-book")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Rollback (P4; P3 only warned): a book whose project holds changes `book:` never saw,
/// and that is no longer flagged, has them folded back into `book:` at boot; a project
/// that is only its seed owes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unflagged_book_with_project_only_changes_is_folded_back_at_boot() {
    let (mut app, book, _, _) = project_book().await;
    // Just the seed: unflagging owes nothing.
    app.flag_projects("");
    assert!(!projects::project_moved_past_in_step(app.crdt_dir(), &book).unwrap());
    let before = sync::doc_heads(app.crdt_dir(), &format!("book:{book}")).unwrap();
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (0, 0), "{boot:?}");
    assert_eq!(sync::doc_heads(app.crdt_dir(), &format!("book:{book}")).unwrap(), before, "nothing written");

    // Flagged again, a device writes through the project; then unflagged.
    app.flag_projects(&book);
    let mut device = fetch(&mut app, &book).await;
    let mut r = NodeRecord::new("n-after-seed", Kind::Node);
    r.title = "Only in the project".into();
    device.create_at(r, &NodeId::notes_root(), 0).unwrap();
    let (status, _) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::OK);
    app.flag_projects("");
    assert!(projects::project_moved_past_in_step(app.crdt_dir(), &book).unwrap());
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (1, 0), "{boot:?}");
    assert!(!projects::project_moved_past_in_step(app.crdt_dir(), &book).unwrap(), "in step again");
    let bytes = sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}")).unwrap().unwrap();
    let folded = plotweb_crdt::materialize_book_structure(&bytes).unwrap();
    assert_eq!(folded.note_titles.get("n-after-seed").map(String::as_str), Some("Only in the project"));
    // A second boot owes nothing.
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (0, 0), "{boot:?}");
}

/// A flagged book whose project cannot be checked (here: its `book:` document does not
/// read, so the project cannot be created) answers 500 on the project's sync route, a
/// retryable read error, never the 404 that makes a client drop the document for the
/// session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_that_cannot_be_checked_is_a_500_never_a_404() {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Unreadable Book").await;
    app.create_chapter(&book, "One").await;
    // Break book:'s live snapshot, then flag the book (no boot: created on first use).
    let doc = format!("book:{book}");
    let manifest: Value =
        serde_json::from_slice(&sync::store_get(app.crdt_dir(), &format!("{doc}/manifest")).unwrap().unwrap())
            .unwrap();
    let key = match manifest.get("generation").and_then(Value::as_str) {
        Some(generation) => format!("{doc}/{generation}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    sync::store_put(app.crdt_dir(), &key, b"not an automerge document").unwrap();
    app.flag_projects(&book);
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/{}", projects::doc_id(&book))).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "a read error, retryable");
}

/// Phase P, P8a: a scene card reaches the server by sync (no REST route writes one), and
/// `check_push` refuses one naming no node or holding a value of the wrong shape.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scene_card_is_synced_and_a_bad_one_is_refused() {
    use plotweb_crdt::project::card::{self, CardPatch};
    use plotweb_crdt::project::native;

    let (mut app, book, chapters, note) = project_book().await;
    let mut device = fetch(&mut app, &book).await;
    let patch = CardPatch {
        pov: Some(Some(note.clone())),
        cast_add: vec![note.clone()],
        status: Some(Some("draft".into())),
        synopsis: Some(Some("Two lines of plan.".into())),
        ..CardPatch::default()
    };
    native::apply(&mut device, |p| card::set(p, &chapters[0], patch)).unwrap();
    let (status, reply) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&reply));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let stored = project.tree().record(&chapters[0]).unwrap().card.clone();
    assert_eq!(stored.pov.as_ref().map(|n| n.as_str()), Some(note.as_str()));
    assert_eq!(stored.synopsis.as_deref(), Some("Two lines of plan."));
    // The book is as flat as it was: a card is not structure.
    plotweb_crdt::project::check_legacy(&project).expect("still flat");

    let one = chapters[0].clone();
    assert_refused(&mut app, &book, "a POV naming no node", |p| {
        let obj = node_obj(p, &one);
        p.doc_mut().put(&obj, "pov", "nobody").unwrap();
    })
    .await;
    assert_refused(&mut app, &book, "a cast member that is not a node", |p| {
        let obj = node_obj(p, &one);
        p.doc_mut().put(&obj, "cast:nobody", 1u64).unwrap();
    })
    .await;
    assert_refused(&mut app, &book, "a cast order that is not an integer", |p| {
        let obj = node_obj(p, &one);
        p.doc_mut().put(&obj, format!("cast:{note}").as_str(), "first").unwrap();
    })
    .await;
    assert_refused(&mut app, &book, "an over-long synopsis", |p| {
        let obj = node_obj(p, &one);
        p.doc_mut().put(&obj, "synopsis", "x".repeat(2_001)).unwrap();
    })
    .await;
}

/// P9d: a manuscript made on a device (`binder::create_manuscript`) is accepted, and so
/// are deleting it and restoring it; a manuscript root pushed without a readable level
/// stack is refused whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manuscript_made_on_a_device_needs_a_level_stack() {
    use plotweb_common::tree::ManuscriptMeta;
    use plotweb_crdt::project::binder;
    let (mut app, book, _, _) = project_book().await;
    let current = format!("schema={}; version=test; platform=test; device=test-device", plotweb_common::client::CLIENT_SCHEMA);
    app.set_client(Some(&current));
    let mut device = fetch(&mut app, &book).await;
    let meta = ManuscriptMeta { levels: vec!["Chapter".into(), "Scene".into()], ..Default::default() };
    plotweb_crdt::project::native::apply(&mut device, |p| binder::create_manuscript(p, "tide", "Tidewater", &meta)).unwrap();
    plotweb_crdt::project::native::apply(&mut device, |p| {
        binder::create(p, "low", "Low water", "tide", 0, binder::NewNode::Section).map(|_| ())
    })
    .unwrap();
    let (status, reply) = push(&mut app, &book, &mut device).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&reply));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2);
    plotweb_crdt::project::native::apply(&mut device, |p| binder::delete(p, "tide")).unwrap();
    assert_eq!(push(&mut app, &book, &mut device).await.0, StatusCode::OK);
    plotweb_crdt::project::native::apply(&mut device, |p| binder::restore(p, "tide").map(|_| ())).unwrap();
    assert_eq!(push(&mut app, &book, &mut device).await.0, StatusCode::OK);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(project.tree().is_live("low"));

    assert_refused(&mut app, &book, "a manuscript with no level stack", |p| {
        let pos = tree::after(&PosKey::first());
        p.create_manuscript(&NodeId::new("bare"), "Bare", &ManuscriptMeta::default(), pos).unwrap();
    })
    .await;
}

// ── Word count goals ─────────────────────────────────────────────────────────

/// Everything a reader can be shown of the book, and its list entry.
async fn surfaces(app: &mut TestApp, book: &str, link: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (status, md) = app.get_bytes(&format!("/api/books/{book}/export?format=md")).await;
    assert_eq!(status, StatusCode::OK);
    out.push(("export".to_string(), String::from_utf8(md).unwrap()));
    for url in [
        format!("/api/books/{book}"),
        "/api/books".to_string(),
        format!("/api/books/{book}/sections"),
        format!("/api/books/{book}/reader"),
        format!("/api/books/{book}/history"),
        format!("/api/beta/{link}"),
    ] {
        let r = app.get(&url).await;
        assert_eq!(r.status, StatusCode::OK, "{url}: {}", r.json);
        out.push((url, r.json.to_string()));
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_goal_is_synced_and_is_no_edit_of_the_book() {
    use plotweb_common::word_goal::{progress, Counting, Day, DayWords, Progress, WordGoal};
    use plotweb_crdt::project::goal;
    use plotweb_server::checkpoint::{self, Trigger};

    let (mut app, book, _, _) = project_book().await;
    let r = app
        .post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Ada", "max_chapter_index": null }))
        .await;
    assert!(r.status.is_success(), "{}", r.json);
    let link = r.json["token"].as_str().expect("a token").to_string();
    checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    let before = surfaces(&mut app, &book, &link).await;
    let writes = sync::project_writes(&projects::doc_id(&book));
    // The dates are to the second: a move of one would show.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    // A device sets a goal, then two write toward it, each knowing nothing of the other.
    let day = Day::parse("2026-12-21").unwrap();
    let mut a = fetch(&mut app, &book).await;
    a.change(|p| goal::set(p, &book, &WordGoal { daily: Some(500), ..Default::default() })).unwrap();
    assert_eq!(push(&mut app, &book, &mut a).await.0, StatusCode::OK);
    let mut b = fetch(&mut app, &book).await;
    for (device, writer, net) in [(&mut a, "aa", 120), (&mut b, "bb", 45)] {
        let mine = [((day, writer.to_string()), DayWords { rev: 1, net, added: 200 })].into();
        device.change(|p| goal::record(p, &book, &mine, day)).unwrap();
    }
    assert_eq!(push(&mut app, &book, &mut a).await.0, StatusCode::OK);
    assert_eq!(push(&mut app, &book, &mut b).await.0, StatusCode::OK);

    let now = fetch(&mut app, &book).await;
    assert_eq!(goal::goal(&now, &book).daily, Some(500));
    let sum = progress(&goal::entries(&now, &book), day, Counting::Net);
    assert_eq!(sum, Progress { today: 165, week: 165 });
    assert!(sync::project_writes(&projects::doc_id(&book)) > writes, "stored");

    // Nothing a reader or the dashboard shows moved, the "edited" date included, and
    // there is no new version, nor one due.
    assert_eq!(surfaces(&mut app, &book, &link).await, before);
    let r = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    assert_eq!(r, None, "a goal is not a new version");

    // Pushed with an edit, it is an edit.
    let mut c = fetch(&mut app, &book).await;
    c.change(|p| goal::set(p, &book, &WordGoal::default())).unwrap();
    plotweb_crdt::project::native::apply(&mut c, |p| {
        plotweb_crdt::project::native::create_note(p, "n9", "Gulls", None, None, None)
    })
    .unwrap();
    assert_eq!(push(&mut app, &book, &mut c).await.0, StatusCode::OK);
    let edited = app.get(&format!("/api/books/{book}")).await.json["updated_at"].to_string();
    assert!(!before[1].1.contains(&edited), "an edit moves the date");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_goal_of_the_wrong_shape_is_refused() {
    let (mut app, book, _, _) = project_book().await;
    let bad: [(&str, automerge::ScalarValue); 4] = [
        ("goal_day", 0u64.into()),
        ("goal_count", "pages".into()),
        ("words:2026-12-21:aa", "lots".into()),
        ("words:2026-02-31:aa", "[1,5,5]".into()),
    ];
    for (key, value) in bad {
        assert_refused(&mut app, &book, key, |p| {
            let (_, all) = p.doc().get(ROOT, "manuscripts").unwrap().unwrap();
            let (_, obj) = p.doc().get(&all, book.as_str()).unwrap().unwrap();
            p.doc_mut().put(&obj, key, value.clone()).unwrap();
        })
        .await;
    }
}

// ── What new beta links start from ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_links_defaults_sync_change_no_link_and_are_no_edit_of_the_book() {
    use plotweb_common::link_defaults::{LinkDefaults, StartLimit};
    use plotweb_crdt::project::link_defaults;
    use plotweb_server::checkpoint::{self, Trigger};

    let (mut app, book, _, _) = project_book().await;
    let url = format!("/api/books/{book}/beta-links");
    let r = app.post(&url, &json!({ "reader_name": "Ada", "max_chapter_index": null })).await;
    let link = r.json["token"].as_str().expect("a token").to_string();
    checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    let before = surfaces(&mut app, &book, &link).await;
    let links = app.get(&url).await.json;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    let want = LinkDefaults { limit: StartLimit::First(1), pinned: true };
    let mut a = fetch(&mut app, &book).await;
    a.change(|p| link_defaults::set(p, &book, &want)).unwrap();
    assert_eq!(push(&mut app, &book, &mut a).await.0, StatusCode::OK);
    assert_eq!(link_defaults::defaults(&fetch(&mut app, &book).await, &book), want);

    assert_eq!(app.get(&url).await.json, links, "links already made are as they were");
    assert_eq!(surfaces(&mut app, &book, &link).await, before);
    let r = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    assert_eq!(r, None, "no new version");

    assert_refused(&mut app, &book, "link_limit", |p| {
        let (_, all) = p.doc().get(ROOT, "manuscripts").unwrap().unwrap();
        let (_, obj) = p.doc().get(&all, book.as_str()).unwrap().unwrap();
        p.doc_mut().put(&obj, "link_limit", 0u64).unwrap();
    })
    .await;
}

// ── A manuscript's spellcheck switch ─────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spellcheck_switch_syncs_and_is_no_edit_of_the_book() {
    use plotweb_crdt::project::spellcheck;
    use plotweb_server::checkpoint::{self, Trigger};

    let (mut app, book, _, _) = project_book().await;
    let url = format!("/api/books/{book}/beta-links");
    let r = app.post(&url, &json!({ "reader_name": "Ada", "max_chapter_index": null })).await;
    let link = r.json["token"].as_str().expect("a token").to_string();
    checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    let before = surfaces(&mut app, &book, &link).await;
    let edited = app.get(&format!("/api/books/{book}")).await.json["updated_at"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    for on in [false, true] {
        let mut a = fetch(&mut app, &book).await;
        a.change(|p| spellcheck::set(p, &book, on)).unwrap();
        assert_eq!(push(&mut app, &book, &mut a).await.0, StatusCode::OK);
        assert_eq!(spellcheck::on(&fetch(&mut app, &book).await, &book), on);
    }

    assert_eq!(app.get(&format!("/api/books/{book}")).await.json["updated_at"], edited);
    assert_eq!(surfaces(&mut app, &book, &link).await, before);
    let r = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    assert_eq!(r, None, "no new version");

    assert_refused(&mut app, &book, "spellcheck", |p| {
        let (_, all) = p.doc().get(ROOT, "manuscripts").unwrap().unwrap();
        let (_, obj) = p.doc().get(&all, book.as_str()).unwrap().unwrap();
        p.doc_mut().put(&obj, "spellcheck", "off").unwrap();
    })
    .await;
}
