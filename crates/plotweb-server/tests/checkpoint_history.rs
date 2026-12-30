//! Version history from checkpoints of the canonical store (phase F, slice F5).
//!
//! History used to be the git log. Now a cut-over book's history is checkpoints,
//! recorded once the book goes quiet after a change from any path, with the git log
//! from before they began listed below a divider. Preview, diff and restore read the
//! checkpoints; a restore writes the old manuscript forward.

use crate::common;

use std::time::Duration;

use axum::http::StatusCode;
use common::TestApp;
use plotweb_crdt::BodyKind;
use plotweb_common::tree::{self, NodeId};
use plotweb_server::checkpoint;
use serde_json::{json, Value};

const NOW: Duration = Duration::ZERO;
const NEVER: Duration = Duration::from_secs(86_400);

fn doc_json(text: &str) -> String {
    format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
    )
}

fn doc_json_paras(paras: &[&str]) -> String {
    let blocks: Vec<String> = paras
        .iter()
        .map(|t| format!(r#"{{"type":"paragraph","content":[{{"type":"text","text":"{t}"}}]}}"#))
        .collect();
    format!(r#"{{"type":"doc","content":[{}]}}"#, blocks.join(","))
}

/// The update a device pushes after editing a document it shares with the server.
fn edit_as_update(held: &[u8], new_content: &str) -> Vec<u8> {
    use yrs::updates::decoder::Decode;
    use yrs::{ReadTxn, Transact};

    let edited = plotweb_crdt::apply_content(held, new_content, BodyKind::Chapter).expect("edit");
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

fn canonical_bytes(app: &TestApp, chapter: &str) -> Vec<u8> {
    plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &format!("chapter:{chapter}"))
        .expect("store")
        .expect("canonical body")
}

/// A device's edit of a chapter, through the real sync endpoint. Returns the bytes the
/// device holds afterwards.
async fn device_edit(app: &mut TestApp, book: &str, chapter: &str, text: &str) -> Vec<u8> {
    let held = canonical_bytes(app, chapter);
    let (status, _) = app
        .post_bytes(
            &format!("/api/books/{book}/sync/chapter:{chapter}/update"),
            &edit_as_update(&held, &doc_json(text)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "device update");
    canonical_bytes(app, chapter)
}

/// A cut-over book with one chapter holding `text`, claimed by a device, the way a
/// book is once someone writes in it on a synced client.
async fn book_with_chapter(app: &mut TestApp, text: &str) -> (String, String) {
    app.register("author", "password123").await;
    let book = app.create_book("History Book").await;
    app.cut_over(&book).await;
    let chapter = app.create_chapter(&book, "One").await;
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/{chapter}"),
            &json!({ "content": doc_json(text) }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let held = canonical_bytes(app, &chapter);
    let (status, _) = app
        .post_bytes(&format!("/api/books/{book}/sync/chapter:{chapter}/adopt"), &held)
        .await;
    assert_eq!(status, StatusCode::OK);
    (book, chapter)
}

async fn history(app: &mut TestApp, book: &str) -> Vec<Value> {
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().clone()
}

fn checkpoints(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .filter(|e| e["oid"].as_str().unwrap().starts_with("cp-"))
        .cloned()
        .collect()
}

fn oid(entry: &Value) -> String {
    entry["oid"].as_str().unwrap().to_string()
}

async fn content_at(app: &mut TestApp, book: &str, version: &str, chapter: &str) -> String {
    let r = app
        .get(&format!("/api/books/{book}/history/{version}/chapters/{chapter}"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json["content"].as_str().unwrap().to_string()
}

async fn flush(app: &TestApp) -> usize {
    checkpoint::flush(app.state(), NOW, NOW).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_edit_becomes_a_checkpoint_with_its_text() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    assert_eq!(flush(&app).await, 1, "the first write is a checkpoint");

    device_edit(&mut app, &book, &ch, "second draft").await;
    assert_eq!(app.state().checkpoints.len(), 1, "the sync write marked the book");
    assert_eq!(flush(&app).await, 1);

    let entries = history(&mut app, &book).await;
    let cps = checkpoints(&entries);
    assert_eq!(cps.len(), 2, "{entries:?}");
    assert_eq!(cps[0]["message"], "Edited “One”", "{:?}", cps[0]);
    assert_eq!(cps[1]["message"], "Added “One”", "{:?}", cps[1]);
    assert!(cps.iter().all(|c| c["archived"] == false));
    // Checkpoints come first, newest first.
    assert_eq!(oid(&entries[0]), oid(&cps[0]));

    let newer = content_at(&mut app, &book, &oid(&cps[0]), &ch).await;
    let older = content_at(&mut app, &book, &oid(&cps[1]), &ch).await;
    assert!(newer.contains("second draft"), "{newer}");
    assert!(older.contains("first draft") && !older.contains("second"), "{older}");

    let r = app.get(&format!("/api/books/{book}/history/{}/chapters", oid(&cps[1]))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json[0]["title"], "One");
    assert_eq!(r.json[0]["word_count"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diffs_compare_checkpoints_as_prose() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    device_edit(&mut app, &book, &ch, "second draft").await;
    flush(&app).await;
    // Then a rename and a new chapter, in one quiet period.
    app.put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "title": "Opening" }))
        .await;
    let two = app.create_chapter(&book, "Two").await;
    assert_eq!(flush(&app).await, 1);

    let cps = checkpoints(&history(&mut app, &book).await);
    assert_eq!(cps.len(), 3);
    assert_eq!(cps[0]["message"], "Renamed “One” to “Opening”; Added “Two”");

    // The edit, against the checkpoint before it.
    let r = app.get(&format!("/api/books/{book}/history/{}/diff", oid(&cps[1]))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let changed = r.json["changed_chapters"].as_array().unwrap();
    assert_eq!(changed.len(), 1, "{}", r.json);
    assert_eq!(changed[0]["change_type"], "modified");
    let lines: Vec<String> = changed[0]["hunks"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| format!("{}{}", l["origin"].as_str().unwrap(), l["content"].as_str().unwrap()))
        .collect();
    assert_eq!(lines, vec!["-first draft", "+second draft"], "prose lines, not JSON");

    // The first checkpoint has nothing before it: everything was added.
    let r = app.get(&format!("/api/books/{book}/history/{}/diff", oid(&cps[2]))).await;
    assert_eq!(r.json["changed_chapters"][0]["change_type"], "added");

    // Between any two checkpoints.
    let r = app
        .get(&format!(
            "/api/books/{book}/history/{}/diff?against={}",
            oid(&cps[0]),
            oid(&cps[2])
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let changed = r.json["changed_chapters"].as_array().unwrap();
    let kinds: Vec<(&str, &str)> = changed
        .iter()
        .map(|c| (c["chapter_id"].as_str().unwrap(), c["change_type"].as_str().unwrap()))
        .collect();
    assert_eq!(kinds, vec![(ch.as_str(), "modified"), (two.as_str(), "added")]);
    assert_eq!(changed[0]["chapter_title"], "Opening");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_writes_forward_and_keeps_history() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    device_edit(&mut app, &book, &ch, "second draft").await;
    flush(&app).await;
    let two = app.create_chapter(&book, "Two").await;
    flush(&app).await;
    // The device keeps writing; this edit is not yet a checkpoint when the restore
    // happens, and must not be lost from history.
    let device_held = device_edit(&mut app, &book, &ch, "unsaved third draft").await;

    let before = checkpoints(&history(&mut app, &book).await);
    assert_eq!(before.len(), 3);
    let first = oid(&before[2]);

    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let identity = |store: &rinch_storage::FsStore| {
        let m = plotweb_server::sync::read_manifest(store, &format!("chapter:{ch}"))
            .unwrap()
            .unwrap();
        (m.lineage, m.epoch)
    };
    let identity_before = identity(&store);

    let r = app.post(&format!("/api/books/{book}/history/{first}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    // The book reads as it did then: one chapter, the first draft.
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    let chapters = r.json.as_array().unwrap();
    assert_eq!(chapters.len(), 1, "{}", r.json);
    assert_eq!(chapters[0]["id"], ch.as_str());
    assert!(chapters[0]["content"].as_str().unwrap().contains("first draft"));

    // Forward, not rewound: the same document identity, and a device holding the
    // pre-restore history still syncs into it (no "unrelated history" 409).
    assert_eq!(identity(&store), identity_before);
    let (status, _) = app
        .post_bytes(
            &format!("/api/books/{book}/sync/chapter:{ch}/update"),
            &edit_as_update(&device_held, &doc_json("unsaved third draft")),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // History kept everything: the unsaved edit (recorded before the restore), the
    // restore itself, and every older checkpoint.
    let after = checkpoints(&history(&mut app, &book).await);
    assert_eq!(after.len(), 5, "{after:?}");
    assert!(
        after[0]["message"].as_str().unwrap().starts_with("Restored to: Added “One”"),
        "{:?}",
        after[0]
    );
    let kept = content_at(&mut app, &book, &oid(&after[1]), &ch).await;
    assert!(kept.contains("unsaved third draft"), "{kept}");
    assert_eq!(oid(&after[4]), first);
    assert!(app.get(&format!("/api/books/{book}/history/{}/chapters/{two}", oid(&after[1]))).await.status == StatusCode::OK);

    // The mirror carries the restore into git.
    plotweb_server::mirror::flush(app.state(), NOW, NOW).await;
    let git = app.state().books.list_chapters(&book).await.unwrap();
    assert_eq!(git.len(), 1, "{git:?}");
    assert!(git[0].content.contains("first draft"), "{}", git[0].content);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_brings_back_a_deleted_chapter() {
    let mut app = TestApp::new().await;
    let (book, _ch) = book_with_chapter(&mut app, "kept").await;
    let two = app.create_chapter(&book, "Two").await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "content": doc_json("doomed text") }))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    flush(&app).await;
    let with_two = oid(&checkpoints(&history(&mut app, &book).await)[0]);

    assert_eq!(app.delete(&format!("/api/books/{book}/chapters/{two}")).await.status, StatusCode::OK);
    assert_eq!(flush(&app).await, 1);
    assert_eq!(checkpoints(&history(&mut app, &book).await)[0]["message"], "Deleted “Two”");

    let r = app.post(&format!("/api/books/{book}/history/{with_two}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{two}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["title"], "Two");
    assert!(r.json["content"].as_str().unwrap().contains("doomed text"), "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_git_log_is_listed_below_the_divider_and_still_readable() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "from the git era").await;
    // History begins with the first checkpoint. Later git commits (the mirror keeps
    // writing until F6) are duplicates of checkpoints, not archive.
    flush(&app).await;
    let started = checkpoints(&history(&mut app, &book).await)[0]["created_at"]
        .as_str()
        .unwrap()
        .to_string();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    app.put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "title": "Renamed later" }))
        .await;
    flush(&app).await;
    device_edit(&mut app, &book, &ch, "checkpoint era").await;
    flush(&app).await;

    let entries = history(&mut app, &book).await;
    let cps = checkpoints(&entries);
    assert_eq!(cps.len(), 3);
    let archived: Vec<&Value> = entries.iter().filter(|e| e["archived"] == true).collect();
    assert!(!archived.is_empty(), "the git log is listed: {entries:?}");
    // Archived entries come after every checkpoint, are git commits, and predate F5.
    let first_archived = entries.iter().position(|e| e["archived"] == true).unwrap();
    assert_eq!(first_archived, cps.len());
    for e in &archived {
        let id = oid(e);
        assert!(id.len() == 40 && id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        assert!(e["created_at"].as_str().unwrap() <= started.as_str(), "{e:?} after {started}");
    }

    // Still readable from git.
    let git_oid = oid(archived[0]);
    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[0]["title"], "One");
    let text = content_at(&mut app, &book, &git_oid, &ch).await;
    assert!(text.contains("from the git era"), "{text}");
    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/diff")).await;
    assert_eq!(r.status, StatusCode::OK);

    // Paging runs across the divider.
    let r = app.get(&format!("/api/books/{book}/history?limit=1&offset={}", cps.len())).await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    assert_eq!(oid(&r.json[0]), git_oid);

    // Restoring a git-era version is a forward write too.
    let r = app.post(&format!("/api/books/{book}/history/{git_oid}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("from the git era"), "{}", r.json);
    assert_eq!(r.json["title"], "One");
    let top = &checkpoints(&history(&mut app, &book).await)[0];
    assert!(top["message"].as_str().unwrap().starts_with("Restored to: "), "{top:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checkpoint_survives_a_rebuild_of_its_document() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    device_edit(&mut app, &book, &ch, "second draft").await;
    flush(&app).await;
    let second = oid(&checkpoints(&history(&mut app, &book).await)[0]);

    // Reconcile rebuilds the chapter from git (which still says "first draft"): a fresh
    // projection with a new epoch, sharing no history with the document the
    // checkpoint's heads came from.
    let git = app.state().books.get_chapter(&book, &ch).await.unwrap().content;
    let rebuilt = plotweb_crdt::project_body(&git, BodyKind::Chapter).unwrap();
    plotweb_server::sync::replace_canonical_from_git(app.crdt_dir(), &format!("chapter:{ch}"), "chapter", &rebuilt)
        .unwrap();

    // The old checkpoint still shows what it recorded.
    let text = content_at(&mut app, &book, &second, &ch).await;
    assert!(text.contains("second draft"), "{text}");

    // The next checkpoint sees the rebuilt document's text, not stale heads.
    app.state().checkpoints.mark(&book);
    assert_eq!(flush(&app).await, 1);
    let cps = checkpoints(&history(&mut app, &book).await);
    let now = content_at(&mut app, &book, &oid(&cps[0]), &ch).await;
    assert!(now.contains("first draft") && !now.contains("second"), "{now}");

    // And the pre-rebuild version can be restored, into the rebuilt document.
    let r = app.post(&format!("/api/books/{book}/history/{second}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("second draft"), "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checkpoint_whose_snapshot_is_gone_is_listed_as_unavailable() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    let cps = checkpoints(&history(&mut app, &book).await);
    let id = oid(&cps[0]);

    // Lose every history blob (a damaged store, a partial backup).
    let dir = app.crdt_dir().join("_history").join(&book);
    for entry in std::fs::read_dir(&dir).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }

    assert_eq!(checkpoints(&history(&mut app, &book).await).len(), 1, "still listed");
    for uri in [
        format!("/api/books/{book}/history/{id}/chapters"),
        format!("/api/books/{book}/history/{id}/chapters/{ch}"),
        format!("/api/books/{book}/history/{id}/diff"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.json["error"], "this version is no longer available");
    }
    let r = app.post(&format!("/api/books/{book}/history/{id}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // The book itself is untouched.
    let r = app.get(&format!("/api/books/{book}/chapters/{ch}")).await;
    assert!(r.json["content"].as_str().unwrap().contains("first draft"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_of_edits_is_one_checkpoint() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "start").await;
    flush(&app).await;

    // A writing session: many sync writes, and a rename from the web in the middle.
    for i in 0..8 {
        let paras: Vec<String> = (0..=i).map(|n| format!("paragraph {n}")).collect();
        let paras: Vec<&str> = paras.iter().map(String::as_str).collect();
        let held = canonical_bytes(&app, &ch);
        let (status, _) = app
            .post_bytes(
                &format!("/api/books/{book}/sync/chapter:{ch}/update"),
                &edit_as_update(&held, &doc_json_paras(&paras)),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        if i == 3 {
            app.put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "title": "Session" }))
                .await;
        }
    }

    // Still being written in: nothing is due.
    assert_eq!(checkpoint::flush(app.state(), NEVER, NEVER).await, 0);
    assert_eq!(app.state().checkpoints.len(), 1, "one pending book, not one per write");
    // Quiet now: one checkpoint for the whole burst.
    assert_eq!(checkpoint::flush(app.state(), NOW, NEVER).await, 1);
    assert_eq!(flush(&app).await, 0, "nothing left");
    let cps = checkpoints(&history(&mut app, &book).await);
    assert_eq!(cps.len(), 2);
    assert_eq!(cps[0]["message"], "Renamed “One” to “Session”; Edited “Session”");

    // A long session is checkpointed anyway once it passes the maximum wait.
    device_edit(&mut app, &book, &ch, "still going").await;
    assert_eq!(checkpoint::flush(app.state(), NEVER, NOW).await, 1);

    // A change outside the manuscript (a note) is no new version.
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Cast", "parent_id": null, "color": null }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(flush(&app).await, 0);
    assert_eq!(checkpoints(&history(&mut app, &book).await).len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_boot_pass_sets_a_baseline_once() {
    let mut app = TestApp::new().await;
    let (book, _ch) = book_with_chapter(&mut app, "written before F5").await;
    // A book that is not cut over keeps plain git history.
    let legacy = app.create_book("Legacy").await;
    app.create_chapter(&legacy, "Old").await;
    // `cut_over` names one book; the queue from the writes above is what a restart
    // loses.
    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.books, s.baselines, s.recorded, s.errors), (1, 1, 0, 0), "{s:?}");
    let cps = checkpoints(&history(&mut app, &book).await);
    assert_eq!(cps.len(), 1);
    assert_eq!(cps[0]["message"], checkpoint::BASELINE_LABEL);
    // The book as it stood when history began is not a change: no diff.
    let r = app.get(&format!("/api/books/{book}/history/{}/diff", oid(&cps[0]))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["changed_chapters"], json!([]), "{}", r.json);

    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.baselines, s.recorded, s.unchanged), (0, 0, 1), "idempotent: {s:?}");

    let entries = history(&mut app, &legacy).await;
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|e| e["archived"] == false && !oid(e).starts_with("cp-")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_book_deletes_its_history() {
    let mut app = TestApp::new().await;
    let (book, _ch) = book_with_chapter(&mut app, "short-lived").await;
    flush(&app).await;
    let dir = app.crdt_dir().join("_history").join(&book);
    assert!(dir.is_dir());
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert!(!dir.exists());
    assert!(checkpoint::list(app.state(), &book).await.is_empty());
}

// ── Review fixes ────────────────────────────────────────────────────────────

/// Replace a chapter's live canonical snapshot with bytes that are not a document.
fn corrupt_body(app: &TestApp, chapter: &str) {
    let doc = format!("chapter:{chapter}");
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = plotweb_server::sync::read_manifest(&store, &doc).unwrap().unwrap();
    let key = match m.generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, b"not a document").unwrap();
}

/// Make a chapter's manifest unreadable (an I/O error, not a missing file): its key's
/// file becomes a directory. `FsStore` names a key's file by percent-encoding every
/// byte outside `[A-Za-z0-9_-]`.
fn break_manifest(app: &TestApp, chapter: &str) {
    let path = app.crdt_dir().join(format!("chapter%3A{chapter}%2Fmanifest"));
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir(&path).unwrap();
}

/// Every text any checkpoint of `book` holds for `chapter`.
async fn all_texts(app: &mut TestApp, book: &str, chapter: &str) -> Vec<String> {
    let mut out = Vec::new();
    for cp in checkpoints(&history(app, book).await) {
        let r = app
            .get(&format!("/api/books/{book}/history/{}/chapters/{chapter}", oid(&cp)))
            .await;
        if r.status == StatusCode::OK {
            out.push(r.json["content"].as_str().unwrap().to_string());
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_book_with_a_pending_checkpoint_leaves_no_history() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    // An edit, then the book is deleted before the quiet period ends.
    device_edit(&mut app, &book, &ch, "second draft").await;
    assert_eq!(app.state().checkpoints.len(), 1);
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);

    // The canonical documents outlive the book; its history must not come back.
    assert_eq!(flush(&app).await, 0);
    assert!(app.state().checkpoints.is_empty(), "the pending entry went with the book");
    assert!(!app.crdt_dir().join("_history").join(&book).exists());
    assert!(checkpoint::list(app.state(), &book).await.is_empty());
    // Even if something marks it again (a late sync round), nothing is recorded.
    app.state().checkpoints.mark(&book);
    assert_eq!(flush(&app).await, 0);
    assert!(checkpoint::list(app.state(), &book).await.is_empty());
    assert!(!app.crdt_dir().join("_history").join(&book).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_edit_waiting_on_a_restore_is_never_lost() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    let first = oid(&checkpoints(&history(&mut app, &book).await)[0]);
    let first_text = content_at(&mut app, &book, &first, &ch).await;
    device_edit(&mut app, &book, &ch, "second draft").await;
    flush(&app).await;

    // A device's sync round holds the chapter's lock (as the endpoint does) while a
    // restore of the first version starts.
    let state = app.state().clone();
    let doc = format!("chapter:{ch}");
    let device_round = state.doc_locks.for_doc(&doc).lock_owned().await;
    let restore = tokio::spawn({
        let state = state.clone();
        let (book, ch) = (book.clone(), ch.clone());
        async move {
            let target = vec![checkpoint::RestoreChapter::chapter(ch, "One".into(), first_text)];
            checkpoint::restore(&state, &book, target, "first").await
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The device's write lands, then its round ends.
    let held = canonical_bytes(&app, &ch);
    let update = edit_as_update(&held, &doc_json("written on a device mid-restore"));
    plotweb_server::sync::body_apply(app.crdt_dir(), &doc, "chapter", &update).unwrap();
    drop(device_round);
    restore.await.unwrap().expect("restore");

    // Whichever order they ran in, the device's text is in a checkpoint (the version
    // the restore replaced) or still in the chapter — never silently overwritten.
    let now = plotweb_crdt::materialize_body(&canonical_bytes(&app, &ch)).unwrap();
    let texts = all_texts(&mut app, &book, &ch).await;
    assert!(
        now.contains("mid-restore") || texts.iter().any(|t| t.contains("mid-restore")),
        "lost: now {now}, checkpoints {texts:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_added_during_a_restore_is_not_dropped() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    let first = oid(&checkpoints(&history(&mut app, &book).await)[0]);
    let first_text = content_at(&mut app, &book, &first, &ch).await;
    // An edit not yet checkpointed, so the restore has to read this chapter.
    device_edit(&mut app, &book, &ch, "second draft").await;

    let state = app.state().clone();
    let doc = format!("chapter:{ch}");
    let device_round = state.doc_locks.for_doc(&doc).lock_owned().await;
    let restore = tokio::spawn({
        let state = state.clone();
        let (book, ch) = (book.clone(), ch.clone());
        async move {
            let target = vec![checkpoint::RestoreChapter::chapter(ch, "One".into(), first_text)];
            checkpoint::restore(&state, &book, target, "first").await
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Meanwhile another device syncs a new chapter into the book's structure.
    let added = uuid::Uuid::new_v4().to_string();
    let add = tokio::spawn({
        let state = state.clone();
        let (book, added) = (book.clone(), added.clone());
        async move {
            let native_id = added.clone();
            let _ = plotweb_server::routes::edit_cutover_structure(
                &state,
                &book,
                move |s| {
                    s.chapters.push((added, "Added on a device".into()));
                    Ok(Vec::new())
                },
                move |p| plotweb_server::native::add_chapter(p, &native_id, "Added on a device"),
            )
            .await;
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(device_round);
    restore.await.unwrap().expect("restore");
    add.await.unwrap();

    let structure = plotweb_server::routes::cutover_structure(&state, &book).await.unwrap();
    let in_book = structure.chapters.iter().any(|(id, _)| id == &added);
    let mut in_history = false;
    for cp in checkpoints(&history(&mut app, &book).await) {
        let r = app.get(&format!("/api/books/{book}/history/{}/chapters", oid(&cp))).await;
        in_history |= r.json.as_array().unwrap().iter().any(|c| c["id"] == added.as_str());
    }
    assert!(in_book || in_history, "the device's chapter was dropped: {structure:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_chapter_fails_the_checkpoint_and_keeps_the_git_log() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    // Git says "first draft"; the device has moved on, then the canonical copy breaks.
    device_edit(&mut app, &book, &ch, "second draft").await;
    corrupt_body(&app, &ch);

    // No checkpoint holding git's stale text (or nothing) as if it were the chapter;
    // the book stays queued to be tried again.
    assert_eq!(flush(&app).await, 0);
    assert_eq!(app.state().checkpoints.len(), 1, "re-queued after the failure");
    assert!(checkpoint::list(app.state(), &book).await.is_empty());

    // With no checkpoints, the whole git log is still the book's history.
    let entries = history(&mut app, &book).await;
    assert!(!entries.is_empty());
    assert!(
        entries.iter().all(|e| e["archived"] == false && !oid(e).starts_with("cp-")),
        "{entries:?}"
    );
    let r = app.get(&format!("/api/books/{book}/history?archived=true")).await;
    assert_eq!(r.json, json!([]));
    let r = app.get(&format!("/api/books/{book}/history-start")).await;
    assert_eq!(r.json["started_at"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_goes_ahead_when_the_current_version_cannot_be_read() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    flush(&app).await;
    let first = oid(&checkpoints(&history(&mut app, &book).await)[0]);
    device_edit(&mut app, &book, &ch, "second draft").await;
    // A chapter added since, whose canonical copy cannot be read.
    let two = app.create_chapter(&book, "Two").await;
    app.put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "content": doc_json("two") }))
        .await;
    break_manifest(&app, &two);

    let r = app.post(&format!("/api/books/{book}/history/{first}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = plotweb_crdt::materialize_body(&canonical_bytes(&app, &ch)).unwrap();
    assert!(now.contains("first draft") && !now.contains("second"), "{now}");
    // Its text is kept nowhere, so the restore did not remove it.
    let structure = plotweb_server::routes::cutover_structure(app.state(), &book).await.unwrap();
    let ids: Vec<&str> = structure.chapters.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec![ch.as_str(), two.as_str()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_that_fails_partway_is_not_recorded_as_the_restore() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    let two = app.create_chapter(&book, "Two").await;
    app.put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "content": doc_json("two then") }))
        .await;
    flush(&app).await;
    let first = oid(&checkpoints(&history(&mut app, &book).await)[0]);
    app.put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "content": doc_json("two now") }))
        .await;
    flush(&app).await;
    let before = checkpoints(&history(&mut app, &book).await);
    // Chapter one's canonical copy cannot be read off the disk after an edit, so it cannot
    // be written. (A damaged one can: `damaged_body.rs`.)
    device_edit(&mut app, &book, &ch, "second draft").await;
    break_manifest(&app, &ch);

    let r = app.post(&format!("/api/books/{book}/history/{first}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    assert!(r.json["error"].as_str().unwrap().contains("One"), "{}", r.json);
    let after = checkpoints(&history(&mut app, &book).await);
    assert!(
        after.iter().all(|c| !c["message"].as_str().unwrap().starts_with("Restored to")),
        "{after:?}"
    );
    assert_eq!(after.len(), before.len(), "{after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checkpoints_and_the_archive_page_separately() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "git era").await;
    flush(&app).await;
    for text in ["two", "three"] {
        device_edit(&mut app, &book, &ch, text).await;
        flush(&app).await;
    }
    let all = history(&mut app, &book).await;
    let cps = checkpoints(&all);
    assert_eq!(cps.len(), 3);
    let archive: Vec<&Value> = all.iter().filter(|e| e["archived"] == true).collect();
    assert!(archive.len() >= 2, "{all:?}");

    let page = |q: &str| format!("/api/books/{book}/history?{q}");
    let r = app.get(&page("archived=false&limit=2")).await;
    let got: Vec<String> = r.json.as_array().unwrap().iter().map(oid).collect();
    assert_eq!(got, vec![oid(&cps[0]), oid(&cps[1])]);
    let r = app.get(&page("archived=false&limit=2&offset=2")).await;
    let got: Vec<String> = r.json.as_array().unwrap().iter().map(oid).collect();
    assert_eq!(got, vec![oid(&cps[2])]);

    // The archive is reachable directly, however many checkpoints there are.
    let r = app.get(&page("archived=true&limit=1")).await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    assert_eq!(oid(&r.json[0]), oid(archive[0]));
    assert_eq!(r.json[0]["archived"], true);
    let r = app.get(&page("archived=true&limit=50&offset=1")).await;
    let rest: Vec<String> = r.json.as_array().unwrap().iter().map(oid).collect();
    let want: Vec<String> = archive[1..].iter().map(|e| oid(e)).collect();
    assert_eq!(rest, want);

    let r = app.get(&format!("/api/books/{book}/history-start")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["started_at"], cps[2]["created_at"]);
}

/// Not an assertion so much as a measurement for the record: what one checkpoint of a
/// typical chapter costs on disk. Run with `--nocapture` to see it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measure_checkpoint_size_for_a_typical_chapter() {
    let mut app = TestApp::new().await;
    // ~3,000 words in ~60 paragraphs of varied prose.
    let words = [
        "the", "keeper", "climbed", "stairs", "lamp", "salt", "wind", "glass", "and", "slowly",
        "rain", "against", "she", "said", "nothing", "harbour", "boats", "rope", "her", "brother",
        "light", "turned", "north", "under", "a", "grey", "sky", "while", "gulls", "cried",
    ];
    let mut seed: u64 = 7;
    let mut paras = Vec::new();
    for _ in 0..60 {
        let mut p = Vec::new();
        for _ in 0..50 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            p.push(words[(seed >> 33) as usize % words.len()]);
        }
        paras.push(p.join(" "));
    }
    let refs: Vec<&str> = paras.iter().map(String::as_str).collect();
    app.register("author", "password123").await;
    let book = app.create_book("Sized").await;
    app.cut_over(&book).await;
    let ch = app.create_chapter(&book, "One").await;
    let content = doc_json_paras(&refs);
    app.put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "content": content }))
        .await;
    assert_eq!(flush(&app).await, 1);

    let dir = app.crdt_dir().join("_history").join(&book);
    let mut sizes: Vec<u64> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .collect();
    sizes.sort();
    let total: u64 = sizes.iter().sum();
    println!(
        "[measure] chapter JSON {} bytes; checkpoint blobs on disk {sizes:?} = {total} bytes",
        content.len()
    );
    assert!(total < content.len() as u64 / 2, "compressed: {total} vs {}", content.len());
}

// ── Per manuscript (phase P, P9b) ───────────────────────────────────────────
//
// History is per manuscript (`docs/phase-p9-manuscripts.md` §2.7). The project is P9a's
// *Salt Road* (`common::salt_road`): the primary *The Salt Road* (the book's own root,
// chapters Harbour and Inland) and *Tidewater* (`ms2`: Low water › Mudflats, Flood, and
// Cut, excluded).

/// One manuscript's checkpoints (`None`: no parameter, the primary), newest first.
async fn history_of(app: &mut TestApp, book: &str, manuscript: Option<&str>) -> Vec<Value> {
    let query = manuscript.map(|m| format!("?manuscript={m}")).unwrap_or_default();
    let r = app.get(&format!("/api/books/{book}/history{query}")).await;
    assert_eq!(r.status, StatusCode::OK, "{query}: {}", r.json);
    checkpoints(r.json.as_array().unwrap())
}

fn messages(cps: &[Value]) -> Vec<String> {
    cps.iter().map(|c| c["message"].as_str().unwrap().to_string()).collect()
}

/// What the store holds for a body document now.
fn body_of(app: &TestApp, doc: &str) -> String {
    let bytes = plotweb_server::sync::canonical_snapshot(app.crdt_dir(), doc).unwrap().expect("a body");
    plotweb_crdt::materialize_body(&bytes).unwrap()
}

/// A manuscript's included sections now.
async fn sections_of(app: &mut TestApp, book: &str, manuscript: &str) -> Vec<String> {
    let r = app.get(&format!("/api/books/{book}/sections?manuscript={manuscript}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect()
}

/// Every write lands in the queue; a test that wrote behind its back marks it.
async fn mark_and_flush(app: &TestApp, book: &str) -> usize {
    app.state().checkpoints.mark(book);
    flush(app).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_in_one_manuscript_records_only_its_checkpoint() {
    let (mut app, book, c) = common::salt_road().await;
    assert_eq!(mark_and_flush(&app, &book).await, 2, "each manuscript's first checkpoint");
    let salt = history_of(&mut app, &book, None).await;
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(messages(&salt), ["Added “Harbour”; Added “Inland”"]);
    assert_eq!(messages(&tide), ["Added “Low water”; Added “Mudflats”; and 2 more changes"]);
    assert_eq!(history_of(&mut app, &book, Some(&book)).await, salt, "naming the primary is naming none");
    // Each row names its manuscript.
    let rows = checkpoint::list(app.state(), &book).await;
    let mut named: Vec<&str> = rows.iter().map(|r| r.manuscript.as_str()).collect();
    named.sort();
    let mut want = vec![book.as_str(), "ms2"];
    want.sort();
    assert_eq!(named, want);

    // An edit in Tidewater: its checkpoint only.
    common::write_body(&app, &book, "chapter:t2", &common::paragraph_doc("The water comes back, colder."));
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(messages(&tide)[0], "Edited “Flood”");
    assert_eq!(history_of(&mut app, &book, None).await, salt, "The Salt Road records nothing");

    // An edit in The Salt Road: its checkpoint only.
    common::write_body(&app, &book, &format!("chapter:{}", c[0]), &common::paragraph_doc("Salt on the wind, and tar."));
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    assert_eq!(messages(&history_of(&mut app, &book, None).await)[0], "Edited “Harbour”");
    assert_eq!(history_of(&mut app, &book, Some("ms2")).await, tide);
    assert_eq!(mark_and_flush(&app, &book).await, 0, "nothing changed");

    // A Tidewater version reads as Tidewater, and only under its own manuscript.
    let cp = oid(&tide[0]);
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let ids: Vec<&str> = r.json.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["t1", "s1", "t2"]);
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters/t2?manuscript=ms2")).await;
    assert!(r.json["content"].as_str().unwrap().contains("colder"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "not one of the primary's: {}", r.json);
    // Its diff is against Tidewater's previous checkpoint.
    let r = app.get(&format!("/api/books/{book}/history/{cp}/diff?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let changed: Vec<&str> =
        r.json["changed_chapters"].as_array().unwrap().iter().map(|c| c["chapter_id"].as_str().unwrap()).collect();
    assert_eq!(changed, ["t2"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_boot_pass_catches_up_each_manuscript() {
    let (mut app, book, _) = common::salt_road().await;
    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.books, s.manuscripts, s.baselines, s.recorded, s.errors), (1, 2, 2, 0, 0), "{s:?}");
    assert_eq!(messages(&history_of(&mut app, &book, Some("ms2")).await), [checkpoint::BASELINE_LABEL]);
    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.baselines, s.recorded, s.unchanged), (0, 0, 2), "idempotent: {s:?}");
    // A change the queue lost, in Tidewater only.
    common::write_body(&app, &book, "node:s1", &common::paragraph_doc("Gulls on the mud."));
    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.baselines, s.recorded, s.unchanged), (0, 1, 1), "{s:?}");
    assert_eq!(messages(&history_of(&mut app, &book, Some("ms2")).await)[0], "Edited “Mudflats”");
    assert_eq!(history_of(&mut app, &book, None).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restoring_a_tidewater_version_leaves_the_salt_road_alone() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let first = oid(&history_of(&mut app, &book, Some("ms2")).await[0]);
    common::write_body(&app, &book, "chapter:t2", &common::paragraph_doc("Flood, revised."));
    common::write_body(&app, &book, &format!("chapter:{}", c[0]), &common::paragraph_doc("Harbour, revised."));
    assert_eq!(mark_and_flush(&app, &book).await, 2);
    let salt = history_of(&mut app, &book, None).await;

    // Not one of the primary's versions: no parameter does not find it.
    let r = app.post(&format!("/api/books/{book}/history/{first}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);

    let r = app.post(&format!("/api/books/{book}/history/{first}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json, json!({ "ok": true }), "nothing taken back");
    assert_eq!(body_of(&app, "chapter:t2"), common::paragraph_doc("The water comes back."));
    assert_eq!(sections_of(&mut app, &book, "ms2").await, ["t1", "s1", "t2"]);
    // The Salt Road: untouched, and no checkpoint of it.
    assert_eq!(body_of(&app, &format!("chapter:{}", c[0])), common::paragraph_doc("Harbour, revised."));
    assert_eq!(sections_of(&mut app, &book, &book).await, c);
    assert_eq!(history_of(&mut app, &book, None).await, salt);
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert!(messages(&tide)[0].starts_with("Restored to: "), "{tide:?}");
    assert_eq!(mark_and_flush(&app, &book).await, 0);
}

/// A flat second manuscript is restored as a tree too: the chapter-list path writes
/// the primary's list, never another manuscript's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restoring_a_flat_tidewater_version_never_touches_the_primarys_chapter_list() {
    let (mut app, book, c) = common::salt_road().await;
    // Tidewater flat: Low water and Flood, each with its own chapter body.
    common::edit_project(&app, &book, |p| {
        p.delete_subtree(&"s1".into()).unwrap();
        p.delete_subtree(&"t3".into()).unwrap();
    });
    mark_and_flush(&app, &book).await;
    let first = oid(&history_of(&mut app, &book, Some("ms2")).await[0]);
    common::write_body(&app, &book, "chapter:t2", &common::paragraph_doc("Flood, revised."));
    common::edit_project(&app, &book, |p| {
        p.move_to(&"t2".into(), &"ms2".into(), 0).unwrap();
    });
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    let r = app.post(&format!("/api/books/{book}/history/{first}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(sections_of(&mut app, &book, "ms2").await, ["t1", "t2"]);
    assert_eq!(body_of(&app, "chapter:t2"), common::paragraph_doc("The water comes back."));
    assert_eq!(sections_of(&mut app, &book, &book).await, c, "the primary's list is its own");
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    let listed: Vec<&str> = r.json.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(listed, c);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_takes_back_a_scene_now_in_another_manuscript_and_either_history_undoes_it() {
    let (mut app, book, c) = common::salt_road().await;
    let inland = c[1].clone();
    let inland_doc = format!("chapter:{inland}");
    mark_and_flush(&app, &book).await;
    let version = oid(&history_of(&mut app, &book, None).await[0]);

    // Inland moves to Tidewater and is rewritten there.
    common::edit_project(&app, &book, |p| {
        p.move_to(&inland.as_str().into(), &"ms2".into(), 0).unwrap();
    });
    common::write_body(&app, &book, &inland_doc, &common::paragraph_doc("The road climbs to the sea."));
    assert_eq!(mark_and_flush(&app, &book).await, 2, "both manuscripts changed");
    assert_eq!(sections_of(&mut app, &book, "ms2").await, [inland.as_str(), "t1", "s1", "t2"]);
    let tide_before = history_of(&mut app, &book, Some("ms2")).await;

    // Restoring The Salt Road's version takes Inland back, and says so.
    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(
        r.json["taken_back"],
        json!([{ "node": inland, "title": "Inland", "from_manuscript": "ms2", "from_manuscript_title": "Tidewater" }])
    );
    assert_eq!(sections_of(&mut app, &book, &book).await, c);
    assert_eq!(sections_of(&mut app, &book, "ms2").await, ["t1", "s1", "t2"]);
    assert_eq!(body_of(&app, &inland_doc), common::paragraph_doc("The road climbs."));

    // Its Tidewater text is kept aside, in The Salt Road's checkpoint before the restore.
    let salt = history_of(&mut app, &book, None).await;
    assert!(messages(&salt)[0].starts_with("Restored to: "), "{salt:?}");
    let before = oid(&salt[1]);
    let r = app.get(&format!("/api/books/{book}/history/{before}/aside")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[0]["id"], json!(inland));
    assert_eq!(r.json[0]["content"], json!(common::paragraph_doc("The road climbs to the sea.")));

    // Tidewater recorded the take-back (its version before it was already its latest).
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(tide.len(), tide_before.len() + 1, "{tide:?}");
    assert_eq!(messages(&tide)[0], "Restoring “The Salt Road” took back “Inland”");
    assert_eq!(tide[1], tide_before[0]);
    assert_eq!(mark_and_flush(&app, &book).await, 0, "both recorded what they are now");

    // Undo from Tidewater's history: Inland goes back there, with its Tidewater text.
    let tide_version = oid(&tide[1]);
    let r = app.post(&format!("/api/books/{book}/history/{tide_version}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(
        r.json["taken_back"],
        json!([{ "node": inland, "title": "Inland", "from_manuscript": book, "from_manuscript_title": "The Salt Road" }])
    );
    assert_eq!(sections_of(&mut app, &book, "ms2").await, [inland.as_str(), "t1", "s1", "t2"]);
    assert_eq!(sections_of(&mut app, &book, &book).await, [c[0].as_str()]);
    assert_eq!(body_of(&app, &inland_doc), common::paragraph_doc("The road climbs to the sea."));
    assert_eq!(messages(&history_of(&mut app, &book, None).await)[0], "Restoring “Tidewater” took back “Inland”");

    // Restore The Salt Road's version again, then undo that from The Salt Road's own
    // history: it is as it was before, and Inland's text is kept (in the trash, and in
    // that history).
    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let salt = history_of(&mut app, &book, None).await;
    let before = salt.iter().find(|e| e["message"] == "Restoring “Tidewater” took back “Inland”").unwrap();
    let r = app.post(&format!("/api/books/{book}/history/{}/restore", oid(before)), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json, json!({ "ok": true }));
    assert_eq!(sections_of(&mut app, &book, &book).await, [c[0].as_str()]);
    let (project, _) = plotweb_server::projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(project.tree().is_deleted(&inland), "to the trash, not lost");
    assert_eq!(body_of(&app, &inland_doc), common::paragraph_doc("The road climbs."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trashed_manuscripts_history_lists_and_reads_but_does_not_restore() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at noon."));
    mark_and_flush(&app, &book).await;
    common::edit_project(&app, &book, |p| {
        p.delete_subtree(&"ms2".into()).unwrap();
    });
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(tide.len(), 2);
    let first = oid(&tide[1]);
    let r = app.get(&format!("/api/books/{book}/history/{first}/chapters/t1?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json["content"].as_str().unwrap().contains("Tide out at dawn."));

    // Read-only: a restore is refused, nothing written.
    let r = app.post(&format!("/api/books/{book}/history/{first}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert_eq!(r.json["error"], json!(checkpoint::MANUSCRIPT_NOT_LIVE));
    // The same refusal under the lock (the route asks first, from a cache).
    let refused = checkpoint::restore_in(
        app.state(),
        &book,
        plotweb_server::manuscript::Which::Named("ms2"),
        vec![checkpoint::RestoreChapter::chapter("t1".into(), "Low water".into(), String::new())],
        "first",
    )
    .await;
    assert!(matches!(refused, Err(checkpoint::RestoreError::ManuscriptGone)), "{refused:?}");
    assert_eq!(body_of(&app, "chapter:t1"), common::paragraph_doc("Tide out at noon."));
    // In the trash it records at most one more checkpoint (the first change found),
    // then nothing until it is restored.
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at dusk."));
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at night."));
    assert_eq!(mark_and_flush(&app, &book).await, 0);
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(tide.len(), 3);
    assert_eq!(sections_of(&mut app, &book, &book).await, c);
    // Back from the trash, it can be restored again (and records first what it is now).
    common::edit_project(&app, &book, |p| {
        p.restore(&"ms2".into()).unwrap();
    });
    let r = app.post(&format!("/api/books/{book}/history/{first}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(body_of(&app, "chapter:t1"), common::paragraph_doc("Tide out at dawn."));
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(messages(&tide)[1], "Edited “Low water”", "the version restored over is kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_manuscript_is_not_found_on_every_history_route() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let cp = oid(&history_of(&mut app, &book, None).await[0]);
    for uri in [
        format!("/api/books/{book}/history?manuscript=nope"),
        format!("/api/books/{book}/history-start?manuscript=nope"),
        format!("/api/books/{book}/history/{cp}/chapters?manuscript=nope"),
        format!("/api/books/{book}/history/{cp}/chapters/{}?manuscript=nope", c[0]),
        format!("/api/books/{book}/history/{cp}/aside?manuscript=nope"),
        format!("/api/books/{book}/history/{cp}/diff?manuscript=nope"),
        // A node that is not a manuscript root is no manuscript either.
        format!("/api/books/{book}/history?manuscript=t1"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}: {}", r.json);
    }
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore?manuscript=nope"), &json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
    assert_eq!(history_of(&mut app, &book, None).await.len(), 1, "nothing restored");
}

/// A one-manuscript book: no parameter and the primary named read the same, on every
/// route, and every checkpoint it records names that manuscript. (The counts and labels
/// a flat book records are pinned by the tests above this section, in both suite modes.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_manuscript_book_reads_the_same_with_or_without_the_parameter() {
    let mut app = TestApp::new().await;
    let (book, ch) = book_with_chapter(&mut app, "first draft").await;
    assert_eq!(flush(&app).await, 1);
    device_edit(&mut app, &book, &ch, "second draft").await;
    assert_eq!(flush(&app).await, 1);
    let rows = checkpoint::list(app.state(), &book).await;
    assert_eq!(rows.len(), 2);
    // The manuscript is the book's own root, whether it is served as a project or not.
    assert!(rows.iter().all(|r| r.manuscript == book), "{rows:?}");
    let cps = history_of(&mut app, &book, None).await;
    let (newer, older) = (oid(&cps[0]), oid(&cps[1]));
    for path in [
        "history".to_string(),
        "history?archived=false".to_string(),
        "history-start".to_string(),
        format!("history/{newer}/chapters"),
        format!("history/{newer}/chapters/{ch}"),
        format!("history/{newer}/aside"),
        format!("history/{newer}/diff"),
        format!("history/{newer}/diff?against={older}"),
    ] {
        let plain = app.get(&format!("/api/books/{book}/{path}")).await;
        let sep = if path.contains('?') { '&' } else { '?' };
        let named = app.get(&format!("/api/books/{book}/{path}{sep}manuscript={book}")).await;
        assert_eq!(plain.status, StatusCode::OK, "{path}: {}", plain.json);
        assert_eq!((plain.status, &plain.json), (named.status, &named.json), "{path}");
    }
    let r = app.post(&format!("/api/books/{book}/history/{older}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json, json!({ "ok": true }), "the reply is unchanged");
    let r = app.get(&format!("/api/books/{book}/history?manuscript=other")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
}

// ── P9b review ──────────────────────────────────────────────────────────────

/// A take-back records the other manuscript's version first, edits the debounce has
/// not recorded included, and names the children it moved to the notes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_take_back_keeps_the_other_manuscripts_unrecorded_edits_in_its_history() {
    let (mut app, book, c) = common::salt_road().await;
    let inland = c[1].clone();
    mark_and_flush(&app, &book).await;
    let version = oid(&history_of(&mut app, &book, None).await[0]);
    // Inland moves to Tidewater and gets a scene there; recorded.
    common::edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new(inland.as_str()), &NodeId::new("ms2"), 0).unwrap();
        p.create_at(common::node("g1", "Gulls", Some("node:g1")), &NodeId::new(inland.as_str()), 0).unwrap();
    });
    common::write_body(&app, &book, "node:g1", &common::paragraph_doc("Gulls over the road."));
    assert_eq!(mark_and_flush(&app, &book).await, 2);
    let tide_before = history_of(&mut app, &book, Some("ms2")).await;
    // Then edited in Tidewater, not yet recorded.
    common::write_body(&app, &book, &format!("chapter:{inland}"), &common::paragraph_doc("Inland, unrecorded."));
    common::write_body(&app, &book, "chapter:t2", &common::paragraph_doc("Flood, unrecorded."));

    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["taken_back"][0]["node"], json!(inland));
    assert_eq!(r.json["taken_back"][0]["moved_to_notes"], json!([{ "node": "g1", "title": "Gulls" }]));
    let (project, _) = plotweb_server::projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().parent("g1").map(|p| p.as_str()), Some(tree::NOTES_ROOT));
    assert_eq!(body_of(&app, "node:g1"), common::paragraph_doc("Gulls over the road."));

    // Tidewater: its version before the take-back (with the unrecorded edits), then
    // the take-back, naming the scene moved to the notes.
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(tide.len(), tide_before.len() + 2, "{tide:?}");
    assert_eq!(messages(&tide)[0], "Restoring “The Salt Road” took back “Inland” (“Gulls” moved to the notes)");
    let before = oid(&tide[1]);
    for (id, text) in [(inland.as_str(), "Inland, unrecorded."), ("t2", "Flood, unrecorded.")] {
        let r = app.get(&format!("/api/books/{book}/history/{before}/chapters/{id}?manuscript=ms2")).await;
        assert_eq!(r.status, StatusCode::OK, "{id}: {}", r.json);
        assert_eq!(r.json["content"], json!(common::paragraph_doc(text)), "{id}");
    }
    // Restoring it undoes everything in Tidewater, Gulls included.
    let r = app.post(&format!("/api/books/{book}/history/{before}/restore?manuscript=ms2"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(sections_of(&mut app, &book, "ms2").await, [inland.as_str(), "g1", "t1", "s1", "t2"]);
    assert_eq!(body_of(&app, &format!("chapter:{inland}")), common::paragraph_doc("Inland, unrecorded."));
}

/// Insert a checkpoint row as a build from before P9b wrote it (no `manuscript_id`),
/// pointing at `snapshot`.
async fn insert_pre_p9b_row(app: &TestApp, book: &str, snapshot: &str, label: &str) {
    let fields = plotweb_server::rhype::Fields::new()
        .str("uuid", &uuid::Uuid::new_v4().to_string())
        .str("book_id", book)
        .str("at", "2000-01-01 00:00:00")
        .str("label", label)
        .str("kind", "edit")
        .str("snapshot", snapshot);
    app.state().rhype.create(format!("Checkpoint.create({})", fields.render())).await.expect("insert");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checkpoint_from_before_p9b_is_the_stored_primarys_only() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let rows = checkpoint::list(app.state(), &book).await;
    let primary = rows.iter().find(|r| r.manuscript == book).unwrap();
    insert_pre_p9b_row(&app, &book, &primary.snapshot, "Before P9b").await;
    let salt = history_of(&mut app, &book, None).await;
    assert_eq!(messages(&salt), ["Added “Harbour”; Added “Inland”", "Before P9b"]);
    assert!(!messages(&history_of(&mut app, &book, Some("ms2")).await).contains(&"Before P9b".to_string()));
    let old = oid(&salt[1]);
    let r = app.get(&format!("/api/books/{book}/history/{old}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/history/{old}/chapters?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
    let _ = c;
}

/// A row listed under one manuscript whose snapshot records another (what a
/// schema-shrink rollback leaves of a second manuscript's history) is never shown or
/// restored as the one it is listed under.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_version_of_another_manuscript_listed_under_the_primary_is_refused() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let rows = checkpoint::list(app.state(), &book).await;
    let tide = rows.iter().find(|r| r.manuscript == "ms2").unwrap();
    insert_pre_p9b_row(&app, &book, &tide.snapshot, "Lost its manuscript").await;
    let salt = history_of(&mut app, &book, None).await;
    let wrong = oid(salt.iter().find(|e| e["message"] == "Lost its manuscript").expect("listed as the primary's"));
    let before = checkpoint::list(app.state(), &book).await.len();
    for uri in [
        format!("/api/books/{book}/history/{wrong}/chapters"),
        format!("/api/books/{book}/history/{wrong}/diff"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{uri}: {}", r.json);
    }
    let r = app.post(&format!("/api/books/{book}/history/{wrong}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert_eq!(sections_of(&mut app, &book, &book).await, c, "nothing written");
    assert_eq!(sections_of(&mut app, &book, "ms2").await, ["t1", "s1", "t2"]);
    assert_eq!(checkpoint::list(app.state(), &book).await.len(), before, "nothing recorded");
}

/// The git archive is the stored primary's history; another manuscript has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_git_archive_is_the_primarys_only() {
    let mut app = TestApp::new().await;
    let (book, _ch) = book_with_chapter(&mut app, "from the git era").await;
    app.flag_projects(&book);
    app.boot_projects().await;
    common::edit_project(&app, &book, |p| {
        let meta = tree::ManuscriptMeta::default();
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, tree::after(&tree::PosKey::first()))
            .unwrap();
        p.create_at(common::node("t1", "Low water", Some("chapter:t1")), &NodeId::new("ms2"), 0).unwrap();
    });
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at dawn."));
    // No checkpoints yet: the primary's history is the git log, Tidewater's is empty.
    let git_log = history(&mut app, &book).await;
    assert!(!git_log.is_empty() && checkpoints(&git_log).is_empty(), "{git_log:?}");
    let r = app.get(&format!("/api/books/{book}/history?manuscript=ms2")).await;
    assert_eq!(r.json, json!([]));
    let git_oid = oid(&git_log[0]);

    assert_eq!(mark_and_flush(&app, &book).await, 2);
    let primary = history(&mut app, &book).await;
    assert!(primary.iter().any(|e| e["archived"] == true), "{primary:?}");
    let r = app.get(&format!("/api/books/{book}/history?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK);
    let tide = r.json.as_array().unwrap();
    assert_eq!(tide.len(), 1, "its checkpoint only: {tide:?}");
    assert_eq!(tide[0]["archived"], false);
    let r = app.get(&format!("/api/books/{book}/history?manuscript=ms2&archived=true")).await;
    assert_eq!(r.json, json!([]));
    for uri in [
        format!("/api/books/{book}/history/{git_oid}/chapters?manuscript=ms2"),
        format!("/api/books/{book}/history/{git_oid}/diff?manuscript=ms2"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}: {}", r.json);
    }
    let r = app.get(&format!("/api/books/{book}/history/{git_oid}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

/// Trashing the primary makes another manuscript the one surfaces show first; its
/// history must not see that as a rename, nor restoring the primary as another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trashing_and_restoring_the_primary_records_nothing_in_another_manuscript() {
    let (mut app, book, _) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    common::edit_project(&app, &book, |p| {
        p.delete_subtree(&NodeId::new(book.as_str())).unwrap();
    });
    // The Salt Road's own trash marker only.
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    assert_eq!(messages(&history_of(&mut app, &book, Some(&book)).await)[0], "Moved to the trash");
    assert_eq!(history_of(&mut app, &book, Some("ms2")).await, tide);
    // No parameter now reads Tidewater, the first live manuscript.
    assert_eq!(history_of(&mut app, &book, None).await, tide);
    common::edit_project(&app, &book, |p| {
        p.restore(&NodeId::new(book.as_str())).unwrap();
    });
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    assert_eq!(messages(&history_of(&mut app, &book, None).await)[0], "Restored from the trash");
    assert_eq!(history_of(&mut app, &book, Some("ms2")).await, tide);
}

/// A manuscript deleted inside the debounce still gets its last edits into its
/// history: one checkpoint, then nothing while it is in the trash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manuscript_deleted_inside_the_debounce_records_its_last_edits_once() {
    let (mut app, book, _) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at noon."));
    common::edit_project(&app, &book, |p| {
        p.delete_subtree(&NodeId::new("ms2")).unwrap();
    });
    assert_eq!(mark_and_flush(&app, &book).await, 1, "its last edits");
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    assert_eq!(messages(&tide)[0], "Edited “Low water”");
    let r = app.get(&format!("/api/books/{book}/history/{}/chapters/t1?manuscript=ms2", oid(&tide[0]))).await;
    assert_eq!(r.json["content"], json!(common::paragraph_doc("Tide out at noon.")));
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("Tide out at dusk."));
    assert_eq!(mark_and_flush(&app, &book).await, 0, "nothing more while in the trash");
    let s = checkpoint::boot_pass(app.state()).await;
    assert_eq!((s.recorded, s.baselines), (0, 0), "{s:?}");
    assert_eq!(s.manuscripts, 1, "a marked trashed manuscript is not even looked at: {s:?}");
    // Restored: recorded again as it changes.
    common::edit_project(&app, &book, |p| {
        p.restore(&NodeId::new("ms2")).unwrap();
    });
    assert_eq!(mark_and_flush(&app, &book).await, 1);
}

/// An unreadable project is a 500 on the history routes, never "no such manuscript".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_project_is_a_server_error_not_an_unknown_manuscript() {
    let (mut app, book, _) = common::salt_road().await;
    corrupt_project(&app, &book);
    for uri in [format!("/api/books/{book}/history?manuscript=ms2"), format!("/api/books/{book}/history-start?manuscript=ms2")] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}: {}", r.json);
    }
}

// ── P9b review 2 ────────────────────────────────────────────────────────────

/// A manuscript restored from the trash unchanged and trashed again with new edits
/// keeps those edits: the trash marker follows it out and back in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_trashing_keeps_its_last_edits_too() {
    let (mut app, book, _) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    let trash = |app: &TestApp| {
        common::edit_project(app, &book, |p| {
            p.delete_subtree(&NodeId::new("ms2")).unwrap();
        })
    };
    // (1) Edited and trashed inside the debounce: one checkpoint, in the trash.
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("FIRST TRASH EDIT"));
    trash(&app);
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    // (2) Restored unchanged: recorded as such, so the marker is cleared.
    common::edit_project(&app, &book, |p| {
        p.restore(&NodeId::new("ms2")).unwrap();
    });
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    assert_eq!(messages(&history_of(&mut app, &book, Some("ms2")).await)[0], "Restored from the trash");
    // (3) Edited and trashed again inside the debounce.
    common::write_body(&app, &book, "chapter:t1", &common::paragraph_doc("SECOND TRASH EDIT"));
    trash(&app);
    assert_eq!(mark_and_flush(&app, &book).await, 1);
    // (4) The newest version holds the second edit.
    let tide = history_of(&mut app, &book, Some("ms2")).await;
    let r = app.get(&format!("/api/books/{book}/history/{}/chapters/t1?manuscript=ms2", oid(&tide[0]))).await;
    assert_eq!(r.json["content"], json!(common::paragraph_doc("SECOND TRASH EDIT")), "{tide:?}");
    // A manuscript never trashed records nothing for any of this.
    assert_eq!(history_of(&mut app, &book, None).await.len(), 1);
}

/// With the project unreadable, history with no manuscript named still lists and reads
/// the book's own checkpoints (as before P9b); a named manuscript is a 500.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_project_still_lists_the_books_own_history() {
    let (mut app, book, c) = common::salt_road().await;
    mark_and_flush(&app, &book).await;
    // Read from the store, not a history route: those would cache the manuscripts.
    let primary: Vec<String> =
        checkpoint::list(app.state(), &book).await.into_iter().filter(|c| c.manuscript == book).map(|c| c.id).collect();
    assert_eq!(primary.len(), 1);
    corrupt_project(&app, &book);
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let listed: Vec<String> = checkpoints(r.json.as_array().unwrap()).iter().map(|e| oid(e)).collect();
    assert_eq!(listed, primary);
    let cp = primary[0].clone();
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters/{}", c[0])).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    for m in ["ms2", book.as_str()] {
        let r = app.get(&format!("/api/books/{book}/history?manuscript={m}")).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{m}: {}", r.json);
    }
}

/// Garbage over `book`'s live project snapshot, behind the server's back.
fn corrupt_project(app: &TestApp, book: &str) {
    let doc = plotweb_server::projects::doc_id(book);
    let manifest = plotweb_server::sync::store_get(app.crdt_dir(), &format!("{doc}/manifest")).unwrap().unwrap();
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    let key = match manifest["generation"].as_str() {
        Some(generation) => format!("{doc}/{generation}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, b"not an automerge document").unwrap();
    assert!(plotweb_server::projects::load_blocking(app.crdt_dir(), book).is_err(), "unreadable now");
}
