//! A passage in a text preset (`src/text_marks.rs`, `plotweb_common::text_preset`, client
//! schema 7): kept and shown on every surface as the project's list says, never handed to a
//! client that cannot open it, and never lost to one.

use crate::common;

use std::io::Read;

use axum::http::StatusCode;
use common::{edit_project, paragraph_doc, salt_road, write_body, TestApp};
use plotweb_common::client::{ClientInfo, CLIENT_SCHEMA, MANUSCRIPTS_SCHEMA, PRESET_SCHEMA};
use plotweb_common::text_preset::{Look, Preset};
use plotweb_crdt::project::{binder, presets};
use plotweb_crdt::BodyKind;
use plotweb_server::{checkpoint, sync};
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, Transact, Update};

/// The release before the mark.
const OLD: &str = "schema=6; version=0.3.0; platform=linux; device=old-device";
const NEW: &str = "schema=7; version=test; platform=test; device=new-device";

/// "Salt on the wind.", "Salt" in the preset `letter`, "wind" in one that is not there.
fn marked() -> String {
    let text = |t: &str, marks: Value| match marks {
        Value::Null => json!({"type": "text", "text": t}),
        marks => json!({"type": "text", "text": t, "marks": marks}),
    };
    json!({"type": "doc", "content": [{"type": "paragraph", "content": [
        text("Salt", json!([{"type": "bold"}, {"type": "pw_preset", "attrs": {"id": "letter"}}])),
        text(" on the ", Value::Null),
        text("wind", json!([{"type": "pw_preset", "attrs": {"id": "gone"}}])),
        text(".", Value::Null),
    ]}]})
    .to_string()
}

/// Give the project a preset, or change it.
fn preset(app: &TestApp, book: &str, id: &str, font: &str, size: &str) {
    let look = Look { font: Some(font.into()), size: Some(size.into()) };
    let preset = Preset { id: id.into(), name: format!("The {id} hand"), look, order: 0 };
    edit_project(app, book, |p| presets::set(p, &preset).unwrap());
}

fn uri(book: &str, doc: &str) -> String {
    format!("/api/books/{book}/sync/{doc}")
}

fn stored(app: &TestApp, doc: &str) -> Vec<u8> {
    sync::canonical_snapshot(app.crdt_dir(), doc).unwrap().unwrap()
}

fn content(app: &TestApp, doc: &str) -> Value {
    serde_json::from_str(&plotweb_crdt::materialize_body(&stored(app, doc)).unwrap()).unwrap()
}

fn is_marked(app: &TestApp, doc: &str) -> bool {
    content(app, doc) == serde_json::from_str::<Value>(&marked()).unwrap()
}

/// The update of a device that holds `held` and makes `to` of it.
fn edited(held: &[u8], to: &str) -> Vec<u8> {
    let after = plotweb_crdt::apply_content(held, to, BodyKind::Chapter).unwrap();
    diff(held, &after)
}

fn load(bytes: &[u8]) -> yrs::Doc {
    let doc = yrs::Doc::new();
    doc.transact_mut().apply_update(Update::decode_v1(bytes).unwrap()).unwrap();
    doc
}

fn diff(held: &[u8], after: &[u8]) -> Vec<u8> {
    let had = load(held).transact().state_vector();
    load(after).transact().encode_diff_v1(&had)
}

/// The update of a client nobody wrote: the first paragraph's first four characters given
/// the mark with a value as it comes.
fn forged(held: &[u8], value: yrs::Any) -> Vec<u8> {
    use yrs::{Array, Map, Out, Text};
    let doc = load(held);
    let had = doc.transact().state_vector();
    let blocks = doc.get_or_insert_array("content");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = blocks.get(&txn, 0) else { panic!("a block") };
        let text = block
            .iter(&txn)
            .find_map(|(_, v)| match v {
                Out::YText(t) => Some(t),
                _ => None,
            })
            .expect("its text");
        text.format(&mut txn, 0, 4, yrs::types::Attrs::from([("pw_preset".into(), value)]));
    }
    let update = doc.transact().encode_diff_v1(&had);
    update
}

async fn push(app: &mut TestApp, book: &str, doc: &str, update: &[u8]) -> (StatusCode, Value) {
    let (status, bytes) = app.post_bytes(&format!("{}/update", uri(book, doc)), update).await;
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn heads(app: &mut TestApp, book: &str) -> (StatusCode, Value) {
    let r = app.get(&format!("/api/books/{book}/sync/heads")).await;
    (r.status, r.json)
}

fn as_client(app: &mut TestApp, header: &str) {
    app.set_client(Some(header));
}

fn zipped(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut all = String::new();
    for i in 0..zip.len() {
        let mut file = String::new();
        if zip.by_index(i).unwrap().read_to_string(&mut file).is_ok() {
            all.push_str(&file);
        }
    }
    all
}

// ── The gate ────────────────────────────────────────────────────────────────

/// Nothing needs schema 7 because this build is here: only a book with a mark in it does,
/// from the write that puts it in to the one that takes the last away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_book_requires_schema_7_while_a_text_of_it_holds_a_mark() {
    assert_eq!((MANUSCRIPTS_SCHEMA, PRESET_SCHEMA, CLIENT_SCHEMA), (6, 7, 7));
    let (mut app, book, ch) = salt_road().await;
    let other = app.create_book("Plain").await;
    let doc = format!("chapter:{}", ch[0]);

    as_client(&mut app, OLD);
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK, "no text has one");
    let before = stored(&app, &doc);

    // A device of this build puts one in.
    as_client(&mut app, NEW);
    let (status, json) = push(&mut app, &book, &doc, &edited(&before, &marked())).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(is_marked(&app, &doc), "kept, the value not known here included: {}", content(&app, &doc));
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK);

    // The old client, open at the time, is held whatever it asks next, and changes nothing.
    as_client(&mut app, OLD);
    let (status, json) = heads(&mut app, &book).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{json}");
    assert_eq!((&json["error"], &json["required_schema"]), (&json!("upgrade_required"), &json!(7)));
    let typed = edited(&before, &paragraph_doc("Salt on the wind. Typed on the old one."));
    let marked_bytes = stored(&app, &doc);
    for (what, status) in [
        ("exchange", app.post_bytes(&uri(&book, &doc), &load(&before).transact().state_vector().encode_v1()).await.0),
        ("update", push(&mut app, &book, &doc, &typed).await.0),
        ("fetch", app.get_bytes(&uri(&book, &doc)).await.0),
        ("adopt", app.post_bytes(&format!("{}/adopt", uri(&book, &doc)), &before).await.0),
        ("another body", app.get_bytes(&uri(&book, "node:s1")).await.0),
        ("REST text", app.put(&format!("/api/books/{book}/chapters/{}", ch[0]), &json!({"content": paragraph_doc("x")})).await.status),
        ("REST title", app.put(&format!("/api/books/{book}/chapters/{}", ch[0]), &json!({"title": "x"})).await.status),
    ] {
        assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{what}");
    }
    assert_eq!(stored(&app, &doc), marked_bytes);
    assert_eq!(heads(&mut app, &other).await.0, StatusCode::OK, "another book is not affected");

    // In the trash it syncs too.
    edit_project(&app, &book, |p| binder::delete(p, &ch[0]).unwrap());
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::UPGRADE_REQUIRED);

    // The last one taken off: an old client may go on, with what it had typed.
    as_client(&mut app, NEW);
    let plain = edited(&stored(&app, &doc), &paragraph_doc("Salt on the wind."));
    assert_eq!(push(&mut app, &book, &doc, &plain).await.0, StatusCode::OK);
    as_client(&mut app, OLD);
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK);
    assert_eq!(push(&mut app, &book, &doc, &typed).await.0, StatusCode::OK);
    assert_eq!(content(&app, &doc)["content"][0]["content"][0]["text"], "Salt on the wind. Typed on the old one.");
}

/// A book that gets its mark between the gate and the body's lock: asked again there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_that_lands_after_the_gate_is_not_handed_out() {
    let (app, book, _) = salt_road().await;
    let old = ClientInfo { schema: 6, ..Default::default() };
    let new = ClientInfo { schema: 7, ..Default::default() };
    let ask = async |client: &ClientInfo| plotweb_server::text_marks::refuse_body(app.state(), "node:s1", client).await;
    assert!(ask(&old).await.is_none());
    write_body(&app, &book, "node:s1", &marked());
    assert_eq!(ask(&old).await.expect("refused").status(), StatusCode::UPGRADE_REQUIRED);
    assert!(ask(&new).await.is_none());
}

/// What an old client typed before the mark, let through all the same, merges: it cannot
/// say that a mark is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_made_before_the_mark_takes_nothing_off() {
    let (mut app, book, ch) = salt_road().await;
    let doc = format!("chapter:{}", ch[0]);
    let before = stored(&app, &doc);
    as_client(&mut app, NEW);
    assert_eq!(push(&mut app, &book, &doc, &edited(&before, &marked())).await.0, StatusCode::OK);
    let typed = edited(&before, &paragraph_doc("Salt on the wind. More."));
    assert_eq!(push(&mut app, &book, &doc, &typed).await.0, StatusCode::OK);
    let runs = &content(&app, &doc)["content"][0]["content"];
    assert_eq!(runs[0]["marks"].as_array().map(Vec::len), Some(2), "{runs}");
    assert_eq!(runs[0]["text"], "Salt");
    assert!(runs.to_string().contains("More."), "{runs}");
}

// ── What an old client reads ────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_client_reads_the_words_without_the_marks() {
    let (mut app, book, ch) = salt_road().await;
    let doc = format!("chapter:{}", ch[0]);
    write_body(&app, &book, &doc, &marked());
    checkpoint::record(app.state(), &book, checkpoint::Trigger::Quiet).await.unwrap();
    as_client(&mut app, NEW);
    let version = app.get(&format!("/api/books/{book}/history")).await.json;
    let version = find_id(&version, "cp-").expect("a version");
    let link = app.post(&format!("/api/books/{book}/beta-links"), &json!({"reader_name": "Ada"})).await;
    assert_eq!(link.status, StatusCode::CREATED, "{}", link.json);
    let token = link.json["token"].as_str().unwrap().to_string();
    for path in [
        format!("/api/books/{book}/chapters"),
        format!("/api/books/{book}/chapters/{}", ch[0]),
        format!("/api/books/{book}/sections"),
        format!("/api/books/{book}/reader/pages/{}", ch[0]),
        format!("/api/books/{book}/history/{version}/chapters/{}", ch[0]),
        format!("/api/beta/{token}/pages/{}", ch[0]),
        format!("/api/beta/{token}/chapters/{}", ch[0]),
    ] {
        as_client(&mut app, NEW);
        let given = app.get(&path).await;
        assert_eq!(given.status, StatusCode::OK, "{path}: {}", given.json);
        let text = given.json.to_string();
        assert!(text.contains("pw_preset") && text.contains("letter") && text.contains("gone"), "{path}: {text}");
        // From before clients said what they are, too: an old page of a beta reader.
        for old in [Some(OLD), None] {
            app.set_client(old);
            let given = app.get(&path).await;
            assert_eq!(given.status, StatusCode::OK, "{path}: {}", given.json);
            let text = given.json.to_string();
            assert!(!text.contains("pw_") && text.contains("Salt") && text.contains("wind"), "{path}: {text}");
        }
    }
}

/// The first string beginning with `prefix`.
fn find_id(value: &Value, prefix: &str) -> Option<String> {
    match value {
        Value::String(s) => s.starts_with(prefix).then(|| s.clone()),
        Value::Array(a) => a.iter().find_map(|v| find_id(v, prefix)),
        Value::Object(o) => o.values().find_map(|v| find_id(v, prefix)),
        _ => None,
    }
}

// ── What keeps them ─────────────────────────────────────────────────────────

/// The author's export has the project's list as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_have_the_font_and_the_size_of_the_preset() {
    let (mut app, book, ch) = salt_road().await;
    write_body(&app, &book, &format!("chapter:{}", ch[0]), &marked());
    preset(&app, &book, "letter", "Lora", "huge");
    preset(&app, &book, "unused", "Arvo", "small");
    for client in [NEW, OLD] {
        as_client(&mut app, client);
        let (status, epub) = app.get_bytes(&format!("/api/books/{book}/export?format=epub")).await;
        assert_eq!(status, StatusCode::OK);
        let epub = zipped(&epub);
        assert!(epub.contains(".pw-preset-letter{font-family:'Lora';font-size:2.4em;}"), "{epub}");
        assert!(epub.contains(r#"<span class="pw-preset-letter">"#), "{epub}");
        assert!(!epub.contains("Arvo") && !epub.contains("hand"), "neither unused ones nor names");
        let (_, docx) = app.get_bytes(&format!("/api/books/{book}/export?format=docx")).await;
        let docx = zipped(&docx);
        assert!(docx.contains(r#"w:ascii="Lora""#) && docx.contains(r#"<w:sz w:val="48" />"#), "{docx}");
        assert!(!docx.contains("span") && !docx.contains("Arvo"));
        let (_, md) = app.get_bytes(&format!("/api/books/{book}/export?format=markdown")).await;
        let md = String::from_utf8_lossy(&md).into_owned();
        assert!(md.contains("**Salt** on the wind.") && !md.contains("span"), "{md}");
    }
    preset(&app, &book, "letter", "Karla", "small");
    let epub = zipped(&app.get_bytes(&format!("/api/books/{book}/export?format=epub")).await.1);
    assert!(epub.contains("font-family:'Karla'") && !epub.contains("Lora"), "a changed preset is all it takes");
}

/// A live link has today's presets, a pinned one those of the pin, in the reader and in the
/// file. A reader is told of those their text uses, by id alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readers_have_the_presets_of_what_they_may_read() {
    let (mut app, book, ch) = salt_road().await;
    as_client(&mut app, NEW);
    let one = marked();
    write_body(&app, &book, &format!("chapter:{}", ch[0]), &one);
    write_body(&app, &book, &format!("chapter:{}", ch[1]), &one.replace("letter", "log"));
    preset(&app, &book, "letter", "Lora", "huge");
    preset(&app, &book, "log", "Arvo", "small");
    preset(&app, &book, "unused", "Lato", "small");
    let link = async |app: &mut TestApp, body: Value| {
        let r = app.post(&format!("/api/books/{book}/beta-links"), &body).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
        r.json["token"].as_str().unwrap().to_string()
    };
    let live = link(&mut app, json!({"reader_name": "Ada", "allow_downloads": true})).await;
    let short = link(&mut app, json!({"reader_name": "Bo", "max_chapter_index": 0, "allow_downloads": true})).await;
    let pinned = link(&mut app, json!({"reader_name": "Cy", "pinned_commit": "HEAD", "allow_downloads": true})).await;
    let lora = json!({"font": "Lora", "size": "huge"});
    let arvo = json!({"font": "Arvo", "size": "small"});
    let both = json!({"letter": lora, "log": arvo});
    let given = async |app: &mut TestApp, path: String| app.get(&path).await.json["presets"].clone();
    for (token, want) in [(&live, &both), (&short, &json!({"letter": lora})), (&pinned, &both)] {
        assert_eq!(&given(&mut app, format!("/api/beta/{token}")).await, want);
    }
    assert_eq!(given(&mut app, format!("/api/books/{book}/reader")).await, both);

    preset(&app, &book, "letter", "Karla", "large");
    let karla = json!({"font": "Karla", "size": "large"});
    assert_eq!(given(&mut app, format!("/api/beta/{live}")).await["letter"], karla);
    assert_eq!(given(&mut app, format!("/api/books/{book}/reader")).await["letter"], karla);
    assert_eq!(given(&mut app, format!("/api/beta/{pinned}")).await, both, "as it was at the pin");
    for (token, has, not) in [(&live, vec!["Karla", "Arvo"], "Lora"), (&short, vec!["Karla"], "Arvo"), (&pinned, vec!["Lora", "Arvo"], "Karla")] {
        let (status, epub) = app.get_bytes(&format!("/api/beta/{token}/download?format=epub")).await;
        assert_eq!(status, StatusCode::OK);
        let epub = zipped(&epub);
        assert!(has.iter().all(|f| epub.contains(f)) && !epub.contains(not) && !epub.contains("hand"), "{epub}");
    }
    let all = app.get(&format!("/api/beta/{live}")).await.json.to_string();
    assert!(!all.contains("hand") && !all.contains("Lato"), "{all}");
}

/// A client from before presets, writing the project it holds, takes none of them away; nor
/// does anything the server does to it. A list with no text in it holds nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_outlives_every_other_write_and_holds_nobody() {
    let (mut app, book, ch) = salt_road().await;
    let looks = |app: &TestApp| {
        let mut held = None;
        edit_project(app, &book, |p| held = Some(presets::list(p)));
        held.unwrap()
    };
    checkpoint::record(app.state(), &book, checkpoint::Trigger::Quiet).await.unwrap();
    preset(&app, &book, "letter", "Lora", "huge");
    preset(&app, &book, "log", "Arvo", "small");
    let list = looks(&app);
    assert_eq!(list.len(), 2);

    as_client(&mut app, OLD);
    assert_eq!(heads(&mut app, &book).await.0, StatusCode::OK, "no text uses one");
    for (path, body) in [
        (format!("/api/books/{book}"), json!({"title": "Brine", "font_settings": {"body": "Lato"}})),
        (format!("/api/books/{book}/chapters/{}", ch[0]), json!({"title": "Quay"})),
    ] {
        let r = app.put(&path, &body).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.json);
    }
    let version = find_id(&app.get(&format!("/api/books/{book}/history")).await.json, "cp-").expect("a version");
    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    app.flag_binder("*");
    let r = app.post(&format!("/api/books/{book}/manuscripts/{book}/duplicate"), &json!({})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(looks(&app), list);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_version_restored_and_a_draft_have_the_marks() {
    let (mut app, book, ch) = salt_road().await;
    let doc = format!("chapter:{}", ch[0]);
    write_body(&app, &book, &doc, &marked());
    checkpoint::record(app.state(), &book, checkpoint::Trigger::Quiet).await.unwrap();
    as_client(&mut app, NEW);
    let version = find_id(&app.get(&format!("/api/books/{book}/history")).await.json, "cp-").expect("a version");

    app.flag_binder("*");
    let r = app.post(&format!("/api/books/{book}/manuscripts/{book}/duplicate"), &json!({})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let draft = r.json["manuscript"]["id"].as_str().unwrap().to_string();
    let sections = app.get(&format!("/api/books/{book}/sections?manuscript={draft}")).await.json;
    let copied: Value = serde_json::from_str(sections[0]["content"].as_str().unwrap()).unwrap();
    assert_eq!(copied, serde_json::from_str::<Value>(&marked()).unwrap());
    edit_project(&app, &book, |p| binder::delete(p, &draft).unwrap());

    write_body(&app, &book, &doc, &paragraph_doc("Rewritten."));
    let r = app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(is_marked(&app, &doc), "{}", content(&app, &doc));
}

// ── A value nobody checked ──────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_that_would_make_the_text_unreadable_is_refused() {
    use yrs::Any;
    let (mut app, book, ch) = salt_road().await;
    let doc = format!("chapter:{}", ch[0]);
    as_client(&mut app, NEW);
    let before = stored(&app, &doc);
    let map = |key: &str, value: Any| Any::from(std::collections::HashMap::from([(key.to_string(), value)]));
    for value in [
        Any::from("letter"),
        Any::from(vec![Any::from("letter")]),
        map("id", Any::from(vec![Any::from("letter")])),
        map("id", Any::from(1.5)),
        map("id", map("a", Any::from("b"))),
    ] {
        let (status, json) = push(&mut app, &book, &doc, &forged(&before, value.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value:?}: {json}");
        assert_eq!(stored(&app, &doc), before, "nothing stored");
    }
    // One that reads is kept as it is and shown as normal text.
    for value in [
        map("id", Any::from("x\"}body{display:none")),
        map("id", Any::from(7)),
        map("later", Any::from("x")),
        Any::from(true),
    ] {
        let held = stored(&app, &doc);
        let (status, json) = push(&mut app, &book, &doc, &forged(&held, value.clone())).await;
        assert_eq!(status, StatusCode::OK, "{value:?}: {json}");
        for path in ["chapters", "sections", "reader", &format!("reader/pages/{}", ch[0])] {
            assert_eq!(app.get(&format!("/api/books/{book}/{path}")).await.status, StatusCode::OK, "{value:?}: {path}");
        }
        for format in ["epub", "docx", "markdown"] {
            let (status, bytes) = app.get_bytes(&format!("/api/books/{book}/export?format={format}")).await;
            assert_eq!(status, StatusCode::OK, "{value:?}: {format}");
            let text = if format == "markdown" { String::from_utf8_lossy(&bytes).into_owned() } else { zipped(&bytes) };
            assert!(!text.contains("display:none"), "{format}");
        }
    }
}
