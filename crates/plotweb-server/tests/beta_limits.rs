//! A beta link that reads up to a chosen chapter or scene
//! (`plotweb_server::beta_limits`): every state of the limit, through every route a reader
//! has.

use crate::common;

use axum::http::StatusCode;
use common::{TestApp, edit_project, node, paragraph_doc, salt_road, write_body};
use plotweb_common::tree::NodeId;
use plotweb_crdt::project::{Project, binder, native};
use plotweb_server::beta_limits;
use serde_json::{Value, json};

/// Tidewater, with a scene and a chapter more: t1 (s1, s2), t2, (t3), t4.
async fn tidewater() -> (TestApp, String) {
    let (app, book, _) = salt_road().await;
    edit_project(&app, &book, |p| {
        p.create_at(node("s2", "Gulls", Some("node:s2")), &NodeId::new("t1"), 1).unwrap();
        p.create_at(node("t4", "Ebb", Some("chapter:t4")), &NodeId::new("ms2"), 3).unwrap();
    });
    write_body(&app, &book, "node:s2", &paragraph_doc("Gulls at noon."));
    write_body(&app, &book, "chapter:t4", &paragraph_doc("The water goes."));
    (app, book)
}

struct Link {
    id: String,
    token: String,
}

fn list(book: &str) -> String {
    format!("/api/books/{book}/beta-links")
}

async fn link(app: &mut TestApp, book: &str, mut body: Value) -> Link {
    body["reader_name"] = json!("Wren");
    body["manuscript_id"] = json!("ms2");
    let r = app.post(&list(book), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    Link { id: r.json["id"].as_str().unwrap().into(), token: r.json["token"].as_str().unwrap().into() }
}

async fn put(app: &mut TestApp, book: &str, link: &Link, body: Value) -> StatusCode {
    app.put(&format!("{}/{}", list(book), link.id), &body).await.status
}

/// (`max_chapter_index`, `limit`) as the author's list has them.
async fn listed(app: &mut TestApp, book: &str, link: &Link) -> (Value, Value) {
    let all = app.get(&list(book)).await.json;
    let l = all.as_array().unwrap().iter().find(|l| l["id"] == json!(link.id)).expect("listed").clone();
    (l["max_chapter_index"].clone(), l["limit"].clone())
}

const ALL: [&str; 7] = ["t1", "s1", "s2", "t2", "t3", "t4", "new"];

/// What the reader can read, the same by every route.
async fn reads(app: &mut TestApp, link: &Link) -> String {
    let at = |path: &str| format!("/api/beta/{}{path}", link.token);
    let view = app.get(&at("")).await;
    assert_eq!(view.status, StatusCode::OK, "{}", view.json);
    let ids: Vec<String> =
        view.json["chapters"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().into()).collect();
    if let Some(pages) = view.json["pages"].as_array() {
        let on: Vec<Value> = pages.iter().flat_map(|p| p["sections"].as_array().unwrap().clone()).collect();
        assert_eq!(json!(on), json!(ids), "the pages");
    }
    for id in ALL {
        let open = ids.iter().any(|i| i == id);
        let ok = |s: StatusCode| s.is_success();
        assert_eq!(ok(app.get(&at(&format!("/chapters/{id}"))).await.status), open, "chapter {id}");
        assert_eq!(ok(app.get(&at(&format!("/pages/{id}"))).await.status), open, "page {id}");
        let place = json!({ "chapter_id": id, "page": 0, "label": id });
        assert_eq!(ok(app.put(&at("/progress"), &place).await.status), open, "progress {id}");
        assert_eq!(ok(app.post(&at("/bookmarks"), &place).await.status), open, "bookmark {id}");
        let said = json!({ "chapter_id": id, "selected_text": "x", "context_block": "x", "comment": "hm" });
        assert_eq!(ok(app.post(&at("/feedback"), &said).await.status), open, "feedback {id}");
    }
    // Bookmarks from when it read more are not listed.
    for bookmarks in [app.get(&at("/bookmarks")).await.json, view.json["bookmarks"].clone()] {
        for b in bookmarks.as_array().unwrap() {
            assert!(ids.iter().any(|i| json!(i) == b["chapter_id"]), "{b}");
        }
    }
    ids.join(" ")
}

/// What a server from before chosen limits shows: the count alone.
async fn an_older_server_reads(app: &mut TestApp, link: &Link) -> String {
    let rows = "UPDATE beta_link_limits SET link_id = ? WHERE link_id = ?";
    let hidden = format!("{}-hidden", link.id);
    let swap = async |app: &TestApp, to: &str, from: &str| {
        sqlx::query(rows).bind(to).bind(from).execute(&app.state().db).await.unwrap();
    };
    swap(app, &hidden, &link.id).await;
    let read = reads(app, link).await;
    swap(app, &link.id, &hidden).await;
    read
}

/// A structure change as a device's, synced and noticed.
async fn change<T>(app: &TestApp, book: &str, edit: impl FnOnce(&mut Project) -> Result<T, native::NativeError>) {
    unnoticed(app, book, edit);
    beta_limits::refresh(app.state(), book).await.unwrap();
}

fn unnoticed<T>(app: &TestApp, book: &str, edit: impl FnOnce(&mut Project) -> Result<T, native::NativeError>) {
    edit_project(app, book, |p| {
        native::apply(p, edit).unwrap();
    });
}

fn add(p: &mut Project, id: &str, parent: &str, at: usize) -> Result<(), native::NativeError> {
    p.create_at(node(id, "New", None), &NodeId::new(parent), at)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_reads_up_to_and_including_a_node_at_any_depth() {
    let (mut app, book) = tidewater().await;
    for (node, want, count, older) in [
        ("s1", "t1 s1", -1, ""),
        ("t1", "t1 s1 s2", 0, "t1 s1 s2"),
        ("s2", "t1 s1 s2", 0, "t1 s1 s2"),
        ("t2", "t1 s1 s2 t2", 1, "t1 s1 s2 t2"),
        ("t4", "t1 s1 s2 t2 t4", 3, "t1 s1 s2 t2 t4"),
    ] {
        // Whatever count goes with it.
        let l = link(&mut app, &book, json!({ "limit_node": node, "max_chapter_index": 9 })).await;
        assert_eq!(reads(&mut app, &l).await, want, "{node}");
        let (number, limit) = listed(&mut app, &book, &l).await;
        assert_eq!((number, &limit["node"]), (json!(count), &json!(node)));
        assert_eq!(an_older_server_reads(&mut app, &l).await, older, "{node}");
        // The same on an existing link.
        let l = link(&mut app, &book, json!({ "max_chapter_index": null })).await;
        assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": node })).await, StatusCode::OK);
        assert_eq!(reads(&mut app, &l).await, want, "{node}");
        assert_eq!(listed(&mut app, &book, &l).await.0, json!(count));
    }
    let l = link(&mut app, &book, json!({ "limit_node": "s1" })).await;
    assert_eq!(listed(&mut app, &book, &l).await.1, json!({ "node": "s1", "after": "Mudflats" }));
    // What is not in what it reads is refused, and changes nothing.
    for not in ["ms2", "nowhere", "~trash"] {
        assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": not })).await, StatusCode::UNPROCESSABLE_ENTITY);
        let made = json!({ "reader_name": "x", "manuscript_id": "ms2", "max_chapter_index": null, "limit_node": not });
        assert_eq!(app.post(&list(&book), &made).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(reads(&mut app, &l).await, "t1 s1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_moves_with_its_node() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
    change(&app, &book, |p| binder::move_node(p, "t2", "ms2", 0)).await;
    assert_eq!(reads(&mut app, &l).await, "t2");
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(0));
    // What is put before it is open at once, noticed or not, and never more than that.
    unnoticed(&app, &book, |p| add(p, "new", "ms2", 0));
    assert_eq!(reads(&mut app, &l).await, "new t2");
    assert_eq!(an_older_server_reads(&mut app, &l).await, "new", "one that had not kept up shows less");
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(1));
    // Into a chapter.
    change(&app, &book, |p| binder::move_node(p, "t2", "t1", 1)).await;
    assert_eq!(reads(&mut app, &l).await, "new t1 s1 t2");
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(0));
    assert_eq!(an_older_server_reads(&mut app, &l).await, "new");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_excluded_node_keeps_the_limits_place() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
    change(&app, &book, |p| binder::set_excluded(p, "t2", true)).await;
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2");
    let (count, limit) = listed(&mut app, &book, &l).await;
    assert_eq!((count, limit), (json!(1), json!({ "node": "t2", "after": "Flood" })));
    change(&app, &book, |p| binder::set_excluded(p, "t2", false)).await;
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_that_goes_leaves_the_limit_before_it_and_brings_it_back() {
    type Edit = fn(&mut Project) -> Result<(), native::NativeError>;
    let ways: [(Edit, Edit); 3] = [
        (|p| binder::delete(p, "t2"), |p| binder::restore(p, "t2").map(|_| ())),
        (|p| binder::move_node(p, "t2", "~notes", 0).map(|_| ()), |p| binder::move_node(p, "t2", "ms2", 1).map(|_| ())),
        (|p| binder::move_node(p, "t2", &p.meta().primary.unwrap().0, 0).map(|_| ()), |p| binder::move_node(p, "t2", "ms2", 1).map(|_| ())),
    ];
    for (go, back) in ways {
        let (mut app, book) = tidewater().await;
        let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
        // Seen by the reader before the server has kept up, too.
        unnoticed(&app, &book, go);
        assert_eq!(reads(&mut app, &l).await, "t1 s1 s2");
        beta_limits::refresh(app.state(), &book).await.unwrap();
        assert_eq!(reads(&mut app, &l).await, "t1 s1 s2");
        let told = json!({ "node": "t2", "after": "Gulls", "gone": "Flood" });
        assert_eq!(listed(&mut app, &book, &l).await, (json!(0), told));
        // Nothing added since is shown, wherever it is put.
        change(&app, &book, |p| add(p, "new", "ms2", 0)).await;
        for (parent, at) in [("ms2", 0), ("t1", 1), ("ms2", 1)] {
            change(&app, &book, |p| binder::move_node(p, "new", parent, at)).await;
            assert_eq!(reads(&mut app, &l).await, "t1 s1 s2", "{parent} {at}");
            assert!(!an_older_server_reads(&mut app, &l).await.contains("new"), "{parent} {at}");
        }
        change(&app, &book, |p| binder::move_node(p, "new", "ms2", 9)).await;
        change(&app, &book, back).await;
        assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
        assert_eq!(listed(&mut app, &book, &l).await.1, json!({ "node": "t2", "after": "Flood" }));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_nothing_left_before_it_nothing_is_open() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t1" })).await;
    change(&app, &book, |p| binder::delete(p, "t1")).await;
    assert_eq!(reads(&mut app, &l).await, "");
    assert_eq!(listed(&mut app, &book, &l).await, (json!(-1), json!({ "node": "t1", "gone": "Low water" })));
    assert_eq!(an_older_server_reads(&mut app, &l).await, "");
    // The author chooses again.
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "t2" })).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_count_stays_what_it_was() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "max_chapter_index": 2 })).await;
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2", "the excluded one is counted");
    assert_eq!(listed(&mut app, &book, &l).await, (json!(2), json!({ "after": "Cut" })));
    change(&app, &book, |p| binder::move_node(p, "t4", "ms2", 0)).await;
    assert_eq!(reads(&mut app, &l).await, "t4 t1 s1 s2 t2", "the first three, whichever they are");
    // Saving something else leaves it.
    assert_eq!(put(&mut app, &book, &l, json!({ "reader_name": "Ada" })).await, StatusCode::OK);
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(2));
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM beta_link_limits").fetch_one(&app.state().db).await.unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_clients_count_is_unchanged_or_the_new_limit() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "max_chapter_index": 3 })).await;
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "s1" })).await, StatusCode::OK);
    let form = |count: Value| {
        json!({ "reader_name": "Wren", "max_chapter_index": count, "active": null, "pinned_commit": null, "username": null })
    };
    // The count it was given, now or before: no change.
    for same in [json!(-1), json!(3)] {
        assert_eq!(put(&mut app, &book, &l, form(same)).await, StatusCode::OK);
        assert_eq!(reads(&mut app, &l).await, "t1 s1");
    }
    // Its pause says nothing of the limit.
    assert_eq!(put(&mut app, &book, &l, json!({ "reader_name": null, "max_chapter_index": null, "active": true, "pinned_commit": null, "username": null })).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t1 s1");
    // Another one is a new limit, and null is none.
    assert_eq!(put(&mut app, &book, &l, form(json!(1))).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
    assert_eq!(listed(&mut app, &book, &l).await.1, json!({ "after": "Flood" }));
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "s1" })).await, StatusCode::OK);
    assert_eq!(put(&mut app, &book, &l, form(Value::Null)).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2 t4");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_an_older_server_changed_stands() {
    let (mut app, book) = tidewater().await;
    for (count, want) in [("1", "t1 s1 s2 t2"), ("null", "t1 s1 s2 t2 t4")] {
        let l = link(&mut app, &book, json!({ "limit_node": "s1" })).await;
        let set = format!("BetaLink.filter(.uuid == \"{}\").update({{ max_chapter_index: {count} }})", l.id);
        app.state().rhype.exec(set).await.unwrap();
        assert_eq!(reads(&mut app, &l).await, want);
        beta_limits::refresh(app.state(), &book).await.unwrap();
        assert_eq!(reads(&mut app, &l).await, want);
        assert_eq!(listed(&mut app, &book, &l).await.1["node"], Value::Null);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_link_is_held_to_its_copy() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t2", "pinned_commit": "HEAD" })).await;
    change(&app, &book, |p| {
        binder::delete(p, "t1")?;
        binder::move_node(p, "t2", "ms2", usize::MAX)?;
        add(p, "new", "ms2", 0)
    })
    .await;
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
    assert_eq!(listed(&mut app, &book, &l).await, (json!(1), json!({ "node": "t2", "after": "Flood" })));
    assert_eq!(an_older_server_reads(&mut app, &l).await, "t1 s1 s2 t2");
    // Chosen from what the copy holds.
    let outline = app.get(&format!("{}/{}/outline", list(&book), l.id)).await.json;
    let ids: Vec<&str> = outline.as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["t1", "s1", "s2", "t2", "t4"], "none that is excluded");
    assert_eq!(outline[1], json!({ "id": "s1", "title": "Mudflats", "depth": 2 }));
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "new" })).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "s1" })).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t1 s1");
    // Live again: the node is in the trash, and nothing new is shown.
    assert_eq!(put(&mut app, &book, &l, json!({ "pinned_commit": null })).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "");
    assert_eq!(listed(&mut app, &book, &l).await.1, json!({ "node": "s1", "gone": "Mudflats" }));
    // Pinned again, to the book as it is now, and to one of its chapters.
    let both = json!({ "pinned_commit": "HEAD", "limit_node": "new" });
    assert_eq!(put(&mut app, &book, &l, both).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "new");
}

/// A copy from before there were places to it says them by its chapters.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_copy_can_be_limited_to_a_node() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "max_chapter_index": 1, "pinned_commit": "HEAD" })).await;
    let mut copy = plotweb_server::beta_frozen::read_frozen(app.state(), &l.id).await.unwrap();
    assert!(!copy.places.is_empty(), "one is excluded");
    copy.places.clear();
    let bytes = serde_json::to_vec(&copy).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("places"));
    plotweb_server::sync::store_put(app.crdt_dir(), &format!("_frozen/beta/{}", l.id), &bytes).unwrap();
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "s1" })).await, StatusCode::OK);
    assert_eq!(reads(&mut app, &l).await, "t1 s1");
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "t2" })).await, StatusCode::OK);
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(2), "up to the one after what was excluded");
    assert_eq!(an_older_server_reads(&mut app, &l).await, "t1 s1 s2 t2");
}

/// Whichever write fails, the link opens no more than its old limit or its new one, and
/// one that failed whole is as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_that_fails_leaves_the_limit_as_it_was() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "s1" })).await;
    app.state().rhype.fail_queries(Some(".update("));
    let r = put(&mut app, &book, &l, json!({ "limit_node": "t4" })).await;
    app.state().rhype.fail_queries(None);
    assert_eq!(r, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(reads(&mut app, &l).await, "t1 s1");
    // A count with no table for its node to go in.
    let l = link(&mut app, &book, json!({ "max_chapter_index": 1 })).await;
    let table = async |app: &TestApp, from: &str, to: &str| {
        sqlx::query(&format!("ALTER TABLE {from} RENAME TO {to}")).execute(&app.state().db).await.unwrap();
    };
    table(&app, "beta_link_limits", "away").await;
    assert_eq!(put(&mut app, &book, &l, json!({ "limit_node": "s1" })).await, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
    let made = json!({ "reader_name": "x", "manuscript_id": "ms2", "max_chapter_index": null, "limit_node": "s1" });
    assert_eq!(app.post(&list(&book), &made).await.status, StatusCode::INTERNAL_SERVER_ERROR);
    table(&app, "away", "beta_link_limits").await;
    assert_eq!(app.get(&list(&book)).await.json.as_array().unwrap().len(), 2);
}

/// Stopped between the row and its count, the row's limit stands and is finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_stopped_halfway_is_finished() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
    sqlx::query("UPDATE beta_link_limits SET count = 1, count_was = 0").execute(&app.state().db).await.unwrap();
    let set = format!("BetaLink.filter(.uuid == \"{}\").update({{ max_chapter_index: 0 }})", l.id);
    app.state().rhype.exec(set).await.unwrap();
    assert_eq!(reads(&mut app, &l).await, "t1 s1 s2 t2");
    assert_eq!(listed(&mut app, &book, &l).await.0, json!(1));
    let was: Option<i64> =
        sqlx::query_scalar("SELECT count_was FROM beta_link_limits").fetch_one(&app.state().db).await.unwrap();
    assert_eq!(was, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_goes_with_its_link_and_its_book() {
    let (mut app, book) = tidewater().await;
    let rows = async |app: &TestApp| -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM beta_link_limits").fetch_one(&app.state().db).await.unwrap()
    };
    let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
    link(&mut app, &book, json!({ "limit_node": "t4" })).await;
    assert_eq!(rows(&app).await, 2);
    assert_eq!(app.delete(&format!("{}/{}", list(&book), l.id)).await.status, StatusCode::OK);
    assert_eq!(rows(&app).await, 1);
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
    assert_eq!(rows(&app).await, 0);
}

/// The background pass keeps the count up with no one asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_count_is_kept_up_by_itself() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "t2" })).await;
    let pass = tokio::spawn(beta_limits::run(app.state().clone()));
    unnoticed(&app, &book, |p| binder::move_node(p, "t2", "ms2", 0));
    let count = async |app: &TestApp| {
        let row = app.state().rhype.find_one(format!("BetaLink.filter(.uuid == \"{}\")", l.id)).await.unwrap();
        row.unwrap().i64("max_chapter_index")
    };
    for _ in 0..100 {
        if count(&app).await == Some(0) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    pass.abort();
    assert_eq!(count(&app).await, Some(0));
}

/// The download and the reader's shelf go by the same rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shelf_and_the_download_stop_there_too() {
    let (mut app, book) = tidewater().await;
    let l = link(&mut app, &book, json!({ "limit_node": "s1", "allow_downloads": true, "username": "author" })).await;
    let (status, bytes) = app.get_bytes(&format!("/api/beta/{}/download?format=epub", l.token)).await;
    assert_eq!(status, StatusCode::OK);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    for i in 0..zip.len() {
        let _ = std::io::Read::read_to_string(&mut zip.by_index(i).unwrap(), &mut text);
    }
    assert!(text.contains("Birds on the mud.") && !text.contains("Gulls"), "{text}");
    let shelf = app.get("/api/shared-books").await.json;
    let whole = link(&mut app, &book, json!({ "username": "author" })).await;
    let more = app.get("/api/shared-books").await.json;
    let chapters = |shelf: &Value, token: &str| {
        let on = shelf.as_array().unwrap().iter().find(|b| b["token"] == json!(token)).expect("on the shelf");
        on["chapter_count"].as_i64().unwrap()
    };
    assert_eq!((chapters(&shelf, &l.token), chapters(&more, &whole.token)), (1, 3));
}
