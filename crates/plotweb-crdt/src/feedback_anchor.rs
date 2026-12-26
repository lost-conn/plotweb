//! A comment's passage in its text's own document: making the anchor, and finding it.
//!
//! An anchor is a sticky position for either end (`rinch_editor_collab`, "Sticky
//! positions"): the start holds on to the passage's first character, the end to its last, so
//! what is typed at either edge stays outside and what is typed between them is inside. What
//! follows from where they are found is [`plotweb_common::feedback_place`]'s to say, states
//! and all.
//!
//! The bytes name items of one document. In a document made anew (another *lineage*: a
//! chapter copied into a draft, one written again after its file was damaged) every writer
//! has an id of its own, drawn at random, so an anchor of the old one names nothing there and
//! is not found: never a wrong place. The server records the document's identity with the
//! anchor all the same, and does not look for one of another.

use plotweb_common::feedback_place::{Ends, FeedbackAnchor, VisibleText};
use rinch_editor_collab::{CollabDoc, StickyAssoc, StickyLocation};
use rinch_editor_core::{Node, Pos};

/// A text's model, as positions count it.
#[derive(Debug, Clone)]
pub struct ModelText {
    pub text: VisibleText,
    /// Where in the document each visible character starts.
    at: Vec<u32>,
}

impl ModelText {
    pub fn of(doc: &Node) -> ModelText {
        let mut raw = String::new();
        let mut at = Vec::new();
        doc.nodes_between(0, doc.content_size(), &mut |node, pos, _| {
            if let Some(run) = node.text() {
                raw.push_str(run);
                at.extend(run.chars().enumerate().filter(|(_, c)| !c.is_whitespace()).map(|(i, _)| (pos + i) as u32));
            } else if !node.is_inline() {
                raw.push('\n');
            } else if node.type_name() == "hard_break" {
                raw.push(' ');
            }
            true
        });
        ModelText { text: VisibleText::of(raw), at }
    }

    /// The document's `start..end`, counted in visible characters. `None` when that is
    /// nothing.
    pub fn range(&self, start: usize, end: usize) -> Option<(Pos, Pos)> {
        if start >= end {
            return None;
        }
        Some((Pos(*self.at.get(start)? as usize), Pos(*self.at.get(end - 1)? as usize + 1)))
    }

    /// The document's place after `n` visible characters: at the end of what they are in, or
    /// (one that `leads`) at the head of what comes next.
    pub fn spot(&self, n: usize, leads: bool) -> Option<Pos> {
        if let Some(next) = self.at.get(n).filter(|_| leads) {
            return Some(Pos(*next as usize));
        }
        match n.min(self.at.len()).checked_sub(1) {
            Some(last) => Some(Pos(self.at[last] as usize + 1)),
            None => self.at.first().map(|at| Pos(*at as usize)),
        }
    }

    /// The visible characters before `pos`.
    pub fn before(&self, pos: Pos) -> usize {
        self.at.partition_point(|at| (*at as usize) < pos.0)
    }

    /// Whether `pos`, after `n` visible characters, is in the block of the next one and not in
    /// that of the last.
    fn leads(&self, n: usize, pos: Pos) -> bool {
        let Some((next, _)) = self.text.bytes(n, n + 1) else { return false };
        let gap = &self.text.raw()[self.text.byte_at(n, false)..next];
        // What is left of the gap in the next one's block is a character a place.
        gap.rsplit_once('\n').is_some_and(|(_, own)| pos.0 + own.chars().count() >= self.at[n] as usize)
    }

    /// Where a passage's ends were found: start, end, and what stood next to each. `None`:
    /// one of the first two is unknown to this document.
    fn ends(&self, found: &[Option<StickyLocation>]) -> Option<Ends> {
        let [start, end, outer_start, outer_end] = found else { return None };
        let (start, end) = (start.as_ref()?, end.as_ref()?);
        let (from, to) = (self.before(start.pos), self.before(end.pos));
        // One that is not found, or whose paragraph is gone, adds nothing.
        let outer = |at: &Option<StickyLocation>, near: &StickyLocation, or: usize| {
            at.as_ref().filter(|at| !at.displaced && at.path == near.path).map_or(or, |at| self.before(at.pos))
        };
        Some(match (start.displaced, end.displaced) {
            (false, false) => Ends::Held {
                start: from,
                end: to.max(from),
                outer: (outer(outer_start, start, from), outer(outer_end, end, to)),
                leads: self.leads(from, start.pos),
            },
            (true, false) => Ends::Displaced { near: to },
            (_, true) => Ends::Displaced { near: from },
        })
    }
}

/// A stored body, open for making and finding anchors.
pub struct AnchoredBody {
    crdt: CollabDoc,
    doc: Node,
    pub model: ModelText,
}

impl AnchoredBody {
    pub fn load(stored: &[u8]) -> Result<AnchoredBody, String> {
        let crdt = CollabDoc::load(stored).map_err(|e| format!("stored document did not load: {e}"))?;
        let doc = crdt
            .to_doc(&plotweb_text::schema())
            .map_err(|e| format!("could not materialize the stored document: {e}"))?;
        let model = ModelText::of(&doc);
        Ok(AnchoredBody { crdt, doc, model })
    }

    /// An anchor on `start..end`, counted in visible characters.
    pub fn anchor(&self, start: usize, end: usize) -> Option<FeedbackAnchor> {
        let (from, to) = self.model.range(start, end)?;
        let sticky = |at, assoc| Some(hex(&self.crdt.sticky_index_with(&self.doc, at, assoc)?));
        Some(FeedbackAnchor {
            start: sticky(from, StickyAssoc::After)?,
            end: sticky(to, StickyAssoc::Before)?,
            outer_start: sticky(from, StickyAssoc::Before)?,
            outer_end: sticky(to, StickyAssoc::After)?,
            beside: self.model.text.neighbours(start, end),
        })
    }

    /// Where the ends of each of `anchors` are now ([`ModelText::ends`]).
    pub fn ends(&self, anchors: &[&FeedbackAnchor]) -> Vec<Option<Ends>> {
        find(&self.model, anchors, |bytes| self.crdt.locate_sticky_many(&self.doc, bytes))
    }
}

/// Where the ends of each of `anchors` are, `locate` finding sticky positions in the document
/// `model` is of: all of them in one walk of it.
pub fn find(
    model: &ModelText,
    anchors: &[&FeedbackAnchor],
    locate: impl FnOnce(&[&[u8]]) -> Vec<Option<StickyLocation>>,
) -> Vec<Option<Ends>> {
    // One that does not read is found nowhere, as no bytes are.
    let bytes: Vec<Vec<u8>> =
        anchors.iter().flat_map(|a| [&a.start, &a.end, &a.outer_start, &a.outer_end]).map(|end| unhex(end).unwrap_or_default()).collect();
    let bytes: Vec<&[u8]> = bytes.iter().map(Vec::as_slice).collect();
    let found = locate(&bytes);
    (0..anchors.len()).map(|i| model.ends(found.get(4 * i..4 * i + 4)?)).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    let digits = digits.filter(|d| d.len() % 2 == 0)?;
    Some(digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect())
}

/// Stored content (a `DocNode`'s JSON) as positions count it. `None` for what was kept
/// before that shape: no position in it means anything here.
pub fn text_of(content: &str) -> Option<VisibleText> {
    let doc = serde_json::from_str(content).ok()?;
    let node = plotweb_text::schema().node_from_doc(&doc).ok()?;
    Some(ModelText::of(&node).text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    use plotweb_common::feedback_place::{settle, visible, Settled};
    use rinch_editor_collab::CollabSession;
    use rinch_editor_core::serialize::slice_from_html;
    use rinch_editor_core::{EditorState, Schema, Selection, Transaction};

    /// A chapter being written: an editor on its document, and what is stored of it.
    struct Chapter {
        schema: Rc<Schema>,
        state: EditorState,
        session: CollabSession,
        /// A comment on it: its quote and anchor.
        left: Option<(String, FeedbackAnchor)>,
    }

    impl Chapter {
        fn of(html: &str) -> Chapter {
            let schema = Rc::new(plotweb_text::schema());
            let doc = schema.branch("doc", slice_from_html(&schema, html).unwrap().content).unwrap();
            let state = EditorState::create(schema.clone(), doc, rinch_editor_core::default_plugins());
            let session = CollabSession::new(&state).unwrap();
            Chapter { schema, state, session, left: None }
        }

        fn stored(&self) -> AnchoredBody {
            AnchoredBody::load(&self.session.snapshot()).unwrap()
        }

        /// A comment on the `n`th `quote`.
        fn commented(mut self, quote: &str, n: usize) -> Chapter {
            let body = self.stored();
            let run = visible(quote);
            let text = body.model.text.visible(0, usize::MAX);
            let at = text.match_indices(&run).nth(n).map(|(i, _)| text[..i].chars().count()).unwrap();
            let anchor = body.anchor(at, at + run.chars().count()).unwrap();
            self.left = Some((quote.to_string(), anchor));
            self
        }

        /// Where in the document `n`th `of` is.
        fn at(&self, of: &str, n: usize) -> (usize, usize) {
            let model = ModelText::of(&self.state.doc);
            let raw = model.text.raw();
            let byte = raw.match_indices(of).nth(n).map(|(i, _)| i).unwrap_or_else(|| panic!("{of} in {raw}"));
            let (from, to) = model.range(model.text.before(byte), model.text.before(byte + of.len())).unwrap();
            (from.0, to.0)
        }

        fn apply(&mut self, tr: Transaction) {
            let next = self.state.apply(tr);
            self.session.record_local(&self.schema, &self.state.doc, &next.doc).unwrap();
            self.state = next;
        }

        /// Select the `n`th `of` and type `with` over it.
        fn replace(mut self, of: &str, n: usize, with: &str) -> Chapter {
            let (from, to) = self.at(of, n);
            let mut tr = self.state.tr();
            tr.set_selection(Selection::text(Pos(from), Pos(to)));
            if with.is_empty() {
                tr.delete(from, to).unwrap();
            } else {
                tr.insert_text(with).unwrap();
            }
            self.apply(tr);
            self
        }

        fn run(mut self, at: usize, command: &str) -> Chapter {
            let mut tr = self.state.tr();
            tr.set_selection(Selection::cursor(Pos(at)));
            self.state = self.state.apply(tr);
            let next = self.state.run(command).unwrap_or_else(|| panic!("{command} does nothing"));
            self.session.record_local(&self.schema, &self.state.doc, &next.doc).unwrap();
            self.state = next;
            self
        }

        fn put(self, html: &str) -> Chapter {
            let schema = self.schema.clone();
            let doc = schema.branch("doc", slice_from_html(&schema, html).unwrap().content).unwrap();
            let mut next = self;
            next.session.record_local(&schema, &next.state.doc, &doc).unwrap();
            next.state = EditorState::create(schema, doc, rinch_editor_core::default_plugins());
            next
        }

        /// What the comment marks: the words (or `|` in what is round the spot), and
        /// whether they changed.
        fn marks(&self) -> (String, bool) {
            let body = self.stored();
            assert_eq!(body.model.text, ModelText::of(&self.state.doc).text, "stored as it is shown");
            let (quote, anchor) = self.left.as_ref().unwrap();
            let ends = body.ends(&[anchor])[0].expect("known here");
            let text = &body.model.text;
            let Settled { start, end, changed, leads } = settle(text, quote, &anchor.beside, ends);
            let marked = match text.bytes(start, end) {
                Some((from, to)) => text.raw()[from..to].split_whitespace().collect::<Vec<_>>().join(" "),
                None => {
                    let raw = text.raw()[..text.byte_at(start, leads)].rsplit('\n').next().unwrap();
                    format!("{}|{}", raw.chars().skip(raw.chars().count().saturating_sub(5)).collect::<String>().trim(), text.visible(start, start + 4))
                }
            };
            (marked, changed)
        }
    }

    const TEXT: &str = "<p>The bell rang. The bell rang. The bell rang.</p><p>On the silver lake at dawn she heard it all the way from the harbour.</p><p>Nobody else did.</p>";

    #[test]
    fn a_change_elsewhere_moves_the_mark_with_its_words() {
        let c = Chapter::of(TEXT).commented("bell", 1);
        assert_eq!(c.marks(), ("bell".into(), false));
        let c = c.replace("The", 0, "Then the").replace("Nobody", 0, "No one");
        assert_eq!(c.marks(), ("bell".into(), false));
        // The second one, still: with it gone there is nothing to mark but its spot.
        let c = c.replace("bell", 1, "");
        assert_eq!(c.marks(), (". The|rang".into(), true));
        let ModelText { text, .. } = ModelText::of(&c.state.doc);
        assert!(text.raw().contains("Then the bell rang. The  rang. The bell"), "{}", text.raw());
    }

    #[test]
    fn a_reworded_passage_is_what_is_left_and_the_new_words() {
        let left = || Chapter::of(TEXT).commented("silver lake at dawn", 0);
        for (of, with, marks) in [
            ("lake", "sea", "silver sea at dawn"),
            ("silver", "golden", "golden lake at dawn"),
            ("dawn", "dusk or so", "silver lake at dusk or so"),
            ("silver lake at dawn", "road home", "road home"),
            ("at dawn", "", "silver lake"),
        ] {
            assert_eq!(left().replace(of, 0, with).marks(), (marks.into(), true), "{of} -> {with}");
        }
        // What is typed next to it is not it.
        assert_eq!(left().replace("the silver", 0, "the old silver").marks(), ("silver lake at dawn".into(), false));
        assert_eq!(left().replace("dawn she", 0, "dawn and dusk she").marks(), ("silver lake at dawn".into(), false));
        // With what stood beside it: a little more is marked, and never all that was written.
        assert_eq!(left().replace("the silver", 0, "a golden").marks(), ("a golden lake at dawn".into(), true));
        let long = "In the year of the great flood, when nobody had yet come down to the golden";
        assert_eq!(left().replace("On the silver", 0, long).marks(), ("lake at dawn".into(), true));
        let (marked, changed) = left().replace("the silver lake at dawn she", 0, long).marks();
        assert!(marked.contains('|') && changed, "{marked}");
        // At the very start and end of a paragraph, where nothing stands next to it.
        let c = Chapter::of(TEXT).commented("Nobody else did.", 0);
        assert_eq!(c.replace("Nobody", 0, "Someone").marks(), ("Someone else did.".into(), true));
        let c = Chapter::of(TEXT).commented("Nobody else did.", 0);
        assert_eq!(c.replace("did.", 0, "heard.").marks(), ("Nobody else heard.".into(), true));
    }

    #[test]
    fn a_deleted_passage_is_the_spot_it_was_at_and_comes_back_by_its_words() {
        let c = Chapter::of(TEXT).commented("silver lake", 0).replace("silver lake ", 0, "");
        assert_eq!(c.marks(), ("n the|atda".into(), true));
        // At either end of its paragraph, it is not in the next one.
        let of = |quote: &str| Chapter::of(TEXT).commented(quote, 0).replace(quote, 0, "").marks();
        assert_eq!(of("On the silver lake"), ("|atda".into(), true));
        assert_eq!(of("from the harbour."), ("e way|Nobo".into(), true));
        assert_eq!(of("The bell"), ("|rang".into(), true));
        // Written again (what a restore from the history does): new characters.
        let c = c.replace("at dawn", 0, "silver lake at dawn");
        assert_eq!(c.marks(), ("silver lake".into(), false));
    }

    #[test]
    fn a_paragraph_joined_split_listed_or_moved_is_found_by_its_words() {
        let left = || Chapter::of(TEXT).commented("silver lake", 0);
        let same = ("silver lake".to_string(), false);
        let c = left();
        let (at, _) = c.at("On the", 0);
        assert_eq!(c.run(at, "deleteCharBackward").marks(), same);
        let c = left();
        let (at, _) = c.at("lake", 0);
        // Split in the middle of the passage, then well before and after it.
        assert_eq!(c.run(at, "splitBlock").marks(), same);
        let c = left();
        let (at, _) = c.at("On", 0);
        assert_eq!(c.run(at + 2, "splitBlock").marks(), same);
        let c = left();
        let (at, _) = c.at("harbour", 0);
        assert_eq!(c.run(at, "splitBlock").marks(), same);
        let c = left();
        let (at, _) = c.at("On the", 0);
        assert_eq!(c.run(at, "toggleBulletList").marks(), same);
        // Cut and pasted between two others.
        let cut = "<p>The bell rang. The bell rang. The bell rang.</p><p>Nobody else did.</p>";
        let c = left().put(cut).put(&format!("<p>On the silver lake at dawn she heard it all the way from the harbour.</p>{cut}"));
        assert_eq!(c.marks(), same);
        // Deleted, and never guessed at.
        let c = left().put(&cut.replace("did", "saw the silver lake"));
        let (marked, changed) = c.marks();
        assert!(marked.contains('|') && changed, "{marked}");
    }

    #[test]
    fn a_passage_over_two_paragraphs_is_one() {
        let c = Chapter::of(TEXT).commented("the harbour. Nobody else", 0);
        assert_eq!(c.marks(), ("the harbour. Nobody else".into(), false));
        let c = c.replace("harbour", 0, "sea");
        assert_eq!(c.marks(), ("the sea. Nobody else".into(), true));
    }

    #[test]
    fn an_anchor_of_another_document_is_found_nowhere() {
        let a = Chapter::of(TEXT).commented("silver lake", 0);
        let b = Chapter::of(TEXT);
        let anchor = &a.left.as_ref().unwrap().1;
        assert_eq!(b.stored().ends(&[anchor]), [None]);
        let nonsense = FeedbackAnchor { start: "zz".into(), end: "0".into(), ..anchor.clone() };
        assert_eq!(a.stored().ends(&[&nonsense, anchor]).iter().map(Option::is_some).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn stored_content_reads_as_its_document_does() {
        let html = "<h2>One</h2><ul><li><p>two <strong>three</strong></p></li></ul><p>\u{201c}\u{1f30a}\u{201d}<br>four</p>";
        let c = Chapter::of(html);
        let content = crate::materialize_body(&c.session.snapshot()).unwrap();
        assert_eq!(text_of(&content).unwrap(), c.stored().model.text);
        assert_eq!(text_of("# Markdown"), None);
        let model = c.stored().model;
        assert_eq!(model.spot(0, false), model.range(0, 1).map(|(from, _)| from));
        assert_eq!(model.spot(3, false), model.range(0, 3).map(|(_, to)| to));
        assert_eq!(model.range(2, 2), None);
    }
}
