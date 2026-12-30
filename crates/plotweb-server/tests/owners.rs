//! Every body document belongs to exactly one book (`plotweb_server::owners`).
//!
//! A structure document is client-written, so naming a body in it proves nothing: a
//! device could list another book's `chapter:<id>` in its own `book:` (or `project:`)
//! document. These tests play that attack on both kinds of book and check the victim's
//! body is neither read, written, listed, archived nor deleted through the attacker's
//! book — and that the boot backfill settles data written before the index existed.

use crate::common;

use automerge::transaction::Transactable;
use automerge::{AutoCommit, ReadDoc, ROOT};
use axum::http::StatusCode;
use common::{TestApp, SCHEMA_2_CLIENT};
use plotweb_server::{owners, sync};
use serde_json::json;

const SECRET: &str = "the victim's secret line";

fn doc_json(text: &str) -> String {
    format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
    )
}

fn empty_state_vector() -> Vec<u8> {
    use yrs::updates::encoder::Encode;
    use yrs::{ReadTxn, Transact};
    yrs::Doc::new().transact().state_vector().encode_v1()
}

fn body_update() -> Vec<u8> {
    use yrs::{Map, ReadTxn, StateVector, Transact};
    let doc = yrs::Doc::new();
    let map = doc.get_or_insert_map("content");
    map.insert(&mut doc.transact_mut(), "k", "attacker was here");
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn stored_text(app: &TestApp, doc: &str) -> String {
    let bytes = sync::canonical_snapshot(app.crdt_dir(), doc)
        .expect("store")
        .expect("the body is still stored");
    plotweb_crdt::materialize_body(&bytes).expect("readable body")
}

/// A frozen server: the author's book with one written chapter, then a second user
/// (the attacker, left signed in) with a book of their own. `flag` decides which books
/// are project-backed (`""` for none).
async fn victim_and_attacker(flag_attacker: bool) -> (TestApp, String, String, String) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let victim = app.create_book("Victim").await;
    let chapter = app.create_chapter(&victim, "Private").await;
    let r = app
        .put(
            &format!("/api/books/{victim}/chapters/{chapter}"),
            &json!({ "content": doc_json(SECRET) }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(stored_text(&app, &format!("chapter:{chapter}")).contains(SECRET));
    assert_eq!(
        owners::owner(app.crdt_dir(), &format!("chapter:{chapter}")).unwrap().as_deref(),
        Some(victim.as_str()),
        "the server claims what it creates"
    );

    app.logout_local();
    app.register("attacker", "password123").await;
    let attacker = app.create_book("Attacker").await;
    if flag_attacker {
        app.flag_projects(&attacker);
    }
    (app, victim, attacker, chapter)
}

/// The attacker's device lists the victim's chapter in its own book's structure and
/// syncs it (through `book:`, or as a schema-2 device through `project:`).
async fn name_victims_chapter(app: &mut TestApp, attacker: &str, chapter: &str) {
    let mut doc = AutoCommit::new();
    common::sync_book_doc(app, attacker, &mut doc).await;
    let list = doc.get(ROOT, "chapters").unwrap().expect("chapters").1;
    let titles = doc.get(ROOT, "chapter_titles").unwrap().expect("titles").1;
    let at = doc.length(&list);
    doc.insert(&list, at, chapter).unwrap();
    doc.put(&titles, chapter, "Stolen").unwrap();
    common::sync_book_doc(app, attacker, &mut doc).await;
    let structure = common::canonical_structure(app, attacker);
    assert!(
        structure.chapters.iter().any(|(id, _)| id == chapter),
        "precondition: the attacker's structure names the victim's chapter"
    );
}

/// Every way through the attacker's book to the victim's body is closed, and deleting
/// the attacker's book leaves the victim's body exactly where it was.
async fn assert_victim_untouched(app: &mut TestApp, victim: &str, attacker: &str, chapter: &str) {
    let doc = format!("chapter:{chapter}");
    let uri = format!("/api/books/{attacker}/sync/{doc}");

    let (status, body) = app.get_bytes(&uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "sync GET of another book's body");
    assert!(!String::from_utf8_lossy(&body).contains(SECRET));
    let (status, _) = app.post_bytes(&uri, &empty_state_vector()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "sync exchange with another book's body");
    let (status, _) = app.post_bytes(&format!("{uri}/update"), &body_update()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "sync update of another book's body");

    let heads = app.get(&format!("/api/books/{attacker}/sync/heads")).await;
    assert_eq!(heads.status, StatusCode::OK);
    assert!(!heads.json.as_object().unwrap().contains_key(&doc), "{}", heads.json);

    let r = app.get(&format!("/api/books/{attacker}/chapters/{chapter}")).await;
    assert!(!r.json.to_string().contains(SECRET), "REST read: {}", r.json);
    let r = app.get(&format!("/api/books/{attacker}/chapters")).await;
    assert!(!r.json.to_string().contains(SECRET), "REST list: {}", r.json);
    let r = app
        .put(
            &format!("/api/books/{attacker}/chapters/{chapter}"),
            &json!({ "content": doc_json("overwritten by the attacker") }),
        )
        .await;
    assert!(r.status.is_success() || r.status.is_client_error(), "{}", r.json);
    assert!(stored_text(app, &doc).contains(SECRET), "the REST write did not reach it");

    let r = app.delete(&format!("/api/books/{attacker}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(stored_text(app, &doc).contains(SECRET), "deleting the attacker's book keeps it");
    assert_eq!(owners::owner(app.crdt_dir(), &doc).unwrap().as_deref(), Some(victim));
    let archived = std::fs::read_dir(app.backup_root().join("deleted-books"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(attacker))
        .expect("the attacker's book was archived");
    assert!(
        sync::canonical_snapshot(&archived.join("crdt"), &doc).unwrap().is_none(),
        "another book's body is not archived with the attacker's"
    );

    app.logout_local();
    let r = app.login("author", "password123").await;
    assert_eq!(r.status, StatusCode::OK);
    let r = app.get(&format!("/api/books/{victim}/chapters/{chapter}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.json["content"].as_str().unwrap().contains(SECRET), "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_document_naming_another_books_body_gets_nothing_of_it() {
    let (mut app, victim, attacker, chapter) = victim_and_attacker(false).await;
    assert!(!app.state().is_project_book(&attacker));
    name_victims_chapter(&mut app, &attacker, &chapter).await;
    assert_victim_untouched(&mut app, &victim, &attacker, &chapter).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_naming_another_books_body_gets_nothing_of_it() {
    let (mut app, victim, attacker, chapter) = victim_and_attacker(true).await;
    assert!(app.state().is_project_book(&attacker));
    // Since P3 the structure write itself is refused (409, nothing stored), not only
    // the body behind it.
    use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
    use plotweb_crdt::project::{apply_legacy_edit, legacy_view, Project};
    let uri = format!("/api/books/{attacker}/sync/project:{attacker}");
    let (status, bytes) = app.get_bytes(&uri).await;
    assert_eq!(status, StatusCode::OK);
    let mut project = Project::load(&bytes).expect("a project");
    let before = legacy_view(&project);
    let mut after = before.clone();
    after.chapters.push((chapter.clone(), "Stolen".into()));
    assert!(apply_legacy_edit(&mut project, &before, &after).unwrap());
    let mut state = SyncState::new();
    let mut refused = false;
    for _ in 0..20 {
        let Some(msg) = project.doc_mut().sync().generate_sync_message(&mut state) else { break };
        let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
        if status == StatusCode::CONFLICT {
            refused = true;
            break;
        }
        assert_eq!(status, StatusCode::OK);
        if reply.is_empty() {
            break;
        }
        let reply = SyncMessage::decode(&reply).unwrap();
        project.doc_mut().sync().receive_sync_message(&mut state, reply).unwrap();
    }
    assert!(refused, "a project naming another book's body is refused");
    let structure = common::canonical_structure(&app, &attacker);
    assert!(!structure.chapters.iter().any(|(id, _)| id == &chapter), "nothing of it stored");
    assert_victim_untouched(&mut app, &victim, &attacker, &chapter).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_boot_backfill_gives_a_body_two_books_name_to_the_older_and_is_idempotent() {
    let (mut app, victim, attacker, chapter) = victim_and_attacker(false).await;
    let doc = format!("chapter:{chapter}");
    // Data from before the index: the attacker's structure already names the victim's
    // chapter, and no owner is recorded for anything.
    common::edit_structure_as_device(&app, &attacker, |s| {
        s.chapters.push((chapter.clone(), "Stolen".into()));
        Ok::<_, ()>(Vec::new())
    });
    for key in sync::store_list(app.crdt_dir(), "_owners/").unwrap() {
        sync::store_delete(app.crdt_dir(), &key).unwrap();
    }
    assert_eq!(owners::owner(app.crdt_dir(), &doc).unwrap(), None);

    let first = owners::backfill(app.state()).await;
    assert_eq!(first.books, 2, "{first:?}");
    assert_eq!(first.contested, 1, "named by both books: {first:?}");
    assert_eq!(first.errors, 0, "{first:?}");
    assert_eq!(owners::owner(app.crdt_dir(), &doc).unwrap().as_deref(), Some(victim.as_str()));

    let second = owners::backfill(app.state()).await;
    assert_eq!((second.claimed, second.contested), (0, 1), "idempotent: {second:?}");

    assert_victim_untouched(&mut app, &victim, &attacker, &chapter).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_made_on_a_device_is_claimed_by_its_first_push() {
    let (mut app, _victim, attacker, _) = victim_and_attacker(false).await;
    let mut doc = AutoCommit::new();
    common::sync_book_doc(&mut app, &attacker, &mut doc).await;
    let list = doc.get(ROOT, "chapters").unwrap().unwrap().1;
    let titles = doc.get(ROOT, "chapter_titles").unwrap().unwrap().1;
    doc.insert(&list, 0, "made-offline").unwrap();
    doc.put(&titles, "made-offline", "Offline").unwrap();
    common::sync_book_doc(&mut app, &attacker, &mut doc).await;

    let (status, _) = app
        .post_bytes(&format!("/api/books/{attacker}/sync/chapter:made-offline"), &empty_state_vector())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        owners::owner(app.crdt_dir(), "chapter:made-offline").unwrap().as_deref(),
        Some(attacker.as_str())
    );
}

/// Overwrite a body's owner record with bytes that do not parse.
fn corrupt_owner_record(app: &TestApp, doc: &str) {
    sync::store_put(app.crdt_dir(), &owners::key(doc), b"{not an owner record").unwrap();
    assert!(owners::owner(app.crdt_dir(), doc).is_err(), "precondition: unreadable");
}

/// An owner record that cannot be read is not "no text": the REST read is an error, a
/// checkpoint capture fails instead of recording `""`, sync answers 500 (never the 404
/// that makes a client unregister the document), and the text is left exactly as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_owner_record_is_an_error_never_an_empty_body() {
    let (mut app, victim, _attacker, chapter) = victim_and_attacker(false).await;
    let doc = format!("chapter:{chapter}");
    app.logout_local();
    let r = app.login("author", "password123").await;
    assert_eq!(r.status, StatusCode::OK);

    let baseline = plotweb_server::checkpoint::record(
        app.state(),
        &victim,
        plotweb_server::checkpoint::Trigger::Quiet,
    )
    .await
    .expect("a checkpoint of the intact book");
    assert!(baseline.is_some(), "precondition: a baseline checkpoint");
    let before = plotweb_server::checkpoint::list(app.state(), &victim).await.len();

    corrupt_owner_record(&app, &doc);

    let r = app.get(&format!("/api/books/{victim}/chapters/{chapter}")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "REST read: {}", r.json);

    let captured = plotweb_server::checkpoint::record(
        app.state(),
        &victim,
        plotweb_server::checkpoint::Trigger::Quiet,
    )
    .await;
    assert!(captured.is_err(), "the capture fails: {captured:?}");
    let after = plotweb_server::checkpoint::list(app.state(), &victim).await;
    assert_eq!(after.len(), before, "no checkpoint was recorded");
    let latest = plotweb_server::checkpoint::load_snapshot(app.state(), &victim, &after[0])
        .await
        .expect("the baseline snapshot");
    for ch in &latest.chapters {
        let text = plotweb_server::checkpoint::chapter_content(app.state(), &victim, ch)
            .await
            .unwrap_or_default();
        assert!(text.contains(SECRET), "the newest checkpoint still holds the text: {text:?}");
    }

    let uri = format!("/api/books/{victim}/sync/{doc}");
    let (status, _) = app.get_bytes(&uri).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "sync GET");
    let (status, _) = app.post_bytes(&uri, &empty_state_vector()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "sync exchange");
    let (status, _) = app.post_bytes(&format!("{uri}/update"), &body_update()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "sync update");

    let r = app
        .put(
            &format!("/api/books/{victim}/chapters/{chapter}"),
            &json!({ "content": doc_json("written over an unknown owner") }),
        )
        .await;
    assert_ne!(r.json["canonical"], json!(true), "nothing was written: {}", r.json);
    assert!(stored_text(&app, &doc).contains(SECRET), "the text is intact");
    assert!(owners::owner(app.crdt_dir(), &doc).is_err(), "nothing rewrote the record");

    // The boot backfill repairs it: only the victim's book names the chapter.
    let summary = owners::backfill(app.state()).await;
    assert_eq!(summary.repaired, 1, "{summary:?}");
    assert_eq!(summary.errors, 0, "{summary:?}");
    assert_eq!(owners::owner(app.crdt_dir(), &doc).unwrap().as_deref(), Some(victim.as_str()));
    let r = app.get(&format!("/api/books/{victim}/chapters/{chapter}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json["content"].as_str().unwrap().contains(SECRET), "{}", r.json);
}

/// When two books name a body whose owner record cannot be read, the backfill cannot
/// tell whose it is: it leaves the record alone and counts an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backfill_leaves_an_unreadable_record_two_books_name() {
    let (app, _victim, attacker, chapter) = victim_and_attacker(false).await;
    let doc = format!("chapter:{chapter}");
    common::edit_structure_as_device(&app, &attacker, |s| {
        s.chapters.push((chapter.clone(), "Stolen".into()));
        Ok::<_, ()>(Vec::new())
    });
    corrupt_owner_record(&app, &doc);

    let summary = owners::backfill(app.state()).await;
    assert_eq!(summary.repaired, 0, "{summary:?}");
    assert_eq!(summary.errors, 1, "counted once, not once per naming book: {summary:?}");
    assert!(owners::owner(app.crdt_dir(), &doc).is_err(), "left as it was");
    assert!(stored_text(&app, &doc).contains(SECRET), "the text is intact");
}
