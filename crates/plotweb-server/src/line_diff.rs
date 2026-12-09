//! A small line diff for checkpoint history (phase F, F5).
//!
//! Git's history diff came from libgit2, comparing the stored files line by line —
//! which for a `DocNode` JSON body is one enormous line. Checkpoints are compared as
//! **prose**: a body becomes one line per text block ([`prose_lines`]), and the two
//! line lists are diffed into the same `DiffHunk` / `DiffLine` shape the history panel
//! already renders (`'+'`, `'-'`, `' '`), with a few lines of context around each
//! change.
//!
//! Pure functions, no I/O.

use plotweb_common::{DiffHunk, DiffLine};

/// Lines of context kept around each change, as `git diff` does.
pub const CONTEXT: usize = 3;

/// Above this many cells the middle of a diff is not aligned line by line but shown
/// as removed-then-added. Common leading and trailing lines are trimmed first, so this
/// only bites when most of a long chapter changed at once.
const MAX_CELLS: usize = 4_000_000;

/// The text of a body, one entry per text block (paragraph, heading, list item…).
///
/// `DocNode` JSON is walked structurally: a node whose children are inline (text,
/// a hard break, an image) is a text block and becomes one line; anything else is a
/// container and is descended into. Content that is not JSON (a legacy Markdown or
/// HTML body) is split on newlines as it is.
pub fn prose_lines(content: &str) -> Vec<String> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let mut lines = Vec::new();
            collect_blocks(&value, &mut lines);
            return lines;
        }
    }
    trimmed.lines().map(str::to_string).collect()
}

fn is_inline(node: &serde_json::Value) -> bool {
    node.get("text").is_some()
        || matches!(
            node.get("type").and_then(|t| t.as_str()),
            Some("text" | "hard_break" | "image")
        )
}

fn inline_text(node: &serde_json::Value, out: &mut String) {
    if let Some(text) = node.get("text").and_then(|t| t.as_str()) {
        out.push_str(text);
    } else if node.get("type").and_then(|t| t.as_str()) == Some("hard_break") {
        out.push(' ');
    }
}

fn collect_blocks(node: &serde_json::Value, lines: &mut Vec<String>) {
    let Some(children) = node.get("content").and_then(|c| c.as_array()) else {
        return;
    };
    if children.iter().any(is_inline) {
        let mut line = String::new();
        for child in children {
            if is_inline(child) {
                inline_text(child, &mut line);
            } else {
                // A block inside an inline run is malformed; keep its words anyway.
                let mut nested = Vec::new();
                collect_blocks(child, &mut nested);
                line.push_str(&nested.join(" "));
            }
        }
        lines.push(line);
    } else {
        for child in children {
            collect_blocks(child, lines);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Keep,
    Del,
    Add,
}

/// Diff `old` against `new` into hunks with [`CONTEXT`] lines of context. No hunks
/// when the two are equal.
pub fn line_hunks(old: &[String], new: &[String]) -> Vec<DiffHunk> {
    let ops = edit_script(old, new);
    group(&ops, CONTEXT)
}

/// One hunk holding every line of `lines` with `origin` — a chapter added or deleted
/// whole.
pub fn whole(lines: &[String], origin: char) -> Vec<DiffHunk> {
    if lines.is_empty() {
        return Vec::new();
    }
    vec![DiffHunk {
        lines: lines
            .iter()
            .map(|l| DiffLine {
                origin: origin.to_string(),
                content: l.clone(),
            })
            .collect(),
    }]
}

fn edit_script<'a>(old: &'a [String], new: &'a [String]) -> Vec<(Op, &'a str)> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();

    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];

    let mut ops: Vec<(Op, &str)> = old[..prefix].iter().map(|l| (Op::Keep, l.as_str())).collect();

    if a.len().saturating_mul(b.len()) > MAX_CELLS {
        ops.extend(a.iter().map(|l| (Op::Del, l.as_str())));
        ops.extend(b.iter().map(|l| (Op::Add, l.as_str())));
    } else {
        // Longest common subsequence, filled from the end so the walk below goes
        // forward. `lcs[i][j]` = LCS length of a[i..] and b[j..].
        let w = b.len() + 1;
        let mut lcs = vec![0u32; (a.len() + 1) * w];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lcs[i * w + j] = if a[i] == b[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                ops.push((Op::Keep, a[i].as_str()));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                ops.push((Op::Del, a[i].as_str()));
                i += 1;
            } else {
                ops.push((Op::Add, b[j].as_str()));
                j += 1;
            }
        }
        ops.extend(a[i..].iter().map(|l| (Op::Del, l.as_str())));
        ops.extend(b[j..].iter().map(|l| (Op::Add, l.as_str())));
    }

    ops.extend(old[old.len() - suffix..].iter().map(|l| (Op::Keep, l.as_str())));
    ops
}

fn group(ops: &[(Op, &str)], context: usize) -> Vec<DiffHunk> {
    // Which op indices fall within `context` of a change.
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op != Op::Keep)
        .map(|(i, _)| i)
        .collect();
    let mut hunks = Vec::new();
    let mut k = 0;
    while k < changed.len() {
        let start = changed[k].saturating_sub(context);
        let mut end = changed[k];
        // Extend while the next change is close enough to share context.
        while k + 1 < changed.len() && changed[k + 1] <= end + 2 * context + 1 {
            k += 1;
            end = changed[k];
        }
        let end = (end + context + 1).min(ops.len());
        hunks.push(DiffHunk {
            lines: ops[start..end]
                .iter()
                .map(|(op, line)| DiffLine {
                    origin: match op {
                        Op::Keep => " ",
                        Op::Del => "-",
                        Op::Add => "+",
                    }
                    .to_string(),
                    content: line.to_string(),
                })
                .collect(),
        });
        k += 1;
    }
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &[&str]) -> Vec<String> {
        s.iter().map(|l| l.to_string()).collect()
    }

    fn render(hunks: &[DiffHunk]) -> Vec<String> {
        hunks
            .iter()
            .flat_map(|h| h.lines.iter().map(|l| format!("{}{}", l.origin, l.content)))
            .collect()
    }

    #[test]
    fn prose_lines_reads_one_line_per_block() {
        let doc = r#"{"type":"doc","content":[
            {"type":"heading","content":[{"type":"text","text":"Title"}]},
            {"type":"paragraph","content":[{"type":"text","text":"Hello "},{"type":"text","text":"world","marks":[{"type":"bold"}]}]},
            {"type":"bullet_list","content":[{"type":"list_item","content":[{"type":"paragraph","content":[{"type":"text","text":"item"}]}]}]},
            {"type":"paragraph"}
        ]}"#;
        assert_eq!(prose_lines(doc), lines(&["Title", "Hello world", "item"]));
        assert_eq!(prose_lines("# legacy\n\nmarkdown"), lines(&["# legacy", "", "markdown"]));
        assert!(prose_lines("  ").is_empty());
    }

    #[test]
    fn equal_inputs_have_no_hunks() {
        let a = lines(&["one", "two"]);
        assert!(line_hunks(&a, &a).is_empty());
    }

    #[test]
    fn a_changed_line_shows_with_context() {
        let old = lines(&["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        let new = lines(&["a", "b", "c", "d", "E", "f", "g", "h", "i"]);
        assert_eq!(
            render(&line_hunks(&old, &new)),
            lines(&[" b", " c", " d", "-e", "+E", " f", " g", " h"])
        );
    }

    #[test]
    fn distant_changes_are_separate_hunks() {
        let old: Vec<String> = (0..20).map(|i| i.to_string()).collect();
        let mut new = old.clone();
        new[1] = "x".into();
        new[18] = "y".into();
        let hunks = line_hunks(&old, &new);
        assert_eq!(hunks.len(), 2);
    }

    #[test]
    fn insertions_and_deletions_align() {
        let old = lines(&["keep", "gone", "keep2"]);
        let new = lines(&["keep", "keep2", "new"]);
        assert_eq!(
            render(&line_hunks(&old, &new)),
            lines(&[" keep", "-gone", " keep2", "+new"])
        );
    }
}
