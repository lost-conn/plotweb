use crate::{ExportInput, capped_level, content_to_markdown, decode_entities};

/// Render the manuscript as a single Markdown document: one heading per section
/// (`#` for a chapter, `##` for a section nested in it, by its level), followed by
/// its entity-decoded body.
///
/// Using a top-level `#` per chapter mirrors the import chapter detector
/// (which treats a level-1 heading as a chapter boundary), so a file exported
/// here round-trips cleanly back through import. The book title/description are
/// intentionally omitted so re-import doesn't pick the title up as a chapter.
pub fn render(input: &ExportInput) -> String {
    let mut out = String::new();
    for (i, ch) in input.chapters.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        let headed = ch.level > 0;
        if headed {
            out.push_str(&"#".repeat(capped_level(ch.level)));
            out.push(' ');
            out.push_str(decode_entities(&ch.title).trim());
        }
        if let Some(content) = &ch.content {
            if headed {
                out.push_str("\n\n");
            }
            out.push_str(
                strip_align_markers(&decode_entities(&content_to_markdown(content))).trim_end(),
            );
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
        };
        let md = render(&ExportInput {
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
