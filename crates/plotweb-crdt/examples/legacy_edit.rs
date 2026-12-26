//! Make the edit an older PlotWeb would have left unsent on a device (e2e fixture).
//!
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> order <id>…
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> append <text>
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> newer <text>
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> marked <text> <preset id>
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> preset <id> <family> <size>
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> manuscript <ms id> <ms title> <scene id> <scene title> <pov note id>
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> outline <8 hex digits> <pov note id>
//!
//! Until P7d the web client edited a book that was still on its `book:` document, and a
//! device can hold such an edit it never sent (it was offline, or its build was held by
//! the upgrade gate). Today's client shows such a book read-only, so the specs that
//! follow that work into the project (`e2e/tests/projects.spec.ts`) can no longer make
//! it by clicking: they take the document out of the browser's store, edit it here with
//! the same functions the old client ran, and put it back.
//!
//! `<dir>` holds the stored pieces: `snapshot`, then `delta-…` in filename order. The
//! edited document is written to `<dir>/out`. `order` sets a `book:` document's chapter
//! order; `append` adds a paragraph to a body.
//!
//! `newer` is not an old build's edit but a later one's: it adds text to the end of a body's
//! first paragraph and puts a mark on it that no build knows yet
//! (`e2e/tests/keep-unopenable.spec.ts`).
//!
//! `marked` puts text at the end of a body's first paragraph in a text preset ("" for none),
//! and `preset` makes or changes one of a `project:` document ("" for no font or no size):
//! nothing in the UI can do either yet (`e2e/tests/text-presets.spec.ts`).
//!
//! `manuscript` (P8c) adds a second manuscript to a `project:` document, with one scene
//! whose card names a note as its POV. Nothing in the UI makes a second manuscript yet
//! (P9 will), so `e2e/tests/appears-in.spec.ts` makes one here, with the same project
//! operations the client and server run, and hands it to the client as unsent work.
//!
//! `outline` puts a long outline at the end of the book's manuscript: three parts of three
//! chapters of four scenes, every scene with a synopsis, most with a POV and a status
//! (`e2e/tests/manuscript-page.spec.ts`; by clicking it takes minutes).

use std::path::Path;

use plotweb_crdt::BodyKind;

fn pieces(dir: &Path) -> Vec<Vec<u8>> {
    let mut deltas: Vec<_> = std::fs::read_dir(dir)
        .expect("read the directory")
        .map(|e| e.expect("a directory entry").path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("delta-")))
        .collect();
    deltas.sort();
    std::iter::once(dir.join("snapshot"))
        .chain(deltas)
        .map(|p| std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .collect()
}

/// A body's pieces as one document.
fn merged_body(pieces: &[Vec<u8>]) -> Vec<u8> {
    use yrs::updates::decoder::Decode;
    use yrs::{ReadTxn, StateVector, Transact};
    let doc = yrs::Doc::new();
    for piece in pieces {
        let update = yrs::Update::decode_v1(piece).expect("a yrs update");
        doc.transact_mut().apply_update(update).expect("the update applies");
    }
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// A body with `text` at the end of its first paragraph, under a mark today's editor does
/// not know.
fn with_unknown_mark(body: &[u8], text: &str) -> Vec<u8> {
    use yrs::updates::decoder::Decode;
    use yrs::{Any, Array, Map, Out, ReadTxn, StateVector, Text, Transact};
    let doc = yrs::Doc::new();
    doc.transact_mut()
        .apply_update(yrs::Update::decode_v1(body).expect("a yrs update"))
        .expect("the update applies");
    let content = doc.get_or_insert_array("content");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = content.get(&txn, 0) else { panic!("the body has no blocks") };
        let Some(Out::YText(of)) = block.get(&txn, "text") else { panic!("its first block has no text") };
        let end = of.len(&txn);
        let mark = yrs::types::Attrs::from([("mark_of_a_later_build".into(), Any::Bool(true))]);
        of.insert_with_attributes(&mut txn, end, text, mark);
    }
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, op, rest @ ..] = args.as_slice() else {
        panic!("usage: legacy_edit <dir> order <id>… | append <text> | manuscript …");
    };
    let dir = Path::new(dir);
    let pieces = pieces(dir);
    let out = match op.as_str() {
        // An Automerge document and the changes after it load as one when concatenated.
        "order" => plotweb_crdt::edit_book_structure(&pieces.concat(), |s| {
            let known: Vec<&str> = s.chapters.iter().map(|(id, _)| id.as_str()).collect();
            if known.len() != rest.len() || rest.iter().any(|id| !known.contains(&id.as_str())) {
                return Err(format!("the book holds {known:?}, not {rest:?}"));
            }
            s.chapters.sort_by_key(|(id, _)| rest.iter().position(|r| r == id));
            Ok(Vec::new())
        })
        .expect("read the book: document")
        .expect("reorder it"),
        "append" => {
            let body = merged_body(&pieces);
            let content = plotweb_crdt::materialize_body(&body).expect("read the body");
            let mut doc: serde_json::Value = serde_json::from_str(&content).expect("DocNode JSON");
            doc["content"].as_array_mut().expect("blocks").push(serde_json::json!({
                "type": "paragraph",
                "content": [{ "type": "text", "text": rest.join(" ") }],
            }));
            plotweb_crdt::apply_content(&body, &doc.to_string(), BodyKind::Chapter).expect("write the body")
        }
        "newer" => {
            let [text] = rest else { panic!("newer takes one text") };
            with_unknown_mark(&merged_body(&pieces), text)
        }
        "marked" => {
            let [text, preset] = rest else { panic!("marked takes a text and a preset's id") };
            let body = merged_body(&pieces);
            let content = plotweb_crdt::materialize_body(&body).expect("read the body");
            let mut doc: serde_json::Value = serde_json::from_str(&content).expect("DocNode JSON");
            let mark = serde_json::json!({ "type": "pw_preset", "attrs": { "id": preset } });
            let marks = if preset.is_empty() { Vec::new() } else { vec![mark] };
            let first = doc["content"][0]["content"].as_array_mut().expect("a first paragraph with text");
            first.push(serde_json::json!({ "type": "text", "text": text, "marks": marks }));
            plotweb_crdt::apply_content(&body, &doc.to_string(), BodyKind::Chapter).expect("write the body")
        }
        "preset" => {
            use plotweb_common::text_preset::{Look, Preset};
            use plotweb_crdt::project::{Project, presets};
            let [id, font, size] = rest else { panic!("preset takes an id, a family and a size") };
            let some = |s: &String| (!s.is_empty()).then(|| s.clone());
            let preset = Preset { id: id.clone(), name: format!("The {id}"), look: Look { font: some(font), size: some(size) }, order: 0 };
            let mut p = Project::load(&pieces.concat()).expect("read the project: document");
            presets::set(&mut p, &preset).expect("set the preset");
            p.save()
        }
        "manuscript" => {
            use plotweb_common::tree::{ManuscriptMeta, NodeId, pos};
            use plotweb_crdt::project::{Project, binder, card};
            let [ms, ms_title, scene, scene_title, pov] = rest else {
                panic!("usage: manuscript <ms id> <ms title> <scene id> <scene title> <pov note id>");
            };
            let mut p = Project::load(&pieces.concat()).expect("read the project: document");
            let tree = p.tree();
            let last = tree
                .children(NodeId::manuscripts_root().as_str())
                .last()
                .and_then(|id| tree.get(id.as_str()))
                .and_then(|n| n.pos.clone())
                .expect("the book's manuscript");
            let meta = ManuscriptMeta { levels: vec!["Chapter".into()], ..Default::default() };
            p.create_manuscript(&NodeId::new(ms.as_str()), ms_title, &meta, pos::after(&last))
                .expect("add the manuscript");
            binder::create(&mut p, scene, scene_title, ms, 0, binder::NewNode::Section).expect("add the scene");
            card::set(&mut p, scene, card::CardPatch { pov: Some(Some(pov.clone())), ..Default::default() })
                .expect("set its POV");
            p.save()
        }
        "outline" => {
            use plotweb_crdt::project::{Project, binder, card};
            let [salt, pov] = rest else { panic!("usage: outline <8 hex digits> <pov note id>") };
            let mut p = Project::load(&pieces.concat()).expect("read the project: document");
            let root = p.tree().manuscripts().first().expect("the book's manuscript").0.to_string();
            binder::set_levels(&mut p, &root, &["Part", "Chapter", "Scene"].map(String::from)).expect("set the levels");
            let mut n = 0u32;
            let mut make = |p: &mut Project, title: &str, parent: &str| {
                n += 1;
                let id = format!("{salt}-0000-4000-8000-{n:012x}");
                binder::create(p, &id, title, parent, usize::MAX, binder::NewNode::Section).expect("add a section");
                id
            };
            const PARTS: [&str; 3] = ["The Flats", "The Long Causeway", "Landfall"];
            const CHAPTERS: [&str; 3] = ["Marker Stones", "What the Ferryman Kept", "Low Tide"];
            const SCENES: [(&str, &str); 4] = [
                ("Dawn boat", "Ines counts the stones twice and comes up one short."),
                ("The keeper's ledger", "A name has been scraped out of the ledger, and the ink under it is still wet enough to smudge."),
                ("Salt", "They argue about the crossing."),
                ("Nobody on the slip", "The ferry comes in with its lamps lit and no one aboard; Tomas ties it up anyway."),
            ];
            let mut scenes = 0;
            for part in PARTS {
                let part = make(&mut p, part, &root);
                for chapter in CHAPTERS {
                    let chapter = make(&mut p, chapter, &part);
                    for (title, synopsis) in SCENES {
                        scenes += 1;
                        let scene = make(&mut p, &format!("{title} {scenes}"), &chapter);
                        let patch = card::CardPatch {
                            synopsis: Some(Some(synopsis.to_string())),
                            pov: (scenes % 4 != 0).then(|| Some(pov.clone())),
                            status: ["idea", "draft", "revised"].get(scenes % 5).map(|s| Some(s.to_string())),
                            ..Default::default()
                        };
                        card::set(&mut p, &scene, patch).expect("write its card");
                    }
                }
            }
            p.save()
        }
        other => panic!("unknown edit `{other}`"),
    };
    std::fs::write(dir.join("out"), out).expect("write the result");
}
