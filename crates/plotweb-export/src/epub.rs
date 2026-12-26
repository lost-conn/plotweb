use crate::{ExportChapter, ExportError, ExportInput, Opening, capped_level, content_to_xhtml_fragment, decode_entities};
use epub_builder::{EpubBuilder, EpubContent, ReferenceType, ZipLibrary};

impl From<epub_builder::Error> for ExportError {
    fn from(e: epub_builder::Error) -> Self {
        ExportError::Render(e.to_string())
    }
}

/// Stylesheet shared by every chapter XHTML document. Currently just enough to
/// render a scene-break `<hr>` as a short, centered, understated rule instead
/// of the reading-system default full-width 3D groove.
const STYLESHEET: &str = "hr {\n  border: none;\n  border-top: 1px solid currentColor;\n  width: 30%;\n  margin: 2em auto;\n  opacity: .5;\n}\n";

/// Render the manuscript as an EPUB: one XHTML document per page (a chapter with what
/// flows in it, a part's title page), in book order, with an auto-generated table of
/// contents nesting chapters under their parts.
pub fn render(input: &ExportInput) -> Result<Vec<u8>, ExportError> {
    let mut builder = EpubBuilder::new(ZipLibrary::new()?)?;
    builder.metadata("title", &input.title)?;
    builder.metadata("generator", "PlotWeb")?;
    if !input.description.trim().is_empty() {
        builder.metadata("description", input.description.trim())?;
    }
    let presets = plotweb_common::text_preset::css_in_print(&input.presets);
    builder.stylesheet(format!("{STYLESHEET}{presets}").as_bytes())?;

    for (i, page) in pages(&input.chapters).into_iter().enumerate() {
        let lead = &page[0];
        let mut body = xhtml_body(lead);
        for ch in &page[1..] {
            match ch.opening {
                Opening::Title => {
                    let title = decode_entities(&ch.title);
                    let n = capped_level(ch.level);
                    body.push_str(&format!("\n<h{n}>{}</h{n}>", html_escape::encode_text(title.trim())));
                }
                Opening::Break => body.push_str("\n<hr/>"),
                Opening::Plain | Opening::Page { .. } => {}
            }
            let text = xhtml_body(ch);
            if !text.is_empty() {
                body.push('\n');
                body.push_str(&text);
            }
        }
        let title = decode_entities(&lead.title);
        let title = title.trim();
        let href = format!("chapter_{}.xhtml", i + 1);
        if lead.level == 0 {
            // The manuscript's own body: no heading and no entry in the contents.
            let doc = wrap_xhtml(input.title.trim(), None, &body);
            builder.add_content(EpubContent::new(href, doc.as_bytes()).reftype(ReferenceType::Text))?;
        } else {
            let doc = wrap_xhtml(title, Some(capped_level(lead.level)), &body);
            let depth = match lead.opening {
                Opening::Page { depth } => depth,
                _ => 0,
            };
            // The contents nest pages under title pages; level 1 is the builder's default.
            let content = EpubContent::new(href, doc.as_bytes())
                .title(title)
                .level(depth as i32 + 1)
                .reftype(ReferenceType::Text);
            builder.add_content(content)?;
        }
    }

    let mut buf = Vec::new();
    builder.generate(&mut buf)?;
    Ok(buf)
}

/// The sections cut into pages: each starts where [`Opening::Page`] says, and the first
/// section starts one whatever it says.
fn pages(chapters: &[ExportChapter]) -> Vec<&[ExportChapter]> {
    chapters
        .chunk_by(|_, next| !matches!(next.opening, Opening::Page { .. }))
        .collect()
}

fn xhtml_body(ch: &ExportChapter) -> String {
    ch.content.as_deref().map(content_to_xhtml_fragment).unwrap_or_default()
}

/// Wrap a section body fragment in a minimal, well-formed XHTML document, headed
/// `<h{level}>` with its title (no heading for `None`).
fn wrap_xhtml(title: &str, level: Option<usize>, body: &str) -> String {
    let t = html_escape::encode_text(title);
    let heading = match level {
        Some(n) => format!("<h{n}>{t}</h{n}>\n"),
        None => String::new(),
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE html>\n\
<html xmlns=\"http://www.w3.org/1999/xhtml\">\n\
<head><meta charset=\"utf-8\"/><title>{t}</title>\n\
<link rel=\"stylesheet\" type=\"text/css\" href=\"stylesheet.css\"/></head>\n\
<body>\n{heading}{body}\n</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExportChapter;
    use crate::test_support::aligned_paragraph_json;
    use std::io::Read;

    #[test]
    fn centered_paragraph_survives_into_the_epub_chapter_xhtml() {
        let input = ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![ExportChapter::chapter("One", aligned_paragraph_json("center", "Centered"))],
        };
        let bytes = render(&input).expect("epub renders");

        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let mut xhtml = String::new();
        zip.by_name("OEBPS/chapter_1.xhtml")
            .expect("chapter_1.xhtml present")
            .read_to_string(&mut xhtml)
            .expect("readable xhtml");

        assert!(
            xhtml.contains(r#"<p style="text-align:center">Centered</p>"#),
            "chapter xhtml was: {xhtml}"
        );
    }

    #[test]
    fn the_stylesheet_has_the_presets() {
        let input = ExportInput {
            title: "Book".into(),
            description: String::new(),
            chapters: vec![ExportChapter::chapter("One", crate::test_support::preset_paragraph_json())],
            presets: crate::test_support::looks(),
        };
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(render(&input).unwrap())).unwrap();
        let mut read = |name: &str| {
            let mut s = String::new();
            zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
            s
        };
        let css = read("OEBPS/stylesheet.css");
        assert!(css.starts_with("hr {") && css.contains(".pw-preset-both{font-family:'M PLUS 1p';font-size:0.8em;}"), "{css}");
        assert!(css.contains(".pw-preset-size{font-size:2.4em;}") && !css.contains("a;b"), "{css}");
        assert!(read("OEBPS/chapter_1.xhtml").contains(r#"<span class="pw-preset-both">"#));
    }

    #[test]
    fn nested_sections_are_headed_by_level_and_nested_in_the_contents() {
        let input = ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![
                ExportChapter { title: "Part One".into(), content: None, level: 1, opening: Opening::Page { depth: 0 } },
                ExportChapter { title: "A scene".into(), content: Some("Scene text.".into()), level: 2, opening: Opening::Page { depth: 1 } },
            ],
        };
        let bytes = render(&input).expect("epub renders");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let mut read = |name: &str| {
            let mut s = String::new();
            zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
            s
        };
        assert!(read("OEBPS/chapter_1.xhtml").contains("<h1>Part One</h1>"));
        let scene = read("OEBPS/chapter_2.xhtml");
        assert!(scene.contains("<h2>A scene</h2>") && scene.contains("Scene text."), "{scene}");
        let toc = read("OEBPS/toc.ncx");
        let part = toc.find("Part One").expect("part in the contents");
        let nested = toc[part..].find("A scene").map(|i| &toc[part..part + i]);
        assert!(
            nested.is_some_and(|between| !between.contains("</navPoint>")),
            "the scene is listed inside the part: {toc}"
        );
    }

    #[test]
    fn a_page_is_one_document_with_its_scenes_in_it() {
        let section = |title: &str, content: Option<&str>, level: u8, opening| ExportChapter {
            title: title.into(),
            content: content.map(str::to_string),
            level,
            opening,
        };
        let read = |scene: Opening| {
            let input = ExportInput {
                presets: Default::default(),
                title: "Book".into(),
                description: String::new(),
                chapters: vec![
                    section("Part One", None, 1, Opening::Page { depth: 0 }),
                    section("One", Some("a"), 2, Opening::Page { depth: 1 }),
                    section("Scene <A>", Some("b"), 3, scene),
                    section("Alone", Some("c"), 3, Opening::Page { depth: 0 }),
                ],
            };
            let bytes = render(&input).expect("epub renders");
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
            let names: Vec<String> = zip.file_names().map(str::to_string).collect();
            let mut read = |name: &str| {
                let mut s = String::new();
                zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
                s
            };
            let pages = names.iter().filter(|n| n.contains("chapter_")).count();
            (pages, read("OEBPS/chapter_2.xhtml"), read("OEBPS/toc.ncx"))
        };

        let (pages, one, toc) = read(Opening::Break);
        assert_eq!(pages, 3);
        assert!(one.contains("<h2>One</h2>\n<p>a</p>\n\n<hr/>\n<p>b</p>"), "{one}");
        assert!(!one.contains("Scene") && !toc.contains("Scene"), "{one}{toc}");
        // One sits inside the part; Alone, at the top of the manuscript, beside it.
        let nav = |toc: &str, title: &str| toc.find(&format!("<text>{title}</text>")).expect("listed");
        let between = &toc[nav(&toc, "Part One")..nav(&toc, "One")];
        assert!(!between.contains("</navPoint>"), "{toc}");
        let after = &toc[nav(&toc, "One")..nav(&toc, "Alone")];
        assert_eq!(after.matches("</navPoint>").count(), 2, "{toc}");

        let (pages, one, toc) = read(Opening::Title);
        assert_eq!(pages, 3);
        assert!(one.contains("<h3>Scene &lt;A&gt;</h3>\n<p>b</p>") && !one.contains("<hr/>"), "{one}");
        assert!(!toc.contains("Scene"), "{toc}");
    }

    #[test]
    fn scene_break_renders_as_self_closing_hr_linked_to_a_stylesheet() {
        let input = ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![ExportChapter::chapter("One", "Para one.\n\n---\n\nPara two.")],
        };
        let bytes = render(&input).expect("epub renders");

        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");

        let mut xhtml = String::new();
        zip.by_name("OEBPS/chapter_1.xhtml")
            .expect("chapter_1.xhtml present")
            .read_to_string(&mut xhtml)
            .expect("readable xhtml");
        assert!(xhtml.contains("<hr/>"), "chapter xhtml was: {xhtml}");
        assert!(
            xhtml.contains(r#"<link rel="stylesheet" type="text/css" href="stylesheet.css"/>"#),
            "chapter xhtml was: {xhtml}"
        );

        let mut css = String::new();
        zip.by_name("OEBPS/stylesheet.css")
            .expect("stylesheet.css present")
            .read_to_string(&mut css)
            .expect("readable css");
        assert!(css.contains("hr {"), "stylesheet.css was: {css}");
        assert!(
            css.contains("border-top: 1px solid currentColor"),
            "stylesheet.css was: {css}"
        );
    }
}
