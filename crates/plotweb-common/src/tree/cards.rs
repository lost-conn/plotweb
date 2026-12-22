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

/// The project's status list from **every** stored value of `meta.statuses` (P8d):
/// `values` holds Automerge's winner first, then the values it beat (two devices that
/// edited the list at once leave one each). The winner's list, plus every entry a
/// losing value has and the winner does not, each placed after the nearest entry before
/// it (in its own list) that the result already holds, else first. So an entry one
/// device added is never lost to another device's concurrent edit of the list; a label
/// both changed reads as the winner's, and a status one device removed while another
/// edited the list comes back (as a cast member's re-add beats a remove, §2.5). Values
/// that do not read are skipped; none that reads (or none at all) is the starting list.
/// Every replica holds the same values in the same order, so every replica reads the
/// same list. Writing the list ([`check_status_list`]) replaces them all.
pub fn statuses_from_values<S: AsRef<str>>(values: &[S]) -> Vec<Status> {
    let mut lists = values
        .iter()
        .filter_map(|v| serde_json::from_str::<Vec<Status>>(v.as_ref()).ok());
    let Some(mut out) = lists.next() else {
        return starting_statuses();
    };
    for other in lists {
        for (i, status) in other.iter().enumerate() {
            if out.iter().any(|s| s.key == status.key) {
                continue;
            }
            let after = other[..i]
                .iter()
                .rev()
                .find_map(|prev| out.iter().position(|s| s.key == prev.key));
            out.insert(after.map_or(0, |at| at + 1), status.clone());
        }
    }
    out
}

/// What may be stored as the status list: every key non-empty, at most
/// [`MAX_STATUS_LEN`] bytes, and none twice. Labels are free. The one rule both the op
/// (`plotweb_crdt::project::card::set_statuses`) and the push check hold a list to.
pub fn check_status_list(list: &[Status]) -> Result<(), &'static str> {
    let mut keys = BTreeSet::new();
    for s in list {
        if s.key.is_empty() {
            return Err("a status needs a key");
        }
        if s.key.len() > MAX_STATUS_LEN {
            return Err("a status key is at most 32 bytes");
        }
        if !keys.insert(s.key.as_str()) {
            return Err("two statuses have the same key");
        }
    }
    Ok(())
}

/// The key a new status labelled `label` is stored under: the label lowercased, its
/// letters and digits kept and every run of anything else made one `-`, cut to
/// [`MAX_STATUS_LEN`] bytes on a character boundary (`"status"` if nothing is left),
/// then `-2`, `-3`, … until no key of `taken` has it. A key a removed status left on
/// scenes is free again: a status added back under the same name takes its scenes back.
pub fn status_key(label: &str, taken: &[Status]) -> String {
    let mut base = String::new();
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            base.push(c);
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base = "status".to_string();
    }
    let fit = |s: &str, room: usize| -> String {
        let mut out = String::new();
        for c in s.chars() {
            if out.len() + c.len_utf8() > room {
                break;
            }
            out.push(c);
        }
        out.trim_end_matches('-').to_string()
    };
    let free = |k: &str| !taken.iter().any(|s| s.key == k);
    let first = fit(&base, MAX_STATUS_LEN);
    if free(&first) {
        return first;
    }
    (2u32..)
        .map(|n| {
            let tail = format!("-{n}");
            format!("{}{tail}", fit(&base, MAX_STATUS_LEN - tail.len()))
        })
        .find(|k| free(k))
        .unwrap_or_default()
}

/// What a rescue could not carry of the status list (`carry_status_list`): each is
/// named in the rescue's notice, and the other copy's side is what is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListConflict {
    /// Both copies renamed this status: the other copy's name is kept (ours is given).
    Renamed { ours: String },
    /// Removed here, renamed there: it stays, under their name (given).
    RemovedHereRenamedThere { theirs: String },
    /// Renamed here (to the name given), removed there: it stays removed.
    RenamedHereRemovedThere { ours: String },
    /// Both copies reordered the list differently: theirs is kept.
    Order,
}

/// A status list edited on this device (`ours`) carried onto another copy's
/// (`theirs`), both from the list they last shared (`base`), for the rescue after a
/// refused push, three-way: what this device added is added (after the nearest entry
/// before it that `theirs` holds), what it removed and `theirs` left as it was is
/// removed, a label it changed is changed, and its reorder is made, unless `theirs`
/// changed the same thing. Then `theirs` is kept and the clash named in the second
/// value ([`ListConflict`]): nothing is dropped without being said.
pub fn carry_status_list(base: &[Status], ours: &[Status], theirs: &[Status]) -> (Vec<Status>, Vec<ListConflict>) {
    let find = |list: &[Status], key: &str| list.iter().position(|s| s.key == key);
    let mut out = theirs.to_vec();
    let mut conflicts = Vec::new();
    for gone in base.iter().filter(|b| find(ours, &b.key).is_none()) {
        match find(&out, &gone.key) {
            Some(at) if out[at] == *gone => {
                out.remove(at);
            }
            Some(at) => conflicts.push(ListConflict::RemovedHereRenamedThere { theirs: out[at].label.clone() }),
            None => {}
        }
    }
    for (i, s) in ours.iter().enumerate() {
        match (find(base, &s.key), find(&out, &s.key)) {
            (Some(b), Some(t)) if base[b].label != s.label => {
                if out[t].label == base[b].label {
                    out[t].label = s.label.clone();
                } else if out[t].label != s.label {
                    conflicts.push(ListConflict::Renamed { ours: s.label.clone() });
                }
            }
            (Some(b), None) if base[b].label != s.label => {
                conflicts.push(ListConflict::RenamedHereRemovedThere { ours: s.label.clone() });
            }
            (None, None) => {
                let after = ours[..i].iter().rev().find_map(|prev| find(&out, &prev.key));
                out.insert(after.map_or(0, |at| at + 1), s.clone());
            }
            _ => {}
        }
    }
    // The order, over the statuses all three hold: a reorder made only here is made;
    // one made on both sides differently keeps theirs, and is said.
    let order = |list: &[Status]| -> Vec<String> {
        list.iter()
            .filter(|s| find(base, &s.key).is_some() && find(ours, &s.key).is_some() && find(theirs, &s.key).is_some())
            .map(|s| s.key.clone())
            .collect()
    };
    let (b, o, t) = (order(base), order(ours), order(theirs));
    if o != b && o != t {
        if t == b {
            // Ours' entries in ours' order; each other one after the entry before it.
            let mut sorted: Vec<Status> = ours.iter().filter_map(|s| find(&out, &s.key).map(|at| out[at].clone())).collect();
            for (i, s) in out.iter().enumerate() {
                if find(&sorted, &s.key).is_none() {
                    let after = out[..i].iter().rev().find_map(|prev| find(&sorted, &prev.key));
                    sorted.insert(after.map_or(0, |at| at + 1), s.clone());
                }
            }
            out = sorted;
        } else {
            conflicts.push(ListConflict::Order);
        }
    }
    (out, conflicts)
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
