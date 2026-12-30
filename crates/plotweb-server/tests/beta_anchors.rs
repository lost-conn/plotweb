//! Where a comment's passage is, as the server keeps and tells it (`src/beta_anchors.rs`):
//! the reader is told a place in the text they are sent, the author the anchor, and neither
//! anybody else's.

use crate::common;

use axum::http::StatusCode;
use common::{TestApp, paragraph_doc, salt_road, write_body};
use plotweb_common::feedback_place::{TextSpot, VisibleText, visible};
use plotweb_crdt::feedback_anchor::text_of;
use plotweb_server::beta_anchors::{CaughtUp, catch_up};
use plotweb_server::sync;
use serde_json::{Value, json};

const TEXT: &str = "The bell rang. The bell rang. On the silver lake at dawn she heard it.";

struct Link {
    id: String,
    token: String,
}

async fn link(app: &mut TestApp, book: &str) -> Link {
    let r = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Ann" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    Link { id: r.json["id"].as_str().unwrap().into(), token: r.json["token"].as_str().unwrap().into() }
}

/// The section as a reader is sent it: its text, and the places told with it.
async fn read(app: &mut TestApp, link: &Link, section: &str) -> (VisibleText, Value) {
    let r = app.get(&format!("/api/beta/{}/chapters/{section}", link.token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    (text_of(r.json["content"].as_str().unwrap()).unwrap(), r.json["places"].clone())
}

/// Select the `n`th `quote` of what the reader has open, and comment on it.
async fn comment(app: &mut TestApp, link: &Link, section: &str, quote: &str, n: usize) -> String {
    let (text, _) = read(app, link, section).await;
    let spot = spot(&text, quote, n);
    leave(app, link, section, quote, json!(spot)).await
}

fn spot(text: &VisibleText, quote: &str, n: usize) -> TextSpot {
    let (all, quote) = (text.visible(0, text.len()), visible(quote));
    let (byte, _) = all.match_indices(&quote).nth(n).expect("the quote is there");
    let start = all[..byte].chars().count();
    TextSpot { start, end: start + quote.chars().count(), within: text.fingerprint().into() }
}

async fn leave(app: &mut TestApp, link: &Link, section: &str, quote: &str, spot: Value) -> String {
    let mut body = json!({ "chapter_id": section, "selected_text": quote, "context_block": "The bell", "comment": "Hm." });
    if !spot.is_null() {
        body["spot"] = spot;
    }
    let r = app.post(&format!("/api/beta/{}/feedback", link.token), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json.get("anchor"), None, "a reader is sent no anchor");
    r.id()
}

/// What the reader is told of comment `id`: how many of its quote stand before the words
/// there, those words, and whether they changed.
async fn told(app: &mut TestApp, link: &Link, section: &str, id: &str) -> Option<(usize, String, bool)> {
    let (text, places) = read(app, link, section).await;
    let place = places.get(id)?;
    assert_eq!(place["within"], json!(text.fingerprint()));
    let at = |key: &str| place[key].as_u64().unwrap() as usize;
    let words = text.visible(at("start"), at("end"));
    let before = text.visible(0, at("start"));
    let nth = if words.is_empty() { 0 } else { before.matches(&words).count() };
    Some((nth, words, place["changed"] == json!(true)))
}

async fn anchor(app: &mut TestApp, book: &str, id: &str) -> Option<Value> {
    let r = app.get(&format!("/api/books/{book}/feedback")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let fb = r.json.as_array().unwrap().iter().find(|f| f["id"] == json!(id)).expect("listed").clone();
    fb.get("anchor").cloned()
}

async fn rows(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM beta_feedback_anchors").fetch_one(&app.state().db).await.unwrap()
}

/// A project whose chapter "Harbour" reads [`TEXT`], and a link to it.
async fn shared() -> (TestApp, String, String, Link) {
    let (mut app, book, chapters) = salt_road().await;
    let ch = chapters[0].clone();
    write(&app, &book, &ch, TEXT);
    let link = link(&mut app, &book).await;
    (app, book, ch, link)
}

/// The author edits the chapter: a change of the same document.
fn write(app: &TestApp, book: &str, ch: &str, text: &str) {
    write_body(app, book, &format!("chapter:{ch}"), &paragraph_doc(text));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_stays_on_the_words_selected_while_the_text_changes() {
    let (mut app, book, ch, ann) = shared().await;
    let bell = comment(&mut app, &ann, &ch, "bell", 1).await;
    let lake = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    assert!(anchor(&mut app, &book, &bell).await.is_some_and(|a| a["start"].is_string()));
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, Some((1, "bell".into(), false)));

    write(&app, &book, &ch, &format!("At noon. {TEXT}"));
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, Some((1, "bell".into(), false)));
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silverlake".into(), false)));

    write(&app, &book, &ch, TEXT);
    write(&app, &book, &ch, &TEXT.replace("silver lake", "silver sea"));
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silversea".into(), true)));

    write(&app, &book, &ch, &TEXT.replace("silver lake ", ""));
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, String::new(), true)));
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, Some((1, "bell".into(), false)));

    // The reader's own list says nothing of anchors either.
    let list = app.get(&format!("/api/beta/{}/feedback", ann.token)).await;
    assert_eq!(list.json.as_array().unwrap().len(), 2);
    assert!(!list.json.to_string().contains("anchor"), "{}", list.json);
}

/// An imported chapter is the document of nobody's device, and the first one to open it puts
/// its own in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_no_device_has_synced_is_not_replaced_once_a_comment_points_into_it() {
    let (mut app, book, ch, ann) = shared().await;
    let own = plotweb_crdt::project_body(&paragraph_doc(TEXT), plotweb_crdt::BodyKind::Chapter).unwrap();
    let adopt = format!("/api/books/{book}/sync/chapter:{ch}/adopt");
    assert_eq!(app.post_bytes(&adopt, &own).await.1, br#"{"adopted":true}"#, "nobody's yet");

    drop((app, ann));
    let (mut app, book, ch, ann) = shared().await;
    let adopt = format!("/api/books/{book}/sync/chapter:{ch}/adopt");
    // One that matches no single place points nowhere.
    leave(&mut app, &ann, &ch, "never written", Value::Null).await;
    let synced = |app: &TestApp| sync::doc_manifest(app.crdt_dir(), &format!("chapter:{ch}")).unwrap().unwrap().synced_at;
    assert_eq!(synced(&app), None);
    let bell = comment(&mut app, &ann, &ch, "bell", 1).await;
    assert!(synced(&app).is_some());
    assert_eq!(app.post_bytes(&adopt, &own).await.1, br#"{"adopted":false}"#);
    write(&app, &book, &ch, &format!("At noon. {TEXT}"));
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, Some((1, "bell".into(), false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_anchor_is_made_unless_it_clearly_matches() {
    let (mut app, book, ch, ann) = shared().await;
    // An older client sends no position: one possible place, or none.
    let lake = leave(&mut app, &ann, &ch, "silver lake", Value::Null).await;
    let bell = leave(&mut app, &ann, &ch, "bell", Value::Null).await;
    assert!(anchor(&mut app, &book, &lake).await.is_some());
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silverlake".into(), false)));
    assert_eq!(anchor(&mut app, &book, &bell).await, None);
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, None);

    // The page was older than the chapter: its position is not one of this text.
    let (open, _) = read(&mut app, &ann, &ch).await;
    write(&app, &book, &ch, &format!("A bell. {TEXT}"));
    let bell = leave(&mut app, &ann, &ch, "bell", json!(spot(&open, "bell", 1))).await;
    let lake = leave(&mut app, &ann, &ch, "silver lake", json!(spot(&open, "silver lake", 0))).await;
    assert_eq!(anchor(&mut app, &book, &bell).await, None);
    assert_eq!(told(&mut app, &ann, &ch, &bell).await, None);
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silverlake".into(), false)));

    // One that is no position of these words at all.
    let (open, _) = read(&mut app, &ann, &ch).await;
    let wrong = TextSpot { start: 0, end: 4, within: open.fingerprint().into() };
    let bell = leave(&mut app, &ann, &ch, "bell", json!(wrong)).await;
    let huge = TextSpot { start: usize::MAX, end: 3, within: open.fingerprint().into() };
    let far = leave(&mut app, &ann, &ch, "bell", json!(huge)).await;
    for id in [bell, far] {
        assert_eq!(anchor(&mut app, &book, &id).await, None);
        assert_eq!(told(&mut app, &ann, &ch, &id).await, None);
    }
    // Nor of words nobody selected.
    leave(&mut app, &ann, &ch, "", Value::Null).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_is_told_of_another_readers_comments() {
    let (mut app, _, ch, ann) = shared().await;
    let book = app.get("/api/books").await.json[0]["id"].as_str().unwrap().to_string();
    let bob = link(&mut app, &book).await;
    let hers = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    let his = comment(&mut app, &bob, &ch, "silver lake", 0).await;
    let ids = |places: Value| places.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(ids(read(&mut app, &ann, &ch).await.1), [hers]);
    assert_eq!(ids(read(&mut app, &bob, &ch).await.1), [his]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_copy_keeps_its_places_and_the_author_the_current_ones() {
    let (mut app, book, ch, ann) = shared().await;
    let r = app.put(&format!("/api/books/{book}/beta-links/{}", ann.id), &json!({ "pinned_commit": "HEAD" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    write(&app, &book, &ch, &TEXT.replace("she heard it", "she slept"));
    let bell = comment(&mut app, &ann, &ch, "bell", 1).await;
    let heard = comment(&mut app, &ann, &ch, "heard it", 0).await;
    let lake = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    for _ in 0..2 {
        assert_eq!(told(&mut app, &ann, &ch, &bell).await, Some((1, "bell".into(), false)));
        assert_eq!(told(&mut app, &ann, &ch, &heard).await, Some((0, "heardit".into(), false)));
        assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silverlake".into(), false)));
        write(&app, &book, &ch, "Nothing of it is left.");
    }
    assert_eq!(anchor(&mut app, &book, &bell).await, None, "either one, in the text as it is now");
    assert_eq!(anchor(&mut app, &book, &heard).await, None);
    assert!(anchor(&mut app, &book, &lake).await.is_some());
}

/// The store key of a document's live snapshot.
fn snapshot_key(app: &TestApp, doc: &str) -> String {
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    match sync::read_manifest(&store, doc).unwrap().unwrap().generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_that_cannot_be_read_and_the_one_made_in_its_place() {
    let (mut app, book, ch, ann) = shared().await;
    let doc = format!("chapter:{ch}");
    let lake = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    let late = comment(&mut app, &ann, &ch, "at dawn", 0).await;
    sync::store_put(app.crdt_dir(), &snapshot_key(&app, &doc), b"torn").unwrap();
    // Listed all the same, and one never looked at waits for the text.
    sqlx::query("DELETE FROM beta_feedback_anchors WHERE feedback_id = ?").bind(&late).execute(&app.state().db).await.unwrap();
    anchor(&mut app, &book, &lake).await;
    assert_eq!(anchor(&mut app, &book, &late).await, None);
    assert_eq!(catch_up(app.state()).await.unwrap(), CaughtUp { waiting: 1, ..Default::default() });

    // Written anew: another document, which has nothing of the anchors in it.
    let kind = plotweb_crdt::BodyKind::Chapter;
    sync::restore_body_content(app.crdt_dir(), &doc, "chapter", &paragraph_doc(&format!("Again. {TEXT}")), kind).unwrap();
    assert_eq!(anchor(&mut app, &book, &lake).await, None);
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, None, "searched for");
    assert_eq!(catch_up(app.state()).await.unwrap(), CaughtUp { anchored: 1, ..Default::default() });
    assert!(anchor(&mut app, &book, &late).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_comments_are_anchored_once_where_there_is_one_place() {
    let (mut app, book, ch, ann) = shared().await;
    let lake = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    let bell = comment(&mut app, &ann, &ch, "bell", 1).await;
    let gone = leave(&mut app, &ann, &ch, "never there", Value::Null).await;
    let db = app.state().db.clone();
    sqlx::query("DELETE FROM beta_feedback_anchors").execute(&db).await.unwrap();
    sqlx::query("INSERT INTO beta_feedback_anchors (feedback_id, link_id, book_id) VALUES ('no-comment', '', '')")
        .execute(&db)
        .await
        .unwrap();
    let done = catch_up(app.state()).await.unwrap();
    assert_eq!(done, CaughtUp { anchored: 1, unclear: 2, waiting: 0, dropped: 1 });
    assert_eq!(told(&mut app, &ann, &ch, &lake).await, Some((0, "silverlake".into(), false)));
    assert!(anchor(&mut app, &book, &lake).await.is_some());
    for id in [&bell, &gone] {
        assert_eq!(anchor(&mut app, &book, id).await, None);
    }
    // Once: not when the text happens to read it once later.
    write(&app, &book, &ch, "One bell, never there.");
    assert_eq!(catch_up(app.state()).await.unwrap(), CaughtUp::default());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_goes_with_its_comment_its_link_and_its_book() {
    let (mut app, book, ch, ann) = shared().await;
    let bob = link(&mut app, &book).await;
    let one = comment(&mut app, &ann, &ch, "silver lake", 0).await;
    comment(&mut app, &ann, &ch, "bell", 1).await;
    comment(&mut app, &bob, &ch, "bell", 0).await;
    comment(&mut app, &bob, &ch, "dawn", 0).await;
    assert_eq!(rows(&app).await, 4);
    assert!(app.delete(&format!("/api/books/{book}/feedback/{one}")).await.status.is_success());
    assert_eq!(rows(&app).await, 3);
    assert!(app.delete(&format!("/api/books/{book}/beta-links/{}", ann.id)).await.status.is_success());
    assert_eq!(rows(&app).await, 2);
    assert!(app.delete(&format!("/api/books/{book}")).await.status.is_success());
    assert_eq!(rows(&app).await, 0);
}
