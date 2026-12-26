//! What a device may push into a `project:` document (phase P, slice P3).
//!
//! A project document is written by clients: from P3 every schema-2 device makes its
//! structure edits on its own copy and syncs it. The server merges what a device sends
//! and, before keeping it, checks that the merge did nothing a correct client never
//! does — the rules every writer in [`super`] follows, enforced at the one place every
//! write passes through. A push that breaks one is refused whole and nothing of it is
//! stored (the server answers `409`, the device fetches the canonical copy, keeps its
//! own as a rescued copy, and carries on from the server's).
//!
//! The rules, each checked against what the merge **changed** (so a document damaged
//! before these checks existed is not refused forever for something no device can
//! undo):
//!
//! - **No key under `nodes` is ever deleted**, and no existing node's map is replaced
//!   by a new one (a replacement drops every field another device wrote meanwhile, and
//!   the node's loc history with it). The root sections (`meta`, `manuscripts`,
//!   `nodes`) and `schema` stay what they were.
//! - **Every freshly written `loc` value reads** ([`Loc::from_json`]: well-formed JSON,
//!   a position key in the frozen grammar no longer than [`tree::MAX_KEY_LEN`], a
//!   counter no higher than [`tree::MAX_COUNTER`]) and names a parent that exists: a
//!   virtual root, or a node key of the merged document (keys are never deleted, so a
//!   parent a correct writer saw is always there).
//! - **A freshly written trash `loc` comes with `took`** naming the node itself: a
//!   delete without it would rescue nothing a concurrent device moved in (decision 1).
//! - **`took` is written only by a delete**: a push that changes a node's `took`
//!   without writing any fresh `loc` for it is refused (a rewritten `took`
//!   changes which concurrently-added children are rescued).
//! - **A node id is a node id** (non-empty, not a reserved `~` root).
//! - **A body a node newly names is a body document** (`chapter:` / `note:` / `node:`)
//!   **this book may name**: the caller says which bodies belong to another book (the
//!   server's owner index). Membership already refuses to sync such a body (404), but a
//!   structure naming it would still be a lie every reader of the project has to work
//!   around, so the write itself is refused.
//! - **A node's body is named once, after the node, and never changes** (phase P, P7a;
//!   `docs/phase-p7-binder.md` §2.3). Checked only for a node whose `body` this push
//!   changed (every value of it, conflicts included): after the merge it must hold
//!   **one** body ([`PushRefusal::BodyConflict`]: two devices naming two bodies would
//!   leave one of the node's texts behind a losing value nobody reads); a node that
//!   had a body keeps it ([`PushRefusal::BodyRenamed`], which includes removing it);
//!   and a body newly named must be `chapter:`, `note:` or `node:` followed by **the
//!   node's own id** ([`PushRefusal::NotOwnBody`]). Every correct client names a body
//!   that way when it creates the node (§2.1), so it never trips these. The server's own
//!   writers (a checkpoint restore keeping a body aside, a migration) do not pass
//!   through here and may name other bodies; what they stored is never held against a
//!   later push that leaves it alone.
//! - **A scene card names nodes and holds values of its shape** (phase P, P8a;
//!   `docs/phase-p8-scene-card.md` §2.9), checked only for a card key this push wrote
//!   (a value it holds now that it did not, conflicts included): a fresh `pov`,
//!   `setting` or `cast:{id}` key names a node key of the merged document that is a
//!   node id ([`PushRefusal::CardTarget`]; keys are never deleted, so a note a correct
//!   writer saw is always there, trashed or not), and not a node with a card of its own
//!   (a scene, cut or excluded ones included) **that the writer saw have one**: the op
//!   giving it its role is in the writing change's history. A note another device made
//!   a scene concurrently is not refused (no correct client could have known); a
//!   `cast:` value is a non-negative
//!   integer, a `synopsis` a string of at most 2,000 characters, and a `status` a string
//!   of at most 32 bytes ([`PushRefusal::CardValue`]). Nothing else about a card: a card
//!   on a node without a role is not refused (a role can change concurrently; such a
//!   card is simply not shown), nor a status the project's list does not have (the
//!   list can change concurrently too).
//! - **The status list is a list of statuses** (P8d): a freshly written `meta.statuses`
//!   value is a JSON array of `{key, label}` whose keys are non-empty, at most 32 bytes
//!   and distinct ([`plotweb_common::tree::cards::check_status_list`], the rule the list
//!   editor's op holds itself to; labels are free) ([`PushRefusal::StatusList`]). A value
//!   already stored is never held against a later push.
//!
//! - **A new manuscript comes with readable settings** (P9d;
//!   `docs/phase-p9-manuscripts.md` §3.1): a manuscript root this push made (a node key
//!   the stored document did not have, of kind `manuscript`) has its `manuscripts.{id}`
//!   entry, and that entry's `levels` reads as a level stack with at least one name
//!   ([`PushRefusal::ManuscriptSettings`]). `binder::create_manuscript` writes both in
//!   one change; a root without them would read as a manuscript whose new parts take no
//!   role, which no correct client makes. A root already stored is never held to it.
//!
//! - **A copy's `source` is written only with its node** (P9e;
//!   `docs/phase-p9-manuscripts.md` §4.3): a push that writes, changes or removes the
//!   `source` of a node the stored document already had is refused
//!   ([`PushRefusal::SourceWritten`]). The server makes copies (it writes `source` with
//!   the node, in the same change); a node this push created may carry one (a device
//!   carrying a copy it merged onto another history, say). A device can also forge one on
//!   a node it creates: harmless, since `source` only numbers the next draft and gives
//!   the "Copied from" line.
//!
//! - **A word goal and its progress hold values of their shape** (`super::goal`): every
//!   freshly written `goal_day`, `goal_week`, `goal_count` or `words:…` value on a
//!   manuscript's map is in its bounds, and a `words:` key names a real date and a writer
//!   ([`PushRefusal::WordGoal`]). A value already stored is never held against a push.
//!
//! - **What new beta links start from holds values of its shape**
//!   (`super::link_defaults`): a freshly written `link_limit` is an integer from 1 to
//!   10,000, a `link_limit_node` a node id with such a count and a `link_pinned` a boolean ([`PushRefusal::LinkDefaults`]), stored ones
//!   let be as above.
//!
//! - **The spellcheck switch is a boolean** (`super::spellcheck`): a freshly written
//!   `spellcheck` on a manuscript's map ([`PushRefusal::Spellcheck`]), a stored one let
//!   be as above.
//!
//! - **A text preset is exactly one** (`super::presets`): a freshly written
//!   `meta.preset:{id}` value is of the frozen format and in its bounds
//!   ([`plotweb_common::text_preset::check`]), and a push that adds one leaves at most twice
//!   what a device lets an author make ([`PushRefusal::Preset`]).
//!
//! # What is deliberately not checked
//!
//! **A move under a node that is in the trash (not a root).** A device that was offline
//! while another deleted a subtree may well have moved a node into it meanwhile: that is
//! a legitimate concurrent edit, not a broken client. The tree already handles it
//! exactly (P1's `took` rule: the node is not in the delete's `took`, so it reappears at
//! the notes root flagged `Recovery::ParentDeleted`, and restoring the deleted node takes
//! it back). Refusing it would need the device's causal view of the delete, which a
//! push does not carry, so it would refuse correct offline work; and the outcome is
//! already safe and visible (the "recovered" badge). Decided in P7's design pass (§2.3);
//! not a gap to close.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

use automerge::{AutoCommit, ChangeHash, ObjId, ROOT, ReadDoc};

use plotweb_common::tree::cards::{CAST_PREFIX, MAX_STATUS_LEN, MAX_SYNOPSIS_CHARS};
use plotweb_common::tree::{self, Kind, Loc, NodeId};

use super::{cast_order, get_obj, get_str, raw_locs, read_took};

/// Why a pushed project write was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushRefusal {
    /// `schema` or a root section was removed or replaced.
    Skeleton(String),
    /// A key under `nodes` was deleted.
    NodeDeleted(String),
    /// An existing node's map was replaced by a new object.
    NodeReplaced(String),
    /// A node key that is not a usable node id.
    BadId(String),
    /// A freshly written `loc` value does not read.
    UnreadableLoc(String),
    /// A freshly written `loc` names a parent that is neither a root nor a node.
    MissingParent { node: String, parent: String },
    /// A freshly written trash `loc` without a `took` naming the node.
    TrashWithoutTook(String),
    /// A node's `took` changed without a delete of it in the same push.
    TookWithoutDelete(String),
    /// A node newly names something that is not a body document.
    NotABody { node: String, body: String },
    /// A node newly names a body another book owns.
    ForeignBody { node: String, body: String },
    /// After the merge, a node holds more than one `body` value (P7a).
    BodyConflict { node: String, bodies: Vec<String> },
    /// A node that named a body now names another one, or none (P7a).
    BodyRenamed { node: String, from: String, to: Option<String> },
    /// A node newly names a body that is not named after the node itself (P7a).
    NotOwnBody { node: String, body: String },
    /// A freshly written `pov`, `setting` or `cast:` key of a scene card names no node
    /// of the document (or a reserved id) (P8a).
    CardTarget { node: String, field: String, target: String },
    /// A freshly written scene card value is not of its field's shape (P8a).
    CardValue { node: String, field: String },
    /// A freshly written status list (`meta.statuses`) does not read, or holds a key
    /// that is empty, too long or there twice (P8d).
    StatusList(String),
    /// A manuscript root this push made has no settings, or a level stack that does
    /// not read or names no level (P9d).
    ManuscriptSettings(String),
    /// A node the stored document had has its `source` written, changed or removed
    /// (P9e: provenance is written once, with the node).
    SourceWritten(String),
    /// A freshly written word goal or progress value of the wrong shape.
    WordGoal { manuscript: String, key: String },
    /// A freshly written default for new beta links of the wrong shape.
    LinkDefaults { manuscript: String, key: String },
    /// A freshly written spellcheck switch that is no boolean.
    Spellcheck { manuscript: String },
    /// A freshly written text preset that is not one, or one too many.
    Preset { id: String, why: &'static str },
}

impl fmt::Display for PushRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PushRefusal::Skeleton(what) => write!(f, "the project's {what} was removed or replaced"),
            PushRefusal::NodeDeleted(id) => write!(f, "node {id} was deleted (nodes are never deleted)"),
            PushRefusal::NodeReplaced(id) => write!(f, "node {id}'s record was replaced"),
            PushRefusal::BadId(id) => write!(f, "{id:?} is not a node id"),
            PushRefusal::UnreadableLoc(id) => write!(f, "node {id}: a location that does not read"),
            PushRefusal::MissingParent { node, parent } => {
                write!(f, "node {node}: placed under {parent}, which does not exist")
            }
            PushRefusal::TrashWithoutTook(id) => {
                write!(f, "node {id}: deleted without recording what the delete took")
            }
            PushRefusal::TookWithoutDelete(id) => {
                write!(f, "node {id}: what its delete took was rewritten without a delete")
            }
            PushRefusal::NotABody { node, body } => {
                write!(f, "node {node}: {body:?} is not a body document")
            }
            PushRefusal::ForeignBody { node, body } => {
                write!(f, "node {node}: {body} belongs to another book")
            }
            PushRefusal::BodyConflict { node, bodies } => {
                write!(f, "node {node}: names more than one body ({})", bodies.join(", "))
            }
            PushRefusal::BodyRenamed { node, from, to } => match to {
                Some(to) => write!(f, "node {node}: its body {from} was renamed to {to}"),
                None => write!(f, "node {node}: its body {from} was removed"),
            },
            PushRefusal::NotOwnBody { node, body } => {
                write!(f, "node {node}: {body} is not named after the node")
            }
            PushRefusal::CardTarget { node, field, target } => {
                write!(f, "node {node}: its card's {field} names {target:?}, which is not a note it may name")
            }
            PushRefusal::CardValue { node, field } => {
                write!(f, "node {node}: its card's {field} holds a value of the wrong shape")
            }
            PushRefusal::StatusList(why) => write!(f, "the scene status list: {why}"),
            PushRefusal::ManuscriptSettings(id) => {
                write!(f, "manuscript {id}: made without a level stack that reads")
            }
            PushRefusal::SourceWritten(id) => {
                write!(f, "node {id}: where it was copied from was rewritten")
            }
            PushRefusal::WordGoal { manuscript, key } => {
                write!(f, "manuscript {manuscript}: its word goal's {key} is of the wrong shape")
            }
            PushRefusal::LinkDefaults { manuscript, key } => {
                write!(f, "manuscript {manuscript}: its new links' {key} is of the wrong shape")
            }
            PushRefusal::Spellcheck { manuscript } => {
                write!(f, "manuscript {manuscript}: its spellcheck switch is of the wrong shape")
            }
            PushRefusal::Preset { id, why } => write!(f, "text preset {id:?}: {why}"),
        }
    }
}

/// Whether `body` names a body document (a chapter, note or node body).
pub fn is_body_name(body: &str) -> bool {
    ["chapter:", "note:", "node:"]
        .iter()
        .any(|p| body.strip_prefix(p).is_some_and(|rest| !rest.is_empty()))
}

/// Whether `body` is the body name a node with id `node` may be given: `chapter:`,
/// `note:` or `node:` followed by the node's own id (P7a, §2.1's naming rule).
pub fn is_own_body(node: &str, body: &str) -> bool {
    ["chapter:", "note:", "node:"]
        .iter()
        .any(|p| body.strip_prefix(p) == Some(node))
}

/// What one node holds that the checks compare.
struct NodeState {
    obj: ObjId,
    locs: Vec<String>,
    body: Option<String>,
    /// Every `body` value, conflicts included, sorted.
    bodies: Vec<String>,
}

fn nodes_of(doc: &AutoCommit) -> BTreeMap<String, NodeState> {
    let Some(nodes) = get_obj(doc, &ROOT, "nodes") else {
        return BTreeMap::new();
    };
    doc.keys(&nodes)
        .filter_map(|key| {
            let obj = get_obj(doc, &nodes, &key)?;
            let locs = raw_locs(doc, &obj);
            let body = get_str(doc, &obj, "body");
            let mut bodies: Vec<String> = doc
                .get_all(&obj, "body")
                .unwrap_or_default()
                .into_iter()
                .map(|(v, _)| v.to_str().map(str::to_string).unwrap_or_default())
                .collect();
            bodies.sort();
            Some((key, NodeState { obj, locs, body, bodies }))
        })
        .collect()
}

/// Check what merging a device's changes did to a project document: `before` is the
/// stored document, `after` the same after the merge (nothing saved yet). `foreign`
/// answers whether a body document may not be named here: it belongs to another book,
/// or its owner record cannot be read (the server refuses rather than guess).
///
/// Every refusal found is returned, so the log says everything that was wrong.
pub fn check_push(
    before: &AutoCommit,
    after: &AutoCommit,
    foreign: impl Fn(&str) -> bool,
) -> Result<(), Vec<PushRefusal>> {
    let mut refusals = Vec::new();

    // The skeleton.
    let scalar = |doc: &AutoCommit, key: &str| {
        doc.get(&ROOT, key)
            .ok()
            .flatten()
            .map(|(v, _)| format!("{v:?}"))
    };
    if let Some(schema) = scalar(before, "schema")
        && scalar(after, "schema").as_ref() != Some(&schema)
    {
        refusals.push(PushRefusal::Skeleton("schema".into()));
    }
    for section in ["meta", "manuscripts", "nodes"] {
        if let Some(was) = get_obj(before, &ROOT, section)
            && get_obj(after, &ROOT, section).as_ref() != Some(&was)
        {
            refusals.push(PushRefusal::Skeleton(section.into()));
        }
    }

    refusals.extend(status_list_refusals(before, after));
    refusals.extend(
        super::goal::bad_writes(before, after)
            .into_iter()
            .map(|(manuscript, key)| PushRefusal::WordGoal { manuscript, key }),
    );
    refusals.extend(
        super::link_defaults::bad_writes(before, after)
            .into_iter()
            .map(|(manuscript, key)| PushRefusal::LinkDefaults { manuscript, key }),
    );
    refusals.extend(
        super::spellcheck::bad_writes(before, after)
            .into_iter()
            .map(|manuscript| PushRefusal::Spellcheck { manuscript }),
    );
    refusals.extend(
        super::presets::bad_writes(before, after).into_iter().map(|(id, why)| PushRefusal::Preset { id, why }),
    );

    let old = nodes_of(before);
    let new = nodes_of(after);
    let mut suspects: Vec<Suspect> = Vec::new();
    for (id, was) in &old {
        match new.get(id) {
            None => refusals.push(PushRefusal::NodeDeleted(id.clone())),
            Some(now) if now.obj != was.obj => refusals.push(PushRefusal::NodeReplaced(id.clone())),
            Some(_) => {}
        }
    }

    let Some(nodes_obj) = get_obj(after, &ROOT, "nodes") else {
        return if refusals.is_empty() { Ok(()) } else { Err(refusals) };
    };
    for (id, now) in &new {
        let was = old.get(id);
        if !NodeId::from(id.as_str()).is_node_id() {
            refusals.push(PushRefusal::BadId(id.clone()));
            continue;
        }
        // Freshly written loc values: what the node holds now that it did not before.
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for raw in was.map(|w| w.locs.as_slice()).unwrap_or_default() {
            *seen.entry(raw.as_str()).or_default() += 1;
        }
        let mut fresh: Vec<&str> = Vec::new();
        for raw in &now.locs {
            match seen.get_mut(raw.as_str()) {
                Some(n) if *n > 0 => *n -= 1,
                _ => fresh.push(raw.as_str()),
            }
        }
        let mut trashed = false;
        let moved = !fresh.is_empty();
        for raw in fresh {
            match Loc::from_json(raw) {
                None => refusals.push(PushRefusal::UnreadableLoc(id.clone())),
                Some(loc) => {
                    let parent = loc.parent.as_str();
                    let is_root = matches!(
                        parent,
                        tree::MANUSCRIPTS_ROOT | tree::NOTES_ROOT | tree::TRASH_ROOT
                    );
                    if !is_root && !new.contains_key(parent) {
                        refusals.push(PushRefusal::MissingParent {
                            node: id.clone(),
                            parent: parent.to_string(),
                        });
                    }
                    trashed |= parent == tree::TRASH_ROOT;
                }
            }
        }
        let took = get_obj(after, &nodes_obj, id).and_then(|obj| read_took(after, &obj));
        if trashed {
            if !took.as_ref().is_some_and(|t: &BTreeSet<NodeId>| t.contains(id.as_str())) {
                refusals.push(PushRefusal::TrashWithoutTook(id.clone()));
            }
        } else if was.is_some() && !moved {
            // A push that writes no location for the node did not delete it (a delete
            // and a restore in one push writes one), so it has no business with `took`.
            let took_before = get_obj(before, &ROOT, "nodes")
                .and_then(|n| get_obj(before, &n, id))
                .and_then(|obj| read_took(before, &obj));
            if took != took_before {
                refusals.push(PushRefusal::TookWithoutDelete(id.clone()));
            }
        }
        if let Some(was) = was
            && !same_ops(&source_ops(before, &was.obj), &source_ops(after, &now.obj))
        {
            refusals.push(PushRefusal::SourceWritten(id.clone()));
        }
        if was.is_none() && !fresh_manuscript_reads(after, &now.obj, id) {
            refusals.push(PushRefusal::ManuscriptSettings(id.clone()));
        }
        card_refusals(before, was.map(|w| &w.obj), after, &now.obj, id, &new, &mut refusals, &mut suspects);
        // The node's body, if this push touched it (any value of it).
        let bodies_before = was.map(|w| w.bodies.as_slice()).unwrap_or_default();
        if now.bodies.as_slice() == bodies_before {
            continue;
        }
        let mut distinct = now.bodies.clone();
        distinct.dedup();
        if distinct.len() > 1 {
            refusals.push(PushRefusal::BodyConflict {
                node: id.clone(),
                bodies: distinct,
            });
            continue;
        }
        let had = was.and_then(|w| w.body.as_ref());
        let Some(body) = &now.body else {
            if let Some(from) = had {
                refusals.push(PushRefusal::BodyRenamed {
                    node: id.clone(),
                    from: from.clone(),
                    to: None,
                });
            }
            continue;
        };
        if had == Some(body) {
            continue;
        }
        if !is_body_name(body) {
            refusals.push(PushRefusal::NotABody {
                node: id.clone(),
                body: body.clone(),
            });
        } else if foreign(body) {
            refusals.push(PushRefusal::ForeignBody {
                node: id.clone(),
                body: body.clone(),
            });
        } else if let Some(from) = had {
            refusals.push(PushRefusal::BodyRenamed {
                node: id.clone(),
                from: from.clone(),
                to: Some(body.clone()),
            });
        } else if !is_own_body(id, body) {
            refusals.push(PushRefusal::NotOwnBody {
                node: id.clone(),
                body: body.clone(),
            });
        }
    }
    refusals.extend(names_a_card_it_saw(after, suspects));

    if refusals.is_empty() { Ok(()) } else { Err(refusals) }
}

/// The ops holding a node's `source` values (conflicts included): the same set exactly
/// when nothing wrote, rewrote or removed it.
fn source_ops(doc: &AutoCommit, obj: &ObjId) -> Vec<ObjId> {
    doc.get_all(obj, "source").unwrap_or_default().into_iter().map(|(_, op)| op).collect()
}

fn same_ops(a: &[ObjId], b: &[ObjId]) -> bool {
    a.len() == b.len() && a.iter().all(|op| b.contains(op))
}

/// The new-manuscript rule (see the module docs) for a node this push made: anything
/// but a manuscript root passes; a root passes when `manuscripts.{id}.levels` reads as a
/// JSON list of names with at least one that is not blank.
fn fresh_manuscript_reads(after: &AutoCommit, obj: &ObjId, id: &str) -> bool {
    let kind = get_str(after, obj, "kind").map(|k| Kind::parse(&k)).unwrap_or_default();
    if kind != Kind::Manuscript {
        return true;
    }
    get_obj(after, &ROOT, "manuscripts")
        .and_then(|all| get_obj(after, &all, id))
        .and_then(|m| get_str(after, &m, "levels"))
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .is_some_and(|levels| levels.iter().any(|l| !l.trim().is_empty()))
}

/// The status list rule (see the module docs): every `meta.statuses` value this push
/// wrote (an op the stored document did not hold) reads as a list the op would store.
fn status_list_refusals(before: &AutoCommit, after: &AutoCommit) -> Vec<PushRefusal> {
    let values = |doc: &AutoCommit| -> Vec<(Option<String>, ObjId)> {
        get_obj(doc, &ROOT, "meta")
            .map(|meta| {
                doc.get_all(&meta, "statuses")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(v, op)| (v.to_str().map(str::to_string), op))
                    .collect()
            })
            .unwrap_or_default()
    };
    let old: Vec<ObjId> = values(before).into_iter().map(|(_, op)| op).collect();
    let mut out = Vec::new();
    for (value, op) in values(after) {
        if old.contains(&op) {
            continue;
        }
        let list = value.and_then(|v| serde_json::from_str::<Vec<plotweb_common::tree::cards::Status>>(&v).ok());
        let why = match &list {
            None => Some("it is not a list of statuses"),
            Some(list) => plotweb_common::tree::cards::check_status_list(list).err(),
        };
        if let Some(why) = why {
            out.push(PushRefusal::StatusList(why.to_string()));
        }
    }
    out
}

/// A freshly written card target that has a card of its own now (a scene: P8a's
/// decision, a card names only notes without one), to be refused only if the writer
/// saw it so ([`names_a_card_it_saw`]).
struct Suspect {
    refusal: PushRefusal,
    /// The op that wrote the target.
    wrote: automerge::ObjId,
    /// The op that gave the target its role (the winning `role` value).
    role: automerge::ObjId,
}

/// The suspects whose writer **saw** the target's role: the change holding the op that
/// gave it the role is the writing change or one of its ancestors. A role given
/// concurrently (another device made the note a scene while this one named it) is not
/// the writer's fault and is never refused: such a target simply is not shown as one.
fn names_a_card_it_saw(after: &AutoCommit, suspects: Vec<Suspect>) -> Vec<PushRefusal> {
    if suspects.is_empty() {
        return Vec::new();
    }
    // Rare (a correct client never names a node with a card), so the history is read
    // only here, from a copy (reading changes needs `&mut`).
    let mut doc = after.clone();
    let changes = doc.get_changes(&[]);
    let holding = |op: &automerge::ObjId| -> Option<ChangeHash> {
        let automerge::ObjId::Id(counter, actor, _) = op else { return None };
        changes
            .iter()
            .find(|c| c.actor_id() == actor && c.start_op().get() <= *counter && *counter <= c.max_op())
            .map(|c| c.hash())
    };
    let deps: HashMap<ChangeHash, Vec<ChangeHash>> =
        changes.iter().map(|c| (c.hash(), c.deps().to_vec())).collect();
    let saw = |by: ChangeHash, seen: ChangeHash| {
        let mut stack = vec![by];
        let mut visited = HashSet::new();
        while let Some(h) = stack.pop() {
            if h == seen {
                return true;
            }
            if visited.insert(h) {
                stack.extend(deps.get(&h).into_iter().flatten().copied());
            }
        }
        false
    };
    suspects
        .into_iter()
        .filter(|s| match (holding(&s.wrote), holding(&s.role)) {
            (Some(by), Some(seen)) => saw(by, seen),
            // An op in no change (not committed): nothing to tell, so nothing refused.
            _ => false,
        })
        .map(|s| s.refusal)
        .collect()
}

/// The winning `role` op of node `target` if it has a card in `doc` (a node, not a
/// manuscript root, with a role).
fn card_of(doc: &AutoCommit, nodes: &BTreeMap<String, NodeState>, target: &str) -> Option<automerge::ObjId> {
    let obj = &nodes.get(target)?.obj;
    let kind = get_str(doc, obj, "kind").map(|k| Kind::parse(&k)).unwrap_or_default();
    if kind != Kind::Node {
        return None;
    }
    match doc.get(obj, "role").ok().flatten() {
        Some((v, op)) if v.to_str().is_some() => Some(op),
        _ => None,
    }
}

/// The scene card rules (see the module docs) for one node: `was` is its map in
/// `before` (none for a node this push made), `now` its map in `after`.
fn card_refusals(
    before: &AutoCommit,
    was: Option<&ObjId>,
    after: &AutoCommit,
    now: &ObjId,
    id: &str,
    nodes: &BTreeMap<String, NodeState>,
    refusals: &mut Vec<PushRefusal>,
    suspects: &mut Vec<Suspect>,
) {
    let names_a_node = |target: &str| NodeId::from(target).is_node_id() && nodes.contains_key(target);
    for key in after.keys(now) {
        let is_cast = key.starts_with(CAST_PREFIX);
        if !is_cast && !matches!(key.as_str(), "pov" | "setting" | "status" | "synopsis") {
            continue;
        }
        // The values this push wrote: op ids the stored node did not hold.
        let old: Vec<automerge::ObjId> = was
            .map(|w| {
                before
                    .get_all(w, key.as_str())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(_, op)| op)
                    .collect()
            })
            .unwrap_or_default();
        let fresh: Vec<(automerge::Value<'_>, automerge::ObjId)> = after
            .get_all(now, key.as_str())
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, op)| !old.contains(op))
            .collect();
        if fresh.is_empty() {
            continue;
        }
        let value = || PushRefusal::CardValue { node: id.to_string(), field: key.clone() };
        let target = |target: &str| PushRefusal::CardTarget {
            node: id.to_string(),
            field: key.clone(),
            target: target.to_string(),
        };
        // A target naming a node that has a card now: refused only if the writer saw
        // it have one (checked once every node is through, [`names_a_card_it_saw`]).
        let mut suspect = |t: &str, wrote: &automerge::ObjId| {
            if let Some(role) = card_of(after, nodes, t) {
                suspects.push(Suspect { refusal: target(t), wrote: wrote.clone(), role });
            }
        };
        if let Some(member) = key.strip_prefix(CAST_PREFIX) {
            if !names_a_node(member) {
                refusals.push(target(member));
            } else if let Some((_, op)) = fresh.iter().find(|(v, _)| cast_order(v).is_some()) {
                suspect(member, op);
            }
            if fresh.iter().any(|(v, _)| cast_order(v).is_none()) {
                refusals.push(value());
            }
            continue;
        }
        let mut wrong_shape = false;
        for (v, op) in &fresh {
            let text = v.to_str();
            match key.as_str() {
                "pov" | "setting" => match text {
                    Some(t) if !names_a_node(t) => refusals.push(target(t)),
                    Some(t) => suspect(t, op),
                    None => wrong_shape = true,
                },
                "synopsis" => {
                    wrong_shape |= !text.is_some_and(|t| t.chars().count() <= MAX_SYNOPSIS_CHARS)
                }
                _ => wrong_shape |= !text.is_some_and(|t| t.len() <= MAX_STATUS_LEN),
            }
        }
        if wrong_shape {
            refusals.push(value());
        }
    }
}
