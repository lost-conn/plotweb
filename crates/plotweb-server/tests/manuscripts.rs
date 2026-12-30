//! Phase P, slice P9a: the server reads per manuscript (`docs/phase-p9-manuscripts.md`).
//!
//! The running example is *The Salt Road* project: the novel **The Salt Road** (the
//! primary manuscript, the book's own root, made by migration) and the prequel novella
//! **Tidewater** (a second manuscript, Chapter › Scene), sharing one set of notes. Every
//! reading surface that names a manuscript reads only that one; one that names none
//! reads the primary, as before; an unknown or trashed one is a 404, never the primary.

use crate::common;

use axum::http::StatusCode;
use common::{TestApp, edit_project, paragraph_doc, salt_road, write_body};
use plotweb_common::tree::{self, ManuscriptMeta, NodeId, PosKey};
use plotweb_server::projects;
use serde_json::{Value, json};

fn ids(list: &Value) -> Vec<String> {
    list.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect()
}

async fn md(app: &mut TestApp, uri: &str) -> String {
    let (status, bytes) = app.get_bytes(uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {}", String::from_utf8_lossy(&bytes));
    String::from_utf8(bytes).unwrap()
}

fn trash(app: &TestApp, book: &str, id: &str) {
    edit_project(app, book, |p| {
        p.delete_subtree(&NodeId::new(id)).unwrap();
    });
}

fn restore(app: &TestApp, book: &str, id: &str) {
    edit_project(app, book, |p| {
        p.restore(&NodeId::new(id)).unwrap();
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sections_read_only_the_manuscript_named() {
    let (mut app, book, c) = salt_road().await;
    let r = app.get(&format!("/api/books/{book}/sections")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json), c);
    let named = app.get(&format!("/api/books/{book}/sections?manuscript={book}")).await;
    assert_eq!(named.json, r.json, "naming the primary is naming none");
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json), ["t1", "s1", "t2"]);
    let places: Vec<i64> = r.json.as_array().unwrap().iter().map(|c| c["sort_order"].as_i64().unwrap()).collect();
    assert_eq!(places, [0, 1, 2], "places within Tidewater");
    assert_eq!(r.json[1]["content"], json!(paragraph_doc("Birds on the mud.")));
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=all")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let mut want = c.clone();
    want.extend(["t1", "s1", "t2"].map(String::from));
    assert_eq!(ids(&r.json), want);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn export_reads_the_manuscript_named_under_its_own_title() {
    let (mut app, book, _) = salt_road().await;
    let primary = md(&mut app, &format!("/api/books/{book}/export?format=md")).await;
    assert!(primary.contains("Salt on the wind.") && !primary.contains("Tide out"), "{primary}");
    let tide = md(&mut app, &format!("/api/books/{book}/export?format=md&manuscript=ms2")).await;
    assert_eq!(
        tide,
        "# Low water\n\nTide out at dawn.\n\n---\n\nBirds on the mud.\n\n# Flood\n\nThe water comes back.\n"
    );
    // A subset is chosen within it.
    let only = md(&mut app, &format!("/api/books/{book}/export?format=md&manuscript=ms2&chapters=t2")).await;
    assert_eq!(only, "# Flood\n\nThe water comes back.\n");
    // The file is named after the manuscript; the primary's after the project.
    let (status, headers) =
        app.get_bytes_with_headers(&format!("/api/books/{book}/export?format=md&manuscript=ms2")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-disposition"], "attachment; filename=\"tidewater.md\"");
    let (_, headers) = app.get_bytes_with_headers(&format!("/api/books/{book}/export?format=md")).await;
    assert_eq!(headers["content-disposition"], "attachment; filename=\"the-salt-road.md\"");
    // The title page of a format that prints one carries Tidewater's title.
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?format=epub&manuscript=ms2")).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8_lossy(&bytes).to_string();
    assert!(text.contains("Tidewater") || zip_mentions(&bytes, "Tidewater"), "the EPUB is titled Tidewater");
}

fn zip_mentions(bytes: &[u8], needle: &str) -> bool {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    (0..zip.len()).any(|i| {
        let mut s = String::new();
        let _ = zip.by_index(i).unwrap().read_to_string(&mut s);
        s.contains(needle)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_reads_the_manuscript_named_in_pages() {
    let (mut app, book, c) = salt_road().await;
    let r = app.get(&format!("/api/books/{book}/reader")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], json!("The Salt Road"));
    assert_eq!(ids(&r.json["chapters"]), c);
    let r = app.get(&format!("/api/books/{book}/reader?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], json!("Tidewater"));
    assert_eq!(r.json["font_settings"]["body"], json!("Lora"), "its own typography");
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"]);
    // A chapter with its scene is one page.
    let pages: Vec<Value> = r.json["pages"].as_array().expect("pages").clone();
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(pages[0]["sections"], json!(["t1", "s1"]));

    // A page: in the manuscript named, or in whichever holds the section.
    for uri in [
        format!("/api/books/{book}/reader/pages/s1"),
        format!("/api/books/{book}/reader/pages/s1?manuscript=ms2"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json);
        assert_eq!(r.json["id"], json!("t1"), "{uri}");
        assert_eq!(r.json["sections"][1]["content"], json!(paragraph_doc("Birds on the mud.")));
    }
    let r = app.get(&format!("/api/books/{book}/reader/pages/s1?manuscript={book}")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "not in The Salt Road: {}", r.json);
    let r = app.get(&format!("/api/books/{book}/reader/pages/{}?manuscript=ms2", c[0])).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "not in Tidewater: {}", r.json);
    let r = app.get(&format!("/api/books/{book}/reader/pages/{}", c[0])).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_or_trashed_manuscript_is_not_found_never_the_primary() {
    let (mut app, book, c) = salt_road().await;
    let urls = |m: &str| {
        vec![
            format!("/api/books/{book}/sections?manuscript={m}"),
            format!("/api/books/{book}/reader?manuscript={m}"),
            format!("/api/books/{book}/reader/pages/{}?manuscript={m}", c[0]),
            format!("/api/books/{book}/reader/pages/t1?manuscript={m}"),
            format!("/api/books/{book}/export?format=md&manuscript={m}"),
        ]
    };
    // An unknown id, a chapter (not a manuscript), the notes root.
    for m in ["nope", c[0].as_str(), "t1", "~notes"] {
        for uri in urls(m) {
            let (status, body) = app.get_bytes(&uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {}", String::from_utf8_lossy(&body));
        }
        let r = app.post_multipart(&format!("/api/books/{book}/import/preview?manuscript={m}"), "a.md", b"# A\n\nB.\n").await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "import preview into {m}: {}", r.json);
        let r = app.post_multipart(&format!("/api/books/{book}/import/confirm?manuscript={m}"), "a.md", b"# A\n\nB.\n").await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "import into {m}: {}", r.json);
    }
    // Tidewater in the trash reads as gone; restored, it reads again.
    trash(&app, &book, "ms2");
    for uri in urls("ms2") {
        let (status, _) = app.get_bytes(&uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=all")).await;
    assert_eq!(ids(&r.json), c, "a trashed manuscript is not among them");
    restore(&app, &book, "ms2");
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json), ["t1", "s1", "t2"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_goes_to_the_end_of_the_manuscript_named_with_its_roles() {
    let (mut app, book, c) = salt_road().await;
    // A third manuscript of short stories, so its stack's role tells it apart.
    edit_project(&app, &book, |p| {
        let meta = ManuscriptMeta { levels: vec!["Story".into()], ..Default::default() };
        p.create_manuscript(&NodeId::new("ms3"), "Lantern Moths", &meta, tree::after(&tree::after(&PosKey::first())))
            .unwrap();
    });
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?manuscript=ms3"), "moths.md", b"# Moth one\n\nWings.\n\n# Moth two\n\nDust.\n")
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let made = ids(&r.json);
    assert_eq!(made.len(), 2);
    let places: Vec<i64> = r.json.as_array().unwrap().iter().map(|c| c["sort_order"].as_i64().unwrap()).collect();
    assert_eq!(places, [0, 1], "places in Lantern Moths");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let t = project.tree();
    assert_eq!(t.children("ms3").iter().map(|n| n.0.clone()).collect::<Vec<_>>(), made);
    for id in &made {
        let r = t.record(id).unwrap();
        assert_eq!(r.role.as_ref().map(|r| r.0.as_str()), Some("Story"), "the role of Lantern Moths' stack");
        assert_eq!(r.body.as_deref(), Some(format!("chapter:{id}").as_str()));
    }
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms3")).await;
    assert_eq!(r.json[1]["title"], json!("Moth two"));
    // Nothing reached the primary or Tidewater.
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(ids(&r.json), c);
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2")).await;
    assert_eq!(ids(&r.json), ["t1", "s1", "t2"]);

    // No parameter, or the primary named: the end of the primary, as before.
    for q in ["".to_string(), format!("?manuscript={book}")] {
        let r = app
            .post_multipart(&format!("/api/books/{book}/import/confirm{q}"), "more.md", b"# More\n\nText.\n")
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
        let id = ids(&r.json)[0].clone();
        let r = app.get(&format!("/api/books/{book}/chapters")).await;
        assert_eq!(ids(&r.json).last(), Some(&id), "{q}");
    }
    // Into a manuscript trashed since: refused, and its bodies are not left behind.
    trash(&app, &book, "ms3");
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?manuscript=ms3"), "late.md", b"# Late\n\nNo.\n")
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
}

async fn link(app: &mut TestApp, book: &str, body: Value) -> (StatusCode, Value) {
    let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
    (r.status, r.json)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_beta_link_reads_its_own_manuscript_and_nothing_else() {
    let (mut app, book, c) = salt_road().await;
    let (status, made) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["manuscript_id"], json!("ms2"));
    let token = made["token"].as_str().unwrap().to_string();
    let (status, old) = link(&mut app, &book, json!({ "reader_name": "Old" })).await;
    assert_eq!(status, StatusCode::CREATED, "{old}");
    assert_eq!(old["manuscript_id"], json!(book), "a link naming none stores the primary: {old}");
    let old_token = old["token"].as_str().unwrap().to_string();
    let (status, _) = link(&mut app, &book, json!({ "reader_name": "X", "manuscript_id": "nope" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a link on no manuscript is refused");

    let listed = app.get(&format!("/api/books/{book}/beta-links")).await;
    let mara = listed.json.as_array().unwrap().iter().find(|l| l["token"] == json!(token)).unwrap().clone();
    assert_eq!(mara["manuscript_id"], json!("ms2"));

    let r = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], json!("Tidewater"));
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"]);
    assert_eq!(r.json["font_settings"]["body"], json!("Lora"));
    let r = app.get(&format!("/api/beta/{token}/chapters/s1")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["content"], json!(paragraph_doc("Birds on the mud.")));
    let r = app.get(&format!("/api/beta/{token}/pages/s1")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    // The Salt Road is not reachable through it, to read or to post on.
    for uri in [format!("/api/beta/{token}/chapters/{}", c[0]), format!("/api/beta/{token}/pages/{}", c[0])] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}: {}", r.json);
    }
    let post = |chapter: &str| {
        json!({ "chapter_id": chapter, "selected_text": "x", "context_block": "x", "comment": "Lovely." })
    };
    let r = app.post(&format!("/api/beta/{token}/feedback"), &post(&c[0])).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "no posting on The Salt Road: {}", r.json);
    let r = app.post(&format!("/api/beta/{token}/feedback"), &post("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let r = app.put(&format!("/api/beta/{token}/progress"), &json!({ "chapter_id": c[0], "page": 0 })).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.json);

    // The old link still reads the primary, and nothing of Tidewater.
    let r = app.get(&format!("/api/beta/{old_token}")).await;
    assert_eq!(r.json["book_title"], json!("The Salt Road"));
    assert_eq!(ids(&r.json["chapters"]), c);
    let r = app.get(&format!("/api/beta/{old_token}/chapters/t1")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
    let r = app.post(&format!("/api/beta/{old_token}/feedback"), &post("t1")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_readers_limit_counts_that_manuscripts_chapters() {
    let (mut app, book, _) = salt_road().await;
    let (status, made) =
        link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2", "max_chapter_index": 0 })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let token = made["token"].as_str().unwrap();
    let r = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1"], "Low water and its scene, not Flood");
    for (id, want) in [("t1", StatusCode::OK), ("s1", StatusCode::OK), ("t2", StatusCode::FORBIDDEN)] {
        let r = app.get(&format!("/api/beta/{token}/chapters/{id}")).await;
        assert_eq!(r.status, want, "{id}: {}", r.json);
        let r = app.get(&format!("/api/beta/{token}/pages/{id}")).await;
        assert_eq!(r.status, want, "page of {id}: {}", r.json);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_link_freezes_its_manuscript_under_its_own_title() {
    let (mut app, book, _) = salt_road().await;
    let (status, made) =
        link(&mut app, &book, json!({ "reader_name": "Pin", "manuscript_id": "ms2", "pinned_commit": "HEAD" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let pinned = made["token"].as_str().unwrap().to_string();
    let (_, live) = link(&mut app, &book, json!({ "reader_name": "Live", "manuscript_id": "ms2" })).await;
    let live = live["token"].as_str().unwrap().to_string();

    // Tidewater changes after the pin.
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new("ms2"), |r| r.title = "Tidewater (revised)".into()).unwrap();
    });
    write_body(&app, &book, "chapter:t2", &paragraph_doc("The water never came."));

    let r = app.get(&format!("/api/beta/{pinned}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], json!("Tidewater"));
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"]);
    let r = app.get(&format!("/api/beta/{pinned}/chapters/t2")).await;
    assert_eq!(r.json["content"], json!(paragraph_doc("The water comes back.")));
    let r = app.get(&format!("/api/beta/{live}")).await;
    assert_eq!(r.json["book_title"], json!("Tidewater (revised)"));

    // A manuscript in the trash pauses its live links; its pinned ones keep reading.
    trash(&app, &book, "ms2");
    for uri in [format!("/api/beta/{live}"), format!("/api/beta/{live}/chapters/t1"), format!("/api/beta/{live}/pages/t1")] {
        let r = app.get(&uri).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{uri}: {}", r.json);
        assert_eq!(r.json["error"], json!("this manuscript is not available right now"));
    }
    let r = app.get(&format!("/api/beta/{pinned}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/beta/{pinned}/chapters/t1")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    restore(&app, &book, "ms2");
    let r = app.get(&format!("/api/beta/{live}")).await;
    assert_eq!(r.status, StatusCode::OK, "restored, the link reads again: {}", r.json);
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"]);
}

/// The book's card in the dashboard list.
async fn card(app: &mut TestApp, book: &str) -> Value {
    let r = app.get("/api/books").await;
    r.json.as_array().unwrap().iter().find(|b| b["id"] == json!(book)).expect("listed").clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_the_project_renames_the_primary_only_while_they_were_named_alike() {
    let (mut app, book, _) = salt_road().await;
    let r = app.put(&format!("/api/books/{book}"), &json!({ "title": "Salt" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let b = card(&mut app, &book).await;
    assert_eq!(b["title"], json!("Salt"));
    assert_eq!(b["manuscripts"][0]["title"], json!("Salt"), "named alike: renamed with it");
    assert_eq!(b["manuscripts"][1]["title"], json!("Tidewater"));

    // The author names the novel apart; the project's next rename leaves it.
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(book.as_str()), |r| r.title = "The Salt Road".into()).unwrap();
    });
    let r = app.put(&format!("/api/books/{book}"), &json!({ "title": "Salt Road Cycle" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let b = card(&mut app, &book).await;
    assert_eq!(b["title"], json!("Salt Road Cycle"));
    assert_eq!(b["manuscripts"][0]["title"], json!("The Salt Road"));
    assert_eq!(b["manuscripts"][1]["title"], json!("Tidewater"));
    // Readers of the primary still see the project's title (§2.3); Tidewater its own.
    let r = app.get(&format!("/api/books/{book}/reader")).await;
    assert_eq!(r.json["book_title"], json!("Salt Road Cycle"));
    let r = app.get(&format!("/api/books/{book}/reader?manuscript=ms2")).await;
    assert_eq!(r.json["book_title"], json!("Tidewater"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typography_is_per_manuscript() {
    let (mut app, book, _) = salt_road().await;
    let before = app.get(&format!("/api/books/{book}")).await.json["font_settings"].clone();
    let r = app
        .put(&format!("/api/books/{book}"), &json!({ "font_settings": { "body": "Garamond" }, "manuscript": "ms2" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/reader?manuscript=ms2")).await;
    assert_eq!(r.json["font_settings"]["body"], json!("Garamond"));
    let b = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(b.json["font_settings"], before, "the book's (the primary's) is untouched");
    let r = app.get(&format!("/api/books/{book}/reader")).await;
    assert_eq!(r.json["font_settings"], before);

    // None named: the primary, as an older client's PUT means it.
    let r = app.put(&format!("/api/books/{book}"), &json!({ "font_settings": { "body": "Inter" } })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let b = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(b.json["font_settings"]["body"], json!("Inter"));
    let r = app.get(&format!("/api/books/{book}/reader?manuscript=ms2")).await;
    assert_eq!(r.json["font_settings"]["body"], json!("Garamond"));

    // Not a live manuscript: refused, nothing written.
    let r = app
        .put(&format!("/api/books/{book}"), &json!({ "title": "Never", "font_settings": { "body": "X" }, "manuscript": "nope" }))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
    let b = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(b.json["title"], json!("The Salt Road"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_manuscript_on_the_card_counts_its_chapters_by_its_own_stack() {
    let (mut app, book, _) = salt_road().await;
    let b = card(&mut app, &book).await;
    assert_eq!(
        b["manuscripts"],
        json!([
            { "id": book, "title": "The Salt Road", "word_count": 7, "chapter_count": 2 },
            // Low water and Flood; the scene is not a chapter, the cut one not included.
            { "id": "ms2", "title": "Tidewater", "word_count": 12, "chapter_count": 2 },
        ]),
        "{b}"
    );
    assert_eq!(b["chapter_count"], json!(2));
}

// ── P9a review: links never move, reader sockets per manuscript ─────────────

/// A link as every link made before P9a is stored: no manuscript of its own.
async fn make_old(app: &TestApp, token: &str) {
    app.state()
        .rhype
        .exec(format!(
            "BetaLink.filter(.token == {}).update({})",
            plotweb_server::rhype::quote(token),
            plotweb_server::rhype::Fields::new().str("manuscript_id", "").render()
        ))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_link_reads_the_stored_primary_only_and_pauses_while_it_is_trashed() {
    let (mut app, book, c) = salt_road().await;
    let (_, made) = link(&mut app, &book, json!({ "reader_name": "Old" })).await;
    let token = made["token"].as_str().unwrap().to_string();
    make_old(&app, &token).await;
    let r = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json["chapters"]), c);

    // The primary trashed: the author's default surfaces fall back to Tidewater, the
    // link does not follow them. It is paused, everywhere a reader can reach.
    trash(&app, &book, &book);
    let r = app.get(&format!("/api/books/{book}/sections")).await;
    assert_eq!(ids(&r.json), ["t1", "s1", "t2"], "the fallback, for the author");
    let paused = json!({ "error": "this manuscript is not available right now" });
    for uri in [
        format!("/api/beta/{token}"),
        format!("/api/beta/{token}/chapters/t1"),
        format!("/api/beta/{token}/pages/t1"),
        format!("/api/beta/{token}/feedback"),
    ] {
        let r = app.get(&uri).await;
        assert_eq!((r.status, &r.json), (StatusCode::FORBIDDEN, &paused), "{uri}");
    }
    let post = json!({ "chapter_id": "t1", "selected_text": "x", "context_block": "x", "comment": "Hm." });
    let r = app.post(&format!("/api/beta/{token}/feedback"), &post).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "no posting on Tidewater: {}", r.json);
    let (status, _) = app.get_bytes(&format!("/api/beta/{token}/images/cover.png")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "nor its images");
    assert_eq!(plotweb_server::reader_socket_channel(app.state(), &token).await, None, "nor its socket");

    // A link made now, naming none, stores what the author sees: Tidewater.
    let (status, now) = link(&mut app, &book, json!({ "reader_name": "New" })).await;
    assert_eq!(status, StatusCode::CREATED, "{now}");
    assert_eq!(now["manuscript_id"], json!("ms2"));

    // Restored: the old link reads The Salt Road again.
    restore(&app, &book, &book);
    let r = app.get(&format!("/api/beta/{token}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["book_title"], json!("The Salt Road"));
    assert_eq!(ids(&r.json["chapters"]), c);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_link_cannot_be_claimed() {
    let (mut app, book, _) = salt_road().await;
    let (_, made) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    let token = made["token"].as_str().unwrap().to_string();
    trash(&app, &book, "ms2");
    let r = app.post(&format!("/api/beta/{token}/claim"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let listed = app.get(&format!("/api/books/{book}/beta-links")).await;
    let row = listed.json.as_array().unwrap().iter().find(|l| l["token"] == json!(token)).unwrap().clone();
    assert!(row.get("user_id").is_none_or(Value::is_null), "not claimed while paused: {row}");
    restore(&app, &book, "ms2");
    app.post(&format!("/api/beta/{token}/claim"), &json!({})).await;
    let listed = app.get(&format!("/api/books/{book}/beta-links")).await;
    let row = listed.json.as_array().unwrap().iter().find(|l| l["token"] == json!(token)).unwrap().clone();
    assert!(row["user_id"].is_string(), "claimed once it opens: {row}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_git_version_is_never_pinned_for_another_manuscript() {
    let (mut app, book, _) = salt_road().await;
    let (status, r) =
        link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2", "pinned_commit": "abc1234" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{r}");
    let (_, made) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    let id = made["id"].as_str().unwrap();
    let r = app.put(&format!("/api/books/{book}/beta-links/{id}"), &json!({ "pinned_commit": "abc1234" })).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.json);
    let r = app.put(&format!("/api/books/{book}/beta-links/{id}"), &json!({ "pinned_commit": "HEAD" })).await;
    assert_eq!(r.status, StatusCode::OK, "HEAD freezes Tidewater: {}", r.json);
}

/// What arrived on a channel so far, as message types and feedback ids.
fn heard(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(text) = rx.try_recv() {
        out.push(serde_json::from_str(&text).unwrap());
    }
    out
}

/// What a reader's open socket on link `token` hears.
async fn socket(app: &TestApp, token: &str) -> tokio::sync::broadcast::Receiver<String> {
    let channel = plotweb_server::reader_socket_channel(app.state(), token).await.expect("the link opens");
    app.state().broadcaster.subscribe(&channel)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_socket_hears_only_its_own_manuscript() {
    let (mut app, book, c) = salt_road().await;
    let (_, mara) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    let (_, old) = link(&mut app, &book, json!({ "reader_name": "Old" })).await;
    let (mara, old) = (mara["token"].as_str().unwrap().to_string(), old["token"].as_str().unwrap().to_string());
    make_old(&app, &old).await;

    let state = app.state().clone();
    assert_eq!(plotweb_server::reader_socket_channel(&state, "nope").await, None);

    let (mut tide, mut salt) = (socket(&app, &mara).await, socket(&app, &old).await);
    let mut author = state.broadcaster.subscribe(&book);

    // Every reader-visible event on a Tidewater section: its readers and the author.
    let post = |chapter: &str| json!({ "chapter_id": chapter, "selected_text": "Tide out", "context_block": "x", "comment": "Lovely." });
    let r = app.post(&format!("/api/beta/{mara}/feedback"), &post("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let fb = r.json["id"].as_str().unwrap().to_string();
    let r = app.post(&format!("/api/beta/{mara}/feedback/{fb}/replies"), &json!({ "content": "And more." })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let r = app.post(&format!("/api/books/{book}/feedback/{fb}/replies"), &json!({ "content": "Thanks." })).await;
    assert!(r.status.is_success(), "{}", r.json);
    let r = app.put(&format!("/api/books/{book}/feedback/{fb}/resolve"), &json!({})).await;
    assert!(r.status.is_success(), "{}", r.json);
    let r = app.delete(&format!("/api/books/{book}/feedback/{fb}")).await;
    assert!(r.status.is_success(), "{}", r.json);
    let kinds = |v: &[Value]| v.iter().map(|m| m["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let all = ["NewFeedback", "NewReply", "NewReply", "FeedbackResolved", "FeedbackDeleted"];
    assert_eq!(kinds(&heard(&mut tide)), all, "Tidewater's readers");
    assert_eq!(kinds(&heard(&mut author)), all, "the author");
    assert_eq!(heard(&mut salt), Vec::<Value>::new(), "never The Salt Road's readers");

    // And the other way round.
    let r = app.post(&format!("/api/beta/{old}/feedback"), &post(&c[0])).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(kinds(&heard(&mut salt)), ["NewFeedback"]);
    assert_eq!(heard(&mut tide), Vec::<Value>::new());

    // A socket whose manuscript is trashed is refused (and closed at its next keepalive).
    let before = plotweb_server::reader_socket_channel(&state, &mara).await;
    assert!(before.is_some());
    trash(&app, &book, "ms2");
    assert_eq!(plotweb_server::reader_socket_channel(&state, &mara).await, None);
    restore(&app, &book, "ms2");
    assert_eq!(plotweb_server::reader_socket_channel(&state, &mara).await, before);
}

/// Two readers of one manuscript: neither hears of the other's threads, in any event;
/// the author hears both, and a link open twice (a phone and a laptop) hears its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_socket_never_hears_another_readers_threads() {
    let (mut app, book, c) = salt_road().await;
    let (_, mara) = link(&mut app, &book, json!({ "reader_name": "Mara" })).await;
    let (_, jon) = link(&mut app, &book, json!({ "reader_name": "Jon" })).await;
    let (mara, jon) = (mara["token"].as_str().unwrap().to_string(), jon["token"].as_str().unwrap().to_string());
    let state = app.state().clone();
    let (mut maras, mut maras_phone) = (socket(&app, &mara).await, socket(&app, &mara).await);
    let mut jons = socket(&app, &jon).await;
    let mut author = state.broadcaster.subscribe(&book);
    let kinds = |v: Vec<Value>| v.iter().map(|m| m["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let post = json!({ "chapter_id": c[0], "selected_text": "x", "context_block": "x", "comment": "Private." });

    let r = app.post(&format!("/api/beta/{mara}/feedback"), &post).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let fb = r.json["id"].as_str().unwrap().to_string();
    thread_events(&mut app, &book, &fb, Some(&mara)).await;
    let r = app.delete(&format!("/api/books/{book}/feedback/{fb}")).await;
    assert!(r.status.is_success(), "{}", r.json);

    let all = ["NewFeedback", "NewReply", "NewReply", "FeedbackResolved", "FeedbackDeleted"];
    assert_eq!(heard(&mut jons), Vec::<Value>::new(), "never another reader's");
    assert_eq!(kinds(heard(&mut maras)), all);
    assert_eq!(kinds(heard(&mut maras_phone)), all);
    assert_eq!(kinds(heard(&mut author)), all);

    let r = app.post(&format!("/api/beta/{jon}/feedback"), &post).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(kinds(heard(&mut jons)), ["NewFeedback"]);
    assert_eq!(heard(&mut maras), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_into_a_manuscript_trashed_under_it_is_refused_in_the_lock_and_leaves_no_body() {
    let (app, book, _) = salt_road().await;
    let bodies = |app: &TestApp| plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
    // The route's check passed (Tidewater was live); it is trashed before the structure
    // edit, which refuses inside the project lock.
    trash(&app, &book, "ms2");
    let before = bodies(&app);
    let chapters = vec![
        plotweb_common::ImportChapter { title: "Late".into(), content: paragraph_doc("No.") },
        plotweb_common::ImportChapter { title: "Later".into(), content: paragraph_doc("Nor this.") },
    ];
    let (status, reply) =
        plotweb_server::routes::import::import_canonical(app.state(), &book, chapters, Some("ms2".into())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{}", reply.0);
    assert_eq!(bodies(&app), before, "the bodies it wrote were discarded");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(project.tree().live_nodes().all(|n| !["Late", "Later"].contains(&n.record.title.as_str())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_threads_events_follow_its_link_not_where_its_scene_went() {
    let (mut app, book, c) = salt_road().await;
    let (_, mara) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    let (_, old) = link(&mut app, &book, json!({ "reader_name": "Old" })).await;
    let (mara, old) = (mara["token"].as_str().unwrap().to_string(), old["token"].as_str().unwrap().to_string());
    make_old(&app, &old).await;
    let state = app.state().clone();
    let (mut tide, mut salt) = (socket(&app, &mara).await, socket(&app, &old).await);
    let kinds = |v: Vec<Value>| v.iter().map(|m| m["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let post = |chapter: &str| json!({ "chapter_id": chapter, "selected_text": "x", "context_block": "x", "comment": "Hm." });

    // Mara's thread on Low water (Tidewater); the old link's on Harbour (The Salt Road).
    let r = app.post(&format!("/api/beta/{mara}/feedback"), &post("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let tide_fb = r.json["id"].as_str().unwrap().to_string();
    let r = app.post(&format!("/api/beta/{old}/feedback"), &post(&c[0])).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let salt_fb = r.json["id"].as_str().unwrap().to_string();
    assert_eq!(kinds(heard(&mut tide)), ["NewFeedback"]);
    assert_eq!(kinds(heard(&mut salt)), ["NewFeedback"]);

    // Each scene moved into the other manuscript: every event stays with its thread.
    edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new("t1"), &NodeId::new(book.as_str()), 0).unwrap();
        p.move_to(&NodeId::new(c[0].as_str()), &NodeId::new("ms2"), 0).unwrap();
    });
    thread_events(&mut app, &book, &tide_fb, Some(&mara)).await;
    assert_eq!(kinds(heard(&mut tide)), ["NewReply", "NewReply", "FeedbackResolved"], "Mara's thread, after its move");
    assert_eq!(heard(&mut salt), Vec::<Value>::new(), "never The Salt Road's readers");
    thread_events(&mut app, &book, &salt_fb, None).await;
    assert_eq!(kinds(heard(&mut salt)), ["NewReply", "FeedbackResolved"], "the old link's thread, after its move");
    assert_eq!(heard(&mut tide), Vec::<Value>::new(), "never Tidewater's readers");

    // Moved to the notes: still its readers', to the end.
    edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new("t1"), &NodeId::notes_root(), 0).unwrap();
    });
    thread_events(&mut app, &book, &tide_fb, Some(&mara)).await;
    let r = app.delete(&format!("/api/books/{book}/feedback/{tide_fb}")).await;
    assert!(r.status.is_success(), "{}", r.json);
    assert_eq!(
        kinds(heard(&mut tide)),
        ["NewReply", "NewReply", "FeedbackResolved", "FeedbackDeleted"],
        "Mara's thread, in the notes"
    );
    assert_eq!(heard(&mut salt), Vec::<Value>::new());
}

/// The author's reply, the reader's (through `token`) and a resolve, on thread `fb`.
async fn thread_events(app: &mut TestApp, book: &str, fb: &str, token: Option<&str>) {
    let r = app.post(&format!("/api/books/{book}/feedback/{fb}/replies"), &json!({ "content": "Author." })).await;
    assert!(r.status.is_success(), "{}", r.json);
    if let Some(token) = token {
        let r = app.post(&format!("/api/beta/{token}/feedback/{fb}/replies"), &json!({ "content": "Me." })).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    }
    let r = app.put(&format!("/api/books/{book}/feedback/{fb}/resolve"), &json!({})).await;
    assert!(r.status.is_success(), "{}", r.json);
}

// ── P9c: the schema-6 gate ───────────────────────────────────────────────────

/// A P8 build (`CARD_SCHEMA`): no surface follows the open manuscript.
const SCHEMA_5_CLIENT: &str = "schema=5; version=test; platform=test; device=test-device";
/// A P9c build (`MANUSCRIPTS_SCHEMA`).
const SCHEMA_6_CLIENT: &str = "schema=6; version=test; platform=test; device=test-device";

async fn heads(app: &mut TestApp, book: &str) -> (StatusCode, Value) {
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    (r.status, r.json)
}

/// A binder book with two live manuscripts requires schema 6 on sync and REST writes
/// (P9c, `docs/phase-p9-manuscripts.md` §6); one with one keeps requiring 4; the answer
/// follows a write of the project that trashes or restores a manuscript.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_binder_book_with_two_live_manuscripts_requires_schema_6() {
    use plotweb_common::client::{BINDER_SCHEMA, MANUSCRIPTS_SCHEMA};
    assert_eq!((BINDER_SCHEMA, MANUSCRIPTS_SCHEMA), (4, 6));
    let (mut app, book, _) = salt_road().await;
    let alone = app.create_book("Alone").await;
    app.create_chapter(&alone, "One").await;
    app.flag_projects("*");
    app.boot_projects().await;
    app.flag_binder("*");
    assert!(app.state().is_binder_book(&book) && app.state().is_binder_book(&alone));

    // A P8 build: held on the two-manuscript book, sync and REST writes alike.
    app.set_client(Some(SCHEMA_5_CLIENT));
    let (status, json) = heads(&mut app, &book).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!((json["required_schema"].clone(), json["client_schema"].clone()), (json!(6), json!(5)));
    let r = app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Three" })).await;
    assert_eq!(r.status, StatusCode::UPGRADE_REQUIRED, "{}", r.json);
    assert_eq!(r.json["required_schema"], 6);
    // Reads are never gated (the client needs them for its banner).
    assert_eq!(app.get(&format!("/api/books/{book}/sections")).await.status, StatusCode::OK);
    // ...and a one-manuscript book serves it as before: 4 is all it needs.
    assert_eq!(heads(&mut app, &alone).await.0, StatusCode::OK);
    let r = app.post(&format!("/api/books/{alone}/chapters"), &json!({ "title": "Two" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    // A P7 build is held on both, for 6 and for 4.
    app.set_client(Some("schema=4; version=test; platform=test; device=test-device"));
    assert_eq!(heads(&mut app, &book).await.1["required_schema"], 6);
    assert_eq!(heads(&mut app, &alone).await.0, StatusCode::OK);
    app.set_client(Some("schema=3; version=test; platform=test; device=test-device"));
    assert_eq!(heads(&mut app, &alone).await.1["required_schema"], 4);

    // A P9c build is served.
    app.set_client(Some(SCHEMA_6_CLIENT));
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK);
    let r = app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Three" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    // Tidewater to the trash: one live manuscript, so 4 again, at once.
    app.set_client(Some(SCHEMA_5_CLIENT));
    trash(&app, &book, "ms2");
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK, "one live manuscript");
    let r = app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Four" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    // Restored: two again, held again.
    restore(&app, &book, "ms2");
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::UPGRADE_REQUIRED);
    // A manuscript made in the other book: it is held there now.
    edit_project(&app, &alone, |p| {
        p.create_manuscript(&NodeId::new("ms3"), "Second", &ManuscriptMeta::default(), tree::after(&PosKey::first()))
            .unwrap();
    });
    let (status, json) = heads(&mut app, &alone).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!(json["required_schema"], 6);

    // Devices lists a P8 build as needing an update.
    let devices = app.get("/api/devices").await.json;
    assert_eq!(devices["current_schema"], plotweb_common::client::CLIENT_SCHEMA);
    let mine = devices["devices"].as_array().unwrap().iter().find(|d| d["this_device"] == true).unwrap();
    assert_eq!((mine["schema"].clone(), mine["needs_update"].clone()), (json!(5), json!(true)));
}

/// A project that is not a binder book (here: its binder switched off) is gated as a
/// project only, however many manuscripts it has: it opens read-only in the client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_its_binder_a_two_manuscript_project_requires_only_schema_2() {
    let (mut app, book, _) = salt_road().await;
    assert!(!app.state().is_binder_book(&book));
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK, "the suite's schema-2 client");
}

// ── P9d: making and deleting manuscripts ─────────────────────────────────────

/// A file imported as a new manuscript (P9d, Q1 (c)): made in the same change as its
/// chapters, titled from the file, at the end of the manuscripts, its settings those of
/// the manuscript named by `like` (else the primary's); the reply names it. A book that
/// cannot hold another, or a request naming both a manuscript and a new one, is refused
/// before anything is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_imported_as_a_new_manuscript_makes_it_with_the_settings_it_was_asked_for() {
    let (mut app, book, c) = salt_road().await;
    app.flag_binder("*");
    assert!(app.state().is_binder_book(&book));
    app.set_client(Some(SCHEMA_6_CLIENT));
    let file = b"# Moth one\n\nWings.\n\n# Moth two\n\nDust.\n";

    // The preview takes the same parameters.
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/preview?new_manuscript=true&like=ms2"), "Lantern Moths.md", file)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?new_manuscript=true&like=ms2"), "Lantern Moths.md", file)
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json["manuscript"]["title"], json!("Lantern Moths"));
    let moths = r.json["manuscript"]["id"].as_str().unwrap().to_string();
    let made = ids(&r.json["chapters"]);
    assert_eq!(made.len(), 2);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let t = project.tree();
    assert_eq!(t.manuscripts().last().map(|m| m.0.clone()), Some(moths.clone()), "made last");
    assert_eq!(t.record(&moths).unwrap().title, "Lantern Moths");
    assert_eq!(t.record(&moths).unwrap().body, None);
    let meta = &project.manuscripts()[&NodeId::new(moths.as_str())];
    assert_eq!(meta.levels, vec!["Chapter", "Scene"], "Tidewater's stack");
    assert_eq!(meta.font_settings_json, r#"{"body":"Lora"}"#, "and its typography");
    assert_eq!(t.children(&moths).iter().map(|n| n.0.clone()).collect::<Vec<_>>(), made);
    for id in &made {
        assert_eq!(t.record(id).unwrap().role.as_ref().map(|r| r.0.as_str()), Some("Chapter"));
    }
    let r = app.get(&format!("/api/books/{book}/sections?manuscript={moths}")).await;
    assert_eq!(r.json[1]["title"], json!("Moth two"));
    assert_eq!(ids(&app.get(&format!("/api/books/{book}/chapters")).await.json), c, "the primary untouched");
    let card = app.get(&format!("/api/books/{book}")).await;
    let listed: Vec<String> =
        card.json["manuscripts"].as_array().unwrap().iter().map(|m| m["title"].as_str().unwrap().to_string()).collect();
    assert_eq!(listed, ["The Salt Road", "Tidewater", "Lantern Moths"]);

    // Without `like`: the primary's settings (made distinctive first, so the hard
    // fallback, one "Chapter" level, cannot pass for them).
    edit_project(&app, &book, |p| {
        use plotweb_crdt::project::binder;
        binder::set_levels(p, &book, &["Book".to_string(), "Chapter".to_string()]).unwrap();
        binder::set_numbering(p, &book, tree::Numbering::PerParent).unwrap();
    });
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?new_manuscript=true"), "notes.txt", b"# One\n\nA.\n")
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json["manuscript"]["title"], json!("notes"));
    let plain = r.json["manuscript"]["id"].as_str().unwrap().to_string();
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let meta = &project.manuscripts()[&NodeId::new(plain.as_str())];
    assert_eq!(meta.levels, vec!["Book", "Chapter"], "the primary's stack");
    assert_eq!(meta.numbering, tree::Numbering::PerParent, "and its numbering");

    // A `like` that names no live manuscript of the book: 404, nothing written.
    let bodies = |app: &TestApp| plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
    let before = bodies(&app);
    for like in ["nobody", "t1"] {
        let r = app
            .post_multipart(&format!("/api/books/{book}/import/confirm?new_manuscript=true&like={like}"), "x.md", b"# X\n\nY.\n")
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{like}: {}", r.json);
        let r = app
            .post_multipart(&format!("/api/books/{book}/import/preview?new_manuscript=true&like={like}"), "x.md", b"# X\n\nY.\n")
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{like}: {}", r.json);
    }
    assert_eq!(bodies(&app), before);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 4);

    // Both asked: refused, nothing written.
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?new_manuscript=true&manuscript=ms2"), "x.md", b"# X\n\nY.\n")
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
    assert_eq!(bodies(&app), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_without_its_binder_takes_no_new_manuscript() {
    let (mut app, book, _) = salt_road().await;
    assert!(!app.state().is_binder_book(&book), "salt_road's binder is off");
    let bodies = |app: &TestApp| plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
    let before = bodies(&app);
    let r = app
        .post_multipart(&format!("/api/books/{book}/import/confirm?new_manuscript=true"), "x.md", b"# X\n\nY.\n")
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert_eq!(r.json["error"], json!(plotweb_server::routes::import::NO_NEW_MANUSCRIPT));
    assert_eq!(bodies(&app), before, "nothing written");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2);
}

/// Review round 2: the structure write itself refusing a new manuscript (here a
/// `book:`-served book, whose legacy edit cannot make one: `CanonicalWrite::Refused`)
/// answers 409, the same as the check before the lock, and removes the bodies it wrote.
/// (Reached through `import_to`, past the route's own binder check.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_manuscript_a_book_served_book_refuses_is_a_conflict_and_leaves_no_bodies() {
    use plotweb_server::routes::import::{Destination, NO_NEW_MANUSCRIPT, import_to};
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.register("author", "password123").await;
    let book = app.create_book("The Salt Road").await;
    app.create_chapter(&book, "Harbour").await;
    assert!(!app.state().is_project_book(&book), "served from book:");
    let bodies = |app: &TestApp| plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
    let before = bodies(&app);
    let chapters = vec![
        plotweb_common::ImportChapter { title: "Moth".into(), content: "Wings.".into() },
        plotweb_common::ImportChapter { title: "Lamp".into(), content: "Light.".into() },
    ];
    let (status, reply) = import_to(
        app.state(),
        &book,
        chapters,
        Destination::New { id: uuid::Uuid::new_v4().to_string(), title: "Lantern Moths".into(), like: None },
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{}", reply.0);
    assert_eq!(reply.0["error"], json!(NO_NEW_MANUSCRIPT));
    assert_eq!(bodies(&app), before, "the bodies it wrote are gone");
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    let titles: Vec<&str> = r.json.as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Harbour"]);
}

/// Q9: a manuscript deleted with the binder's op (the whole manuscript to the trash)
/// pauses its live links, which read again once it is restored; a link pinned to a
/// version keeps serving its copy throughout. The last manuscript can go: the card then
/// lists none, and REST's default surfaces have nothing to serve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_manuscript_pauses_its_live_links_and_restoring_it_brings_them_back() {
    let (mut app, book, _) = salt_road().await;
    let (_, live) = link(&mut app, &book, json!({ "reader_name": "Wren", "manuscript_id": "ms2" })).await;
    let live = live["token"].as_str().unwrap().to_string();
    let (status, pinned) =
        link(&mut app, &book, json!({ "reader_name": "Pinned", "manuscript_id": "ms2", "pinned_commit": "HEAD" })).await;
    assert_eq!(status, StatusCode::CREATED, "{pinned}");
    let pinned = pinned["token"].as_str().unwrap().to_string();
    assert_eq!(app.get(&format!("/api/beta/{live}")).await.status, StatusCode::OK);

    edit_project(&app, &book, |p| plotweb_crdt::project::binder::delete(p, "ms2").unwrap());
    let r = app.get(&format!("/api/beta/{live}")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.json);
    assert_eq!(r.json["error"], json!("this manuscript is not available right now"));
    assert_eq!(app.get(&format!("/api/beta/{live}/pages/t1")).await.status, StatusCode::FORBIDDEN);
    let r = app.get(&format!("/api/beta/{pinned}")).await;
    assert_eq!(r.status, StatusCode::OK, "a pinned link keeps its copy: {}", r.json);
    assert_eq!(r.json["book_title"], json!("Tidewater"));

    edit_project(&app, &book, |p| {
        plotweb_crdt::project::binder::restore(p, "ms2").unwrap();
    });
    let r = app.get(&format!("/api/beta/{live}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"]);

    // Every manuscript deleted: none listed, nothing served by default.
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::binder::delete(p, "ms2").unwrap();
        plotweb_crdt::project::binder::delete(p, &book).unwrap();
    });
    let card = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(card.status, StatusCode::OK, "{}", card.json);
    assert_eq!(card.json["manuscripts"], json!([]));
    let r = app.get(&format!("/api/books/{book}/sections")).await;
    assert_eq!((r.status, r.json.clone()), (StatusCode::OK, json!([])), "{}", r.json);
}

/// Review round 1: a new manuscript the project refuses inside the lock (here its id is
/// already a node of the book: a project error, `CanonicalWrite::Conflict`) answers 409
/// and leaves nothing: no new root, no bodies. The `Refused` branch is the next test's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_manuscript_the_structure_refuses_is_a_conflict_and_leaves_nothing() {
    use plotweb_server::routes::import::{Destination, import_to};
    let (mut app, book, _) = salt_road().await;
    app.flag_binder("*");
    let bodies = |app: &TestApp| plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
    let before = bodies(&app);
    let chapters = vec![plotweb_common::ImportChapter { title: "Moth".into(), content: "Wings.".into() }];
    let (status, reply) = import_to(
        app.state(),
        &book,
        chapters,
        Destination::New { id: "t1".into(), title: "Lantern Moths".into(), like: None },
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{}", reply.0);
    assert_eq!(bodies(&app), before, "no bodies left");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2, "no new root");
    assert_eq!(project.tree().record("t1").unwrap().title, "Low water", "t1 untouched");
}

// ── P9e: duplicate as draft ──────────────────────────────────────────────────

/// *The Salt Road* with its binder on (a P9c client), and *Tidewater* given what a draft
/// must carry (Q2 (b)): *Ines Varga* (`ines`, a project note, its own text), a
/// chapter-local note `l1` under Low water ("Ask @Ines Varga"), a card on Mudflats (POV
/// and cast Ines, setting `l1`, status, synopsis, a time after Ines), Flood unnumbered and
/// collapsed, and a scene cut from it to the notes (`x1`, with a role).
async fn salt_road_drafts() -> (TestApp, String) {
    use plotweb_crdt::project::binder;
    let (mut app, book, _) = salt_road().await;
    app.flag_binder("*");
    assert!(app.state().is_binder_book(&book));
    app.set_client(Some(SCHEMA_6_CLIENT));
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| {
            p.create_at(common::node("ines", "Ines Varga", Some("note:ines")), &NodeId::notes_root(), 0)?;
            binder::create(p, "l1", "Gull notes", "t1", 1, binder::NewNode::Note)?;
            let mut cut = common::node("x1", "Cut scene", Some("chapter:x1"));
            cut.role = Some(tree::Role("Chapter".into()));
            p.create_at(cut, &NodeId::notes_root(), 1)?;
            binder::set_numbered(p, "t2", false)?;
            binder::set_collapsed(p, "t2", true)?;
            p.set_fields(&NodeId::new("s1"), |r| {
                r.card.pov = Some(NodeId::new("ines"));
                r.card.setting = Some(NodeId::new("l1"));
                r.card.cast.insert(NodeId::new("ines"), 7);
                r.card.status = Some("draft".into());
                r.card.synopsis = Some("Ines counts the birds.".into());
                r.facets.relative = Some(plotweb_common::RelativeTime {
                    relation: plotweb_common::TimeRelation::After,
                    note_id: "ines".into(),
                });
            })?;
            Ok(())
        })
        .unwrap();
    });
    write_body(&app, &book, "note:ines", &paragraph_doc("A harbour pilot."));
    write_body(&app, &book, "node:l1", &paragraph_doc("Ask @Ines Varga about the gulls."));
    write_body(&app, &book, "chapter:x1", &paragraph_doc("Not in any draft."));
    (app, book)
}

const TIDEWATER_DOCS: [&str; 5] = ["chapter:t1", "node:s1", "node:l1", "chapter:t2", "chapter:t3"];

/// Every stored key of `docs` (manifests, generations, owner records), with its bytes.
fn stored(app: &TestApp, docs: &[&str]) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for doc in docs {
        for prefix in [format!("{doc}/"), format!("_owners/{doc}")] {
            for key in plotweb_server::sync::store_list(app.crdt_dir(), &prefix).unwrap() {
                let bytes = plotweb_server::sync::store_get(app.crdt_dir(), &key).unwrap().unwrap_or_default();
                out.insert(key, bytes);
            }
        }
    }
    out
}

fn lineage(app: &TestApp, doc: &str) -> Option<String> {
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    plotweb_server::sync::read_manifest(&store, doc).unwrap().and_then(|m| m.lineage)
}

fn body_text(app: &TestApp, book: &str, doc: &str) -> String {
    match plotweb_server::routes::read_canonical_body(app.state(), book, doc) {
        plotweb_server::routes::BodyRead::Content(c) => c,
        _ => panic!("{doc}: no readable text"),
    }
}

async fn duplicate(app: &mut TestApp, book: &str, root: &str, body: Value) -> (StatusCode, Value) {
    let r = app.post(&format!("/api/books/{book}/manuscripts/{root}/duplicate"), &body).await;
    (r.status, r.json)
}

/// Q2 (b): the draft is the manuscript as it stands, every live node under it in the
/// same shape with every field in scope; its bodies are new documents (new lineage)
/// holding the source's text, owned by this book; `source` is recorded; the source is
/// untouched byte for byte; the cut scene and the project's notes are not copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_copies_the_manuscript_as_it_stands_into_new_documents() {
    use plotweb_common::tree::ManuscriptSource;
    let (mut app, book) = salt_road_drafts().await;
    let (before_project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let before_tree = before_project.tree();
    let source_bytes = stored(&app, &TIDEWATER_DOCS);
    let source_texts: Vec<String> = TIDEWATER_DOCS.iter().map(|d| body_text(&app, &book, d)).collect();

    let (status, made) = duplicate(&mut app, &book, "ms2", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["manuscript"]["title"], json!("Tidewater \u{2014} draft 2"), "the suggestion (§4.4)");
    assert_eq!(made["source"]["manuscript"], json!("ms2"));
    let draft = made["manuscript"]["id"].as_str().unwrap().to_string();

    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let t = project.tree();
    assert_eq!(t.manuscripts().last().map(|m| m.0.clone()), Some(draft.clone()), "at the end");
    let root = t.record(&draft).unwrap();
    let src = root.manuscript_source().expect("the root records its source");
    assert_eq!(src.manuscript, NodeId::new("ms2"));
    assert_eq!(made["source"]["at"], json!(src.at));
    assert_eq!(project.manuscripts()[&NodeId::new(draft.as_str())], project.manuscripts()[&NodeId::new("ms2")], "settings");

    // The same shape, node for node, each copy saying what it was copied from.
    let walk = |root: &str| -> Vec<NodeId> { t.subtree(root).into_iter().skip(1).collect() };
    let (from, to) = (walk("ms2"), walk(&draft));
    assert_eq!(
        from.iter().map(|n| n.as_str()).collect::<Vec<_>>(),
        ["t1", "s1", "l1", "t2", "t3"],
        "every live node, the cut scene left in the notes"
    );
    assert_eq!(to.len(), from.len());
    let mut copy_of = std::collections::BTreeMap::new();
    for (a, c) in from.iter().zip(&to) {
        let (ra, rc) = (t.record(a.as_str()).unwrap(), t.record(c.as_str()).unwrap());
        assert_eq!(rc.copied_from().as_ref(), Some(a));
        assert_eq!(t.depth(c.as_str()), t.depth(a.as_str()));
        assert_eq!(
            (&rc.title, &rc.role, rc.numbered, rc.excluded, rc.facets.collapsed),
            (&ra.title, &ra.role, ra.numbered, ra.excluded, ra.facets.collapsed),
            "{a}"
        );
        assert_eq!((&rc.card.status, &rc.card.synopsis), (&ra.card.status, &ra.card.synopsis), "{a}");
        copy_of.insert(a.as_str().to_string(), c.as_str().to_string());
    }
    let mud = t.record(&copy_of["s1"]).unwrap();
    assert_eq!(mud.card.pov, Some(NodeId::new("ines")), "the same Ines Varga");
    assert_eq!(mud.card.cast.get(&NodeId::new("ines")), Some(&7));
    assert_eq!(mud.card.setting.as_ref().map(|n| n.as_str()), Some(copy_of["l1"].as_str()), "the draft's own note");
    assert_eq!(mud.facets.relative.as_ref().map(|r| r.note_id.as_str()), Some("ines"));
    assert!(!t.included(&copy_of["t3"]), "excluded stays excluded");
    // The chapter-local note's edges, derived again from its copied text.
    let links = t.record(&copy_of["l1"]).unwrap().facets.links.clone().unwrap_or_default();
    assert!(format!("{links:?}").contains("\"Ines\""), "{links:?}");
    assert_eq!(t.record("l1").unwrap().facets.links, None, "the source's own index is its device's to write");
    assert_eq!(t.nodes().filter(|n| n.record.title == "Cut scene").count(), 1);
    assert_eq!(t.nodes().filter(|n| n.record.title == "Ines Varga").count(), 1);

    // New documents, by the binder's names, with the source's text and their own lineage,
    // owned by this book.
    for ((doc, text), id) in TIDEWATER_DOCS.iter().zip(&source_texts).zip(&to) {
        let new = t.record(id.as_str()).unwrap().body.clone().unwrap();
        let depth = t.depth(id.as_str()).unwrap();
        assert_eq!(new, if depth == 1 { format!("chapter:{id}") } else { format!("node:{id}") });
        assert_eq!(&body_text(&app, &book, &new), text, "{doc} → {new}");
        assert!(lineage(&app, &new).is_some());
        assert_ne!(lineage(&app, &new), lineage(&app, doc), "{new}: a new lineage");
        let snap = |d: &str| plotweb_server::sync::canonical_snapshot(app.crdt_dir(), d).unwrap().unwrap();
        assert_ne!(snap(&new), snap(doc), "{new}: not the source's history");
        assert!(matches!(
            plotweb_server::owners::ownership(app.crdt_dir(), &new, &book),
            plotweb_server::owners::Ownership::Mine
        ));
    }
    // Readable through the manuscript's own surfaces.
    let r = app.get(&format!("/api/books/{book}/sections?manuscript={draft}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[1]["content"], json!(paragraph_doc("Birds on the mud.")));

    // The source, untouched byte for byte: its documents, owners and records.
    assert_eq!(stored(&app, &TIDEWATER_DOCS), source_bytes);
    for id in before_tree.subtree("ms2") {
        assert_eq!(before_tree.record(id.as_str()), t.record(id.as_str()), "{id}");
        assert_eq!(before_tree.parent(id.as_str()), t.parent(id.as_str()), "{id}");
    }

    // A second draft is draft 3; a title given is kept.
    let (status, again) = duplicate(&mut app, &book, "ms2", json!({ "title": "  Tidewater, again " })).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["manuscript"]["title"], json!("Tidewater, again"));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(tree::draft_title(&project.tree(), "ms2"), "Tidewater \u{2014} draft 4");
    let _ = ManuscriptSource::from_json("{}");
}

async fn ms_history(app: &mut TestApp, book: &str, ms: &str) -> Vec<Value> {
    let r = app.get(&format!("/api/books/{book}/history?manuscript={ms}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().clone()
}

/// Q3 (a): feedback, beta links and history stay with the source; the draft starts its
/// own history with one baseline saying where it came from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feedback_links_and_history_stay_with_the_source() {
    let (mut app, book) = salt_road_drafts().await;
    let (_, mara) = link(&mut app, &book, json!({ "reader_name": "Mara", "manuscript_id": "ms2" })).await;
    let mara = mara["token"].as_str().unwrap().to_string();
    let post = json!({ "chapter_id": "t1", "selected_text": "x", "context_block": "x", "comment": "Lovely." });
    let r = app.post(&format!("/api/beta/{mara}/feedback"), &post).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    plotweb_server::checkpoint::record(app.state(), &book, plotweb_server::checkpoint::Trigger::Quiet).await.unwrap();
    let tide_history = ms_history(&mut app, &book, "ms2").await;
    let links_before = app.get(&format!("/api/books/{book}/beta-links")).await.json;
    let feedback_before = app.get(&format!("/api/books/{book}/feedback")).await.json;

    let (status, made) = duplicate(&mut app, &book, "ms2", json!({ "title": "Tidewater II" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let draft = made["manuscript"]["id"].as_str().unwrap().to_string();

    assert_eq!(app.get(&format!("/api/books/{book}/beta-links")).await.json, links_before, "no link moved or made");
    assert_eq!(app.get(&format!("/api/books/{book}/feedback")).await.json, feedback_before, "no thread copied");
    let r = app.get(&format!("/api/beta/{mara}")).await;
    assert_eq!(ids(&r.json["chapters"]), ["t1", "s1", "t2"], "Mara still reads Tidewater");
    assert_eq!(ms_history(&mut app, &book, "ms2").await, tide_history, "Tidewater's history as it was");
    let own = ms_history(&mut app, &book, &draft).await;
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0]["message"], json!("Copied from \u{201c}Tidewater\u{201d}"));
    // The debounce owes nothing more for it: unchanged since its baseline.
    plotweb_server::checkpoint::record(app.state(), &book, plotweb_server::checkpoint::Trigger::Quiet).await.unwrap();
    assert_eq!(ms_history(&mut app, &book, &draft).await.len(), 1);
}

/// Refusals: an unknown root or a node that is not a root is a 404, a manuscript in the
/// trash a 409 (it exists; restore it first), a book without its binder a 409, and none
/// of them writes anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_root_is_not_found_and_a_trashed_one_a_conflict() {
    let (mut app, book) = salt_road_drafts().await;
    let bodies = |app: &TestApp| {
        let mut all = plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "node:").unwrap());
        all
    };
    let before = bodies(&app);
    for root in ["nobody", "t1"] {
        let (status, json) = duplicate(&mut app, &book, root, json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{root}: {json}");
    }
    trash(&app, &book, "ms2");
    let (status, json) = duplicate(&mut app, &book, "ms2", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], json!(plotweb_server::routes::manuscripts::IN_THE_TRASH));
    assert_eq!(bodies(&app), before, "nothing written");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 1);

    // Its binder off: no new manuscript, as for an import.
    let (mut plain, book, _) = salt_road().await;
    let (status, json) = duplicate(&mut plain, &book, "ms2", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], json!(plotweb_server::routes::import::NO_NEW_MANUSCRIPT));
}

/// A structure write the project refuses (here the new root's id is already a node: a
/// tree error inside the change) answers 409 and leaves no body behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_structure_write_leaves_no_bodies() {
    let (app, book) = salt_road_drafts().await;
    let bodies = |app: &TestApp| {
        let mut all = plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "node:").unwrap());
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "_owners/").unwrap());
        all
    };
    let before = bodies(&app);
    // A reserved id (the route refuses it with 400; asked directly, the bodies are
    // written and then the tree refuses the root).
    let (status, reply) =
        plotweb_server::routes::manuscripts::duplicate_manuscript(app.state(), &book, "ms2", None, "~x".into()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{}", reply.0);
    assert_eq!(bodies(&app), before, "every body it wrote was removed, owner records too");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2, "no new root");
}

/// Idempotent by id: asked again with the id of the copy it made (the first answer
/// lost), the server answers 200 with that copy and makes nothing; an id used for
/// anything else is a 409 with nothing written; an id that is not one is a 400.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn asking_again_with_the_same_id_answers_the_copy_already_made() {
    let (mut app, book) = salt_road_drafts().await;
    let (status, made) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-a", "title": "Tide" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["manuscript"]["id"], json!("draft-a"));
    let docs = |app: &TestApp| {
        let mut all = plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "node:").unwrap());
        all
    };
    let after_first = docs(&app);
    let history = ms_history(&mut app, &book, "draft-a").await;

    let (status, again) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-a", "title": "Other" })).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["manuscript"], made["manuscript"], "the copy already made, as it is named");
    assert_eq!(again["source"], made["source"]);
    assert_eq!(docs(&app), after_first, "no new body");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 3, "one copy");
    assert_eq!(ms_history(&mut app, &book, "draft-a").await, history, "no second baseline");

    // The same id for another manuscript's copy, an existing node, the source itself.
    for (root, id) in [(book.as_str(), "draft-a"), ("ms2", "t2"), ("ms2", "ms2")] {
        let (status, json) = duplicate(&mut app, &book, root, json!({ "id": id })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{root} as {id}: {json}");
        assert_eq!(json["error"], json!(plotweb_server::routes::manuscripts::ID_IN_USE));
    }
    assert_eq!(docs(&app), after_first, "nothing written");
    let (status, _) = duplicate(&mut app, &book, "ms2", json!({ "id": "~trash" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 3);
}

/// A new body name some document already has (a crash's leftover front matter under
/// the root's name, say) is refused before anything is written: 409, nothing copied,
/// the document there untouched. And a copy asked for again once it is in the trash is a
/// 409 (a 200 would open a manuscript that is not shown).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_name_already_taken_or_a_trashed_copy_is_a_conflict() {
    use plotweb_crdt::project::binder;
    let (mut app, book) = salt_road_drafts().await;
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| Ok(p.set_fields(&NodeId::new("ms2"), |r| r.body = Some("node:ms2".into()))?))
            .unwrap();
    });
    write_body(&app, &book, "node:ms2", &paragraph_doc("Epigraph."));
    plotweb_server::sync::store_put(app.crdt_dir(), "node:draft-z/manifest", b"left behind").unwrap();
    let docs = |app: &TestApp| {
        let mut all = plotweb_server::sync::store_list(app.crdt_dir(), "chapter:").unwrap();
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "node:").unwrap());
        all.extend(plotweb_server::sync::store_list(app.crdt_dir(), "_owners/").unwrap());
        all
    };
    let before = docs(&app);
    let (status, json) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-z" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], json!(plotweb_server::routes::manuscripts::ID_IN_USE));
    assert_eq!(docs(&app), before, "nothing written, nothing removed");
    assert_eq!(
        plotweb_server::sync::store_get(app.crdt_dir(), "node:draft-z/manifest").unwrap().as_deref(),
        Some(&b"left behind"[..])
    );
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2, "no new root");

    // A new id makes the copy; trashed, asking again with its id is a conflict.
    let (status, made) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-t" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| binder::delete(p, "draft-t")).unwrap();
    });
    let (status, json) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-t" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], json!(plotweb_server::routes::manuscripts::COPY_IN_THE_TRASH));
}

/// Single-flight per book: a second request while a copy runs is a 409, nothing made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_copy_while_one_runs_is_refused() {
    let (mut app, book) = salt_road_drafts().await;
    let running = plotweb_server::routes::manuscripts::hold_running(&book).expect("nothing running yet");
    let (status, json) = duplicate(&mut app, &book, "ms2", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], json!(plotweb_server::routes::manuscripts::DUPLICATE_RUNNING));
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2, "nothing copied");
    drop(running);
    assert_eq!(duplicate(&mut app, &book, "ms2", json!({})).await.0, StatusCode::CREATED);
}

/// The root's own front matter (`node:{root}`) is copied into the new root's, and an
/// event parent or a relative time pointing inside the manuscript points at the copy;
/// one pointing outside keeps its note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn front_matter_and_references_inside_the_manuscript_follow_the_copy() {
    let (mut app, book) = salt_road_drafts().await;
    edit_project(&app, &book, |p| {
        plotweb_crdt::project::native::apply(p, |p| {
            p.set_fields(&NodeId::new("ms2"), |r| r.body = Some("node:ms2".into()))?;
            p.set_fields(&NodeId::new("t2"), |r| {
                r.facets.event_parent = Some("t1".into());
                r.facets.relative = Some(plotweb_common::RelativeTime {
                    relation: plotweb_common::TimeRelation::Before,
                    note_id: "l1".into(),
                });
            })?;
            p.set_fields(&NodeId::new("t3"), |r| r.facets.event_parent = Some("ines".into()))?;
            Ok(())
        })
        .unwrap();
    });
    write_body(&app, &book, "node:ms2", &paragraph_doc("Epigraph: the tide keeps time."));

    let (status, made) = duplicate(&mut app, &book, "ms2", json!({ "id": "draft-f" })).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    let t = project.tree();
    let copy_of = |src: &str| -> String {
        t.subtree("draft-f")
            .into_iter()
            .find(|n| t.record(n.as_str()).and_then(|r| r.copied_from()).as_ref().map(NodeId::as_str) == Some(src))
            .unwrap_or_else(|| panic!("no copy of {src}"))
            .as_str()
            .to_string()
    };
    let root = t.record("draft-f").unwrap();
    assert_eq!(root.body.as_deref(), Some("node:draft-f"), "the front matter, under the new root's name");
    assert_eq!(body_text(&app, &book, "node:draft-f"), body_text(&app, &book, "node:ms2"));
    assert_ne!(lineage(&app, "node:draft-f"), lineage(&app, "node:ms2"), "a new document");
    let t2 = t.record(&copy_of("t2")).unwrap();
    assert_eq!(t2.facets.event_parent.as_deref(), Some(copy_of("t1").as_str()));
    assert_eq!(t2.facets.relative.as_ref().map(|r| r.note_id.clone()), Some(copy_of("l1")));
    assert_eq!(t.record(&copy_of("t3")).unwrap().facets.event_parent.as_deref(), Some("ines"), "outside: the same note");
    assert_eq!(t.record("t2").unwrap().facets.event_parent.as_deref(), Some("t1"), "the source untouched");
}

/// The upgrade gate: a P8 build is held (426) on a two-manuscript project, before
/// anything is copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_duplicate_is_a_gated_write() {
    let (mut app, book) = salt_road_drafts().await;
    app.set_client(Some(SCHEMA_5_CLIENT));
    let (status, json) = duplicate(&mut app, &book, "ms2", json!({})).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!(json["required_schema"], 6);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(project.tree().manuscripts().len(), 2, "nothing copied");
    app.set_client(Some(SCHEMA_6_CLIENT));
    assert_eq!(duplicate(&mut app, &book, "ms2", json!({})).await.0, StatusCode::CREATED);
}
