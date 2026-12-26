//! What a manuscript's new beta links start from, in the project document (the rules are
//! [`plotweb_common::link_defaults`]'s, pure).
//!
//! Keys on the manuscript's own settings map, `manuscripts.{root}`, beside the word goal's
//! ([`super::goal`]) and like them no part of [`plotweb_common::tree::ManuscriptMeta`]:
//!
//! - `link_limit`: how many of its top-level parts a new link reads, an integer from 1;
//!   absent = all.
//! - `link_limit_node`: the chapter or scene a new link reads up to, the string
//!   `{"node","beside"}` ([`plotweb_common::link_defaults::node_to_json`]); absent = what
//!   `link_limit` says. Never without a `link_limit`, the count beside it, which is all an
//!   older client reads and writes: once the two differ (that client changed the count, or
//!   two devices did both at once) the count stands and the node is not read.
//! - `link_pinned`: `true` = a new link is pinned to the version it is made from; absent
//!   (or `false`) = live.
//!
//! **What a count cannot say**: a node inside the manuscript's first top-level part has 1
//! beside it, so a link an older client starts from it reads that whole part; and the count
//! is of the manuscript as it was when the node was chosen, so once parts are moved, added
//! or removed before it, such a link may read more than the node says. A link this client
//! starts, and every link already made, goes by the node.
//!
//! Optional and additive, so `ROOT.schema` stays 1 and an older build leaves them as they
//! are. A key each, and [`set`] writes only what differs, so the two changed on two
//! devices both land; one key changed on both reads as automerge's winner.
//!
//! The only writers are [`set`] (the author's setting), [`carry`] (the 409 rescue) and
//! [`super::duplicate`] (a draft takes them). No reading surface, checkpoint or
//! [`super::check_legacy`] reads them, and a push of nothing else is no edit of the
//! project ([`super::goal::moved_only_bookkeeping`]). **Frozen format**: these keys, their
//! shapes and bounds (what `check_push` holds a push to).

use automerge::{AutoCommit, ObjId, ROOT, ReadDoc, ScalarValue, Value, transaction::Transactable};

use plotweb_common::link_defaults::{LinkDefaults, StartLimit, is_limit, node_from_json, node_to_json};
use plotweb_common::tree::NodeId;

use super::goal::{NO_MANUSCRIPT, holds, manuscript_obj};
use super::native::NativeError;
use super::{Project, ProjectError, cast_order, get_obj};

const LIMIT: &str = "link_limit";
const NODE: &str = "link_limit_node";
const PINNED: &str = "link_pinned";

/// Whether a key of a manuscript's map is one of this module's.
pub(super) fn is_key(key: &str) -> bool {
    matches!(key, LIMIT | NODE | PINNED)
}

fn as_limit(value: &Value<'_>) -> Option<u64> {
    cast_order(value).filter(|n| is_limit(*n))
}

fn as_node(value: &Value<'_>) -> Option<(String, u64)> {
    node_from_json(value.to_str()?)
}

fn as_pinned(value: &Value<'_>) -> Option<bool> {
    match value.to_scalar()? {
        ScalarValue::Boolean(pinned) => Some(*pinned),
        _ => None,
    }
}

fn read(doc: &AutoCommit, obj: &ObjId) -> LinkDefaults {
    let value = |key: &str| doc.get(obj, key).ok().flatten().map(|(value, _)| value);
    let count = value(LIMIT).and_then(|v| as_limit(&v));
    let node = value(NODE).and_then(|v| as_node(&v)).filter(|(_, beside)| Some(*beside) == count);
    LinkDefaults {
        limit: match (node, count) {
            (Some((node, beside)), _) => StartLimit::UpTo { node, beside },
            (None, Some(n)) => StartLimit::First(n),
            (None, None) => StartLimit::All,
        },
        pinned: value(PINNED).and_then(|v| as_pinned(&v)).unwrap_or(false),
    }
}

/// What manuscript `root`'s new links start from; what does not read, or a manuscript the
/// project does not have, is the plain start (all of it, live).
pub fn defaults(p: &Project, root: &str) -> LinkDefaults {
    manuscript_obj(p.doc(), root).map(|obj| read(p.doc(), &obj)).unwrap_or_default()
}

/// Set what manuscript `root`'s new links start from. Writes only what differs.
pub fn set(p: &mut Project, root: &str, want: &LinkDefaults) -> Result<(), NativeError> {
    let (count, node) = match &want.limit {
        StartLimit::All => (None, None),
        StartLimit::First(n) => (Some(*n), None),
        StartLimit::UpTo { node, beside } => (Some(*beside), Some(node_to_json(node, *beside))),
    };
    if count.is_some_and(|n| !is_limit(n)) {
        return Err(NativeError::Refused("a link reads the first 1 to 10,000 parts, or all".to_string()));
    }
    if node.as_deref().is_some_and(|json| node_from_json(json).is_none()) {
        return Err(NativeError::Refused("a link stops at a chapter or a scene".to_string()));
    }
    let obj = manuscript_obj(p.doc(), root).ok_or_else(|| NativeError::Refused(NO_MANUSCRIPT.to_string()))?;
    let have = read(p.doc(), &obj);
    if have.limit != want.limit {
        match count {
            Some(n) => p.doc.put(&obj, LIMIT, n).map_err(ProjectError::from)?,
            None if holds(p.doc(), &obj, LIMIT) => p.doc.delete(&obj, LIMIT).map_err(ProjectError::from)?,
            None => {}
        }
        match node {
            Some(json) => p.doc.put(&obj, NODE, json).map_err(ProjectError::from)?,
            None if holds(p.doc(), &obj, NODE) => p.doc.delete(&obj, NODE).map_err(ProjectError::from)?,
            None => {}
        }
    }
    match want.pinned {
        true if !have.pinned => p.doc.put(&obj, PINNED, true).map_err(ProjectError::from)?,
        false if holds(p.doc(), &obj, PINNED) => p.doc.delete(&obj, PINNED).map_err(ProjectError::from)?,
        _ => {}
    }
    Ok(())
}

/// Carry onto `fresh` (the server's copy) what `ours` changed since `base`, the state both
/// last shared, each of the two on its own; one changed on both sides keeps the server's.
pub fn carry(base: &Project, ours: &Project, fresh: &mut Project) -> Result<(), NativeError> {
    fresh.change(|fresh| {
        for root in ours.manuscripts().keys().map(NodeId::as_str) {
            if manuscript_obj(fresh.doc(), root).is_none() {
                continue;
            }
            let (was, now, theirs) = (defaults(base, root), defaults(ours, root), defaults(fresh, root));
            let want = LinkDefaults {
                limit: if theirs.limit == was.limit { now.limit } else { theirs.limit.clone() },
                pinned: if theirs.pinned == was.pinned { now.pinned } else { theirs.pinned },
            };
            if want != theirs {
                set(fresh, root, &want)?;
            }
        }
        Ok(())
    })
}

/// The keys `after` holds a value for that `before` did not and that breaks this module's
/// format, as `(manuscript, key)` ([`super::check_push`]).
pub(super) fn bad_writes(before: &AutoCommit, after: &AutoCommit) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    let Some(all) = get_obj(after, &ROOT, "manuscripts") else { return bad };
    for root in after.keys(&all) {
        let Some(obj) = get_obj(after, &all, &root) else { continue };
        let was = manuscript_obj(before, &root);
        for key in [LIMIT, NODE, PINNED] {
            let old: Vec<ObjId> = was
                .as_ref()
                .and_then(|was| before.get_all(was, key).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|(_, op)| op)
                .collect();
            let reads = |value: &Value<'_>| match key {
                LIMIT => as_limit(value).is_some(),
                NODE => as_node(value).is_some(),
                _ => as_pinned(value).is_some(),
            };
            let values = after.get_all(&obj, key).unwrap_or_default();
            if values.iter().any(|(value, op)| !old.contains(op) && !reads(value)) {
                bad.push((root.clone(), key.to_string()));
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests;
