//! Every document in an EPUB is XML, and a reading app that cannot parse one shows none
//! of it: a whole chapter, scenes and all. So what chapters can hold (pictures above
//! all) is exported here and read back with an XML parser.

use std::io::Read;

use plotweb_export::{ExportChapter, ExportFormat, ExportInput, Opening, export};
use quick_xml::events::Event;

/// Read `xml` to its end: every element closed in order, every attribute and every
/// reference one XML knows. Returns the elements' names.
fn parse(xml: &str) -> Result<Vec<String>, String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let (mut names, mut open) = (Vec::new(), 0);
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                for attribute in tag.attributes() {
                    let attribute = attribute.map_err(|e| e.to_string())?;
                    attribute.unescape_value().map_err(|e| e.to_string())?;
                    if attribute.value.contains(&b'<') {
                        return Err(format!("< in an attribute of {tag:?}"));
                    }
                }
                names.push(String::from_utf8_lossy(tag.name().as_ref()).into_owned());
                open += i32::from(matches!(event, Event::Start(_)));
            }
            Event::End(_) => open -= 1,
            Event::Text(text) => {
                text.unescape().map_err(|e| e.to_string())?;
            }
            Event::Eof if open == 0 => return Ok(names),
            Event::Eof => return Err(format!("{open} elements left open")),
            _ => {}
        }
    }
}

#[test]
fn chapters_with_pictures_are_well_formed() {
    let docnode = r#"{"type":"doc","content":[
        {"type":"paragraph","content":[
            {"type":"text","text":"Before"},
            {"type":"image","attrs":{"src":"/api/books/b/images/a.png?w=1&h=2","alt":"1 > 0, \"so\" <there>"}},
            {"type":"hard_break"},
            {"type":"text","text":"after & on"}]},
        {"type":"horizontal_rule"},
        {"type":"paragraph","content":[{"type":"image","attrs":{"src":"b.png"}}]}]}"#;
    let legacy = "A ![pic > ture](c.png) and <img src=\"d.png\" alt=\"a > b\"> here.<br>\n\n\
                  <img src=e.png hidden>\n\n---\n\n<img src=\"/f?a=1&amp;b=2\">\n\nEnd.\n";
    let scene = |content: &str| ExportChapter {
        title: "Scene".into(),
        content: Some(content.into()),
        level: 2,
        opening: Opening::Break,
    };
    let input = ExportInput {
        presets: Default::default(),
        title: "Book & co".into(),
        description: String::new(),
        chapters: vec![
            ExportChapter::chapter("One", docnode),
            scene(legacy),
            scene("The last scene."),
        ],
    };
    let bytes = export(&input, ExportFormat::Epub).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let names: Vec<String> = zip.file_names().map(str::to_string).collect();
    let mut pictures = 0;
    for name in names.iter().filter(|n| n.ends_with("html") || n.ends_with(".ncx") || n.ends_with(".opf")) {
        let mut xml = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut xml).unwrap();
        let elements = parse(&xml).unwrap_or_else(|e| panic!("{name}: {e}\n{xml}"));
        pictures += elements.iter().filter(|e| *e == "img").count();
    }
    assert_eq!(pictures, 6, "all of them, in the chapter");
}

#[test]
fn the_parser_would_notice() {
    for bad in ["<p><img src=\"a\"></p>", "<p><br>", "<img src=a/>", "<img hidden/>", "<img alt=\"a&b\"/>", "<p>&nbsp;</p>"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert_eq!(parse("<p>a &amp; b<br/></p>").unwrap(), ["p", "br"]);
}
