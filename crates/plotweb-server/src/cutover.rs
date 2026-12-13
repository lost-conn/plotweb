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
    for entry in entries(text) {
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

/// A switch's entries, as [`parse_switch`] reads them.
fn entries(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
        .map(unquoted)
        .filter(|e| !e.is_empty())
}

/// An `@path` switch, re-read when the file changes (P7d review round 2).
///
/// - **Missing**: as if the variable were unset (every book), as documented.
/// - **Says nothing** (empty, or only blanks and comments): the last value read stands.
///   Writing a file in place (truncate, then write: `echo … > file`, most editors, Node's
///   `writeFileSync`) passes through an empty file, and the switch is re-read on every
///   request, so an empty file is far likelier a write in progress than a decision, and
///   reading it as "every book" would flip every book at once. Every book is said with `*`.
/// - **Cannot be read** (permissions, I/O, not UTF-8): the last value read stands, and
///   the read is tried again on the next request until it succeeds.
///
/// Each of these is said once, in a log line, when it is first met.
#[derive(Clone, Debug)]
pub(crate) struct SwitchFile {
    pub(crate) path: std::path::PathBuf,
    /// The file as last read: modified time and length (`Some(None)`: it was missing).
    /// `None` until a read succeeds.
    read: Option<Option<(std::time::SystemTime, u64)>>,
    /// What was last said about a read that failed, so it is not said on every request.
    noted: Option<String>,
}

impl SwitchFile {
    pub(crate) fn new(path: std::path::PathBuf) -> Self {
        Self { path, read: None, noted: None }
    }

    /// The file's text if it changed and says something new to apply (`""` when it is
    /// missing: unset); `None` when the value in force stands.
    pub(crate) fn reread(&mut self, tag: &str, var: &str) -> Option<String> {
        use std::io::ErrorKind::NotFound;
        let stamp = match std::fs::metadata(&self.path) {
            Ok(m) => Some((m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), m.len())),
            Err(e) if e.kind() == NotFound => None,
            Err(e) => {
                self.failed(tag, var, &e.to_string());
                return None;
            }
        };
        if self.read == Some(stamp) {
            return None;
        }
        let text = match stamp {
            None => None,
            Some(_) => match std::fs::read_to_string(&self.path) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == NotFound => None,
                Err(e) => {
                    self.failed(tag, var, &e.to_string());
                    return None;
                }
            },
        };
        self.read = Some(stamp);
        self.noted = None;
        match text {
            None => {
                eprintln!(
                    "{tag} {var}: {} is missing: read as unset (every book)",
                    self.path.display()
                );
                Some(String::new())
            }
            Some(text) if entries(&text).next().is_none() => {
                eprintln!(
                    "{tag} {var}: {} says nothing (being written?): the value in force stands. \
                     Write * for every book, off for none",
                    self.path.display()
                );
                None
            }
            Some(text) => Some(text),
        }
    }

    fn failed(&mut self, tag: &str, var: &str, error: &str) {
        if self.noted.as_deref() != Some(error) {
            eprintln!(
                "{tag} **** {var}: {} CANNOT BE READ ({error}): the value in force stands, and it \
                 is read again on the next request ****",
                self.path.display()
            );
            self.noted = Some(error.to_string());
        }
    }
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

    /// A switch file being written, or one that cannot be read, never changes the value in
    /// force; a missing one is unset (P7d review round 2).
    #[test]
    fn a_switch_file_that_says_nothing_or_cannot_be_read_keeps_the_value_in_force() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("books");
        let mut file = SwitchFile::new(path.clone());
        // Each text a different length from the one before: the stamp moves even within
        // the clock's step.
        let write = |text: &str| std::fs::write(&path, text).unwrap();
        assert_eq!(file.reread("[t]", "VAR").as_deref(), Some(""), "missing at first: unset");
        assert_eq!(file.reread("[t]", "VAR"), None, "unchanged");
        write(&format!("off\n{A}\n"));
        assert_eq!(file.reread("[t]", "VAR").as_deref(), Some(format!("off\n{A}\n").as_str()));
        // Truncated on the way to its next text.
        write("");
        assert_eq!(file.reread("[t]", "VAR"), None, "empty: the value in force stands");
        write("  # only a comment\n");
        assert_eq!(file.reread("[t]", "VAR"), None, "says nothing: the value in force stands");
        write(&format!("off,{B}"));
        assert_eq!(file.reread("[t]", "VAR").as_deref(), Some(format!("off,{B}").as_str()));

        // Not readable: the value stands, and it is read again once it is.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write(&format!("off\n{A}\n{B}"));
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read_to_string(&path).is_err() {
                assert_eq!(file.reread("[t]", "VAR"), None, "unreadable: the value in force stands");
                assert_eq!(file.reread("[t]", "VAR"), None);
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
                assert_eq!(
                    file.reread("[t]", "VAR").as_deref(),
                    Some(format!("off\n{A}\n{B}").as_str()),
                    "readable again, same stamp: read now"
                );
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file.reread("[t]", "VAR").as_deref(), Some(""), "removed: unset");
    }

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
