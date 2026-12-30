//! Phase P, P7a: REST writes to a project-backed book are tree operations
//! (`projects::edit_native`, `crate::native`), not the legacy adapter.
//!
//! - **Flat parity**: on a flat book every REST answer (writes and reads) is the same
//!   whether the book is served from `book:` (the legacy path, which P2–P6 proved reads
//!   exactly as the adapter wrote a project) or from its project through the native
//!   ops. Runs in both suite modes (`PLOTWEB_TEST_PROJECTS=1` too).
//! - **Non-flat books**: every notes and chapters route on a hand-built project with a
//!   nested scene, a cut chapter filed in the notes and an excluded chapter-local note.
//! - The MCP agent rule is checked again inside the write lock.

use crate::common;

use axum::http::StatusCode;
use common::{edit_project, paragraph_doc, write_body, TestApp, SCHEMA_2_CLIENT};
use plotweb_common::tree::{Kind, NodeId, NodeRecord};
use plotweb_server::projects;
use serde_json::{json, Value};

// ── Flat parity ──────────────────────────────────────────────────────────────

/// One app, one book, and the ids it was given (in the order the script made them).
struct Side {
    app: TestApp,
    book: String,
    ids: Vec<(String, String)>,
}

impl Side {
    async fn new(project: bool) -> Self {
        let mut app = TestApp::new_frozen().await;
        app.flag_projects(if project { "*" } else { "" });
        app.set_client(Some(SCHEMA_2_CLIENT));
        app.register("author", "password123").await;
        let book = app.create_book("Parity").await;
        let model = &app.get(&format!("/api/books/{book}")).await.json["model"];
        assert_eq!(model == "project", project, "{model}");
        Side { app, ids: vec![(book.clone(), "BOOK".into())], book }
    }

    fn id(&self, label: &str) -> String {
        self.ids.iter().find(|(_, l)| l == label).map(|(id, _)| id.clone()).expect(label)
    }

    /// `body` with this side's ids replaced by their labels and the clocks left out.
    fn normal(&self, body: &Value) -> Value {
        let mut text = body.to_string();
        for (id, label) in &self.ids {
            text = text.replace(id.as_str(), label);
        }
        let mut v: Value = serde_json::from_str(&text).unwrap();
        strip(&mut v);
        v
    }
}

fn strip(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for key in ["created_at", "updated_at", "model", "saved_at"] {
                m.remove(key);
            }
            m.values_mut().for_each(strip);
        }
        Value::Array(a) => a.iter_mut().for_each(strip),
        _ => {}
    }
}

/// A REST call, made on both sides with `{label}` placeholders filled in per side.
#[derive(Clone)]
enum Call {
    Post(&'static str, Value),
    Put(&'static str, Value),
    Delete(&'static str),
}

fn fill(side: &Side, text: &str) -> String {
    let mut out = text.replace("{book}", &side.book);
    for (id, label) in &side.ids {
        out = out.replace(&format!("{{{label}}}"), id);
    }
    out
}

async fn run(side: &mut Side, call: &Call, label: Option<&str>) -> (StatusCode, Value) {
    let r = match call {
        Call::Post(uri, body) => {
            let (uri, body) = (fill(side, uri), fill(side, &body.to_string()));
            side.app.post(&uri, &serde_json::from_str(&body).unwrap()).await
        }
        Call::Put(uri, body) => {
            let (uri, body) = (fill(side, uri), fill(side, &body.to_string()));
            side.app.put(&uri, &serde_json::from_str(&body).unwrap()).await
        }
        Call::Delete(uri) => {
            let uri = fill(side, uri);
            side.app.delete(&uri).await
        }
    };
    if let Some(label) = label {
        side.ids.push((r.id(), label.to_string()));
    }
    (r.status, r.json)
}

/// Everything a client reads about the book, normalized.
async fn reads(side: &mut Side) -> Value {
    let book = side.book.clone();
    let mut out = json!({});
    for (key, uri) in [
        ("book", format!("/api/books/{book}")),
        ("chapters", format!("/api/books/{book}/chapters")),
        ("notes", format!("/api/books/{book}/notes")),
    ] {
        let r = side.app.get(&uri).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json);
        out[key] = side.normal(&r.json);
    }
    // Notes are listed in id order, and the two sides' ids differ: compare by label.
    if let Some(notes) = out["notes"]["notes"].as_array_mut() {
        notes.sort_by_key(|n| n["id"].as_str().unwrap_or_default().to_string());
    }
    // Each chapter and note on its own, too.
    let ids: Vec<(String, String)> = side.ids.clone();
    for (id, label) in ids {
        for kind in ["chapters", "notes"] {
            // The one deliberate difference (P7d): the chapter route of a project serves
            // any live node, since its binder opens them all there; a `book:` book's
            // serves chapters. `tests/binder.rs` covers it.
            if kind == "chapters" && label.starts_with('N') {
                continue;
            }
            let r = side.app.get(&format!("/api/books/{book}/{kind}/{id}")).await;
            if r.status == StatusCode::OK {
                out[format!("{kind}/{label}")] = side.normal(&r.json);
            }
        }
    }
    out
}

/// Every REST write the legacy client makes, on a flat book: the answers and what
/// reads back afterwards are the same from `book:` (legacy) as from the project
/// (native ops). Before P7a the project side went through the adapter, whose output
/// P2–P6 proved reads exactly as `book:`; so this is "before and after" for every
/// production book (all project-backed since the P4 flip).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_book_answers_the_same_through_the_native_ops() {
    let mut legacy = Side::new(false).await;
    let mut native = Side::new(true).await;
    let script: Vec<(Call, Option<&str>)> = vec![
        (Call::Post("/api/books/{book}/chapters", json!({ "title": "One" })), Some("C1")),
        (Call::Post("/api/books/{book}/chapters", json!({ "title": "Two" })), Some("C2")),
        (Call::Post("/api/books/{book}/chapters", json!({ "title": "Three" })), Some("C3")),
        (
            Call::Put("/api/books/{book}/chapters/{C1}", json!({ "content": paragraph_doc("First words.") })),
            None,
        ),
        (Call::Put("/api/books/{book}/chapters/{C2}", json!({ "title": "Second" })), None),
        (Call::Put("/api/books/{book}/chapters/reorder", json!({ "chapter_ids": ["{C3}", "{C1}", "{C2}"] })), None),
        (Call::Post("/api/books/{book}/notes", json!({ "title": "Cast", "parent_id": null, "color": null })), Some("N1")),
        (Call::Post("/api/books/{book}/notes", json!({ "title": "Hero", "parent_id": "{N1}", "color": "#aa0000" })), Some("N2")),
        (Call::Post("/api/books/{book}/notes", json!({ "title": "Places", "parent_id": null, "color": null })), Some("N3")),
        (Call::Post("/api/books/{book}/notes", json!({ "title": "Harbour", "parent_id": "{N3}", "color": null })), Some("N4")),
        (
            Call::Put("/api/books/{book}/notes/{N2}", json!({ "title": "The hero", "color": "#00aa00", "is_entity": true, "pinned": true })),
            None,
        ),
        (Call::Put("/api/books/{book}/notes/move", json!({ "note_id": "{N4}", "new_parent_id": "{N1}", "index": 0 })), None),
        (Call::Put("/api/books/{book}/notes/move", json!({ "note_id": "{N2}", "new_parent_id": null, "index": 1 })), None),
        // Not a note / a cycle: refused the same way.
        (Call::Put("/api/books/{book}/notes/move", json!({ "note_id": "{N1}", "new_parent_id": "{N4}", "index": 0 })), None),
        (Call::Put("/api/books/{book}/notes/move", json!({ "note_id": "{N1}", "new_parent_id": "{C1}", "index": 0 })), None),
        (Call::Put("/api/books/{book}/notes/move", json!({ "note_id": "nope", "new_parent_id": null, "index": 0 })), None),
        (
            Call::Put(
                "/api/books/{book}/notes/tree",
                json!({ "tree": { "root_order": ["{N3}", "{N1}", "{N2}"], "children": { "{N3}": ["{N4}"] }, "collapsed": ["{N3}"] } }),
            ),
            None,
        ),
        (Call::Put("/api/books/{book}/chapters/nope", json!({ "title": "Ghost" })), None),
        (Call::Delete("/api/books/{book}/chapters/{C3}"), None),
        (Call::Delete("/api/books/{book}/notes/{N3}"), None),
        (
            Call::Put(
                "/api/books/{book}/",
                json!({ "title": "Parity, retitled", "description": "About it.", "span_rule": "fit" }),
            ),
            None,
        ),
    ];
    for (i, (call, label)) in script.iter().enumerate() {
        let call = match call {
            // The book route has no trailing slash.
            Call::Put("/api/books/{book}/", body) => Call::Put("/api/books/{book}", body.clone()),
            other => other.clone(),
        };
        let (ls, lj) = run(&mut legacy, &call, *label).await;
        let (ns, nj) = run(&mut native, &call, *label).await;
        assert_eq!((ls, legacy.normal(&lj)), (ns, native.normal(&nj)), "step {i}: the answer");
        assert_eq!(reads(&mut legacy).await, reads(&mut native).await, "step {i}: what reads back");
    }

    // An import appends chapters the same way.
    let md = b"# Imported\n\nSome imported prose.\n\n# Another\n\nMore.\n";
    let (lb, nb) = (legacy.book.clone(), native.book.clone());
    let l = legacy.app.post_multipart(&format!("/api/books/{lb}/import/confirm"), "draft.md", md).await;
    let n = native.app.post_multipart(&format!("/api/books/{nb}/import/confirm"), "draft.md", md).await;
    assert_eq!(l.status, n.status, "{} / {}", l.json, n.json);
    for side in [&mut legacy, &mut native] {
        let book = side.book.clone();
        let listed = side.app.get(&format!("/api/books/{book}/chapters")).await.json;
        for (i, c) in listed.as_array().unwrap().iter().enumerate().skip(2) {
            side.ids.push((c["id"].as_str().unwrap().to_string(), format!("I{i}")));
        }
    }
    assert_eq!(reads(&mut legacy).await, reads(&mut native).await, "after the import");
    let _ = (legacy.id("C1"), native.id("C1"));
}

// ── A book the legacy shape cannot express ──────────────────────────────────

/// A project-backed book, then changed as a schema-2 device would leave it:
///
/// ```text
/// manuscript
///   One          chapter:One   "First words."
///     A scene    node:s1       (nested scene, included)
///     Aside      node:x1       excluded: a chapter-local note
///   Two          chapter:Two
/// notes
///   Cast         note:Cast
///   Three        chapter:Three  a chapter cut and filed in the notes
/// ```
async fn nested_book() -> (TestApp, String, [String; 4]) {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Nested").await;
    let one = app.create_chapter(&book, "One").await;
    let two = app.create_chapter(&book, "Two").await;
    let three = app.create_chapter(&book, "Three").await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{one}"), &json!({ "content": paragraph_doc("First words.") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(&format!("/api/books/{book}/chapters/{three}"), &json!({ "content": paragraph_doc("Cut words.") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let cast = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Cast", "parent_id": null, "color": null }))
        .await
        .id();
    app.flag_projects(&book);
    app.boot_projects().await;
    let (one_id, three_id) = (NodeId::new(one.as_str()), NodeId::new(three.as_str()));
    edit_project(&app, &book, |p| {
        let node = |id: &str, title: &str, excluded: bool| {
            let mut r = NodeRecord::new(NodeId::new(id), Kind::Node);
            r.title = title.into();
            r.body = Some(format!("node:{id}"));
            r.excluded = excluded;
            r
        };
        p.create_at(node("s1", "A scene", false), &one_id, 0).unwrap();
        p.create_at(node("x1", "Aside", true), &one_id, 1).unwrap();
        p.move_to(&three_id, &NodeId::notes_root(), 1).unwrap();
    });
    write_body(&app, &book, "node:s1", &paragraph_doc("Scene words."));
    write_body(&app, &book, "node:x1", &paragraph_doc("Aside words."));
    (app, book, [one, two, three, cast])
}

fn tree(app: &TestApp, book: &str) -> plotweb_common::tree::Tree {
    projects::load_blocking(app.crdt_dir(), book).unwrap().unwrap().0.tree()
}

fn parent(t: &plotweb_common::tree::Tree, id: &str) -> String {
    t.parent(id).map(|p| p.0.clone()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notes_routes_work_on_a_nested_book() {
    let (mut app, book, [one, _two, three, cast]) = nested_book().await;

    // The notes tree lists the cut chapter, read from the body its node names.
    let r = app.get(&format!("/api/books/{book}/notes")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let titles: Vec<&str> = r.json["notes"].as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap()).collect();
    assert!(titles.contains(&"Three") && titles.contains(&"Cast"), "{titles:?}");
    assert!(!titles.contains(&"Aside"), "the list is the notes tree only: {titles:?}");
    assert_eq!(r.json["tree"]["root_order"], json!([cast, three]));
    let cut = app.get(&format!("/api/books/{book}/notes/{three}")).await;
    assert_eq!(cut.status, StatusCode::OK, "{}", cut.json);
    assert!(cut.json["content"].as_str().unwrap().contains("Cut words."), "{}", cut.json);

    // The excluded chapter-local note reads by id, from its own `node:` body.
    let aside = app.get(&format!("/api/books/{book}/notes/x1")).await;
    assert_eq!(aside.status, StatusCode::OK, "{}", aside.json);
    assert!(aside.json["content"].as_str().unwrap().contains("Aside words."), "{}", aside.json);

    // Rename it: it stays where it is, still excluded.
    let r = app.put(&format!("/api/books/{book}/notes/x1"), &json!({ "title": "An aside" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let t = tree(&app, &book);
    assert_eq!(t.record("x1").unwrap().title, "An aside");
    assert!(t.record("x1").unwrap().excluded && parent(&t, "x1") == one);

    // A new note under it: a note (never included), body named after itself.
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Under the aside", "parent_id": "x1", "color": null }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let under = r.id();
    let t = tree(&app, &book);
    assert_eq!(parent(&t, &under), "x1");
    assert!(!t.included(&under));
    assert_eq!(t.record(&under).unwrap().body.as_deref(), Some(format!("note:{under}").as_str()));

    // Move the cut chapter under Cast; a move into a chapter (not a note) is refused.
    let r = app
        .put(&format!("/api/books/{book}/notes/move"), &json!({ "note_id": three, "new_parent_id": cast, "index": 0 }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(parent(&tree(&app, &book), &three), cast);
    // (A parent that is not a note answers as the legacy route always has: "failed to
    // move note", 500; unchanged, see the parity test.)
    let r = app
        .put(&format!("/api/books/{book}/notes/move"), &json!({ "note_id": cast, "new_parent_id": one, "index": 0 }))
        .await;
    assert!(!r.status.is_success(), "{} {}", r.status, r.json);
    let r = app
        .put(&format!("/api/books/{book}/notes/move"), &json!({ "note_id": cast, "new_parent_id": three, "index": 0 }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "a cycle: {}", r.json);
    let t = tree(&app, &book);
    assert_eq!(parent(&t, &cast), plotweb_common::tree::NOTES_ROOT, "nothing moved");

    // Facets on the cut chapter.
    let r = app.put(&format!("/api/books/{book}/notes/{three}"), &json!({ "is_entity": true })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(app.get(&format!("/api/books/{book}/notes/{three}")).await.json["is_entity"] == json!(true));

    // The whole-tree PUT arranges the notes tree and leaves the manuscript alone.
    let r = app
        .put(
            &format!("/api/books/{book}/notes/tree"),
            &json!({ "tree": { "root_order": [three, cast], "children": {}, "collapsed": [] } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let t = tree(&app, &book);
    assert_eq!(t.top_notes().iter().map(|n| n.0.clone()).collect::<Vec<_>>(), [three.clone(), cast.clone()]);
    assert_eq!(parent(&t, "s1"), one, "the scene stays nested");
    assert_eq!(parent(&t, "x1"), one, "the aside stays in its chapter");

    // Delete the aside: to the trash with what is under it.
    let r = app.delete(&format!("/api/books/{book}/notes/x1")).await;
    assert!(r.status.is_success(), "{} {}", r.status, r.json);
    let t = tree(&app, &book);
    assert!(!t.is_live("x1") && !t.is_live(&under));
    assert!(t.is_live("s1") && t.included("s1"), "the scene is untouched");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chapters_routes_work_on_a_nested_book() {
    let (mut app, book, [one, two, three, _cast]) = nested_book().await;
    let listed = |j: &Value| -> Vec<String> {
        j.as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap().to_string()).collect()
    };
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(listed(&r.json), ["One", "Two"], "the top level of the manuscript");

    let r = app.put(&format!("/api/books/{book}/chapters/{two}"), &json!({ "title": "Second" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(&format!("/api/books/{book}/chapters/reorder"), &json!({ "chapter_ids": [two, one] }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app.post(&format!("/api/books/{book}/chapters"), &json!({ "title": "Four" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let four = r.id();
    // The cut chapter is a note now, not a chapter.
    let r = app.put(&format!("/api/books/{book}/chapters/{three}"), &json!({ "title": "X" })).await;
    assert!(r.status.is_client_error(), "{} {}", r.status, r.json);
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(listed(&r.json), ["Second", "One", "Four"]);

    let r = app.delete(&format!("/api/books/{book}/chapters/{one}")).await;
    assert!(r.status.is_success(), "{} {}", r.status, r.json);
    let t = tree(&app, &book);
    assert!(!t.is_live(&one) && !t.is_live("s1") && !t.is_live("x1"), "a chapter goes to the trash whole");
    assert!(t.is_live(&three) && t.is_live(&four));

    // An import appends top-level chapters.
    let md = b"# Imported\n\nSome imported prose.\n";
    let r = app.post_multipart(&format!("/api/books/{book}/import/confirm"), "draft.md", md).await;
    assert!(r.status.is_success(), "{} {}", r.status, r.json);
    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(listed(&r.json), ["Second", "Four", "Imported"]);

    // Book metadata.
    let r = app.put(&format!("/api/books/{book}"), &json!({ "title": "Renamed" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let t = tree(&app, &book);
    assert_eq!(t.record(&book).unwrap().title, "Renamed", "the manuscript root follows the book's title");
    assert_eq!(app.get(&format!("/api/books/{book}")).await.json["title"], "Renamed");
}

// ── The agent rule, under the lock ──────────────────────────────────────────

/// The MCP tools check `agent_may` before they write, for an early answer, and again
/// on the tree they write to, inside the project lock: a device that changes the tree
/// in between cannot slip an agent write into a manuscript.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_rule_is_checked_again_inside_the_write_lock() {
    use plotweb_common::tree::{agent_may, AgentEdit};
    use plotweb_server::routes::notes::{create_note_inner, move_note_inner, TreeRule, RULE_REFUSED};
    let (app, book, [one, _two, three, cast]) = nested_book().await;
    let state = app.state().clone();
    let create_under = |parent: String| -> TreeRule {
        Box::new(move |t| agent_may(t, AgentEdit::Create { parent: &parent }).map_err(|r| r.to_string()))
    };
    let move_under = |node: String, parent: String| -> TreeRule {
        Box::new(move |t| agent_may(t, AgentEdit::Move { node: &node, parent: &parent }).map_err(|r| r.to_string()))
    };

    // The agent's pre-check passes: Cast is a note outside the manuscript.
    assert!(agent_may(&tree(&app, &book), AgentEdit::Create { parent: &cast }).is_ok());
    assert!(agent_may(&tree(&app, &book), AgentEdit::Move { node: &three, parent: &cast }).is_ok());
    // Meanwhile a device files Cast into chapter One, where it is included.
    edit_project(&app, &book, |p| {
        p.move_to(&NodeId::new(cast.as_str()), &NodeId::new(one.as_str()), 0).unwrap();
    });
    let before = plotweb_server::sync::doc_heads(app.crdt_dir(), &projects::doc_id(&book)).unwrap();

    let err = create_note_inner(&state, &book, "Sneaky", Some(&cast), None, None, Some(create_under(cast.clone())))
        .await
        .expect_err("refused under the lock");
    assert!(err.starts_with(RULE_REFUSED), "{err}");
    // With a body (stored before the structure write): refused the same way, and the
    // body it stored goes with its owner record, so nothing is left that no node names.
    let keys = |prefix: &str| plotweb_server::sync::store_list(app.crdt_dir(), prefix).unwrap();
    let (bodies, owners) = (keys("note:"), keys("_owners/"));
    let err = create_note_inner(
        &state,
        &book,
        "Sneaky",
        Some(&cast),
        None,
        Some("Text nobody will name."),
        Some(create_under(cast.clone())),
    )
    .await
    .expect_err("refused under the lock");
    assert!(err.starts_with(RULE_REFUSED), "{err}");
    assert_eq!(keys("note:"), bodies, "the body it stored is gone");
    assert_eq!(keys("_owners/"), owners, "and its owner record");
    let err = move_note_inner(&state, &book, &three, Some(&cast), 0, Some(move_under(three.clone(), cast.clone())))
        .await
        .expect_err("refused under the lock");
    assert!(err.to_string().contains(RULE_REFUSED), "{err}");

    let after = plotweb_server::sync::doc_heads(app.crdt_dir(), &projects::doc_id(&book)).unwrap();
    assert_eq!(after, before, "nothing was written");
}

// ── Body writes go to the body the node names (P7a review) ──────────────────

fn doc_exists(app: &TestApp, doc: &str) -> bool {
    plotweb_server::sync::doc_exists(app.crdt_dir(), doc).unwrap()
}

fn body_text(app: &TestApp, doc: &str) -> String {
    let bytes = plotweb_server::sync::canonical_snapshot(app.crdt_dir(), doc).unwrap().unwrap();
    plotweb_crdt::materialize_body(&bytes).unwrap()
}

/// `PUT /notes/{id}` with text writes the body the note's node names: a cut chapter's
/// `chapter:X`, a chapter-local note's `node:x1`. Never a `note:{id}` no node names
/// (where the text would be lost). Both bodies exist and are readable, so on a cut-over
/// book the text is sync's to carry (deferred, as for every note), nothing written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_body_write_goes_to_the_body_its_node_names() {
    let (mut app, book, [_one, _two, three, _cast]) = nested_book().await;
    for (id, doc, text) in [(three.as_str(), format!("chapter:{three}"), "Cut words."), ("x1", "node:x1".to_string(), "Aside words.")] {
        let r = app
            .put(&format!("/api/books/{book}/notes/{id}"), &json!({ "content": paragraph_doc("Overwritten?") }))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        assert_eq!(r.json["deferred_to_sync"], true, "{id}: {}", r.json);
        assert!(!doc_exists(&app, &format!("note:{id}")), "{id}: no unnamed note: body made");
        assert!(body_text(&app, &doc).contains(text), "{doc} untouched");
        assert_eq!(projects::load_blocking(app.crdt_dir(), &book).unwrap().unwrap().0.tree().record(id).unwrap().body.as_deref(), Some(doc.as_str()));
    }

    // A note node with no body of its own (a device's folder): the text goes to
    // `note:{id}`, which the node names from that same write on.
    edit_project(&app, &book, |p| {
        let mut folder = NodeRecord::new(NodeId::new("folder"), Kind::Node);
        folder.title = "Folder".into();
        p.create_at(folder, &NodeId::notes_root(), 0).unwrap();
    });
    let r = app
        .put(&format!("/api/books/{book}/notes/folder"), &json!({ "content": "<p>Folder words.</p>" }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(tree(&app, &book).record("folder").unwrap().body.as_deref(), Some("note:folder"));
    assert!(body_text(&app, "note:folder").contains("Folder words."));
    let read = app.get(&format!("/api/books/{book}/notes/folder")).await;
    assert!(read.json["content"].as_str().unwrap().contains("Folder words."), "{}", read.json);

    // A body another book owns is never written.
    let other = app.create_book("Other").await;
    write_body(&app, &other, "node:theirs", &paragraph_doc("Their words."));
    edit_project(&app, &book, |p| {
        let mut n = NodeRecord::new(NodeId::new("borrowed"), Kind::Node);
        n.title = "Borrowed".into();
        n.body = Some("node:theirs".into());
        p.create_at(n, &NodeId::notes_root(), 0).unwrap();
    });
    let r = app
        .put(&format!("/api/books/{book}/notes/borrowed"), &json!({ "content": paragraph_doc("Mine now?") }))
        .await;
    assert!(!r.status.is_success(), "{} {}", r.status, r.json);
    assert!(body_text(&app, "node:theirs").contains("Their words."));
    assert!(!doc_exists(&app, "note:borrowed"));
}

/// The chapter routes too: `GET /chapters` reads a top-level node's text from the body
/// it names, a text write goes there (never `chapter:{id}`), and a top-level node with
/// no body (a part) refuses text with 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_body_read_and_write_use_the_body_its_node_names() {
    let (mut app, book, [_one, _two, _three, _cast]) = nested_book().await;
    edit_project(&app, &book, |p| {
        let root = NodeId::new(book.as_str());
        let mut top = NodeRecord::new(NodeId::new("p1"), Kind::Node);
        top.title = "A scene on top".into();
        top.body = Some("node:p1".into());
        p.create_at(top, &root, usize::MAX).unwrap();
        let mut part = NodeRecord::new(NodeId::new("part"), Kind::Node);
        part.title = "Part Two".into();
        p.create_at(part, &root, usize::MAX).unwrap();
    });
    write_body(&app, &book, "node:p1", &paragraph_doc("Top scene words."));

    let listed = app.get(&format!("/api/books/{book}/chapters")).await.json;
    let p1 = listed.as_array().unwrap().iter().find(|c| c["id"] == "p1").unwrap().clone();
    assert!(p1["content"].as_str().unwrap().contains("Top scene words."), "{p1}");
    assert_eq!(p1["word_count"], 3);
    let one = app.get(&format!("/api/books/{book}/chapters/p1")).await.json;
    assert!(one["content"].as_str().unwrap().contains("Top scene words."), "{one}");

    let r = app
        .put(&format!("/api/books/{book}/chapters/p1"), &json!({ "content": paragraph_doc("Overwritten?") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["deferred_to_sync"], true, "{}", r.json);
    assert!(!doc_exists(&app, "chapter:p1"), "no unnamed chapter: body made");
    assert!(body_text(&app, "node:p1").contains("Top scene words."));

    let r = app
        .put(&format!("/api/books/{book}/chapters/part"), &json!({ "content": paragraph_doc("Part words") }))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.json);
    assert!(!doc_exists(&app, "chapter:part"));
    // A title alone is fine.
    let r = app.put(&format!("/api/books/{book}/chapters/part"), &json!({ "title": "Part II" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
}

/// A title or facets edit touches no body, so it never reads the body's owner record:
/// with that record unreadable it answers as it always did. A request carrying text
/// still resolves and owner-checks the body, and refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_title_edit_never_reads_the_body_owner() {
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("*");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("Owners").await;
    let chapter = app.create_chapter(&book, "One").await;
    let r = app
        .put(&format!("/api/books/{book}/chapters/{chapter}"), &json!({ "content": paragraph_doc("Words.") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let note = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Cast", "parent_id": null, "color": null }))
        .await
        .id();
    for doc in [format!("chapter:{chapter}"), format!("note:{note}")] {
        plotweb_server::sync::store_put(app.crdt_dir(), &plotweb_server::owners::key(&doc), b"{not an owner record")
            .unwrap();
        assert!(plotweb_server::owners::owner(app.crdt_dir(), &doc).is_err(), "precondition: unreadable");
    }

    let r = app.put(&format!("/api/books/{book}/chapters/{chapter}"), &json!({ "title": "Uno" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "title": "Players", "is_entity": true }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let t = tree(&app, &book);
    assert_eq!(t.record(&chapter).unwrap().title, "Uno");
    assert_eq!(t.record(&note).unwrap().title, "Players");

    let r = app
        .put(&format!("/api/books/{book}/chapters/{chapter}"), &json!({ "content": paragraph_doc("More.") }))
        .await;
    assert!(!r.status.is_success(), "{} {}", r.status, r.json);
    let r = app.put(&format!("/api/books/{book}/notes/{note}"), &json!({ "content": "<p>More.</p>" })).await;
    assert!(!r.status.is_success(), "{} {}", r.status, r.json);
}
