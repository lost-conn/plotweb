//! Bringing a manuscript's recorded shape back (phase P, slice P5: version history).
//!
//! A checkpoint records every node of a manuscript (its place, title, role, numbering,
//! exclusion and body document). [`restore_manuscript`] writes that shape forward onto
//! the project, as ordinary tree operations: top down, each node put under its recorded
//! parent at its recorded place among the recorded siblings (created if the project
//! no longer has it, taken out of the trash if it is there), then its fields set.
//!
//! Nothing is lost and nothing becomes manuscript text by accident:
//!
//! - A node the version brings back from **outside** the manuscript (the notes tree,
//!   the trash, a recovered orphan) comes alone: whatever the version did not have
//!   under it now (a note filed under a chapter cut to the notes) is detached to the
//!   notes root first, never trashed and never included.
//! - A node the manuscript holds now that the version does not is moved to the trash
//!   when the caller says the version being replaced is kept somewhere
//!   (`remove_others`); otherwise it stays where it is, except that one the restore
//!   would newly make included (under a node the version includes again) is detached
//!   to the notes root too.
//! - A node whose body document is not the one the version names **keeps its current
//!   body** ([`RestoreReport::kept_bodies`]): the caller writes the version's text into
//!   that document (its current text is the caller's to keep first), so no body is
//!   ever left unnamed. A node the version had without a body keeps its body as it is.
//!
//! Nothing else in the project (other notes, other manuscripts) is touched. The result
//! is checked: every recorded node must be where the version put it, with its fields;
//! otherwise the restore refuses ([`ProjectError::DidNotLand`]) and the caller, which
//! works on a copy, writes nothing.

use std::collections::{BTreeMap, BTreeSet};

use plotweb_common::tree::{Kind, NOTES_ROOT, NodeId, NodeRecord, Role};

use super::{Project, ProjectError};

/// One node of a manuscript as a version recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreNode {
    pub id: NodeId,
    /// `None`: directly under the manuscript root.
    pub parent: Option<NodeId>,
    pub title: String,
    pub role: Option<Role>,
    pub numbered: bool,
    pub excluded: bool,
    /// The body document, `None` for a node without one.
    pub body: Option<String>,
}

/// What [`restore_manuscript`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    /// Whether anything was written.
    pub changed: bool,
    /// Nodes the version did not have, moved to the trash.
    pub removed: Vec<NodeId>,
    /// Nodes the version did not have, detached to the notes root (see the module docs).
    pub detached: Vec<NodeId>,
    /// Nodes that kept a body document other than the one the version names, with the
    /// body they kept.
    pub kept_bodies: Vec<(NodeId, String)>,
}

/// Bring `manuscript`'s nodes back to `nodes` (depth first: every node after its
/// parent) and its own body to `root_body`. See the module docs.
pub fn restore_manuscript(
    project: &mut Project,
    manuscript: &NodeId,
    root_body: Option<&str>,
    nodes: &[RestoreNode],
    remove_others: bool,
) -> Result<RestoreReport, ProjectError> {
    let tree = project.tree();
    match tree.record(manuscript.as_str()) {
        Some(r) if r.kind == Kind::Manuscript && tree.is_live(manuscript.as_str()) => {}
        _ => return Err(ProjectError::NoSuchNode(manuscript.clone())),
    }
    // The version's own shape must hold: unique ids, each parent recorded before its
    // children, no manuscript root among them.
    let mut seen: BTreeSet<&NodeId> = BTreeSet::new();
    for node in nodes {
        if node.id == *manuscript || !node.id.is_node_id() || !seen.insert(&node.id) {
            return Err(ProjectError::BadId(node.id.clone()));
        }
        if let Some(parent) = &node.parent
            && (!seen.contains(parent) || parent == &node.id)
        {
            return Err(ProjectError::NoSuchNode(parent.clone()));
        }
        if tree.record(node.id.as_str()).is_some_and(|r| r.kind == Kind::Manuscript) {
            return Err(ProjectError::BadId(node.id.clone()));
        }
    }
    let wanted: BTreeSet<&NodeId> = nodes.iter().map(|n| &n.id).collect();
    let inside: BTreeSet<NodeId> = tree.subtree(manuscript.as_str()).into_iter().collect();
    let was_included: BTreeSet<NodeId> =
        inside.iter().filter(|id| tree.included(id.as_str())).cloned().collect();

    let mut report = RestoreReport::default();
    // The body each node ends with: its current one where it has one the version does
    // not name.
    let mut bodies: BTreeMap<NodeId, Option<String>> = BTreeMap::new();
    for node in nodes {
        let current = tree.record(node.id.as_str()).and_then(|r| r.body.clone());
        let body = match current {
            Some(have) if node.body.as_ref() != Some(&have) => {
                report.kept_bodies.push((node.id.clone(), have.clone()));
                Some(have)
            }
            _ => node.body.clone(),
        };
        bodies.insert(node.id.clone(), body);
    }

    let before = project.doc_mut().get_heads();
    let parent_of = |n: &RestoreNode| n.parent.clone().unwrap_or_else(|| manuscript.clone());
    let mut placed_under: BTreeMap<NodeId, usize> = BTreeMap::new();
    for node in nodes {
        let parent = parent_of(node);
        let body = bodies[&node.id].clone();
        let index = placed_under.entry(parent.clone()).or_default();
        let tree = project.tree();
        if !tree.contains(node.id.as_str()) {
            let mut record = NodeRecord::new(node.id.clone(), Kind::Node);
            fill(&mut record, node, &body);
            project.create_at(record, &parent, *index)?;
        } else {
            if tree.trash().contains(&node.id) {
                project.restore(&node.id)?;
            }
            if !inside.contains(&node.id) {
                // Brought back from outside the manuscript: it comes alone.
                let tree = project.tree();
                let strays: Vec<NodeId> = tree
                    .children(node.id.as_str())
                    .iter()
                    .filter(|c| !wanted.contains(c))
                    .cloned()
                    .collect();
                for stray in strays {
                    project.move_to(&stray, &NodeId::notes_root(), usize::MAX)?;
                    report.detached.push(stray);
                }
            }
            let tree = project.tree();
            let here = tree.parent(node.id.as_str()) == Some(&parent)
                && tree.children(parent.as_str()).get(*index) == Some(&node.id)
                && !tree.is_deleted(node.id.as_str());
            if !here {
                project.move_to(&node.id, &parent, *index)?;
            }
            project.set_fields(&node.id, |r| fill(r, node, &body))?;
        }
        *index += 1;
    }
    let root_body = root_body.map(str::to_string);
    project.set_fields(manuscript, |r| r.body = root_body.clone())?;

    // What the version did not have: to the trash if the version replaced is kept;
    // otherwise left, unless the restore would newly make it manuscript text.
    loop {
        let tree = project.tree();
        // The topmost such node (its subtree goes with it; anything the version wants
        // was already moved out of it).
        let extra = tree.subtree(manuscript.as_str()).into_iter().find(|id| {
            id != manuscript
                && !wanted.contains(id)
                && !report.detached.contains(id)
                && (remove_others || (tree.included(id.as_str()) && !was_included.contains(id)))
        });
        let Some(extra) = extra else {
            break;
        };
        if remove_others {
            report.removed.extend(project.delete_subtree(&extra)?);
        } else {
            project.move_to(&extra, &NodeId::notes_root(), usize::MAX)?;
            report.detached.push(extra);
        }
    }

    // Check the result is exactly the version, below the root.
    let tree = project.tree();
    for node in nodes {
        let parent = parent_of(node);
        let siblings: Vec<&NodeId> = nodes
            .iter()
            .filter(|n| parent_of(n) == parent)
            .map(|n| &n.id)
            .collect();
        let shown: Vec<&NodeId> = tree
            .children(parent.as_str())
            .iter()
            .filter(|id| siblings.contains(id))
            .collect();
        let mut want = tree
            .record(node.id.as_str())
            .cloned()
            .ok_or_else(|| ProjectError::DidNotLand(node.id.clone()))?;
        let have = want.clone();
        fill(&mut want, node, &bodies[&node.id]);
        if tree.parent(node.id.as_str()) != Some(&parent)
            || !tree.is_live(node.id.as_str())
            || tree.is_recovered(node.id.as_str())
            || shown != siblings
            || want != have
        {
            return Err(ProjectError::DidNotLand(node.id.clone()));
        }
    }
    if tree.record(manuscript.as_str()).and_then(|r| r.body.as_deref()) != root_body.as_deref() {
        return Err(ProjectError::DidNotLand(manuscript.clone()));
    }
    // Nothing detached is manuscript text.
    if let Some(id) = report.detached.iter().find(|id| {
        tree.included(id.as_str()) || tree.is_deleted(id.as_str()) || tree.parent(id.as_str()).map(NodeId::as_str) != Some(NOTES_ROOT)
    }) {
        return Err(ProjectError::DidNotLand(id.clone()));
    }
    report.changed = project.doc_mut().get_heads() != before;
    Ok(report)
}

/// The fields a version records, onto `record`, with the body it ends with.
fn fill(record: &mut NodeRecord, node: &RestoreNode, body: &Option<String>) {
    record.title = node.title.clone();
    record.role = node.role.clone();
    record.numbered = node.numbered;
    record.excluded = node.excluded;
    record.body = body.clone();
}
