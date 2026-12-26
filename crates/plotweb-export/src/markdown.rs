use crate::{ExportInput, Opening, capped_level, content_to_markdown, decode_entities};

/// Render the manuscript as a single Markdown document: one heading per section that
/// shows its title (`#` for a chapter, `##` for a section nested in it, by its level),
/// followed by its entity-decoded body. A section that flows on without its title is
/// set off by a `---` scene break where the composition puts one.
///
/// Using a top-level `#` per chapter mirrors the import chapter detector
/// (which treats a level-1 heading as a chapter boundary), so a flat file exported
/// here round-trips cleanly back through import. The book title/description are
/// intentionally omitted so re-import doesn't pick the title up as a chapter.
pub fn render(input: &ExportInput) -> String {
    let mut out = String::new();
    for (i, ch) in input.chapters.iter().enumerate() {
        let body = ch.content.as_deref().map(|content| {
            let md = strip_align_markers(&decode_entities(&content_to_markdown(content)));
            md.trim_end().to_string()
        });
        let headed = ch.headed();
        let flows = !matches!(ch.opening, Opening::Page { .. });
        if flows {
            if !headed && body.as_deref().is_none_or(|b| b.trim().is_empty()) {
                continue;
            }
            // An empty page opening leaves blank lines behind its heading.
            out.truncate(out.trim_end().len());
        }
        if i > 0 && !(flows && out.is_empty()) {
            out.push_str("\n\n");
        }
        if headed {
            out.push_str(&"#".repeat(capped_level(ch.level)));
            out.push(' ');
            out.push_str(decode_entities(&ch.title).trim());
        } else if ch.opening == Opening::Break {
            out.push_str("---\n\n");
        }
        if let Some(body) = &body {
            if headed {
                out.push_str("\n\n");
            }
            out.push_str(body);
        }
    }
    out.push('\n');
    out
}

/// Drop any line that is exactly a block alignment marker (`{align:center}`,
/// `{align:right}`, `{align:justify}`). Plain Markdown can't express paragraph
/// alignment, so these internal markers would otherwise leak into output as
/// literal garbage text.
fn strip_align_markers(content: &str) -> String {
    let mut out = String::new();
    let mut first = true;
    for line in content.lines() {
        if is_align_marker(line) {
            continue;
        }
        if !first {
            out.push('\n');
        }
        out.push_str(line);
        first = false;
    }
    out
}

/// True when `line` is exactly one of the recognized alignment markers.
fn is_align_marker(line: &str) -> bool {
    matches!(
        line.trim(),
        "{align:center}" | "{align:right}" | "{align:justify}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExportChapter;

    fn input(chapters: Vec<(&str, &str)>) -> ExportInput {
        ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: chapters
                .into_iter()
                .map(|(t, c)| ExportChapter::chapter(t, c))
                .collect(),
        }
    }

    #[test]
    fn decodes_entities_in_body_and_title() {
        let md = render(&input(vec![(
            "Chapter One&colon; Dawn",
            "Destroy the Machine&period; Liberate the people&period;",
        )]));
        assert!(md.contains("# Chapter One: Dawn"));
        assert!(md.contains("Destroy the Machine. Liberate the people."));
        assert!(!md.contains("&period;"));
    }

    #[test]
    fn separates_chapters_with_blank_line() {
        let md = render(&input(vec![("One", "a"), ("Two", "b")]));
        assert_eq!(md, "# One\n\na\n\n# Two\n\nb\n");
    }

    #[test]
    fn nested_sections_take_their_level_and_containers_print_only_a_heading() {
        let section = |title: &str, content: Option<&str>, level: u8| ExportChapter {
            title: title.into(),
            content: content.map(str::to_string),
            level,
            opening: Opening::Page { depth: 0 },
        };
        let md = render(&ExportInput {
            presets: Default::default(),
            title: "Book".into(),
            description: String::new(),
            chapters: vec![
                section("Front", Some("Before it all."), 0),
                section("Part One", None, 1),
                section("One", Some("a"), 2),
                section("A scene", Some("b"), 3),
                section("Deep", Some("c"), 9),
            ],
        });
        assert_eq!(
            md,
            "Before it all.\n\n# Part One\n\n## One\n\na\n\n### A scene\n\nb\n\n###### Deep\n\nc\n"
        );
    }

    /// A part, a chapter with its own text and two scenes, a scene with no text, and a
    /// scene that starts its own page.
    fn composed(scene: Opening) -> Vec<ExportChapter> {
        let section = |title: &str, content: Option<&str>, level: u8, opening| ExportChapter {
            title: title.into(),
            content: content.map(str::to_string),
            level,
            opening,
        };
        vec![
            section("Part One", None, 1, Opening::Page { depth: 0 }),
            section("One", Some("a"), 2, Opening::Page { depth: 1 }),
            section("Scene A", Some("b"), 3, scene),
            section("Unwritten", Some(""), 3, if scene == Opening::Break { Opening::Plain } else { scene }),
            section("Scene B", Some("c"), 3, scene),
            section("Two", Some(""), 2, Opening::Page { depth: 1 }),
            section("Scene C", Some("d"), 3, if scene == Opening::Break { Opening::Plain } else { scene }),
            section("Alone", Some("e"), 3, Opening::Page { depth: 0 }),
        ]
    }

    fn rendered(chapters: Vec<ExportChapter>) -> String {
        render(&ExportInput { presets: Default::default(), title: "Book".into(), description: String::new(), chapters })
    }

    #[test]
    fn scenes_without_titles_are_set_off_by_a_thematic_break() {
        assert_eq!(
            rendered(composed(Opening::Break)),
            "# Part One\n\n## One\n\na\n\n---\n\nb\n\n---\n\nc\n\n## Two\n\nd\n\n### Alone\n\ne\n"
        );
    }

    #[test]
    fn scenes_with_titles_keep_their_headings() {
        assert_eq!(
            rendered(composed(Opening::Title)),
            "# Part One\n\n## One\n\na\n\n### Scene A\n\nb\n\n### Unwritten\n\n### Scene B\n\nc\n\n## Two\n\n### Scene C\n\nd\n\n### Alone\n\ne\n"
        );
    }

    #[test]
    fn strips_alignment_markers() {
        let md = render(&input(vec![(
            "One",
            "{align:center}\nCentered line\n\n{align:right}\nRight line",
        )]));
        assert!(!md.contains("{align:"));
        assert!(md.contains("Centered line"));
        assert!(md.contains("Right line"));
    }

    #[test]
    fn a_docnode_aligned_paragraph_leaks_no_marker_into_the_markdown() {
        // The markers above are an *internal* bridge: `content_to_markdown` mints
        // one for every aligned DocNode paragraph so the DOCX exporter can turn it
        // into `w:jc`. The Markdown export is the one consumer with nothing to
        // turn it into, so it has to be the one that throws it away — a leak here
        // puts literal `{align:center}` in a manuscript the author opens.
        let md = render(&input(vec![(
            "One",
            &crate::test_support::aligned_paragraph_json("center", "Centered"),
        )]));
        assert!(!md.contains("{align:"), "markdown was: {md}");
        assert!(md.contains("Centered"), "markdown was: {md}");
    }
}
