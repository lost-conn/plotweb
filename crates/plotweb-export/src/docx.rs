use std::io::Cursor;

use crate::{ExportError, ExportInput, Opening, capped_level, content_to_marked_markdown, decode_entities};
use docx_rs::{AlignmentType, BreakType, Docx, LineSpacing, Paragraph, Run, RunFonts};
use plotweb_common::text_preset::{Look, Looks, id_of_class};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Render the manuscript as a DOCX. Each section that shows its title starts with a
/// heading paragraph (`Heading1` for a chapter, deeper for a nested section, by its
/// level), one set off by a scene break with [`scene_break`]'s `* * *`, followed by its
/// body rendered from Markdown: paragraphs, headings, and inline
/// bold/italic/strikethrough.
pub fn render(input: &ExportInput) -> Result<Vec<u8>, ExportError> {
    let mut docx = Docx::new();

    for ch in &input.chapters {
        if ch.opening == Opening::Break {
            docx = docx.add_paragraph(scene_break());
        }
        if ch.headed() {
            let title = decode_entities(&ch.title);
            docx = docx.add_paragraph(
                Paragraph::new()
                    .style(&format!("Heading{}", capped_level(ch.level)))
                    .add_run(Run::new().add_text(title.trim())),
            );
        }
        // DocNode content is normalized to Markdown first so the existing
        // pulldown-cmark walker below is reused unchanged; legacy Markdown passes
        // through `content_to_marked_markdown` byte-for-byte.
        if let Some(content) = &ch.content {
            docx = render_chapter_body(docx, &content_to_marked_markdown(content), &input.presets);
        }
    }

    let mut cursor = Cursor::new(Vec::new());
    docx.build()
        .pack(&mut cursor)
        .map_err(|e| ExportError::Render(e.to_string()))?;
    Ok(cursor.into_inner())
}

/// A scene break: a standalone centered `* * *` paragraph with a little breathing room
/// above and below.
fn scene_break() -> Paragraph {
    Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(LineSpacing::new().before(240).after(240))
        .add_run(Run::new().add_text("* * *"))
}

/// Walk a chapter's Markdown and append its block elements to the document, its passages in
/// a text preset as `presets` has them.
fn render_chapter_body(mut docx: Docx, markdown: &str, presets: &Looks) -> Docx {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_SMART_PUNCTUATION);
    let decoded = decode_entities(markdown);

    let mut cur = Paragraph::new();
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut highlight = false;
    // Alignment captured from a `{align:X}` marker paragraph, applied to the
    // NEXT real paragraph instead of being emitted as literal text.
    let mut pending_align: Option<AlignmentType> = None;
    // True at the very start of a paragraph (no runs emitted yet) so a leading
    // `{align:X}` marker line can be consumed instead of rendered.
    let mut at_para_start = false;
    // Set when the just-consumed text was an align marker, so the following
    // soft break (the marker's trailing newline) is also swallowed.
    let mut skip_next_softbreak = false;
    // Whether the current paragraph has received any run. A paragraph that only
    // carried a standalone `{align:X}` marker is dropped (alignment carries to
    // the next paragraph) rather than emitted as an empty paragraph.
    let mut para_has_content = false;
    // Captured href of an open <a> tag; following text gets the URL appended.
    let mut link_href: Option<String> = None;
    // The open `<span>`s, each with the look of its preset, if it is of one.
    let mut spans: Vec<Option<&Look>> = Vec::new();

    for ev in Parser::new_ext(&decoded, opts) {
        match ev {
            Event::Start(Tag::Paragraph) => {
                cur = Paragraph::new();
                spans.clear();
                at_para_start = true;
                skip_next_softbreak = false;
                para_has_content = false;
            }
            Event::Start(Tag::Heading { level, .. }) => {
                cur = Paragraph::new().style(heading_style(level));
                spans.clear();
                at_para_start = false;
                para_has_content = true;
            }
            Event::End(TagEnd::Paragraph) => {
                // A paragraph that only held an alignment marker has no content;
                // drop it but keep the alignment pending for the next paragraph.
                if !para_has_content && pending_align.is_some() {
                    cur = Paragraph::new();
                    continue;
                }
                let mut p = std::mem::replace(&mut cur, Paragraph::new());
                if let Some(a) = pending_align.take() {
                    p = p.align(a);
                }
                docx = docx.add_paragraph(p);
            }
            Event::End(TagEnd::Heading(_)) => {
                docx = docx.add_paragraph(std::mem::replace(&mut cur, Paragraph::new()));
            }
            Event::Start(Tag::Strong) => bold = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Html(h) | Event::InlineHtml(h) => {
                // Stored inline tags pulldown-cmark passes through verbatim.
                let tag = h.as_ref().trim().to_lowercase();
                if tag.starts_with("<u>") || tag.starts_with("<ins>") {
                    underline = true;
                } else if tag.starts_with("</u>") || tag.starts_with("</ins>") {
                    underline = false;
                } else if tag.starts_with("<mark") {
                    highlight = true;
                } else if tag.starts_with("</mark>") {
                    highlight = false;
                } else if tag.starts_with("<strong") {
                    // Bold and italic where Markdown's own signs would not read as such.
                    bold = true;
                } else if tag.starts_with("</strong") {
                    bold = false;
                } else if tag.starts_with("<em") {
                    italic = true;
                } else if tag.starts_with("</em") {
                    italic = false;
                } else if tag.starts_with("<span") {
                    spans.push(span_preset(h.as_ref()).and_then(|id| presets.get(id)));
                } else if tag.starts_with("</span") {
                    spans.pop();
                } else if tag.starts_with("<a ") || tag.starts_with("<a>") {
                    link_href = extract_href(h.as_ref());
                } else if tag.starts_with("</a>") {
                    if let Some(href) = link_href.take() {
                        let run = Run::new().add_text(format!(" ({})", href));
                        cur = cur.add_run(run);
                        para_has_content = true;
                    }
                }
                at_para_start = false;
                // Other tags (e.g. <sub>/<sup>) are stripped; their inner text
                // still arrives as Text events and is kept.
            }
            Event::Text(t) | Event::Code(t) => {
                // A leading `{align:X}` marker line sets the paragraph alignment
                // and is not rendered as text.
                if at_para_start {
                    if let Some(a) = parse_align_marker(t.trim()) {
                        pending_align = Some(a);
                        at_para_start = false;
                        skip_next_softbreak = true;
                        continue;
                    }
                }
                at_para_start = false;
                let mut run = Run::new().add_text(t.as_ref());
                if bold {
                    run = run.bold();
                }
                if italic {
                    run = run.italic();
                }
                if underline {
                    run = run.underline("single");
                }
                if highlight {
                    run = run.highlight("yellow");
                }
                let look = spans.iter().rev().find_map(|look| *look);
                if let Some(family) = look.and_then(Look::family) {
                    run = run.fonts(RunFonts::new().ascii(family).hi_ansi(family).east_asia(family).cs(family));
                }
                if let Some(step) = look.and_then(Look::step) {
                    run = run.size((TEXT_SIZE * step.percent as usize + 50) / 100);
                }
                cur = cur.add_run(run);
                para_has_content = true;
            }
            Event::SoftBreak => {
                if skip_next_softbreak {
                    skip_next_softbreak = false;
                    continue;
                }
                cur = cur.add_run(Run::new().add_text(" "));
            }
            Event::HardBreak => {
                cur = cur.add_run(Run::new().add_break(BreakType::TextWrapping));
            }
            Event::Rule => {
                docx = docx.add_paragraph(scene_break());
            }
            _ => {}
        }
    }

    docx
}

/// The size of the document's text in half-points, headings included: it names none, and a
/// word processor then takes 10 points. A preset's size is in proportion to it.
const TEXT_SIZE: usize = 20;

/// The preset of a `<span>` as the editor's mark writes it.
fn span_preset(tag: &str) -> Option<&str> {
    id_of_class(tag.split_once("class=\"")?.1.split_once('"')?.0)
}

/// Map a lone `{align:X}` marker line to a docx paragraph alignment.
fn parse_align_marker(line: &str) -> Option<AlignmentType> {
    match line {
        "{align:center}" => Some(AlignmentType::Center),
        "{align:right}" => Some(AlignmentType::Right),
        "{align:justify}" => Some(AlignmentType::Both),
        _ => None,
    }
}

/// Pull the URL out of an `<a href="...">` opening tag.
fn extract_href(tag: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let idx = lower.find("href")?;
    let rest = &tag[idx + 4..];
    let eq = rest.find('=')?;
    let after = rest[eq + 1..].trim_start();
    let quote = after.chars().next()?;
    if quote == '"' || quote == '\'' {
        let end = after[1..].find(quote)?;
        Some(after[1..1 + end].to_string())
    } else {
        // Unquoted href: take up to whitespace or '>'.
        let end = after.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(after.len());
        Some(after[..end].to_string())
    }
}

fn heading_style(level: HeadingLevel) -> &'static str {
    match level {
        HeadingLevel::H1 => "Heading1",
        HeadingLevel::H2 => "Heading2",
        HeadingLevel::H3 => "Heading3",
        HeadingLevel::H4 => "Heading4",
        HeadingLevel::H5 => "Heading5",
        HeadingLevel::H6 => "Heading6",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExportChapter;
    use crate::test_support::aligned_paragraph_json;
    use std::io::Read;

    #[test]
    fn a_passage_has_the_font_and_the_size_of_its_preset() {
        let xml = document_xml(&crate::test_support::preset_paragraph_json());
        let run = |text: &str| {
            let end = xml.find(&format!(">{text}</w:t>")).unwrap_or_else(|| panic!("{text}: {xml}"));
            &xml[xml[..end].rfind("<w:r>").unwrap()..end]
        };
        assert!(run("font").contains(r#"w:ascii="Lora""#) && !run("font").contains("w:sz "), "{xml}");
        assert!(run("size").contains(r#"<w:sz w:val="48" />"#) && !run("size").contains("rFonts"), "{xml}");
        let both = run("both");
        assert!(both.contains(r#"w:ascii="M PLUS 1p""#) && both.contains(r#"<w:sz w:val="16" />"#) && both.contains("<w:b />"), "{both}");
        for plain in ["before ", " after", "gone"] {
            assert!(!run(plain).contains("rFonts") && !run(plain).contains("w:sz"), "{plain}: {xml}");
        }
        assert!(!xml.contains("span") && !xml.contains("pw-preset"), "{xml}");
    }

    /// Where `**` and `*` would not read as bold and italic the text comes as `<strong>` and
    /// `<em>`.
    #[test]
    fn bold_and_italic_against_a_letter_are_kept() {
        let text = |t: &str, mark: &str| serde_json::json!({"type": "text", "text": t, "marks": [{"type": mark}]});
        let json = serde_json::json!({"type": "doc", "content": [{"type": "paragraph", "content": [
            {"type": "text", "text": "un"},
            text("(loud)", "bold"),
            {"type": "text", "text": "ly"},
            text("(slanted)", "italic"),
            {"type": "text", "text": "s"},
        ]}]})
        .to_string();
        let markdown = crate::content_to_markdown(&json);
        assert!(markdown.contains("<strong>") && markdown.contains("<em>"), "{markdown}");
        let xml = document_xml(&json);
        let run = |text: &str| {
            let end = xml.find(&format!(">{text}</w:t>")).unwrap_or_else(|| panic!("{text}: {xml}"));
            &xml[xml[..end].rfind("<w:r>").unwrap()..end]
        };
        assert!(run("(loud)").contains("<w:b />") && !run("(loud)").contains("<w:i />"), "{xml}");
        assert!(run("(slanted)").contains("<w:i />") && !run("(slanted)").contains("<w:b />"), "{xml}");
        for plain in ["un", "ly", "s"] {
            assert!(!run(plain).contains("<w:b />") && !run(plain).contains("<w:i />"), "{plain}: {xml}");
        }
    }

    /// Render a one-chapter DOCX from `content` and return `word/document.xml`.
    fn document_xml(content: &str) -> String {
        let input = ExportInput {
            presets: crate::test_support::looks(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![ExportChapter::chapter("One", content)],
        };
        let bytes = render(&input).expect("docx renders");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let mut xml = String::new();
        zip.by_name("word/document.xml")
            .expect("word/document.xml present")
            .read_to_string(&mut xml)
            .expect("readable xml");
        xml
    }

    #[test]
    fn nested_sections_get_deeper_heading_styles_and_containers_no_body() {
        let input = ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![
                ExportChapter { title: "Part One".into(), content: None, level: 1, opening: Opening::Page { depth: 0 } },
                ExportChapter { title: "A scene".into(), content: Some("Scene text.".into()), level: 3, opening: Opening::Page { depth: 0 } },
                ExportChapter { title: "Front".into(), content: Some("Front text.".into()), level: 0, opening: Opening::Page { depth: 0 } },
            ],
        };
        let bytes = render(&input).expect("docx renders");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let mut xml = String::new();
        zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
        assert!(xml.contains(r#"w:val="Heading1""#) && xml.contains("Part One"), "{xml}");
        assert!(xml.contains(r#"w:val="Heading3""#) && xml.contains("Scene text."), "{xml}");
        assert!(xml.contains("Front text.") && !xml.contains(">Front<"), "{xml}");
    }

    #[test]
    fn a_flowing_scene_opens_with_a_break_or_its_title() {
        let xml = |scene: Opening| {
            let mut flowing = ExportChapter::chapter("Scene A", "b");
            flowing.level = 2;
            flowing.opening = scene;
            let input = ExportInput {
                presets: Default::default(),
                title: "Book".into(),
                description: String::new(),
                chapters: vec![ExportChapter::chapter("One", "a"), flowing],
            };
            let bytes = render(&input).expect("docx renders");
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
            let mut xml = String::new();
            zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
            xml
        };
        let hidden = xml(Opening::Break);
        assert!(hidden.contains("* * *") && !hidden.contains("Scene A"), "{hidden}");
        assert!(!hidden.contains("Heading2"), "{hidden}");
        let shown = xml(Opening::Title);
        assert!(shown.contains("Heading2") && shown.contains("Scene A"), "{shown}");
        assert!(!shown.contains("* * *"), "{shown}");
        let plain = xml(Opening::Plain);
        assert!(!plain.contains("* * *") && !plain.contains("Scene A"), "{plain}");
    }

    #[test]
    fn centered_paragraph_sets_w_jc_center() {
        let xml = document_xml(&aligned_paragraph_json("center", "Centered"));
        assert!(
            xml.contains(r#"<w:jc w:val="center"/>"#) || xml.contains(r#"<w:jc w:val="center" />"#),
            "document.xml was: {xml}"
        );
        assert!(xml.contains("Centered"), "document.xml was: {xml}");
    }

    #[test]
    fn right_aligned_paragraph_sets_w_jc_right() {
        let xml = document_xml(&aligned_paragraph_json("right", "Righty"));
        assert!(
            xml.contains(r#"<w:jc w:val="right"/>"#) || xml.contains(r#"<w:jc w:val="right" />"#),
            "document.xml was: {xml}"
        );
    }

    #[test]
    fn justified_paragraph_sets_w_jc_both() {
        // docx's justification value for "justify" is "both", not "justify".
        let xml = document_xml(&aligned_paragraph_json("justify", "Justified"));
        assert!(
            xml.contains(r#"<w:jc w:val="both"/>"#) || xml.contains(r#"<w:jc w:val="both" />"#),
            "document.xml was: {xml}"
        );
    }

    #[test]
    fn scene_break_becomes_centered_asterisks_paragraph() {
        // `---` reaches the DOCX walker as `Event::Rule` (legacy Markdown passes
        // through `content_to_markdown` untouched); it must become its own
        // centered `* * *` paragraph rather than being silently dropped.
        let xml = document_xml("Para one.\n\n---\n\nPara two.");
        assert!(xml.contains("* * *"), "document.xml was: {xml}");
        assert!(
            xml.contains(r#"<w:jc w:val="center"/>"#) || xml.contains(r#"<w:jc w:val="center" />"#),
            "document.xml was: {xml}"
        );
        assert!(xml.contains("Para one."), "document.xml was: {xml}");
        assert!(xml.contains("Para two."), "document.xml was: {xml}");
    }

    #[test]
    fn default_aligned_paragraph_sets_no_w_jc() {
        // Left/default alignment must not appear as an explicit `w:jc` at all —
        // matches `parse_align_marker` returning `None` for anything else.
        let json = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Plain"}]}]}"#;
        let xml = document_xml(json);
        assert!(!xml.contains("w:jc"), "document.xml was: {xml}");
        assert!(xml.contains("Plain"), "document.xml was: {xml}");
    }
}
