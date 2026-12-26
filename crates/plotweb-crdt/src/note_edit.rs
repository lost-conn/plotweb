//! An agent's edit of a note's text (`plotweb-server`'s `note_text`): text added at the
//! end, or one passage replaced where it stands.
//!
//! Both are made on the stored document as the editor makes a keystroke: the document is
//! read into the model, the one block concerned (or the blocks added after the last) is
//! built anew, and the difference is recorded on the same history. A device typing in the
//! note meanwhile merges it like any other change. Nothing else in the note is touched: no
//! block is ever removed, and no other paragraph is rewritten.
//!
//! A passage is matched against the text the way a person reads it, which is what
//! `read_note` hands out: runs of whitespace (line breaks too) count as one space, and HTML
//! entities an old import left in the text count as the characters they stand for. Nothing
//! else is forgiven, and a passage that is not there exactly once changes nothing.

use std::ops::Range;
use std::rc::Rc;

use rinch_editor_collab::CollabSession;
use rinch_editor_core::serialize::DocNode;
use rinch_editor_core::{Fragment, Mark, Node, Schema};

use crate::body::coalesce;

/// One edit of a note's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTextEdit {
    /// Add these blocks (a body as the editor saves one, `DocNode` JSON) at the end.
    Append { blocks: String },
    /// Put `with` in place of the only occurrence of `quote`. One line of plain text; it
    /// takes the formatting of what it replaces. Empty takes the passage out.
    Replace { quote: String, with: String },
}

/// Why an edit was not made. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTextRefusal {
    /// The passage is not in the note.
    NotFound,
    /// The passage is there this many times.
    Ambiguous(usize),
    /// The passage runs from one paragraph (or list item, or heading) into the next.
    AcrossParagraphs,
    /// The passage is all the text there is.
    WholeText,
    /// The note already reads as this edit would make it: most likely it was made before.
    AlreadyThere,
    /// The edit changes nothing, or adds no text.
    Nothing,
    /// The note would hold more than this many characters.
    TooLong(usize),
    /// The document cannot be read, or cannot hold this content.
    Failed(String),
}

/// An edit that was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteTextEdited {
    /// The whole document after it.
    pub bytes: Vec<u8>,
    /// For a replacement: the paragraph it is in, as it reads now.
    pub paragraph: Option<String>,
}

/// Make `edit` on the note stored as `stored` (`None`: no document yet, as a note made
/// without text has none). It may not grow past `max_chars` characters.
pub fn edit_note_text(
    stored: Option<&[u8]>,
    edit: &NoteTextEdit,
    max_chars: usize,
) -> Result<NoteTextEdited, NoteTextRefusal> {
    let failed = |what: &str, e: &dyn std::fmt::Display| NoteTextRefusal::Failed(format!("{what}: {e}"));
    let schema = Rc::new(plotweb_text::schema());
    let blank;
    let stored = match stored {
        Some(bytes) => bytes,
        None => {
            // An empty note, as every other writer of a new body starts one.
            blank = crate::project_body("", crate::BodyKind::Note).map_err(NoteTextRefusal::Failed)?;
            &blank
        }
    };
    let mut session = CollabSession::from_bytes(stored).map_err(|e| failed("the note did not load", &e))?;
    let before = session.projected_doc(&schema).map_err(|e| failed("the note does not read", &e))?;

    let (after, paragraph) = match edit {
        NoteTextEdit::Append { blocks } => (append(&schema, &before, blocks)?, None),
        NoteTextEdit::Replace { quote, with } => {
            let (after, paragraph) = replace(&schema, &before, quote, with)?;
            (after, Some(paragraph))
        }
    };
    let length = |doc: &Node| text_blocks(doc).iter().map(|b| b.reads.len()).sum::<usize>();
    if length(&after) > max_chars.max(length(&before)) {
        return Err(NoteTextRefusal::TooLong(max_chars));
    }

    session.record_local(&schema, &before, &after).map_err(|e| failed("the edit cannot be stored", &e))?;
    let bytes = session.snapshot();
    // What is said to be there is read back before anybody is told so.
    let reads = CollabSession::from_bytes(&bytes)
        .and_then(|s| s.projected_doc(&schema))
        .map_err(|e| failed("the edited note does not read", &e))?;
    let canonical = |n: &Node| n.to_doc().map(|d| coalesce(&d)).map_err(|e| failed("the note did not serialize", &e));
    if canonical(&reads)? != canonical(&after)? {
        return Err(NoteTextRefusal::Failed("the edited note does not read back as written".into()));
    }
    Ok(NoteTextEdited { bytes, paragraph })
}

// ── The note's text, block by block ──────────────────────────────────────────

/// Where a character stands among a block's inline children: the child, and the bytes of
/// its text (an image or a line break is `0..1`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct At {
    child: usize,
    bytes: Range<usize>,
}

/// One character as a reader sees it: a run of whitespace is one space.
#[derive(Debug, Clone)]
struct Reads {
    /// `None`: an image, which no passage can quote.
    ch: Option<char>,
    from: At,
    to: At,
}

/// A block holding text, and the way down to it from the document (child indices).
struct TextBlock {
    path: Vec<usize>,
    node: Node,
    reads: Vec<Reads>,
}

impl TextBlock {
    fn text(&self) -> String {
        self.reads.iter().filter_map(|r| r.ch).collect()
    }
}

fn text_blocks(doc: &Node) -> Vec<TextBlock> {
    fn walk(node: &Node, path: &mut Vec<usize>, out: &mut Vec<TextBlock>) {
        if node.is_textblock() {
            out.push(TextBlock { path: path.clone(), node: node.clone(), reads: reads(node) });
            return;
        }
        for i in 0..node.child_count() {
            path.push(i);
            walk(node.child(i), path, out);
            path.pop();
        }
    }
    let mut out = Vec::new();
    walk(doc, &mut Vec::new(), &mut out);
    out
}

fn reads(block: &Node) -> Vec<Reads> {
    let mut out: Vec<Reads> = Vec::new();
    let mut push = |ch: Option<char>, at: At| {
        let ch = ch.map(|c| if c.is_whitespace() { ' ' } else { c });
        if ch == Some(' ') {
            match out.last_mut() {
                None => return,
                Some(last) if last.ch == Some(' ') => {
                    last.to = at;
                    return;
                }
                Some(_) => {}
            }
        }
        out.push(Reads { ch, from: at.clone(), to: at });
    };
    for child in 0..block.child_count() {
        let node = block.child(child);
        let Some(text) = node.text() else {
            let ch = (node.type_name() == "hard_break").then_some(' ');
            push(ch, At { child, bytes: 0..1 });
            continue;
        };
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            let (ch, len) = entity(&text[at..]).unwrap_or((c, c.len_utf8()));
            push(Some(ch), At { child, bytes: at..at + len });
            at += len;
        }
    }
    if out.last().is_some_and(|r| r.ch == Some(' ')) {
        out.pop();
    }
    out
}

/// The character an HTML entity at the start of `text` stands for, and the entity's length.
fn entity(text: &str) -> Option<(char, usize)> {
    let rest = text.strip_prefix('&')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))?;
    if !rest[end..].starts_with(';') {
        return None;
    }
    let piece = &text[..end + 2];
    let decoded = plotweb_common::markdown::decode_entities(piece);
    let mut chars = decoded.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some((c, piece.len())),
        _ => None,
    }
}

/// What a caller sent, as the text is matched: one space for a run of whitespace, and
/// nothing a note's text cannot hold (control characters, the mark an image is stored as).
fn cleaned(text: &str) -> Vec<char> {
    let kept: String = text
        .chars()
        .filter(|c| c.is_whitespace() || !(c.is_control() || *c == '\u{FFFC}'))
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect()
}

fn starts_at(reads: &[Reads], at: usize, wanted: &[char]) -> bool {
    reads.len() >= at + wanted.len() && wanted.iter().zip(&reads[at..]).all(|(c, r)| r.ch == Some(*c))
}

fn found_in(reads: &[Reads], wanted: &[char]) -> Vec<usize> {
    (0..reads.len()).filter(|at| starts_at(reads, *at, wanted)).collect()
}

// ── Adding at the end ────────────────────────────────────────────────────────

fn append(schema: &Schema, before: &Node, blocks: &str) -> Result<Node, NoteTextRefusal> {
    let failed = |e: String| NoteTextRefusal::Failed(format!("the text to add does not read: {e}"));
    let doc: DocNode = serde_json::from_str(blocks).map_err(|e| failed(e.to_string()))?;
    let added = schema.node_from_doc(&doc).map_err(|e| failed(e.to_string()))?;
    let said = |doc: &Node| -> Vec<String> {
        text_blocks(doc).iter().map(TextBlock::text).filter(|t| !t.trim().is_empty()).collect()
    };
    let (new, held) = (said(&added), said(before));
    if new.is_empty() {
        return Err(NoteTextRefusal::Nothing);
    }
    if held.windows(new.len()).any(|run| run == new) {
        return Err(NoteTextRefusal::AlreadyThere);
    }

    let mut children = before.content().children().to_vec();
    let mut added = added.content().children().to_vec();
    // A note nobody has written in is one empty paragraph: it takes the first of the new
    // text instead of standing blank above it. It stays the same block, so words another
    // device is typing into it right now are kept.
    if let [only] = children.as_slice()
        && only.is_textblock()
        && only.child_count() == 0
        && added.first().is_some_and(|first| first.is_textblock() && first.child_count() > 0)
    {
        children.clear();
    }
    children.append(&mut added);
    Ok(before.copy_with_content(Fragment::from_children(children)))
}

// ── Replacing a passage ──────────────────────────────────────────────────────

fn replace(schema: &Schema, before: &Node, quote: &str, with: &str) -> Result<(Node, String), NoteTextRefusal> {
    let (quote, with) = (cleaned(quote), cleaned(with));
    if quote.is_empty() || quote == with {
        return Err(NoteTextRefusal::Nothing);
    }
    let blocks = text_blocks(before);
    let hits: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .flat_map(|(b, block)| found_in(&block.reads, &quote).into_iter().map(move |at| (b, at)))
        .collect();
    let (b, at) = match hits.as_slice() {
        [one] => *one,
        [] => {
            let quote: String = quote.iter().collect();
            // An image stands between what is before and after it, as in the text itself.
            let read = |b: &TextBlock| b.reads.iter().map(|r| r.ch.unwrap_or('\u{FFFC}')).collect::<String>();
            let joined = blocks.iter().map(read).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
            return Err(if joined.contains(&quote) {
                NoteTextRefusal::AcrossParagraphs
            } else if !with.is_empty() && blocks.iter().any(|b| !found_in(&b.reads, &with).is_empty()) {
                NoteTextRefusal::AlreadyThere
            } else {
                NoteTextRefusal::NotFound
            });
        }
        many => return Err(NoteTextRefusal::Ambiguous(many.len())),
    };
    let block = &blocks[b];
    let (from, to) = (at, at + quote.len());

    // The passage inside its own replacement ("Mira" made "Mira Vale"), and the note
    // already reads so there: asked twice.
    let twice = (0..with.len().saturating_sub(quote.len()) + 1)
        .filter(|skip| with[*skip..].starts_with(&quote))
        .any(|skip| at >= skip && starts_at(&block.reads, at - skip, &with));
    if twice {
        return Err(NoteTextRefusal::AlreadyThere);
    }
    let says = |r: &Reads| r.ch.is_some_and(|c| c != ' ');
    let elsewhere = blocks.iter().enumerate().any(|(i, other)| {
        other.reads.iter().enumerate().any(|(k, r)| says(r) && (i != b || k < from || k >= to))
    });
    if !elsewhere {
        return Err(NoteTextRefusal::WholeText);
    }

    // Only what differs is written: the rest keeps its formatting, and a change another
    // device makes to it.
    let reads = &block.reads;
    let same = |r: &Reads, c: &char| r.ch == Some(*c);
    let head = reads[from..to].iter().zip(&with).take_while(|(r, c)| same(r, c)).count();
    let tail = reads[from + head..to]
        .iter()
        .rev()
        .zip(with[head..].iter().rev())
        .take_while(|(r, c)| same(r, c))
        .count();
    let (mut cut_from, mut cut_to) = (from + head, to - tail);
    let put: String = with[head..with.len() - tail].iter().collect();
    if with.is_empty() {
        // A passage taken out takes one of the spaces around it along.
        let space = |i: usize| reads.get(i).is_some_and(|r| r.ch == Some(' '));
        if space(cut_to) && (cut_from == 0 || space(cut_from - 1)) {
            cut_to += 1;
        } else if cut_to == reads.len() && cut_from > 0 && space(cut_from - 1) {
            cut_from -= 1;
        }
    }

    let marks = marks_for(&block.node, reads, from..to, cut_from..cut_to);
    let children = spliced(schema, &block.node, reads, cut_from..cut_to, &put, marks)
        .map_err(|e| NoteTextRefusal::Failed(format!("the edited paragraph: {e}")))?;
    let changed = block.node.copy_with_content(Fragment::from_children(children));
    let paragraph = self::reads(&changed).iter().filter_map(|r| r.ch).collect();
    Ok((with_block(before, &block.path, changed), paragraph))
}

fn marks_at<'a>(block: &'a Node, read: &Reads) -> &'a [Mark] {
    block.child(read.from.child).marks()
}

/// The marks every character of `range` carries (a line break and an image carry none of
/// their own and are passed over).
fn shared_marks(block: &Node, reads: &[Reads], range: Range<usize>) -> Vec<Mark> {
    let mut texts = reads[range].iter().filter(|r| block.child(r.from.child).is_text());
    let Some(first) = texts.next() else { return Vec::new() };
    let mut shared = marks_at(block, first).to_vec();
    for read in texts {
        let here = marks_at(block, read);
        shared.retain(|m| here.contains(m));
    }
    shared
}

/// The formatting of what is put in place of `cut`: what all of it carried. Where nothing
/// goes and text is only put in, what the characters on both sides carry, or the whole
/// passage does.
fn marks_for(block: &Node, reads: &[Reads], passage: Range<usize>, cut: Range<usize>) -> Vec<Mark> {
    if !cut.is_empty() {
        return shared_marks(block, reads, cut);
    }
    if cut.start > 0 && cut.start < reads.len() {
        let around = shared_marks(block, reads, cut.start - 1..cut.start + 1);
        if !around.is_empty() {
            return around;
        }
    }
    shared_marks(block, reads, passage)
}

/// `block`'s inline children with `cut` taken out and `put` in its place.
fn spliced(
    schema: &Schema,
    block: &Node,
    reads: &[Reads],
    cut: Range<usize>,
    put: &str,
    marks: Vec<Mark>,
) -> Result<Vec<Node>, rinch_editor_core::EditorError> {
    // Where the cut begins and ends, each as (child, byte).
    let start = match reads.get(cut.start) {
        Some(r) => (r.from.child, r.from.bytes.start),
        None => reads.last().map_or((0, 0), |r| (r.to.child, r.to.bytes.end)),
    };
    let end = match cut.is_empty() {
        true => start,
        false => (reads[cut.end - 1].to.child, reads[cut.end - 1].to.bytes.end),
    };
    let mut out = Vec::new();
    let mut put = Some(put).filter(|p| !p.is_empty()).map(|p| schema.text_with_marks(p, marks)).transpose()?;
    for i in 0..block.child_count() {
        let child = block.child(i);
        let len = child.text().map_or(1, str::len);
        // The part of this child before the cut, and the part after it.
        let before = if i < start.0 { len } else if i == start.0 { start.1 } else { 0 };
        let after = if i > end.0 { 0 } else if i == end.0 { end.1 } else { len };
        if before == len && after == len || before == 0 && after == 0 {
            if i >= start.0 {
                out.extend(put.take_if(|_| i > start.0 || before == 0));
            }
            out.push(child.clone());
            out.extend(put.take_if(|_| i == start.0));
            continue;
        }
        let part = |s: &str| schema.text_with_marks(s, child.marks().to_vec());
        if let Some(text) = child.text() {
            if before > 0 {
                out.push(part(&text[..before])?);
            }
            out.extend(put.take_if(|_| i >= start.0));
            if after < len {
                out.push(part(&text[after..])?);
            }
        } else {
            out.extend(put.take_if(|_| i >= start.0));
        }
    }
    out.extend(put);
    Ok(out)
}

/// `doc` with the block at `path` made `block`.
fn with_block(doc: &Node, path: &[usize], block: Node) -> Node {
    let Some((first, rest)) = path.split_first() else { return block };
    let child = with_block(doc.child(*first), rest, block);
    doc.copy_with_content(doc.content().replace_child(*first, child))
}

#[cfg(test)]
mod tests;
