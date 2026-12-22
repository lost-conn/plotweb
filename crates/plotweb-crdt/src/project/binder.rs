//! The binder's writes (phase P, P7c; `docs/phase-p7-binder.md` §1).
//!
//! The binder is one tree of manuscripts and notes. Its edits are the tree's own
//! operations ([`Project::create_at`], [`Project::move_to`], [`Project::set_fields`],
//! [`Project::delete_subtree`], [`Project::restore`]); this module adds only what the
//! binder means by them, so the same code can run on any replica:
//!
//! - **Body names at creation** ([`body_for_new`], §2.1): `chapter:{id}` directly under a
//!   manuscript root, `note:{id}` anywhere in the notes tree (a nested note included, so
//!   a notes tree stays expressible as the legacy notes), `node:{id}` anywhere else in a
//!   manuscript (a nested scene, a chapter-local note). Every node the binder makes has a body from its first
//!   write, so the binder never makes a bodiless node, and a book whose author only does
//!   flat things stays flat. The only later naming is [`super::native::ensure_body`]'s
//!   `note:{id}`, the same name the server's REST note write gives: a node is never named
//!   two different ways.
//! - **Roles** (decision 3 of 2026-12-09, Q1 of P7): a node made inside a manuscript
//!   takes `default_role(levels, depth)`; a move never changes a role, except that a node
//!   with **no** role that comes to be included takes the role of its new depth, in the
//!   same change ([`move_node`], the mockup's `move()`). The same rule runs whenever nodes
//!   come to be included: a move (the whole moved subtree), an include
//!   ([`set_excluded`]`(false)`, on the node or an ancestor) and a restore, so an included
//!   node always has a role and opens in the chapter editor. A role cannot be taken off an
//!   included node ([`set_role`]); [`move_back`] (Undo) takes back the roles its move gave.
//!   The level stack is the author's ([`set_levels`]): nothing rewrites it on a nest.
//! - **Numbering** ([`numerals`]): included, numbered nodes counted per role in reading
//!   order, across the manuscript or restarting under each parent.
//!
//! Every function here is one step meant to run inside [`super::native::apply`] (one
//! [`Project::change`] with the link relink), so a compound edit ("move in and take a
//! role") lands whole or not at all.

use std::collections::{BTreeMap, HashMap};

use plotweb_common::tree::{
    self, Kind, ManuscriptMeta, NOTES_ROOT, NodeId, NodeRecord, Numbering, Role, Tree,
};

use super::Project;
use super::native::NativeError;

/// What the binder calls a node it cannot find (or one it may not touch that way).
pub const NO_NODE: &str = "that item is not in this project";

fn node(id: &str) -> NodeId {
    NodeId::from(id)
}

/// The manuscript root `id` belongs to (itself, for a root), if it is in one.
pub fn manuscript_of(tree: &Tree, id: &str) -> Option<NodeId> {
    tree.root_of(id).filter(|root| {
        !root.is_reserved()
            && tree
                .record(root.as_str())
                .is_some_and(|r| r.kind == Kind::Manuscript)
    })
}

/// The level stack of manuscript `root` (empty when it has no settings).
pub fn levels_of(p: &Project, root: &NodeId) -> Vec<String> {
    p.manuscripts()
        .get(root)
        .map(|m| m.levels.clone())
        .unwrap_or_default()
}

/// The body document a node the binder makes as `id` under `parent` is given (§2.1).
pub fn body_for_new(tree: &Tree, parent: &str, id: &str) -> String {
    let in_notes = parent == NOTES_ROOT
        || tree.root_of(parent).is_some_and(|root| root.as_str() == NOTES_ROOT);
    if in_notes {
        format!("note:{id}")
    } else if tree
        .record(parent)
        .is_some_and(|r| r.kind == Kind::Manuscript)
    {
        format!("chapter:{id}")
    } else {
        format!("node:{id}")
    }
}

/// What a new node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewNode {
    /// A part of the manuscript (chapter, scene, part…): inside a manuscript it takes
    /// the role of its depth from the level stack. Made in the notes it is a note.
    Section,
    /// A role-less note. Made inside a manuscript it is **excluded** (decision 4's
    /// chapter-local note, §1.7): it shows there, dashed, and never counts.
    Note,
}

/// Make node `id` titled `title` at `index` among `parent`'s children (`parent`: a node
/// id, a manuscript root, or [`NOTES_ROOT`]), with its body named (see the module docs).
/// Returns the role it took.
pub fn create(
    p: &mut Project,
    id: &str,
    title: &str,
    parent: &str,
    index: usize,
    what: NewNode,
) -> Result<Option<Role>, NativeError> {
    let tree = p.tree();
    if parent != NOTES_ROOT && !tree.is_live(parent) {
        return Err(NativeError::Refused(NO_NODE.to_string()));
    }
    let manuscript = if parent == NOTES_ROOT { None } else { manuscript_of(&tree, parent) };
    let mut record = NodeRecord::new(id, Kind::Node);
    record.title = title.to_string();
    record.body = Some(body_for_new(&tree, parent, id));
    match (manuscript, what) {
        (Some(root), NewNode::Section) => {
            let depth = tree.depth(parent).unwrap_or(0) + 1;
            record.role = tree::default_role(&levels_of(p, &root), depth);
        }
        (Some(_), NewNode::Note) => record.excluded = true,
        (None, _) => {}
    }
    let role = record.role.clone();
    p.create_at(record, &node(parent), index)?;
    Ok(role)
}

/// What a binder move did, for the author to be told (§1.6).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// Counted as manuscript text before and after the move.
    pub was_included: bool,
    pub now_included: bool,
    /// The manuscript it was in before (included or not), and is in now.
    pub from_manuscript: Option<NodeId>,
    pub to_manuscript: Option<NodeId>,
    /// The role it took on entering the manuscript (it had none).
    pub role_taken: Option<Role>,
    /// Every node of the moved subtree (it included) that took a role on entering, with
    /// the role: what [`move_back`] takes back.
    pub roles_given: Vec<(NodeId, Role)>,
    /// It came out of the trash.
    pub restored: bool,
}

/// Move `id` to `index` among `parent`'s children (counted without it). Refused before
/// anything is written if [`tree::validate_move`] refuses it
/// (`ProjectError::Move(why)`). A node with no role that becomes included takes the role
/// of its new depth, in the same change; any other role is kept (decision 3). Moving a
/// trashed node to a live parent restores it there.
pub fn move_node(p: &mut Project, id: &str, parent: &str, index: usize) -> Result<Moved, NativeError> {
    let before = p.tree();
    let record = before
        .record(id)
        .cloned()
        .ok_or_else(|| NativeError::Refused(NO_NODE.to_string()))?;
    let mut moved = Moved {
        was_included: before.included(id),
        from_manuscript: manuscript_of(&before, id),
        restored: before.is_deleted(id),
        ..Default::default()
    };
    p.move_to(&node(id), &node(parent), index)?;
    let after = p.tree();
    moved.now_included = after.included(id);
    moved.to_manuscript = manuscript_of(&after, id);
    let given = give_roles(p, id)?;
    if record.role.is_none() {
        moved.role_taken = given.iter().find(|(n, _)| n.as_str() == id).map(|(_, r)| r.clone());
    }
    moved.roles_given = given;
    Ok(moved)
}

/// Every role-less node of `id`'s subtree (itself included) that is included now takes
/// the role of its depth from its manuscript's level stack (the role-on-entry rule). What
/// was given. Nothing when `id` is not in a manuscript, or the stack names no role.
fn give_roles(p: &mut Project, id: &str) -> Result<Vec<(NodeId, Role)>, NativeError> {
    let tree = p.tree();
    let Some(root) = manuscript_of(&tree, id) else { return Ok(Vec::new()) };
    let levels = levels_of(p, &root);
    let mut given = Vec::new();
    for n in tree.subtree(id) {
        let Some(record) = tree.record(n.as_str()) else { continue };
        if record.kind != Kind::Node || record.role.is_some() || !tree.included(n.as_str()) {
            continue;
        }
        let depth = tree.depth(n.as_str()).unwrap_or(1);
        if let Some(role) = tree::default_role(&levels, depth) {
            p.set_fields(&n, |r| r.role = Some(role.clone()))?;
            given.push((n, role));
        }
    }
    Ok(given)
}

/// Undo a binder move: `id` back to `index` under `parent`, and the roles that move gave
/// (`roles_given`, [`Moved::roles_given`]) taken off again, in the same change
/// ([`take_back_roles`]).
pub fn move_back(
    p: &mut Project,
    id: &str,
    parent: &str,
    index: usize,
    roles_given: &[(NodeId, Role)],
) -> Result<Moved, NativeError> {
    let moved = move_node(p, id, parent, index)?;
    take_back_roles(p, roles_given)?;
    Ok(moved)
}

/// Take off the roles an edit gave (`given`), now that it is undone: only from a node
/// that still holds **the role it was given** (one the author changed since keeps its
/// new role) and that does not count (an included node keeps one, [`set_role`]).
fn take_back_roles(p: &mut Project, given: &[(NodeId, Role)]) -> Result<(), NativeError> {
    let tree = p.tree();
    for (n, role) in given {
        let still = tree.record(n.as_str()).is_some_and(|r| r.role.as_ref() == Some(role));
        if still && !tree.included(n.as_str()) {
            p.set_fields(n, |r| r.role = None)?;
        }
    }
    Ok(())
}

/// `id` to the end of the notes root: "Cut to notes". Keeps its role and `numbered`.
pub fn cut_to_notes(p: &mut Project, id: &str) -> Result<Moved, NativeError> {
    move_node(p, id, NOTES_ROOT, usize::MAX)
}

/// A move to where `id` already is: a fresh location, so a recovered node stops being
/// recovered ("Keep here", §1.2).
pub fn keep_here(p: &mut Project, id: &str) -> Result<(), NativeError> {
    let tree = p.tree();
    let parent = tree
        .parent(id)
        .cloned()
        .ok_or_else(|| NativeError::Refused(NO_NODE.to_string()))?;
    let index = tree
        .children(parent.as_str())
        .iter()
        .position(|c| c.as_str() == id)
        .unwrap_or(usize::MAX);
    p.move_to(&node(id), &parent, index)?;
    Ok(())
}

/// A live node of the binder that is not a manuscript root.
fn live_node(tree: &Tree, id: &str) -> Result<NodeRecord, NativeError> {
    match tree.record(id) {
        Some(r) if tree.is_live(id) && r.kind == Kind::Node => Ok(r.clone()),
        _ => Err(NativeError::Refused(NO_NODE.to_string())),
    }
}

/// Exclude or include `id` (it stays where it is; its subtree follows). Only for nodes
/// inside a manuscript: a note is never included, so there is nothing to toggle (§1.7).
/// Including gives every role-less node that now counts (`id` and its subtree) the role
/// of its depth, in the same change.
pub fn set_excluded(p: &mut Project, id: &str, excluded: bool) -> Result<(), NativeError> {
    let tree = p.tree();
    live_node(&tree, id)?;
    if manuscript_of(&tree, id).is_none() {
        return Err(NativeError::Refused("only a part of a manuscript can be excluded".to_string()));
    }
    p.set_fields(&node(id), |r| r.excluded = excluded)?;
    if !excluded {
        give_roles(p, id)?;
    }
    Ok(())
}

/// What [`set_role`] says when asked to take the role off an included node.
pub const INCLUDED_NEEDS_ROLE: &str =
    "a part that counts needs a role: exclude it or cut it to the notes first";

/// Give `id` a role (`None`: no role, which makes it open as a note). An included node
/// cannot be left without one ([`INCLUDED_NEEDS_ROLE`]).
pub fn set_role(p: &mut Project, id: &str, role: Option<&str>) -> Result<(), NativeError> {
    let tree = p.tree();
    live_node(&tree, id)?;
    if role.is_none() && tree.included(id) {
        return Err(NativeError::Refused(INCLUDED_NEEDS_ROLE.to_string()));
    }
    let role = role.map(|r| Role(r.to_string()));
    p.set_fields(&node(id), |r| r.role = role)?;
    Ok(())
}

/// Whether `id` takes part in its manuscript's numbering.
pub fn set_numbered(p: &mut Project, id: &str, numbered: bool) -> Result<(), NativeError> {
    live_node(&p.tree(), id)?;
    p.set_fields(&node(id), |r| r.numbered = numbered)?;
    Ok(())
}

/// A new title for any live node (a manuscript root included).
pub fn rename(p: &mut Project, id: &str, title: &str) -> Result<(), NativeError> {
    if !p.tree().is_live(id) {
        return Err(NativeError::Refused(NO_NODE.to_string()));
    }
    p.set_fields(&node(id), |r| r.title = title.to_string())?;
    Ok(())
}

/// Fold or unfold any live node's row (synced, like a note's `collapsed`).
pub fn set_collapsed(p: &mut Project, id: &str, collapsed: bool) -> Result<(), NativeError> {
    if !p.tree().is_live(id) {
        return Err(NativeError::Refused(NO_NODE.to_string()));
    }
    p.set_fields(&node(id), |r| r.facets.collapsed = collapsed)?;
    Ok(())
}

/// `id` and everything under it to the trash (nothing is removed: [`restore`]). A
/// manuscript root too (P9d, §3.2): the whole manuscript goes, as one trash loc with its
/// `took`, and [`restore`] puts it back in its old place among the manuscripts. The
/// last manuscript may go: the project then has none until one is made or restored.
pub fn delete(p: &mut Project, id: &str) -> Result<(), NativeError> {
    let tree = p.tree();
    if !is_live_manuscript(&tree, id) {
        live_node(&tree, id)?;
    }
    p.delete_subtree(&node(id))?;
    Ok(())
}

/// Whether `id` is a manuscript root that is not in the trash.
fn is_live_manuscript(tree: &Tree, id: &str) -> bool {
    tree.is_live(id) && tree.record(id).is_some_and(|r| r.kind == Kind::Manuscript)
}

/// What [`create_manuscript`] says to a level stack with no level in it.
pub const NO_LEVELS: &str = "a manuscript needs at least one level";

/// A level stack as the binder stores one: names trimmed, empty ones and repeats
/// dropped, at least one ([`NO_LEVELS`]).
fn clean_levels(levels: &[String]) -> Result<Vec<String>, NativeError> {
    let mut clean: Vec<String> = Vec::new();
    for name in levels {
        let name = name.trim();
        if !name.is_empty() && !clean.iter().any(|c| c == name) {
            clean.push(name.to_string());
        }
    }
    if clean.is_empty() {
        return Err(NativeError::Refused(NO_LEVELS.to_string()));
    }
    Ok(clean)
}

/// Make manuscript `id` titled `title` (phase P, P9d; `docs/phase-p9-manuscripts.md`
/// §3.1), at the end of the manuscripts (they are listed in the order they were made),
/// with settings `meta`: its level stack cleaned as [`set_levels`] cleans one (and
/// refused without a level), a page level the stack does not name dropped to the
/// default. One change, the root and its settings together ([`Project::create_manuscript`]),
/// and **no body**: front matter is written to the root later, as now. The caller
/// copies `meta` from the manuscript the author is in (level stack, numbering, page
/// level, scene titles, typography), so a second novel starts like the first.
pub fn create_manuscript(p: &mut Project, id: &str, title: &str, meta: &ManuscriptMeta) -> Result<(), NativeError> {
    let mut meta = meta.clone();
    meta.levels = clean_levels(&meta.levels)?;
    if meta.page_level.as_ref().is_some_and(|l| !meta.levels.contains(l)) {
        meta.page_level = None;
    }
    let id = node(id);
    let pos = p
        .tree()
        .plan_insert(tree::MANUSCRIPTS_ROOT, usize::MAX, &id, &p.salt())
        .ok_or(super::ProjectError::NoRoom)?;
    p.create_manuscript(&id, title, &meta, pos)?;
    Ok(())
}

/// What a [`restore`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    /// Where it went.
    pub to: NodeId,
    /// The roles it gave (roles on entry), what [`delete_back`] takes back.
    pub roles_given: Vec<(NodeId, Role)>,
}

/// Take `id` (held by the trash directly) back to where it was deleted from, or the
/// end of the notes if that place is gone. Roles on entry apply: a role-less node that
/// counts again takes one.
pub fn restore(p: &mut Project, id: &str) -> Result<Restored, NativeError> {
    let to = p.restore(&node(id))?;
    let roles_given = give_roles(p, id)?;
    Ok(Restored { to, roles_given })
}

/// Undo a restore (by Restore, or by a drag out of the trash): `id` back to the trash,
/// and the roles the restore gave (`roles_given`) taken off again, in the same change
/// ([`take_back_roles`]).
pub fn delete_back(p: &mut Project, id: &str, roles_given: &[(NodeId, Role)]) -> Result<(), NativeError> {
    delete(p, id)?;
    take_back_roles(p, roles_given)
}

/// Manuscript `root`'s level stack. Names are trimmed; empty ones and repeats are
/// dropped; at least one is required. Changing the stack re-roles nothing.
pub fn set_levels(p: &mut Project, root: &str, levels: &[String]) -> Result<(), NativeError> {
    let tree = p.tree();
    if !tree.record(root).is_some_and(|r| r.kind == Kind::Manuscript) {
        return Err(NativeError::Refused("not a manuscript".to_string()));
    }
    let clean = clean_levels(levels)?;
    let mut meta = p.manuscripts().remove(&node(root)).unwrap_or_default();
    if meta.levels != clean {
        meta.levels = clean;
        p.set_manuscript_meta(&node(root), &meta)?;
    }
    Ok(())
}

/// Manuscript `root`'s numbering rule.
pub fn set_numbering(p: &mut Project, root: &str, numbering: Numbering) -> Result<(), NativeError> {
    if !p.tree().record(root).is_some_and(|r| r.kind == Kind::Manuscript) {
        return Err(NativeError::Refused("not a manuscript".to_string()));
    }
    let mut meta = p.manuscripts().remove(&node(root)).unwrap_or_default();
    if meta.numbering != numbering {
        meta.numbering = numbering;
        p.set_manuscript_meta(&node(root), &meta)?;
    }
    Ok(())
}

/// The level that starts a new page for manuscript `root`'s readers: one of its stack's
/// names, or `None` for the default ([`tree::page_level`]).
pub fn set_page_level(p: &mut Project, root: &str, level: Option<&str>) -> Result<(), NativeError> {
    if !p.tree().record(root).is_some_and(|r| r.kind == Kind::Manuscript) {
        return Err(NativeError::Refused("not a manuscript".to_string()));
    }
    let mut meta = p.manuscripts().remove(&node(root)).unwrap_or_default();
    if let Some(name) = level
        && !meta.levels.iter().any(|l| l == name)
    {
        return Err(NativeError::Refused(format!("{name} is not in the level stack")));
    }
    if meta.page_level.as_deref() != level {
        meta.page_level = level.map(str::to_string);
        p.set_manuscript_meta(&node(root), &meta)?;
    }
    Ok(())
}

/// Whether manuscript `root`'s readers see the titles of what flows inside a page.
pub fn set_show_titles(p: &mut Project, root: &str, show: bool) -> Result<(), NativeError> {
    if !p.tree().record(root).is_some_and(|r| r.kind == Kind::Manuscript) {
        return Err(NativeError::Refused("not a manuscript".to_string()));
    }
    let mut meta = p.manuscripts().remove(&node(root)).unwrap_or_default();
    if meta.show_titles != show {
        meta.show_titles = show;
        p.set_manuscript_meta(&node(root), &meta)?;
    }
    Ok(())
}

/// The numbers of manuscript `root`'s nodes: every **included** node with a role and
/// `numbered` set, counted per role in reading order, across the whole manuscript
/// ([`Numbering::Continuous`]) or restarting under each parent ([`Numbering::PerParent`]).
/// A node cut to the notes or excluded has no number, and the numbers after it close up.
pub fn numerals(tree: &Tree, root: &str, meta: &ManuscriptMeta) -> BTreeMap<NodeId, u32> {
    let mut out = BTreeMap::new();
    let mut counters: HashMap<(Option<NodeId>, String), u32> = HashMap::new();
    for section in tree.sections(root, &meta.levels) {
        if section.depth == 0 {
            continue;
        }
        let Some(record) = tree.record(section.id.as_str()) else { continue };
        let (Some(role), true) = (&record.role, record.numbered) else { continue };
        let scope = match meta.numbering {
            Numbering::Continuous => None,
            Numbering::PerParent => tree.parent(section.id.as_str()).cloned(),
        };
        let n = counters.entry((scope, role.0.clone())).or_insert(0);
        *n += 1;
        out.insert(section.id.clone(), *n);
    }
    out
}

/// Every included node of manuscript `root` (its subtree in reading order), with
/// whether it is a section that names a body: what the manuscript view counts.
pub fn role_counts(tree: &Tree, root: &str, meta: &ManuscriptMeta) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for section in tree.sections(root, &meta.levels) {
        if section.depth == 0 {
            continue;
        }
        let Some(role) = tree.record(section.id.as_str()).and_then(|r| r.role.clone()) else {
            continue;
        };
        match out.iter_mut().find(|(r, _)| *r == role.0) {
            Some((_, n)) => *n += 1,
            None => out.push((role.0, 1)),
        }
    }
    // The stack's order first, then any role it does not name.
    out.sort_by_key(|(r, _)| meta.levels.iter().position(|l| l == r).unwrap_or(usize::MAX));
    out
}

#[cfg(test)]
mod tests;
