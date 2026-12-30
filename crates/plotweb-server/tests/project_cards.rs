//! Phase P, slice P6: the dashboard's project cards.
//!
//! `GET /api/books` (and `GET /api/books/{id}`, and the create reply) carry what a
//! project card shows beyond the book fields: `manuscripts` (each with its included
//! word count) and `note_count`. Additive and optional on the wire. A flat book reads
//! as one manuscript whose count is exactly the dashboard's count today (P5's
//! included-only count), whether it is served from `book:` or from its project.

use crate::common;

use axum::http::StatusCode;
use common::{SCHEMA_2_CLIENT, TestApp, edit_project, paragraph_doc, write_body};
use plotweb_crdt::project::binder;
use plotweb_common::tree::{self, Kind, ManuscriptMeta, NodeId, NodeRecord, PosKey, Role};
use plotweb_server::projects;
use serde_json::{Value, json};

/// A frozen (production-shaped) server, a signed-in schema-2 client, and a book with
/// three chapters (two with prose) and two notes (one nested in the other), served from
/// its project when `flagged`, else from `book:`.
async fn flat_book(flagged: bool) -> (TestApp, String, Vec<String>) {
    let mut app = TestApp::new_frozen().await;
    // These tests decide what is flagged themselves.
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Card Book").await;
    let mut chapters = Vec::new();
    for (title, text) in [("One", Some("First words here.")), ("Two", None), ("Three", Some("Last words."))] {
        let ch = app.create_chapter(&book, title).await;
        if let Some(text) = text {
            let r = app
                .put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "content": paragraph_doc(text) }))
                .await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        }
        chapters.push(ch);
    }
    let r = app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "Cast" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let cast = r.id();
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Ines", "parent_id": cast }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    if flagged {
        app.flag_projects(&book);
        app.boot_projects().await;
        assert!(projects::load_blocking(app.crdt_dir(), &book).unwrap().is_some(), "the project exists");
    }
    (app, book, chapters)
}

/// The book's card in the dashboard list.
async fn card(app: &mut TestApp, book: &str) -> Value {
    let r = app.get("/api/books").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().iter().find(|b| b["id"] == json!(book)).expect("listed").clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_book_is_one_manuscript_counted_as_the_dashboard_counts_it() {
    for flagged in [false, true] {
        let (mut app, book, _) = flat_book(flagged).await;
        let chapters = app.get(&format!("/api/books/{book}/chapters")).await;
        let total: u64 = chapters.json.as_array().unwrap().iter().map(|c| c["word_count"].as_u64().unwrap()).sum();
        assert_eq!(total, 5, "flagged={flagged}");
        let notes = app.get(&format!("/api/books/{book}/notes")).await;
        let note_total = notes.json["notes"].as_array().unwrap().len() as u64;
        assert_eq!(note_total, 2, "flagged={flagged}");

        let got = app.get(&format!("/api/books/{book}")).await;
        for b in [card(&mut app, &book).await, got.json] {
            assert_eq!(b["model"].as_str(), flagged.then_some("project"), "flagged={flagged}");
            assert_eq!(b["word_count"].as_u64(), Some(total), "flagged={flagged}");
            assert_eq!(
                b["manuscripts"],
                json!([{ "id": book, "title": "Card Book", "word_count": total, "chapter_count": 3 }]),
                "flagged={flagged}"
            );
            assert_eq!(b["note_count"].as_u64(), Some(note_total), "flagged={flagged}");
        }

        // Renaming the project renames its one manuscript with it.
        let r = app.put(&format!("/api/books/{book}"), &json!({ "title": "Renamed" })).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        let b = card(&mut app, &book).await;
        assert_eq!(b["manuscripts"][0]["title"], json!("Renamed"), "flagged={flagged}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_project_is_one_empty_manuscript() {
    let mut app = TestApp::new_frozen().await;
    app.register("author", "password123").await;
    let r = app.post("/api/books", &json!({ "title": "Fresh", "description": "" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let id = r.id();
    assert_eq!(r.json["manuscripts"], json!([{ "id": id, "title": "Fresh", "word_count": 0, "chapter_count": 0 }]));
    assert_eq!(r.json["note_count"], json!(0));
    let b = card(&mut app, &id).await;
    assert_eq!(b["manuscripts"], json!([{ "id": id, "title": "Fresh", "word_count": 0, "chapter_count": 0 }]));
    assert_eq!(b["note_count"], json!(0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fields_are_optional_on_the_wire() {
    // An older server's book (no `manuscripts`, no `note_count`) still reads, as one
    // manuscript holding the book's count.
    let old = json!({
        "id": "b1", "title": "Old", "description": "", "created_at": "", "updated_at": "",
        "chapter_count": 2, "word_count": 40, "font_settings": null
    });
    let book: plotweb_common::Book = serde_json::from_value(old).unwrap();
    assert_eq!(book.manuscripts, None);
    assert_eq!(book.note_count, None);
    let cards = book.card_manuscripts();
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].id.as_str(), cards[0].title.as_str(), cards[0].word_count), ("b1", "Old", 40));
    // And a book without them serialises without them.
    let out = serde_json::to_value(&book).unwrap();
    assert!(out.get("manuscripts").is_none() && out.get("note_count").is_none(), "{out}");
}

fn node(id: &str, title: &str, body: Option<&str>) -> NodeRecord {
    let mut r = NodeRecord::new(NodeId::new(id), Kind::Node);
    r.title = title.into();
    r.body = body.map(str::to_string);
    r
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tree_counts_included_words_only_and_notes_outside_the_manuscript() {
    let (mut app, book, chapters) = flat_book(true).await;
    let c1 = NodeId::new(chapters[0].as_str());
    let c3 = NodeId::new(chapters[2].as_str());
    edit_project(&app, &book, |p| {
        // A nested scene (included), an excluded chapter, a trashed scene, a new note.
        p.create_at(node("s1", "A scene", Some("node:s1")), &c1, 0).unwrap();
        p.create_at(node("gone", "Gone", Some("node:gone")), &c1, 1).unwrap();
        p.delete_subtree(&NodeId::new("gone")).unwrap();
        p.set_fields(&c3, |r| r.excluded = true).unwrap();
        p.create_at(node("idea", "Idea", Some("node:idea")), &NodeId::notes_root(), 0).unwrap();
    });
    write_body(&app, &book, "node:s1", &paragraph_doc("Scene words."));
    write_body(&app, &book, "node:gone", &paragraph_doc("Trashed words never count."));
    write_body(&app, &book, "node:idea", &paragraph_doc("Note words never count."));
    // "First words here." (3) + "Scene words." (2); "Last words." is excluded.
    let b = card(&mut app, &book).await;
    assert_eq!(b["word_count"].as_u64(), Some(5), "{b}");
    assert_eq!(b["manuscripts"], json!([{ "id": book, "title": "Card Book", "word_count": 5, "chapter_count": 2 }]));
    // Cast, Ines and Idea; nothing in the trash, nothing in the manuscript.
    assert_eq!(b["note_count"].as_u64(), Some(3), "{b}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_manuscript_is_listed_and_a_project_with_none_still_reads() {
    let (mut app, book, _) = flat_book(true).await;
    // A second manuscript (P9 makes these; nothing in the UI can yet), with prose.
    edit_project(&app, &book, |p| {
        let meta = ManuscriptMeta { levels: vec!["Story".into()], ..Default::default() };
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, tree::after(&PosKey::first()))
            .unwrap();
        p.create_at(node("t1", "Opening", Some("node:t1")), &NodeId::new("ms2"), 0).unwrap();
        p.create_at(node("t2", "Cut", Some("node:t2")), &NodeId::new("ms2"), 1).unwrap();
        p.set_fields(&NodeId::new("t2"), |r| r.excluded = true).unwrap();
    });
    write_body(&app, &book, "node:t1", &paragraph_doc("Four words of prequel."));
    write_body(&app, &book, "node:t2", &paragraph_doc("Excluded."));
    let b = card(&mut app, &book).await;
    assert_eq!(
        b["manuscripts"],
        json!([
            { "id": book, "title": "Card Book", "word_count": 5, "chapter_count": 3 },
            // Its stack has no "Chapter": its top level, the excluded one included, as
            // a flat book's count always was (P9a: by its own stack, not the primary's).
            { "id": "ms2", "title": "Tidewater", "word_count": 4, "chapter_count": 2 },
        ]),
        "{b}"
    );
    // The book's own count stays its primary manuscript's.
    assert_eq!(b["word_count"].as_u64(), Some(5), "{b}");
    assert_eq!(b["note_count"].as_u64(), Some(2), "{b}");

    // No manuscript at all (cannot be made from the UI): the project still reads.
    edit_project(&app, &book, |p| {
        p.delete_subtree(&NodeId::new(book.as_str())).unwrap();
        p.delete_subtree(&NodeId::new("ms2")).unwrap();
    });
    let r = app.get(&format!("/api/books/{book}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["manuscripts"], json!([]), "{}", r.json);
    assert_eq!(r.json["word_count"].as_u64(), Some(0), "{}", r.json);
    assert_eq!(r.json["note_count"].as_u64(), Some(2), "{}", r.json);
    let b = card(&mut app, &book).await;
    assert_eq!(b["manuscripts"], json!([]), "{b}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_whose_notes_were_all_deleted_counts_none() {
    let (mut app, book, _) = flat_book(true).await;
    let notes = app.get(&format!("/api/books/{book}/notes")).await;
    let roots: Vec<String> = notes.json["tree"]["root_order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    edit_project(&app, &book, |p| {
        for id in &roots {
            p.delete_subtree(&NodeId::new(id.as_str())).unwrap();
        }
    });
    let b = card(&mut app, &book).await;
    assert_eq!(b["note_count"].as_u64(), Some(0), "{b}");
    assert_eq!(b["manuscripts"][0]["word_count"].as_u64(), Some(5), "{b}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_its_tree_reads_chapters_only_counts_its_own_notes() {
    // A damaged `book:`-served book a migration refuses (a chapter id that is also a
    // note) is read by its chapters alone; its notes are counted from the book itself.
    let (mut app, book, chapters) = flat_book(false).await;
    let dup = chapters[0].clone();
    common::edit_structure_as_device(&app, &book, move |s| {
        s.note_titles.insert(dup.clone(), "Also a note".into());
        s.root_order.push(dup);
        Ok::<_, String>(Vec::new())
    });
    let structure = common::canonical_structure(&app, &book);
    assert_eq!(structure.note_titles.len(), 3);
    assert!(plotweb_crdt::project::project_from_book(&book, &structure).is_err(), "a migration refuses it");
    let view = plotweb_crdt::project::ManuscriptView::of_book(&book, &structure).unwrap();
    assert!(view.notes_left_out);

    let b = card(&mut app, &book).await;
    assert_eq!(b["note_count"].as_u64(), Some(3), "{b}");
    assert_eq!(
        b["manuscripts"],
        json!([{ "id": book, "title": "Card Book", "word_count": 5, "chapter_count": 3 }]),
        "{b}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_before_cutover_is_one_manuscript_with_its_notes_counted() {
    // Git live, nothing cut over (local development; every production book is cut over).
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let book = app.create_book("Git Era").await;
    let r = app.post(&format!("/api/books/{book}/notes"), &json!({ "title": "Cast" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let got = app.get(&format!("/api/books/{book}")).await;
    for b in [card(&mut app, &book).await, got.json] {
        assert_eq!(b["manuscripts"], json!([{ "id": book, "title": "Git Era", "word_count": 0, "chapter_count": 0 }]), "{b}");
        assert_eq!(b["note_count"].as_u64(), Some(1), "{b}");
    }
}

/// Chapters are counted by what they are, wherever they sit: a manuscript of parts
/// counts neither its parts nor its scenes, nor an excluded chapter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manuscript_of_parts_counts_its_chapters() {
    let (mut app, book, chapters) = flat_book(true).await;
    assert_eq!(card(&mut app, &book).await["chapter_count"], json!(3));
    let root = NodeId::new(book.as_str());
    let set_levels = |app: &TestApp, names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        edit_project(app, &book, |p| binder::set_levels(p, &book, &names).unwrap());
    };
    set_levels(&app, &["Part", "Chapter", "Scene"]);
    edit_project(&app, &book, |p| {
        let mut part = node("part", "Part One", None);
        part.role = Some(Role("Part".into()));
        p.create_at(part, &root, 0).unwrap();
        for (i, ch) in chapters.iter().enumerate() {
            p.move_to(&NodeId::new(ch.as_str()), &NodeId::new("part"), i).unwrap();
        }
        let mut scene = node("s1", "A scene", Some("node:s1"));
        scene.role = Some(Role("Scene".into()));
        p.create_at(scene, &NodeId::new(chapters[0].as_str()), 0).unwrap();
    });
    assert_eq!(card(&mut app, &book).await["chapter_count"], json!(3));
    edit_project(&app, &book, |p| {
        p.set_fields(&NodeId::new(chapters[2].as_str()), |r| r.excluded = true).unwrap();
    });
    assert_eq!(card(&mut app, &book).await["chapter_count"], json!(2));

    // No level called Chapter: the top-level list, as before.
    set_levels(&app, &["Act", "Beat"]);
    assert_eq!(card(&mut app, &book).await["chapter_count"], json!(1));
}

/// Set a document's `updated_at` (and `created_at`, if given), as time passing would.
fn age(app: &TestApp, doc_id: &str, updated: &str, created: Option<&str>) {
    let path = app.crdt_dir().join(format!("{doc_id}/manifest").replace(':', "%3A").replace('/', "%2F"));
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).expect("manifest file")).unwrap();
    manifest["updated_at"] = json!(updated);
    if let Some(created) = created {
        manifest["created_at"] = json!(created);
    }
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// The server making a book's project is not the author editing it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn making_the_project_does_not_read_as_an_edit() {
    let (mut app, book, chapters) = flat_book(true).await;
    age(&app, &format!("book:{book}"), "2026-03-01 10:00:00", None);
    for ch in [&chapters[0], &chapters[2]] {
        age(&app, &format!("chapter:{ch}"), "2026-02-01 10:00:00", None);
    }
    let project = projects::doc_id(&book);
    age(&app, &project, "2026-06-01 10:00:00", Some("2026-06-01 10:00:00"));
    assert_eq!(card(&mut app, &book).await["updated_at"], json!("2026-03-01 10:00:00"));

    // A body written since is an edit, and so is the first change to the project.
    age(&app, &format!("chapter:{}", chapters[0]), "2026-04-01 10:00:00", None);
    assert_eq!(card(&mut app, &book).await["updated_at"], json!("2026-04-01 10:00:00"));
    age(&app, &project, "2026-07-01 10:00:00", None);
    assert_eq!(card(&mut app, &book).await["updated_at"], json!("2026-07-01 10:00:00"));
}
