//! Where a copy came from (phase P, P9e; `docs/phase-p9-manuscripts.md` §4.3, §4.4).
//!
//! *Duplicate as draft* copies a manuscript into a new one, made by the server. The copy
//! records its origin in a node field, `source`, written once at creation and never again:
//!
//! - on the new **manuscript root**, a JSON object `{"manuscript": <root>, "at": <UTC>}`
//!   ([`ManuscriptSource`]): which manuscript it was copied from, and when;
//! - on every **copied node**, the id of the node it was copied from (a plain string).
//!
//! Provenance only (decision 3 of 2026-12-09): nothing behaves differently because of it.
//! The manuscript view says "Copied from …", and the next copy's suggested name counts the
//! copies already made ([`draft_number`]). Readers ignore what they cannot read, writers
//! never remove it, and a device may not write it on a node it did not create in the same
//! push (`plotweb_crdt::project::check_push`). A device *can* push a new node carrying a
//! made-up `source`; that is harmless, since all it changes is the next draft's number and
//! the "Copied from" line.

use serde::{Deserialize, Serialize};

use super::{Kind, NodeId, NodeRecord, Tree};

/// A copied manuscript's origin, as its root's `source` stores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManuscriptSource {
    /// The root of the manuscript it was copied from.
    pub manuscript: NodeId,
    /// When the copy was made, UTC, RFC 3339 (`2026-12-16T09:30:00Z`).
    pub at: String,
}

impl ManuscriptSource {
    pub fn to_json(&self) -> String {
        // Plain data with string keys: serialisation cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A stored value, or `None` if it is not one. Unknown fields are ignored.
    pub fn from_json(json: &str) -> Option<ManuscriptSource> {
        serde_json::from_str::<ManuscriptSource>(json)
            .ok()
            .filter(|s| s.manuscript.is_node_id())
    }

    /// The date part of [`ManuscriptSource::at`] as `(year, month, day)`, if it reads.
    pub fn date(&self) -> Option<(i32, u32, u32)> {
        let date = self.at.get(..10)?;
        let mut parts = date.split('-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok().filter(|m| (1..=12).contains(m))?;
        let day = parts.next()?.parse().ok().filter(|d| (1..=31).contains(d))?;
        Some((year, month, day))
    }

    /// [`ManuscriptSource::at`] as seconds since the epoch (it is UTC), if it reads; for
    /// showing the date where the reader is.
    pub fn epoch_secs(&self) -> Option<i64> {
        let (year, month, day) = self.date()?;
        let time = self.at.get(11..19)?;
        let mut hms = time.split(':').map(|p| p.parse::<i64>().ok());
        let (h, m, sec) = (hms.next()??, hms.next()??, hms.next()??);
        // Days from 1970-01-01 to the civil date (Howard Hinnant's days_from_civil).
        let y = i64::from(year) - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (i64::from(month) + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(days * 86_400 + h * 3600 + m * 60 + sec)
    }
}

impl NodeRecord {
    /// For a manuscript root made by *Duplicate as draft*: what it was copied from.
    pub fn manuscript_source(&self) -> Option<ManuscriptSource> {
        if self.kind != Kind::Manuscript {
            return None;
        }
        self.source.as_deref().and_then(ManuscriptSource::from_json)
    }

    /// For a node copied with a manuscript: the node it was copied from.
    pub fn copied_from(&self) -> Option<NodeId> {
        if self.kind != Kind::Node {
            return None;
        }
        self.source
            .as_deref()
            .map(NodeId::from)
            .filter(NodeId::is_node_id)
    }
}

/// The separator between a manuscript's title and its draft number.
const DRAFT_SEPARATOR: &str = " \u{2014} draft ";

/// `title` without a trailing " — draft N", so a copy of a copy is named after the first.
fn base_title(title: &str) -> &str {
    match title.rsplit_once(DRAFT_SEPARATOR) {
        Some((base, n)) if !base.trim().is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => title,
    }
}

/// The number the next draft of manuscript `source` takes (§4.4): one more than the
/// drafts there are, the original being draft 1, so 2 for its first copy. Copies are
/// counted from `source` (every manuscript root copied from it, in the trash or not);
/// a number another manuscript's title already carries ("*The Salt Road* — draft 3") is
/// skipped, so a suggested title is never one the project has.
pub fn draft_number(tree: &Tree, source: &str) -> usize {
    let copies = tree
        .nodes()
        .filter(|p| p.record.manuscript_source().is_some_and(|s| s.manuscript.as_str() == source))
        .count();
    let base = tree.record(source).map(|r| base_title(&r.title)).unwrap_or_default();
    let taken = |n: usize| {
        let title = format!("{base}{DRAFT_SEPARATOR}{n}");
        tree.nodes().any(|p| p.record.kind == Kind::Manuscript && p.record.title == title)
    };
    let mut n = copies + 2;
    while taken(n) {
        n += 1;
    }
    n
}

/// The title the next draft of manuscript `source` is offered (§4.4): "*The Salt Road*
/// — draft 2", after the source's title without any draft number of its own.
pub fn draft_title(tree: &Tree, source: &str) -> String {
    let base = tree.record(source).map(|r| base_title(&r.title).to_string()).unwrap_or_default();
    format!("{base}{DRAFT_SEPARATOR}{}", draft_number(tree, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{self, Loc, MANUSCRIPTS_ROOT, PosKey, Stamp, TRASH_ROOT};

    fn root(id: &str, title: &str, parent: &str, n: u64, source: Option<&str>) -> NodeRecord {
        let mut r = NodeRecord::new(id, Kind::Manuscript);
        r.title = title.to_string();
        r.source = source.map(str::to_string);
        let mut pos = PosKey::first();
        for _ in 0..n {
            pos = tree::after(&pos);
        }
        r.loc = Some(Loc {
            parent: NodeId::from(parent),
            pos,
            stamp: Stamp { counter: n + 1, actor: "a".into() },
            prev: None,
        });
        if parent == TRASH_ROOT {
            r.took = Some([NodeId::from(id)].into_iter().collect());
        }
        r
    }

    fn src(of: &str) -> String {
        ManuscriptSource { manuscript: NodeId::from(of), at: "2026-12-16T09:30:00Z".into() }.to_json()
    }

    #[test]
    fn a_source_reads_back_and_only_on_its_own_kind() {
        let s = ManuscriptSource { manuscript: NodeId::from("salt"), at: "2026-12-16T09:30:00Z".into() };
        assert_eq!(ManuscriptSource::from_json(&s.to_json()), Some(s.clone()));
        assert_eq!(s.date(), Some((2026, 12, 16)));
        assert_eq!(s.epoch_secs(), Some(1_797_413_400));
        let epoch = ManuscriptSource { manuscript: NodeId::from("salt"), at: "1970-01-01T00:00:00Z".into() };
        assert_eq!(epoch.epoch_secs(), Some(0));
        assert_eq!(ManuscriptSource::from_json(r#"{"manuscript":"~trash","at":"x"}"#), None);
        assert_eq!(ManuscriptSource::from_json("salt"), None);
        let mut r = NodeRecord::new("copy", Kind::Manuscript);
        r.source = Some(s.to_json());
        assert_eq!(r.manuscript_source(), Some(s));
        assert_eq!(r.copied_from(), None, "a root's source is a manuscript's");
        let mut n = NodeRecord::new("c2", Kind::Node);
        n.source = Some("c1".into());
        assert_eq!(n.copied_from(), Some(NodeId::from("c1")));
        assert_eq!(n.manuscript_source(), None);
    }

    #[test]
    fn a_draft_is_numbered_after_the_copies_already_made() {
        let salt = root("salt", "The Salt Road", MANUSCRIPTS_ROOT, 0, None);
        let t = tree::materialize(vec![salt.clone()]);
        assert_eq!(draft_number(&t, "salt"), 2);
        assert_eq!(draft_title(&t, "salt"), "The Salt Road \u{2014} draft 2");

        // One copy, renamed by the author: the next is still 3. A copy in the trash counts.
        let copy = root("c1", "Second pass", MANUSCRIPTS_ROOT, 1, Some(&src("salt")));
        let gone = root("c2", "Third", TRASH_ROOT, 2, Some(&src("salt")));
        let t = tree::materialize(vec![salt.clone(), copy.clone(), gone.clone()]);
        assert_eq!(draft_number(&t, "salt"), 4);

        // A copy of a copy is named after the first title, and never takes a title the
        // project already has.
        let d2 = root("d2", "The Salt Road \u{2014} draft 2", MANUSCRIPTS_ROOT, 3, Some(&src("salt")));
        let t = tree::materialize(vec![salt, d2]);
        assert_eq!(draft_title(&t, "salt"), "The Salt Road \u{2014} draft 3");
        assert_eq!(draft_title(&t, "d2"), "The Salt Road \u{2014} draft 3");
        assert_eq!(base_title("Draft \u{2014} draft x"), "Draft \u{2014} draft x");
        assert_eq!(base_title(" \u{2014} draft 2"), " \u{2014} draft 2");
    }
}
