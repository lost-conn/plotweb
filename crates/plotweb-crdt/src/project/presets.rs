//! The project's text presets, in the project document (the format, its states and its rules
//! are [`plotweb_common::text_preset`]'s, pure).
//!
//! One key per preset on `meta`, `preset:{id}`, a JSON string: never one object or one list,
//! so presets made or edited on two devices at once all land. Additive, so `ROOT.schema` stays
//! 1. Every build that reads projects leaves them alone: it writes the keys of `meta` it knows
//! one by one ([`Project::set_meta`]), and a restore, a draft and a fold-back start from the
//! project they are made on. So does an older build's rescue after a refused push, which keeps
//! the server's list; this one's carries the edits made here ([`carry`]).
//!
//! Not a manuscript's typography, which older builds write back whole.
//!
//! A change of the list is an edit of the project, but no checkpoint records it and no restore
//! touches it: an old version is shown in today's presets, as in today's typography.
//! The writers are the functions here ([`add`], [`change`], [`shift`], [`remove`],
//! [`put_back`], [`carry`]), and each preset goes through [`set`]. What an edit does when
//! another device got there first is in [`plotweb_common::text_preset::list`].

use automerge::{AutoCommit, ObjId, ROOT, ReadDoc, transaction::Transactable};

use plotweb_common::text_preset::list::{self as edits, Change, Clash};
use plotweb_common::text_preset::{KEY_PREFIX, Look, Looks, MOST, MOST_AFTER_A_PUSH, Preset, check};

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

fn set_all(p: &mut Project, list: &[Preset]) -> Result<(), NativeError> {
    list.iter().try_for_each(|preset| set(p, preset))
}

/// A new preset at the end of the list.
pub fn add(p: &mut Project, id: &str, name: &str, look: Look) -> Result<(), NativeError> {
    let held = list(p);
    let next = edits::with_new(&held, id, name, look);
    // The new one first: with no room for it nothing is written.
    next.iter().rev().try_for_each(|preset| set(p, preset))
}

/// Change one field of the preset `id` as it is held now. `false`: there is none any more.
pub fn change(p: &mut Project, id: &str, change: Change) -> Result<bool, NativeError> {
    let Some(mut preset) = list(p).into_iter().find(|preset| preset.id == id) else { return Ok(false) };
    change.on(&mut preset);
    set(p, &preset).map(|()| true)
}

/// The preset `id` one place up or down.
pub fn shift(p: &mut Project, id: &str, up: bool) -> Result<(), NativeError> {
    let next = edits::moved(&list(p), id, up);
    set_all(p, &next)
}

/// Take the preset `id` off the list, and give it back for [`put_back`]. No text is touched:
/// a passage that names it keeps its mark and shows as normal text.
pub fn remove(p: &mut Project, id: &str) -> Result<Option<Preset>, NativeError> {
    let Some(preset) = list(p).into_iter().find(|preset| preset.id == id) else { return Ok(None) };
    delete(p, id)?;
    Ok(Some(preset))
}

fn delete(p: &mut Project, id: &str) -> Result<(), NativeError> {
    if let Some(meta) = get_obj(p.doc(), &ROOT, "meta") {
        p.doc.delete(&meta, format!("{KEY_PREFIX}{id}")).map_err(ProjectError::from)?;
    }
    Ok(())
}

/// Undo [`remove`]: the same id, so its passages are in it again. One that has come back
/// meanwhile (an edit of another device outlives a delete) stays as it is.
pub fn put_back(p: &mut Project, preset: &Preset) -> Result<(), NativeError> {
    if list(p).iter().any(|held| held.id == preset.id) { Ok(()) } else { set(p, preset) }
}

/// Carry onto `fresh` (the server's copy) what `ours` changed since `base`, the state both
/// last shared, and say what could not be ([`edits::carry`]).
pub fn carry(base: &Project, ours: &Project, fresh: &mut Project) -> Result<Vec<Clash>, NativeError> {
    let (was, mine, theirs) = (list(base), list(ours), list(fresh));
    if was == mine {
        return Ok(Vec::new());
    }
    let (next, clashes) = edits::carry(&was, &mine, &theirs);
    fresh.change(|fresh| {
        for gone in theirs.iter().filter(|p| !next.iter().any(|n| n.id == p.id)) {
            delete(fresh, &gone.id)?;
        }
        set_all(fresh, &next)
    })?;
    Ok(clashes)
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
