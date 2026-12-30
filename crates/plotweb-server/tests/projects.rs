//! Project documents for flagged books (phase P, slices P2 and P4).
//!
//! A book named in `PLOTWEB_PROJECTS_BOOKS` keeps its live structure in `project:{id}`
//! and every existing caller keeps working through the seams; its `book:` document is
//! frozen as the rollback copy; clients below schema 2 are refused (426) on sync and on
//! session REST writes, and nothing else changes for anyone else.
//!
//! P4: no project is created unless a pre-projects backup taken before it covers its
//! book (`boot_state`'s env wiring: `tests/projects_boot.rs`); a book that
//! stops being flagged has its project's structure folded back into `book:` before
//! `book:` is served or written; a book flagged again has `book:`'s edits caught up
//! into the same project (never re-seeded).

use crate::common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{TestApp, SCHEMA_2_CLIENT};
use plotweb_common::tree::{Kind, NodeId, NodeRecord};
use plotweb_crdt::project::{legacy_view, Project};
use plotweb_crdt::BookStructure;
use plotweb_server::{checkpoint, projects, sync};
use serde_json::{json, Value};

const NOW: Duration = Duration::ZERO;
const SCHEMA_1_CLIENT: &str = "schema=1; version=0.1.0; platform=web; device=dev-old-1";

fn doc_json(text: &str) -> String {
    format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
    )
}

/// The stored project, as today's book shape.
fn project_view(app: &TestApp, book: &str) -> BookStructure {
    let (project, _) = projects::load_blocking(app.crdt_dir(), book)
        .expect("store")
        .expect("a project document");
    legacy_view(&project)
}

fn has_project(app: &TestApp, book: &str) -> bool {
    sync::doc_exists(app.crdt_dir(), &projects::doc_id(book)).expect("store")
}

/// Everything that identifies the stored `book:` document: its heads and its bytes.
fn book_doc_state(app: &TestApp, book: &str) -> (Option<Vec<String>>, Option<Vec<u8>>) {
    let doc = format!("book:{book}");
    (
        sync::doc_heads(app.crdt_dir(), &doc).expect("store"),
        sync::canonical_snapshot(app.crdt_dir(), &doc).expect("store"),
    )
}

/// Every file under `dir`, with its bytes.
fn snapshot_dir(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
    }
    walk(dir, &mut out);
    out
}

async fn create_note(app: &mut TestApp, book: &str, title: &str, parent: Option<&str>) -> String {
    let r = app
        .post(
            &format!("/api/books/{book}/notes"),
            &json!({ "title": title, "parent_id": parent, "color": null }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "create note: {}", r.json);
    r.id()
}

async fn put_chapter_text(app: &mut TestApp, book: &str, chapter: &str, text: &str) {
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/{chapter}"),
            &json!({ "content": doc_json(text) }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

/// A frozen (production-shaped) server with a signed-in schema-2 client and a book
/// holding two chapters and two notes (one nested), created **before** it is flagged —
/// a book that exists when the flag is turned on, as every production book would.
async fn flagged_book() -> (TestApp, String, Vec<String>, Vec<String>) {
    let (mut app, book, chapters, notes) = unflagged_book().await;
    app.flag_projects(&book);
    (app, book, chapters, notes)
}

/// [`flagged_book`] before the flag.
async fn unflagged_book() -> (TestApp, String, Vec<String>, Vec<String>) {
    let mut app = TestApp::new_frozen().await;
    // These tests decide what is flagged, and when, themselves.
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Project Book").await;
    let one = app.create_chapter(&book, "One").await;
    let two = app.create_chapter(&book, "Two").await;
    put_chapter_text(&mut app, &book, &one, "the first line").await;
    let cast = create_note(&mut app, &book, "Cast", None).await;
    let hero = create_note(&mut app, &book, "Hero", Some(&cast)).await;
    (app, book, vec![one, two], vec![cast, hero])
}

async fn chapter_titles(app: &mut TestApp, book: &str) -> Vec<String> {
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["title"].as_str().unwrap().to_string())
        .collect()
}

// ── Creation ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_project_is_created_once_and_never_re_seeded() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    let before = book_doc_state(&app, &book);
    assert!(!has_project(&app, &book), "flagging alone writes nothing");

    let first = app.boot_projects().await;
    assert_eq!((first.flagged, first.created, first.existing), (1, 1, 0), "{first:?}");
    assert!(has_project(&app, &book));
    let view = project_view(&app, &book);
    assert_eq!(view.chapters.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), chapters);
    assert!(notes.iter().all(|n| view.note_titles.contains_key(n)));
    let heads = sync::doc_heads(app.crdt_dir(), &projects::doc_id(&book)).unwrap();

    // A second boot, and a restart with another, find it and write nothing.
    let second = app.boot_projects().await;
    assert_eq!((second.created, second.existing), (0, 1), "{second:?}");
    app.restart().await;
    let third = app.boot_projects().await;
    assert_eq!((third.created, third.existing), (0, 1), "{third:?}");
    assert_eq!(sync::doc_heads(app.crdt_dir(), &projects::doc_id(&book)).unwrap(), heads);

    // Creating it read the book and left it alone.
    assert_eq!(book_doc_state(&app, &book), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flagged_book_without_a_project_gets_one_on_first_use_and_new_books_at_once() {
    let (mut app, book, _, _) = flagged_book().await;
    assert!(!has_project(&app, &book));
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(has_project(&app, &book), "a read creates it lazily, under its lock");

    app.flag_projects("*");
    let fresh = app.create_book("Born Flagged").await;
    assert!(has_project(&app, &fresh), "a new flagged book gets its project at creation");
    let r = app.get(&format!("/api/books/{fresh}")).await;
    assert_eq!(r.json["title"], "Born Flagged");
}

// ── Every REST structure operation, through the project ─────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_structure_writes_round_trip_through_the_project_and_never_touch_book() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let frozen = book_doc_state(&app, &book);
    let (one, two) = (chapters[0].clone(), chapters[1].clone());
    let (cast, hero) = (notes[0].clone(), notes[1].clone());

    // Chapters: create, rename, reorder, delete.
    let three = app.create_chapter(&book, "Three").await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/reorder"),
            &json!({ "chapter_ids": [three, one, two] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(chapter_titles(&mut app, &book).await, ["Three", "One", "Second"]);
    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{three}")).await.status, StatusCode::OK);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    let view = project_view(&app, &book);
    assert_eq!(view.chapters, vec![(one.clone(), "One".into()), (two.clone(), "Second".into())]);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(project.tree().is_deleted(&three), "a deleted chapter goes to the trash, not away");

    // Chapter bodies are where they always were.
    let r = app.get(&format!("/api/books/{book}/chapters/{one}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("the first line"), "{}", r.json);

    // Notes: create, update, move, tree, delete.
    let places = create_note(&mut app, &book, "Places", None).await;
    let r = app
        .put(
            &format!("/api/books/{book}/notes/{hero}"),
            &json!({ "title": "Heroine", "color": "#aa0000" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(
            &format!("/api/books/{book}/notes/move"),
            &json!({ "note_id": hero, "new_parent_id": places, "index": 0 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let view = project_view(&app, &book);
    assert_eq!(view.note_titles.get(&hero).map(String::as_str), Some("Heroine"));
    assert_eq!(view.children.get(&places), Some(&vec![hero.clone()]));
    // A move into its own subtree is still a 400.
    let r = app
        .put(
            &format!("/api/books/{book}/notes/move"),
            &json!({ "note_id": places, "new_parent_id": hero, "index": 0 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);

    let r = app
        .put(
            &format!("/api/books/{book}/notes/tree"),
            &json!({ "tree": { "root_order": [places, cast], "children": { places.clone(): [hero] }, "collapsed": [places] } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["tree"]["root_order"], json!([places, cast]));
    assert_eq!(app.delete(&format!("/api/books/{book}/notes/{places}")).await.status, StatusCode::OK);
    let view = project_view(&app, &book);
    assert!(!view.note_titles.contains_key(&places) && !view.note_titles.contains_key(&hero));
    assert!(view.note_titles.contains_key(&cast));

    // Book metadata.
    let r = app
        .put(&format!("/api/books/{book}"), &json!({ "title": "Renamed", "description": "blurb" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!((r.json["title"].as_str(), r.json["description"].as_str()), (Some("Renamed"), Some("blurb")));
    assert_eq!(project_view(&app, &book).title, "Renamed");

    // Import.
    let md = b"# Imported\n\nSome imported prose.\n";
    let r = app.post_multipart(&format!("/api/books/{book}/import/confirm"), "draft.md", md).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second", "Imported"]);

    // Through all of it, the rollback copy never moved.
    assert_eq!(book_doc_state(&app, &book), frozen, "nothing writes book: once the project exists");
}

/// P2–P6 answered 409 here: the legacy adapter refused every write once the project
/// was not flat. Since P7a the REST writes are tree operations, so a book with a nested
/// scene takes them, keeping their legacy meaning (the primary manuscript's top level,
/// the notes tree), and the scene stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_the_old_shape_cannot_express_still_takes_rest_writes() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;

    // A schema-2 device nests a scene under chapter One: no longer a flat book.
    let doc = projects::doc_id(&book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let mut scene = NodeRecord::new(NodeId::new("scene-1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:scene-1".into());
    project.create_at(scene, &NodeId::new(chapters[0].as_str()), 0).expect("nest a scene");
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();

    for (label, r) in [
        (
            "rename",
            app.put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "X" })).await,
        ),
        (
            "reorder",
            app.put(
                &format!("/api/books/{book}/chapters/reorder"),
                &json!({ "chapter_ids": [chapters[1], chapters[0]] }),
            )
            .await,
        ),
        ("create chapter", app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Y" })).await),
        (
            "create note",
            app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "Z", "parent_id": null, "color": null }))
                .await,
        ),
    ] {
        assert!(r.status.is_success(), "{label}: {} {}", r.status, r.json);
    }
    assert_eq!(chapter_titles(&mut app, &book).await, ["X", "One", "Y"]);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let tree = project.tree();
    assert_eq!(
        tree.parent("scene-1").map(|p| p.as_str().to_string()),
        Some(chapters[0].clone()),
        "the scene stays nested under its chapter"
    );
    assert!(plotweb_crdt::project::check_legacy(&project).is_err(), "still not flat");
}

/// What the native path still answers 409 for: a project that cannot take the request
/// as its legacy meaning describes it (here: no manuscript for a chapter to go in).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_write_with_no_manuscript_is_a_409_not_a_500() {
    let (mut app, book, _, _) = flagged_book().await;
    app.boot_projects().await;
    trash_the_manuscript(&app, &book);
    let doc = projects::doc_id(&book);
    let heads = sync::doc_heads(app.crdt_dir(), &doc).unwrap();
    let r = app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Y" })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert!(r.json["error"].as_str().unwrap().contains("try again after syncing"));
    assert_eq!(sync::doc_heads(app.crdt_dir(), &doc).unwrap(), heads, "nothing was written");
}

/// Put the project's (only) manuscript root in the trash, as a device could.
fn trash_the_manuscript(app: &TestApp, book: &str) {
    let doc = projects::doc_id(book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), book).unwrap().unwrap();
    let root = project.tree().manuscripts()[0].clone();
    project.delete_subtree(&root).expect("trash the manuscript");
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();
}

// ── Other readers and writers ───────────────────────────────────────────────

/// The raw `result` of an MCP tool call.
async fn mcp(app: &mut TestApp, token: &str, tool: &str, args: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": args },
    });
    let req = Request::builder()
        .method("POST")
        .uri("/api/mcp")
        .header("host", "plotweb.example")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let (status, _headers, bytes) = app.send_raw(req).await;
    assert_eq!(status, StatusCode::OK, "{tool}");
    let text = String::from_utf8_lossy(&bytes).to_string();
    let resp: Value = text
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
        .next()
        .unwrap_or_else(|| serde_json::from_str(&text).expect("json"));
    let result = resp["result"].clone();
    assert_ne!(result["isError"], json!(true), "{tool} failed: {result}");
    let first = result["content"][0]["text"].as_str().unwrap_or_default().to_string();
    serde_json::from_str(&first).unwrap_or(Value::String(first))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_beta_export_and_history_read_and_write_through_the_project() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let frozen = book_doc_state(&app, &book);

    // MCP: an old client header changes nothing for a bearer request.
    app.set_client(Some(SCHEMA_1_CLIENT));
    let r = app.post("/api/tokens", &json!({ "label": "agent", "book_ids": null })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let token = r.json["token"].as_str().unwrap().to_string();
    let outline = mcp(&mut app, &token, "book_outline", json!({ "book_id": book })).await;
    assert!(outline.to_string().contains("\"One\""), "{outline}");
    let created = mcp(
        &mut app,
        &token,
        "create_note",
        json!({ "book_id": book, "title": "Agent note", "parent_id": notes[0], "body": "From the agent." }),
    )
    .await;
    let agent_note = created["created"]["id"].as_str().expect("note id").to_string();
    mcp(
        &mut app,
        &token,
        "update_note",
        json!({ "book_id": book, "note_id": agent_note, "title": "Agent note, moved", "parent_id": null }),
    )
    .await;
    let view = project_view(&app, &book);
    assert_eq!(view.note_titles.get(&agent_note).map(String::as_str), Some("Agent note, moved"));
    assert!(view.root_order.contains(&agent_note), "{:?}", view.root_order);
    let r = app.get(&format!("/api/books/{book}/notes/{agent_note}")).await;
    assert!(r.json["content"].as_str().unwrap_or_default().contains("From the agent."), "{}", r.json);
    app.set_client(Some(SCHEMA_2_CLIENT));

    // Beta: the live view, read by a reader with no session at all.
    let r = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Rae" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let beta = r.json["token"].as_str().unwrap().to_string();
    let r = app.get(&format!("/api/beta/{beta}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], "Project Book");
    let titles: Vec<&str> = r.json["chapters"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["One", "Two"]);

    // Export.
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?format=md")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&bytes).contains("the first line"));

    // History: a checkpoint, a deletion, and a restore written through the adapter.
    assert!(checkpoint::flush(app.state(), NOW, NOW).await >= 1);
    let r = app.get(&format!("/api/books/{book}/history")).await;
    let with_two = r.json.as_array().unwrap()[0]["oid"].as_str().unwrap().to_string();
    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{}", chapters[1])).await.status, StatusCode::OK);
    assert_eq!(checkpoint::flush(app.state(), NOW, NOW).await, 1, "a project write marks the checkpoint queue");
    assert_eq!(chapter_titles(&mut app, &book).await, ["One"]);
    let r = app.post(&format!("/api/books/{book}/history/{with_two}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(project.tree().is_live(&chapters[1]), "restored from the trash, same node");
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert!(r.json[0]["message"].as_str().unwrap().starts_with("Restored to:"), "{}", r.json);

    assert_eq!(book_doc_state(&app, &book), frozen);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_project_book_archives_its_project() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    let doc = projects::doc_id(&book);
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(!has_project(&app, &book), "the live copy goes with the book");
    let archive = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&book))
        .expect("an archive");
    let crdt = archive.join("crdt");
    let bytes = sync::canonical_snapshot(&crdt, &doc).unwrap().expect("archived project");
    let view = legacy_view(&Project::load(&bytes).unwrap());
    assert_eq!(view.chapters.len(), 2);
    for d in [format!("book:{book}"), format!("chapter:{}", chapters[0])] {
        assert!(sync::canonical_snapshot(&crdt, &d).unwrap().is_some(), "{d} archived");
    }
}

// ── Sync ────────────────────────────────────────────────────────────────────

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

/// Sync `doc` with the server's copy at `uri` until neither side has anything to say.
async fn sync_doc(app: &mut TestApp, uri: &str, doc: &mut automerge::AutoCommit) {
    let mut state = SyncState::new();
    for _ in 0..20 {
        let Some(msg) = doc.sync().generate_sync_message(&mut state) else { return };
        let (status, reply) = app.post_bytes(uri, &msg.encode()).await;
        assert_eq!(status, StatusCode::OK, "sync round: {}", String::from_utf8_lossy(&reply));
        if reply.is_empty() {
            return;
        }
        doc.sync()
            .receive_sync_message(&mut state, SyncMessage::decode(&reply).unwrap())
            .unwrap();
    }
    panic!("sync did not converge");
}

/// All of a project can be on a device before any of it is opened there: `heads` lists what
/// the server wrote itself (an import) too, and whoever fetches it has the history every
/// other device then joins, so none can put its own document in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imported_chapter_is_listed_and_fetching_it_claims_it() {
    let (mut app, book, _, _) = flagged_book().await;
    app.boot_projects().await;
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm"), "a.md", b"# Imported\n\nSalt.\n")
        .await;
    assert!(r.status.is_success(), "{}", r.json);
    let doc = format!("chapter:{}", r.json[0]["id"].as_str().unwrap());
    let base = format!("/api/books/{book}/sync/{doc}");
    let owned = |app: &TestApp| {
        let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
        plotweb_server::sync::read_manifest(&store, &doc).unwrap().unwrap().synced_at.is_some()
    };

    let heads = app.get(&format!("/api/books/{book}/sync/heads")).await;
    let listed = heads.json[&doc].clone();
    assert!(listed.is_array(), "{}", heads.json);
    assert!(!owned(&app), "listing claims nothing");

    let (status, bytes) = app.get_bytes(&base).await;
    assert_eq!(status, StatusCode::OK);
    assert!(owned(&app));
    // Another device, which made its own document from the text, may not replace it.
    let (status, reply) = app.post_bytes(&format!("{base}/adopt"), &body_update()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&reply).contains("false"), "{}", String::from_utf8_lossy(&reply));
    let (_, again) = app.get_bytes(&base).await;
    assert_eq!(again, bytes);
    let heads = app.get(&format!("/api/books/{book}/sync/heads")).await;
    assert_eq!(heads.json[&doc], listed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schema_2_client_syncs_the_project_and_its_bodies() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let project_doc = projects::doc_id(&book);

    // Heads: the project and its bodies, never the frozen book document.
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    assert_eq!(r.status, StatusCode::OK);
    let heads = r.json.as_object().unwrap();
    assert!(heads.contains_key(&project_doc), "{heads:?}");
    assert!(!heads.contains_key(&format!("book:{book}")), "{heads:?}");

    // The project, whole.
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/sync/{project_doc}")).await;
    assert_eq!(status, StatusCode::OK);
    let mut device = Project::load(&bytes).expect("a project document");
    assert_eq!(legacy_view(&device).chapters.len(), 2);

    // The device creates a node with a body of the new kind, and syncs.
    let mut node = NodeRecord::new(NodeId::new("n-new"), Kind::Node);
    node.title = "From the device".into();
    node.body = Some("node:n-new".into());
    device.create_at(node, &NodeId::notes_root(), 0).unwrap();
    sync_doc(&mut app, &format!("/api/books/{book}/sync/{project_doc}"), device.doc_mut()).await;
    let view = project_view(&app, &book);
    assert_eq!(view.note_titles.get("n-new").map(String::as_str), Some("From the device"));

    // Its body is a member now (kind from the project), as are the migrated ones.
    for doc in [format!("node:n-new"), format!("chapter:{}", chapters[1]), format!("note:{}", notes[1])] {
        let base = format!("/api/books/{book}/sync/{doc}");
        let (status, _) = app.post_bytes(&format!("{base}/update"), &body_update()).await;
        assert_eq!(status, StatusCode::OK, "{doc} update");
        let (status, _) = app.post_bytes(&base, &empty_state_vector()).await;
        assert_eq!(status, StatusCode::OK, "{doc} exchange");
        let (status, _) = app.get_bytes(&base).await;
        assert_eq!(status, StatusCode::OK, "{doc} canonical");
    }
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    for doc in [format!("node:n-new"), format!("chapter:{}", chapters[1]), format!("note:{}", notes[1])] {
        assert!(r.json.as_object().unwrap().contains_key(&doc), "{doc}: {}", r.json);
    }
    // A body the project does not name is no member.
    let (status, _) = app
        .post_bytes(&format!("/api/books/{book}/sync/node:stranger"), &empty_state_vector())
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A history that shares no origin with the project is refused (§D8), as for book:.
    let mut unrelated = automerge::AutoCommit::new();
    {
        use automerge::transaction::Transactable;
        unrelated.put(automerge::ROOT, "x", 1).unwrap();
    }
    let msg = unrelated.sync().generate_sync_message(&mut SyncState::new()).unwrap().encode();
    let mut state = SyncState::new();
    let mut refused = false;
    for _ in 0..10 {
        let Some(m) = unrelated.sync().generate_sync_message(&mut state) else { break };
        let (status, reply) = app
            .post_bytes(&format!("/api/books/{book}/sync/{project_doc}"), &m.encode())
            .await;
        if status == StatusCode::CONFLICT {
            refused = true;
            break;
        }
        assert_eq!(status, StatusCode::OK);
        if reply.is_empty() {
            break;
        }
        unrelated
            .sync()
            .receive_sync_message(&mut state, SyncMessage::decode(&reply).unwrap())
            .unwrap();
    }
    assert!(refused, "an unrelated history must be refused with 409");
    assert_eq!(project_view(&app, &book).chapters.len(), 2, "and nothing of it saved");

    // The frozen book document: gone, for a client new enough to be told.
    for (status, reply) in [
        app.get_bytes(&format!("/api/books/{book}/sync/book:{book}")).await,
        app.post_bytes(&format!("/api/books/{book}/sync/book:{book}"), &msg).await,
    ] {
        assert_eq!(status, StatusCode::GONE);
        let json: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(json["error"], "moved_to_project");
        assert_eq!(json["project"], project_doc.as_str());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_client_is_held_on_every_sync_doc_type_and_every_session_rest_write() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let (one, cast) = (chapters[0].clone(), notes[0].clone());
    let project_doc = projects::doc_id(&book);
    let structure = automerge::AutoCommit::new()
        .sync()
        .generate_sync_message(&mut SyncState::new())
        .unwrap()
        .encode();

    // A beta link and a token, made while the client is still new enough.
    let r = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Rae" })).await;
    let beta = r.json["token"].as_str().unwrap().to_string();
    let r = app.post("/api/tokens", &json!({ "label": "agent", "book_ids": null })).await;
    let token = r.json["token"].as_str().unwrap().to_string();

    for client in [Some(SCHEMA_1_CLIENT), None] {
        app.set_client(client);
        let mut sync_calls: Vec<(String, (StatusCode, Vec<u8>))> = vec![
            ("heads".into(), app.get_bytes(&format!("/api/books/{book}/sync/heads")).await),
            (
                "project round".into(),
                app.post_bytes(&format!("/api/books/{book}/sync/{project_doc}"), &structure).await,
            ),
            ("project canonical".into(), app.get_bytes(&format!("/api/books/{book}/sync/{project_doc}")).await),
            (
                "book round".into(),
                app.post_bytes(&format!("/api/books/{book}/sync/book:{book}"), &structure).await,
            ),
            ("book canonical".into(), app.get_bytes(&format!("/api/books/{book}/sync/book:{book}")).await),
        ];
        for doc in [format!("chapter:{one}"), format!("note:{cast}"), "node:unknown".to_string()] {
            let base = format!("/api/books/{book}/sync/{doc}");
            sync_calls.push((format!("{doc} exchange"), app.post_bytes(&base, &empty_state_vector()).await));
            sync_calls.push((format!("{doc} update"), app.post_bytes(&format!("{base}/update"), &body_update()).await));
            sync_calls.push((format!("{doc} adopt"), app.post_bytes(&format!("{base}/adopt"), &body_update()).await));
            sync_calls.push((format!("{doc} canonical"), app.get_bytes(&base).await));
        }
        for (label, (status, reply)) in sync_calls {
            assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{label} ({client:?})");
            let json: Value = serde_json::from_slice(&reply).unwrap();
            assert_eq!(json["error"], "upgrade_required", "{label}");
            assert_eq!(json["required_schema"], 2, "{label}");
        }

        let writes = [
            ("PUT book", app.put(&format!("/api/books/{book}"), &json!({ "title": "No" })).await),
            ("POST chapter", app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "No" })).await),
            ("PUT chapter", app.put(&format!("/api/books/{book}/chapters/{one}"), &json!({ "title": "No" })).await),
            (
                "reorder",
                app.put(&format!("/api/books/{book}/chapters/reorder"), &json!({ "chapter_ids": [] })).await,
            ),
            ("DELETE chapter", app.delete(&format!("/api/books/{book}/chapters/{one}")).await),
            (
                "POST note",
                app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "No", "parent_id": null, "color": null }))
                    .await,
            ),
            ("PUT note", app.put(&format!("/api/books/{book}/notes/{cast}"), &json!({ "title": "No" })).await),
            ("DELETE note", app.delete(&format!("/api/books/{book}/notes/{cast}")).await),
            (
                "import",
                app.post(&format!("/api/books/{book}/import/confirm"), &json!({ "chapters": [] })).await,
            ),
            ("DELETE book", app.delete(&format!("/api/books/{book}")).await),
        ];
        for (label, r) in writes {
            assert_eq!(r.status, StatusCode::UPGRADE_REQUIRED, "{label} ({client:?}): {}", r.json);
            assert_eq!(r.json["required_schema"], 2, "{label}");
        }

        // Reads still answer: the client needs them to show its upgrade banner.
        assert_eq!(app.get(&format!("/api/books/{book}")).await.status, StatusCode::OK);
        assert_eq!(app.get(&format!("/api/books/{book}/chapters")).await.status, StatusCode::OK);
        assert_eq!(app.get("/api/books").await.status, StatusCode::OK);

        // Beta readers and the agent are never gated.
        assert_eq!(app.get(&format!("/api/beta/{beta}")).await.status, StatusCode::OK);
        let r = app
            .post(
                &format!("/api/beta/{beta}/feedback"),
                &json!({ "chapter_id": one, "selected_text": "first", "context_block": "the first line", "comment": "nice" }),
            )
            .await;
        assert!(r.status.is_success(), "beta feedback: {} {}", r.status, r.json);
        mcp(&mut app, &token, "list_notes", json!({ "book_id": book })).await;
    }
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"], "nothing was written");

    // Another book, not flagged, serves the old client as before.
    app.set_client(Some(SCHEMA_2_CLIENT));
    let other = app.create_book("Not Flagged").await;
    app.set_client(Some(SCHEMA_1_CLIENT));
    let r = app.post(&format!("/api/books/{other}/chapters"), &json!({ "title": "Fine" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let (status, _) = app.get_bytes(&format!("/api/books/{other}/sync/heads")).await;
    assert_eq!(status, StatusCode::OK);

    // A stranger still learns nothing.
    app.logout_local();
    app.register("stranger", "password123").await;
    let r = app.put(&format!("/api/books/{book}"), &json!({ "title": "Mine" })).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
}

// ── Off by default, and the audit ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_flag_empty_nothing_is_created_or_gated() {
    if common::projects_everywhere() {
        return; // This suite run flags every book on purpose.
    }
    let mut app = TestApp::new_frozen().await;
    app.set_client(Some(SCHEMA_1_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Plain").await;
    app.create_chapter(&book, "One").await;
    assert!(app.state().projects.is_off());
    assert_eq!(app.boot_projects().await, projects::BootSummary::default());
    assert!(!has_project(&app, &book));
    let (status, _) = app.get_bytes(&format!("/api/books/{book}/sync/book:{book}")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_audit_migrates_every_book_in_memory_and_writes_nothing() {
    let mut app = TestApp::new_frozen().await;
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    for title in ["A", "B"] {
        let book = app.create_book(title).await;
        let ch = app.create_chapter(&book, "One").await;
        put_chapter_text(&mut app, &book, &ch, "text").await;
        create_note(&mut app, &book, "Note", None).await;
    }
    let before = snapshot_dir(app.crdt_dir());
    let summary = projects::audit(app.state()).await;
    assert_eq!((summary.books, summary.refused, summary.mismatched), (2, 0, 0), "{summary:?}");
    assert_eq!(snapshot_dir(app.crdt_dir()), before, "the audit wrote nothing");
}

// ── Review fixes: stale and unreadable projects, deletes and imports that refuse ──

/// Every key the store holds under `prefix`, with its bytes.
fn store_keys(app: &TestApp, prefix: &str) -> BTreeMap<String, Vec<u8>> {
    sync::store_list(app.crdt_dir(), prefix)
        .expect("store")
        .into_iter()
        .map(|k| {
            let v = sync::store_get(app.crdt_dir(), &k).expect("store").unwrap_or_default();
            (k, v)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_project_counts_as_existing_and_is_refused_never_re_seeded() {
    let (mut app, book, _, _) = flagged_book().await;
    app.boot_projects().await;
    let doc = projects::doc_id(&book);
    sync::store_put(app.crdt_dir(), &format!("{doc}/manifest"), b"{ not a manifest").unwrap();
    assert!(sync::doc_exists(app.crdt_dir(), &doc).unwrap(), "an unparseable manifest still exists");
    let project = store_keys(&app, &format!("{doc}/"));

    app.flag_projects(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"], "served from book:");
    assert!(!app.state().is_project_book(&book));
    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.refused), (0, 1), "{boot:?}");
    assert_eq!(store_keys(&app, &format!("{doc}/")), project, "never re-seeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_that_cannot_list_the_project_removes_nothing() {
    let (mut app, book, _, _) = flagged_book().await;
    app.boot_projects().await;
    let doc = projects::doc_id(&book);
    sync::store_put(app.crdt_dir(), &format!("{doc}/manifest"), b"{ not a manifest").unwrap();
    let store = store_keys(&app, "");

    let r = app.delete(&format!("/api/books/{book}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    assert_eq!(store_keys(&app, ""), store, "nothing removed from the store");
    let list = app.get("/api/books").await;
    assert!(list.json.to_string().contains(&book), "still a book: {}", list.json);
    let archived = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with(&book)))
        .unwrap_or(false);
    assert!(!archived, "no partial archive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_import_leaves_no_orphan_bodies() {
    let (mut app, book, _, _) = flagged_book().await;
    app.boot_projects().await;
    // No manuscript for the chapters to go in, so the import's structure edit is refused
    // (409). (Before P7a a nested scene was enough: the adapter refused non-flat books.)
    trash_the_manuscript(&app, &book);
    let bodies = store_keys(&app, "chapter:");
    let owners = store_keys(&app, "_owners/");

    let md = b"# Imported\n\nSome imported prose.\n\n# Another\n\nMore.\n";
    let r = app.post_multipart(&format!("/api/books/{book}/import/confirm"), "draft.md", md).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert_eq!(store_keys(&app, "chapter:"), bodies, "the bodies it wrote were removed");
    assert_eq!(store_keys(&app, "_owners/"), owners, "and their owner records");
}

// ── P4: the pre-projects backup ─────────────────────────────────────────────

use plotweb_server::projects::backup::{self as pre_projects, Coverage};

/// Every finished pre-projects backup directory.
fn pre_projects_dirs(app: &TestApp) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(app.backup_root()) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            p.is_dir() && name.starts_with(pre_projects::PREFIX) && !name.ends_with(".partial")
        })
        .collect();
    dirs.sort();
    dirs
}

fn marker_exists(app: &TestApp) -> bool {
    pre_projects::marker_path(app.backup_root()).exists()
}

/// What the marker lists: `(covers, scope)` per backup.
fn marker_backups(app: &TestApp) -> Vec<(Vec<String>, String)> {
    pre_projects::read(app.backup_root()).backups.into_iter().map(|m| (m.covers, m.scope)).collect()
}

/// Start from no pre-projects backup at all (`PLOTWEB_TEST_PROJECTS=1` may have taken
/// one already).
fn forget_backups(app: &TestApp) {
    let _ = std::fs::remove_file(pre_projects::marker_path(app.backup_root()));
    for d in pre_projects_dirs(app) {
        std::fs::remove_dir_all(d).unwrap();
    }
    app.state().projects.set_coverage(Coverage::default());
}

/// Every key in the store that belongs to phase P: project documents and records.
fn project_keys(app: &TestApp) -> BTreeMap<String, Vec<u8>> {
    let mut keys = store_keys(app, "project:");
    keys.extend(store_keys(app, "_projects/"));
    keys
}

async fn sync_heads_as_schema_1(app: &mut TestApp, book: &str) -> Value {
    app.set_client(Some(SCHEMA_1_CLIENT));
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    app.set_client(Some(SCHEMA_2_CLIENT));
    assert_eq!(r.status, StatusCode::OK, "not gated: {}", r.json);
    r.json
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_flagged_takes_no_backup() {
    let (mut app, _book, _, _) = unflagged_book().await;
    forget_backups(&app);
    app.flag_projects("");
    std::fs::create_dir_all(app.backup_root()).unwrap();
    let off = app.backup_root().join("flag-file");
    std::fs::write(&off, "off\n").unwrap();
    app.flag_projects(&format!("@{}", off.display()));
    assert!(pre_projects_dirs(&app).is_empty() && !marker_exists(&app));
    // A file that goes missing is a flag nobody set: every book (P7d), so a backup.
    std::fs::remove_file(&off).unwrap();
    app.flag_projects(&format!("@{}", off.display()));
    assert_eq!(pre_projects_dirs(&app).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_backup_covers_what_was_flagged_and_a_wider_flip_takes_a_fresh_one() {
    let (mut app, book, _, _) = unflagged_book().await;
    let other = app.create_book("Other").await;
    forget_backups(&app);

    // The canary: one book.
    app.flag_projects(&book);
    let dirs = pre_projects_dirs(&app);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    assert_eq!(marker_backups(&app), vec![(vec![book.clone()], "full".to_string())]);
    assert!(app.state().projects.coverage().covers(&book));
    assert!(!app.state().projects.coverage().covers(&other));
    // What it holds: the whole canonical store as it was, before any project.
    let copy = dirs[0].join("crdt");
    assert!(sync::canonical_snapshot(&copy, &format!("book:{book}")).unwrap().is_some());
    assert!(sync::store_list(&copy, "project:").unwrap().is_empty(), "taken before any project");
    assert!(sync::store_list(&copy, "_projects/").unwrap().is_empty());
    assert!(dirs[0].join("rhypedb").is_dir() && dirs[0].join("sqlite").is_dir());
    assert!(dirs[0].join("MANIFEST.json").is_file());
    let boot = app.boot_projects().await;
    assert_eq!(boot.created, 1, "{boot:?}");

    // Covered: a second boot takes nothing.
    app.flag_projects(&book);
    assert_eq!(pre_projects_dirs(&app), dirs);

    // The wider flip: `other` has no project and no backup covers it: a fresh one.
    app.flag_projects("*");
    let wider = pre_projects_dirs(&app);
    assert_eq!(wider.len(), 2, "{wider:?}");
    assert_eq!(
        marker_backups(&app),
        vec![(vec![book.clone()], "full".to_string()), (vec!["*".to_string()], "full".to_string())]
    );
    let fresh = wider.iter().find(|d| !dirs.contains(d)).unwrap().join("crdt");
    assert!(sync::canonical_snapshot(&fresh, &format!("book:{other}")).unwrap().is_some());
    assert!(sync::store_list(&fresh, &format!("project:{other}")).unwrap().is_empty(), "before other's project");
    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.existing), (1, 1), "{boot:?}");
    app.flag_projects("*");
    assert_eq!(pre_projects_dirs(&app), wider, "every book covered or projected: none taken");

    // A lost marker while both have projects: nothing to cover, nothing taken, served.
    std::fs::remove_file(pre_projects::marker_path(app.backup_root())).unwrap();
    app.flag_projects("*");
    assert_eq!(pre_projects_dirs(&app), wider);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(app.state().is_project_book(&book));
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Project);

    // An unreadable marker: the same; a new book then gets a fresh (runtime) backup and
    // the unreadable marker is kept beside the new one.
    std::fs::write(pre_projects::marker_path(app.backup_root()), b"{ garbage").unwrap();
    app.flag_projects("*");
    assert!(app.state().projects.coverage().unreadable.is_some());
    assert_eq!(pre_projects_dirs(&app), wider);
    let born = app.create_book("Born Flagged").await;
    assert!(has_project(&app, &born));
    assert_eq!(pre_projects_dirs(&app).len(), 3);
    assert_eq!(marker_backups(&app), vec![(vec!["*".to_string()], "canonical".to_string())]);
    let kept = std::fs::read_dir(app.backup_root())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("pre-projects.json.unreadable-"))
        .count();
    assert_eq!(kept, 1);
    app.restart().await;
    assert_eq!(pre_projects_dirs(&app).len(), 3);
    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.existing, boot.refused), (0, 3, 0), "{boot:?}");
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Project);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_backup_creates_nothing_and_leaves_every_flagged_book_on_book_ungated() {
    let (mut app, book, chapters, _) = unflagged_book().await;
    forget_backups(&app);
    app.flag_projects_without_backup(&book);
    let failed = app.take_projects_backup(u64::MAX);
    assert!(failed.failed.is_some(), "{failed:?}");
    assert!(pre_projects_dirs(&app).is_empty() && !marker_exists(&app), "nothing half-made left");
    let partials = std::fs::read_dir(app.backup_root()).unwrap().flatten().count();
    assert_eq!(partials, 0, "no partial copy left");

    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.refused), (0, 1), "{boot:?}");
    assert!(!app.state().is_project_book(&book));
    // Reads and writes keep working, on book:.
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    // Not gated: an old client syncs book:, and a schema-1 REST write is accepted.
    let heads = sync_heads_as_schema_1(&mut app, &book).await;
    assert!(!heads.as_object().unwrap().contains_key(&projects::doc_id(&book)), "{heads}");
    app.set_client(Some(SCHEMA_1_CLIENT));
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[0]), &json!({ "title": "First" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    app.set_client(Some(SCHEMA_2_CLIENT));
    // A new flagged book gets no project either: the next attempt is a minute away.
    app.flag_projects_without_backup("*");
    let fresh = app.create_book("Born Flagged").await;
    assert!(!has_project(&app, &fresh));
    assert!(project_keys(&app).is_empty(), "no project was created anywhere");
    assert!(pre_projects_dirs(&app).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lazy_creation_takes_a_canonical_backup_first() {
    // Flagged at runtime (the `@file`) in a process that took no backup at boot.
    let (mut app, book, _, _) = unflagged_book().await;
    forget_backups(&app);
    app.flag_projects_without_backup(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"], "first touch");
    assert!(has_project(&app, &book));
    let dirs = pre_projects_dirs(&app);
    assert_eq!(dirs.len(), 1);
    assert_eq!(marker_backups(&app), vec![(vec![book.clone()], "canonical".to_string())]);
    let copy = dirs[0].join("crdt");
    assert!(sync::canonical_snapshot(&copy, &format!("book:{book}")).unwrap().is_some());
    assert!(sync::store_list(&copy, "project:").unwrap().is_empty(), "taken before the project");
    // A new book under `*`: not covered by the one-book backup, so one more, then none.
    app.flag_projects_without_backup("*");
    let fresh = app.create_book("Born Flagged").await;
    assert!(has_project(&app, &fresh));
    assert_eq!(pre_projects_dirs(&app).len(), 2);
    let again = app.create_book("Born Flagged Too").await;
    assert!(has_project(&app, &again));
    assert_eq!(pre_projects_dirs(&app).len(), 2, "covered by the `*` backup");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_backup_leaves_the_book_on_book_and_is_tried_again_at_most_once_a_minute() {
    let (mut app, book, _, _) = unflagged_book().await;
    forget_backups(&app);
    app.state().projects.set_reserve(u64::MAX);
    app.flag_projects_without_backup(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(!has_project(&app, &book));
    assert!(!app.state().is_project_book(&book));
    assert!(app.state().projects.coverage().failed.is_some());
    sync_heads_as_schema_1(&mut app, &book).await;
    // There is room again: not before the minute is over, and not gated meanwhile.
    app.state().projects.set_reserve(0);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(!has_project(&app, &book) && pre_projects_dirs(&app).is_empty() && !marker_exists(&app));
    sync_heads_as_schema_1(&mut app, &book).await;

    // Over, and full again: the attempt is refused, nothing is created without a backup,
    // and the book is still not gated.
    app.state().projects.set_retry_every(std::time::Duration::ZERO);
    app.state().projects.set_reserve(u64::MAX);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(!has_project(&app, &book) && !app.state().is_project_book(&book));
    assert_eq!(std::fs::read_dir(app.backup_root()).map(|d| d.count()).unwrap_or(0), 0, "nothing half-made");
    sync_heads_as_schema_1(&mut app, &book).await;

    // Then the book's next request takes it, and the book gets its project: no restart.
    app.state().projects.set_reserve(0);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(has_project(&app, &book) && app.state().is_project_book(&book));
    assert!(app.state().projects.coverage().failed.is_none());
    assert_eq!(marker_backups(&app), vec![(vec![book.clone()], "canonical".to_string())]);
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Project);
}

/// The same after the *boot's* backup failed, which every deploy with a full disk meets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_that_failed_at_boot_is_made_up_for_by_the_books_next_request() {
    let (mut app, book, _, _) = unflagged_book().await;
    forget_backups(&app);
    app.flag_projects_without_backup(&book);
    assert!(app.take_projects_backup(u64::MAX).failed.is_some());
    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.refused), (0, 1), "{boot:?}");
    app.state().projects.set_reserve(0);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(!has_project(&app, &book), "a minute apart");
    app.state().projects.set_retry_every(std::time::Duration::ZERO);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(has_project(&app, &book) && app.state().is_project_book(&book));
    assert_eq!(pre_projects_dirs(&app).len(), 1);
}

// ── P4: fold-back ───────────────────────────────────────────────────────────

/// The stored `book:` document's structure.
fn book_view(app: &TestApp, book: &str) -> BookStructure {
    let bytes = sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}"))
        .unwrap()
        .expect("a book document");
    plotweb_crdt::materialize_book_structure(&bytes).unwrap()
}

/// What a reader sees of a structure: chapters, the notes tree and note titles.
fn shape(s: &BookStructure) -> (Vec<(String, String)>, Vec<String>, BTreeMap<String, Vec<String>>, BTreeMap<String, String>) {
    (s.chapters.clone(), s.root_order.clone(), s.children.clone(), s.note_titles.clone())
}

fn in_step_record(app: &TestApp, book: &str) -> Value {
    let bytes = sync::store_get(app.crdt_dir(), &projects::seed_key(book)).unwrap().expect("record");
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rolled_back_book_is_folded_back_at_boot_and_at_runtime() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let seeded_at = in_step_record(&app, &book)["seeded_at"].clone();

    // Edits while project-backed reach only the project.
    let three = app.create_chapter(&book, "Three").await;
    let r = app
        .put(&format!("/api/books/{book}/notes/{}", notes[1]), &json!({ "title": "Heroine" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(book_view(&app, &book).chapters.len(), 2);
    assert!(projects::project_moved_past_in_step(app.crdt_dir(), &book).unwrap());

    // Rollback at boot: emptied flag, restart.
    app.flag_projects("");
    app.restart().await;
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (1, 0), "{boot:?}");
    let folded = book_view(&app, &book);
    assert_eq!(shape(&folded), shape(&project_view(&app, &book)), "book: is the project's view");
    assert_eq!(folded.chapters.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), [chapters[0].clone(), chapters[1].clone(), three.clone()]);
    assert_eq!(folded.note_titles.get(&notes[1]).map(String::as_str), Some("Heroine"));
    assert!(!projects::project_moved_past_in_step(app.crdt_dir(), &book).unwrap());
    let record = in_step_record(&app, &book);
    assert_eq!(record["how"], "fold-back");
    assert_eq!(record["seeded_at"], seeded_at, "the record keeps when the project was made");
    assert!(record["project_heads"].is_array());
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two", "Three"]);

    // Equal: nothing written, by boots or reads.
    let state = book_doc_state(&app, &book);
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (0, 0), "{boot:?}");
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two", "Three"]);
    assert_eq!(book_doc_state(&app, &book), state, "no write when equal");

    // Runtime: flagged again (nothing to catch up), a project edit, then the `@file`
    // emptied — the next request folds back before it reads book:.
    app.flag_projects(&book);
    let boot = app.boot_projects().await;
    assert_eq!((boot.existing, boot.caught_up, boot.refused), (1, 0, 0), "{boot:?}");
    let runtime = create_note(&mut app, &book, "Runtime", None).await;
    assert!(!book_view(&app, &book).note_titles.contains_key(&runtime));
    app.flag_projects("");
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert!(r.json.to_string().contains("Runtime"), "{}", r.json);
    assert!(book_view(&app, &book).note_titles.contains_key(&runtime), "folded back at runtime");
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Book);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_back_is_refused_when_book_moved_past_the_in_step_point() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    app.create_chapter(&book, "Only in the project").await;
    // Something wrote book: behind the project's back (a hand edit, a restored file).
    let edited = sync::edit_structure::<String>(app.crdt_dir(), &book, |s| {
        s.chapters[0].1 = "Stray".into();
        Ok(Vec::new())
    })
    .unwrap();
    assert!(matches!(edited, sync::StructureEdit::Applied(true)));
    let stray = book_doc_state(&app, &book);
    let project = project_keys(&app);

    app.flag_projects("");
    assert_eq!(chapter_titles(&mut app, &book).await, ["Stray", "Two"], "served as it is");
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_refused), (0, 1), "{boot:?}");
    assert_eq!(book_doc_state(&app, &book), stray, "book: is never overwritten");
    assert_eq!(project_keys(&app), project, "nor the project or its record");
    // book: stays writable (it is what is served).
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

// ── P4: a request racing the flag change ────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_racing_the_flag_change_never_writes_book_before_the_fold_back() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    let only = create_note(&mut app, &book, "Only in the project", None).await;

    // A REST write routed while the book is project-backed, held at the project's lock
    // while the flag is emptied.
    let lock = app.state().doc_locks.for_doc(&projects::doc_id(&book));
    let guard = lock.clone().lock_owned().await;
    let rename = app.detached(
        "PUT",
        &format!("/api/books/{book}/chapters/{}", chapters[1]),
        Some(json!({ "title": "Raced" })),
        None,
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!rename.is_finished(), "it waits for the project's lock");
    app.flag_projects("");
    drop(guard);
    let (status, body) = rename.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    // book: was folded back before the write landed: it holds both.
    let book_now = book_view(&app, &book);
    assert!(book_now.note_titles.contains_key(&only), "the project's note was folded back first");
    assert_eq!(book_now.chapters[1].1, "Raced");
    assert_eq!(project_view(&app, &book).chapters[1].1, "Two", "the project did not take it");

    // A device's round on the project, held the same way while the flag empties: 404
    // (the P3 client's rollback notice), and the project is not written.
    app.flag_projects(&book);
    let project_doc = projects::doc_id(&book);
    let uri = format!("/api/books/{book}/sync/{project_doc}");
    let (status, bytes) = app.get_bytes(&uri).await;
    assert_eq!(status, StatusCode::OK);
    let mut device = Project::load(&bytes).unwrap();
    let mut node = NodeRecord::new(NodeId::new("n-raced"), Kind::Node);
    node.title = "Raced in".into();
    node.body = Some("node:n-raced".into());
    device.create_at(node, &NodeId::notes_root(), 0).unwrap();
    let msg = device.doc_mut().sync().generate_sync_message(&mut SyncState::new()).unwrap().encode();
    let heads = sync::doc_heads(app.crdt_dir(), &project_doc).unwrap();
    let guard = lock.clone().lock_owned().await;
    let round = app.detached("POST", &uri, None, Some(msg.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!round.is_finished());
    app.flag_projects("");
    drop(guard);
    let (status, _) = round.await.unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(sync::doc_heads(app.crdt_dir(), &project_doc).unwrap(), heads, "not written");

    // And the other way: a round on book: held while the book is flagged again is 410.
    let book_doc = format!("book:{book}");
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/sync/{book_doc}")).await;
    assert_eq!(status, StatusCode::OK);
    let mut legacy = automerge::AutoCommit::load(&bytes).unwrap();
    let msg = legacy.sync().generate_sync_message(&mut SyncState::new()).unwrap().encode();
    let before = book_doc_state(&app, &book);
    let guard = lock.clone().lock_owned().await;
    let round = app.detached("POST", &format!("/api/books/{book}/sync/{book_doc}"), None, Some(msg));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!round.is_finished());
    app.flag_projects(&book);
    drop(guard);
    let (status, _) = round.await.unwrap();
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(book_doc_state(&app, &book), before);
}

// ── P4: re-flag = catch-up, never re-seed ───────────────────────────────────

fn catchup_dirs(app: &TestApp, book: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(app.backup_root().join("project-catchup")) else { return Vec::new() };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(book))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_flagged_book_is_caught_up_keeping_project_only_state() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    let (one, two) = (chapters[0].clone(), chapters[1].clone());
    let (cast, hero) = (notes[0].clone(), notes[1].clone());
    let doc = projects::doc_id(&book);
    let seed_heads = sync::doc_heads(app.crdt_dir(), &doc).unwrap().unwrap();
    let seeded_at = in_step_record(&app, &book)["seeded_at"].clone();

    // Project-only state: a deleted subtree (trash + took) and, from two devices, a note
    // made under it concurrently (recovered to the notes root, ParentDeleted).
    let doomed = create_note(&mut app, &book, "Doomed", None).await;
    let (mut a, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let mut b = Project::load(&a.save()).unwrap();
    b.doc_mut().set_actor(automerge::ActorId::random());
    a.delete_subtree(&NodeId::new(cast.as_str())).unwrap();
    let mut late = NodeRecord::new(NodeId::new("n-late"), Kind::Node);
    late.title = "Late".into();
    late.body = Some("note:n-late".into());
    b.create_at(late, &NodeId::new(cast.as_str()), 0).unwrap();
    a.merge(&mut b).unwrap();
    sync::save_project_doc(app.crdt_dir(), &doc, &a.save()).unwrap();
    let tree = a.tree();
    assert!(tree.is_deleted(&cast) && tree.is_deleted(&hero));
    assert_eq!(tree.recovered().get(&NodeId::new("n-late")), Some(&plotweb_common::tree::Recovery::ParentDeleted));
    let took = tree.record(&cast).unwrap().took.clone();
    assert!(took.is_some());
    let project_heads = a_heads(&app, &book);

    // Rollback, then legacy edits on book: (chapters added, renamed, reordered, deleted;
    // notes added, moved, deleted).
    app.flag_projects("");
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"], "folded back");
    let three = app.create_chapter(&book, "Three").await;
    let r = app.put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "title": "Second" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(&format!("/api/books/{book}/chapters/reorder"), &json!({ "chapter_ids": [three, one, two] }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{one}")).await.status, StatusCode::OK);
    let places = create_note(&mut app, &book, "Places", None).await;
    let spot = create_note(&mut app, &book, "Spot", None).await;
    let r = app
        .put(&format!("/api/books/{book}/notes/move"), &json!({ "note_id": spot, "new_parent_id": places, "index": 0 }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(app.delete(&format!("/api/books/{book}/notes/{doomed}")).await.status, StatusCode::OK);
    let rolled_back = book_view(&app, &book);
    assert_eq!(a_heads(&app, &book), project_heads, "the project is not written while rolled back");

    // Re-flag: the first touch catches the project up.
    app.flag_projects(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["Three", "Second"]);
    assert!(app.state().is_project_book(&book));
    let view = project_view(&app, &book);
    assert_eq!(shape(&view), shape(&rolled_back), "the project reads as book: did");
    assert_eq!(view.children.get(&places), Some(&vec![spot.clone()]));
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let tree = project.tree();
    assert!(tree.is_deleted(&one) && tree.is_deleted(&doomed), "deleted = trashed, not gone");
    assert!(tree.is_deleted(&cast) && tree.is_deleted(&hero));
    assert_eq!(tree.record(&cast).unwrap().took, took, "took survives");
    assert_eq!(tree.recovered().get(&NodeId::new("n-late")), Some(&plotweb_common::tree::Recovery::ParentDeleted), "recovery survives");
    // Never re-seeded: the history only grew from the original seed.
    for h in &seed_heads {
        let hash: automerge::ChangeHash = h.parse().unwrap();
        assert!(project.doc_mut().get_change_by_hash(&hash).is_some(), "seed change {h} kept");
    }
    let record = in_step_record(&app, &book);
    assert_eq!(record["how"], "catch-up");
    assert_eq!(record["seeded_at"], seeded_at);
    // The catch-up backup holds the project as it was before.
    let dirs = catchup_dirs(&app, &book);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let saved = sync::canonical_snapshot(&dirs[0].join("crdt"), &doc).unwrap().expect("project copy");
    let before = legacy_view(&Project::load(&saved).unwrap());
    assert_eq!(before.chapters.len(), 2);
    assert!(sync::store_get(&dirs[0].join("crdt"), &projects::seed_key(&book)).unwrap().is_some());

    // Idempotent: further boots and a restart write nothing, take no second backup.
    let heads = sync::doc_heads(app.crdt_dir(), &doc).unwrap();
    let state = book_doc_state(&app, &book);
    for _ in 0..2 {
        let boot = app.boot_projects().await;
        assert_eq!((boot.existing, boot.caught_up, boot.refused, boot.created), (1, 0, 0, 0), "{boot:?}");
    }
    app.restart().await;
    let boot = app.boot_projects().await;
    assert_eq!((boot.existing, boot.caught_up), (1, 0), "{boot:?}");
    assert_eq!(sync::doc_heads(app.crdt_dir(), &doc).unwrap(), heads);
    assert_eq!(book_doc_state(&app, &book), state);
    assert_eq!(catchup_dirs(&app, &book).len(), 1);
    assert_eq!(pre_projects_dirs(&app).len(), 1);
}

/// The project's stored heads (they do not move while the book is rolled back).
fn a_heads(app: &TestApp, book: &str) -> Vec<String> {
    sync::doc_heads(app.crdt_dir(), &projects::doc_id(book)).unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_catch_up_the_adapter_refuses_leaves_the_book_on_book_ungated() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    // A schema-2 device nests a scene: the project is no longer a flat book.
    let doc = projects::doc_id(&book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let mut scene = NodeRecord::new(NodeId::new("scene-1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:scene-1".into());
    project.create_at(scene, &NodeId::new(chapters[0].as_str()), 0).unwrap();
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();

    // Rolled back (folded back), then edited on book:.
    app.flag_projects("");
    assert_eq!(chapter_titles(&mut app, &book).await.len(), 2);
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Rolled back" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let project_doc_keys = store_keys(&app, &format!("{doc}/"));

    // Re-flagged: the catch-up is refused; the book stays on book:, ungated, as it is.
    app.flag_projects(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Rolled back"]);
    assert!(!app.state().is_project_book(&book), "refused: it needs a decision");
    assert_eq!(store_keys(&app, &format!("{doc}/")), project_doc_keys, "the project is not written");
    let heads = sync_heads_as_schema_1(&mut app, &book).await;
    assert!(!heads.as_object().unwrap().contains_key(&doc), "{heads}");
    assert!(!projects::has_project(app.crdt_dir(), &book), "the lock-free tools read book:");
    let boot = app.boot_projects().await;
    assert_eq!((boot.created, boot.existing, boot.refused), (0, 0, 1), "{boot:?}");
    assert_eq!(store_keys(&app, &format!("{doc}/")), project_doc_keys, "never re-seeded");
    // Retried on every flag change and boot, never stacking copies of the project.
    let copies = catchup_dirs(&app, &book).len();
    assert!(copies <= 1, "{copies}");
    for _ in 0..3 {
        app.flag_projects(&book);
        assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Rolled back"]);
        app.boot_projects().await;
    }
    assert_eq!(catchup_dirs(&app, &book).len(), copies, "one copy per project state per process");
}

// ── P4: a restore holds one decision across a flag change ───────────────────

/// A book with a checkpoint holding both chapters, then chapter Two deleted (and that
/// recorded): restoring the checkpoint brings Two back. Returns the checkpoint's id.
async fn restorable(app: &mut TestApp, book: &str, two: &str) -> String {
    assert!(checkpoint::flush(app.state(), NOW, NOW).await >= 1);
    let r = app.get(&format!("/api/books/{book}/history")).await;
    let with_two = r.json.as_array().unwrap()[0]["oid"].as_str().unwrap().to_string();
    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{two}")).await.status, StatusCode::OK);
    checkpoint::flush(app.state(), NOW, NOW).await;
    assert_eq!(chapter_titles(app, book).await, ["One"]);
    with_two
}

/// Start a restore that stops, holding its decision, at chapter `held`'s lock (taken by
/// the test), run `between`, then let it go. Returns the restore's status.
async fn restore_across(
    app: &mut TestApp,
    book: &str,
    checkpoint_id: &str,
    held: &str,
    between: impl FnOnce(&mut TestApp),
) -> StatusCode {
    let lock = app.state().doc_locks.for_doc(&format!("chapter:{held}"));
    let guard = lock.lock_owned().await;
    let restore = app.detached("POST", &format!("/api/books/{book}/history/{checkpoint_id}/restore"), Some(json!({})), None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!restore.is_finished(), "the restore waits at the chapter's lock");
    between(app);
    drop(guard);
    let (status, body) = tokio::time::timeout(Duration::from_secs(20), restore)
        .await
        .expect("the restore finishes (no deadlock)")
        .unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_book_flagged_mid_restore_neither_deadlocks_nor_loses_the_restore() {
    let (mut app, book, chapters, _) = unflagged_book().await;
    let with_two = restorable(&mut app, &book, &chapters[1]).await;
    restore_across(&mut app, &book, &with_two, &chapters[0], |app| app.flag_projects(&book)).await;
    // The restore finished on book: (what it decided); the next touch creates the project
    // from the restored book:.
    assert_eq!(book_view(&app, &book).chapters.len(), 2);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert!(has_project(&app, &book) && app.state().is_project_book(&book));
    assert_eq!(project_view(&app, &book).chapters.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_book_unflagged_mid_restore_keeps_the_restore_in_book() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    let with_two = restorable(&mut app, &book, &chapters[1]).await;
    restore_across(&mut app, &book, &with_two, &chapters[0], |app| app.flag_projects("")).await;
    // The restore went to the project (what it decided, under the lock); the fold-back
    // came after it and carries it into book:. Nothing silently reverted.
    assert_eq!(project_view(&app, &book).chapters.len(), 2);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    assert_eq!(book_view(&app, &book).chapters.len(), 2, "folded back with the restore in it");
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Book);
}

// ── P4: what book: cannot show is named, never listed wrongly, never removed ─

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_back_shows_only_what_book_can_and_names_the_rest() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    // A schema-2 device nests a scene under One and puts a scene-bodied node among the
    // chapters: book: can show neither (the second would open an empty chapter:odd).
    let doc = projects::doc_id(&book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let primary = project.tree().get(&chapters[0]).unwrap().parent.clone();
    let mut scene = NodeRecord::new(NodeId::new("scene-1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:scene-1".into());
    project.create_at(scene, &NodeId::new(chapters[0].as_str()), 0).unwrap();
    let mut odd = NodeRecord::new(NodeId::new("odd"), Kind::Node);
    odd.title = "Odd one".into();
    odd.body = Some("node:odd".into());
    project.create_at(odd, &primary, 2).unwrap();
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();
    let folded = projects::foldable(&project);
    assert_eq!(folded.hidden.len(), 2, "{:?}", folded.hidden);
    assert!(folded.hidden.iter().any(|h| h.starts_with("scene-1")) && folded.hidden.iter().any(|h| h.starts_with("odd")));
    assert!(legacy_view(&project).chapters.iter().any(|(id, _)| id == "odd"), "legacy_view would list it");
    let keys_before = store_keys(&app, &format!("{doc}/"));

    app.flag_projects("");
    let boot = app.boot_projects().await;
    assert_eq!((boot.folded_back, boot.fold_partial, boot.fold_refused), (1, 1, 0), "{boot:?}");
    let book_now = book_view(&app, &book);
    assert_eq!(book_now.chapters, vec![(chapters[0].clone(), "One".into()), (chapters[1].clone(), "Second".into())]);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    // Nothing removed from the project: the hidden nodes are still there, live.
    assert_eq!(store_keys(&app, &format!("{doc}/")), keys_before);
    let tree = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap().0.tree();
    assert!(tree.is_live("scene-1") && tree.is_live("odd"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_catch_up_never_removes_nodes_book_cannot_show() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    // A second manuscript (P9-style) with a chapter in it: invisible to book:.
    let doc = projects::doc_id(&book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let primary = project.tree().get(&chapters[0]).unwrap().parent.clone();
    let after = plotweb_common::tree::pos::after(project.tree().get(primary.as_str()).unwrap().pos.as_ref().unwrap());
    let draft = NodeId::new("ms-draft");
    project
        .create_manuscript(&draft, "Draft", &plotweb_common::tree::ManuscriptMeta::default(), after)
        .unwrap();
    let mut elsewhere = NodeRecord::new(NodeId::new("ch-elsewhere"), Kind::Node);
    elsewhere.title = "Elsewhere".into();
    elsewhere.body = Some("chapter:ch-elsewhere".into());
    project.create_at(elsewhere, &draft, 0).unwrap();
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();

    // Rollback (folded back partly), a legacy edit, then re-flag: caught up.
    app.flag_projects("");
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[0]), &json!({ "title": "First" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(!book_view(&app, &book).chapters.iter().any(|(id, _)| id == "ch-elsewhere"));
    app.flag_projects(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["First", "Two"]);
    assert!(app.state().is_project_book(&book), "caught up");
    let tree = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap().0.tree();
    assert!(tree.is_live("ch-elsewhere"), "not removed for being absent from book:");
    assert_eq!(tree.get("ch-elsewhere").unwrap().parent.as_str(), "ms-draft");
    assert_eq!(in_step_record(&app, &book)["how"], "catch-up");
}

// ── P4 final round: backup outside the lock, refusals on a flag change ──────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_runtime_backup_is_taken_without_holding_the_project_lock() {
    let (mut app, book, _, _) = unflagged_book().await;
    forget_backups(&app);
    app.flag_projects_without_backup(&book);
    // Someone else holds the book's project lock: the backup still lands, and only the
    // creation waits for the lock.
    let lock = app.state().doc_locks.for_doc(&projects::doc_id(&book));
    let guard = lock.lock_owned().await;
    let touch = app.detached("GET", &format!("/api/books/{book}/chapters"), None, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while pre_projects_dirs(&app).is_empty() {
        assert!(std::time::Instant::now() < deadline, "the backup was not taken while the lock was held");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!touch.is_finished(), "the creation waits for the project lock");
    assert!(!has_project(&app, &book));
    drop(guard);
    let (status, body) = tokio::time::timeout(Duration::from_secs(20), touch).await.expect("finishes").unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert!(has_project(&app, &book));
    assert_eq!(pre_projects_dirs(&app).len(), 1);
}

/// A project a P3 client cannot make: a scene nested under chapter One, and a
/// `node:`-bodied node among the chapters.
fn add_unshowable_nodes(app: &TestApp, book: &str, chapters: &[String]) {
    let doc = projects::doc_id(book);
    let (mut project, _) = projects::load_blocking(app.crdt_dir(), book).unwrap().unwrap();
    let primary = project.tree().get(&chapters[0]).unwrap().parent.clone();
    let mut scene = NodeRecord::new(NodeId::new("scene-1"), Kind::Node);
    scene.title = "A scene".into();
    scene.body = Some("node:scene-1".into());
    project.create_at(scene, &NodeId::new(chapters[0].as_str()), 0).unwrap();
    let mut odd = NodeRecord::new(NodeId::new("odd"), Kind::Node);
    odd.title = "Odd one".into();
    odd.body = Some("node:odd".into());
    project.create_at(odd, &primary, 2).unwrap();
    sync::save_project_doc(app.crdt_dir(), &doc, &project.save()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_catch_up_over_unshowable_nodes_is_refused_cleanly_and_they_survive() {
    let (mut app, book, chapters, notes) = flagged_book().await;
    app.boot_projects().await;
    add_unshowable_nodes(&app, &book, &chapters);
    let doc = projects::doc_id(&book);

    // Rollback (folded back partly), then legacy edits that touch neither hidden node.
    app.flag_projects("");
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Two"]);
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.put(&format!("/api/books/{book}/notes/{}", notes[1]), &json!({ "title": "Heroine" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let project_doc_keys = store_keys(&app, &format!("{doc}/"));

    // Re-flag: the adapter cannot apply book:'s edits over a project book: cannot show
    // whole, so the book is refused: on book:, ungated, the project untouched, one copy.
    app.flag_projects(&book);
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    assert!(!app.state().is_project_book(&book), "refused: it needs a decision");
    assert!(app.state().projects.is_refused(&book));
    assert_eq!(store_keys(&app, &format!("{doc}/")), project_doc_keys, "the project is not written");
    sync_heads_as_schema_1(&mut app, &book).await;
    assert_eq!(catchup_dirs(&app, &book).len(), 1);
    let tree = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap().0.tree();
    assert!(tree.is_live("scene-1") && tree.is_live("odd"), "both survive");
    assert_eq!(tree.get("scene-1").unwrap().parent.as_str(), chapters[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_is_cleared_when_the_flag_file_changes_the_book_and_rechecks_safely() {
    let (mut app, book, chapters, _) = flagged_book().await;
    app.boot_projects().await;
    add_unshowable_nodes(&app, &book, &chapters);
    app.flag_projects("");
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", chapters[1]), &json!({ "title": "Second" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    // Flagged through an `@file` (re-read on change): refused.
    let flags = app.backup_root().join("flag-file-dir");
    std::fs::create_dir_all(&flags).unwrap();
    let file = flags.join("projects-books");
    std::fs::write(&file, format!("{book}\n")).unwrap();
    app.flag_projects(&format!("@{}", file.display()));
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    assert!(app.state().projects.is_refused(&book));
    assert_eq!(catchup_dirs(&app, &book).len(), 1);
    // Unchanged file: still refused, nothing re-run.
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    assert!(app.state().projects.is_refused(&book));

    // Unflagged in the file: the refusal is cleared; the book is decided again (book:).
    std::fs::write(&file, "off").unwrap();
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    assert!(!app.state().projects.is_refused(&book));
    assert_eq!(projects::mode(app.state(), &book).await, projects::Mode::Book);

    // Flagged again: decided afresh — the catch-up is retried, refused again cleanly,
    // and its project copy reused (the project did not change).
    std::fs::write(&file, format!("{book}\n")).unwrap();
    assert_eq!(chapter_titles(&mut app, &book).await, ["One", "Second"]);
    assert!(app.state().projects.is_refused(&book));
    assert!(!app.state().is_project_book(&book));
    assert_eq!(catchup_dirs(&app, &book).len(), 1, "one copy per project state");
}
