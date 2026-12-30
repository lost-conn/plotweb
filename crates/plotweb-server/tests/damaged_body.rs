//! One body document the server cannot read must not take the project with it: the lists
//! name it instead of failing (when the client can show that), nothing serves or records it
//! as empty, a device holding the text can put it back, and the bytes that could not be read
//! are set aside before anything replaces them.

use crate::common;

use axum::http::StatusCode;
use common::{paragraph_doc, salt_road, TestApp};
use plotweb_server::sync;
use serde_json::{json, Value};

/// The store key of a document's live snapshot.
fn snapshot_key(app: &TestApp, doc: &str) -> String {
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = sync::read_manifest(&store, doc).unwrap().unwrap();
    match m.generation {
        Some(g) => format!("{doc}/{g}/snapshot"),
        None => format!("{doc}/snapshot"),
    }
}

/// Replace a document's live snapshot with `bytes`.
fn overwrite(app: &TestApp, doc: &str, bytes: &[u8]) {
    sync::store_put(app.crdt_dir(), &snapshot_key(app, doc), bytes).unwrap();
}

/// Everything the store set aside for `doc`, as `(key, bytes)`.
fn set_aside(app: &TestApp, doc: &str) -> Vec<(String, Vec<u8>)> {
    sync::store_list(app.crdt_dir(), &format!("_quarantine/{doc}/"))
        .unwrap()
        .into_iter()
        .map(|k| {
            let bytes = sync::store_get(app.crdt_dir(), &k).unwrap().unwrap();
            (k, bytes)
        })
        .collect()
}

/// A device's copy of a body, speaking the body protocol as the client does.
struct Device(yrs::Doc);

impl Device {
    /// The server's copy as it stands, taken whole.
    async fn holding(app: &mut TestApp, book: &str, doc: &str) -> Device {
        let (status, bytes) = app.get_bytes(&uri(book, doc)).await;
        assert_eq!(status, StatusCode::OK);
        Device::of(&bytes)
    }

    fn of(bytes: &[u8]) -> Device {
        use yrs::updates::decoder::Decode;
        use yrs::Transact;
        let doc = yrs::Doc::new();
        doc.transact_mut().apply_update(yrs::Update::decode_v1(bytes).unwrap()).unwrap();
        Device(doc)
    }

    /// A document of its own holding `text`, sharing no history with any other.
    fn seeded(text: &str) -> Device {
        let content = if text.is_empty() { String::new() } else { paragraph_doc(text) };
        Device::of(&plotweb_crdt::project_body(&content, plotweb_crdt::BodyKind::Chapter).unwrap())
    }

    fn full(&self) -> Vec<u8> {
        use yrs::{ReadTxn, StateVector, Transact};
        self.0.transact().encode_state_as_update_v1(&StateVector::default())
    }

    /// Type `text` as the whole document.
    fn writes(&self, text: &str) -> Device {
        Device::of(
            &plotweb_crdt::apply_content(&self.full(), &paragraph_doc(text), plotweb_crdt::BodyKind::Chapter).unwrap(),
        )
    }

    /// One exchange: ask, take what we lack, send what the server lacks. The status of
    /// the step that ended it, and the last answer's body.
    async fn sync(&self, app: &mut TestApp, book: &str, doc: &str) -> (StatusCode, Vec<u8>) {
        use yrs::updates::decoder::Decode;
        use yrs::updates::encoder::Encode;
        use yrs::{ReadTxn, StateVector, Transact};
        let ours = self.0.transact().state_vector().encode_v1();
        let (status, framed) = app.post_bytes(&uri(book, doc), &ours).await;
        if status != StatusCode::OK {
            return (status, framed);
        }
        let len = u32::from_le_bytes(framed[0..4].try_into().unwrap()) as usize;
        self.0.transact_mut().apply_update(yrs::Update::decode_v1(&framed[4..4 + len]).unwrap()).unwrap();
        let theirs = StateVector::decode_v1(&framed[4 + len..]).unwrap();
        let update = self.0.transact().encode_diff_v1(&theirs);
        app.post_bytes(&format!("{}/update", uri(book, doc)), &update).await
    }
}

fn uri(book: &str, doc: &str) -> String {
    format!("/api/books/{book}/sync/{doc}")
}

/// The entries of a list, as `(id, unreadable, content is empty)`.
fn entries(list: &Value) -> Vec<(String, bool, bool)> {
    list.as_array()
        .unwrap_or_else(|| panic!("a list: {list}"))
        .iter()
        .map(|c| (c["id"].as_str().unwrap().to_string(), c["unreadable"] == json!(true), c["content"] == json!("")))
        .collect()
}

/// *The Salt Road* with a note, and the chapter "Harbour" as a device holds it.
async fn book_and_note() -> (TestApp, String, Vec<String>, String) {
    let (mut app, book, chapters) = salt_road().await;
    let r = app
        .post(&format!("/api/books/{book}/notes"), &json!({ "title": "Tides", "parent_id": null }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let note = r.id();
    let r = app
        .put(&format!("/api/books/{book}/notes/{note}"), &json!({ "content": paragraph_doc("Twice a day.") }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    (app, book, chapters, note)
}

// ── The lists ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_that_may_name_a_damaged_body_does_not_fail_for_it() {
    let (mut app, book, ch, note) = book_and_note().await;
    let healthy = app.get(&format!("/api/books/{book}/chapters")).await.json;
    let healthy_notes = app.get(&format!("/api/books/{book}/notes")).await.json;
    for path in ["chapters", "sections", "sections?manuscript=all", "notes"] {
        let sep = if path.contains('?') { '&' } else { '?' };
        let plain = app.get(&format!("/api/books/{book}/{path}")).await;
        let marked = app.get(&format!("/api/books/{book}/{path}{sep}unreadable=mark")).await;
        assert_eq!(plain.json, marked.json, "nothing is damaged, nothing differs: {path}");
    }

    overwrite(&app, &format!("chapter:{}", ch[0]), b"not a document");
    overwrite(&app, "node:s1", b"not a document");
    overwrite(&app, &format!("note:{note}"), b"not a document");

    let r = app.get(&format!("/api/books/{book}/chapters?unreadable=mark")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(entries(&r.json), vec![(ch[0].clone(), true, true), (ch[1].clone(), false, false)]);
    assert_eq!(r.json[0]["title"], "Harbour");
    assert_eq!(r.json[1], healthy[1], "a healthy chapter reads as ever, with no new field");

    let r = app.get(&format!("/api/books/{book}/sections?unreadable=mark")).await;
    assert_eq!(entries(&r.json), vec![(ch[0].clone(), true, true), (ch[1].clone(), false, false)]);
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=ms2&unreadable=mark")).await;
    assert_eq!(
        entries(&r.json),
        vec![("t1".into(), false, false), ("s1".into(), true, true), ("t2".into(), false, false)]
    );
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=all&unreadable=mark")).await;
    assert_eq!(entries(&r.json).iter().filter(|e| e.1).count(), 2, "{}", r.json);
    let r = app.get(&format!("/api/books/{book}/sections?manuscript=nope&unreadable=mark")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = app.get(&format!("/api/books/{book}/notes?unreadable=mark")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["unreadable"], json!([note]));
    assert_eq!(r.json["notes"][0]["title"], "Tides");
    assert_eq!(r.json["tree"], healthy_notes["tree"]);

    // A client that cannot be told is never handed the blank: refused, as before.
    for path in ["chapters", "sections", "sections?manuscript=all", "notes", "chapters?unreadable=yes"] {
        let r = app.get(&format!("/api/books/{book}/{path}")).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {}", r.json);
    }
    // One by one: the healthy ones open, the damaged ones say what they are.
    let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[1])).await;
    assert_eq!(r.status, StatusCode::OK);
    for (path, text) in [
        (format!("chapters/{}", ch[0]), "this chapter could not be read"),
        ("chapters/s1".to_string(), "this chapter could not be read"),
        (format!("notes/{note}"), "this note could not be read"),
    ] {
        let r = app.get(&format!("/api/books/{book}/{path}")).await;
        assert_eq!((r.status, r.json["error"].as_str()), (StatusCode::INTERNAL_SERVER_ERROR, Some(text)), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_that_reads_the_book_out_shows_a_hole_in_it() {
    let (mut app, book, ch, _) = book_and_note().await;
    let link = app.post(&format!("/api/books/{book}/beta-links"), &json!({ "reader_name": "Reader" })).await;
    let token = link.json["token"].as_str().unwrap().to_string();
    let doc = format!("chapter:{}", ch[0]);
    let counted = app.get(&format!("/api/books/{book}/word-counts")).await.json;
    assert_eq!(counted[&doc], json!(4));

    overwrite(&app, &doc, b"not a document");
    for path in [
        format!("/api/books/{book}/export?format=md"),
        format!("/api/books/{book}/export?format=epub"),
        format!("/api/books/{book}/reader"),
        format!("/api/books/{book}/reader/pages/{}", ch[0]),
        format!("/api/beta/{token}"),
        format!("/api/beta/{token}/chapters/{}", ch[0]),
        format!("/api/beta/{token}/pages/{}", ch[0]),
    ] {
        let r = app.get(&path).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {}", r.json);
        assert!(r.json["error"].as_str().is_some_and(|e| e.contains("could not be read")), "{path}: {}", r.json);
    }
    // The other manuscript is whole, and still reads.
    let r = app.get(&format!("/api/books/{book}/export?format=md&manuscript=ms2")).await;
    assert_eq!(r.status, StatusCode::OK);
    // Its count is the last one known, or none: never nought.
    let r = app.get(&format!("/api/books/{book}/word-counts")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_ne!(r.json[&doc], json!(0), "{}", r.json);
    assert_eq!(r.json["node:s1"], counted["node:s1"]);
    // No version is recorded with a blank chapter in it. (The other manuscript's is.)
    let recorded = |all: Vec<plotweb_server::checkpoint::Checkpoint>| {
        all.iter().filter(|c| c.manuscript != "ms2").count()
    };
    let before = recorded(plotweb_server::checkpoint::list(app.state(), &book).await);
    app.state().checkpoints.mark(&book);
    let quiet = std::time::Duration::ZERO;
    assert_eq!(plotweb_server::checkpoint::flush(app.state(), quiet, quiet).await, 1);
    assert_eq!(recorded(plotweb_server::checkpoint::list(app.state(), &book).await), before);
}

// ── What counts as damaged ───────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_way_a_stored_body_can_be_broken_reads_as_damaged_never_as_empty() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let held = Device::holding(&mut app, &book, &doc).await;
    let whole = held.full();
    let long = held.writes("Salt on the wind, and a second line the first did not have.").full();
    let manifest = format!("{doc}/manifest");
    let breakages: Vec<(&str, Box<dyn Fn(&TestApp)>)> = vec![
        ("not a document", Box::new(|a: &TestApp| overwrite(a, &doc, b"not a document"))),
        ("an empty file", Box::new(|a: &TestApp| overwrite(a, &doc, b""))),
        // What a power cut can leave: the right length, all zeros. It decodes, as a
        // document with nothing in it.
        ("zeros", Box::new(|a: &TestApp| overwrite(a, &doc, &vec![0u8; 400]))),
        ("cut short", Box::new(|a: &TestApp| overwrite(a, &doc, &whole[..whole.len() / 2]))),
        ("the snapshot is gone", Box::new(|a: &TestApp| sync::store_delete(a.crdt_dir(), &snapshot_key(a, &doc)).unwrap())),
        ("the manifest is no manifest", Box::new(|a: &TestApp| sync::store_put(a.crdt_dir(), &manifest, b"{ cut").unwrap())),
        ("the manifest is gone", Box::new(|a: &TestApp| sync::store_delete(a.crdt_dir(), &manifest).unwrap())),
    ];
    for (what, break_it) in breakages {
        break_it(&app);
        let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{what}: {}", r.json);
        let r = app.get(&format!("/api/books/{book}/chapters?unreadable=mark")).await;
        assert_eq!(r.json[0]["unreadable"], json!(true), "{what}: {}", r.json);
        // Nor handed to a device as if it were a document.
        let (status, _) = app.get_bytes(&uri(&book, &doc)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{what}");
        // A write over REST never takes it for a chapter not begun.
        assert!(
            sync::apply_body_content(app.crdt_dir(), &doc, "chapter", &paragraph_doc("x"), plotweb_crdt::BodyKind::Chapter)
                .is_err(),
            "{what}"
        );
        // And the device that has it puts it back.
        let (status, _) = Device::of(&long).sync(&mut app, &book, &doc).await;
        assert_eq!(status, StatusCode::OK, "{what}");
        let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
        assert!(r.json["content"].as_str().unwrap_or_default().contains("a second line"), "{what}: {}", r.json);
    }

    // A chapter nothing was ever written in is still just empty.
    let empty = app.create_chapter(&book, "Not begun").await;
    let r = app.get(&format!("/api/books/{book}/chapters/{empty}")).await;
    assert_eq!((r.status, r.json["content"].as_str()), (StatusCode::OK, Some("")));
}

// ── Putting it back ──────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_holds_the_text_restores_it_and_the_damaged_bytes_are_kept() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let device = Device::holding(&mut app, &book, &doc).await;
    overwrite(&app, &doc, b"not a document");
    let manifest = sync::store_get(app.crdt_dir(), &format!("{doc}/manifest")).unwrap().unwrap();

    let (status, reply) = device.sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap(), json!({ "restored": "whole" }));

    let r = app.get(&format!("/api/books/{book}/chapters")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert!(r.json[0]["content"].as_str().unwrap().contains("Salt on the wind."));
    let kept = set_aside(&app, &doc);
    assert!(kept.iter().any(|(k, b)| k.ends_with("/snapshot") && b == b"not a document"), "{kept:?}");
    assert!(kept.iter().any(|(k, b)| k.ends_with("/manifest") && *b == manifest), "{kept:?}");
    let listed = plotweb_server::quarantine::damaged(app.crdt_dir()).unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].doc_id, doc);

    // It is an ordinary document again: the next exchange says nothing about a restore,
    // sets nothing more aside, and another device of the same history merges into it.
    let (status, reply) = device.writes("Salt on the wind. Gulls.").sync(&mut app, &book, &doc).await;
    assert_eq!((status, reply.as_slice()), (StatusCode::OK, &b""[..]));
    assert_eq!(set_aside(&app, &doc).len(), kept.len());
    let (status, _) = device.sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
    assert!(r.json["content"].as_str().unwrap().contains("Gulls."), "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_behind_the_lost_copy_says_so_and_a_later_one_brings_the_rest() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let behind = Device::holding(&mut app, &book, &doc).await;
    let ahead = behind.writes("Salt on the wind. The last line.");
    assert_eq!(ahead.sync(&mut app, &book, &doc).await.0, StatusCode::OK);
    overwrite(&app, &doc, b"not a document");

    let (status, reply) = Device::of(&behind.full()).sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap(), json!({ "restored": "older" }));

    let (status, _) = ahead.sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
    let text = r.json["content"].as_str().unwrap();
    assert!(text.contains("The last line."), "{text}");
    assert_eq!(text.matches("Salt on the wind").count(), 1, "merged, never doubled: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_saw_nothing_there_cannot_write_over_it() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let device = Device::holding(&mut app, &book, &doc).await;
    overwrite(&app, &doc, b"not a document");

    // A blank editor's document, and one with nothing in it at all.
    for blank in [Device::seeded(""), Device(yrs::Doc::new())] {
        let (status, reply) = blank.sync(&mut app, &book, &doc).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap()["error"], "unreadable_body");
        let (_, reply) = app.post_bytes(&format!("{}/adopt", uri(&book, &doc)), &blank.full()).await;
        assert!(!String::from_utf8_lossy(&reply).contains("true"), "not adopted");
    }
    // Nor a piece of the text that leans on what is lost.
    let more = device.writes("Salt on the wind. Only this is new.");
    let piece = {
        use yrs::{ReadTxn, Transact};
        let known = device.0.transact().state_vector();
        more.0.transact().encode_diff_v1(&known)
    };
    let (status, _) = app.post_bytes(&format!("{}/update", uri(&book, &doc)), &piece).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);

    assert_eq!(sync::store_get(app.crdt_dir(), &snapshot_key(&app, &doc)).unwrap().unwrap(), b"not a document");
    assert!(set_aside(&app, &doc).is_empty());
    // The author who emptied the chapter on the device that has all of it did write that.
    let (status, _) = Device::of(
        &plotweb_crdt::apply_content(&device.full(), "", plotweb_crdt::BodyKind::Chapter).unwrap(),
    )
    .sync(&mut app, &book, &doc)
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_of_its_own_history_is_taken_rather_than_no_copy() {
    // Opened from the server's text before the damage, never exchanged: a document of its
    // own, with the author's words in it. Nothing readable is there for it to clash with.
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    overwrite(&app, &doc, b"not a document");
    let (status, reply) = Device::seeded("Salt on the wind. Mine.").sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap(), json!({ "restored": "older" }));
    let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
    assert!(r.json["content"].as_str().unwrap().contains("Mine."), "{}", r.json);
    assert!(!set_aside(&app, &doc).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_never_synced_is_adopted_over_the_damage_only_with_its_text() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    sync::disown_canonical(app.crdt_dir(), &doc).unwrap();
    overwrite(&app, &doc, b"not a document");
    let adopt = format!("{}/adopt", uri(&book, &doc));
    let (status, _) = app.post_bytes(&adopt, &Device::seeded("").full()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, _) = app.post_bytes(&adopt, &Device::seeded("Salt on the wind.").full()).await;
    assert!(status.is_success(), "{status}");
    assert!(set_aside(&app, &doc).iter().any(|(_, b)| b == b"not a document"));
    let r = app.get(&format!("/api/books/{book}/chapters/{}", ch[0])).await;
    assert!(r.json["content"].as_str().unwrap().contains("Salt on the wind."), "{}", r.json);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manifest_from_before_the_restore_facts_still_restores() {
    // Written by an older server: it does not say what the lost copy held, so the answer
    // cannot either.
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let device = Device::holding(&mut app, &book, &doc).await.writes("Salt on the wind. More.");
    let key = format!("{doc}/manifest");
    let mut m: Value = serde_json::from_slice(&sync::store_get(app.crdt_dir(), &key).unwrap().unwrap()).unwrap();
    assert!(m.as_object_mut().unwrap().remove("state_vector").is_some(), "{m}");
    sync::store_put(app.crdt_dir(), &key, &serde_json::to_vec(&m).unwrap()).unwrap();
    overwrite(&app, &doc, b"not a document");
    let (status, reply) = device.sync(&mut app, &book, &doc).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap(), json!({ "restored": "unknown" }));
}

// ── A version restored over it ───────────────────────────────────────────────

/// The book's versions, newest first, as History lists them.
async fn versions(app: &mut TestApp, book: &str) -> Vec<Value> {
    let r = app.get(&format!("/api/books/{book}/history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json.as_array().unwrap().iter().filter(|e| e["oid"].as_str().unwrap().starts_with("cp-")).cloned().collect()
}

async fn record(app: &mut TestApp, book: &str) -> String {
    app.state().checkpoints.mark(book);
    let quiet = std::time::Duration::ZERO;
    plotweb_server::checkpoint::flush(app.state(), quiet, quiet).await;
    versions(app, book).await[0]["oid"].as_str().unwrap().to_string()
}

async fn restore(app: &mut TestApp, book: &str, version: &str) -> common::Resp {
    app.post(&format!("/api/books/{book}/history/{version}/restore"), &json!({})).await
}

async fn chapter(app: &mut TestApp, book: &str, id: &str) -> String {
    let r = app.get(&format!("/api/books/{book}/chapters/{id}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    r.json["content"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_restore_takes_a_damaged_texts_place_and_keeps_its_bytes() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    let version = record(&mut app, &book).await;
    // A device writes on, no version holds that, and the server's copy of it breaks. The
    // other chapter has work no version holds either.
    let device = Device::holding(&mut app, &book, &doc).await.writes("Salt on the wind. Newer words.");
    assert_eq!(device.sync(&mut app, &book, &doc).await.0, StatusCode::OK);
    let other = Device::holding(&mut app, &book, &format!("chapter:{}", ch[1])).await.writes("Rewritten since.");
    assert_eq!(other.sync(&mut app, &book, &format!("chapter:{}", ch[1])).await.0, StatusCode::OK);
    let lineage = {
        let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
        sync::read_manifest(&store, &doc).unwrap().unwrap().lineage
    };
    overwrite(&app, &doc, b"not a document");

    // Nothing but the author's restore does it.
    app.state().checkpoints.mark(&book);
    let quiet = std::time::Duration::ZERO;
    let before = versions(&mut app, &book).await.len();
    plotweb_server::checkpoint::flush(app.state(), quiet, quiet).await;
    assert_eq!(versions(&mut app, &book).await.len(), before, "no version with a hole in it");
    let r = app
        .put(&format!("/api/books/{book}/chapters/{}", ch[0]), &json!({ "content": paragraph_doc("Over REST.") }))
        .await;
    assert_eq!(r.json["canonical"], json!(false), "a REST save is not stored, and says so: {}", r.json);
    assert_eq!(sync::store_get(app.crdt_dir(), &snapshot_key(&app, &doc)).unwrap().unwrap(), b"not a document");
    assert!(set_aside(&app, &doc).is_empty());

    let r = restore(&mut app, &book, &version).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let text = chapter(&mut app, &book, &ch[0]).await;
    assert!(text.contains("Salt on the wind.") && !text.contains("Newer"), "{text}");
    let kept = set_aside(&app, &doc);
    assert!(kept.iter().any(|(k, b)| k.ends_with("/snapshot") && b == b"not a document"), "{kept:?}");
    // The same chapter, one rebuild on: a device knows it for the one it has.
    let store = rinch_storage::FsStore::open(app.crdt_dir().clone()).unwrap();
    let m = sync::read_manifest(&store, &doc).unwrap().unwrap();
    assert_eq!((m.lineage, m.epoch, m.synced_at.is_some()), (lineage, 1, true));

    // The version taken just before says which text it could not read, and has the other.
    let all = versions(&mut app, &book).await;
    let taken = all.iter().position(|v| v["message"].as_str().unwrap().starts_with("Restored to")).unwrap();
    let before = &all[taken + 1];
    assert!(before["message"].as_str().unwrap().contains("“Harbour” could not be read"), "{before}");
    let at = format!("/api/books/{book}/history/{}", before["oid"].as_str().unwrap());
    let r = app.get(&format!("{at}/chapters")).await;
    assert_eq!(r.json[0]["unreadable"], json!(true), "{}", r.json);
    assert!(r.json[1].get("unreadable").is_none(), "{}", r.json);
    let r = app.get(&format!("{at}/chapters/{}", ch[0])).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.json["error"].as_str().unwrap().contains("could not be read"), "{}", r.json);
    let r = app.get(&format!("{at}/chapters/{}", ch[1])).await;
    assert!(r.json["content"].as_str().unwrap().contains("Rewritten since."), "{}", r.json);
    let r = app.get(&format!("{at}/diff")).await;
    let harbour = r.json["changed_chapters"].as_array().unwrap().iter().find(|c| c["chapter_id"] == json!(ch[0])).unwrap();
    assert_eq!((&harbour["change_type"], &harbour["hunks"]), (&json!("could not be read"), &json!([])));

    // Restoring *that* one never blanks the chapter: the rest is restored, and it says so.
    let id = before["oid"].as_str().unwrap().to_string();
    let r = restore(&mut app, &book, &id).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(r.json["error"].as_str().unwrap().contains("Harbour"), "{}", r.json);
    assert!(chapter(&mut app, &book, &ch[0]).await.contains("Salt on the wind."));
    assert!(chapter(&mut app, &book, &ch[1]).await.contains("Rewritten since."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_with_the_newer_text_meets_the_ordinary_409_after_the_restore() {
    // With its manifest whole, and with that lost too.
    for manifest_lost in [false, true] {
        let (mut app, book, ch, _) = book_and_note().await;
        let doc = format!("chapter:{}", ch[0]);
        let version = record(&mut app, &book).await;
        let device = Device::holding(&mut app, &book, &doc).await.writes("Salt on the wind. Newer words.");
        assert_eq!(device.sync(&mut app, &book, &doc).await.0, StatusCode::OK);
        overwrite(&app, &doc, b"not a document");
        if manifest_lost {
            sync::store_put(app.crdt_dir(), &format!("{doc}/manifest"), b"{ cut").unwrap();
        }
        assert_eq!(restore(&mut app, &book, &version).await.status, StatusCode::OK);

        let (status, _) = device.sync(&mut app, &book, &doc).await;
        assert_eq!(status, StatusCode::CONFLICT);
        // It had asked while the copy was damaged, and sends all it has only now.
        let (status, _) = app.post_bytes(&format!("{}/update", uri(&book, &doc)), &device.full()).await;
        assert_eq!(status, StatusCode::CONFLICT, "never merged: it would say everything twice");
        // Nor by adoption, whatever it believes.
        let (_, reply) = app.post_bytes(&format!("{}/adopt", uri(&book, &doc)), &device.full()).await;
        let text = chapter(&mut app, &book, &ch[0]).await;
        assert!(!text.contains("Newer"), "{text} {}", String::from_utf8_lossy(&reply));
        assert_eq!(text.matches("Salt on the wind").count(), 1, "{text}");

        // What the client does with a 409: takes the server's copy, puts its own work on
        // it, and sends that.
        let (_, headers) = app.get_bytes_with_headers(&uri(&book, &doc)).await;
        assert_eq!(headers.get("x-plotweb-lineage").is_some(), !manifest_lost, "a lost lineage is not made up");
        let carried = Device::holding(&mut app, &book, &doc).await.writes("Salt on the wind. Newer words.");
        assert_eq!(carried.sync(&mut app, &book, &doc).await.0, StatusCode::OK);
        let text = chapter(&mut app, &book, &ch[0]).await;
        assert!(text.contains("Newer words.") && text.matches("Salt on the wind").count() == 1, "{text}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_that_cannot_keep_the_damaged_bytes_replaces_nothing() {
    let (mut app, book, ch, _) = book_and_note().await;
    let doc = format!("chapter:{}", ch[0]);
    overwrite(&app, &doc, b"not a document");
    let manifest = format!("{doc}/manifest");
    let before = sync::store_get(app.crdt_dir(), &manifest).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = |m| std::fs::set_permissions(app.crdt_dir(), std::fs::Permissions::from_mode(m)).unwrap();
    let over = |text: &str| {
        let content = if text.is_empty() { String::new() } else { paragraph_doc(text) };
        sync::restore_body_content(app.crdt_dir(), &doc, "chapter", &content, plotweb_crdt::BodyKind::Chapter)
    };
    mode(0o500);
    let refused = over("The version's text.");
    mode(0o700);
    assert!(refused.is_err(), "{refused:?}");
    let live = || sync::store_get(app.crdt_dir(), &snapshot_key(&app, &doc)).unwrap().unwrap();
    assert_eq!(live(), b"not a document");
    assert_eq!(sync::store_get(app.crdt_dir(), &manifest).unwrap(), before);

    // Nor does a version with nothing in this chapter: a blank would hide the damage.
    assert!(over("").is_err());
    assert_eq!(live(), b"not a document");
    assert!(set_aside(&app, &doc).is_empty());
    over("The version's text.").unwrap();
    assert!(chapter(&mut app, &book, &ch[0]).await.contains("The version's text."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chapter_added_since_whose_text_is_damaged_is_not_removed_by_a_restore() {
    let (mut app, book, ch, _) = book_and_note().await;
    let version = record(&mut app, &book).await;
    let added = app.create_chapter(&book, "Added since").await;
    let r = app.put(&format!("/api/books/{book}/chapters/{added}"), &json!({ "content": paragraph_doc("New.") })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    overwrite(&app, &format!("chapter:{added}"), b"not a document");

    let r = restore(&mut app, &book, &version).await;
    let list = app.get(&format!("/api/books/{book}/chapters?unreadable=mark")).await.json;
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [ch[0].as_str(), ch[1].as_str(), added.as_str()], "{} {}", r.status, r.json);
}
