//! How far a beta link's reader may read (pure): the one rule every reader route, the
//! author's cards and the picker go by. The server keeps a link's limit
//! (`plotweb_server::beta_limits`); this says what it opens.
//!
//! A limit is asked of the manuscript as it stands: [`Place`]s, every node of it in reading
//! order, excluded ones too. **Above all: nobody ever gains text unnoticed.**
//!
//! | state | what is open |
//! |---|---|
//! | [`Limit::All`] | every section |
//! | [`Limit::First`]`(n)`, the only kind before there were chosen ones | the sections under the first `n + 1` items of the top level, excluded items counted; a negative `n`: none |
//! | [`Limit::UpTo`], its node in the manuscript | every section up to and including the node and all below it, wherever it is now: moved it takes the limit with it, and what is put before it is open at once |
//! | … excluded | the same: it keeps its place (and is not itself shown) |
//! | … gone (in the trash, the notes, another manuscript) | what its reader could read *before* it, as last resolved ([`UpTo::before`]), as far as the last of those still here; never anything added since |
//! | … back again (restored, moved back) | as before it went |
//!
//! `before` can be out of date (a server that knew nothing of it changed the book, or
//! stopped before it was kept up): a section in it was readable once, so even then nothing
//! never shown is opened.
//!
//! **For a server that knows only [`Limit::First`]** ([`count_within`]): the most items of
//! the top level that lie wholly within the limit. One inside the first item is `-1`, which
//! such a server reads as nothing at all.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::tree::Tree;

/// One node of a manuscript, as a limit reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    /// Edges below the manuscript's root (0: the root's own text).
    pub depth: usize,
    /// Its readers see it: it is included.
    pub shown: bool,
    /// Which item of the top level it is, or is in, excluded items counted.
    pub top: i64,
}

/// The places of manuscript `root`, in reading order: the root itself where it has a text
/// of its own, then every node below it.
pub fn places(tree: &Tree, root: &str) -> Vec<Place> {
    let mut top = -1;
    let mut out = Vec::new();
    for id in tree.subtree(root) {
        let depth = tree.depth(id.as_str()).unwrap_or(0);
        if depth == 0 && tree.record(id.as_str()).is_none_or(|r| r.body.is_none()) {
            continue;
        }
        if depth == 1 {
            top += 1;
        }
        out.push(Place { shown: tree.included(id.as_str()), id: id.0, depth, top: top.max(0) });
    }
    out
}

/// A chosen limit: up to and including a node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpTo {
    pub node: String,
    /// The sections its reader could read before it, in order, when it was last here.
    pub before: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Limit {
    #[default]
    All,
    /// `max_chapter_index`.
    First(i64),
    UpTo(UpTo),
}

/// What a limit opens of a manuscript, and where it stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reach {
    open: HashSet<String>,
    pub stop: Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// There is no limit.
    End,
    /// After this node: the chosen one, or the last item of the top level that is counted.
    After(String),
    /// The chosen node is not here: after the last section left of those before it.
    Gone(Option<String>),
    /// A count that opens nothing.
    Nothing,
}

impl Reach {
    pub fn allows(&self, id: &str) -> bool {
        self.open.contains(id)
    }
}

/// Where the subtree at `i` ends.
fn end_of(places: &[Place], i: usize) -> usize {
    let below = places[i + 1..].iter().take_while(|p| p.depth > places[i].depth).count();
    i + 1 + below
}

/// Where `node` is, if a limit can stop there: never the manuscript's own text, which is
/// the whole of it.
fn find(places: &[Place], node: &str) -> Option<usize> {
    places.iter().position(|p| p.id == node && p.depth > 0)
}

/// The sections before `node` ([`UpTo::before`]); `None` when it is not a place a limit can
/// stop at.
pub fn before(places: &[Place], node: &str) -> Option<Vec<String>> {
    let at = find(places, node)?;
    Some(places[..at].iter().filter(|p| p.shown).map(|p| p.id.clone()).collect())
}

fn shown(places: &[Place], within: impl Fn(usize, &Place) -> bool) -> HashSet<String> {
    places.iter().enumerate().filter(|(i, p)| p.shown && within(*i, p)).map(|(_, p)| p.id.clone()).collect()
}

impl Limit {
    /// What it opens of `places`.
    pub fn reach(&self, places: &[Place]) -> Reach {
        match self {
            Limit::All => Reach { open: shown(places, |_, _| true), stop: Stop::End },
            Limit::First(max) => {
                let last = places.iter().rfind(|p| p.depth == 1 && p.top <= *max);
                let stop = last.map_or(Stop::Nothing, |p| Stop::After(p.id.clone()));
                Reach { open: shown(places, |_, p| p.top <= *max), stop }
            }
            Limit::UpTo(UpTo { node, before }) => {
                if let Some(at) = find(places, node) {
                    let end = end_of(places, at);
                    return Reach { open: shown(places, |i, _| i < end), stop: Stop::After(node.clone()) };
                }
                let here = |id: &String| places.iter().position(|p| p.shown && p.id == *id);
                let Some(last) = before.iter().rev().find_map(here) else {
                    return Reach { open: HashSet::new(), stop: Stop::Gone(None) };
                };
                let before: HashSet<&str> = before.iter().map(String::as_str).collect();
                Reach {
                    open: shown(places, |i, p| i <= last && before.contains(p.id.as_str())),
                    stop: Stop::Gone(Some(places[last].id.clone())),
                }
            }
        }
    }
}

/// The largest `max_chapter_index` that opens nothing `limit` does not, now or once an
/// excluded item is included again: -1 when the first item is not wholly within.
pub fn count_within(places: &[Place], limit: &Limit) -> i64 {
    let last = places.iter().map(|p| p.top).max().unwrap_or(-1);
    match limit {
        Limit::All => last,
        Limit::First(max) => *max,
        Limit::UpTo(UpTo { node, .. }) => {
            let beyond = match find(places, node) {
                Some(at) => places[end_of(places, at)..].iter().map(|p| p.top).min(),
                None => {
                    let reach = limit.reach(places);
                    places.iter().filter(|p| !reach.allows(&p.id)).map(|p| p.top).min()
                }
            };
            beyond.map_or(last, |top| top - 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "a", "-b" (excluded), "  c" (nested).
    fn book(rows: &str) -> Vec<Place> {
        let mut top = -1;
        let mut hidden: Option<usize> = None;
        rows.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| {
                let depth = (line.len() - line.trim_start().len()) / 2 + 1;
                let name = line.trim();
                if depth == 1 {
                    top += 1;
                }
                if hidden.is_some_and(|h| depth <= h) {
                    hidden = None;
                }
                if name.starts_with('-') && hidden.is_none() {
                    hidden = Some(depth);
                }
                Place { id: name.trim_start_matches('-').into(), depth, shown: hidden.is_none(), top }
            })
            .collect()
    }

    fn open(places: &[Place], limit: &Limit) -> String {
        let reach = limit.reach(places);
        places.iter().filter(|p| reach.allows(&p.id)).map(|p| p.id.as_str()).collect::<Vec<_>>().join(" ")
    }

    fn up_to(places: &[Place], node: &str) -> Limit {
        Limit::UpTo(UpTo { node: node.into(), before: before(places, node).unwrap() })
    }

    const PARTS: &str = "P1\n  a\n    a1\n    a2\n  b\nP2\n  c\n  d";

    #[test]
    fn it_stops_after_a_node_and_all_below_it_at_any_depth() {
        let b = book(PARTS);
        for (node, want, count) in [
            ("P1", "P1 a a1 a2 b", 0),
            ("a", "P1 a a1 a2", -1),
            ("a1", "P1 a a1", -1),
            ("b", "P1 a a1 a2 b", 0),
            ("P2", "P1 a a1 a2 b P2 c d", 1),
            ("c", "P1 a a1 a2 b P2 c", 0),
            ("d", "P1 a a1 a2 b P2 c d", 1),
        ] {
            let limit = up_to(&b, node);
            assert_eq!(open(&b, &limit), want, "{node}");
            assert_eq!(limit.reach(&b).stop, Stop::After(node.into()));
            assert_eq!(count_within(&b, &limit), count, "{node}");
        }
        assert_eq!(before(&b, "nowhere"), None);
    }

    #[test]
    fn a_count_is_what_it_was() {
        let b = book("a\n  a1\n-b\nc\nd");
        for (max, want, stop) in [
            (-1, "", Stop::Nothing),
            (0, "a a1", Stop::After("a".into())),
            (1, "a a1", Stop::After("b".into())),
            (2, "a a1 c", Stop::After("c".into())),
            (9, "a a1 c d", Stop::After("d".into())),
        ] {
            let limit = Limit::First(max);
            assert_eq!(open(&b, &limit), want, "{max}");
            assert_eq!(limit.reach(&b).stop, stop);
        }
        assert_eq!(open(&b, &Limit::All), "a a1 c d");
    }

    #[test]
    fn moved_it_takes_the_limit_with_it_and_what_is_put_before_it_is_open() {
        let limit = up_to(&book("a\nb\nc\nd"), "b");
        assert_eq!(open(&book("a\nc\nb\nd"), &limit), "a c b");
        assert_eq!(open(&book("b\na\nc\nd"), &limit), "b");
        assert_eq!(open(&book("a\nnew\nb\nc\nd"), &limit), "a new b");
        assert_eq!(open(&book("a\nc\n  b\n  c2\nd"), &limit), "a c b", "into another chapter");
    }

    #[test]
    fn excluded_it_keeps_its_place() {
        let limit = up_to(&book("a\nb\n  b1\nc"), "b");
        let b = book("a\n-b\n  b1\nc");
        assert_eq!(open(&b, &limit), "a");
        assert_eq!(limit.reach(&b).stop, Stop::After("b".into()));
        assert_eq!(count_within(&b, &limit), 1);
        // What is after an excluded item never counts as within.
        assert_eq!(count_within(&book("a\nb\n-c\nd"), &up_to(&book("a\nb\n-c\nd"), "b")), 1);
    }

    #[test]
    fn gone_it_stops_at_the_last_before_it_and_nothing_added_since_is_open() {
        let limit = up_to(&book("a\nb\n  b1\nL\n  l1\nc"), "L");
        for (now, want, at, count) in [
            ("a\nb\n  b1\nc", "a b b1", Some("b1"), 1),
            ("a\nc", "a", Some("a"), 0),
            ("c", "", None, -1),
            ("a\nnew\nb\n  b1\nc", "a b b1", Some("b1"), 0),
            ("a\nb\n  b1\nnew\nc", "a b b1", Some("b1"), 1),
            // One of its scenes was kept, further on.
            ("a\nb\n  b1\nc\nl1", "a b b1", Some("b1"), 1),
            // The last before it was put after others: those stay closed.
            ("a\nc\nb\n  b1", "a b b1", Some("b1"), 0),
            ("b\n  b1\nc\na", "b b1", Some("b1"), 0),
            ("a\n-b\n  b1\nc", "a", Some("a"), 0),
        ] {
            let b = book(now);
            assert_eq!(open(&b, &limit), want, "{now:?}");
            assert_eq!(limit.reach(&b).stop, Stop::Gone(at.map(str::to_string)), "{now:?}");
            assert_eq!(count_within(&b, &limit), count, "{now:?}");
        }
        // Back, it is the limit again.
        assert_eq!(open(&book("a\nnew\nL\nb\nc"), &limit), "a new L");
    }

    /// In any book, with any node chosen: the count beside a limit opens nothing more, and
    /// with the node gone nothing opens that was not open before.
    #[test]
    fn no_state_opens_more() {
        let books = [PARTS, "a\nb\nc", "-a\nb\n  -b1\n  b2\nc\n  c1", "a\n  a1\n    a2\n-b\n  b1\nc"];
        for was in books.map(book) {
            for node in was.iter().map(|p| p.id.clone()) {
                let limit = up_to(&was, &node);
                let mine = limit.reach(&was);
                let older = Limit::First(count_within(&was, &limit)).reach(&was);
                assert!(older.open.is_subset(&mine.open), "{node}: {older:?} {mine:?}");
                let at = find(&was, &node).unwrap();
                for now in books.map(book).into_iter().chain([[&was[..at], &was[end_of(&was, at)..]].concat()]) {
                    let reach = limit.reach(&now);
                    if find(&now, &node).is_none() {
                        assert!(reach.open.is_subset(&mine.open), "{node}");
                    }
                    let older = Limit::First(count_within(&now, &limit)).reach(&now);
                    assert!(older.open.is_subset(&reach.open), "{node}: {older:?} {reach:?}");
                }
            }
        }
    }
}
