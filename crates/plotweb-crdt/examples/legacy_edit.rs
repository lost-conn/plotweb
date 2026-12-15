//! Make the edit an older PlotWeb would have left unsent on a device (e2e fixture).
//!
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> order <id>…
//!     cargo run -p plotweb-crdt --example legacy_edit -- <dir> append <text>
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, op, rest @ ..] = args.as_slice() else {
        panic!("usage: legacy_edit <dir> order <id>… | append <text>");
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
        other => panic!("unknown edit `{other}`"),
    };
    std::fs::write(dir.join("out"), out).expect("write the result");
}
