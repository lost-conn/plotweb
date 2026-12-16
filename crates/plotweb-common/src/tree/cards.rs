//! The scene card (phase P, P8; `docs/phase-p8-scene-card.md`): pure logic, shared by the
//! server (MCP reads, `plotweb-crdt`'s op and push check) and the client.
//!
//! A card is planning data on a node with a role (decision Q1 (b)): who tells the scene
//! ([`Card::pov`]), where it happens ([`Card::setting`]), who else is in it
//! ([`Card::cast`]), how far along it is ([`Card::status`]) and a line or two of
//! [`Card::synopsis`]. Its *When* is the node's own `span`/`relative` facets, unchanged
//! (Q3 (a)), so it is not repeated here. POV, setting and cast name **notes by node id**:
//! a rename shows everywhere at once, and nothing is ever rewritten when a note is
//! renamed, moved or trashed (§2.5).
//!
//! Nothing that shows the manuscript to a reader (export, beta, Preview) reads a card.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Kind, NodeId, Tree};
use crate::TimeRelation;

/// The longest synopsis, in characters (§2.2).
pub const MAX_SYNOPSIS_CHARS: usize = 2_000;
/// The longest status key, in bytes (keys are short words such as `draft`).
pub const MAX_STATUS_LEN: usize = 32;
/// The prefix of a cast member's key on the node map: `cast:{note id}`, one key per
/// member (§2.5: two devices adding different people both land).
pub const CAST_PREFIX: &str = "cast:";

/// A node's card as the project document stores it. [`Card::default`] is the empty card,
/// which is the absence of every key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    /// The note whose eyes the scene is told through.
    pub pov: Option<NodeId>,
    /// Where it happens (the mockup's *Where*).
    pub setting: Option<NodeId>,
    /// Who else is in it: each member with the order value it was added with (a stamp
    /// counter, so every replica lists them alike; see [`Card::cast_in_order`]). A member
    /// whose stored order is not a non-negative integer reads as [`u64::MAX`] (last).
    pub cast: BTreeMap<NodeId, u64>,
    /// A status key from the project's list ([`Status`]), never a label.
    pub status: Option<String>,
    /// The synopsis that wins (Automerge's winner, the same on every replica).
    pub synopsis: Option<String>,
    /// The other values of a synopsis two devices wrote concurrently, in a stable order:
    /// shown beside the winner until the author keeps one (any write of the synopsis
    /// replaces them all). Empty when there is no conflict.
    pub synopsis_also: Vec<String>,
}

impl Card {
    /// No field is set (the *When*, stored as facets, is not part of this).
    pub fn is_empty(&self) -> bool {
        self.pov.is_none()
            && self.setting.is_none()
            && self.cast.is_empty()
            && self.status.is_none()
            && self.synopsis.is_none()
            && self.synopsis_also.is_empty()
    }

    /// The cast in the order the members were added: by order value, then title, then
    /// id (§2.5), the same on every replica.
    pub fn cast_in_order(&self, tree: &Tree) -> Vec<NodeId> {
        let mut members: Vec<(&u64, &str, &NodeId)> = self
            .cast
            .iter()
            .map(|(id, order)| {
                let title = tree.record(id.as_str()).map(|r| r.title.as_str()).unwrap_or("");
                (order, title, id)
            })
            .collect();
        members.sort();
        members.into_iter().map(|(_, _, id)| id.clone()).collect()
    }

    /// What `note` is on this card: the first of POV, setting and cast member, or
    /// `None` if the card does not name it (§4.2: a note named twice is listed once).
    pub fn names(&self, note: &str) -> Option<Appearance> {
        if self.pov.as_ref().is_some_and(|p| p.as_str() == note) {
            Some(Appearance::Pov)
        } else if self.setting.as_ref().is_some_and(|s| s.as_str() == note) {
            Some(Appearance::Setting)
        } else if self.cast.contains_key(note) {
            Some(Appearance::With)
        } else {
            None
        }
    }

    /// Every note id the card names (POV, setting, cast), each once.
    pub fn targets(&self) -> BTreeSet<&NodeId> {
        self.pov
            .iter()
            .chain(self.setting.iter())
            .chain(self.cast.keys())
            .collect()
    }
}

/// What a note is in a scene that names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Pov,
    Setting,
    With,
}

impl Appearance {
    pub fn as_str(&self) -> &'static str {
        match self {
            Appearance::Pov => "pov",
            Appearance::Setting => "setting",
            Appearance::With => "with",
        }
    }
}

/// One status of the project's list (`meta.statuses`, §2.4): a key a card stores and
/// the label it is shown with. Its colour is its place in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub key: String,
    pub label: String,
}

/// The list every project starts with (decision Q2 (c)): idea, draft, revised. A project
/// that stores no list of its own reads as this one; editing it is P8d.
pub fn starting_statuses() -> Vec<Status> {
    ["idea", "draft", "revised"]
        .into_iter()
        .map(|k| Status { key: k.to_string(), label: k.to_string() })
        .collect()
}

/// The project's status list from its stored JSON (`meta.statuses`): the stored list,
/// or [`starting_statuses`] when none is stored or it does not read.
pub fn statuses_from_json(json: Option<&str>) -> Vec<Status> {
    json.and_then(|j| serde_json::from_str::<Vec<Status>>(j).ok())
        .unwrap_or_else(starting_statuses)
}

/// Whether `id` is a node with a card: a node (not a manuscript root) with a role
/// (Q1 (b)), live or not (a trashed one's card is shown read-only).
pub fn has_card(tree: &Tree, id: &str) -> bool {
    tree.record(id)
        .is_some_and(|r| r.kind == Kind::Node && r.role.is_some())
}

/// One scene whose card names a note ([`appears_in`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearing {
    pub scene: NodeId,
    /// The manuscript it is in, `None` for a cut scene (in the notes tree).
    pub manuscript: Option<NodeId>,
    /// What the note is in it.
    pub how: Appearance,
    /// A reader of the manuscript would not meet it: excluded (or under an excluded
    /// node), or cut. Not counted in [`AppearsIn::scenes`].
    pub unread: bool,
}

/// Every live scene whose card names a note (§4.2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppearsIn {
    /// Grouped by manuscript in binder order, each in reading order (excluded subtrees
    /// included, marked [`Appearing::unread`]); then the cut scenes, in notes-tree order.
    pub entries: Vec<Appearing>,
    /// Scenes a reader of a manuscript meets (included ones).
    pub scenes: usize,
    /// Of those, the ones told from the note's point of view.
    pub pov: usize,
}

/// Every live scene whose card names `note` as its POV, setting or a cast member,
/// computed from the structure alone (no body is opened). Never the trash. For many
/// notes at once use [`appearances`], which walks the tree once.
pub fn appears_in(tree: &Tree, note: &str) -> AppearsIn {
    let mut out = AppearsIn::default();
    each_scene(tree, |id, card, manuscript, unread| {
        if let Some(how) = card.names(note) {
            out.add(id, manuscript, how, unread);
        }
    });
    out
}

/// [`appears_in`] for every node some card names, in one walk of the tree: the same
/// answer for each (a node no live card names has no entry).
pub fn appearances(tree: &Tree) -> BTreeMap<NodeId, AppearsIn> {
    let mut out: BTreeMap<NodeId, AppearsIn> = BTreeMap::new();
    each_scene(tree, |id, card, manuscript, unread| {
        for target in card.targets() {
            if let Some(how) = card.names(target.as_str()) {
                out.entry(target.clone()).or_default().add(id, manuscript, how, unread);
            }
        }
    });
    out
}

impl AppearsIn {
    fn add(&mut self, scene: &NodeId, manuscript: Option<&NodeId>, how: Appearance, unread: bool) {
        if !unread {
            self.scenes += 1;
            if how == Appearance::Pov {
                self.pov += 1;
            }
        }
        self.entries.push(Appearing { scene: scene.clone(), manuscript: manuscript.cloned(), how, unread });
    }
}

/// Every live node with a card, once each, in [`AppearsIn::entries`]' order: each
/// manuscript in binder order and reading order, then the notes tree (cut scenes).
/// `unread`: a cut scene, or one a reader of its manuscript would not meet.
fn each_scene(tree: &Tree, mut visit: impl FnMut(&NodeId, &Card, Option<&NodeId>, bool)) {
    let mut seen: BTreeSet<NodeId> = BTreeSet::new();
    let mut walk = |id: &NodeId, manuscript: Option<&NodeId>| {
        if !tree.is_live(id.as_str()) || !has_card(tree, id.as_str()) || !seen.insert(id.clone()) {
            return;
        }
        let Some(record) = tree.record(id.as_str()) else { return };
        let unread = manuscript.is_none() || !tree.included(id.as_str());
        visit(id, &record.card, manuscript, unread);
    };
    for root in tree.manuscripts() {
        for id in tree.subtree(root.as_str()) {
            walk(&id, Some(root));
        }
    }
    for top in tree.top_notes() {
        for id in tree.subtree(top.as_str()) {
            walk(&id, None);
        }
    }
}

/// The included scenes that happen during event `event` (§4.3, "Scenes during this
/// event, by date"): a scene whose *When* starts inside `drawn` (the event's extent in
/// ticks, inclusive, **as the ribbon draws it**, so the book's span rule applies: the
/// caller, who has the ribbon, passes it; `None` when the event is not drawn), or whose
/// `relative` is "during" `event`. A list made from dates, never a claim of containment.
///
/// Order: dated scenes by start tick, then by reading order; then the scenes placed only
/// as "during" it, in reading order.
pub fn during_event(tree: &Tree, event: &str, drawn: Option<(i64, i64)>) -> Vec<NodeId> {
    let mut dated: Vec<(i64, usize, NodeId)> = Vec::new();
    let mut relative: Vec<(usize, NodeId)> = Vec::new();
    let mut at = 0usize;
    for root in tree.manuscripts() {
        for id in tree.subtree(root.as_str()) {
            at += 1;
            if id.as_str() == event || !has_card(tree, id.as_str()) || !tree.included(id.as_str()) {
                continue;
            }
            let Some(record) = tree.record(id.as_str()) else {
                continue;
            };
            let start = record.facets.span.as_ref().map(|s| s.start.tick);
            match (start, drawn) {
                (Some(tick), Some((lo, hi))) if lo <= tick && tick <= hi => {
                    dated.push((tick, at, id));
                }
                _ if record.facets.relative.as_ref().is_some_and(|r| {
                    r.relation == TimeRelation::During && r.note_id == event
                }) =>
                {
                    relative.push((at, id));
                }
                _ => {}
            }
        }
    }
    dated.sort();
    relative.sort();
    dated
        .into_iter()
        .map(|(_, _, id)| id)
        .chain(relative.into_iter().map(|(_, id)| id))
        .collect()
}

#[cfg(test)]
mod tests;
