//! Finding a comment's quote again in the text it was left on.
//!
//! The text is what a walk over the page's text nodes collected, the quote what the
//! browser's selection gave, so they are compared with whitespace normalised. Offsets
//! are UTF-8 bytes and always on a character boundary: prose is full of curly quotes
//! and dashes, and slicing inside one panics.
//!
//! Pure code, host-tested; `pages/reader.rs` and `pages/book/panes/editor.rs` walk the
//! DOM and draw.

use plotweb_common::feedback_place::{FeedbackPlace, VisibleText};

/// Collapse runs of whitespace into a single space and trim.
pub fn normalize_whitespace(s: &str) -> String {
    normalize_whitespace_map(s).0
}

/// [`normalize_whitespace`], with the byte offset in `s` of each byte of the result, and
/// `s.len()` after the last.
pub fn normalize_whitespace_map(s: &str) -> (String, Vec<usize>) {
    let mut result = String::with_capacity(s.len());
    let mut mapping = Vec::with_capacity(s.len() + 1);
    let mut last_was_space = true; // true to trim leading
    for (at, c) in s.char_indices() {
        if !c.is_whitespace() {
            result.push(c);
            mapping.extend(at..at + c.len_utf8());
        } else if !last_was_space {
            result.push(' ');
            mapping.push(at);
        }
        last_was_space = c.is_whitespace();
    }
    if result.ends_with(' ') {
        result.pop();
        mapping.pop();
    }
    mapping.push(s.len());
    (result, mapping)
}

/// Where `needle` starts in `haystack`, every time, overlapping ones too.
pub fn occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    let Some(first) = needle.chars().next() else { return Vec::new() };
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = haystack[from..].find(needle) {
        found.push(from + at);
        // Past the match's first character, not its first byte.
        from += at + first.len_utf8();
    }
    found
}

/// The one of `matches` (each `len` bytes of `haystack`) whose surroundings are most
/// like `context`.
pub fn best_match(haystack: &str, matches: &[usize], len: usize, context: &str) -> Option<usize> {
    if matches.len() <= 1 || context.is_empty() {
        return matches.first().copied();
    }
    matches.iter().copied().min_by_key(|&at| {
        let from = haystack.floor_char_boundary(at.saturating_sub(context.len()));
        let to = haystack.ceil_char_boundary(at + len + context.len());
        context.len().saturating_sub(longest_common_substring(&haystack[from..to], context))
    })
}

/// The byte range of `text` that reads `quote`, the one most like `context` when there
/// are several. `None` when the words are no longer there: a quote is never guessed at.
pub fn find_quote(text: &str, quote: &str, context: &str) -> Option<(usize, usize)> {
    let (haystack, raw) = normalize_whitespace_map(text);
    let needle = normalize_whitespace(quote);
    let matches = occurrences(&haystack, &needle);
    let at = best_match(&haystack, &matches, needle.len(), &normalize_whitespace(context))?;
    // To just after the last character, not to the start of whatever follows it.
    Some((raw[at], raw[at + needle.len() - 1] + 1))
}

/// [`find_quote`], or, when the words were edited since, as much of the quote's beginning as
/// `text` still has: half of it at least, and only of a quote long enough to tell.
pub fn find_quote_or_start(text: &str, quote: &str, context: &str) -> Option<(usize, usize)> {
    find_quote(text, quote, context).or_else(|| {
        let haystack = normalize_whitespace(text);
        let needle = normalize_whitespace(quote);
        if needle.len() <= 20 {
            return None;
        }
        let cuts: Vec<usize> = needle.char_indices().map(|(i, _)| i).filter(|i| *i >= needle.len() / 2).collect();
        // Text that has one beginning of the quote has every shorter one.
        let still_there = cuts.partition_point(|&cut| haystack.contains(&needle[..cut]));
        find_quote(text, &needle[..*cuts[..still_there].last()?], context)
    })
}

/// Where a comment's passage is in a text, in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    /// The same twice: the spot it was at, with nothing of it left.
    pub start: usize,
    pub end: usize,
    /// These are not the words that were selected.
    pub changed: bool,
}

/// Where the passage that read `quote` is in `text`: where the server said it is in this very
/// text, else where it is read, as [`find_quote`].
pub fn find_passage(text: &VisibleText, quote: &str, context: &str, place: Option<&FeedbackPlace>) -> Option<Found> {
    if let Some(FeedbackPlace { spot, changed, leads }) = place
        && spot.within == text.fingerprint()
    {
        let (start, end) = text.bytes(spot.start, spot.end).unwrap_or_else(|| {
            let at = text.byte_at(spot.start, *leads);
            (at, at)
        });
        return Some(Found { start, end, changed: *changed });
    }
    find_quote(text.raw(), quote, context).map(|(start, end)| Found { start, end, changed: false })
}

/// How long the longest run of bytes in both `a` and `b` is. O(n·m): for short contexts.
fn longest_common_substring(a: &str, b: &str) -> usize {
    let mut longest = 0;
    let mut prev = vec![0usize; b.len() + 1];
    let mut curr = vec![0usize; b.len() + 1];
    for x in a.bytes() {
        for (j, y) in b.bytes().enumerate() {
            curr[j + 1] = if x == y { prev[j] + 1 } else { 0 };
            longest = longest.max(curr[j + 1]);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    longest
}

/// A UTF-8 byte offset in `text` as the UTF-16 one the DOM counts in.
#[cfg(any(target_arch = "wasm32", test))] // marks are drawn on the web only
pub fn utf8_byte_to_utf16(text: &str, byte_offset: usize) -> u32 {
    text[..text.floor_char_boundary(byte_offset)].encode_utf16().count() as u32
}

/// The text node a byte offset of the collected text is in, and the offset in that node.
#[cfg(any(target_arch = "wasm32", test))] // marks are drawn on the web only
pub fn byte_offset_to_node(node_offsets: &[(usize, usize)], byte_offset: usize) -> Option<(usize, usize)> {
    node_offsets
        .iter()
        .position(|&(start, end)| byte_offset >= start && byte_offset <= end)
        .map(|i| (i, byte_offset - node_offsets[i].0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted<'a>(text: &'a str, quote: &str, context: &str) -> Option<&'a str> {
        find_quote(text, quote, context).map(|(start, end)| &text[start..end])
    }

    #[test]
    fn a_passage_is_where_it_was_said_to_be_in_this_text_and_searched_for_in_another() {
        use plotweb_common::feedback_place::TextSpot;
        let text = VisibleText::of("The bell rang. The bell rang.".into());
        let place = |start, end, changed, within: &VisibleText| FeedbackPlace {
            spot: TextSpot { start, end, within: within.fingerprint().into() },
            changed,
            leads: false,
        };
        let found = |place: Option<&FeedbackPlace>| {
            find_passage(&text, "bell", "", place).map(|f| (f.start, &text.raw()[f.start..f.end], f.changed))
        };
        assert_eq!(found(Some(&place(15, 19, false, &text))), Some((19, "bell", false)));
        assert_eq!(found(Some(&place(15, 23, true, &text))), Some((19, "bell rang", true)));
        assert_eq!(found(Some(&place(3, 3, true, &text))), Some((3, "", true)));
        let head = FeedbackPlace { leads: true, ..place(3, 3, true, &text) };
        assert_eq!(found(Some(&head)), Some((4, "", true)));
        let other = VisibleText::of("The bell rang.".into());
        assert_eq!(found(Some(&place(15, 19, false, &other))), Some((4, "bell", false)));
        assert_eq!(found(None), Some((4, "bell", false)));
    }

    #[test]
    fn a_quote_may_start_with_any_character() {
        for quote in ["\u{201c}Yes,\u{201d}", "\u{2018}No\u{2019}", "\u{2014}and then", "\u{e9}t\u{e9}", "\u{1f30a} wave", "plain"] {
            // Once, twice (the search goes on after the first), and as the whole text.
            for text in [format!("He said {quote} and left."), format!("{quote} {quote}"), quote.to_string()] {
                assert_eq!(quoted(&text, quote, ""), Some(quote), "{text}");
                assert_eq!(quoted(&text, quote, &text), Some(quote), "{text}");
            }
            assert_eq!(quoted("Nothing like it.", quote, ""), None);
        }
        assert_eq!(quoted("text", "", "text"), None);
        assert_eq!(quoted("text", " \n ", "text"), None);
        assert_eq!(quoted("", "text", ""), None);
    }

    #[test]
    fn a_repeated_quote_is_told_apart_by_its_context_whatever_surrounds_it() {
        // Every width of character beside the edges the context is cut at.
        for pad in ["a", "\u{e9}", "\u{201c}", "\u{1f30a}"] {
            for n in 0..9 {
                let pad = pad.repeat(n);
                let text = format!("{pad}one yes two{pad} and {pad}three yes four{pad}");
                for context in ["three yes four", "e yes f", "yes four\u{201d}"] {
                    let (start, _) = find_quote(&text, "yes", context).unwrap();
                    assert_eq!(start, text.rfind("yes").unwrap(), "{text} / {context}");
                }
                assert_eq!(find_quote(&text, "yes", "one yes").unwrap().0, text.find("yes").unwrap());
            }
        }
    }

    #[test]
    fn whitespace_is_matched_loosely_and_stays_out_of_the_range() {
        let text = "  \u{201c}Yes,\u{201d}\u{a0}\n  he  said.   \u{2014} Then";
        assert_eq!(quoted(text, "\u{201c}Yes,\u{201d} he said.", ""), Some("\u{201c}Yes,\u{201d}\u{a0}\n  he  said."));
        assert_eq!(quoted("end.  ", "end.", ""), Some("end."));
        assert_eq!(normalize_whitespace(" a \n b "), "a b");
        let (norm, map) = normalize_whitespace_map(" \u{e9}  b ");
        assert_eq!((norm.as_str(), map), ("\u{e9} b", vec![1, 2, 3, 5, 7]));
    }

    #[test]
    fn offsets_reach_the_dom_in_its_own_units() {
        let text = "\u{201c}\u{1f30a}x";
        assert_eq!([0, 3, 7, 8, 99].map(|b| utf8_byte_to_utf16(text, b)), [0, 1, 3, 4, 4]);
        // Inside a character: its start, and no panic.
        assert_eq!([1, 5].map(|b| utf8_byte_to_utf16(text, b)), [0, 1]);
        // Two nodes with a space put between them.
        let nodes = [(0, 4), (5, 9)];
        assert_eq!(byte_offset_to_node(&nodes, 4), Some((0, 4)));
        assert_eq!(byte_offset_to_node(&nodes, 5), Some((1, 0)));
        assert_eq!(byte_offset_to_node(&nodes, 10), None);
    }

    #[test]
    fn overlapping_occurrences_are_all_found() {
        assert_eq!(occurrences("\u{2014}\u{2014}\u{2014}", "\u{2014}\u{2014}"), [0, 3]);
        assert_eq!(occurrences("aaa", "aa"), [0, 1]);
        assert!(occurrences("aaa", "").is_empty());
    }

    #[test]
    fn a_quote_edited_since_is_found_by_its_beginning() {
        let found = |text: &'static str, quote| find_quote_or_start(text, quote, "").map(|(a, b)| &text[a..b]);
        let quote = "Moonlight fell on the silver lake";
        assert_eq!(found("Then Moonlight  fell on the silver lake.", quote), Some("Moonlight  fell on the silver lake"));
        assert_eq!(found("Moonlight fell on the silent lake.", quote), Some("Moonlight fell on the sil"));
        assert_eq!(found("Moonlight fell on a lake.", quote), Some("Moonlight fell on"));
        // Less than half of it, or a quote too short to say which words it was.
        assert_eq!(found("Moonlight fell.", quote), None);
        assert_eq!(found("The silent lake.", "silver lake"), None);
        assert_eq!(found("", quote), None);
        // Never cut inside a character.
        assert_eq!(found("\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}", "\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}"), Some("\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}"));
    }
}
