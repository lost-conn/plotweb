//! A flat book's exports, byte for byte as they were before pages were composed: the
//! fixtures were written by the exporter of 53120f8 (2026-12-12). `UPDATE_FIXTURES=1`
//! rewrites them, which only a deliberate change of the flat output should need.

use std::io::Read;
use std::path::PathBuf;

use plotweb_export::{ExportChapter, ExportFormat, ExportInput, export};

fn book() -> ExportInput {
    let docnode = r#"{"type":"doc","content":[
        {"type":"heading","attrs":{"level":1},"content":[{"type":"text","text":"Inside"}]},
        {"type":"paragraph","attrs":{"text_align":"center"},"content":[{"type":"text","text":"Centred &amp; calm."}]},
        {"type":"horizontal_rule"},
        {"type":"paragraph","content":[{"type":"text","text":"After the break "},{"type":"text","text":"boldly","marks":[{"type":"bold"}]}]},
        {"type":"horizontal_rule"}]}"#;
    ExportInput {
        presets: Default::default(),
        title: "The Flat Book".into(),
        description: "Three chapters and an empty one.".into(),
        chapters: vec![
            ExportChapter::chapter("One&colon; Dawn", docnode),
            ExportChapter::chapter("Two", ""),
            ExportChapter::chapter("Three & last", "Legacy *text*&period;\n\n---\n\nMore of it.\n"),
            ExportChapter::chapter("", "Untitled text."),
        ],
    }
}

fn check(name: &str, got: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/flat").join(name);
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(got, want, "{name}");
}

/// The zip's entry names, and the text of the one called `name`.
fn entry(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut out = String::new();
    zip.by_name(name).unwrap_or_else(|e| panic!("{name}: {e}")).read_to_string(&mut out).unwrap();
    out
}

#[test]
fn flat_markdown_is_unchanged() {
    let md = export(&book(), ExportFormat::Markdown).unwrap();
    check("book.md", &String::from_utf8(md).unwrap());
}

#[test]
fn flat_docx_is_unchanged() {
    let docx = export(&book(), ExportFormat::Docx).unwrap();
    check("document.xml", &entry(&docx, "word/document.xml"));
}

#[test]
fn flat_epub_is_unchanged() {
    let epub = export(&book(), ExportFormat::Epub).unwrap();
    let names: Vec<String> = {
        let zip = zip::ZipArchive::new(std::io::Cursor::new(&epub)).unwrap();
        let mut names: Vec<String> = zip.file_names().map(str::to_string).collect();
        names.sort();
        names
    };
    check("epub-entries.txt", &names.join("\n"));
    for n in 1..=4 {
        check(&format!("chapter_{n}.xhtml"), &entry(&epub, &format!("OEBPS/chapter_{n}.xhtml")));
    }
    check("stylesheet.css", &entry(&epub, "OEBPS/stylesheet.css"));
    check("nav.xhtml", &entry(&epub, "OEBPS/nav.xhtml"));
    // The contents also carry a random identifier above the map.
    let toc = entry(&epub, "OEBPS/toc.ncx");
    check("toc-navmap.xml", &toc[toc.find("<navMap>").expect("a navMap")..]);
}
