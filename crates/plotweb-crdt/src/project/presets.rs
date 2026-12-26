//! The project's text presets, in the project document (the format, its states and its rules
//! are [`plotweb_common::text_preset`]'s, pure).
//!
//! One key per preset on `meta`, `preset:{id}`, a JSON string: never one object or one list,
//! so presets made or edited on two devices at once all land. Additive, so `ROOT.schema` stays
//! 1. Every build that reads projects leaves them alone: it writes the keys of `meta` it knows
//! one by one ([`Project::set_meta`]), and a rescue, a restore, a draft and a fold-back start
//! from the project they are made on (tests here and in the client's `local_book`).
//!
//! Not a manuscript's typography, which older builds write back whole.
//!
//! A change of the list is an edit of the project, but no checkpoint records it and no restore
//! touches it: an old version is shown in today's presets, as in today's typography.
//! [`set`] is the only writer; nothing in the app calls it yet.

use automerge::{AutoCommit, ObjId, ROOT, ReadDoc, transaction::Transactable};

use plotweb_common::text_preset::{KEY_PREFIX, Looks, MOST, MOST_AFTER_A_PUSH, Preset, check};

use super::native::NativeError;
use super::{Project, ProjectError, get_obj};

/// The project's presets, as they are listed. What does not read is left out.
pub fn list(p: &Project) -> Vec<Preset> {
    let Some(meta) = get_obj(p.doc(), &ROOT, "meta") else { return Vec::new() };
    let mut all: Vec<Preset> = keys(p.doc(), &meta)
        .into_iter()
        .filter_map(|key| {
            let (value, _) = p.doc().get(&meta, key.as_str()).ok().flatten()?;
            Preset::read(key.strip_prefix(KEY_PREFIX)?, value.to_str()?)
        })
        .collect();
    all.sort_by(|a, b| (a.order, &a.id).cmp(&(b.order, &b.id)));
    all
}

/// How the text of each preset looks, by id: what a surface that shows text needs.
pub fn looks(p: &Project) -> Looks {
    list(p).into_iter().map(|preset| (preset.id, preset.look)).collect()
}

/// Store `preset`, new or changed. Writes only what differs.
pub fn set(p: &mut Project, preset: &Preset) -> Result<(), NativeError> {
    let (key, value) = (format!("{KEY_PREFIX}{}", preset.id), preset.write());
    check(&preset.id, &value).map_err(|why| NativeError::Refused(format!("this preset cannot be kept: {why}")))?;
    let meta = get_obj(p.doc(), &ROOT, "meta")
        .ok_or_else(|| NativeError::Refused("this project has no settings to keep a preset in".into()))?;
    let held = p.doc().get_all(&meta, key.as_str()).unwrap_or_default();
    if held.is_empty() && keys(p.doc(), &meta).len() >= MOST {
        return Err(NativeError::Refused(format!("a project has at most {MOST} presets")));
    }
    if matches!(held.as_slice(), [(was, _)] if was.to_str() == Some(&value)) {
        return Ok(());
    }
    p.doc.put(&meta, key, value).map_err(ProjectError::from)?;
    Ok(())
}

fn keys(doc: &AutoCommit, meta: &ObjId) -> Vec<String> {
    doc.keys(meta).filter(|k| k.starts_with(KEY_PREFIX)).collect()
}

/// What is wrong with the presets `after` holds and `before` did not, as `(id, why)`
/// ([`super::check_push`]).
pub(super) fn bad_writes(before: &AutoCommit, after: &AutoCommit) -> Vec<(String, &'static str)> {
    let mut bad = Vec::new();
    let Some(meta) = get_obj(after, &ROOT, "meta") else { return bad };
    let was = get_obj(before, &ROOT, "meta");
    let old = |key: &str| -> Vec<ObjId> {
        was.as_ref()
            .and_then(|was| before.get_all(was, key).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(_, op)| op)
            .collect()
    };
    let all = keys(after, &meta);
    let mut fresh = None;
    for key in &all {
        let (id, old) = (&key[KEY_PREFIX.len()..], old(key));
        if old.is_empty() {
            fresh = Some(id);
        }
        let values = after.get_all(&meta, key.as_str()).unwrap_or_default();
        let wrong = values
            .iter()
            .filter(|(_, op)| !old.contains(op))
            .find_map(|(value, _)| value.to_str().map_or(Err("it is not a text"), |json| check(id, json)).err());
        bad.extend(wrong.map(|why| (id.to_string(), why)));
    }
    if let Some(id) = fresh.filter(|_| all.len() > MOST_AFTER_A_PUSH) {
        bad.push((id.to_string(), "there are too many"));
    }
    bad
}

#[cfg(test)]
mod tests;
