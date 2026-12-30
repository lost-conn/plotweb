//! Phase P, slice P5: the reading surfaces walk the manuscript tree.
//!
//! Export, the dashboard's word count, beta readers' live views and version history
//! read a book through one tree walk (`plotweb_server::manuscript`). Two halves:
//!
//! - **Parity**: for a flat book (every book today), served from `book:` or from its
//!   project, every surface's output is exactly what the legacy chapter list gives —
//!   export bytes, counts, beta views.
//! - **Trees**: nested scenes, containers, `node:` bodies, excluded, trashed and
//!   recovered nodes, read in tree order with only included nodes; checkpoints that
//!   record and restore the tree, and refuse what a book cannot hold.

use crate::common;

use std::io::Read;

use axum::http::StatusCode;
use common::{SCHEMA_2_CLIENT, TestApp, edit_project, paragraph_doc, write_body};
use plotweb_common::tree::{Kind, NOTES_ROOT, NodeId, NodeRecord};
use plotweb_crdt::project::{ManuscriptView, Project};
use plotweb_export::{ExportChapter, ExportFormat, ExportInput};
use plotweb_server::checkpoint::{self, RestoreChapter, RestoreError, Trigger};
use plotweb_server::projects;
use serde_json::{json, Value};

/// A frozen (production-shaped) server, a signed-in schema-2 client, and a book with
/// three chapters ("One" and "Three" with prose, "Two" empty), served from its project
/// when `flagged`, else from `book:`.
async fn flat_book(flagged: bool) -> (TestApp, String, Vec<String>) {
    let mut app = TestApp::new_frozen().await;
    // These tests decide what is flagged themselves.
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Tree Book").await;
    let mut chapters = Vec::new();
    for (title, text) in [("One", Some("First words.")), ("Two", None), ("Three", Some("Third &amp; last words."))] {
        let ch = app.create_chapter(&book, title).await;
        if let Some(text) = text {
            let r = app
                .put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "content": paragraph_doc(text) }))
                .await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        }
        chapters.push(ch);
    }
    if flagged {
        app.flag_projects(&book);
        app.boot_projects().await;
        assert!(projects::load_blocking(app.crdt_dir(), &book).unwrap().is_some(), "the project exists");
    }
    (app, book, chapters)
}

async fn chapter_list(app: &mut TestApp, book: &str) -> Vec<Value> {
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().clone()
}

async fn export(app: &mut TestApp, book: &str, query: &str) -> Vec<u8> {
    let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?{query}")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    bytes
}

/// `text` with every `w14:paraId="…"` value emptied.
fn without_para_ids(text: &str) -> String {
    const ATTR: &str = "w14:paraId=\"";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(ATTR) {
        out.push_str(&rest[..at + ATTR.len()]);
        rest = &rest[at + ATTR.len()..];
        rest = &rest[rest.find('"').unwrap_or(rest.len())..];
    }
    out.push_str(rest);
    out
}

/// The entries of a zip, by name, leaving out those that hold a generation date or a
/// random identifier (DOCX `docProps/core.xml`, EPUB `content.opf`); the EPUB contents
/// (`toc.ncx`) is kept from its `<navMap>` on, and DOCX paragraph ids are emptied.
fn zip_entries(bytes: &[u8]) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let name = file.name().to_string();
        if name.ends_with("core.xml") || name.ends_with("content.opf") {
            continue;
        }
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).unwrap();
        let mut text = String::from_utf8_lossy(&raw).to_string();
        if name.ends_with("toc.ncx") {
            text = text[text.find("<navMap>").expect("a navMap")..].to_string();
        }
        // docx's paragraph ids come from a counter the whole test process shares, so
        // exports made in parallel by other tests number them differently.
        out.push((name, without_para_ids(&text)));
    }
    out
}

async fn beta_link(app: &mut TestApp, book: &str) -> String {
    let r = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Reader" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.json["token"].as_str().unwrap().to_string()
}

fn ids(list: &[Value]) -> Vec<String> {
    list.iter().map(|c| c["id"].as_str().unwrap().to_string()).collect()
}

// ── Parity: a flat book reads exactly as its chapter list ───────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_book_exports_exactly_its_chapter_list() {
    for flagged in [false, true] {
        let (mut app, book, chapters) = flat_book(flagged).await;
        let listed = chapter_list(&mut app, &book).await;
        let meta = app.get(&format!("/api/books/{book}")).await.json;
        let input = |only: &[&str]| ExportInput {
            presets: Default::default(),
            title: meta["title"].as_str().unwrap().to_string(),
            description: meta["description"].as_str().unwrap_or_default().to_string(),
            chapters: listed
                .iter()
                .filter(|c| only.is_empty() || only.contains(&c["id"].as_str().unwrap()))
                .map(|c| {
                    ExportChapter::chapter(c["title"].as_str().unwrap(), c["content"].as_str().unwrap())
                })
                .collect(),
        };
        let all = input(&[]);

        let md = export(&mut app, &book, "format=md").await;
        let want = plotweb_export::export(&all, ExportFormat::Markdown).unwrap();
        assert_eq!(String::from_utf8(md).unwrap(), String::from_utf8(want).unwrap(), "flagged={flagged}");
        for (query, format) in [("format=docx", ExportFormat::Docx), ("format=epub", ExportFormat::Epub)] {
            let got = export(&mut app, &book, query).await;
            let want = plotweb_export::export(&all, format).unwrap();
            assert_eq!(zip_entries(&got), zip_entries(&want), "{query}, flagged={flagged}");
        }
        // A subset stays in book order, whatever order it was asked in.
        let subset = export(&mut app, &book, &format!("format=md&chapters={},{}", chapters[2], chapters[0])).await;
        let want = plotweb_export::export(&input(&[&chapters[0], &chapters[2]]), ExportFormat::Markdown).unwrap();
        assert_eq!(subset, want, "flagged={flagged}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_book_counts_and_shows_beta_readers_exactly_its_chapter_list() {
    for flagged in [false, true] {
        let (mut app, book, _) = flat_book(flagged).await;
        let listed = chapter_list(&mut app, &book).await;
        let total: u64 = listed.iter().map(|c| c["word_count"].as_u64().unwrap()).sum();
        assert!(total > 0);
        let r = app.get(&format!("/api/books/{book}")).await;
        assert_eq!(r.json["word_count"].as_u64(), Some(total), "flagged={flagged}");
        let r = app.get("/api/books").await;
        let card = r.json.as_array().unwrap().iter().find(|b| b["id"] == json!(book)).unwrap().clone();
        assert_eq!(card["word_count"].as_u64(), Some(total), "flagged={flagged}");

        let link = beta_link(&mut app, &book).await;
        let view = app.get(&format!("/api/beta/{link}")).await;
        assert_eq!(view.status, StatusCode::OK, "{}", view.json);
        let shown = view.json["chapters"].as_array().unwrap();
        let want: Vec<(Value, Value, Value)> =
            listed.iter().map(|c| (c["id"].clone(), c["title"].clone(), c["sort_order"].clone())).collect();
        let got: Vec<(Value, Value, Value)> =
            shown.iter().map(|c| (c["id"].clone(), c["title"].clone(), c["sort_order"].clone())).collect();
        assert_eq!(got, want, "flagged={flagged}");
        for c in &listed {
            let r = app.get(&format!("/api/beta/{link}/chapters/{}", c["id"].as_str().unwrap())).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.json);
            for field in ["id", "title", "content", "sort_order", "word_count"] {
                assert_eq!(r.json[field], c[field], "{field}, flagged={flagged}");
            }
        }
    }
}

// ── Trees ────────────────────────────────────────────────────────────────────

fn node(id: &str, title: &str, body: Option<&str>) -> NodeRecord {
    let mut r = NodeRecord::new(NodeId::new(id), Kind::Node);
    r.title = title.into();
    r.body = body.map(str::to_string);
    r
}

/// [`flat_book`] (served from its project) reshaped by a schema-2 device:
///
/// ```text
/// One            chapter:c1  "First words."
///   A scene      node:s1     "Scene words here."
///   (Gone)       node:gone   in the trash
/// Part Two       no body
///   Two          chapter:c2  "Second words."
/// Three          chapter:c3  excluded
/// (Lost)         node:lost   moved into a note deleted meanwhile: recovered at the notes root
/// ```
async fn nested_book() -> (TestApp, String, Vec<String>) {
    let (mut app, book, chapters) = flat_book(true).await;
    let r = app
        .put(
            &format!("/api/books/{book}/chapters/{}", chapters[1]),
            &json!({ "content": paragraph_doc("Second words.") }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let (c1, c2, c3) = (NodeId::new(chapters[0].as_str()), NodeId::new(chapters[1].as_str()), NodeId::new(chapters[2].as_str()));
    let root = NodeId::new(book.as_str());
    edit_project(&app, &book, |p| {
        p.create_at(node("s1", "A scene", Some("node:s1")), &c1, 0).unwrap();
        p.create_at(node("gone", "Gone", Some("node:gone")), &c1, 1).unwrap();
        p.delete_subtree(&NodeId::new("gone")).unwrap();
        p.create_at(node("part", "Part Two", None), &root, 1).unwrap();
        p.move_to(&c2, &NodeId::new("part"), 0).unwrap();
        p.set_fields(&c3, |r| r.excluded = true).unwrap();
        p.create_at(node("lost", "Lost", Some("node:lost")), &root, 3).unwrap();
        p.create_at(node("folder", "Folder", None), &NodeId::notes_root(), 0).unwrap();
        // Two devices: one deletes the note, the other files "Lost" into it.
        let mut other = Project::load(&p.save()).unwrap();
        other.delete_subtree(&NodeId::new("folder")).unwrap();
        p.move_to(&NodeId::new("lost"), &NodeId::new("folder"), 0).unwrap();
        p.merge(&mut other).unwrap();
        let tree = p.tree();
        assert!(tree.is_recovered("lost") && tree.is_live("lost"), "Lost is recovered");
    });
    write_body(&app, &book, "node:s1", &paragraph_doc("Scene words here."));
    write_body(&app, &book, "node:gone", &paragraph_doc("Trashed words."));
    write_body(&app, &book, "node:lost", &paragraph_doc("Lost words."));
    write_body(&app, &book, &format!("chapter:{}", chapters[2]), &paragraph_doc("Excluded words."));
    (app, book, chapters)
}

fn view(app: &TestApp, book: &str) -> ManuscriptView {
    let (project, _) = projects::load_blocking(app.crdt_dir(), book).unwrap().unwrap();
    ManuscriptView::of_project(&project)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_manuscript_exports_in_tree_order_composed_into_pages() {
    let (mut app, book, chapters) = nested_book().await;
    let md = String::from_utf8(export(&mut app, &book, "format=md").await).unwrap();
    // "Two" keeps its role (Chapter, level 1 of the manuscript's levels) though it is
    // nested; the scene and the part have no role in the levels, so their depth decides.
    // The scene flows in its chapter after a break (`tests/reader_pages.rs`).
    assert_eq!(
        md,
        "# One\n\nFirst words.\n\n---\n\nScene words here.\n\n# Part Two\n\n# Two\n\nSecond words.\n"
    );
    for hidden in ["Excluded", "Trashed", "Lost"] {
        assert!(!md.contains(hidden), "{hidden} must not be exported");
    }
    // Selecting a section selects what is nested in it.
    let part = String::from_utf8(export(&mut app, &book, "format=md&chapters=part").await).unwrap();
    assert_eq!(part, "# Part Two\n\n# Two\n\nSecond words.\n");
    let one = String::from_utf8(export(&mut app, &book, &format!("format=md&chapters={}", chapters[0])).await).unwrap();
    assert!(one.contains("Scene words here.") && !one.contains("Second"), "{one}");

    let docx = zip_entries(&export(&mut app, &book, "format=docx").await);
    let document = &docx.iter().find(|(n, _)| n == "word/document.xml").unwrap().1;
    assert!(document.contains("* * *") && document.contains("Scene words here."));
    assert!(!document.contains("Excluded words."));
    let epub = zip_entries(&export(&mut app, &book, "format=epub").await);
    let one = &epub.iter().find(|(n, _)| n.ends_with("chapter_1.xhtml")).unwrap().1;
    assert!(one.contains("<hr/>") && one.contains("Scene words here."), "{one}");
    assert_eq!(epub.iter().filter(|(n, _)| n.contains("chapter_")).count(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn counts_and_beta_readers_see_only_included_nodes_in_tree_order() {
    let (mut app, book, chapters) = nested_book().await;
    // First words. (2) + Scene words here. (3) + Second words. (2).
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.json["word_count"].as_u64(), Some(7), "{}", r.json);

    let link = beta_link(&mut app, &book).await;
    let r = app.get(&format!("/api/beta/{link}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let shown = r.json["chapters"].as_array().unwrap().clone();
    assert_eq!(ids(&shown), [chapters[0].as_str(), "s1", "part", chapters[1].as_str()]);
    let r = app.get(&format!("/api/beta/{link}/chapters/s1")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["content"], json!(paragraph_doc("Scene words here.")));
    assert_eq!(r.json["sort_order"], json!(1));
    let r = app.get(&format!("/api/beta/{link}/chapters/part")).await;
    assert_eq!((r.status, r.json["content"].as_str()), (StatusCode::OK, Some("")));
    for hidden in [chapters[2].as_str(), "gone", "lost", "folder"] {
        let r = app.get(&format!("/api/beta/{link}/chapters/{hidden}")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{hidden}: {}", r.json);
    }

    // A reader's limit counts the top-level chapter list the author sets it from
    // ([One, Part Two, Three (excluded)]): a scene goes with its chapter, a chapter
    // with its part, live or pinned.
    let c2 = chapters[1].as_str();
    for pinned in [false, true] {
        for (max, want) in [
            (0, vec![chapters[0].as_str(), "s1"]),
            (1, vec![chapters[0].as_str(), "s1", "part", c2]),
            (2, vec![chapters[0].as_str(), "s1", "part", c2]),
        ] {
            let token = limited_link(&mut app, &book, max, pinned).await;
            let r = app.get(&format!("/api/beta/{token}")).await;
            assert_eq!(ids(r.json["chapters"].as_array().unwrap()), want, "max {max} pinned {pinned}");
            let closed = if max >= 1 { StatusCode::OK } else { StatusCode::FORBIDDEN };
            for (id, expect) in [
                ("s1", StatusCode::OK),
                ("part", closed),
                (c2, closed),
                // Excluded: never a section, whatever the limit.
                (chapters[2].as_str(), StatusCode::NOT_FOUND),
            ] {
                let r = app.get(&format!("/api/beta/{token}/chapters/{id}")).await;
                assert_eq!(r.status, expect, "{id} at max {max} pinned {pinned}: {}", r.json);
            }
        }
    }
}

/// A beta link limited to `max` (pinned to the book as it is now when `pinned`).
async fn limited_link(app: &mut TestApp, book: &str, max: i64, pinned: bool) -> String {
    let mut body = json!({ "reader_name": format!("Reader {max}"), "max_chapter_index": max });
    if pinned {
        body["pinned_commit"] = json!("HEAD");
    }
    let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.json["token"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_limit_counts_excluded_chapters_as_the_author_sees_them() {
    let (mut app, book, chapters) = flat_book(true).await;
    // The author excludes "Two": the chapter list still shows [One, Two, Three].
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(chapters[1].as_str()), |r| r.excluded = true).unwrap();
    });
    for pinned in [false, true] {
        // Limited to index 1 ("Two", excluded): "Three" (index 2) stays closed.
        let token = limited_link(&mut app, &book, 1, pinned).await;
        let r = app.get(&format!("/api/beta/{token}")).await;
        assert_eq!(ids(r.json["chapters"].as_array().unwrap()), [chapters[0].as_str()], "pinned {pinned}");
        let r = app.get(&format!("/api/beta/{token}/chapters/{}", chapters[2])).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "pinned {pinned}: {}", r.json);
        let r = app.get(&format!("/api/beta/{token}/chapters/{}", chapters[1])).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "an excluded chapter is never readable");
        // Index 2 reaches "Three", still as the second section a reader sees.
        let token = limited_link(&mut app, &book, 2, pinned).await;
        let r = app.get(&format!("/api/beta/{token}")).await;
        assert_eq!(ids(r.json["chapters"].as_array().unwrap()), [chapters[0].as_str(), chapters[2].as_str()]);
        let r = app.get(&format!("/api/beta/{token}/chapters/{}", chapters[2])).await;
        assert_eq!((r.status, r.json["sort_order"].clone()), (StatusCode::OK, json!(1)), "{}", r.json);
    }
}

// ── Version history ──────────────────────────────────────────────────────────

async fn record(app: &TestApp, book: &str) -> String {
    checkpoint::record(app.state(), book, Trigger::Quiet)
        .await
        .expect("record")
        .expect("a checkpoint")
}

fn body_text(app: &TestApp, doc: &str) -> String {
    let bytes = plotweb_server::sync::canonical_snapshot(app.crdt_dir(), doc).unwrap().unwrap();
    plotweb_crdt::materialize_body(&bytes).unwrap()
}

fn shape(view: &ManuscriptView) -> Vec<(String, Option<String>, bool, Option<String>)> {
    let root = view.manuscript.clone().unwrap();
    view.manuscript_nodes()
        .into_iter()
        .map(|n| {
            let r = view.record(n.as_str()).unwrap();
            let parent = view.tree.parent(n.as_str()).filter(|p| **p != root).map(|p| p.0.clone());
            (n.0.clone(), parent, r.excluded, r.body.clone())
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_version_of_a_tree_lists_its_sections_and_comes_back_whole() {
    let (mut app, book, chapters) = nested_book().await;
    let cp = record(&app, &book).await;
    let recorded = shape(&view(&app, &book));

    // The version lists what a reader saw then.
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(r.json.as_array().unwrap()), [chapters[0].as_str(), "s1", "part", chapters[1].as_str()]);
    let r = app.get(&format!("/api/books/{book}/history/{cp}/chapters/s1")).await;
    assert_eq!(r.json["content"], json!(paragraph_doc("Scene words here.")));

    // Then the book changes shape and text.
    let (c1, c2, c3) = (NodeId::new(chapters[0].as_str()), NodeId::new(chapters[1].as_str()), NodeId::new(chapters[2].as_str()));
    let root = NodeId::new(book.as_str());
    edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new("s1"), &root, 0).unwrap();
        p.move_to(&c2, &c1, 0).unwrap();
        p.delete_subtree(&NodeId::new("part")).unwrap();
        p.set_fields(&c3, |r| r.excluded = false).unwrap();
        p.create_at(node("later", "Later", Some("node:later")), &root, 0).unwrap();
    });
    write_body(&app, &book, "node:s1", &paragraph_doc("Rewritten scene."));
    write_body(&app, &book, "node:later", &paragraph_doc("Added later."));
    let between = record(&app, &book).await;
    assert_ne!(between, cp);

    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    assert_eq!(shape(&now), recorded, "the tree is back exactly");
    assert_eq!(body_text(&app, "node:s1"), paragraph_doc("Scene words here."));
    assert!(now.tree.is_deleted("later"), "what the version did not have went to the trash");
    // The version restored over is kept, with the node added after.
    let r = app.get(&format!("/api/books/{book}/history/{between}/chapters/later")).await;
    assert_eq!(r.json["content"], json!(paragraph_doc("Added later.")));
    // And the restored version is recorded as the newest checkpoint, the same tree.
    let r = app.get(&format!("/api/books/{book}/history?archived=false")).await;
    let newest = r.json[0]["oid"].as_str().unwrap().to_string();
    assert!(r.json[0]["message"].as_str().unwrap().starts_with("Restored to:"), "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/history/{newest}/chapters")).await;
    assert_eq!(ids(r.json.as_array().unwrap()), [chapters[0].as_str(), "s1", "part", chapters[1].as_str()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_version_flattens_a_nested_project() {
    let (app, book, chapters) = nested_book().await;
    // What a version 1 snapshot or a git commit brings back: three plain chapters.
    let target: Vec<RestoreChapter> = ["One", "Two", "Three"]
        .iter()
        .zip(&chapters)
        .map(|(title, id)| RestoreChapter::chapter(id.clone(), title.to_string(), paragraph_doc(title)))
        .collect();
    checkpoint::restore(app.state(), &book, target, "flat").await.expect("restore");
    let now = view(&app, &book);
    assert!(now.is_flat(), "{:?}", shape(&now));
    let order: Vec<String> = now.sections().into_iter().map(|s| s.id.0).collect();
    assert_eq!(order, chapters);
    assert!(now.tree.is_deleted("s1") && now.tree.is_deleted("part"));
    assert_eq!(body_text(&app, &format!("chapter:{}", chapters[2])), paragraph_doc("Three"));
    // The scene's text is still in the version kept before the restore.
    let cps = checkpoint::list(app.state(), &book).await;
    let before = cps.iter().find(|c| c.kind == "edit").expect("the version restored over");
    let snapshot = checkpoint::load_snapshot(app.state(), &book, before).await.unwrap();
    assert!(snapshot.chapters.iter().any(|c| c.id == "s1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tree_a_book_cannot_hold_is_refused_and_nothing_changes() {
    let (app, book, chapters) = flat_book(false).await;
    let before = common::canonical_structure(&app, &book);
    let mut scene = RestoreChapter::chapter("s1".into(), "A scene".into(), paragraph_doc("Scene."));
    scene.parent = Some(chapters[0].clone());
    scene.body = Some("node:s1".into());
    let mut target: Vec<RestoreChapter> = chapters
        .iter()
        .map(|id| RestoreChapter::chapter(id.clone(), "Same".into(), String::new()))
        .collect();
    target.insert(1, scene);
    let history_before = checkpoint::list(app.state(), &book).await.len();
    match checkpoint::restore(app.state(), &book, target, "nested").await {
        Err(RestoreError::Unexpressible(e)) => assert!(e.contains("cannot hold"), "{e}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(common::canonical_structure(&app, &book), before, "book: untouched");
    assert_eq!(checkpoint::list(app.state(), &book).await.len(), history_before, "nothing recorded");
    assert!(plotweb_server::sync::canonical_snapshot(app.crdt_dir(), "node:s1").unwrap().is_none());
}

/// The checkpoint a restore took of the version it replaced.
async fn kept_before_restore(app: &TestApp, book: &str) -> checkpoint::Snapshot {
    let cps = checkpoint::list(app.state(), book).await;
    let restored = cps.iter().position(|c| c.kind == "restore").expect("a restore checkpoint");
    let before = &cps[restored + 1];
    checkpoint::load_snapshot(app.state(), book, before).await.unwrap()
}

/// The author cuts chapter One to the notes, rewrites it, and files a note under it.
fn cut_and_file(app: &TestApp, book: &str, c1: &str) {
    edit_project(app, book, |p| {
        p.move_to(&NodeId::new(c1), &NodeId::notes_root(), 0).unwrap();
        p.create_at(node("research", "Research", Some("note:research")), &NodeId::new(c1), 0).unwrap();
    });
    write_body(app, book, &format!("chapter:{c1}"), &paragraph_doc("Rewritten after the cut."));
    write_body(app, book, "note:research", &paragraph_doc("Research notes."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_brought_back_from_the_notes_keeps_its_text_and_comes_alone() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c1 = chapters[0].clone();
    let cp = record(&app, &book).await;
    cut_and_file(&app, &book, &c1);

    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    let order: Vec<String> = now.sections().into_iter().map(|s| s.id.0).collect();
    assert_eq!(order, chapters, "the version's chapters, nothing else");
    assert_eq!(body_text(&app, &format!("chapter:{c1}")), paragraph_doc("First words."));
    // The note filed under it is detached to the notes: never trashed, never text.
    assert_eq!(now.tree.parent("research").map(|n| n.as_str()), Some(NOTES_ROOT));
    assert!(now.tree.is_live("research") && !now.tree.included("research"));
    assert_eq!(body_text(&app, "note:research"), paragraph_doc("Research notes."));

    // The rewrite, which no manuscript checkpoint held, is kept aside: readable
    // through the history API, but not one of the version's chapters.
    let kept = kept_before_restore(&app, &book).await;
    let aside = kept.aside.iter().find(|c| c.id == c1).expect("kept aside");
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, aside).await.as_deref(),
        Some(paragraph_doc("Rewritten after the cut.").as_str())
    );
    let cps = checkpoint::list(app.state(), &book).await;
    let before = cps.iter().position(|c| c.kind == "restore").unwrap() + 1;
    let oid = cps[before].id.clone();
    let r = app.get(&format!("/api/books/{book}/history/{oid}/aside")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json[0]["id"], json!(c1));
    assert_eq!(r.json[0]["content"], json!(paragraph_doc("Rewritten after the cut.")));
    let r = app.get(&format!("/api/books/{book}/history/{oid}/chapters")).await;
    assert_eq!(ids(r.json.as_array().unwrap()), &chapters[1..], "the version's chapters only");
    let r = app.get(&format!("/api/books/{book}/history/{oid}/chapters/{c1}")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
    // A checkpoint with nothing aside lists nothing there.
    let r = app.get(&format!("/api/books/{book}/history/{cp}/aside")).await;
    assert_eq!(r.json, json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trashed_chapter_brought_back_keeps_its_text() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c3 = chapters[2].clone();
    let cp = record(&app, &book).await;
    write_body(&app, &book, &format!("chapter:{c3}"), &paragraph_doc("Last edit before the bin."));
    edit_project(&app, &book, |p| {
        p.create_at(node("research", "Research", Some("note:research")), &NodeId::new(c3.as_str()), 0).unwrap();
        p.delete_subtree(&NodeId::new(c3.as_str())).unwrap();
    });
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    assert!(now.tree.included(c3.as_str()));
    // The note that went to the trash with it stays in the trash.
    assert!(now.tree.is_deleted("research"));
    let kept = kept_before_restore(&app, &book).await;
    let aside = kept.aside.iter().find(|c| c.id == c3).expect("kept aside");
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, aside).await.as_deref(),
        Some(paragraph_doc("Last edit before the bin.").as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_that_cannot_be_kept_aside_refuses_the_restore() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c1 = chapters[0].clone();
    let cp = record(&app, &book).await;
    cut_and_file(&app, &book, &c1);
    // The cut chapter's document becomes unreadable.
    let doc = format!("chapter:{c1}");
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = plotweb_server::sync::read_manifest(&store, &doc).unwrap().unwrap();
    let key = match m.generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    };
    plotweb_server::sync::store_put(app.crdt_dir(), &key, b"not a document").unwrap();
    let before = shape(&view(&app, &book));

    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", r.json);
    let now = view(&app, &book);
    assert_eq!(shape(&now), before, "nothing restored");
    assert_eq!(now.tree.parent(c1.as_str()).map(|n| n.as_str()), Some(NOTES_ROOT));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_keeps_a_body_the_version_does_not_name() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c1 = chapters[0].clone();
    let cp = record(&app, &book).await;
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(c1.as_str()), |r| r.body = Some("node:rewrite".into())).unwrap();
    });
    write_body(&app, &book, "node:rewrite", &paragraph_doc("A fresh draft."));
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    // The node keeps the document it has; the version's text is written into it.
    assert_eq!(now.record(c1.as_str()).unwrap().body.as_deref(), Some("node:rewrite"));
    assert_eq!(body_text(&app, "node:rewrite"), paragraph_doc("First words."));
    // The draft it held is in the checkpoint taken before the restore.
    let kept = kept_before_restore(&app, &book).await;
    let entry = kept.chapter(&c1).expect("recorded");
    assert_eq!(entry.body.as_deref(), Some("node:rewrite"));
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, entry).await.as_deref(),
        Some(paragraph_doc("A fresh draft.").as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_restore_leaves_no_spurious_checkpoint_behind() {
    let (app, book, chapters) = flat_book(true).await;
    let c1 = chapters[0].clone();
    record(&app, &book).await;
    cut_and_file(&app, &book, &c1);
    record(&app, &book).await;
    // A version the tree refuses (a node under a parent it never places), after the
    // cut chapter's text was kept aside.
    let mut target: Vec<RestoreChapter> = chapters
        .iter()
        .map(|id| RestoreChapter::chapter(id.clone(), "Same".into(), paragraph_doc("Same.")))
        .collect();
    let mut orphan = RestoreChapter::chapter("x1".into(), "Orphan".into(), String::new());
    orphan.parent = Some("ghost".into());
    orphan.body = Some("node:x1".into());
    target.push(orphan);
    match checkpoint::restore(app.state(), &book, target, "refused").await {
        Err(RestoreError::Conflict(_)) => {}
        other => panic!("expected a conflict, got {other:?}"),
    }
    let cps = checkpoint::list(app.state(), &book).await;
    let newest = checkpoint::load_snapshot(app.state(), &book, &cps[0]).await.unwrap();
    assert!(newest.aside.iter().any(|a| a.id == c1), "the text was kept aside");
    // The manuscript did not change: the next capture records nothing.
    let next = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    assert_eq!(next, None);
    assert_eq!(checkpoint::list(app.state(), &book).await.len(), cps.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_the_node_no_longer_names_is_kept_before_it_is_written() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c1 = chapters[0].clone();
    let cp = record(&app, &book).await;
    // The chapter becomes a container; its old document is edited meanwhile.
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(c1.as_str()), |r| r.body = None).unwrap();
    });
    write_body(&app, &book, &format!("chapter:{c1}"), &paragraph_doc("Edited while unnamed."));
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(body_text(&app, &format!("chapter:{c1}")), paragraph_doc("First words."));
    let kept = kept_before_restore(&app, &book).await;
    let aside = kept.aside.iter().find(|c| c.id == c1).expect("kept aside");
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, aside).await.as_deref(),
        Some(paragraph_doc("Edited while unnamed.").as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_root_keeps_its_body_and_the_one_the_version_named_is_kept() {
    let (mut app, book, _chapters) = flat_book(true).await;
    let root = NodeId::new(book.as_str());
    edit_project(&app, &book, |p| {
        p.set_fields(&root, |r| r.body = Some("node:front".into())).unwrap();
    });
    write_body(&app, &book, "node:front", &paragraph_doc("Front matter."));
    let cp = record(&app, &book).await;
    // The root now names another document; the old one is edited meanwhile.
    edit_project(&app, &book, |p| {
        p.set_fields(&root, |r| r.body = Some("node:front2".into())).unwrap();
    });
    write_body(&app, &book, "node:front2", &paragraph_doc("New front."));
    write_body(&app, &book, "node:front", &paragraph_doc("Front edited later."));
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    assert_eq!(now.record(book.as_str()).unwrap().body.as_deref(), Some("node:front2"));
    assert_eq!(body_text(&app, "node:front2"), paragraph_doc("Front matter."));
    // Both texts the restore wrote over or unnamed are in the checkpoint before it.
    let kept = kept_before_restore(&app, &book).await;
    let root_entry = kept.chapter(&book).expect("the root's body");
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, root_entry).await.as_deref(),
        Some(paragraph_doc("New front.").as_str())
    );
    let aside = kept.aside.iter().find(|a| a.body.as_deref() == Some("node:front")).expect("kept aside");
    assert_eq!(
        checkpoint::chapter_content(app.state(), &book, aside).await.as_deref(),
        Some(paragraph_doc("Front edited later.").as_str())
    );
}

// ── Phase P, P8a: a scene card never reaches a reader ────────────────────────

/// Everything a reader can be shown of `book`: the export bytes in every format, the
/// author's Preview (the book and each section's page), and a beta reader's live view
/// (the book, each section, each section's page), plus the chapter list and the count.
async fn what_readers_see(app: &mut TestApp, book: &str, link: &str, sections: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let md = export(app, book, "format=md").await;
    out.push(("md".to_string(), String::from_utf8(md).unwrap()));
    // Every format the server exports (PDF answers 501): the zips entry by entry.
    for format in ["docx", "epub"] {
        let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?format={format}")).await;
        assert_eq!(status, StatusCode::OK, "export {format}");
        out.push((format.to_string(), format!("{:?}", zip_entries(&bytes))));
    }
    let mut urls = vec![
        format!("/api/books/{book}/reader"),
        format!("/api/beta/{link}"),
        format!("/api/books/{book}/chapters"),
        format!("/api/books/{book}/sections"),
    ];
    for s in sections {
        urls.push(format!("/api/books/{book}/reader/pages/{s}"));
        urls.push(format!("/api/beta/{link}/pages/{s}"));
        urls.push(format!("/api/beta/{link}/chapters/{s}"));
    }
    for url in urls {
        let r = app.get(&url).await;
        assert_eq!(r.status, StatusCode::OK, "{url}: {}", r.json);
        out.push((url, r.json.to_string()));
    }
    let r = app.get(&format!("/api/books/{book}")).await;
    out.push(("word_count".to_string(), r.json["word_count"].to_string()));
    out
}

async fn new_note(app: &mut TestApp, book: &str, title: &str) -> String {
    let r = app.post(&format!("/api/books/{book}/notes"), &json!({ "title": title })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.id()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scene_card_never_reaches_a_reader_nor_a_checkpoint() {
    use plotweb_crdt::project::binder::{self, NewNode};
    use plotweb_crdt::project::card::{self, CardPatch};
    use plotweb_crdt::project::native;

    let (mut app, book, chapters) = flat_book(true).await;
    let ines = new_note(&mut app, &book, "Ines Varga").await;
    let flats = new_note(&mut app, &book, "The Salt Flats").await;
    let tamsin = new_note(&mut app, &book, "Tamsin Holt").await;
    // A nested scene, so readers turn through composed pages, not one page a chapter.
    edit_project(&app, &book, |p| {
        native::apply(p, |p| binder::create(p, "s1", "Dawn", &chapters[0], 0, NewNode::Section)).unwrap();
    });
    write_body(&app, &book, "node:s1", &paragraph_doc("Ines recounts the stones."));
    let link = beta_link(&mut app, &book).await;
    let sections: Vec<String> = [chapters[0].as_str(), "s1", chapters[1].as_str(), chapters[2].as_str()]
        .map(str::to_string)
        .to_vec();

    let before = what_readers_see(&mut app, &book, &link, &sections).await;
    let cp = record(&app, &book).await;
    let flat_before = view(&app, &book).is_flat();

    // Every card field on every section, chapters and the scene.
    edit_project(&app, &book, |p| {
        for id in &sections {
            let patch = CardPatch {
                pov: Some(Some(ines.clone())),
                setting: Some(Some(flats.clone())),
                cast_add: vec![tamsin.clone(), ines.clone()],
                status: Some(Some("draft".into())),
                synopsis: Some(Some("Ines recounts the marker stones and finds two missing.".into())),
                span: Some(Some(plotweb_common::TimeSpan::at(plotweb_common::TimePoint::base_unit(14)))),
                relative: Some(Some(plotweb_common::RelativeTime {
                    relation: plotweb_common::TimeRelation::After,
                    note_id: tamsin.clone(),
                })),
                ..CardPatch::default()
            };
            native::apply(p, |p| card::set(p, id, patch)).unwrap();
        }
    });
    let v = view(&app, &book);
    assert!(sections.iter().all(|s| !v.record(s).unwrap().card.is_empty()), "the cards are stored");

    let after = what_readers_see(&mut app, &book, &link, &sections).await;
    assert_eq!(before.len(), after.len());
    for ((what, was), (_, now)) in before.iter().zip(&after) {
        assert_eq!(now, was, "{what} changed with a scene card");
    }
    // No checkpoint for a card edit; the book's flatness is untouched.
    let r = checkpoint::record(app.state(), &book, Trigger::Quiet).await.expect("record");
    assert_eq!(r, None, "a card edit is not a new version (the last one is {cp})");
    assert_eq!(view(&app, &book).is_flat(), flat_before);
    let (project, _) = projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap();
    assert_eq!(plotweb_crdt::project::check_legacy(&project).is_ok(), flat_before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_leaves_every_card_as_it_is() {
    use plotweb_crdt::project::card::{self, CardPatch};
    use plotweb_crdt::project::native;

    let (mut app, book, chapters) = flat_book(true).await;
    let ines = new_note(&mut app, &book, "Ines").await;
    let cp = record(&app, &book).await;
    edit_project(&app, &book, |p| {
        let patch = CardPatch {
            pov: Some(Some(ines.clone())),
            synopsis: Some(Some("A line.".into())),
            status: Some(Some("idea".into())),
            ..CardPatch::default()
        };
        native::apply(p, |p| card::set(p, &chapters[1], patch)).unwrap();
        // A chapter deleted after the version, which the restore brings back.
        let patch = CardPatch { status: Some(Some("revised".into())), ..CardPatch::default() };
        native::apply(p, |p| card::set(p, &chapters[2], patch)).unwrap();
        p.delete_subtree(&NodeId::new(chapters[2].as_str())).unwrap();
    });
    let cards_before: Vec<_> = chapters.iter().map(|c| view(&app, &book).record(c).unwrap().card.clone()).collect();
    let r = app.post(&format!("/api/books/{book}/history/{cp}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let now = view(&app, &book);
    assert!(now.tree.is_live(&chapters[2]), "the restore brought the chapter back");
    let cards_after: Vec<_> = chapters.iter().map(|c| now.record(c).unwrap().card.clone()).collect();
    assert_eq!(cards_after, cards_before, "a restore leaves every card as it is");
}

// ── P9a: naming no manuscript is naming the primary ─────────────────────────

/// Every author's reading surface of `book` as raw bytes, `query` added to each
/// (`""` or `manuscript=…`): the sections, the preview and each of its pages, and the
/// three exports (the zips compared by entry, without their generation dates).
async fn author_surfaces(app: &mut TestApp, book: &str, query: &str) -> Vec<(String, String)> {
    let sep = |uri: &str| if uri.contains('?') { "&" } else { "?" };
    let with = |uri: String| if query.is_empty() { uri } else { format!("{uri}{}{query}", sep(&uri)) };
    let mut uris = vec![
        with(format!("/api/books/{book}/sections")),
        with(format!("/api/books/{book}/reader")),
        with(format!("/api/books/{book}/export?format=md")),
    ];
    let sections = app.get(&format!("/api/books/{book}/sections")).await;
    for id in ids(sections.json.as_array().unwrap()) {
        uris.push(with(format!("/api/books/{book}/reader/pages/{id}")));
    }
    let bare = |uri: &str| {
        if query.is_empty() {
            return uri.to_string();
        }
        uri.replace(&format!("?{query}"), "").replace(&format!("&{query}"), "")
    };
    let mut out = Vec::new();
    for uri in uris {
        let (status, bytes) = app.get_bytes(&uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {}", String::from_utf8_lossy(&bytes));
        out.push((bare(&uri), String::from_utf8(bytes).unwrap()));
    }
    for format in ["docx", "epub"] {
        let uri = with(format!("/api/books/{book}/export?format={format}"));
        let (status, bytes) = app.get_bytes(&uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        out.push((bare(&uri), format!("{:?}", zip_entries(&bytes))));
    }
    out
}

/// What a live beta reader of `link` is shown: the view, every chapter and every page.
async fn reader_surfaces(app: &mut TestApp, link: &str) -> Vec<(String, Value)> {
    let view = app.get(&format!("/api/beta/{link}")).await;
    assert_eq!(view.status, StatusCode::OK, "{}", view.json);
    let mut out = vec![("view".to_string(), view.json.clone())];
    for id in ids(view.json["chapters"].as_array().unwrap()) {
        for uri in [format!("/api/beta/{link}/chapters/{id}"), format!("/api/beta/{link}/pages/{id}")] {
            let r = app.get(&uri).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json);
            out.push((uri, r.json));
        }
    }
    out
}

/// A second manuscript, "Tidewater", with prose in a chapter and a nested scene.
fn add_tidewater(app: &TestApp, book: &str) {
    use plotweb_common::tree::{ManuscriptMeta, PosKey, after};
    edit_project(app, book, |p| {
        let meta = ManuscriptMeta {
            levels: vec!["Chapter".into(), "Scene".into()],
            font_settings_json: r#"{"body":"Lora"}"#.into(),
            ..Default::default()
        };
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, after(&PosKey::first())).unwrap();
        p.create_at(node("t1", "Low water", Some("chapter:t1")), &NodeId::new("ms2"), 0).unwrap();
        p.create_at(node("ts", "Mudflats", Some("node:ts")), &NodeId::new("t1"), 0).unwrap();
    });
    write_body(app, book, "chapter:t1", &paragraph_doc("Tide out at dawn."));
    write_body(app, book, "node:ts", &paragraph_doc("Birds on the mud."));
}

/// The book's own fields as the dashboard reads them, but for the manuscript list and
/// the edit time (a second manuscript is an edit of the project).
async fn book_fields(app: &mut TestApp, book: &str) -> Value {
    let mut b = app.get(&format!("/api/books/{book}")).await.json;
    let o = b.as_object_mut().unwrap();
    o.remove("manuscripts");
    o.remove("updated_at");
    b
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn naming_the_primary_reads_as_naming_none_and_a_second_manuscript_changes_neither() {
    // Flat from `book:`, flat from its project, nested.
    for shape in ["book", "project", "nested"] {
        let (mut app, book, _) = match shape {
            "book" => flat_book(false).await,
            "project" => flat_book(true).await,
            _ => nested_book().await,
        };
        let none = author_surfaces(&mut app, &book, "").await;
        let named = author_surfaces(&mut app, &book, &format!("manuscript={book}")).await;
        assert_eq!(none, named, "{shape}: the primary named reads as none named");
        let link = beta_link(&mut app, &book).await;
        let readers = reader_surfaces(&mut app, &link).await;
        let fields = book_fields(&mut app, &book).await;

        if shape == "book" {
            // A `book:`-served book has one manuscript, its own id.
            let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.json);
            continue;
        }
        add_tidewater(&app, &book);
        assert_eq!(author_surfaces(&mut app, &book, "").await, none, "{shape}: a second manuscript changes nothing");
        assert_eq!(reader_surfaces(&mut app, &link).await, readers, "{shape}: nor what its readers see");
        assert_eq!(book_fields(&mut app, &book).await, fields, "{shape}: nor the book's fields");
        let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2")).await;
        assert_eq!(ids(r.json.as_array().unwrap()), ["t1", "ts"], "{shape}");
    }
}
