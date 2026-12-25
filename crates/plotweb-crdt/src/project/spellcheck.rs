//! Whether a manuscript's text is spellchecked, in the project document.
//!
//! One key on the manuscript's own settings map, `manuscripts.{root}`, beside the new
//! links' defaults ([`super::link_defaults`]) and like them no part of
//! [`plotweb_common::tree::ManuscriptMeta`]:
//!
//! - `spellcheck`: `false` = its text is not spellchecked; absent = it is. Turning it on
//!   again removes the key, so a manuscript never asked and one turned back on read the
//!   same.
//!
//! Optional and additive, so `ROOT.schema` stays 1 and an older build leaves it as it is.
//! The only writers are [`set`] (the author's switch), [`carry`] (the 409 rescue) and
//! [`super::duplicate`] (a draft takes it). No reading surface, checkpoint or
//! [`super::check_legacy`] reads it, and a push of nothing but it is no edit of the
//! project ([`super::goal::moved_only_bookkeeping`]). **Frozen format**: the key and its
//! shape (what `check_push` holds a push to).

use automerge::{AutoCommit, ObjId, ROOT, ReadDoc, ScalarValue, Value, transaction::Transactable};

use plotweb_common::tree::NodeId;

use super::goal::{NO_MANUSCRIPT, holds, manuscript_obj};
use super::native::NativeError;
use super::{Project, ProjectError, get_obj};

const KEY: &str = "spellcheck";

/// Whether a key of a manuscript's map is this module's.
pub(super) fn is_key(key: &str) -> bool {
    key == KEY
}

fn as_bool(value: &Value<'_>) -> Option<bool> {
    match value.to_scalar()? {
        ScalarValue::Boolean(on) => Some(*on),
        _ => None,
    }
}

/// Whether manuscript `root` is spellchecked: unless it says `false`. What does not read,
/// or a manuscript the project does not have, is on.
pub fn on(p: &Project, root: &str) -> bool {
    let Some(obj) = manuscript_obj(p.doc(), root) else { return true };
    p.doc().get(&obj, KEY).ok().flatten().and_then(|(value, _)| as_bool(&value)).unwrap_or(true)
}

/// Turn manuscript `root`'s spellcheck on or off. Writes only what differs.
pub fn set(p: &mut Project, root: &str, want: bool) -> Result<(), NativeError> {
    let obj = manuscript_obj(p.doc(), root).ok_or_else(|| NativeError::Refused(NO_MANUSCRIPT.to_string()))?;
    let have = on(p, root);
    if !want && have {
        p.doc.put(&obj, KEY, false).map_err(ProjectError::from)?;
    } else if want && holds(p.doc(), &obj, KEY) {
        p.doc.delete(&obj, KEY).map_err(ProjectError::from)?;
    }
    Ok(())
}

/// Carry onto `fresh` (the server's copy) what `ours` changed since `base`, the state both
/// last shared.
pub fn carry(base: &Project, ours: &Project, fresh: &mut Project) -> Result<(), NativeError> {
    fresh.change(|fresh| {
        for root in ours.manuscripts().keys().map(NodeId::as_str) {
            if manuscript_obj(fresh.doc(), root).is_none() {
                continue;
            }
            let now = on(ours, root);
            if now != on(base, root) && on(fresh, root) != now {
                set(fresh, root, now)?;
            }
        }
        Ok(())
    })
}

/// The manuscripts `after` holds a value for that `before` did not and that is no boolean
/// ([`super::check_push`]).
pub(super) fn bad_writes(before: &AutoCommit, after: &AutoCommit) -> Vec<String> {
    let mut bad = Vec::new();
    let Some(all) = get_obj(after, &ROOT, "manuscripts") else { return bad };
    for root in after.keys(&all) {
        let Some(obj) = get_obj(after, &all, &root) else { continue };
        let old: Vec<ObjId> = manuscript_obj(before, &root)
            .and_then(|was| before.get_all(&was, KEY).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(_, op)| op)
            .collect();
        let values = after.get_all(&obj, KEY).unwrap_or_default();
        if values.iter().any(|(value, op)| !old.contains(op) && as_bool(value).is_none()) {
            bad.push(root.clone());
        }
    }
    bad
}

#[cfg(test)]
mod tests;
