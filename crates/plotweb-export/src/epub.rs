use crate::{ExportError, ExportInput, capped_level, content_to_xhtml_fragment, decode_entities};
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

/// Render the manuscript as an EPUB: one XHTML document per chapter, in book
/// order, with an auto-generated table of contents.
pub fn render(input: &ExportInput) -> Result<Vec<u8>, ExportError> {
    let mut builder = EpubBuilder::new(ZipLibrary::new()?)?;
    builder.metadata("title", &input.title)?;
    builder.metadata("generator", "PlotWeb")?;
    if !input.description.trim().is_empty() {
        builder.metadata("description", input.description.trim())?;
    }
    builder.stylesheet(STYLESHEET.as_bytes())?;

    for (i, ch) in input.chapters.iter().enumerate() {
        let title = decode_entities(&ch.title);
        let title = title.trim();
        let body = ch
            .content
            .as_deref()
            .map(content_to_xhtml_fragment)
            .unwrap_or_default();
        let href = format!("chapter_{}.xhtml", i + 1);
        if ch.level == 0 {
            // The manuscript's own body: no heading and no entry in the contents.
            let doc = wrap_xhtml(input.title.trim(), None, &body);
            builder.add_content(EpubContent::new(href, doc.as_bytes()).reftype(ReferenceType::Text))?;
        } else {
            let level = capped_level(ch.level);
            let doc = wrap_xhtml(title, Some(level), &body);
            // The contents nest by level; a chapter is level 1, the builder's default.
            let content = EpubContent::new(href, doc.as_bytes())
                .title(title)
                .level(level as i32)
                .reftype(ReferenceType::Text);
            builder.add_content(content)?;
        }
    }

    let mut buf = Vec::new();
    builder.generate(&mut buf)?;
    Ok(buf)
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
    fn nested_sections_are_headed_by_level_and_nested_in_the_contents() {
        let input = ExportInput {
            title: "Book".into(),
            description: String::new(),
            chapters: vec![
                ExportChapter { title: "Part One".into(), content: None, level: 1 },
                ExportChapter { title: "A scene".into(), content: Some("Scene text.".into()), level: 2 },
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
    fn scene_break_renders_as_self_closing_hr_linked_to_a_stylesheet() {
        let input = ExportInput {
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
