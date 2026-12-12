//! Which books read from the canonical CRDT (migration phase E).
//!
//! Cutover **inverts the direction rather than switching git off**: for a book that has
//! been cut over, reads come from the canonical document and writes go to both — the
//! CRDT as the source of truth, git as a live mirror. That keeps version history,
//! export and beta-reader views working (all of which read git), keeps rollback real,
//! and lets the shadow pass carry on proving the two agree.
//!
//! # Per book, and reversible in one restart
//!
//! The set lives in `PLOTWEB_CUTOVER_BOOKS` — a comma-separated list of book ids —
//! rather than a column, deliberately. A schema migration would make the first cutover
//! harder to undo than to do, and the whole promise of phase E is that the flag flips
//! back. Unsetting the variable and restarting (`jkbase restart`, no rebuild) returns a
//! book to git-authoritative in about thirty seconds, and because git has been mirroring
//! throughout, it returns to *current* content rather than to whatever it held at the
//! moment of cutover.
//!
//! A per-book field is the right home once more than a handful of books are cut over;
//! it is not the right home for the first one.

use std::collections::HashSet;

/// The books reading from the canonical store, parsed once at startup.
#[derive(Clone, Debug, Default)]
pub struct Cutover {
    books: HashSet<String>,
    /// Every book, from a `*` entry.
    all: bool,
}

impl Cutover {
    /// Read `PLOTWEB_CUTOVER_BOOKS`. Absent or empty means nothing is cut over, which
    /// is the state every deployment starts in.
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("PLOTWEB_CUTOVER_BOOKS").unwrap_or_default())
    }

    /// Every book. What a frozen-git server (phase F, F6) runs with regardless of the
    /// variable: there is no live git left to read a book from.
    pub fn every_book() -> Self {
        Cutover {
            books: HashSet::new(),
            all: true,
        }
    }

    pub fn parse(list: &str) -> Self {
        let entries: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        Cutover {
            // `*` means every book. It exists so the end state of the migration can be
            // expressed without listing every id — and, before that, so the e2e suite
            // can exercise cutover at all: a test creates its book at runtime, so there
            // is no id to put in the list at boot.
            all: entries.contains(&"*"),
            books: entries
                .into_iter()
                .filter(|s| *s != "*")
                .map(str::to_string)
                .collect(),
        }
    }

    /// Whether this book reads from the canonical document.
    pub fn is_cut_over(&self, book_id: &str) -> bool {
        self.all || self.books.contains(book_id)
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.books.is_empty()
    }

    pub fn book_ids(&self) -> impl Iterator<Item = &String> {
        self.books.iter()
    }

    /// Whether every book is cut over, rather than a named set.
    pub fn is_all(&self) -> bool {
        self.all
    }
}

/// What a bare list of ids means in a variable whose blank value means every book
/// (`PLOTWEB_PROJECTS_BOOKS`, `PLOTWEB_BINDER_BOOKS`; `docs/phase-p7-binder.md` §9, P7d).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BareList {
    /// Those books only.
    Only,
    /// No limit: every book all the same.
    EveryBook,
}

/// Read such a variable's value, or the text of the file it names: entries separated by
/// commas, whitespace or lines, `#` starting a comment.
///
/// - blank, or `*`: every book;
/// - `off`: none; followed by ids, those books only;
/// - ids alone: as `bare` says.
pub fn parse_switch(text: &str, bare: BareList) -> Cutover {
    let mut entries: Vec<&str> = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|e| !e.is_empty())
        .collect();
    let named = entries.len();
    entries.retain(|e| !e.eq_ignore_ascii_case("off"));
    let off = entries.len() < named;
    if off || (named > 0 && bare == BareList::Only) {
        Cutover::parse(&entries.join(","))
    } else {
        Cutover::every_book()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_switch_means_every_book_and_only_off_means_none() {
        for bare in [BareList::Only, BareList::EveryBook] {
            for every in ["", "  \n", "# nothing named\n", "*", "a, *"] {
                assert!(parse_switch(every, bare).is_all(), "{every:?}");
            }
            assert!(parse_switch("off", bare).is_empty());
            assert!(parse_switch(" OFF # for now", bare).is_empty());
            let some = parse_switch("off\na # the canary\nb", bare);
            assert!(some.is_cut_over("a") && some.is_cut_over("b") && !some.is_cut_over("c"));
        }
        // A bare list is a limit for one variable and not for the other.
        assert!(!parse_switch("a, b", BareList::Only).is_cut_over("c"));
        assert!(parse_switch("a, b", BareList::Only).is_cut_over("b"));
        assert!(parse_switch("a, b", BareList::EveryBook).is_all());
    }

    #[test]
    fn an_absent_or_empty_list_cuts_nothing_over() {
        assert!(Cutover::parse("").is_empty());
        assert!(!Cutover::parse("").is_cut_over("any-book"));
        assert!(!Cutover::parse("  ,  ").is_cut_over("any-book"));
    }

    #[test]
    fn the_list_is_exact_and_tolerates_spacing() {
        let c = Cutover::parse(" book-a , book-b ");
        assert!(c.is_cut_over("book-a"));
        assert!(c.is_cut_over("book-b"));
        assert!(
            !c.is_cut_over("book-"),
            "matching must be exact — a prefix is a different book"
        );
    }
}

#[cfg(test)]
mod wildcard_tests {
    use super::*;

    #[test]
    fn a_star_cuts_every_book_over() {
        let c = Cutover::parse("*");
        assert!(c.is_cut_over("any-book"));
        assert!(c.is_cut_over("another"));
        assert!(!c.is_empty());
        assert!(c.is_all());
    }

    #[test]
    fn a_star_beside_ids_still_means_everything() {
        let c = Cutover::parse("book-a, *");
        assert!(c.is_cut_over("book-b"), "the star wins; listing ids beside it is harmless");
    }

    #[test]
    fn an_ordinary_list_is_unaffected() {
        let c = Cutover::parse("book-a,book-b");
        assert!(c.is_cut_over("book-a"));
        assert!(!c.is_cut_over("book-c"));
        assert!(!c.is_all());
    }
}
