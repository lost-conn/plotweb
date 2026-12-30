//! Deleting a beta link, or a book with links, when one of the stores fails partway
//! (`beta_delete`): the link is either whole or gone, the author is told it failed, and
//! asking again finishes. Also what a link's name and username are refused for.

use crate::common;

use axum::http::StatusCode;
use common::{TestApp, salt_road};
use serde_json::{Value, json};

struct Link {
    id: String,
    token: String,
}

/// Every step of a link's deletion that runs a query: what the query contains, and whether
/// the link is still there when it fails.
const STEPS: [(&str, bool); 5] = [
    ("BetaLink.filter(.uuid", true),
    ("BetaFeedback.filter(.link_id", false),
    ("BetaReply.filter(", false),
    ("BetaFeedback.filter(.link_id == LINK).delete()", false),
    ("BetaBookmark.filter(.link_id", false),
];

/// A pinned link that allows downloads, with a comment, a reply to it and a bookmark.
async fn full_link(app: &mut TestApp, book: &str, chapter: &str) -> Link {
    let r = app
        .post(
            &format!("/api/books/{book}/beta-links"),
            &json!({ "reader_name": "Rae", "pinned_commit": "HEAD", "allow_downloads": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let link = Link { id: r.id(), token: r.json["token"].as_str().unwrap().into() };
    let r = app
        .post(
            &format!("/api/beta/{}/feedback", link.token),
            &json!({ "chapter_id": chapter, "selected_text": "Salt", "context_block": "Salt on the wind.", "comment": "Lovely." }),
        )
        .await;
    assert!(r.status.is_success(), "{}", r.json);
    let feedback = r.id();
    let r = app
        .post(&format!("/api/beta/{}/feedback/{feedback}/replies", link.token), &json!({ "content": "More." }))
        .await;
    assert!(r.status.is_success(), "{} {}", r.status, r.json);
    let r = app
        .post(&format!("/api/beta/{}/bookmarks", link.token), &json!({ "chapter_id": chapter, "page": 1, "label": "here" }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    link
}

/// What the stores hold of `link`: its row, comments, replies (of any link), bookmarks,
/// frozen copy, download setting, and the note of a deletion under way.
async fn held(app: &TestApp, link: &Link) -> [usize; 7] {
    let db = &app.state().rhype;
    let id = &link.id;
    let keys = |prefix: &str| plotweb_server::sync::store_list(app.crdt_dir(), prefix).unwrap().len();
    [
        db.find(format!("BetaLink.filter(.uuid == \"{id}\")")).await.unwrap().len(),
        db.find(format!("BetaFeedback.filter(.link_id == \"{id}\")")).await.unwrap().len(),
        db.find("BetaReply").await.unwrap().len(),
        db.find(format!("BetaBookmark.filter(.link_id == \"{id}\")")).await.unwrap().len(),
        keys(&format!("_frozen/beta/{id}")),
        plotweb_server::beta_downloads::allowed(&app.state().db, id).await as usize,
        keys("_deleting/"),
    ]
}

const WHOLE: [usize; 7] = [1, 1, 1, 1, 1, 1, 0];

/// The link opens for its reader with everything on it, but for a note that changes nothing.
async fn assert_usable(app: &mut TestApp, book: &str, link: &Link, why: &str) {
    assert_eq!(held(app, link).await[..6], WHOLE[..6], "{why}");
    assert_eq!(app.get(&format!("/api/beta/{}", link.token)).await.status, StatusCode::OK, "{why}");
    let r = app.get(&format!("/api/beta/{}/feedback", link.token)).await;
    assert_eq!(r.json[0]["replies"].as_array().map(Vec::len), Some(1), "{why}: {}", r.json);
    let r = app.get(&format!("/api/books/{book}/feedback")).await;
    assert_eq!(r.json.as_array().map(Vec::len), Some(1), "{why}: {}", r.json);
}

/// Nothing of the link can be reached, by its reader or its author.
async fn assert_unreachable(app: &mut TestApp, book: &str, link: &Link, why: &str) {
    for path in ["", "/feedback", "/bookmarks", "/download?format=epub"] {
        let r = app.get(&format!("/api/beta/{}{path}", link.token)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{why}: {path}: {}", r.json);
    }
    for list in ["beta-links", "feedback"] {
        assert_eq!(app.get(&format!("/api/books/{book}/{list}")).await.json, json!([]), "{why}: {list}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_whose_deletion_fails_is_whole_or_gone_and_a_retry_finishes() {
    let (mut app, book, ch) = salt_road().await;
    for (step, still_there) in STEPS {
        let link = full_link(&mut app, &book, &ch[0]).await;
        assert_eq!(held(&app, &link).await, WHOLE);
        let url = format!("/api/books/{book}/beta-links/{}", link.id);

        app.state().rhype.fail_queries(Some(&step.replace("LINK", &format!("\"{}\"", link.id))));
        let r = app.delete(&url).await;
        app.state().rhype.fail_queries(None);
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{step}: {}", r.json);
        if still_there {
            assert_usable(&mut app, &book, &link, step).await;
        } else {
            assert_unreachable(&mut app, &book, &link, step).await;
            assert_ne!(held(&app, &link).await, [0; 7], "{step}: something is left to finish");
        }

        let r = app.delete(&url).await;
        assert_eq!(r.status, StatusCode::OK, "{step}: {}", r.json);
        assert_eq!(held(&app, &link).await, [0; 7], "{step}");
        assert_unreachable(&mut app, &book, &link, step).await;
        // And once more: nothing left to do, nothing to complain of.
        assert_eq!(app.delete(&url).await.status, StatusCode::OK);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_itself_failing_to_go_leaves_the_link_whole() {
    let (mut app, book, ch) = salt_road().await;
    let link = full_link(&mut app, &book, &ch[0]).await;
    let delete = format!("BetaLink.filter(.uuid == \"{}\").delete()", link.id);
    app.state().rhype.fail_queries(Some(&delete));
    let r = app.delete(&format!("/api/books/{book}/beta-links/{}", link.id)).await;
    app.state().rhype.fail_queries(None);
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_usable(&mut app, &book, &link, "the row stayed").await;

    // The note it left never empties a link that is still there.
    assert_eq!(held(&app, &link).await[6], 1);
    plotweb_server::beta_delete::finish(app.state()).await;
    assert_eq!(held(&app, &link).await, WHOLE);
}

/// The two stores that are not rhypedb: SQLite's download setting, and the note.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_other_stores_failing_is_told_and_finished_too() {
    use std::os::unix::fs::PermissionsExt;
    let (mut app, book, ch) = salt_road().await;
    let link = full_link(&mut app, &book, &ch[0]).await;
    let url = format!("/api/books/{book}/beta-links/{}", link.id);

    let dir = app.crdt_dir().clone();
    let mode = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    let writable = std::fs::write(dir.join(".probe"), b"").is_ok();
    // Root ignores the permissions; there is nothing to test then.
    if !writable {
        let r = app.delete(&url).await;
        mode(0o700);
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_usable(&mut app, &book, &link, "no note, no deletion").await;
    }
    mode(0o700);

    let table = |to: &str, from: &str| format!("ALTER TABLE {from} RENAME TO {to}");
    sqlx::query(&table("away", "beta_link_downloads")).execute(&app.state().db).await.unwrap();
    let r = app.delete(&url).await;
    sqlx::query(&table("beta_link_downloads", "away")).execute(&app.state().db).await.unwrap();
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_unreachable(&mut app, &book, &link, "the setting could not go").await;
    // This time the server is restarted instead of the author asking again.
    plotweb_server::beta_delete::finish(app.state()).await;
    assert_eq!(held(&app, &link).await, [0; 7]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_whose_links_cannot_all_go_stays_and_can_be_deleted_again() {
    let mut steps: Vec<(&str, bool)> = STEPS.to_vec();
    steps.push(("BetaLink.filter(.book_id", true));
    steps.push(("BetaFeedback.filter(.book_id", false));
    for (step, link_there) in steps {
        let (mut app, book, ch) = salt_road().await;
        let link = full_link(&mut app, &book, &ch[0]).await;
        let image = app.book_dir().join(&book).join("images").join("cover.png");
        std::fs::create_dir_all(image.parent().unwrap()).unwrap();
        std::fs::write(&image, b"png").unwrap();
        let text = app.get(&format!("/api/books/{book}/chapters")).await.json;

        app.state().rhype.fail_queries(Some(&step.replace("LINK", &format!("\"{}\"", link.id))));
        let r = app.delete(&format!("/api/books/{book}")).await;
        app.state().rhype.fail_queries(None);
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{step}: {}", r.json);
        // The book is all there, its images included.
        assert_eq!(app.get(&format!("/api/books/{book}/chapters")).await.json, text, "{step}");
        assert!(image.exists(), "{step}");
        if link_there {
            assert_usable(&mut app, &book, &link, step).await;
        } else {
            assert_unreachable(&mut app, &book, &link, step).await;
        }

        let r = app.delete(&format!("/api/books/{book}")).await;
        assert_eq!(r.status, StatusCode::OK, "{step}: {}", r.json);
        assert_eq!(held(&app, &link).await, [0; 7], "{step}");
        assert_eq!(app.get(&format!("/api/books/{book}")).await.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_whose_row_cannot_go_keeps_its_text() {
    let (mut app, book, _) = salt_road().await;
    let text = app.get(&format!("/api/books/{book}/chapters")).await.json;
    app.state().rhype.fail_queries(Some(&format!("Book.filter(.uuid == \"{book}\").delete()")));
    let r = app.delete(&format!("/api/books/{book}")).await;
    app.state().rhype.fail_queries(None);
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    assert_eq!(app.get(&format!("/api/books/{book}/chapters")).await.json, text);
    assert_eq!(app.delete(&format!("/api/books/{book}")).await.status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_books_link_is_neither_deleted_nor_finished() {
    let (mut app, book, ch) = salt_road().await;
    let link = full_link(&mut app, &book, &ch[0]).await;
    let other = app.create_book("Another").await;
    let theirs = format!("/api/books/{other}/beta-links/{}", link.id);
    app.delete(&theirs).await;
    assert_eq!(held(&app, &link).await, WHOLE);

    app.state().rhype.fail_queries(Some("BetaBookmark.filter(.link_id"));
    app.delete(&format!("/api/books/{book}/beta-links/{}", link.id)).await;
    app.state().rhype.fail_queries(None);
    let left = held(&app, &link).await;
    app.delete(&theirs).await;
    assert_eq!(held(&app, &link).await, left);
}

// ── A link's name and username ───────────────────────────────────────────────

async fn link_row(app: &mut TestApp, book: &str) -> Value {
    app.get(&format!("/api/books/{book}/beta-links")).await.json[0].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_cannot_be_renamed_to_nothing() {
    let (mut app, book, ch) = salt_road().await;
    let link = full_link(&mut app, &book, &ch[0]).await;
    let url = format!("/api/books/{book}/beta-links/{}", link.id);
    let before = link_row(&mut app, &book).await;
    for name in ["", "  \t"] {
        let r = app.put(&url, &json!({ "reader_name": name, "active": false })).await;
        assert_eq!((r.status, r.json["error"].as_str()), (StatusCode::BAD_REQUEST, Some("reader_name is required")));
    }
    assert_eq!(link_row(&mut app, &book).await, before, "refused whole");
    // An older client's `null` still means the name it has.
    let r = app.put(&url, &json!({ "reader_name": null, "active": false })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let row = link_row(&mut app, &book).await;
    assert_eq!((&row["reader_name"], &row["active"]), (&json!("Rae"), &json!(false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_username_that_cannot_be_looked_up_is_not_called_unknown() {
    let (mut app, book, ch) = salt_road().await;
    let link = full_link(&mut app, &book, &ch[0]).await;
    let (list, one) = (format!("/api/books/{book}/beta-links"), format!("/api/books/{book}/beta-links/{}", link.id));
    let body = json!({ "reader_name": "Lee", "username": "someone" });

    app.state().rhype.fail_queries(Some("User.filter(.username"));
    let made = app.post(&list, &body).await;
    let changed = app.put(&one, &body).await;
    app.state().rhype.fail_queries(None);
    for r in [made, changed] {
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
        assert_ne!(r.json["error"], "user not found");
    }
    for r in [app.post(&list, &body).await, app.put(&one, &body).await] {
        assert_eq!((r.status, r.json["error"].as_str()), (StatusCode::BAD_REQUEST, Some("user not found")));
    }
    assert_eq!(app.get(&list).await.json.as_array().map(Vec::len), Some(1));
}
