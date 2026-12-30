//! A beta reader's download (`GET /api/beta/{token}/download`): off unless the author
//! allows it on the link, and exactly what that link lets its reader read, made as the
//! author's export makes it.

use crate::common;

use std::io::Read;

use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use common::{TestApp, edit_project, paragraph_doc, salt_road, write_body};
use plotweb_common::tree::NodeId;
use plotweb_server::beta_downloads::{self, PER_WINDOW};
use serde_json::{Value, json};

struct Link {
    id: String,
    token: String,
}

async fn link(app: &mut TestApp, book: &str, body: Value) -> Link {
    let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    Link { id: r.json["id"].as_str().unwrap().into(), token: r.json["token"].as_str().unwrap().into() }
}

async fn put(app: &mut TestApp, book: &str, link: &Link, body: Value) {
    let r = app.put(&format!("/api/books/{book}/beta-links/{}", link.id), &body).await;
    assert_eq!(r.status, StatusCode::OK, "{body}: {}", r.json);
}

fn url(link: &Link) -> String {
    format!("/api/beta/{}/download?format=epub", link.token)
}

async fn status(app: &mut TestApp, link: &Link) -> StatusCode {
    app.get(&url(link)).await.status
}

async fn listed(app: &mut TestApp, book: &str, link: &Link) -> Value {
    let r = app.get(&format!("/api/books/{book}/beta-links")).await;
    r.json.as_array().unwrap().iter().find(|l| l["id"] == json!(link.id)).expect("listed").clone()
}

/// An EPUB's text files by name, of the package file (a date, a random id) its title only.
fn epub(bytes: &[u8]) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut mimetype = String::new();
    zip.by_name("mimetype").expect("a mimetype").read_to_string(&mut mimetype).unwrap();
    assert_eq!(mimetype, "application/epub+zip");
    zip.by_name("META-INF/container.xml").expect("an EPUB container");
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let name = file.name().to_string();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        if name.ends_with("content.opf") {
            let from = text.find("<dc:title").expect("a title");
            text = text[from..from + text[from..].find("</dc:title>").expect("a whole title")].to_string();
        }
        if name.ends_with("toc.ncx") {
            text = text[text.find("<navMap>").expect("a navMap")..].to_string();
        }
        out.push((name, text));
    }
    out
}

async fn download(app: &mut TestApp, link: &Link) -> Vec<(String, String)> {
    let (status, bytes) = app.get_bytes(&url(link)).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    epub(&bytes)
}

async fn exported(app: &mut TestApp, uri: &str) -> Vec<(String, String)> {
    let (status, bytes) = app.get_bytes(uri).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    epub(&bytes)
}

fn holds(files: &[(String, String)], text: &str) -> bool {
    files.iter().any(|(_, t)| t.contains(text))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_allows_downloads_only_when_the_author_says_so() {
    let (mut app, book, _) = salt_road().await;
    let l = link(&mut app, &book, json!({ "reader_name": "Mara" })).await;
    let other = link(&mut app, &book, json!({ "reader_name": "Teo" })).await;
    let view = format!("/api/beta/{}", l.token);

    assert_eq!(status(&mut app, &l).await, StatusCode::FORBIDDEN);
    assert_eq!(app.get(&view).await.json.get("downloads"), None);
    assert_eq!(listed(&mut app, &book, &l).await.get("allow_downloads"), None);

    put(&mut app, &book, &l, json!({ "allow_downloads": true })).await;
    assert_eq!(app.get(&view).await.json["downloads"], json!(true));
    assert_eq!(listed(&mut app, &book, &l).await["allow_downloads"], json!(true));
    let (code, headers) = app.get_bytes_with_headers(&url(&l)).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "application/epub+zip");
    assert_eq!(headers[CONTENT_DISPOSITION], "attachment; filename=\"the-salt-road.epub\"");
    assert_eq!(headers[CACHE_CONTROL], "no-store");
    assert_eq!(status(&mut app, &other).await, StatusCode::FORBIDDEN, "another link's reader gets nothing");

    // Neither the manuscript's source formats nor a PDF nobody can write yet.
    for (format, want) in [("md", StatusCode::BAD_REQUEST), ("docx", StatusCode::BAD_REQUEST), ("pdf", StatusCode::NOT_IMPLEMENTED)] {
        let r = app.get(&format!("/api/beta/{}/download?format={format}", l.token)).await;
        assert_eq!(r.status, want, "{format}: {}", r.json);
    }

    put(&mut app, &book, &l, json!({ "allow_downloads": false })).await;
    assert_eq!(status(&mut app, &l).await, StatusCode::FORBIDDEN);
    assert_eq!(app.get(&view).await.json.get("downloads"), None);

    // Made with it on.
    let on = link(&mut app, &book, json!({ "reader_name": "Ines", "allow_downloads": true })).await;
    assert_eq!(status(&mut app, &on).await, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_that_does_not_name_the_setting_keeps_it() {
    let (mut app, book, _) = salt_road().await;
    for allowed in [true, false] {
        let l = link(&mut app, &book, json!({ "reader_name": "Mara", "allow_downloads": allowed })).await;
        for body in [
            json!({ "reader_name": "Renamed" }),
            // Older clients' full forms: the pause, the dialog.
            json!({ "reader_name": null, "max_chapter_index": null, "active": true, "pinned_commit": null, "username": null }),
            json!({ "reader_name": "Mara", "max_chapter_index": null, "active": null, "pinned_commit": null, "username": null }),
        ] {
            put(&mut app, &book, &l, body.clone()).await;
            assert_eq!(beta_downloads::allowed(&app.state().db, &l.id).await, allowed, "{body}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_holds_what_its_reader_may_read_and_no_more() {
    let (mut app, book, _) = salt_road().await;
    let r = app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "Secret note" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    // The second manuscript, whole: its own title, its scene inside its chapter, nothing
    // excluded, nothing of the primary.
    let l = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2", "allow_downloads": true })).await;
    let all = download(&mut app, &l).await;
    for text in ["Tidewater", "Low water", "Tide out at dawn.", "Birds on the mud.", "Flood", "The water comes back."] {
        assert!(holds(&all, text), "{text}");
    }
    for text in ["Never shown.", "Cut", "Harbour", "Salt on the wind.", "Secret note", "Mara"] {
        assert!(!holds(&all, text), "{text}");
    }
    assert_eq!(all, exported(&mut app, &format!("/api/books/{book}/export?format=epub&manuscript=ms2")).await);
    let (_, headers) = app.get_bytes_with_headers(&url(&l)).await;
    assert_eq!(headers[CONTENT_DISPOSITION], "attachment; filename=\"tidewater.epub\"");

    // Limited to the first chapter, live and pinned: nothing of the second, title included.
    for pin in [Value::Null, json!("HEAD")] {
        let l = link(
            &mut app,
            &book,
            json!({ "reader_name": "Teo", "manuscript_id": "ms2", "max_chapter_index": 0,
                    "pinned_commit": pin, "allow_downloads": true }),
        )
        .await;
        let some = download(&mut app, &l).await;
        assert!(holds(&some, "Tide out at dawn.") && holds(&some, "Birds on the mud."));
        assert!(!holds(&some, "Flood") && !holds(&some, "The water comes back."));
    }
}

/// A manuscript whose every section is a page of its own, though not every one is headed
/// like a chapter: front matter has no heading, live and pinned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_is_headed_as_the_authors_export_is() {
    let (mut app, book, _) = salt_road().await;
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(book.as_str()), |r| r.body = Some("node:front".into())).unwrap();
    });
    write_body(&app, &book, "node:front", &paragraph_doc("For the ferrymen."));
    let export = exported(&mut app, &format!("/api/books/{book}/export?format=epub")).await;
    assert!(holds(&export, "For the ferrymen."));
    for pin in [Value::Null, json!("HEAD")] {
        let l = link(&mut app, &book, json!({ "reader_name": "Mara", "pinned_commit": pin, "allow_downloads": true })).await;
        assert_eq!(download(&mut app, &l).await, export, "pin {pin}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_links_download_is_its_frozen_copy() {
    let (mut app, book, _) = salt_road().await;
    let body = |pin: Value| json!({ "reader_name": "Pin", "manuscript_id": "ms2", "pinned_commit": pin, "allow_downloads": true });
    let pinned = link(&mut app, &book, body(json!("HEAD"))).await;
    let live = link(&mut app, &book, body(Value::Null)).await;
    let before = download(&mut app, &pinned).await;
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new("ms2"), |r| r.title = "Tidewater (revised)".into()).unwrap();
        p.set_fields(&NodeId::new("t3"), |r| r.excluded = false).unwrap();
    });
    write_body(&app, &book, "chapter:t2", &paragraph_doc("The water never came."));

    assert_eq!(download(&mut app, &pinned).await, before);
    assert!(holds(&before, "The water comes back."));
    let now = download(&mut app, &live).await;
    assert!(holds(&now, "The water never came.") && holds(&now, "Tidewater (revised)"));

    // In the trash: the live link is paused as on every token route, the pinned one reads on.
    edit_project(&app, &book, |p| p.delete_subtree(&NodeId::new("ms2")).map(|_| ()).unwrap());
    let r = app.get(&url(&live)).await;
    assert_eq!((r.status, &r.json["error"]), (StatusCode::FORBIDDEN, &json!(plotweb_common::MANUSCRIPT_PAUSED)));
    assert_eq!(status(&mut app, &pinned).await, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_or_deleted_link_refuses_and_leaves_no_setting() {
    let (mut app, book, _) = salt_road().await;
    let body = json!({ "reader_name": "Mara", "allow_downloads": true });
    let (l, kept) = (link(&mut app, &book, body.clone()).await, link(&mut app, &book, body).await);

    put(&mut app, &book, &l, json!({ "active": false })).await;
    let r = app.get(&url(&l)).await;
    assert_eq!((r.status, &r.json["error"]), (StatusCode::FORBIDDEN, &json!("this link has been deactivated")));

    let r = app.delete(&format!("/api/books/{book}/beta-links/{}", l.id)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(status(&mut app, &l).await, StatusCode::NOT_FOUND);
    let db = app.state().db.clone();
    assert!(!beta_downloads::allowed(&db, &l.id).await);
    assert!(beta_downloads::allowed(&db, &kept.id).await);

    let r = app.delete(&format!("/api/books/{book}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(status(&mut app, &kept).await, StatusCode::NOT_FOUND);
    assert!(!beta_downloads::allowed(&db, &kept.id).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_makes_only_a_few_files_a_minute() {
    let (mut app, book, _) = salt_road().await;
    let body = json!({ "reader_name": "Mara", "allow_downloads": true });
    let (l, other) = (link(&mut app, &book, body.clone()).await, link(&mut app, &book, body).await);
    for _ in 0..PER_WINDOW {
        assert_eq!(status(&mut app, &l).await, StatusCode::OK);
    }
    assert_eq!(status(&mut app, &l).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(status(&mut app, &other).await, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_that_cannot_be_read_is_off() {
    let (mut app, book, _) = salt_road().await;
    let l = link(&mut app, &book, json!({ "reader_name": "Mara", "allow_downloads": true })).await;
    sqlx::raw_sql("DROP TABLE beta_link_downloads").execute(&app.state().db).await.unwrap();
    assert_eq!(status(&mut app, &l).await, StatusCode::FORBIDDEN);
    assert_eq!(app.get(&format!("/api/beta/{}", l.token)).await.json.get("downloads"), None);
    let r = app.put(&format!("/api/books/{book}/beta-links/{}", l.id), &json!({ "allow_downloads": true })).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "never says it was saved: {}", r.json);
}
