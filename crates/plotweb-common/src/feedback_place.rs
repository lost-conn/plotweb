//! Where in a text a comment stands: the rules, with nothing of a browser, an editor or a
//! server in them.
//!
//! A comment is about a passage. It keeps the words that were selected (its *quote*), and,
//! since positions are kept, an **anchor**: a sticky position in the text's own document for
//! either end (`plotweb_crdt::feedback_anchor`), which moves with the characters it holds on
//! to. This module says what follows from where the two ends are found.
//!
//! # Positions
//!
//! A browser counts UTF-16 units, the document characters and block tokens, the server
//! bytes, and each breaks lines and joins paragraphs its own way. So a position that goes
//! from one to another counts **visible characters** ([`VisibleText`]): the characters of
//! the text that are no whitespace, in reading order. All of them count those alike. A
//! position is worth nothing in any other text than the one it was counted in, so it always
//! goes with that text's [`VisibleText::fingerprint`] ([`TextSpot`]), and whoever is given
//! one compares before using it.
//!
//! # States
//!
//! | state | how it is known | what is shown |
//! |---|---|---|
//! | anchored | both ends held, the quote between them | the words marked |
//! | reworded | both ends held, other words between them or in their place | those marked, "changed" |
//! | emptied | both ends held, nothing between them, nor in their place (or what stood beside them is gone too) | the spot marked, "changed" |
//! | displaced | an end's paragraph is gone (joined, made a list, cut) | the spot its paragraph stood at, "changed" |
//! | moved | emptied or displaced (or reworded, over the same place), and the quote is plainly to be read ([`settle`]) | the words marked there |
//! | no anchor | none was made: an old comment, or one that did not clearly match | what a search for the quote finds; else "changed", and no place |
//! | other lineage | the document was made anew since, or an end is unknown here | as no anchor |
//! | pinned | the reader's copy never changes: its own [`TextSpot`] | the words marked |
//! | unreadable | the stored text cannot be read | the comment is listed, nothing is said of its place |
//!
//! A stale anchor never marks a wrong place: every state but the first two needs either the
//! quote itself or nothing but a spot.

use serde::{Deserialize, Serialize};

/// Beside a comment whose words are not all where they were, on the reader's side and the
/// author's.
pub const CHANGED: &str = "This passage has changed.";

/// How many visible characters either side of a passage are kept with its anchor.
pub const NEIGHBOURS: usize = 24;
/// How many of those a place has to have to be told by them.
const TELLING: usize = 8;
/// A quote this long says by itself which passage it is, where it is read once.
const DISTINCT: usize = 16;

/// A text as positions count it.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleText {
    raw: String,
    /// Where in `raw` each visible character starts.
    at: Vec<u32>,
    fingerprint: String,
}

impl VisibleText {
    /// `raw`: the text with anything between its blocks that is whitespace.
    pub fn of(raw: String) -> VisibleText {
        // FNV-1a, 64 bits: to tell texts apart, not against anybody.
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut at = Vec::with_capacity(raw.len());
        for (i, c) in raw.char_indices().filter(|(_, c)| !c.is_whitespace()) {
            at.push(i as u32);
            for byte in &raw.as_bytes()[i..i + c.len_utf8()] {
                hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        VisibleText { raw, at, fingerprint: format!("{hash:016x}") }
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// How many visible characters it has.
    pub fn len(&self) -> usize {
        self.at.len()
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }

    /// The visible characters `start..end`, run together.
    pub fn visible(&self, start: usize, end: usize) -> String {
        let end = end.min(self.len());
        (start.min(end)..end).filter_map(|i| self.raw[self.at[i] as usize..].chars().next()).collect()
    }

    /// The bytes of [`Self::raw`] from the first to the last of `start..end`. `None` when
    /// there are none.
    pub fn bytes(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        if start >= end || end > self.len() {
            return None;
        }
        let last = self.at[end - 1] as usize;
        Some((self.at[start] as usize, last + self.raw[last..].chars().next()?.len_utf8()))
    }

    /// The byte a spot after `n` visible characters is at: right after the last of them, or
    /// (one that `leads`) right before what comes next.
    pub fn byte_at(&self, n: usize, leads: bool) -> usize {
        let n = n.min(self.len());
        if let Some(next) = self.at.get(n).filter(|_| leads) {
            return *next as usize;
        }
        self.bytes(n.saturating_sub(1), n).map_or(self.at.first().map_or(0, |at| *at as usize), |(_, end)| end)
    }

    /// How many visible characters start before `byte`.
    pub fn before(&self, byte: usize) -> usize {
        self.at.partition_point(|at| (*at as usize) < byte)
    }

    /// Which text this is, as positions see it: the same characters, whatever is between
    /// them.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Every place that reads `quote` (which is [`visible`]).
    fn occurrences(&self, quote: &str) -> Vec<usize> {
        let Some(first) = quote.chars().next() else { return Vec::new() };
        let run = visible(&self.raw);
        let mut found = Vec::new();
        let (mut from, mut counted, mut upto) = (0, 0, 0);
        while let Some(at) = run[from..].find(quote).map(|i| from + i) {
            counted += run[upto..at].chars().count();
            upto = at;
            found.push(counted);
            from = at + first.len_utf8();
        }
        found
    }

    /// The one place that reads `quote`. `None` when there is none, or more than one.
    pub fn only(&self, quote: &str) -> Option<(usize, usize)> {
        let quote = visible(quote);
        match self.occurrences(&quote)[..] {
            [at] => Some((at, at + quote.chars().count())),
            _ => None,
        }
    }

    fn reads(&self, start: usize, end: usize, quote: &str) -> bool {
        self.visible(start, end) == quote
    }

    /// What stands either side of `start..end`.
    pub fn neighbours(&self, start: usize, end: usize) -> Neighbours {
        Neighbours {
            before: self.visible(start.saturating_sub(NEIGHBOURS), start),
            after: self.visible(end, end + NEIGHBOURS),
            alone: self.only(&self.visible(start, end)).is_some(),
        }
    }
}

/// How many characters `a` and `b` begin with that are the same.
fn run(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).count()
}

/// `text` without its whitespace.
pub fn visible(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A passage, or (with nothing between `start` and `end`) a spot, in one text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextSpot {
    /// Visible characters before it.
    pub start: usize,
    /// Visible characters up to its end.
    pub end: usize,
    /// The [`VisibleText::fingerprint`] of the text these were counted in.
    pub within: String,
}

impl TextSpot {
    /// Whether this is a passage of `text` that reads `quote`.
    pub fn holds(&self, text: &VisibleText, quote: &str) -> bool {
        self.start < self.end && self.within == text.fingerprint() && text.reads(self.start, self.end, &visible(quote))
    }
}

/// Where a comment's passage is in the text it is sent with (never sent to an author, whose
/// editor finds it by its [`FeedbackAnchor`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackPlace {
    #[serde(flatten)]
    pub spot: TextSpot,
    /// These are not the words that were selected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// As [`Settled::leads`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leads: bool,
}

/// The [`NEIGHBOURS`] of a passage when it was anchored.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Neighbours {
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
    /// No other place of the text read as the passage did.
    #[serde(default)]
    pub alone: bool,
}

impl Neighbours {
    /// Whether `start..end` of `text` stands where these were: right after what was before
    /// it, or right before what was after it.
    fn stand_by(&self, text: &VisibleText, start: usize, end: usize) -> bool {
        let there = text.neighbours(start, end);
        run(self.before.chars().rev(), there.before.chars().rev()) >= TELLING
            || run(self.after.chars(), there.after.chars()) >= TELLING
    }

    /// Whether these stand together at `spot`, and nothing between them.
    fn closed_over(&self, text: &VisibleText, spot: usize) -> bool {
        let there = text.neighbours(spot, spot);
        run(self.before.chars().rev(), there.before.chars().rev()) >= TELLING.min(self.before.chars().count())
            && run(self.after.chars(), there.after.chars()) >= TELLING.min(self.after.chars().count())
    }
}

/// The two ends of a passage in its document, for the author's editor to find.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackAnchor {
    /// Sticky positions (hex; `plotweb_crdt::feedback_anchor`) on the first and the last
    /// character of the passage.
    pub start: String,
    pub end: String,
    /// And on what stands next to either, outside it: words that take the place of its
    /// first or last ones are between these, and not between the other two.
    pub outer_start: String,
    pub outer_end: String,
    #[serde(flatten)]
    pub beside: Neighbours,
}

/// Where the ends of an anchored passage are found, in visible characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// Each at its character, or where that was in a paragraph that is still there;
    /// `outer`, the same of what stood next to them. `leads`: the start is at the head of its
    /// paragraph, which a count alone takes for the end of the one before.
    Held { start: usize, end: usize, outer: (usize, usize), leads: bool },
    /// The paragraph of one is gone; it stood about here.
    Displaced { near: usize },
}

/// Where a passage is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settled {
    pub start: usize,
    /// `start`: a spot, with nothing of the passage left.
    pub end: usize,
    /// These are not the words that were selected.
    pub changed: bool,
    /// A spot at the head of the paragraph that comes next, not at the end of the one before.
    pub leads: bool,
}

/// Where the passage that read `quote` between `beside` is in `text`, its ends found at
/// `ends`.
///
/// The words are looked for elsewhere only once they are not between the ends, and never
/// guessed at: the one place that reads them has to be told by what stands beside it, or by
/// a quote long enough to be no other passage, which no other was before. The word "the",
/// deleted, is not the next one, nor is a verse its repetition.
pub fn settle(text: &VisibleText, quote: &str, beside: &Neighbours, ends: Ends) -> Settled {
    let quote = visible(quote);
    // Taken out from between its neighbours, it is not what is beside others like them.
    let taken_out = matches!(ends, Ends::Held { start, end, .. } if start == end && beside.closed_over(text, start));
    let moved = || {
        let len = quote.chars().count();
        let found = text.occurrences(&quote);
        let mut told = found.iter().copied().filter(|at| !taken_out && beside.stand_by(text, *at, at + len));
        let at = match (told.next(), told.next()) {
            (Some(at), None) => Some(at),
            (None, _) if found.len() == 1 && len >= DISTINCT && beside.alone => Some(found[0]),
            _ => None,
        };
        at.map(|start| Settled { start, end: start + len, changed: false, leads: false })
    };
    let (start, end, outer, leads) = match ends {
        Ends::Held { start, end, outer, leads } => (start, end, outer, leads),
        Ends::Displaced { near } => {
            return moved().unwrap_or(Settled { start: near, end: near, changed: true, leads: false });
        }
    };
    if start < end && text.reads(start, end, &quote) {
        return Settled { start, end, changed: false, leads: false };
    }
    // An end whose character is gone stands behind what was written in its place.
    let is = |at: usize, c: Option<char>| c.is_some() && text.visible(at, at + 1).chars().next() == c;
    // Whether what stood next to it still does: else what is between may be anything, a whole
    // page written anew.
    let kept = (
        beside.before.is_empty() || outer.0.checked_sub(1).is_some_and(|at| is(at, beside.before.chars().next_back())),
        beside.after.is_empty() || is(outer.1, beside.after.chars().next()),
    );
    let mut from = if start < end && is(start, quote.chars().next()) { start } else { outer.0.min(start) };
    let mut to = if start < end && is(end - 1, quote.chars().next_back()) { end } else { outer.1.max(end) };
    if start == end && kept != (true, true) {
        (from, to) = (start, end);
    }
    // Then only what is left of the words.
    let far = |from: usize, to: usize| to - from > quote.chars().count() + NEIGHBOURS;
    if !kept.0 && far(from, to) {
        from = to - run(quote.chars().rev(), text.visible(from, to).chars().rev());
    }
    if !kept.1 && far(from, to) {
        to = from + run(quote.chars(), text.visible(from, to).chars());
    }
    match moved() {
        // Splitting a paragraph takes one half of it to another, out of the ends' reach.
        Some(m) if start == end || (m.start < to && from < m.end) => m,
        _ => Settled { start: from, end: to, changed: true, leads: leads && from == to && from == start },
    }
}

/// Where a comment being made is in the document's text as it is now: the spot it was
/// selected at if that was this very text, else the one place that reads its quote.
/// `None`: it does not clearly match, and gets no anchor.
pub fn clear_match(text: &VisibleText, quote: &str, spot: Option<&TextSpot>) -> Option<(usize, usize)> {
    match spot {
        Some(spot) if spot.holds(text, quote) => Some((spot.start, spot.end)),
        _ => text.only(quote),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(raw: &str) -> VisibleText {
        VisibleText::of(raw.to_string())
    }

    /// The place of the `n`th `quote` of `raw`.
    fn nth(raw: &str, quote: &str, n: usize) -> (usize, usize) {
        let at = text(raw).occurrences(&visible(quote))[n];
        (at, at + visible(quote).chars().count())
    }

    fn settled(before: &str, quote: &str, n: usize, after: &str, ends: impl Fn(&VisibleText) -> Ends) -> (String, bool) {
        let (start, end) = nth(before, quote, n);
        let beside = text(before).neighbours(start, end);
        let after = text(after);
        let s = settle(&after, quote, &beside, ends(&after));
        (after.visible(s.start, s.end), s.changed)
    }

    fn held(t: &VisibleText, quote: &str) -> Ends {
        let (start, end) = t.only(quote).unwrap();
        Ends::Held { start, end, outer: (start, end), leads: false }
    }

    #[test]
    fn positions_count_what_can_be_seen() {
        let a = text("\u{201c}\u{c9}t\u{e9},\u{201d}  she\n\nsaid. \u{1f30a}");
        let b = text(" \u{201c}\u{c9}t\u{e9},\u{201d}\u{a0}she said.\u{1f30a}\n");
        assert_eq!((a.len(), a.fingerprint()), (b.len(), b.fingerprint()));
        assert_eq!(a.visible(6, 9), "she");
        assert_eq!(a.bytes(6, 9).map(|(s, e)| &a.raw()[s..e]), Some("she"));
        assert_eq!(a.bytes(0, 1).map(|(s, e)| &a.raw()[s..e]), Some("\u{201c}"));
        assert_eq!((a.bytes(3, 3), a.bytes(3, 99)), (None, None));
        assert_eq!([0, 9, 99].map(|n| &a.raw()[..a.byte_at(n, false)]), ["", "\u{201c}\u{c9}t\u{e9},\u{201d}  she", a.raw()]);
        assert_eq!([9, 99].map(|n| &a.raw()[..a.byte_at(n, true)]), ["\u{201c}\u{c9}t\u{e9},\u{201d}  she\n\n", a.raw()]);
        assert_eq!(a.before(a.raw().find("said").unwrap()), 9);
        assert_eq!(a.before(0), 0);
        assert_ne!(a.fingerprint(), text("another").fingerprint());
        assert_eq!(text(" \n").len(), 0);
    }

    #[test]
    fn a_new_comment_is_where_it_was_selected_or_nowhere_unclear() {
        let t = text("Yes. No. Yes. Maybe.");
        let spot = |start, end, of: &str| TextSpot { start, end, within: text(of).fingerprint().to_string() };
        let raw = "Yes. No. Yes. Maybe.";
        assert_eq!(clear_match(&t, "Yes.", Some(&spot(7, 11, raw))), Some((7, 11)));
        // The page was of an older text: the same count is another place.
        assert_eq!(clear_match(&t, "Yes.", Some(&spot(7, 11, "So. Yes. No. Yes. Maybe."))), None);
        // Not what stands there.
        assert_eq!(clear_match(&t, "Yes.", Some(&spot(6, 10, raw))), None);
        assert_eq!(clear_match(&t, "Yes.", Some(&spot(9, 99, raw))), None);
        assert_eq!(clear_match(&t, "Yes.", None), None);
        // One place only, whatever was said.
        assert_eq!(clear_match(&t, "May be", Some(&spot(0, 5, "x"))), Some((11, 16)));
        assert_eq!(clear_match(&t, "Never", None), None);
        assert_eq!(clear_match(&t, "  ", None), None);
    }

    #[test]
    fn anchored_the_words_between_the_ends_are_it() {
        let before = "The bell. The bell. The bell.";
        let got = settled(before, "bell", 1, "Oh. The bell. The bell. The bell.", |t| {
            let at = t.occurrences("bell")[1];
            Ends::Held { start: at, end: at + 4, outer: (at, at + 4), leads: false }
        });
        assert_eq!(got, ("bell".into(), false));
    }

    #[test]
    fn reworded_what_is_left_and_the_new_words_are_it() {
        let got = settled("On the silver lake at dawn", "silver lake", 0, "On the silver, silent lake at dawn", |t| held(t, "silver, silent lake"));
        assert_eq!(got, ("silver,silentlake".into(), true));
        // The first word replaced, then the last, then all of it: the new ones are outside
        // the ends, and inside what stood next to them.
        let before = "On the silver lake at dawn";
        let ends = |start, end, outer| move |_: &VisibleText| Ends::Held { start, end, outer, leads: false };
        assert_eq!(settled(before, "silver lake", 0, "On the golden lake at dawn", ends(11, 15, (5, 15))), ("goldenlake".into(), true));
        assert_eq!(settled(before, "silver lake", 0, "On the silver sea at dawn", ends(5, 11, (5, 14))), ("silversea".into(), true));
        assert_eq!(settled(before, "silver lake", 0, "On the old road at dawn", ends(12, 12, (5, 12))), ("oldroad".into(), true));
        // All that was before it deleted along with its first word.
        assert_eq!(settled(before, "silver lake", 0, "lake at dawn", ends(0, 4, (0, 4))), ("lake".into(), true));
        // What was typed right before it is no part of it while its first word stands.
        assert_eq!(settled(before, "silver lake", 0, "On the old silver sea at dawn", ends(8, 14, (5, 17))), ("silversea".into(), true));
    }

    #[test]
    fn emptied_it_is_a_spot_and_no_other_word_like_it() {
        let got = settled("On the silver lake and the road", "the", 0, "On silver lake and the road", |_| Ends::Held { start: 2, end: 2, outer: (2, 2), leads: false });
        assert_eq!(got, (String::new(), true));
        // Brought back, in another place of the document: it is told by what is beside it.
        let got = settled("On the silver lake and the road", "the", 0, "On the silver lake and the road", |_| Ends::Held { start: 2, end: 2, outer: (2, 2), leads: false });
        assert_eq!(got, ("the".into(), false));
    }

    #[test]
    fn displaced_the_words_are_looked_for_and_never_guessed_at() {
        let gone = |_: &VisibleText| Ends::Displaced { near: 1 };
        // Joined to the paragraph before it, made a list: the same neighbours.
        let before = "It rained. Nobody came up the stairs.";
        assert_eq!(settled(before, "came", 0, "It rained all day. Nobody came up the stairs.", gone), ("came".into(), false));
        // Pasted between others: the quote has to tell.
        let long = "Nobody came up the stairs.";
        assert_eq!(settled(before, long, 0, "Later, then. Nobody came up the stairs. The end of it.", gone), (visible(long), false));
        assert_eq!(settled(before, "came", 0, "Later, then. She came in.", gone), (String::new(), true));
        // Twice, and nothing says which.
        let twice = "One. Nobody came up the stairs. Two. Nobody came up the stairs. Three.";
        assert_eq!(settled(before, long, 0, twice, gone), (String::new(), true));
    }

    #[test]
    fn a_verse_deleted_is_not_its_repetition() {
        let verse = "Row, row, row your boat.";
        let before = format!("{verse}\n\n{verse}\n\nGently.");
        for (ends, what) in [
            (Ends::Held { start: 0, end: 0, outer: (0, 0), leads: false }, "emptied"),
            (Ends::Displaced { near: 0 }, "displaced"),
        ] {
            let (text, changed) = settled(&before, verse, 0, &format!("{verse}\n\nGently."), |_| ends);
            assert_eq!((text.as_str(), changed), ("", true), "{what}");
        }
    }

    #[test]
    fn a_split_paragraph_leaves_the_passage_whole() {
        // The ends hold only what stayed.
        let before = "He went up the stairs and she went down to the sea.";
        let got = settled(before, "the stairs and she", 0, "He went up the stairs\n\nand she went down to the sea.", |t| held(t, "the stairs"));
        assert_eq!(got, ("thestairsandshe".into(), false));
    }
}
