//! The scene card's one write (phase P, P8a; `docs/phase-p8-scene-card.md` §2.7).
//!
//! [`set`] edits a node's card ([`plotweb_common::tree::Card`]) and its *When* (the
//! `span`/`relative` facets) as one step, meant to run inside
//! [`super::native::apply`] (one [`Project::change`] with the relink), like every other
//! native write: the client's (`local_project::set_card`, P8b) and any the server makes.
//! **No REST route writes a card**: it reaches the server by sync, where `check_push`
//! holds it to the same value rules. The agent may not write one (`agent_may`).
//!
//! Only fields the patch changes are written, each as its own key, so concurrent edits
//! of different fields, or of different cast members, all land (§2.8).

use plotweb_common::tree::cards::{self, MAX_STATUS_LEN, MAX_SYNOPSIS_CHARS};
use plotweb_common::tree::{self, NodeId};
use plotweb_common::{RelativeTime, TimeSpan};

use super::Project;
use super::native::{NativeError, is_note};

/// The node has no card to write: it is not a live node with a role (a note, a
/// manuscript root, something in the trash or unknown).
pub const NO_CARD: &str = "only a live section with a role has a scene card";
/// A POV, setting or cast member that is not a note (or is the scene itself).
pub const NOT_A_NOTE: &str = "a scene card can name only a note";
/// A synopsis longer than [`MAX_SYNOPSIS_CHARS`].
pub const SYNOPSIS_TOO_LONG: &str = "a synopsis is at most 2,000 characters";
/// A status key longer than [`MAX_STATUS_LEN`], or one the project's list does not have.
pub const UNKNOWN_STATUS: &str = "that status is not in the project's list";
/// A *When* placed against the scene itself, or a node the project does not have.
pub const BAD_RELATIVE: &str = "a scene can be placed in time only against another note or scene";

/// What [`set`] changes. Every field is "leave" (`None`), "clear" (`Some(None)`) or
/// "set" (`Some(Some(_))`), the shape of [`super::native::FacetPatch`]; the cast is
/// edited per member.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardPatch {
    pub pov: Option<Option<String>>,
    pub setting: Option<Option<String>>,
    /// Members to take off (each one's key is removed; one that is not on the card is
    /// nothing to do). Applied before [`CardPatch::cast_add`].
    pub cast_remove: Vec<String>,
    /// Members to put on, in this order, after the ones already on it. One already on
    /// the card keeps its place.
    pub cast_add: Vec<String>,
    pub status: Option<Option<String>>,
    /// An empty synopsis clears it. Setting one (even the text it has) settles a
    /// conflict between two devices' texts.
    pub synopsis: Option<Option<String>>,
    /// The *When*: the node's `span` facet.
    pub span: Option<Option<TimeSpan>>,
    /// The *When*: the node's `relative` facet ("after / before / during" a note or
    /// scene).
    pub relative: Option<Option<RelativeTime>>,
}

/// Edit node `id`'s card. Refuses, writing nothing, when the node is not live or has no
/// role ([`NO_CARD`]), a POV, setting or added cast member is not a note
/// ([`super::native::is_note`]: a live node that is not included, wherever it is filed,
/// and has no card of its own, so never a scene, excluded or cut) or is the node itself
/// ([`NOT_A_NOTE`]), the synopsis is over 2,000 characters, the
/// status is not in the project's list ([`Project::statuses`]), or the *When* is placed
/// against the node itself or a node the project does not have. Clearing a field or
/// removing a member never checks what it named (a trashed or vanished note can always
/// be taken off).
pub fn set(p: &mut Project, id: &str, patch: CardPatch) -> Result<(), NativeError> {
    let tree = p.tree();
    if !tree.is_live(id) || !cards::has_card(&tree, id) {
        return Err(NativeError::Refused(NO_CARD.to_string()));
    }
    let note = |target: &str| target != id && is_note(&tree, target) && !cards::has_card(&tree, target);
    for target in patch
        .pov
        .iter()
        .chain(patch.setting.iter())
        .flatten()
        .chain(patch.cast_add.iter())
    {
        if !note(target) {
            return Err(NativeError::Refused(NOT_A_NOTE.to_string()));
        }
    }
    let synopsis = patch.synopsis.map(|s| s.filter(|t| !t.is_empty()));
    if let Some(Some(text)) = &synopsis
        && text.chars().count() > MAX_SYNOPSIS_CHARS
    {
        return Err(NativeError::Refused(SYNOPSIS_TOO_LONG.to_string()));
    }
    if let Some(Some(key)) = &patch.status
        && (key.len() > MAX_STATUS_LEN || !p.statuses().iter().any(|s| s.key == *key))
    {
        return Err(NativeError::Refused(UNKNOWN_STATUS.to_string()));
    }
    if let Some(Some(rel)) = &patch.relative
        && (rel.note_id == id || !tree.contains(&rel.note_id))
    {
        return Err(NativeError::Refused(BAD_RELATIVE.to_string()));
    }

    // Cast orders: the project's next stamp counter, and always after this card's last
    // member, so the chips keep the order they were added in on every replica.
    let have = tree.record(id).map(|r| r.card.clone()).unwrap_or_default();
    let last = have
        .cast
        .values()
        .copied()
        .filter(|o| *o <= tree::MAX_COUNTER)
        .max();
    let mut next = p.next_stamp().counter.max(last.map_or(0, |o| o + 1));

    p.set_fields(&NodeId::from(id), |r| {
        let card = &mut r.card;
        if let Some(pov) = patch.pov {
            card.pov = pov.map(NodeId::from);
        }
        if let Some(setting) = patch.setting {
            card.setting = setting.map(NodeId::from);
        }
        for member in &patch.cast_remove {
            card.cast.remove(member.as_str());
        }
        for member in patch.cast_add {
            card.cast.entry(NodeId::from(member)).or_insert_with(|| {
                let order = next.min(tree::MAX_COUNTER);
                next += 1;
                order
            });
        }
        if let Some(status) = patch.status {
            card.status = status;
        }
        if let Some(text) = synopsis {
            card.synopsis = text;
            card.synopsis_also.clear();
        }
        if let Some(span) = patch.span {
            r.facets.span = span;
        }
        if let Some(relative) = patch.relative {
            r.facets.relative = relative;
        }
    })?;
    Ok(())
}

/// Store `list` as the project's status list (P8d; `docs/phase-p8-scene-card.md` §2.4,
/// decision Q2 (c)), whole: the list editor's one write, and the rescue's. Refuses,
/// writing nothing, a list [`cards::check_status_list`] refuses (a key empty, longer
/// than [`MAX_STATUS_LEN`] or there twice; labels are free), the rule the push check
/// holds a pushed list to. Writes nothing when the list stored already says exactly
/// this (one value, or none and `list` is the starting list), so opening the editor and
/// leaving it changes nothing; otherwise the write replaces every stored value, which is
/// what settles two devices' concurrent edits once the author has seen their union
/// ([`Project::statuses`]). A scene keeps its key whatever happens to the list: a
/// renamed status shows its new label on every scene at once, and a removed one shows
/// its key until the scene is given another.
pub fn set_statuses(p: &mut Project, list: &[cards::Status]) -> Result<(), NativeError> {
    cards::check_status_list(list).map_err(|why| NativeError::Refused(why.to_string()))?;
    let stored = p.status_values();
    let reads_as = |v: &String| serde_json::from_str::<Vec<cards::Status>>(v).ok();
    let unchanged = match stored.as_slice() {
        [] => list == cards::starting_statuses().as_slice(),
        [one] => reads_as(one).as_deref() == Some(list),
        _ => false,
    };
    if unchanged {
        return Ok(());
    }
    let json = serde_json::to_string(list).map_err(|e| NativeError::Refused(e.to_string()))?;
    p.put_statuses(&json)?;
    Ok(())
}

#[cfg(test)]
mod tests;
