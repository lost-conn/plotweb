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
///
/// Quotes around the value or an entry are dropped (a deploy form keeps the ones typed
/// into it). **An entry that is none of these is ignored**, and returned to be reported:
/// alone it reads as blank, so a typing mistake never rolls a book back or takes a binder
/// away. Every book id is a UUID (`crate::routes::books`), which is what makes a mistake
/// recognisable.
pub fn parse_switch(text: &str, bare: BareList) -> (Cutover, Vec<String>) {
    let mut off = false;
    let mut all = false;
    let mut books = HashSet::new();
    let mut invalid = Vec::new();
    let entries = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
        .map(unquoted)
        .filter(|e| !e.is_empty());
    for entry in entries {
        if entry == "*" {
            all = true;
        } else if entry.eq_ignore_ascii_case("off") {
            off = true;
        } else if entry.len() == 36 && uuid::Uuid::try_parse(entry).is_ok() {
            books.insert(entry.to_ascii_lowercase());
        } else {
            invalid.push(entry.to_string());
        }
    }
    let limited = off || (bare == BareList::Only && !books.is_empty());
    let list = if all || !limited { Cutover::every_book() } else { Cutover { books, all: false } };
    (list, invalid)
}

/// `text` without the quotes and spaces around it.
pub(crate) fn unquoted(text: &str) -> &str {
    text.trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace())
}

/// The path of an `@path` value, quoted or not.
pub(crate) fn file_of(spec: &str) -> Option<std::path::PathBuf> {
    Some(unquoted(unquoted(spec).strip_prefix('@')?).into())
}

/// The line for what [`parse_switch`] ignored in `var`'s value (or in the file it names):
/// the variable and the entries, nothing else of the environment.
pub(crate) fn log_invalid(tag: &str, var: &str, file: Option<&std::path::Path>, invalid: &[String]) {
    let from = file.map(|p| format!(" (in {})", p.display())).unwrap_or_default();
    for entry in invalid {
        let shown: String = entry.chars().take(80).collect();
        eprintln!(
            "{tag} **** {var}{from}: {shown:?} IS NOT A VALID ENTRY AND IS IGNORED. Write *, off, book ids \
             (xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx), or @/path to a file saying one of these. ****"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";

    #[test]
    fn a_blank_switch_means_every_book_and_only_off_means_none() {
        let (a, b, c) = (A, B, "cccccccc-0000-4000-8000-000000000003");
        let parse_switch = |text: &str, bare| {
            let (list, invalid) = parse_switch(text, bare);
            assert!(invalid.is_empty(), "{text:?}: {invalid:?}");
            list
        };
        for bare in [BareList::Only, BareList::EveryBook] {
            for every in ["", "  \n", "# nothing named\n", "*", "\"*\"", "''", &format!("{a}, *")] {
                assert!(parse_switch(every, bare).is_all(), "{every:?}");
            }
            assert!(parse_switch("off", bare).is_empty());
            assert!(parse_switch(" OFF # for now", bare).is_empty());
            assert!(parse_switch("'off'", bare).is_empty());
            let some = parse_switch(&format!("off\n{a} # the canary\n\"{}\"", b.to_uppercase()), bare);
            assert!(some.is_cut_over(a) && some.is_cut_over(b) && !some.is_cut_over(c));
        }
        // A bare list is a limit for one variable and not for the other.
        let list = format!("\"{a}, {b}\"");
        assert!(!parse_switch(&list, BareList::Only).is_cut_over(c));
        assert!(parse_switch(&list, BareList::Only).is_cut_over(a));
        assert!(parse_switch(&list, BareList::Only).is_cut_over(b));
        assert!(parse_switch(&list, BareList::EveryBook).is_all());
    }

    /// P7d review: `of` or a cut-off id used to be taken for a list naming one book that
    /// does not exist, which rolled every other book back.
    #[test]
    fn a_mistyped_entry_is_reported_and_never_turns_anything_off() {
        for bare in [BareList::Only, BareList::EveryBook] {
            for wrong in ["of", "none", "false", "all", "**", &A[..35], "@/etc/elsewhere", "0"] {
                let (list, invalid) = parse_switch(wrong, bare);
                assert!(list.is_all(), "{wrong:?} alone reads as unset");
                assert_eq!(invalid, [wrong]);
            }
            // Beside `off` it changes nothing either way.
            let (list, invalid) = parse_switch("off, a-book", bare);
            assert!(list.is_empty());
            assert_eq!(invalid, ["a-book"]);
        }
        let (list, invalid) = parse_switch(&format!("{A},b-book"), BareList::Only);
        assert!(list.is_cut_over(A) && !list.is_cut_over(B) && !list.is_cut_over("b-book"));
        assert_eq!(invalid, ["b-book"]);
    }

    #[test]
    fn a_file_is_named_with_or_without_quotes() {
        for spec in ["@/data/list", " @/data/list ", "\"@/data/list\"", "'@ /data/list'", "@\"/data/list\""] {
            assert_eq!(file_of(spec), Some("/data/list".into()), "{spec}");
        }
        assert_eq!(file_of("off"), None);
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
