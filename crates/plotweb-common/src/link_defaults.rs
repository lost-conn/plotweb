//! What a manuscript's new beta links start from: how far they read, and whether they
//! are pinned (pure; stored by `plotweb_crdt::project::link_defaults`). Only the form a
//! link is made in reads them: a link already made keeps what it was made with, and the
//! server is told each new link's own figures, never these.
//!
//! **How far is a number, the first `n` parts of the manuscript's top level**, which is
//! what a link's own limit is (`BetaReaderLink::max_chapter_index`, a place in that list,
//! excluded chapters counted). So it names no chapter: reordering, adding or removing
//! chapters leaves "the first 3" the first 3 as they are when a link is made, and a
//! manuscript with fewer is read whole.

/// The largest limit that can be given.
pub const MAX_LIMIT: u64 = 10_000;

/// Empty = a live link to the whole manuscript, as the form always started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkDefaults {
    /// The first so many of the manuscript's top-level parts; `None` = all of them.
    pub limit: Option<u64>,
    /// Pinned to the manuscript as it is when the link is made.
    pub pinned: bool,
}

/// Whether `n` may be stored as a limit (no limit is stored as nothing, never as 0).
pub fn is_limit(n: u64) -> bool {
    (1..=MAX_LIMIT).contains(&n)
}

/// What the author typed as a limit: nothing is all of it. `Err` for anything that is not
/// a limit, never read as "all": that would show a reader more than was meant.
pub fn parse_limit(text: &str) -> Result<Option<u64>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u64>() {
        Ok(n) if is_limit(n) => Ok(Some(n)),
        _ => Err("Give a number from 1 to 10,000, or leave it empty for all."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_a_count_and_nothing_is_all() {
        assert_eq!(parse_limit(" "), Ok(None));
        assert_eq!(parse_limit(" 3 "), Ok(Some(3)));
        assert_eq!(parse_limit("10000"), Ok(Some(MAX_LIMIT)));
        for bad in ["0", "-1", "2.5", "three", "10001", "99999999999999999999"] {
            assert!(parse_limit(bad).is_err(), "{bad}");
        }
    }
}
