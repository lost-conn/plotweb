//! Stop writing git (phase F, slice F6).
//!
//! On the first boot of an F6 build the server makes sure every book has a canonical
//! copy, backs everything up (verified git bundles, copies of the canonical store,
//! rhypedb and SQLite), tags each repository `pre-f6` and writes a marker. From then on
//! git is a frozen archive: nothing writes it, every book reads and writes the canonical
//! store, new books get no repository, and a deleted book's repository is moved aside
//! rather than destroyed. If the backup cannot be taken the server stays in F5 mode
//! (mirror running, git written) and says why.

use crate::common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use automerge::transaction::Transactable;
use automerge::{AutoCommit, ReadDoc, ROOT};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::TestApp;
use plotweb_crdt::BodyKind;
use plotweb_server::{checkpoint, f6, mirror};
use serde_json::{json, Value};

const NOW: Duration = Duration::ZERO;

fn doc_json(text: &str) -> String {
    format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
    )
}

/// Every file under `dir` (repositories, working trees, `.git` internals), by relative
/// path. Two equal snapshots mean nothing in the directory was written.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else if let Ok(bytes) = std::fs::read(&p) {
                out.insert(p.strip_prefix(root).unwrap().to_path_buf(), bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn head(repo: &Path) -> String {
    git2::Repository::open(repo)
        .expect("repo")
        .head()
        .expect("head")
        .target()
        .expect("oid")
        .to_string()
}

fn canonical_bytes(app: &TestApp, doc: &str) -> Vec<u8> {
    plotweb_server::sync::canonical_snapshot(app.crdt_dir(), doc)
        .expect("store")
        .unwrap_or_else(|| panic!("{doc}: no canonical copy"))
}

/// The update a device pushes after editing a body it shares with the server.
fn edit_as_update(held: &[u8], new_content: &str, kind: BodyKind) -> Vec<u8> {
    use yrs::updates::decoder::Decode;
    use yrs::{ReadTxn, Transact};

    let edited = plotweb_crdt::apply_content(held, new_content, kind).expect("edit");
    let server = yrs::Doc::new();
    server
        .transact_mut()
        .apply_update(yrs::Update::decode_v1(held).expect("decodable"))
        .expect("apply");
    let server_sv = server.transact().state_vector();
    let peer = yrs::Doc::new();
    peer.transact_mut()
        .apply_update(yrs::Update::decode_v1(&edited).expect("decodable"))
        .expect("apply");
    peer.transact().encode_diff_v1(&server_sv)
}

async fn device_body_edit(app: &mut TestApp, book: &str, doc: &str, text: &str, kind: BodyKind) {
    let held = canonical_bytes(app, doc);
    let (status, _) = app
        .post_bytes(
            &format!("/api/books/{book}/sync/{doc}/update"),
            &edit_as_update(&held, &doc_json(text), kind),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "device update of {doc}");
}

/// A device appending a chapter to the book's structure through the sync endpoint.
async fn device_appends_chapter(app: &mut TestApp, book: &str, id: &str, title: &str) {
    // A project-backed book (phase P, P2): the same edit by a schema-2 device.
    if app.state().is_project_book(book) {
        let mut doc = AutoCommit::new();
        common::sync_book_doc(app, book, &mut doc).await;
        let list = doc.get(ROOT, "chapters").unwrap().unwrap().1;
        let titles = doc.get(ROOT, "chapter_titles").unwrap().unwrap().1;
        let at = doc.length(&list);
        doc.insert(&list, at, id).unwrap();
        doc.put(&titles, id, title).unwrap();
        common::sync_book_doc(app, book, &mut doc).await;
        return;
    }
    let uri = format!("/api/books/{book}/sync/book:{book}");
    let mut doc = AutoCommit::new();
    let mut state = SyncState::new();
    let mut edited = false;
    for _ in 0..40 {
        if !edited && doc.get(ROOT, "chapters").unwrap().is_some() {
            let list = doc.get(ROOT, "chapters").unwrap().unwrap().1;
            let titles = doc.get(ROOT, "chapter_titles").unwrap().unwrap().1;
            let at = doc.length(&list);
            doc.insert(&list, at, id).unwrap();
            doc.put(&titles, id, title).unwrap();
            edited = true;
        }
        let Some(msg) = doc.sync().generate_sync_message(&mut state) else {
            if edited {
                return;
            }
            continue;
        };
        let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
        assert_eq!(status, StatusCode::OK, "structure sync round");
        if !reply.is_empty() {
            let reply = SyncMessage::decode(&reply).expect("decodable reply");
            doc.sync().receive_sync_message(&mut state, reply).expect("integrate");
        }
    }
    assert!(edited, "the device never received the book document");
}

async fn put_chapter(app: &mut TestApp, book: &str, chapter: &str, body: Value) {
    let r = app.put(&format!("/api/books/{book}/chapters/{chapter}"), &body).await;
    assert_eq!(r.status, StatusCode::OK, "chapter write: {}", r.json);
}

async fn create_note(app: &mut TestApp, book: &str, title: &str, parent: Option<&str>) -> String {
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": title, "parent_id": parent }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "create note: {}", r.json);
    r.json["id"].as_str().unwrap().to_string()
}

/// A book written in an F5 server the way production's are: a chapter with prose, a
/// note, cut over. Returns (book, chapter, note).
async fn f5_book(app: &mut TestApp, title: &str, text: &str) -> (String, String, String) {
    let book = app.create_book(title).await;
    app.cut_over(&book).await;
    let ch = app.create_chapter(&book, "One").await;
    put_chapter(app, &book, &ch, json!({ "content": doc_json(text) })).await;
    let note = create_note(app, &book, "Mira", None).await;
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "content": doc_json("a keeper") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    (book, ch, note)
}

fn backup_dirs(app: &TestApp) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(app.backup_root())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.file_name().unwrap().to_string_lossy().starts_with("pre-f6-"))
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

fn marker(app: &TestApp) -> Value {
    let bytes = std::fs::read(f6::marker_path(app.backup_root())).expect("marker");
    serde_json::from_slice(&bytes).expect("marker json")
}

// ── MCP helpers ─────────────────────────────────────────────────────────────────────

async fn mint(app: &mut TestApp) -> String {
    let r = app.post("/api/tokens", &json!({ "label": "agent", "book_ids": null })).await;
    assert_eq!(r.status, StatusCode::CREATED, "create token: {}", r.json);
    r.json["token"].as_str().unwrap().to_string()
}

/// The raw `result` of an MCP tool call (errors included).
async fn mcp_result(app: &mut TestApp, token: &str, tool: &str, args: Value) -> Value {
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
    resp["result"].clone()
}

async fn mcp_call(app: &mut TestApp, token: &str, tool: &str, args: Value) -> Value {
    let result = mcp_result(app, token, tool, args).await;
    assert_ne!(result["isError"], json!(true), "{tool} failed: {result}");
    let first = result["content"][0]["text"].as_str().unwrap_or_default().to_string();
    serde_json::from_str(&first).unwrap_or(Value::String(first))
}

// ── Tests ───────────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_and_device_writes_leave_every_repository_untouched() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, note) = f5_book(&mut app, "Old Novel", "from the git era").await;
    let ch2 = app.create_chapter(&book, "Two").await;
    mirror::flush(app.state(), NOW, NOW).await;

    app.boot(None).await;
    assert!(!app.state().git_is_live(), "the transition should have frozen git");
    let before = snapshot(app.book_dir());
    assert!(!before.is_empty());

    // REST: chapters, notes, structure, book metadata.
    let new_ch = app.create_chapter(&book, "Three").await;
    put_chapter(&mut app, &book, &ch, json!({ "title": "One, renamed", "content": doc_json("rewritten on the web") })).await;
    put_chapter(&mut app, &book, &new_ch, json!({ "content": doc_json("a brand new chapter") })).await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/reorder"), &json!({ "chapter_ids": [new_ch, ch, ch2] }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{ch2}")).await.status, StatusCode::OK);
    let child = create_note(&mut app, &book, "Child", Some(&note)).await;
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "title": "Mira Vale", "content": doc_json("edited note") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(&format!("/api/books/{book}/notes/move"), &json!({ "note_id": child, "new_parent_id": null, "index": 0 }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(
            &format!("/api/books/{book}/notes/tree"),
            &json!({ "tree": { "root_order": [note, child], "children": {}, "collapsed": [] } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let doomed = create_note(&mut app, &book, "Doomed", None).await;
    assert_eq!(app.delete(&format!("/api/books/{book}/notes/{doomed}")).await.status, StatusCode::OK);
    let r = app
        .put(&format!("/api/books/{book}"), &json!({ "title": "Renamed Novel", "description": "now canonical" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    // Device: a body and the structure, through sync.
    device_body_edit(&mut app, &book, &format!("chapter:{ch}"), "written on the phone", BodyKind::Chapter).await;
    device_body_edit(&mut app, &book, &format!("note:{note}"), "noted on the phone", BodyKind::Note).await;
    let device_ch = uuid::Uuid::new_v4().to_string();
    device_appends_chapter(&mut app, &book, &device_ch, "From the phone").await;

    // The mirror has nothing to do, and checkpoints still happen.
    assert_eq!(mirror::flush(app.state(), NOW, NOW).await, 0);
    assert!(checkpoint::flush(app.state(), NOW, NOW).await >= 1);

    assert!(before == snapshot(app.book_dir()), "a write reached a git repository in F6");

    // Every write landed canonically.
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.json["title"], "Renamed Novel");
    assert_eq!(r.json["description"], "now canonical");
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    let titles: Vec<&str> = r.json.as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Three", "One, renamed", "From the phone"], "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("written on the phone"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{new_ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("a brand new chapter"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/notes/{note}")).await;
    assert_eq!(r.json["title"], "Mira Vale");
    assert!(r.json["content"].as_str().unwrap().contains("noted on the phone"), "{}", r.json);

    // And they survive a restart, which does not take a second backup.
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert_eq!(backup_dirs(&app).len(), 1);
    let r = app.get(&format!("/api/books/{book}/chapters/{new_ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("a brand new chapter"), "{}", r.json);
    assert!(before == snapshot(app.book_dir()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_created_after_f6_has_no_repository_and_works_everywhere() {
    let mut app = TestApp::new_frozen().await;
    app.register("author", "password123").await;
    let book = app.create_book("Born Canonical").await;
    assert!(!app.book_dir().join(&book).exists(), "no repository for a new book");

    let r = app.get("/api/books").await;
    assert_eq!(r.status, StatusCode::OK);
    let listed = r.json.as_array().unwrap().iter().find(|b| b["id"] == book.as_str()).expect("listed").clone();
    assert_eq!(listed["title"], "Born Canonical");
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["title"], "Born Canonical");
    assert!(!r.json["created_at"].as_str().unwrap().is_empty());

    // Book metadata.
    let r = app.put(&format!("/api/books/{book}"), &json!({ "description": "a blurb" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(app.get(&format!("/api/books/{book}")).await.json["description"], "a blurb");

    // Chapters.
    let ch = app.create_chapter(&book, "Opening").await;
    put_chapter(&mut app, &book, &ch, json!({ "content": doc_json("the first line") })).await;
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json[0]["title"], "Opening");
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("the first line"), "{}", r.json);
    assert_eq!(r.json["word_count"], 3);

    // Notes, with a body through REST.
    let note = create_note(&mut app, &book, "Cast", None).await;
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "content": doc_json("everyone") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/notes/{note}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("everyone"), "{}", r.json);

    // History: empty, then checkpoints.
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(checkpoint::flush(app.state(), NOW, NOW).await >= 1);
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let entries = r.json.as_array().unwrap();
    assert!(!entries.is_empty() && entries.iter().all(|e| e["archived"] == false), "{entries:?}");

    // Export.
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?format=md")).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("the first line"), "{text}");

    // Beta readers: live and pinned.
    let r = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Rae" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let live = r.json["token"].as_str().unwrap().to_string();
    let r = app
        .post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Pin", "pinned_commit": "HEAD" }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let pinned = r.json["token"].as_str().unwrap().to_string();
    // Once a body exists sync owns it (REST content is dropped), so a later edit
    // arrives the way the editor sends it: through sync.
    device_body_edit(&mut app, &book, &format!("chapter:{ch}"), "after the pin", BodyKind::Chapter).await;
    let r = app.get(&format!("/api/beta/{live}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["chapters"][0]["title"], "Opening");
    let r = app.get(&format!("/api/beta/{live}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("after the pin"), "{}", r.json);
    let r = app.get(&format!("/api/beta/{pinned}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("the first line"), "{}", r.json);

    // MCP: read, and a note created with a body.
    let token = mint(&mut app).await;
    let books = mcp_call(&mut app, &token, "list_books", json!({})).await;
    assert!(books.to_string().contains("Born Canonical"), "{books}");
    let r = mcp_call(&mut app, &token, "read_chapter", json!({ "book_id": book, "chapter_id": ch })).await;
    assert!(r.to_string().contains("Opening"), "{r}");
    let created = mcp_call(
        &mut app,
        &token,
        "create_note",
        json!({ "book_id": book, "title": "Agent note", "body": "Written by the agent." }),
    )
    .await;
    let agent_note = created["created"]["id"].as_str().expect("note id").to_string();
    let r = app.get(&format!("/api/books/{book}/notes/{agent_note}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json["content"].as_str().unwrap().contains("Written by the agent"), "{}", r.json);

    // A restart keeps it all, still without a repository.
    app.restart().await;
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("after the pin"), "{}", r.json);
    assert!(!app.book_dir().join(&book).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_into_a_frozen_server_lands_in_the_canonical_store() {
    let mut app = TestApp::new_frozen().await;
    app.register("author", "password123").await;
    let book = app.create_book("Imported").await;
    let md = b"# Chapter One\n\nIt began.\n\n# Chapter Two\n\nIt went on.\n";
    let r = app.post_multipart(&format!("/api/books/{book}/import/confirm"), "draft.md", md).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    let chapters = r.json.as_array().unwrap();
    assert_eq!(chapters.len(), 2, "{}", r.json);
    let id = chapters[1]["id"].as_str().unwrap().to_string();
    let r = app.get(&format!("/api/books/{book}/chapters/{id}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("It went on."), "{}", r.json);
    assert!(!app.book_dir().join(&book).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backup_is_taken_once_with_valid_bundles_and_copies() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, _ch, _note) = f5_book(&mut app, "Backed Up", "worth keeping").await;
    let manuscript = app.book_dir().join(&book).join("manuscript");
    let notes = app.book_dir().join(&book).join("notes");
    let heads = (head(&manuscript), head(&notes));

    app.boot(None).await;
    assert!(!app.state().git_is_live());
    let dirs = backup_dirs(&app);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let dir = &dirs[0];
    let m = marker(&app);
    assert_eq!(m["books"], 1);
    assert_eq!(m["bundles"], 2);
    assert_eq!(m["dir"].as_str().unwrap(), dir.to_string_lossy());

    // Bundles verify and carry each repository's HEAD.
    let scratch = tempfile::tempdir().unwrap();
    for (name, repo_head) in [("manuscript", &heads.0), ("notes", &heads.1)] {
        let bundle = dir.join("git").join(&book).join(format!("{name}.bundle"));
        let report = plotweb_git::bundle::verify_bundle(&bundle, scratch.path()).expect("bundle verifies");
        assert!(report.refs.iter().any(|(r, oid)| r == "HEAD" && oid == repo_head), "{name}: {:?}", report.refs);
    }
    // Copies of the canonical store, rhypedb and SQLite.
    let crdt_copy = dir.join("crdt");
    assert!(crdt_copy.join(format!("book%3A{book}%2Fmanifest")).is_file(), "canonical store copied");
    assert_eq!(f6::tree_size(&crdt_copy).0, f6::tree_size(app.crdt_dir()).0);
    assert!(f6::tree_size(&dir.join("rhypedb")).0 > 0, "rhypedb copied");
    assert!(dir.join("sqlite").read_dir().unwrap().count() > 0, "sqlite copied");
    assert!(dir.join("MANIFEST.json").is_file());

    // Each repository is tagged at its last git write.
    for (repo, h) in [(&manuscript, &heads.0), (&notes, &heads.1)] {
        let r = git2::Repository::open(repo).unwrap();
        let tag = r.refname_to_id(&format!("refs/tags/{}", f6::TAG)).expect("pre-f6 tag");
        assert_eq!(&tag.to_string(), h);
    }

    // The marker makes it idempotent.
    let marker_bytes = std::fs::read(f6::marker_path(app.backup_root())).unwrap();
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert_eq!(backup_dirs(&app), dirs, "no second backup");
    assert_eq!(std::fs::read(f6::marker_path(app.backup_root())).unwrap(), marker_bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_backup_stays_in_f5_with_the_mirror_running() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _note) = f5_book(&mut app, "Unprotected", "first").await;
    mirror::flush(app.state(), NOW, NOW).await;

    // The backup root cannot be created: a file is in the way.
    let blocked = app.backup_root().with_file_name("blocked");
    std::fs::write(&blocked, b"not a directory").unwrap();
    app.boot(Some(f6::Options::new(blocked.join("backups")))).await;
    assert!(app.state().git_is_live(), "a failed backup must keep F5");
    assert!(!app.state().mirror.is_disabled());
    assert!(!f6::marker_path(&blocked.join("backups")).exists());
    // (Cutover is per process in tests; production sets it from the environment.)
    app.cut_over(&book).await;

    // Git is still written: a device edit reaches it through the mirror.
    device_body_edit(&mut app, &book, &format!("chapter:{ch}"), "mirrored still", BodyKind::Chapter).await;
    assert_eq!(mirror::flush(app.state(), NOW, NOW).await, 1);
    let git = app.state().books.get_chapter(&book, &ch).await.unwrap();
    assert!(git.content.contains("mirrored still"), "{}", git.content);

    // Not enough disk: also F5, and no partial backup left behind.
    let mut opts = f6::Options::new(app.backup_root().clone());
    opts.reserve_bytes = u64::MAX / 4;
    app.boot(Some(opts)).await;
    assert!(app.state().git_is_live(), "insufficient space must keep F5");
    assert!(backup_dirs(&app).is_empty());
    // (Under `PLOTWEB_TEST_PROJECTS=1` a finished pre-projects backup, phase P, and its
    // marker live here too; a `.partial` one is a leftover like any other.)
    let leftovers: Vec<_> = std::fs::read_dir(app.backup_root())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().unwrap().to_string_lossy().to_string();
                    let finished = name.starts_with(plotweb_server::projects::backup::PREFIX)
                        && !name.ends_with(".partial")
                        && p.join("MANIFEST.json").is_file();
                    !(finished || name == plotweb_server::projects::backup::MARKER_FILE)
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // Turned off: also F5.
    let mut opts = f6::Options::new(app.backup_root().clone());
    opts.enabled = false;
    app.boot(Some(opts)).await;
    assert!(app.state().git_is_live());

    // Once the problem is gone the next boot completes the transition.
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert_eq!(backup_dirs(&app).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_without_a_canonical_copy_is_backfilled_before_freezing() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    // Never cut over: everything lives in git only.
    let book = app.create_book("Git Only").await;
    let ch = app.create_chapter(&book, "Lonely").await;
    put_chapter(&mut app, &book, &ch, json!({ "content": doc_json("only git has me") })).await;
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("chapter:{ch}")).unwrap().is_none());
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}")).unwrap().is_none());

    app.boot(None).await;
    assert!(!app.state().git_is_live());
    let backfilled = marker(&app)["backfilled"].clone();
    assert!(backfilled.to_string().contains(&format!("book:{book}")), "{backfilled}");
    assert!(backfilled.to_string().contains(&format!("chapter:{ch}")), "{backfilled}");
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json["content"].as_str().unwrap().contains("only git has me"), "{}", r.json);
    assert_eq!(app.get(&format!("/api/books/{book}")).await.json["title"], "Git Only");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_whose_canonical_copy_is_unusable_keeps_f5() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (_book, ch, _note) = f5_book(&mut app, "Damaged", "intact in git").await;

    // The canonical body exists but is not a document; git cannot stand in for it
    // without overwriting it, so the transition must not go ahead.
    let doc = format!("chapter:{ch}");
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = plotweb_server::sync::read_manifest(&store, &doc).unwrap().unwrap();
    let key = match m.generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, b"not a document").unwrap();

    app.boot(None).await;
    assert!(app.state().git_is_live(), "an unusable canonical copy must keep F5");
    assert!(!f6::marker_path(app.backup_root()).exists());
    assert!(backup_dirs(&app).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_book_never_deletes_its_repository() {
    // F6: the canonical documents go, the repository is moved aside intact.
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _note) = f5_book(&mut app, "Doomed Novel", "kept anyway").await;
    let repo = app.book_dir().join(&book).join("manuscript");
    let repo_head = head(&repo);
    app.boot(None).await;
    assert!(!app.state().git_is_live());

    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(!app.book_dir().join(&book).exists(), "no longer listed under DATA_DIR");
    let archived: Vec<PathBuf> = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .expect("deleted-books")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(&book))
        .collect();
    assert_eq!(archived.len(), 1, "{archived:?}");
    assert_eq!(head(&archived[0].join("manuscript")), repo_head, "the repository is intact");
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}")).unwrap().is_none());
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("chapter:{ch}")).unwrap().is_none());
    assert_eq!(app.get(&format!("/api/books/{book}")).await.status, StatusCode::NOT_FOUND);

    // F5 (before the transition): the repository is moved aside too, not destroyed.
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let book = app.create_book("Also Doomed").await;
    assert!(app.book_dir().join(&book).join("manuscript").is_dir());
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(!app.book_dir().join(&book).exists());
    let moved = std::fs::read_dir(app.backup_root().join("deleted-books")).unwrap().count();
    assert_eq!(moved, 1);

    // A book born after F6 has no repository to move; deleting it still works.
    let mut app = TestApp::new_frozen().await;
    app.register("author", "password123").await;
    let book = app.create_book("Never In Git").await;
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("book:{book}")).unwrap().is_none());
    let r = app.get("/api/books").await;
    assert!(r.json.as_array().unwrap().iter().all(|b| b["id"] != book.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_git_archive_stays_readable_and_a_git_era_restore_writes_forward() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _note) = f5_book(&mut app, "Long History", "from the git era").await;
    let repo = app.book_dir().join(&book).join("manuscript");

    app.boot(None).await;
    assert!(!app.state().git_is_live());
    let frozen_head = head(&repo);
    device_body_edit(&mut app, &book, &format!("chapter:{ch}"), "after the freeze", BodyKind::Chapter).await;
    checkpoint::flush(app.state(), NOW, NOW).await;

    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let entries = r.json.as_array().unwrap().clone();
    assert!(entries.iter().any(|e| e["archived"] == false), "checkpoints listed: {entries:?}");
    let archived: Vec<&Value> = entries.iter().filter(|e| e["archived"] == true).collect();
    assert!(!archived.is_empty(), "the git archive is listed: {entries:?}");
    let git_oid = archived[0]["oid"].as_str().unwrap().to_string();

    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/chapters/{ch}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json["content"].as_str().unwrap().contains("from the git era"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/diff")).await;
    assert_eq!(r.status, StatusCode::OK);

    let r = app.post(&format!("/api/books/{book}/history/{git_oid}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("from the git era"), "{}", r.json);
    assert_eq!(head(&repo), frozen_head, "a restore does not rewind the repository");
}

#[tokio::test]
async fn the_git_store_refuses_writes_once_frozen() {
    let dir = tempfile::tempdir().unwrap();
    let books = plotweb_git::BookStore::new(dir.path().to_path_buf());
    books.create_book("b", "Title", "", "2026-01-01 00:00:00").await.unwrap();
    books.freeze();
    assert!(books.is_frozen());
    let err = books.create_chapter("b", "c", "One", "2026-01-01 00:00:00").await.unwrap_err();
    assert!(matches!(err, plotweb_git::error::GitStoreError::ReadOnly), "{err}");
    assert!(books.create_book("b2", "Other", "", "2026-01-01 00:00:00").await.is_err());
    assert!(!dir.path().join("b2").exists());
    // Reads still work.
    assert_eq!(books.get_book("b").await.unwrap().title, "Title");
}

// ── Review fixes ────────────────────────────────────────────────────────────────────

/// Replace a canonical document's current snapshot with bytes that are not a document.
fn corrupt(app: &TestApp, doc: &str) {
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = plotweb_server::sync::read_manifest(&store, doc).unwrap().unwrap();
    let key = match m.generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, b"not a document").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_f6_boot_backfills_what_an_f5_rollback_wrote_only_to_git() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, _ch, _note) = f5_book(&mut app, "Rolled Back", "before").await;
    app.boot(None).await;
    assert!(!app.state().git_is_live());

    // What an F5 build does to an import during a rollback: the chapter joins the
    // canonical structure, its body goes to git only.
    let chapter = uuid::Uuid::new_v4().to_string();
    let f5_git = plotweb_git::BookStore::new(app.book_dir().clone());
    f5_git.create_chapter(&book, &chapter, "Imported", "2026-12-09T00:00:00Z").await.unwrap();
    f5_git
        .update_chapter(
            &book,
            &chapter,
            &plotweb_common::UpdateChapterRequest { title: None, content: Some(doc_json("imported while rolled back")) },
        )
        .await
        .unwrap();
    device_appends_chapter(&mut app, &book, &chapter, "Imported").await;
    let r = app.get(&format!("/api/books/{book}/chapters/{chapter}")).await;
    assert!(!r.json["content"].as_str().unwrap_or_default().contains("imported"), "not yet: {}", r.json);

    // Rolling forward again: the marker is there, and the body is backfilled anyway.
    app.boot(None).await;
    assert!(!app.state().git_is_live(), "still frozen");
    let r = app.get(&format!("/api/books/{book}/chapters/{chapter}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(
        r.json["content"].as_str().unwrap().contains("imported while rolled back"),
        "the git-only body must not come back blank: {}",
        r.json
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_transition_waits_until_every_book_is_cut_over() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    f5_book(&mut app, "Half Cut", "text").await;
    let opts = f6::Options { cutover_all: false, ..f6::Options::new(app.backup_root().clone()) };
    app.boot(Some(opts)).await;
    assert!(app.state().git_is_live(), "PLOTWEB_CUTOVER_BOOKS != * must keep F5");
    assert!(!f6::marker_path(app.backup_root()).exists());
    assert!(backup_dirs(&app).is_empty());
}

/// A device editing the book's structure through the sync endpoint: `edit` runs once
/// the device holds the document, then the change is synced up.
async fn device_edits_structure(app: &mut TestApp, book: &str, edit: impl Fn(&mut AutoCommit)) {
    // A project-backed book (phase P, P2): the same edit by a schema-2 device.
    if app.state().is_project_book(book) {
        let mut doc = AutoCommit::new();
        common::sync_book_doc(app, book, &mut doc).await;
        edit(&mut doc);
        common::sync_book_doc(app, book, &mut doc).await;
        return;
    }
    let uri = format!("/api/books/{book}/sync/book:{book}");
    let mut doc = AutoCommit::new();
    let mut state = SyncState::new();
    let mut edited = false;
    for _ in 0..40 {
        if !edited && doc.get(ROOT, "chapters").unwrap().is_some() {
            edit(&mut doc);
            edited = true;
        }
        let Some(msg) = doc.sync().generate_sync_message(&mut state) else {
            if edited {
                return;
            }
            continue;
        };
        let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
        assert_eq!(status, StatusCode::OK, "structure sync round");
        if !reply.is_empty() {
            let reply = SyncMessage::decode(&reply).expect("decodable reply");
            doc.sync().receive_sync_message(&mut state, reply).expect("integrate");
        }
    }
    assert!(edited, "the device never received the book document");
}

fn git_chapter_file_text(app: &TestApp, book: &str) -> String {
    let dir = app.book_dir().join(book).join("manuscript");
    let mut out = String::new();
    for e in walk_files(&dir) {
        if !e.components().any(|c| c.as_os_str() == ".git") {
            out.push_str(&String::from_utf8_lossy(&std::fs::read(&e).unwrap()));
        }
    }
    out
}

fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            out.extend(walk_files(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

/// The text of every blob reachable from `rev` in `repo`.
fn text_at(repo: &Path, rev: &str) -> String {
    let r = git2::Repository::open(repo).unwrap();
    let tree = r.revparse_single(rev).unwrap().peel_to_commit().unwrap().tree().unwrap();
    let mut out = String::new();
    tree.walk(git2::TreeWalkMode::PreOrder, |_, entry| {
        if let Ok(blob) = entry.to_object(&r).and_then(|o| o.peel_to_blob()) {
            out.push_str(&String::from_utf8_lossy(blob.content()));
        }
        git2::TreeWalkResult::Ok
    })
    .unwrap();
    out
}

fn tag_target(repo: &Path, tag: &str) -> String {
    let r = git2::Repository::open(repo).unwrap();
    r.revparse_single(&format!("refs/tags/{tag}")).unwrap().peel_to_commit().unwrap().id().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_freeze_catches_git_up_when_a_restart_lost_mirror_writes() {
    // An F5 server restarted inside the mirror's debounce: a device's body edit and a
    // chapter rename reached the canonical store, and their queued mirror writes died
    // with the process. Git is behind and nothing would ever re-mirror them.
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _note) = f5_book(&mut app, "Harbour", "The first draft of the harbour scene.").await;
    device_body_edit(
        &mut app,
        &book,
        &format!("chapter:{ch}"),
        "The first draft of the harbour scene. Then the gulls came back.",
        BodyKind::Chapter,
    )
    .await;
    let id = ch.clone();
    device_edits_structure(&mut app, &book, move |doc| {
        let titles = doc.get(ROOT, "chapter_titles").unwrap().unwrap().1;
        doc.put(&titles, id.as_str(), "The Gulls").unwrap();
    })
    .await;
    let manuscript = app.book_dir().join(&book).join("manuscript");
    let old_head = head(&manuscript);
    let mut diverged: Vec<String> =
        f6::diverged_documents(app.book_dir(), app.crdt_dir()).await.into_iter().map(|(d, _)| d).collect();
    diverged.sort();
    let mut expected = vec![format!("book:{book}"), format!("chapter:{ch}")];
    expected.sort();
    assert_eq!(diverged, expected, "git is behind on the body and the structure");

    app.boot(None).await;
    assert!(!app.state().git_is_live(), "the catch-up lets the first freeze go ahead");
    assert!(f6::diverged_documents(app.book_dir(), app.crdt_dir()).await.is_empty());
    let new_head = head(&manuscript);
    assert_ne!(new_head, old_head);
    assert_eq!(tag_target(&manuscript, "pre-f6"), new_head, "pre-f6 tags the caught-up HEAD");
    let text = text_at(&manuscript, "HEAD");
    assert!(text.contains("gulls came back"), "the body reached git");
    assert!(text.contains("The Gulls"), "the rename reached git");
    assert!(git_chapter_file_text(&app, &book).contains("gulls came back"));
    // Git's previous version is still there, tagged.
    assert_eq!(tag_target(&manuscript, f6::CATCHUP_TAG), old_head);
    assert!(!text_at(&manuscript, f6::CATCHUP_TAG).contains("gulls"));
    let msg = git2::Repository::open(&manuscript)
        .unwrap()
        .head()
        .unwrap()
        .peel_to_commit()
        .unwrap()
        .message()
        .unwrap()
        .to_string();
    assert!(msg.contains("PlotWeb F6"), "the catch-up is named in git's history: {msg}");
    // And the bundle carries the caught-up history.
    assert_eq!(marker(&app)["tagged"][format!("{book}/manuscript")], new_head.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn when_git_is_ahead_the_catch_up_keeps_its_version_in_history() {
    // The rare direction: a git write whose canonical write failed. The canonical copy
    // is what readers were served, so it wins; git's text stays recoverable.
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _note) = f5_book(&mut app, "Forked", "the canonical text").await;
    app.state()
        .books
        .update_chapter(
            &book,
            &ch,
            &plotweb_common::UpdateChapterRequest { title: None, content: Some(doc_json("only git has this")) },
        )
        .await
        .unwrap();
    let manuscript = app.book_dir().join(&book).join("manuscript");
    let git_ahead = head(&manuscript);

    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert!(text_at(&manuscript, "HEAD").contains("the canonical text"));
    assert_eq!(tag_target(&manuscript, f6::CATCHUP_TAG), git_ahead);
    assert!(text_at(&manuscript, f6::CATCHUP_TAG).contains("only git has this"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_divergence_the_catch_up_cannot_settle_keeps_f5() {
    // A canonical structure that lost every chapter while git still has them: the
    // mirror refuses to empty a manuscript, so this one is left for a human.
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, _ch, _note) = f5_book(&mut app, "Emptied", "text").await;
    device_edits_structure(&mut app, &book, |doc| {
        let list = doc.get(ROOT, "chapters").unwrap().unwrap().1;
        while doc.length(&list) > 0 {
            doc.delete(&list, 0).unwrap();
        }
    })
    .await;
    assert!(!f6::diverged_documents(app.book_dir(), app.crdt_dir()).await.is_empty());

    app.boot(None).await;
    assert!(app.state().git_is_live(), "an unsettled divergence keeps F5");
    assert!(!f6::marker_path(app.backup_root()).exists());
    assert!(backup_dirs(&app).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_book_can_be_recovered_from_its_archive() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, note) = f5_book(&mut app, "Regretted", "pre-freeze text").await;
    app.boot(None).await;
    assert!(!app.state().git_is_live());

    // Written after the freeze: only the canonical store has it.
    let doc = format!("chapter:{ch}");
    device_body_edit(&mut app, &book, &doc, "written after the freeze", BodyKind::Chapter).await;
    assert!(checkpoint::flush(app.state(), NOW, NOW).await >= 1);
    let live_history = app.crdt_dir().join("_history").join(&book);
    assert!(live_history.is_dir());

    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &doc).unwrap().is_none());
    assert!(!live_history.exists());

    let archived: Vec<PathBuf> = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(&book))
        .collect();
    assert_eq!(archived.len(), 1, "{archived:?}");
    let archive = &archived[0];
    assert!(archive.join("manuscript").is_dir(), "the repository is in the archive");
    let crdt = archive.join("crdt");
    let body = plotweb_server::sync::canonical_snapshot(&crdt, &doc).unwrap().expect("archived chapter");
    assert!(plotweb_crdt::materialize_body(&body).unwrap().contains("written after the freeze"));
    for d in [format!("book:{book}"), format!("note:{note}")] {
        assert!(plotweb_server::sync::canonical_snapshot(&crdt, &d).unwrap().is_some(), "{d} archived");
    }
    assert!(crdt.join("_history").join(&book).read_dir().unwrap().next().is_some(), "history archived");
    let rows: Value = serde_json::from_slice(&std::fs::read(archive.join("checkpoints.json")).unwrap()).unwrap();
    assert!(!rows["checkpoints"].as_array().unwrap().is_empty(), "{rows}");

    // Recovery: copy the archive's store back into the live one.
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let t = to.join(e.file_name());
            if e.path().is_dir() {
                copy_dir(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), t).unwrap();
            }
        }
    }
    copy_dir(&crdt, app.crdt_dir());
    let body = plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &doc).unwrap().expect("restored");
    assert!(plotweb_crdt::materialize_body(&body).unwrap().contains("written after the freeze"));

    // A book with no repository (born after F6) gets an archive of its documents too.
    let book = app.create_book("Never In Git").await;
    let ch = app.create_chapter(&book, "Only").await;
    put_chapter(&mut app, &book, &ch, json!({ "content": doc_json("canonical only") })).await;
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    let archive = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&book))
        .expect("archive for a repository-less book");
    let body = plotweb_server::sync::canonical_snapshot(&archive.join("crdt"), &format!("chapter:{ch}"))
        .unwrap()
        .expect("archived");
    assert!(plotweb_crdt::materialize_body(&body).unwrap().contains("canonical only"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_body_is_an_error_never_a_blank_page() {
    let mut app = TestApp::new_frozen().await;
    app.register("author", "password123").await;
    let book = app.create_book("Damaged Later").await;
    let bad = app.create_chapter(&book, "Damaged").await;
    put_chapter(&mut app, &book, &bad, json!({ "content": doc_json("lost to a bad disk") })).await;
    let empty = app.create_chapter(&book, "Not Started").await;
    let note = create_note(&mut app, &book, "Damaged note", None).await;
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "content": doc_json("note text") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let link = app
        .post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Reader" }))
        .await;
    assert_eq!(link.status, StatusCode::CREATED, "{}", link.json);
    let token = link.json["token"].as_str().unwrap().to_string();
    let agent = mint(&mut app).await;

    // A chapter never written is genuinely empty, and reads that way.
    let r = app.get(&format!("/api/books/{book}/chapters/{empty}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["content"], "");

    corrupt(&app, &format!("chapter:{bad}"));
    corrupt(&app, &format!("note:{note}"));

    let r = app.get(&format!("/api/books/{book}/chapters/{bad}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "not a blank chapter: {}", r.json);
    assert!(r.json["error"].as_str().unwrap().contains("could not be read"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/export?format=md")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "export must not emit a blank chapter");
    let r = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    let r = app.get(&format!("/api/beta/{token}/chapters/{bad}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    let result = mcp_result(&mut app, &agent, "read_chapter", json!({ "book_id": book, "chapter_id": bad })).await;
    assert_eq!(result["isError"], json!(true), "{result}");

    let r = app.get(&format!("/api/books/{book}/notes/{note}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "not a blank note: {}", r.json);
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    let result = mcp_result(&mut app, &agent, "read_note", json!({ "book_id": book, "note_id": note })).await;
    assert_eq!(result["isError"], json!(true), "{result}");

    // The healthy chapter is still readable on its own.
    let r = app.get(&format!("/api/books/{book}/chapters/{empty}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_marker_keeps_git_frozen_and_finds_the_backup() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    f5_book(&mut app, "Marked", "text").await;
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    let dir = backup_dirs(&app).pop().unwrap();

    std::fs::write(f6::marker_path(app.backup_root()), b"{ truncated").unwrap();
    let opts = f6::Options::new(app.backup_root().clone());
    let decision = f6::prepare(app.db_url(), app.book_dir(), app.rhype_dir(), app.crdt_dir(), &opts).await;
    match decision {
        f6::Decision::Frozen(m) => assert_eq!(Path::new(&m.dir), dir, "described from the backup's MANIFEST.json"),
        f6::Decision::Mirror(why) => panic!("an unreadable marker must not unfreeze git: {why}"),
    }
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert_eq!(backup_dirs(&app).len(), 1, "no second backup");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_that_cannot_be_written_leaves_no_backup_behind() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, _, _) = f5_book(&mut app, "Unlucky", "text").await;
    let manuscript = app.book_dir().join(&book).join("manuscript");
    // The marker's temporary file cannot be created: a directory is in the way.
    let blocker = app.backup_root().join(".pre-f6.json.tmp");
    std::fs::create_dir_all(&blocker).unwrap();

    for _ in 0..2 {
        app.boot(None).await;
        assert!(app.state().git_is_live(), "no marker, no freeze");
        assert!(!f6::marker_path(app.backup_root()).exists());
        assert!(backup_dirs(&app).is_empty(), "a retry must not stack copies: {:?}", backup_dirs(&app));
        assert!(!plotweb_git::bundle::has_tag(&manuscript, "pre-f6"), "no tag without a marker");
    }

    std::fs::remove_dir(&blocker).unwrap();
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    assert_eq!(backup_dirs(&app).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_port_answers_health_while_the_server_boots() {
    use tower::ServiceExt;
    async fn status(router: &axum::Router, uri: &str) -> StatusCode {
        let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        router.clone().oneshot(req).await.unwrap().status()
    }
    let gate = plotweb_server::BootGate::new();
    let booting = gate.router();
    assert_eq!(status(&booting, "/health").await, StatusCode::OK);
    assert_eq!(status(&booting, "/api/auth/me").await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(status(&booting, "/").await, StatusCode::SERVICE_UNAVAILABLE);

    let app = TestApp::new().await;
    gate.open(plotweb_server::test_router(app.state().clone()).await);
    assert!(gate.is_open());
    assert_eq!(status(&booting, "/health").await, StatusCode::OK);
    assert_eq!(status(&booting, "/api/auth/me").await, StatusCode::UNAUTHORIZED, "the real app answers now");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_marker_refreezes_instead_of_unfreezing() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let (book, ch, _) = f5_book(&mut app, "Lost Marker", "before").await;
    app.boot(None).await;
    assert!(!app.state().git_is_live());
    // Canonical moves on past the frozen git, as it does under F6.
    device_body_edit(&mut app, &book, &format!("chapter:{ch}"), "after the freeze", BodyKind::Chapter).await;
    assert!(!f6::diverged_documents(app.book_dir(), app.crdt_dir()).await.is_empty());

    std::fs::remove_file(f6::marker_path(app.backup_root())).unwrap();
    // Neither the divergence nor a cutover setting may send it back to F5.
    let opts = f6::Options { cutover_all: false, ..f6::Options::new(app.backup_root().clone()) };
    app.boot(Some(opts)).await;
    assert!(!app.state().git_is_live(), "a lost marker must not unfreeze git");
    assert!(f6::marker_path(app.backup_root()).exists());
    assert_eq!(backup_dirs(&app).len(), 2, "a fresh backup was taken");
}
