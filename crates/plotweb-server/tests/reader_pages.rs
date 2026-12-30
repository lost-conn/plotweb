//! Reader pages (`docs/phase-p7-binder.md` §10): what Preview, live and pinned beta
//! links and export make of a Part › Chapter › Scene manuscript, and that a flat one
//! still reads exactly as it did. The composition itself is tested in
//! `plotweb-common` (`tree::pages`); these are about what reaches a reader.

use crate::common;

use std::io::Read;

use axum::http::StatusCode;
use common::{SCHEMA_2_CLIENT, TestApp, edit_project, paragraph_doc, write_body};
use plotweb_common::tree::{Kind, NodeId, NodeRecord, Role};
use plotweb_crdt::project::{Project, binder};
use serde_json::{Value, json};

fn node(id: &str, title: &str, role: &str) -> NodeRecord {
    let mut r = NodeRecord::new(NodeId::new(id), Kind::Node);
    r.title = title.into();
    r.role = Some(Role(role.into()));
    r.body = (role != "Part").then(|| format!("node:{id}"));
    r
}

fn root(p: &Project) -> NodeId {
    p.tree().manuscripts()[0].clone()
}

/// ```text
/// p1  Part One                       no text
///   c1  One      "Chapter one."
///     s1  Dawn   "Scene one."
///     x1  Secret (excluded)          "Never shown."
///     s2  Dusk   "Scene two."
///   c2  Two                          no text
///     s3  Noon   "Scene three."
/// p2  Part Two   "Part two's epigraph."
///   c3  Three    "Chapter three."
///     s4  Night  "Scene four."
/// ```
async fn novel() -> (TestApp, String) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Salt").await;
    app.flag_projects(&book);
    app.boot_projects().await;
    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_levels(p, m.as_str(), &["Part".into(), "Chapter".into(), "Scene".into()]).unwrap();
        let mut part_two = node("p2", "Part Two", "Part");
        part_two.body = Some("node:p2".into());
        let mut secret = node("x1", "Secret", "Scene");
        secret.excluded = true;
        for (record, parent, at) in [
            (node("p1", "Part One", "Part"), m.as_str(), 0),
            (part_two, m.as_str(), 1),
            (node("c1", "One", "Chapter"), "p1", 0),
            (node("c2", "Two", "Chapter"), "p1", 1),
            (node("c3", "Three", "Chapter"), "p2", 0),
            (node("s1", "Dawn", "Scene"), "c1", 0),
            (secret, "c1", 1),
            (node("s2", "Dusk", "Scene"), "c1", 2),
            (node("s3", "Noon", "Scene"), "c2", 0),
            (node("s4", "Night", "Scene"), "c3", 0),
        ] {
            p.create_at(record, &NodeId::new(parent), at).unwrap();
        }
    });
    for (id, text) in [
        ("c1", "Chapter one."),
        ("s1", "Scene one."),
        ("x1", "Never shown."),
        ("s2", "Scene two."),
        ("s3", "Scene three."),
        ("p2", "Part two's epigraph."),
        ("c3", "Chapter three."),
        ("s4", "Scene four."),
    ] {
        write_body(&app, &book, &format!("node:{id}"), &paragraph_doc(text));
    }
    (app, book)
}

/// A link `extra` describes; returns its token and id.
async fn link(app: &mut TestApp, book: &str, extra: Value) -> (String, String) {
    let mut body = json!({ "reader_name": "Reader" });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    (r.json["token"].as_str().unwrap().into(), r.json["id"].as_str().unwrap().into())
}

async fn ok(app: &mut TestApp, uri: &str) -> Value {
    let r = app.get(uri).await;
    assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json);
    r.json
}

/// The contents as `"title 0 Part One: p1"` / `"text 1 One: c1 s1 s2"`.
fn contents(view: &Value) -> Vec<String> {
    view["pages"]
        .as_array()
        .unwrap_or_else(|| panic!("no pages: {view}"))
        .iter()
        .map(|p| {
            let sections: Vec<&str> =
                p["sections"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
            assert_eq!(p["id"], json!(sections[0]), "a page goes by its first section");
            let (kind, depth) = (p["kind"].as_str().unwrap(), &p["depth"]);
            format!("{kind} {depth} {}: {}", p["title"].as_str().unwrap(), sections.join(" "))
        })
        .collect()
}

/// A page's sections as `(id, opening, shown title)`.
fn flow(page: &Value) -> Vec<(String, String, Option<String>)> {
    page["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let text = |k: &str| s[k].as_str().map(str::to_string);
            (text("id").unwrap(), text("opening").unwrap(), text("title"))
        })
        .collect()
}

fn opens(list: &[(&str, &str)]) -> Vec<(String, String, Option<String>)> {
    list.iter().map(|(id, how)| (id.to_string(), how.to_string(), None)).collect()
}

const COMPOSED: [&str; 5] = [
    "title 0 Part One: p1",
    "text 1 One: c1 s1 s2",
    "text 1 Two: c2 s3",
    "title 0 Part Two: p2",
    "text 1 Three: c3 s4",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_live_and_pinned_links_read_the_same_pages() {
    let (mut app, book) = novel().await;
    let (live, _) = link(&mut app, &book, json!({})).await;
    let (pinned, _) = link(&mut app, &book, json!({ "pinned_commit": "HEAD" })).await;
    for base in
        [format!("/api/books/{book}/reader"), format!("/api/beta/{live}"), format!("/api/beta/{pinned}")]
    {
        let view = ok(&mut app, &base).await;
        assert_eq!(contents(&view), COMPOSED, "{base}");
        // What a tab from before pages reads is all still there, section by section.
        let listed: Vec<&str> =
            view["chapters"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(listed, ["p1", "c1", "s1", "s2", "c2", "s3", "p2", "c3", "s4"], "{base}");

        let one = ok(&mut app, &format!("{base}/pages/c1")).await;
        assert_eq!((&one["id"], &one["title"], &one["kind"]), (&json!("c1"), &json!("One"), &json!("text")));
        assert_eq!(flow(&one), opens(&[("c1", "plain"), ("s1", "break"), ("s2", "break")]), "{base}");
        assert_eq!(one["sections"][2]["content"], json!(paragraph_doc("Scene two.")));
        // Hidden titles and excluded text are not in the page at all.
        let raw = one.to_string();
        for hidden in ["Dawn", "Dusk", "Secret", "Never shown", "x1"] {
            assert!(!raw.contains(hidden), "{base}: {hidden} in {raw}");
        }
        // Any section names its page: a scene opens the chapter that holds it.
        for id in ["s1", "s2"] {
            assert_eq!(ok(&mut app, &format!("{base}/pages/{id}")).await, one, "{base} {id}");
        }
        // A chapter without text of its own starts with its scene, unmarked.
        let two = ok(&mut app, &format!("{base}/pages/s3")).await;
        assert_eq!(flow(&two), opens(&[("c2", "plain"), ("s3", "plain")]), "{base}");
        // A part is a title page, with its own text if it has any.
        let part = ok(&mut app, &format!("{base}/pages/p1")).await;
        assert_eq!((&part["kind"], &part["title"]), (&json!("title"), &json!("Part One")));
        assert_eq!(part["sections"][0]["content"], json!(""));
        let part = ok(&mut app, &format!("{base}/pages/p2")).await;
        assert_eq!(part["sections"][0]["content"], json!(paragraph_doc("Part two's epigraph.")));

        for gone in ["x1", "nowhere", book.as_str()] {
            let r = app.get(&format!("{base}/pages/{gone}")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{base} {gone}: {}", r.json);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_authors_page_settings_reach_readers_and_a_pin_keeps_the_ones_it_was_made_with() {
    let (mut app, book) = novel().await;
    let (live, _) = link(&mut app, &book, json!({})).await;
    let (pinned, _) = link(&mut app, &book, json!({ "pinned_commit": "HEAD" })).await;
    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_show_titles(p, m.as_str(), true).unwrap();
    });
    let one = ok(&mut app, &format!("/api/beta/{live}/pages/c1")).await;
    let titled = |id: &str, title: &str| (id.to_string(), "title".to_string(), Some(title.to_string()));
    assert_eq!(flow(&one), [opens(&[("c1", "plain")]).remove(0), titled("s1", "Dawn"), titled("s2", "Dusk")]);
    assert_eq!(one["sections"][1]["level"], json!(1), "one level below the page's own");
    let one = ok(&mut app, &format!("/api/beta/{pinned}/pages/c1")).await;
    assert_eq!(flow(&one), opens(&[("c1", "plain"), ("s1", "break"), ("s2", "break")]));

    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_page_level(p, m.as_str(), Some("Part")).unwrap();
    });
    let view = ok(&mut app, &format!("/api/beta/{live}")).await;
    assert_eq!(contents(&view), ["text 0 Part One: p1 c1 s1 s2 c2 s3", "text 0 Part Two: p2 c3 s4"]);
    assert_eq!(contents(&ok(&mut app, &format!("/api/beta/{pinned}")).await), COMPOSED);

    // A page a scene: the levels above it are title pages, chapters with text too.
    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_page_level(p, m.as_str(), Some("Scene")).unwrap();
    });
    let view = ok(&mut app, &format!("/api/books/{book}/reader")).await;
    assert_eq!(contents(&view)[..3], ["title 0 Part One: p1", "title 1 One: c1", "text 2 Dawn: s1"]);

    // The stack loses that level: the default again.
    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_levels(p, m.as_str(), &["Part".into(), "Chapter".into()]).unwrap();
    });
    let view = ok(&mut app, &format!("/api/beta/{live}")).await;
    assert_eq!(contents(&view), COMPOSED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limited_reader_is_told_nothing_of_what_lies_beyond() {
    let (mut app, book) = novel().await;
    for pin in [false, true] {
        // The author's list is [Part One, Part Two]; 0 opens the first.
        let mut spec = json!({ "max_chapter_index": 0 });
        if pin {
            spec["pinned_commit"] = json!("HEAD");
        }
        let (token, _) = link(&mut app, &book, spec).await;
        let view = ok(&mut app, &format!("/api/beta/{token}")).await;
        assert_eq!(contents(&view), COMPOSED[..3], "pin {pin}");
        for hidden in ["p2", "Part Two", "c3", "Three", "s4", "Night", "x1", "Secret"] {
            assert!(!view.to_string().contains(&format!("\"{hidden}\"")), "{hidden} in {view}");
        }
        for (id, want) in [
            ("s2", StatusCode::OK),
            ("p2", StatusCode::FORBIDDEN),
            ("c3", StatusCode::FORBIDDEN),
            ("s4", StatusCode::FORBIDDEN),
            ("x1", StatusCode::NOT_FOUND),
        ] {
            let r = app.get(&format!("/api/beta/{token}/pages/{id}")).await;
            assert_eq!(r.status, want, "{id} pin {pin}: {}", r.json);
        }
        // Commenting and keeping a place are held to the same limit, scene by scene.
        for (id, want) in
            [("s1", StatusCode::CREATED), ("s4", StatusCode::FORBIDDEN), ("x1", StatusCode::NOT_FOUND)]
        {
            let body = json!({
                "chapter_id": id, "selected_text": "Scene", "context_block": "Scene one.", "comment": "Hm."
            });
            let r = app.post(&format!("/api/beta/{token}/feedback"), &body).await;
            assert_eq!(r.status, want, "feedback on {id} pin {pin}: {}", r.json);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feedback_stays_on_its_scene() {
    let (mut app, book) = novel().await;
    let (token, _) = link(&mut app, &book, json!({})).await;
    let body = json!({
        "chapter_id": "s2", "selected_text": "Scene two", "context_block": "Scene two.", "comment": "Lovely."
    });
    let r = app.post(&format!("/api/beta/{token}/feedback"), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let author = ok(&mut app, &format!("/api/books/{book}/feedback")).await;
    assert_eq!(author[0]["chapter_id"], json!("s2"), "{author}");
    let reader = ok(&mut app, &format!("/api/beta/{token}/feedback")).await;
    assert_eq!(reader[0]["chapter_id"], json!("s2"), "{reader}");
}

async fn shelf(app: &mut TestApp) -> (Value, Value) {
    let shared = ok(app, "/api/shared-books").await;
    (shared[0]["chapter_count"].clone(), shared[0]["unread_count"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn places_saved_by_section_and_the_unread_count_hold_in_pages() {
    let (mut app, book) = novel().await;
    let (token, _) = link(&mut app, &book, json!({ "username": "author" })).await;
    // Three chapters: scenes and parts' title pages are not chapters to read.
    assert_eq!(shelf(&mut app).await, (json!(3), json!(3)));
    // What an older tab saved: a scene, or a part, with a page of its own.
    for (section, unread) in [("s1", 2), ("c1", 2), ("p1", 3), ("s3", 1), ("p2", 1), ("s4", 0)] {
        let r = app
            .put(&format!("/api/beta/{token}/progress"), &json!({ "chapter_id": section, "page": 4 }))
            .await;
        assert!(r.status.is_success(), "{section}: {}", r.json);
        assert_eq!(shelf(&mut app).await, (json!(3), json!(unread)), "after {section}");
        // It comes back as it was saved, and names the page that holds it now.
        let view = ok(&mut app, &format!("/api/beta/{token}")).await;
        assert_eq!((&view["last_chapter_id"], &view["last_page"]), (&json!(section), &json!(4)));
        let holds = view["pages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["sections"].as_array().unwrap().contains(&json!(section)))
            .count();
        assert_eq!(holds, 1, "{section}");
    }
    let r = app
        .post(
            &format!("/api/beta/{token}/bookmarks"),
            &json!({ "chapter_id": "s2", "page": 1, "label": "Dusk" }),
        )
        .await;
    assert!(r.status.is_success(), "{}", r.json);
    // The scene moves to another chapter: the bookmark and the place go with it.
    edit_project(&app, &book, |p| p.move_to(&NodeId::new("s2"), &NodeId::new("c3"), 0).map(|_| ()).unwrap());
    let view = ok(&mut app, &format!("/api/beta/{token}")).await;
    assert_eq!(view["bookmarks"][0]["chapter_id"], json!("s2"));
    assert_eq!(contents(&view)[4], "text 1 Three: c3 s2 s4");
    // The section it was saved on is cut from the book: everything is unread again.
    edit_project(&app, &book, |p| p.delete_subtree(&NodeId::new("s4")).map(|_| ()).unwrap());
    assert_eq!(shelf(&mut app).await, (json!(3), json!(3)));
}

/// A part whose scenes stand straight in it has no chapter of its own: it is one, on the
/// shelf as in the contents, and shows as unread until it is opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_part_holding_only_scenes_is_a_chapter_to_read() {
    let (mut app, book) = novel().await;
    let (token, _) = link(&mut app, &book, json!({ "username": "author" })).await;
    // s4 stays in Part Two; its chapter goes.
    edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new("s4"), &NodeId::new("p2"), 0).map(|_| ()).unwrap();
        p.delete_subtree(&NodeId::new("c3")).map(|_| ()).unwrap();
    });
    let numbers = |view: &Value| -> (Vec<Option<usize>>, usize) {
        let pages: Vec<plotweb_common::ReaderPage> = serde_json::from_value(view["pages"].clone()).unwrap();
        let number = |p: &plotweb_common::ReaderPage| plotweb_common::reader_chapter_number(&pages, &p.id);
        (pages.iter().map(number).collect(), plotweb_common::reader_chapter_total(&pages))
    };
    let view = ok(&mut app, &format!("/api/beta/{token}")).await;
    assert_eq!(contents(&view).last().unwrap(), "title 0 Part Two: p2 s4");
    assert_eq!(numbers(&view), (vec![None, Some(1), Some(2), Some(3)], 3));
    for (section, unread) in [("s3", 1), ("s4", 0)] {
        app.put(&format!("/api/beta/{token}/progress"), &json!({ "chapter_id": section, "page": 0 })).await;
        assert_eq!(shelf(&mut app).await, (json!(3), json!(unread)), "after {section}");
    }
    // Nothing but parts: as many chapters as parts.
    edit_project(&app, &book, |p| {
        for id in ["c1", "c2"] {
            p.delete_subtree(&NodeId::new(id)).map(|_| ()).unwrap();
        }
    });
    let view = ok(&mut app, &format!("/api/beta/{token}")).await;
    assert_eq!(numbers(&view), (vec![Some(1), Some(2)], 2));
    app.put(&format!("/api/beta/{token}/progress"), &json!({ "chapter_id": "p1", "page": 0 })).await;
    assert_eq!(shelf(&mut app).await, (json!(2), json!(1)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_pinned_before_pages_reads_as_it_did() {
    let (mut app, book) = novel().await;
    let (token, id) = link(&mut app, &book, json!({ "pinned_commit": "HEAD" })).await;
    let key = format!("_frozen/beta/{id}");
    let bytes = plotweb_server::sync::store_get(app.crdt_dir(), &key).unwrap().expect("a frozen copy");
    let mut copy: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(copy.as_object_mut().unwrap().remove("structure").is_some(), "{copy}");
    plotweb_server::sync::store_put(app.crdt_dir(), &key, &serde_json::to_vec(&copy).unwrap()).unwrap();

    let view = ok(&mut app, &format!("/api/beta/{token}")).await;
    assert!(view.get("pages").is_none(), "{view}");
    assert_eq!(view["chapters"].as_array().unwrap().len(), 9);
    let scene = ok(&mut app, &format!("/api/beta/{token}/chapters/s1")).await;
    assert_eq!(scene["content"], json!(paragraph_doc("Scene one.")));
    // Asked for a page, it answers with the section alone.
    let page = ok(&mut app, &format!("/api/beta/{token}/pages/s1")).await;
    assert_eq!((&page["title"], flow(&page)), (&json!("Dawn"), opens(&[("s1", "plain")])));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_book_is_served_as_it_was() {
    for flagged in [false, true] {
        let mut app = TestApp::new_frozen().await;
        app.flag_projects("");
        app.set_client(Some(SCHEMA_2_CLIENT));
        app.register("author", "password123").await;
        let book = app.create_book("Flat").await;
        let mut chapters = Vec::new();
        for title in ["One", "Two"] {
            chapters.push(app.create_chapter(&book, title).await);
        }
        if flagged {
            app.flag_projects(&book);
            app.boot_projects().await;
        }
        let (live, _) = link(&mut app, &book, json!({})).await;
        let (pinned, pinned_id) = link(&mut app, &book, json!({ "pinned_commit": "HEAD" })).await;
        for base in [format!("/api/beta/{live}"), format!("/api/beta/{pinned}")] {
            let view = ok(&mut app, &base).await;
            // Not a field more than before, so an old tab and a new one read the same.
            let mut fields: Vec<&str> = view.as_object().unwrap().keys().map(String::as_str).collect();
            fields.sort();
            assert_eq!(
                fields,
                [
                    "book_description", "book_title", "bookmarks", "chapters", "cover_image",
                    "font_settings", "last_chapter_id", "last_page", "reader_name"
                ],
                "{base} flagged={flagged}"
            );
            let r = app.get(&format!("{base}/pages/{}", chapters[1])).await;
            assert_eq!(flow(&r.json), opens(&[(&chapters[1], "plain")]));
        }
        let key = format!("_frozen/beta/{pinned_id}");
        let bytes = plotweb_server::sync::store_get(app.crdt_dir(), &key).unwrap().unwrap();
        let copy: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(copy.get("structure").is_none(), "the frozen copy is as before too: {copy}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_previews() {
    let (mut app, book) = novel().await;
    app.logout_local();
    for uri in [format!("/api/books/{book}/reader"), format!("/api/books/{book}/reader/pages/c1")] {
        assert_eq!(app.get(&uri).await.status, StatusCode::UNAUTHORIZED, "{uri}");
    }
    app.register("someone-else", "password123").await;
    for uri in [format!("/api/books/{book}/reader"), format!("/api/books/{book}/reader/pages/c1")] {
        assert_eq!(app.get(&uri).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deactivated_link_serves_no_page_and_images_go_through_the_token() {
    let (mut app, book) = novel().await;
    let image = format!(
        r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"image","attrs":{{"src":"/api/books/{book}/images/x.png"}}}}]}}]}}"#
    );
    edit_project(&app, &book, |p| {
        p.create_at(node("s5", "Plate", "Scene"), &NodeId::new("c1"), 3).unwrap();
    });
    write_body(&app, &book, "node:s5", &image);
    let (token, id) = link(&mut app, &book, json!({})).await;
    let page = ok(&mut app, &format!("/api/beta/{token}/pages/c1")).await;
    let content = page["sections"][3]["content"].as_str().unwrap();
    assert!(content.contains(&format!("/api/beta/{token}/images/x.png")), "{content}");
    assert_eq!(page["sections"][3]["opening"], json!("break"), "a picture is something to read");
    let own = ok(&mut app, &format!("/api/books/{book}/reader/pages/c1")).await;
    assert!(own["sections"][3]["content"].as_str().unwrap().contains(&format!("/api/books/{book}/images/")));

    let r = app.put(&format!("/api/books/{book}/beta-links/{id}"), &json!({ "active": false })).await;
    assert!(r.status.is_success(), "{}", r.json);
    assert_eq!(app.get(&format!("/api/beta/{token}/pages/c1")).await.status, StatusCode::FORBIDDEN);
}

// ── Export ───────────────────────────────────────────────────────────────────

async fn export(app: &mut TestApp, book: &str, query: &str) -> Vec<u8> {
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?{query}")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    bytes
}

fn entry(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut out = String::new();
    zip.by_name(name).unwrap_or_else(|e| panic!("{name}: {e}")).read_to_string(&mut out).unwrap();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_read_as_the_pages_do() {
    let (mut app, book) = novel().await;
    let md = String::from_utf8(export(&mut app, &book, "format=md").await).unwrap();
    assert_eq!(
        md,
        "# Part One\n\n## One\n\nChapter one.\n\n---\n\nScene one.\n\n---\n\nScene two.\n\n\
         ## Two\n\nScene three.\n\n\
         # Part Two\n\nPart two's epigraph.\n\n## Three\n\nChapter three.\n\n---\n\nScene four.\n"
    );
    // A top-level section takes everything in it, composed the same way.
    let part = String::from_utf8(export(&mut app, &book, "format=md&chapters=p2").await).unwrap();
    assert_eq!(
        part,
        "# Part Two\n\nPart two's epigraph.\n\n## Three\n\nChapter three.\n\n---\n\nScene four.\n"
    );
    let document = entry(&export(&mut app, &book, "format=docx").await, "word/document.xml");
    assert_eq!(document.matches("* * *").count(), 3, "{document}");
    assert!(!document.contains("Dawn") && !document.contains("Never shown"));
    let epub = export(&mut app, &book, "format=epub").await;
    let one = entry(&epub, "OEBPS/chapter_2.xhtml");
    assert!(one.contains("Chapter one.") && one.contains("Scene two.") && one.contains("<hr/>"), "{one}");
    let toc = entry(&epub, "OEBPS/toc.ncx");
    assert_eq!(toc.matches("<navPoint").count(), 5, "{toc}");
    assert!(!toc.contains("Dawn"), "{toc}");

    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_show_titles(p, m.as_str(), true).unwrap();
    });
    let md = String::from_utf8(export(&mut app, &book, "format=md").await).unwrap();
    assert!(md.contains("Chapter one.\n\n### Dawn\n\nScene one.\n\n### Dusk\n\nScene two.\n\n## Two\n\n### Noon\n"), "{md}");
    assert!(!md.contains("---"), "{md}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_leaves_the_page_settings_alone_like_the_level_stack() {
    use plotweb_server::checkpoint::{self, Trigger};
    let (mut app, book) = novel().await;
    let target = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record").expect("a checkpoint");
    edit_project(&app, &book, |p| {
        let m = root(p);
        binder::set_show_titles(p, m.as_str(), true).unwrap();
        binder::set_page_level(p, m.as_str(), Some("Scene")).unwrap();
        binder::set_levels(p, m.as_str(), &["Part".into(), "Chapter".into(), "Scene".into(), "Beat".into()]).unwrap();
        p.delete_subtree(&NodeId::new("c2")).unwrap();
    });
    let r = app.post(&format!("/api/books/{book}/history/{target}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let (p, _) = plotweb_server::projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert!(p.tree().included("c2"), "the chapter is back");
    let meta = p.manuscripts()[&root(&p)].clone();
    assert_eq!(meta.levels.len(), 4);
    assert_eq!((meta.page_level.as_deref(), meta.show_titles), (Some("Scene"), true));
}
