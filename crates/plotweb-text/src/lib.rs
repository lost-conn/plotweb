//! The schema of every text of PlotWeb: rinch's starter kit and the mark of a passage in a
//! text preset ([`plotweb_common::text_preset`], the frozen format).
//!
//! **Every reader and writer of a body uses [`schema`]**, the server, the export and the
//! client alike; a test here looks for one that does not. The starter kit alone refuses a
//! text that has the mark: its editor would open nothing, and a session it is open in stops
//! syncing without a word.
//!
//! **HTML makes no mark**, whoever reads it: a paste from another program, an imported file, a
//! text from before the store. The one exception is a paste of PlotWeb's own text into an
//! editor ([`edit::paste`]); the other way to make one is the author's ([`edit::put`]).

pub mod edit;

use std::collections::BTreeSet;

use plotweb_common::text_preset::{ATTR, MARK, class, is_id};
use rinch_editor_core::schema::{AttrSpec, MarkSpan, MarkSpec};
use rinch_editor_core::{Node, Schema};

/// The schema of a body. A text has one preset at most at any place (the mark `excludes`
/// itself), and a mark without a usable id is read, kept and shown as nothing rather than
/// refused.
pub fn schema() -> Schema {
    let preset = MarkSpec::builder(MARK)
        .attr(ATTR, AttrSpec::optional(""))
        .excludes(MARK)
        .span(MarkSpan { write: |attrs| Some(vec![("class", class(attrs.get_str(ATTR)?)?)]), read: edit::read })
        .build();
    Schema::starter_kit_builder().mark(MARK, preset).build()
}

/// The presets the text of `doc` names.
pub fn presets(doc: &Node) -> BTreeSet<String> {
    fn walk(node: &Node, out: &mut BTreeSet<String>) {
        for mark in node.marks().iter().filter(|m| m.type_name() == MARK) {
            if let Some(id) = mark.attrs.get_str(ATTR).filter(|id| is_id(id))
                && !out.contains(id)
            {
                out.insert(id.to_string());
            }
        }
        for child in node.content().children() {
            walk(child, out);
        }
    }
    let mut out = BTreeSet::new();
    walk(doc, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rinch_editor_core::serialize::{DocNode, node_to_html, slice_from_html};
    use serde_json::{Value, json};

    fn read(marks: Value) -> Node {
        let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
            {"type": "text", "text": "One", "marks": marks}]}]});
        schema().node_from_doc(&serde_json::from_value::<DocNode>(doc).unwrap()).unwrap()
    }

    fn marked() -> Node {
        read(json!([{"type": "bold"}, {"type": "pw_preset", "attrs": {"id": "ships-log"}}]))
    }

    #[test]
    fn a_passage_carries_the_class_of_its_preset() {
        let html = node_to_html(&marked());
        assert!(html.contains(r#"<span class="pw-preset-ships-log">"#) && html.contains("<strong>"), "{html}");
        assert_eq!(presets(&marked()).into_iter().collect::<Vec<_>>(), ["ships-log"]);
    }

    #[test]
    fn an_id_that_is_none_is_kept_and_not_shown() {
        for marks in [
            json!([{"type": "pw_preset", "attrs": {"id": "x\" onclick=\"y"}}]),
            json!([{"type": "pw_preset", "attrs": {"id": "a b"}}]),
            json!([{"type": "pw_preset", "attrs": {"id": 7}}]),
            json!([{"type": "pw_preset", "attrs": {"id": null}}]),
            json!([{"type": "pw_preset"}]),
        ] {
            let doc = read(marks.clone());
            assert_eq!(node_to_html(&doc), "<p>One</p>", "{marks}");
            assert!(presets(&doc).is_empty());
            let kept = serde_json::to_value(doc.to_doc().unwrap()).unwrap();
            let kept = &kept["content"][0]["content"][0]["marks"][0];
            assert_eq!(kept["type"], "pw_preset", "{marks}");
            if marks[0]["attrs"].is_object() {
                assert_eq!(kept["attrs"], marks[0]["attrs"]);
            }
        }
    }

    /// Read as every import and older text is: neither our own spans nor another program's
    /// make one.
    #[test]
    fn html_makes_no_mark() {
        let s = schema();
        for html in [
            node_to_html(&marked()).as_str(),
            "<p><span style=\"font-family:Arial;font-size:48px\">One</span></p>",
        ] {
            let doc = s.branch("doc", slice_from_html(&s, html).unwrap().content).unwrap();
            let shown = node_to_html(&doc);
            assert!(!shown.contains("<span") && shown.contains("One"), "{html}: {shown}");
        }
    }

    /// A text read or written with rinch's own schema loses its presets, or does not
    /// open at all. This crate and `rinch_backend::create_editor` are the only ways to one.
    #[test]
    fn nothing_else_builds_a_schema_or_an_editor() {
        fn look(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !matches!(name.as_str(), "target" | "dist" | "node_modules" | "plotweb-text") {
                        look(&path, found);
                    }
                } else if name.ends_with(".rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (n, line) in text.lines().enumerate() {
                        if ["starter_kit", "rinch_web::create_editor", "prelude::create_editor"].iter().any(|w| line.contains(w))
                            && !line.trim_start().starts_with("//")
                        {
                            found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                        }
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut found = Vec::new();
        look(&root.join("crates"), &mut found);
        look(&root.join("plotweb-web/src"), &mut found);
        assert!(found.is_empty(), "use plotweb_text::schema(): {found:#?}");
    }
}
