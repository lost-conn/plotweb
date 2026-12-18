//! Phase P, P7a: the binder switch (`PLOTWEB_BINDER_BOOKS`), per book here (`off,<ids>`;
//! what the unset, empty and listed values do is `tests/switches_boot.rs`, P7d).
//!
//! A switched book (named, project-backed, covered by a pre-binder backup) requires
//! client schema 4 (`BINDER_SCHEMA`, P7c; 3 before) and reads `Book::binder = true`.
//! Also `GET /api/books/{id}/word-counts`.

mod common;

use axum::http::StatusCode;
use common::{edit_project, paragraph_doc, write_body, TestApp, SCHEMA_2_CLIENT};
use plotweb_common::tree::{Kind, NodeId, NodeRecord};
use serde_json::{json, Value};

const SCHEMA_3_CLIENT: &str = "schema=3; version=test; platform=test; device=test-device";
/// A P7c build: the binder (`BINDER_SCHEMA`).
const SCHEMA_4_CLIENT: &str = "schema=4; version=test; platform=test; device=test-device";

/// Two project-backed books, nothing named for the binder yet.
async fn two_books() -> (TestApp, String, String) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let a = app.create_book("Alpha").await;
    let b = app.create_book("Beta").await;
    app.create_chapter(&a, "One").await;
    app.create_chapter(&b, "One").await;
    app.flag_projects("*");
    app.boot_projects().await;
    (app, a, b)
}

fn binder_dirs(app: &TestApp) -> Vec<String> {
    let mut dirs: Vec<String> = std::fs::read_dir(app.backup_root())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(plotweb_server::binder::backup::PREFIX))
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

async fn heads_status(app: &mut TestApp, book: &str) -> (StatusCode, Value) {
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    (r.status, r.json)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_named_changes_nothing() {
    let (mut app, a, _) = two_books().await;
    let coverage = app.flag_binder("");
    assert!(coverage.backups.is_empty() && coverage.failed.is_none());
    assert!(binder_dirs(&app).is_empty(), "nothing named, nothing taken");
    assert!(!app.backup_root().join(plotweb_server::binder::backup::MARKER_FILE).exists());
    let book = app.get(&format!("/api/books/{a}")).await.json;
    assert!(book.get("binder").is_none(), "absent on the wire: {book}");
    assert_eq!(heads_status(&mut app, &a).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pre_binder_backup_is_taken_once_and_covers_the_switched_books() {
    let (mut app, a, b) = two_books().await;
    let coverage = app.flag_binder(&a);
    assert_eq!(coverage.backups.len(), 1, "{coverage:?}");
    assert_eq!(coverage.backups[0].covers, [a.clone()]);
    let dirs = binder_dirs(&app);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let marker = app.backup_root().join(plotweb_server::binder::backup::MARKER_FILE);
    assert!(marker.exists(), "the marker records it");
    // It is a full backup: the canonical store's documents are in it.
    let copied = app.backup_root().join(&dirs[0]);
    assert!(std::fs::read_dir(&copied).unwrap().count() > 0);
    // The pre-projects marker is a different file, untouched by this one.
    assert_ne!(plotweb_server::binder::backup::MARKER_FILE, plotweb_server::projects::backup::MARKER_FILE);

    // Named again (a restart): covered, nothing taken.
    let again = app.flag_binder(&a);
    assert_eq!(again.backups.len(), 1);
    assert_eq!(binder_dirs(&app).len(), 1, "taken once");
    assert!(app.state().is_binder_book(&a) && !app.state().is_binder_book(&b));

    // Widened to every book: B is not covered, so one more backup, covering "*".
    let wide = app.flag_binder("*");
    assert_eq!(wide.backups.len(), 2);
    assert_eq!(wide.backups[1].covers, ["*"]);
    assert_eq!(binder_dirs(&app).len(), 2);
    assert!(app.state().is_binder_book(&b));
    app.flag_binder("*");
    assert_eq!(binder_dirs(&app).len(), 2, "and no more after that");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_book_requires_schema_4_and_no_other_book_does() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&a);

    // Sync: 426 asking for 4 on the switched book; the other book still takes schema 2.
    let (status, json) = heads_status(&mut app, &a).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!(json["error"], "upgrade_required");
    assert_eq!(json["required_schema"], 4);
    assert_eq!(heads_status(&mut app, &b).await.0, StatusCode::OK);

    // REST: a write is held the same way; reads are never gated.
    let r = app.post(&format!("/api/books/{a}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::UPGRADE_REQUIRED, "{}", r.json);
    assert_eq!(r.json["required_schema"], 4);
    assert_eq!(app.get(&format!("/api/books/{a}/chapters")).await.status, StatusCode::OK);
    let r = app.post(&format!("/api/books/{b}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    // A P7b build (schema 3) writes natively but has no binder: held too, on sync and
    // REST writes, while the other book serves it.
    app.set_client(Some(SCHEMA_3_CLIENT));
    let (status, json) = heads_status(&mut app, &a).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!((json["required_schema"].clone(), json["client_schema"].clone()), (json!(4), json!(3)));
    let r = app.post(&format!("/api/books/{a}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::UPGRADE_REQUIRED, "{}", r.json);
    assert_eq!(heads_status(&mut app, &b).await.0, StatusCode::OK);

    // A schema-4 client is served.
    app.set_client(Some(SCHEMA_4_CLIENT));
    assert_eq!(heads_status(&mut app, &a).await.0, StatusCode::OK);
    let r = app.post(&format!("/api/books/{a}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    // The book says so; the other one carries no field at all.
    assert_eq!(app.get(&format!("/api/books/{a}")).await.json["binder"], json!(true));
    assert!(app.get(&format!("/api/books/{b}")).await.json.get("binder").is_none());
    let listed = app.get("/api/books").await.json;
    let binder_of = |id: &str| listed.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap().get("binder").cloned();
    assert_eq!(binder_of(&a), Some(json!(true)));
    assert_eq!(binder_of(&b), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_book_stays_off_until_a_backup_covers_it_and_it_is_a_project() {
    let (mut app, a, _) = two_books().await;
    // Named, no backup yet, and no runtime one possible either (a failed pass).
    app.flag_binder_without_backup(&a);
    app.state().binder.set_coverage(plotweb_server::projects::backup::Coverage {
        failed: Some("test: the disk is full".into()),
        ..Default::default()
    });
    assert!(!app.state().is_binder_book(&a));
    assert_eq!(heads_status(&mut app, &a).await.0, StatusCode::OK, "schema 2 is still enough");
    assert!(app.get(&format!("/api/books/{a}")).await.json.get("binder").is_none());
    assert!(binder_dirs(&app).is_empty());

    // Named and covered, but not project-backed (unflagged: folded back to `book:`).
    let (mut app, a, _) = two_books().await;
    app.flag_binder(&a);
    app.flag_projects("");
    assert!(!app.state().is_binder_book(&a));
    assert_eq!(heads_status(&mut app, &a).await.0, StatusCode::OK);
}

/// A book named later at runtime (the `@file`, testing only) gets a canonical-store
/// backup before its project lock is taken, then its binder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_named_at_runtime_is_backed_up_first() {
    let (mut app, a, _) = two_books().await;
    app.flag_binder_without_backup(&a);
    assert!(!app.state().is_binder_book(&a));
    // Any read of the book decides its structure, taking the backup first.
    assert_eq!(app.get(&format!("/api/books/{a}/chapters")).await.status, StatusCode::OK);
    assert_eq!(binder_dirs(&app).len(), 1);
    assert!(app.state().is_binder_book(&a));
    assert_eq!(app.get(&format!("/api/books/{a}")).await.json["binder"], json!(true));
}

/// Decision Q5: a note edit counts as an edit on the card of every book (P7d), with its
/// binder on, without it, or served from `book:`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_edit_counts_as_an_edit_on_every_book() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&a);
    app.set_client(Some(SCHEMA_4_CLIENT));
    let mut notes = Vec::new();
    for book in [&a, &b] {
        let r = app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "A note" })).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
        notes.push((book.clone(), r.json["id"].as_str().unwrap().to_string()));
    }
    for rolled_back in [false, true] {
        if rolled_back {
            app.flag_binder("");
            app.flag_projects("");
        }
        for (book, note) in &notes {
            let before = edited(&mut app, book).await;
            // Clocks are to the second.
            std::thread::sleep(std::time::Duration::from_millis(1100));
            write_body(&app, book, &format!("note:{note}"), &paragraph_doc(&format!("Words, {rolled_back}.")));
            let after = edited(&mut app, book).await;
            assert!(after > before, "rolled back: {rolled_back}: {before} -> {after}");
        }
    }
}

async fn edited(app: &mut TestApp, id: &str) -> String {
    app.get(&format!("/api/books/{id}")).await.json["updated_at"].as_str().unwrap().to_string()
}

// ── Word counts ──────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn word_counts_name_every_body_the_book_names_and_only_its_own() {
    let (mut app, a, b) = two_books().await;
    let chapter = app.get(&format!("/api/books/{a}/chapters")).await.json[0]["id"].as_str().unwrap().to_string();
    let r = app
        .put(&format!("/api/books/{a}/chapters/{chapter}"), &json!({ "content": paragraph_doc("one two three") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    edit_project(&app, &a, |p| {
        let mut scene = NodeRecord::new(NodeId::new("s1"), Kind::Node);
        scene.title = "Scene".into();
        scene.body = Some("node:s1".into());
        p.create_at(scene, &NodeId::new(chapter.as_str()), 0).unwrap();
        let mut gone = NodeRecord::new(NodeId::new("gone"), Kind::Node);
        gone.title = "Gone".into();
        gone.body = Some("node:gone".into());
        p.create_at(gone, &NodeId::notes_root(), 0).unwrap();
        p.delete_subtree(&NodeId::new("gone")).unwrap();
        // A body another book owns, named here by a hostile or confused device.
        let mut stolen = NodeRecord::new(NodeId::new("stolen"), Kind::Node);
        stolen.title = "Stolen".into();
        stolen.body = Some("node:stolen".into());
        p.create_at(stolen, &NodeId::notes_root(), 0).unwrap();
    });
    write_body(&app, &a, "node:s1", &paragraph_doc("four five"));
    write_body(&app, &a, "node:gone", &paragraph_doc("six"));
    write_body(&app, &b, "node:stolen", &paragraph_doc("seven eight nine ten"));

    let r = app.get(&format!("/api/books/{a}/word-counts")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[format!("chapter:{chapter}")], 3, "{}", r.json);
    assert_eq!(r.json["node:s1"], 2, "{}", r.json);
    assert_eq!(r.json["node:gone"], 1, "trashed bodies too: {}", r.json);
    assert!(r.json.get("node:stolen").is_none(), "another book's body: {}", r.json);

    // Not the caller's book: 404.
    app.logout_local();
    app.register("intruder", "password123").await;
    assert_eq!(app.get(&format!("/api/books/{a}/word-counts")).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn word_counts_on_a_book_served_from_its_book_document() {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Plain").await;
    let chapter = app.create_chapter(&book, "One").await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{chapter}"), &json!({ "content": paragraph_doc("a b c d") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/word-counts")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[format!("chapter:{chapter}")], 4, "{}", r.json);
}

/// A `*` pre-binder backup covers the books it holds, not books created after it: a
/// new book gets a backup of its own (taken before its project lock, on first touch)
/// before its binder is on, and it holds that book's documents only (P7d).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_created_after_an_all_books_backup_gets_its_own() {
    let (mut app, a, b) = two_books().await;
    let coverage = app.flag_binder("*");
    assert_eq!(coverage.backups.len(), 1);
    let held = coverage.backups[0].books.clone().expect("a * pre-binder backup lists its books");
    assert!(held.contains(&a) && held.contains(&b), "{held:?}");
    assert_eq!(binder_dirs(&app).len(), 1);

    app.set_client(Some(SCHEMA_4_CLIENT));
    let c = app.create_book("Gamma").await;
    assert!(!held.contains(&c));
    // Created, ensured (its project made), and covered by a runtime backup first.
    assert_eq!(binder_dirs(&app).len(), 2, "its own backup");
    let latest = app.state().binder.coverage().backups.last().cloned().unwrap();
    assert_eq!(latest.covers, [c.clone()]);
    assert_eq!(latest.books.as_deref(), Some(&[c.clone()][..]));
    assert_eq!(latest.scope, "book");
    assert!(app.state().is_binder_book(&c));
    assert_eq!(app.get(&format!("/api/books/{c}")).await.json["binder"], json!(true));

    // The pre-projects marker keeps P4's meaning: `*` there lists no books.
    let projects = plotweb_server::projects::backup::read(app.backup_root());
    assert!(projects.backups.iter().all(|m| m.books.is_none()));
}

/// What a one-book backup holds: everything the book is made of, and nothing of another's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_book_backup_holds_that_book_whole_and_nothing_else() {
    let (mut app, a, b) = two_books().await;
    let chapter = app.get(&format!("/api/books/{a}/chapters")).await.json[0]["id"].as_str().unwrap().to_string();
    let r = app
        .put(&format!("/api/books/{a}/chapters/{chapter}"), &json!({ "content": paragraph_doc("one two three") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    nest(&app, &a);
    write_body(&app, &a, &format!("node:scene-{a}"), &paragraph_doc("Scene words."));
    edit_project(&app, &a, |p| {
        // A body another book owns, named here by a hostile or confused device.
        let mut stolen = NodeRecord::new(NodeId::new("stolen"), Kind::Node);
        stolen.title = "Stolen".into();
        stolen.body = Some("node:stolen".into());
        p.create_at(stolen, &NodeId::notes_root(), 0).unwrap();
    });
    write_body(&app, &b, "node:stolen", &paragraph_doc("not A's"));
    plotweb_server::checkpoint::boot_pass(app.state()).await;
    assert!(app.crdt_dir().join("_history").join(&a).is_dir(), "it has a version to copy");

    app.flag_binder_without_backup(&a);
    assert_eq!(app.get(&format!("/api/books/{a}/chapters")).await.status, StatusCode::OK);
    let dir = app.state().binder.coverage().backups[0].dir.clone();
    let copy = std::path::Path::new(&dir).join("crdt");
    let held = |doc: &str| plotweb_server::sync::canonical_snapshot(&copy, doc).unwrap();
    for doc in [format!("book:{a}"), format!("project:{a}"), format!("chapter:{chapter}"), format!("node:scene-{a}")] {
        assert_eq!(held(&doc), plotweb_server::sync::canonical_snapshot(app.crdt_dir(), &doc).unwrap(), "{doc}");
        assert!(held(&doc).is_some(), "{doc}");
    }
    let keys = plotweb_server::sync::store_list(&copy, "").unwrap();
    assert!(keys.iter().any(|k| k == &format!("_owners/chapter:{chapter}")), "{keys:?}");
    assert!(keys.iter().any(|k| k.starts_with(&format!("_projects/{a}/"))), "{keys:?}");
    assert!(copy.join("_history").join(&a).is_dir());
    assert!(!keys.iter().any(|k| k.contains(&b) || k.contains("stolen")), "only A's: {keys:?}");
}

/// P7d review: a boot backup that failed left every uncovered book read-only until a
/// restart. It is tried again by the books' own requests, and not by each of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_that_failed_at_boot_is_tried_again_at_most_once_a_minute() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder_without_backup(&format!("{a},{b}"));
    let failed = app.take_binder_backup(u64::MAX);
    assert!(failed.failed.is_some(), "{failed:?}");
    // There is room again, but the minute is not over: no request takes one.
    app.state().binder.set_reserve(0);
    for book in [&a, &b, &a] {
        let r = app.get(&format!("/api/books/{book}")).await;
        assert_eq!(r.status, StatusCode::OK, "still served");
        assert!(r.json.get("binder").is_none(), "no backup, no binder: {}", r.json);
    }
    assert!(binder_dirs(&app).is_empty(), "{:?}", binder_dirs(&app));

    // The minute is over, the disk still full: nothing is switched without a backup.
    app.state().binder.set_retry_every(std::time::Duration::ZERO);
    app.state().binder.set_reserve(u64::MAX);
    assert!(app.get(&format!("/api/books/{a}")).await.json.get("binder").is_none());
    assert!(!app.state().is_binder_book(&a));
    assert!(binder_dirs(&app).is_empty(), "refused before anything was copied");
    // That attempt failed too: the next waits its minute, whichever book asks.
    app.state().binder.set_retry_every(plotweb_server::projects::backup::RETRY_EVERY);
    app.state().binder.set_reserve(0);
    assert!(app.get(&format!("/api/books/{b}")).await.json.get("binder").is_none());
    assert!(binder_dirs(&app).is_empty());

    // Then it succeeds: each book gets its own copy, and its binder, with no restart.
    app.state().binder.set_retry_every(std::time::Duration::ZERO);
    assert_eq!(app.get(&format!("/api/books/{a}")).await.json["binder"], json!(true));
    assert!(app.state().binder.coverage().failed.is_none());
    app.state().binder.set_retry_every(plotweb_server::projects::backup::RETRY_EVERY);
    assert_eq!(app.get(&format!("/api/books/{b}")).await.json["binder"], json!(true), "no failure to wait for");
    let coverage = app.state().binder.coverage();
    assert_eq!(coverage.backups.iter().map(|m| (m.scope.as_str(), m.covers.clone())).collect::<Vec<_>>(), [
        ("book", vec![a.clone()]),
        ("book", vec![b.clone()]),
    ]);
    assert_eq!(binder_dirs(&app).len(), 2);
}

/// A copy that fails half way is taken away, and covers nothing.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_fails_half_way_leaves_nothing_behind() {
    use std::os::unix::fs::PermissionsExt;
    let (mut app, a, _) = two_books().await;
    let history = app.crdt_dir().join("_history").join(&a);
    std::fs::create_dir_all(&history).unwrap();
    let blocked = history.join("unreadable");
    std::fs::write(&blocked, "x").unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&blocked).is_ok() {
        return; // Running as root: nothing is unreadable.
    }
    app.flag_binder_without_backup(&a);
    assert!(app.get(&format!("/api/books/{a}")).await.json.get("binder").is_none());
    assert!(app.state().binder.coverage().failed.is_some());
    assert!(binder_dirs(&app).is_empty(), "{:?}", binder_dirs(&app));
    assert!(!app.backup_root().join(plotweb_server::binder::backup::MARKER_FILE).exists());

    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
    app.state().binder.set_retry_every(std::time::Duration::ZERO);
    assert_eq!(app.get(&format!("/api/books/{a}")).await.json["binder"], json!(true));
}

/// The chapter editor opens any node with a role, wherever it sits, so `GET
/// …/chapters/{id}` reads a nested scene (and a scene cut to the notes) by its body: on a
/// book with the binder (P7c), and since P7d on one without it, which opens read-only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_serves_a_nested_node_to_the_chapter_editor() {
    let (mut app, a, b) = two_books().await;
    for book in [&a, &b] {
        let one = app.get(&format!("/api/books/{book}/chapters")).await.json[0]["id"].as_str().unwrap().to_string();
        let one_id = NodeId::new(one.as_str());
        edit_project(&app, book, |p| {
            let mut r = NodeRecord::new(NodeId::new("s1"), Kind::Node);
            r.title = "A scene".into();
            r.body = Some(format!("node:s1-{book}"));
            p.create_at(r, &one_id, 0).unwrap();
        });
        write_body(&app, book, &format!("node:s1-{book}"), &paragraph_doc("Scene words."));
    }
    app.flag_binder(&a);
    app.set_client(Some(SCHEMA_4_CLIENT));

    for book in [&a, &b] {
        let r = app.get(&format!("/api/books/{book}/chapters/s1")).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        assert_eq!(r.json["title"], json!("A scene"));
        assert_eq!(r.json["word_count"], json!(2));
        assert!(r.json["content"].as_str().unwrap().contains("Scene words."));
    }

    // A manuscript root or an unknown id is not a chapter.
    let root = app.get(&format!("/api/books/{a}")).await.json["manuscripts"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(app.get(&format!("/api/books/{a}/chapters/{root}")).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.get(&format!("/api/books/{a}/chapters/nope")).await.status, StatusCode::NOT_FOUND);
}

/// P7c: `/sections` is the manuscript's included sections in reading order, nested ones
/// included, excluded ones not; a flat book reads exactly as its chapter list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sections_are_the_included_sections_in_reading_order() {
    let (mut app, a, b) = two_books().await;
    let flat_chapters = app.get(&format!("/api/books/{b}/chapters")).await.json;
    let flat_sections = app.get(&format!("/api/books/{b}/sections")).await;
    assert_eq!(flat_sections.status, StatusCode::OK);
    let ids = |v: &Value| v.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&flat_sections.json), ids(&flat_chapters));

    let one = app.get(&format!("/api/books/{a}/chapters")).await.json[0]["id"].as_str().unwrap().to_string();
    let two = app.create_chapter(&a, "Two").await;
    let one_id = NodeId::new(one.as_str());
    let two_id = NodeId::new(two.as_str());
    edit_project(&app, &a, |p| {
        let mut s = NodeRecord::new(NodeId::new("s1"), Kind::Node);
        s.title = "A scene".into();
        s.body = Some("node:s1".into());
        p.create_at(s, &one_id, 0).unwrap();
        let mut x = NodeRecord::new(NodeId::new("x1"), Kind::Node);
        x.title = "Aside".into();
        x.body = Some("node:x1".into());
        x.excluded = true;
        p.create_at(x, &one_id, 1).unwrap();
        p.set_fields(&two_id, |r| r.excluded = true).unwrap();
    });
    write_body(&app, &a, "node:s1", &paragraph_doc("Hidden words here."));
    let r = app.get(&format!("/api/books/{a}/sections")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json), vec![one.clone(), "s1".to_string()]);
    assert!(r.json[1]["content"].as_str().unwrap().contains("Hidden words here."));
    // Another user's book is not found.
    app.logout_local();
    app.register("other", "password123").await;
    assert_eq!(app.get(&format!("/api/books/{a}/sections")).await.status, StatusCode::NOT_FOUND);
}

// ── The guard: not flat stays on (§3.2) ─────────────────────────────────────

/// Nest a scene under `book`'s first chapter, as the binder would: the project is no
/// longer flat.
fn nest(app: &TestApp, book: &str) {
    edit_project(app, book, |p| {
        let chapter = p.tree().children(p.tree().manuscripts()[0].as_str())[0].clone();
        let mut scene = NodeRecord::new(NodeId::new(format!("scene-{book}").as_str()), Kind::Node);
        scene.title = "Scene".into();
        scene.body = Some(format!("node:scene-{book}"));
        p.create_at(scene, &chapter, 0).unwrap();
    });
}

/// Make `book`'s project unreadable: garbage in its live snapshot.
fn corrupt_project(app: &TestApp, book: &str) {
    put_live_snapshot(app, book, b"not an automerge document");
    assert!(plotweb_server::projects::load_blocking(app.crdt_dir(), book).is_err(), "unreadable now");
}

/// Write `bytes` over `book`'s live project snapshot behind the server's back (no
/// manifest write, so nothing the server counts).
fn put_live_snapshot(app: &TestApp, book: &str, bytes: &[u8]) {
    let doc = plotweb_server::projects::doc_id(book);
    let manifest = plotweb_server::sync::store_get(app.crdt_dir(), &format!("{doc}/manifest")).unwrap().unwrap();
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    let key = match manifest["generation"].as_str() {
        Some(generation) => format!("{doc}/{generation}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, bytes).unwrap();
}

async fn held_for(app: &mut TestApp, book: &str) -> bool {
    app.set_client(Some(SCHEMA_3_CLIENT));
    let held = heads_status(app, book).await.0 == StatusCode::UPGRADE_REQUIRED;
    let flagged = app.get(&format!("/api/books/{book}")).await.json.get("binder") == Some(&json!(true));
    assert_eq!(held, flagged, "the gate and Book.binder agree");
    held
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_book_stays_a_binder_book_when_it_is_dropped_from_the_list() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&format!("{a},{b}"));
    assert!(app.state().is_binder_book(&a) && app.state().is_binder_book(&b));
    nest(&app, &a);
    // Both dropped from the list (an `@file` re-read or a restart with the variable
    // emptied): the nested one stays on, the flat one goes off.
    app.flag_binder_without_backup("");
    assert!(app.state().is_binder_book(&a), "not flat: stays on");
    assert!(!app.state().is_binder_book(&b), "flat: off as asked");
    assert!(held_for(&mut app, &a).await, "a P7b build is still held");
    assert!(!held_for(&mut app, &b).await);
    // Flat again (the scene deleted; the trash is not part of the old panes' view): the
    // switch decides again.
    edit_project(&app, &a, |p| {
        let id = NodeId::new(format!("scene-{a}").as_str());
        p.delete_subtree(&id).unwrap();
    });
    assert!(!app.state().is_binder_book(&a), "flat again: off");
}

/// P7d: the projects flag is the rollback, and `book:` can show a nested book only in
/// part, so a book switched on and nested stays project-backed (and keeps its binder)
/// whatever the flag says. Made flat again, it is rolled back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_book_is_not_rolled_back_by_the_projects_flag() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder("*");
    assert!(app.state().is_binder_book(&a) && app.state().is_binder_book(&b));
    nest(&app, &a);
    app.flag_projects("");
    let boot = app.boot_projects().await;
    assert_eq!((boot.fold_partial, boot.errors), (0, 0), "{boot:?}");
    assert!(app.state().is_binder_book(&a), "not flat: still a project, still the binder");
    assert!(!app.state().is_project_book(&b) && !app.state().is_binder_book(&b), "flat: rolled back");
    app.set_client(Some(SCHEMA_4_CLIENT));
    let sections = app.get(&format!("/api/books/{a}/sections")).await.json;
    assert_eq!(sections.as_array().unwrap().len(), 2, "the scene is still served: {sections}");

    edit_project(&app, &a, |p| {
        p.delete_subtree(&NodeId::new(format!("scene-{a}").as_str())).unwrap();
    });
    assert!(!app.state().is_project_book(&a), "flat again: rolled back as asked");
    assert_eq!(app.get(&format!("/api/books/{a}/chapters")).await.status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_book_stays_on_when_its_backup_is_lost_or_a_later_one_fails() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&format!("{a},{b}"));
    // Both switched on (and so recorded) before anything is nested, as the binder is the
    // only client that nests.
    assert!(app.state().is_binder_book(&a) && app.state().is_binder_book(&b));
    nest(&app, &a);
    // The marker is lost and the backup that would replace it fails.
    app.state().binder.set_coverage(plotweb_server::projects::backup::Coverage {
        failed: Some("test: the disk is full".into()),
        ..Default::default()
    });
    assert!(app.state().is_binder_book(&a), "named, uncovered, not flat: stays on");
    assert!(!app.state().is_binder_book(&b), "named, uncovered, flat: off");
    assert!(held_for(&mut app, &a).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_survives_a_restart_and_keeps_a_nested_book_on_with_nothing_naming_or_covering_it() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&format!("{a},{b}"));
    assert!(app.state().is_binder_book(&a) && app.state().is_binder_book(&b));
    let record = plotweb_server::sync::store_get(app.crdt_dir(), &plotweb_server::binder::record_key(&a))
        .unwrap()
        .expect("switching a book on records it");
    let record: Value = serde_json::from_slice(&record).unwrap();
    assert!(record["since"].is_string() && record["how"].is_string(), "{record}");
    nest(&app, &a);
    // A restart with the list emptied and the marker gone: only the record in the store
    // says the book ever had a binder.
    app.flag_binder_without_backup("");
    app.state().binder.set_coverage(Default::default());
    app.state().binder.restart();
    assert!(app.state().is_binder_book(&a), "recorded and not flat: on, before any scan");
    plotweb_server::binder::log_boot(app.state()).await;
    assert!(app.state().is_binder_book(&a), "and after the boot scan");
    assert!(!app.state().is_binder_book(&b), "recorded but flat: off");
    assert!(held_for(&mut app, &a).await);
    assert!(!held_for(&mut app, &b).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_never_switched_on_is_never_held_however_it_is_nested() {
    // The reviewer's case: a book nobody named, nested by a direct project edit (an
    // unreadable loc, a recovered chapter, an MCP or adapter edit would do the same).
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&a);
    nest(&app, &b);
    plotweb_server::binder::log_boot(app.state()).await;
    assert!(!app.state().is_binder_book(&b), "never switched on: off");
    assert!(
        plotweb_server::sync::store_get(app.crdt_dir(), &plotweb_server::binder::record_key(&b))
            .unwrap()
            .is_none(),
        "and never recorded"
    );
    assert!(!held_for(&mut app, &b).await, "a P7b build is not held for it");
    // The same after a restart.
    app.state().binder.restart();
    plotweb_server::binder::log_boot(app.state()).await;
    assert!(!app.state().is_binder_book(&b));
    assert!(app.state().is_binder_book(&a), "the named book is on");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_project_keeps_the_last_decision_and_without_one_only_the_record_decides() {
    let (mut app, a, b) = two_books().await;
    app.flag_binder(&format!("{a},{b}"));
    assert!(app.state().is_binder_book(&a) && app.state().is_binder_book(&b));
    nest(&app, &a);
    app.flag_binder_without_backup("");
    assert!(app.state().is_binder_book(&a) && !app.state().is_binder_book(&b));
    // Both projects become unreadable (a corrupt snapshot) and are written once more,
    // so the cached decisions are stale and must be read again.
    for book in [&a, &b] {
        let doc = plotweb_server::projects::doc_id(book);
        let before = plotweb_server::sync::project_writes(&doc);
        edit_project(&app, book, |_| {});
        assert!(plotweb_server::sync::project_writes(&doc) > before, "a save counts");
        corrupt_project(&app, book);
    }
    assert!(app.state().is_binder_book(&a), "unreadable: the last decision (not flat) stands");
    assert!(!app.state().is_binder_book(&b), "unreadable: the last decision (flat) stands");
    // A new process with no decision yet: the record alone decides, and both books
    // have one (b was switched on before), so both are on; a book with no record never.
    app.state().binder.restart();
    assert!(app.state().is_binder_book(&a), "recorded, unreadable, nothing decided: on");
    assert!(app.state().is_binder_book(&b), "recorded, unreadable, nothing decided: on");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decided_book_is_not_read_again_until_its_project_is_written() {
    let (mut app, a, _b) = two_books().await;
    app.flag_binder(&a);
    assert!(app.state().is_binder_book(&a));
    let (mut flat, _) = plotweb_server::projects::load_blocking(app.crdt_dir(), &a).unwrap().unwrap();
    nest(&app, &a);
    app.flag_binder_without_backup("");
    assert!(app.state().is_binder_book(&a), "held: not flat");
    // The flat project put back behind the server's back: the decision is cached by the
    // server's own writes, so it is not read again...
    put_live_snapshot(&app, &a, &flat.save());
    for _ in 0..3 {
        assert!(app.state().is_binder_book(&a), "no project write: the cached decision");
    }
    // ...until the project is written through the server's paths.
    edit_project(&app, &a, |_| {});
    assert!(!app.state().is_binder_book(&a), "written: read again, flat, off");
}

/// P8b raised the client's schema to 5 (`CARD_SCHEMA`, the scene card) and required
/// nothing new: a P7 build (schema 4) still syncs and writes a binder book. Its card
/// keys are left alone by its writes (`plotweb-crdt`'s card tests), so it is only
/// listed as needing an update in Devices.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_p7_build_still_syncs_a_binder_book_after_the_card() {
    use plotweb_common::client::{BINDER_SCHEMA, CARD_SCHEMA, CLIENT_SCHEMA, MANUSCRIPTS_SCHEMA};
    assert_eq!((BINDER_SCHEMA, CARD_SCHEMA, MANUSCRIPTS_SCHEMA, CLIENT_SCHEMA), (4, 5, 6, 6));
    assert_eq!(plotweb_server::binder::REQUIRED_SCHEMA, BINDER_SCHEMA, "the card requires nothing new");

    let (mut app, a, _) = two_books().await;
    app.flag_binder(&a);
    app.set_client(Some(SCHEMA_4_CLIENT));
    assert_eq!(heads_status(&mut app, &a).await.0, StatusCode::OK);
    let r = app.post(&format!("/api/books/{a}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    let devices = app.get("/api/devices").await.json;
    assert_eq!(devices["current_schema"], CLIENT_SCHEMA);
    let mine = devices["devices"].as_array().unwrap().iter().find(|d| d["this_device"] == true).expect("this device is listed");
    assert_eq!(mine["schema"], 4);
    assert_eq!(mine["needs_update"], true, "a P7 build is below the current schema");
}
