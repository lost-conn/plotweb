//! What a manuscript's new beta links start from: how far they read, and whether they
//! are pinned (pure; stored by `plotweb_crdt::project::link_defaults`). Only the form a
//! link is made in reads them: a link already made keeps what it was made with, and the
//! server is told each new link's own figures, never these.
//!
//! **How far** is all of it, a count of its top level's first parts (the only kind there
//! was: reordering, adding or removing chapters leaves "the first 3" the first 3 as they
//! are when a link is made), or a chapter or scene at any depth, as a link's own limit is
//! ([`crate::link_limit`]). One that is not in the manuscript any more starts a link with
//! nothing chosen: the author is asked, never answered for.

/// The largest count that can be given.
pub const MAX_LIMIT: u64 = 10_000;

/// Empty = a live link to the whole manuscript, as the form always started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkDefaults {
    pub limit: StartLimit,
    /// Pinned to the manuscript as it is when the link is made.
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StartLimit {
    #[default]
    All,
    /// The first so many of the manuscript's top-level parts.
    First(u64),
    /// Up to and including a node.
    UpTo {
        node: String,
        /// The count written beside it, which is all an older client reads
        /// ([`count_beside`]).
        beside: u64,
    },
}

/// Whether `n` may be stored as a count (no limit is stored as nothing, never as 0).
pub fn is_limit(n: u64) -> bool {
    (1..=MAX_LIMIT).contains(&n)
}

/// The count to write beside a node whose limit takes in the top level's items up to
/// `within` ([`crate::link_limit::count_within`]). A node inside the first item has none
/// that says no more than it: there an older client's new link gets that whole item, the
/// least a count can say (no count at all would be the whole manuscript).
pub fn count_beside(within: i64) -> u64 {
    u64::try_from(within.saturating_add(1)).unwrap_or(1).clamp(1, MAX_LIMIT)
}

/// A node with its count, as they are stored in one value.
#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    node: String,
    beside: u64,
}

pub fn node_to_json(node: &str, beside: u64) -> String {
    serde_json::to_string(&Stored { node: node.to_string(), beside }).unwrap_or_default()
}

/// `(node, count beside it)`; `None` for anything of another shape.
pub fn node_from_json(json: &str) -> Option<(String, u64)> {
    let Stored { node, beside } = serde_json::from_str(json).ok()?;
    (crate::tree::NodeId::from(node.as_str()).is_node_id() && is_limit(beside)).then_some((node, beside))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_beside_a_node_is_never_none() {
        for (within, count) in [(-1, 1), (0, 1), (4, 5), (i64::MAX, MAX_LIMIT)] {
            assert_eq!(count_beside(within), count);
        }
    }

    #[test]
    fn a_node_is_stored_with_its_count() {
        let json = node_to_json("c1", 3);
        assert_eq!(json, r#"{"node":"c1","beside":3}"#);
        assert_eq!(node_from_json(&json), Some(("c1".into(), 3)));
        for bad in ["", "c1", r#"{"node":"c1"}"#, r#"{"node":"","beside":1}"#, r#"{"node":"c1","beside":0}"#, r#"{"node":"~trash","beside":1}"#] {
            assert_eq!(node_from_json(bad), None, "{bad}");
        }
    }
}
