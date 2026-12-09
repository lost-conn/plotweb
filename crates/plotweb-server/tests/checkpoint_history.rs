//! Version history from checkpoints of the canonical store (phase F, slice F5).
//!
//! History used to be the git log. Now a cut-over book's history is checkpoints,
//! recorded once the book goes quiet after a change from any path, with the git log
//! from before they began listed below a divider. Preview, diff and restore read the
//! checkpoints; a restore writes the old manuscript forward.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::TestApp;
use plotweb_crdt::BodyKind;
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
    // F5 goes live here: the epoch is set, and later git commits (the mirror keeps
    // writing until F6) are duplicates of checkpoints, not archive.
    let epoch = checkpoint::ensure_epoch(app.crdt_dir()).unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    app.put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "title": "Renamed later" }))
        .await;
    flush(&app).await;
    device_edit(&mut app, &book, &ch, "checkpoint era").await;
    flush(&app).await;

    let entries = history(&mut app, &book).await;
    let cps = checkpoints(&entries);
    assert_eq!(cps.len(), 2);
    let archived: Vec<&Value> = entries.iter().filter(|e| e["archived"] == true).collect();
    assert!(!archived.is_empty(), "the git log is listed: {entries:?}");
    // Archived entries come after every checkpoint, are git commits, and predate F5.
    let first_archived = entries.iter().position(|e| e["archived"] == true).unwrap();
    assert_eq!(first_archived, cps.len());
    for e in &archived {
        let id = oid(e);
        assert!(id.len() == 40 && id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        assert!(e["created_at"].as_str().unwrap() <= epoch.as_str(), "{e:?} after {epoch}");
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
