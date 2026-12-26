//! *Duplicate as draft* (phase P, P9e; `docs/phase-p9-manuscripts.md` §4).
//!
//! One node, one home (decision 1), so reusing a manuscript's text is a copy: a new
//! manuscript holding the source's **whole subtree as it stands** (Q2 (b): every live
//! node under the root, included or not, in the same shape), the source's settings and
//! its root's own text. Not the trash, not scenes cut to the notes (they are notes now,
//! shared by every manuscript), not feedback, beta links or history (Q3 (a)).
//!
//! The server makes it (`plotweb-server`'s `routes::manuscripts::duplicate`), because only
//! the server is sure to hold every body: it [`plan`]s the copy under the project lock,
//! writes every new body document first (new documents, new lineage: §4.2), then runs
//! [`duplicate`] as **one** change. This module is that change and its plan; it reads no
//! body and writes none.
//!
//! What each copy carries (§4.1):
//!
//! - title, role (as it is, even one beyond the stack: decision 3), `numbered`,
//!   `excluded`, collapsed state and every other facet but `links`, which [`duplicate`]
//!   derives again from the copied text for the nodes written in the note editor (and
//!   [`super::native::apply`] relinks), as a device's save would;
//! - the scene card (status, POV, setting, cast, synopsis; its *When* is the facets);
//! - a body of its own, named after it by the binder's rule ([`body_name`]), if the
//!   source node has one;
//! - `source`: the node it was copied from ([`plotweb_common::tree::source`]).
//!
//! A card, a `relative` time or an `event_parent` naming a node **inside** the copied
//! manuscript (a chapter-local note, say) names that node's copy, so the draft stands on
//! its own; one naming anything else (a note of the project, *Ines Varga*) names the same
//! node, so her "Appears in" lists both drafts.

use std::collections::BTreeMap;

use plotweb_common::link_defaults::StartLimit;
use plotweb_common::tree::{
    self, Kind, MANUSCRIPTS_ROOT, ManuscriptMeta, ManuscriptSource, NodeId, NodeRecord, Tree,
};

use super::Project;
use super::native::{NativeError, edits_as_note, set_note_links};

/// The source is not a manuscript of the project (an unknown id, or a node that is not a
/// root).
pub const NOT_A_MANUSCRIPT: &str = "that is not a manuscript of this project";
/// The source is a manuscript in the trash: restore it first.
pub const IN_THE_TRASH: &str = "that manuscript is in the trash; restore it first";
/// The server's answer when the id a duplicate asked for is already used, other than for
/// this copy (shared with the client, which then mints a new id).
pub const ID_IN_USE: &str = "that id is already in use; nothing was copied";
/// The server's answer when the id a duplicate asked for is this manuscript's copy, made
/// by an earlier request and since moved to the trash (a 200 would open a manuscript that
/// is not shown). The client mints a new id.
pub const COPY_IN_THE_TRASH: &str = "that copy was made and is now in the trash; restore it from there";
/// The source changed between the plan and the change (the caller holds the project's
/// lock across both, so only a bug or a hostile document gets here).
pub const SOURCE_MOVED: &str = "the manuscript changed while it was being copied";

/// Why a manuscript cannot be copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanRefusal {
    /// [`NOT_A_MANUSCRIPT`].
    NotAManuscript,
    /// [`IN_THE_TRASH`].
    InTheTrash,
}

impl PlanRefusal {
    pub fn message(&self) -> &'static str {
        match self {
            PlanRefusal::NotAManuscript => NOT_A_MANUSCRIPT,
            PlanRefusal::InTheTrash => IN_THE_TRASH,
        }
    }
}

/// One body document to make for the copy: the source's text, under a new name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyCopy {
    /// The source node it is the text of (the root too).
    pub node: NodeId,
    /// The source node's body document.
    pub from: String,
    /// The copy's (a new document: `chapter:{id}` / `node:{id}`).
    pub to: String,
}

/// What a copy of manuscript `source` makes, decided before anything is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyPlan {
    /// The source manuscript's root.
    pub source: NodeId,
    /// The new manuscript's root.
    pub root: NodeId,
    /// Every source node below the root, depth first in sibling order (parents first).
    pub nodes: Vec<NodeId>,
    /// Source node (the root too) → its copy.
    pub ids: BTreeMap<NodeId, NodeId>,
    /// The body documents to make, the root's first, then in [`CopyPlan::nodes`]' order.
    pub bodies: Vec<BodyCopy>,
}

/// The body name the copy `id` of a node takes when the source node has one (§4.2, the
/// binder's rule for a new node): `chapter:{id}` directly under the manuscript root,
/// `node:{id}` deeper, and `node:{id}` for the root's own text. Never `note:`.
pub fn body_name(id: &str, depth: usize) -> String {
    if depth == 1 {
        format!("chapter:{id}")
    } else {
        format!("node:{id}")
    }
}

/// Plan a copy of manuscript `source` as a new manuscript rooted at `root`, each copied
/// node's id from `mint` (called once per node, in [`CopyPlan::nodes`]' order).
pub fn plan(tree: &Tree, source: &str, root: &str, mut mint: impl FnMut() -> String) -> Result<CopyPlan, PlanRefusal> {
    let record = tree.record(source).filter(|r| r.kind == Kind::Manuscript).ok_or(PlanRefusal::NotAManuscript)?;
    if !tree.manuscripts().iter().any(|m| m.as_str() == source) {
        return Err(if tree.is_deleted(source) { PlanRefusal::InTheTrash } else { PlanRefusal::NotAManuscript });
    }
    let (source, root) = (NodeId::from(source), NodeId::from(root));
    let mut ids = BTreeMap::new();
    ids.insert(source.clone(), root.clone());
    let mut bodies = Vec::new();
    if let Some(from) = &record.body {
        bodies.push(BodyCopy { node: source.clone(), from: from.clone(), to: body_name(root.as_str(), 0) });
    }
    let nodes: Vec<NodeId> = tree.subtree(source.as_str()).into_iter().skip(1).collect();
    for id in &nodes {
        let copy = NodeId::from(mint());
        if let Some(from) = tree.record(id.as_str()).and_then(|r| r.body.clone()) {
            let depth = tree.depth(id.as_str()).unwrap_or(1);
            bodies.push(BodyCopy { node: id.clone(), from, to: body_name(copy.as_str(), depth) });
        }
        ids.insert(id.clone(), copy);
    }
    Ok(CopyPlan { source, root, nodes, ids, bodies })
}

/// `id`'s copy if it was copied, else `id`.
fn mapped(ids: &BTreeMap<NodeId, NodeId>, id: &NodeId) -> NodeId {
    ids.get(id).cloned().unwrap_or_else(|| id.clone())
}

/// A copy's facets: no `links` (derived again from its text), and its `event_parent`
/// and `relative` note pointing at the copy of a node inside the copied manuscript.
fn repoint_facets(facets: &mut tree::Facets, ids: &BTreeMap<NodeId, NodeId>) {
    facets.links = None;
    facets.event_parent = facets.event_parent.as_ref().map(|p| mapped(ids, &NodeId::from(p.as_str())).0);
    if let Some(rel) = facets.relative.as_mut() {
        rel.note_id = mapped(ids, &NodeId::from(rel.note_id.as_str())).0;
    }
}

/// The copy of `record` as [`CopyPlan`] makes it: a new id, its own body name, `source`,
/// no location, no `took`, no `links`, and every reference into the copied manuscript
/// pointing at the copy.
fn copy_record(record: &NodeRecord, plan: &CopyPlan, body: Option<String>) -> NodeRecord {
    let ids = &plan.ids;
    let mut copy = record.clone();
    copy.id = mapped(ids, &record.id);
    copy.body = body;
    copy.loc = None;
    copy.loc_unreadable = false;
    copy.took = None;
    copy.source = Some(record.id.0.clone());
    repoint_facets(&mut copy.facets, ids);
    copy.card.pov = record.card.pov.as_ref().map(|n| mapped(ids, n));
    copy.card.setting = record.card.setting.as_ref().map(|n| mapped(ids, n));
    copy.card.cast = record.card.cast.iter().map(|(n, order)| (mapped(ids, n), *order)).collect();
    // The text that won is the card's; a conflict's other values stay with the source.
    copy.card.synopsis_also = Vec::new();
    copy
}

/// The settings a copy takes: the source's, as they are (level stack, numbering, page
/// level, scene titles, typography), with one level, "Chapter", if its stack names none
/// (a copy must have a stack that reads, as `check_push` holds a device's new root to).
pub fn settings_of(p: &Project, source: &NodeId) -> ManuscriptMeta {
    let mut meta = p.manuscripts().get(source).cloned().unwrap_or_default();
    if !meta.levels.iter().any(|l| !l.trim().is_empty()) {
        meta.levels = vec!["Chapter".to_string()];
    }
    meta
}

/// Make the copy [`plan`] described, in the change it runs in (run it through
/// [`super::native::apply`]): the new root at the end of the manuscripts (§3.3, §4.4)
/// titled `title`, with the source's settings and `source` = `{manuscript, at}`, then
/// every node top down, each at the end of its parent's copy. `texts` holds each new
/// body's text (by the copy's body name), from which a copied note's links are derived.
///
/// Refuses ([`NativeError::Refused`]) if the source is no longer what was planned (a
/// node gone, moved or added: [`SOURCE_MOVED`]); every tree refusal rolls the whole
/// change back.
pub fn duplicate(
    p: &mut Project,
    plan: &CopyPlan,
    title: &str,
    at: &str,
    texts: &BTreeMap<String, String>,
) -> Result<(), NativeError> {
    let tree = p.tree();
    let now: Vec<NodeId> = tree.subtree(plan.source.as_str()).into_iter().skip(1).collect();
    if now != plan.nodes || !tree.manuscripts().contains(&plan.source) {
        return Err(NativeError::Refused(SOURCE_MOVED.to_string()));
    }
    // Each source node's body, as planned (a node that has gained or lost one since
    // is caught here too).
    let body_of = |record: &NodeRecord| -> Result<Option<String>, NativeError> {
        let planned = plan.bodies.iter().find(|b| b.node == record.id);
        match (&record.body, planned) {
            (None, None) => Ok(None),
            (Some(from), Some(b)) if b.from == *from => Ok(Some(b.to.clone())),
            _ => Err(NativeError::Refused(SOURCE_MOVED.to_string())),
        }
    };

    let source = tree.record(plan.source.as_str()).cloned().ok_or_else(|| NativeError::Refused(SOURCE_MOVED.to_string()))?;
    let mut root = NodeRecord::new(plan.root.clone(), Kind::Manuscript);
    root.title = title.to_string();
    root.facets = source.facets.clone();
    repoint_facets(&mut root.facets, &plan.ids);
    root.body = body_of(&source)?;
    root.source = Some(ManuscriptSource { manuscript: plan.source.clone(), at: at.to_string() }.to_json());
    let meta = settings_of(p, &plan.source);
    let pos = tree
        .plan_insert(MANUSCRIPTS_ROOT, usize::MAX, &plan.root, &p.salt())
        .ok_or(super::ProjectError::NoRoom)?;
    p.create_manuscript_record(root, &meta, pos)?;
    // The draft takes the word goal, and counts toward it from nothing.
    super::goal::set(p, plan.root.as_str(), &super::goal::goal(p, plan.source.as_str()))?;
    // And what its new beta links start from (the links themselves stay with the source).
    let mut links = super::link_defaults::defaults(p, plan.source.as_str());
    if let StartLimit::UpTo { node, .. } = &mut links.limit {
        *node = mapped(&plan.ids, &NodeId::from(node.as_str())).0;
    }
    super::link_defaults::set(p, plan.root.as_str(), &links)?;
    super::spellcheck::set(p, plan.root.as_str(), super::spellcheck::on(p, plan.source.as_str()))?;

    for id in &plan.nodes {
        let record = tree.record(id.as_str()).ok_or_else(|| NativeError::Refused(SOURCE_MOVED.to_string()))?;
        let parent = tree.parent(id.as_str()).ok_or_else(|| NativeError::Refused(SOURCE_MOVED.to_string()))?;
        let copy = copy_record(record, plan, body_of(record)?);
        p.create_at(copy, &mapped(&plan.ids, parent), usize::MAX)?;
    }

    // A copied note's edges, from its copied text (the note editor's derivation), as a
    // device saving the note would write them.
    let after = p.tree();
    for id in plan.nodes.iter().map(|n| mapped(&plan.ids, n)) {
        if !edits_as_note(&after, id.as_str()) {
            continue;
        }
        let Some(text) = after.record(id.as_str()).and_then(|r| r.body.as_ref()).and_then(|b| texts.get(b)) else {
            continue;
        };
        set_note_links(p, id.as_str(), text)?;
    }
    Ok(())
}

/// The new manuscript's title when the caller gives none (or only blanks): the
/// suggestion ([`tree::draft_title`]).
pub fn title_or_suggestion(tree: &Tree, source: &str, asked: Option<&str>) -> String {
    match asked.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => tree::draft_title(tree, source),
    }
}

#[cfg(test)]
mod tests;
