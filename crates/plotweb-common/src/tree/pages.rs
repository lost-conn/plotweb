//! Reader pages: how a manuscript's sections compose into what a reader turns through.
//!
//! [`Tree::sections`](super::Tree::sections) lists a manuscript's included nodes one by
//! one. A reader wants **pages**: a chapter that reads as one piece, its scenes in it, a
//! part on a title page of its own. [`compose`] turns the list into pages and
//! [`openings`] says what stands between the sections of a page (nothing, a scene break
//! or a title). Preview, beta links and every export format are built from these two, so
//! the surfaces cannot drift (`docs/phase-p7-binder.md` §10).
//!
//! # The rules
//!
//! A section's level is [`heading_level`](super::heading_level): its role's place in the
//! level stack, else its depth. Against the **page level** ([`page_level`]):
//!
//! - **At** the page level, a section starts a page ([`PageKind::Text`]).
//! - **Above** it (a part), it gets a **title page** ([`PageKind::Title`]): its title,
//!   then its own text if it has any.
//! - **Below** it (a scene), it **flows** into the page of its nearest ancestor that is
//!   in the list. A scene directly under a part therefore follows the part's title-page
//!   text. With no such ancestor (a scene at the top of the manuscript) it is a text
//!   page of its own.
//! - **Reading order wins.** A page holds consecutive sections only. Where another page
//!   came in between (a scene after a chapter nested beside it, a scene of a part after
//!   the part's chapters), the ancestor's page is over: the section starts a text page,
//!   and what else belongs to that ancestor continues on it.
//! - A chapter nested in a chapter is at the page level, so it starts its own page.
//! - The manuscript root's own body (level 0) is a text page, before everything.
//!
//! So every section is on exactly one page, and the pages' sections, read in order, are
//! the list. A flat manuscript composes to one text page per chapter.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::NodeId;

/// A section as the composition sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowSection {
    pub id: NodeId,
    /// Its ancestors below the manuscript root, nearest first.
    pub ancestors: Vec<NodeId>,
    /// Its level ([`super::heading_level`]); 0 for the manuscript root's own body.
    pub heading: usize,
}

/// What a page is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageKind {
    /// A chapter (or whatever the page level is), with what flows in it.
    #[default]
    Text,
    /// The title page of a level above the page level.
    Title,
}

/// One page, in reading order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub kind: PageKind,
    /// How many title pages it sits under: its place in a grouped contents list.
    pub depth: usize,
    /// The sections on it, as consecutive indices into the composed list, never empty.
    /// The first is the **lead**: the page has its id and its title.
    pub sections: std::ops::Range<usize>,
}

impl Page {
    /// The index of the section the page takes its id and title from.
    pub fn lead(&self) -> usize {
        self.sections.start
    }
}

/// The level that starts a new page when the author has not chosen one, as a 1-based
/// place in `levels`: the one named "Chapter" (any case); else the only one; else, when
/// the deepest is "Scene" or "Beat", the one above it; else the deepest. 1 for an empty
/// stack (levels are then depths, and the top of the manuscript starts pages).
pub fn default_page_level(levels: &[String]) -> usize {
    let is = |name: &str, want: &str| name.trim().eq_ignore_ascii_case(want);
    if let Some(i) = levels.iter().position(|l| is(l, "Chapter")) {
        return i + 1;
    }
    match levels.last() {
        Some(deepest) if levels.len() > 1 && (is(deepest, "Scene") || is(deepest, "Beat")) => {
            levels.len() - 1
        }
        _ => levels.len().max(1),
    }
}

/// The level that starts a new page: the author's choice, as long as the stack still
/// names it, else [`default_page_level`].
pub fn page_level(levels: &[String], chosen: Option<&str>) -> usize {
    chosen
        .and_then(|name| levels.iter().position(|l| l == name))
        .map_or_else(|| default_page_level(levels), |i| i + 1)
}

/// Compose `sections` (in reading order) into pages. See the module docs for the rules.
pub fn compose(sections: &[FlowSection], page_level: usize) -> Vec<Page> {
    let mut pages: Vec<Page> = Vec::new();
    // Where each section went: for an ancestor whose page was cut short by another, the
    // page it continues on.
    let mut page_of: HashMap<&NodeId, usize> = HashMap::new();
    let mut title_leads: HashSet<&NodeId> = HashSet::new();
    for (i, section) in sections.iter().enumerate() {
        let next = pages.len();
        let mut interrupted = None;
        if section.heading > page_level
            && let Some(&page) = section.ancestors.iter().find_map(|a| page_of.get(a))
        {
            if page + 1 == next {
                pages[page].sections.end = i + 1;
                page_of.insert(&section.id, page);
                continue;
            }
            interrupted = Some(page);
        }
        let kind = if section.heading > 0 && section.heading < page_level {
            title_leads.insert(&section.id);
            PageKind::Title
        } else {
            PageKind::Text
        };
        pages.push(Page {
            kind,
            depth: section.ancestors.iter().filter(|a| title_leads.contains(a)).count(),
            sections: i..i + 1,
        });
        page_of.insert(&section.id, next);
        // What was on the interrupted page and holds this section goes on from here.
        if let Some(old) = interrupted {
            for a in &section.ancestors {
                if let Some(page) = page_of.get_mut(a).filter(|p| **p == old) {
                    *page = next;
                }
            }
        }
    }
    pages
}

/// Whether `pages` is one text page per section, none grouped under another: what every
/// flat manuscript composes to, and what readers were served before there were pages.
pub fn is_plain(pages: &[Page]) -> bool {
    pages
        .iter()
        .all(|p| p.kind == PageKind::Text && p.depth == 0 && p.sections.len() == 1)
}

// ── Between the sections of a page ───────────────────────────────────────────

/// What comes before a section's text on its page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Opening {
    /// Nothing from the composition: the page's lead (whose title each surface shows its
    /// own way), or a flowed section that needs no mark.
    #[default]
    Plain,
    /// A scene break.
    Break,
    /// The section's title, at its level.
    Title,
}

/// What a section's stored text is at its ends, as far as a scene break cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextEdges {
    /// There is nothing to read: no text, no picture, no rule.
    pub empty: bool,
    pub starts_with_rule: bool,
    pub ends_with_rule: bool,
}

/// What opens each section of one page, in order, given its title and [`TextEdges`].
///
/// With `show_titles` a flowed section opens with its title. Otherwise (or when its
/// title is blank) it opens with a scene break, if there is text before it on the page
/// and text in it, and neither already has a horizontal rule where they meet. The first
/// section is the page's lead and always [`Opening::Plain`].
pub fn openings<'a>(
    flow: impl IntoIterator<Item = (&'a str, TextEdges)>,
    show_titles: bool,
) -> Vec<Opening> {
    // The text the next section would follow: none at the top of the page or right
    // under a title.
    let mut before: Option<TextEdges> = None;
    let mut out = Vec::new();
    for (title, edges) in flow {
        let opening = if out.is_empty() {
            Opening::Plain
        } else if show_titles && !title.trim().is_empty() {
            before = None;
            Opening::Title
        } else if !edges.empty
            && !edges.starts_with_rule
            && before.is_some_and(|b| !b.ends_with_rule)
        {
            Opening::Break
        } else {
            Opening::Plain
        };
        if !edges.empty {
            before = Some(edges);
        }
        out.push(opening);
    }
    out
}

impl TextEdges {
    /// The edges of stored text: the editor's DocNode JSON, or a legacy Markdown body.
    pub fn of(content: &str) -> TextEdges {
        let trimmed = content.trim();
        if trimmed.starts_with('{')
            && let Ok(doc) = serde_json::from_str::<serde_json::Value>(trimmed)
        {
            return Self::of_doc(&doc);
        }
        Self::of_markdown(trimmed)
    }

    fn of_doc(doc: &serde_json::Value) -> TextEdges {
        let blocks: Vec<&serde_json::Value> = doc["content"]
            .as_array()
            .map(|c| c.iter().filter(|b| !is_blank(b)).collect())
            .unwrap_or_default();
        let is_rule = |b: Option<&&serde_json::Value>| b.is_some_and(|b| b["type"] == "horizontal_rule");
        TextEdges {
            empty: blocks.is_empty(),
            starts_with_rule: is_rule(blocks.first()),
            ends_with_rule: is_rule(blocks.last()),
        }
    }

    fn of_markdown(text: &str) -> TextEdges {
        let mut lines = text.lines().map(str::trim).filter(|l| !is_blank_line(l));
        let first = lines.next();
        let last = lines.next_back().or(first);
        TextEdges {
            empty: first.is_none(),
            starts_with_rule: first.is_some_and(is_rule_line),
            ends_with_rule: last.is_some_and(is_rule_line),
        }
    }
}

/// Whether text has nothing visible in it, once the entities old bodies carry are read.
fn is_blank_text(text: &str) -> bool {
    crate::markdown::decode_entities(text)
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'))
}

/// Whether a DocNode shows nothing. A leaf of a kind this does not know (a picture, an
/// embed, a rule) shows something.
fn is_blank(node: &serde_json::Value) -> bool {
    if let Some(text) = node["text"].as_str() {
        return is_blank_text(text);
    }
    match node["content"].as_array() {
        Some(children) if !children.is_empty() => children.iter().all(is_blank),
        _ => matches!(
            node["type"].as_str().unwrap_or_default(),
            "" | "doc"
                | "text"
                | "paragraph"
                | "heading"
                | "blockquote"
                | "code_block"
                | "bullet_list"
                | "ordered_list"
                | "task_list"
                | "list_item"
                | "task_item"
                | "hard_break"
        ),
    }
}

fn is_blank_line(line: &str) -> bool {
    // An alignment marker, or the markup of an empty paragraph, is not text.
    let aligned = line.starts_with("{align:") && line.ends_with('}');
    aligned || is_blank_text(line) || matches!(line, "<p></p>" | "<br>" | "<br/>" | "<br />" | "<p><br></p>")
}

/// A Markdown thematic break (three or more of one of `-`, `*`, `_`, spaces allowed), or
/// an `<hr>`.
fn is_rule_line(line: &str) -> bool {
    if matches!(line, "<hr>" | "<hr/>" | "<hr />") {
        return true;
    }
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(mark) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let mut n = 1;
    marks.all(|c| {
        n += 1;
        c == mark
    }) && n >= 3
}

#[cfg(test)]
mod tests;
