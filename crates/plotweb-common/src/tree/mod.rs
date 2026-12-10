//! The project tree (phase P, slice P1): pure logic, no Automerge.
//!
//! **Not wired into anything yet.** No route, sync path or UI calls this in P1; it
//! exists so the server (`plotweb-crdt::project`) and, from P3, the client compute the
//! tree with literally the same code. Two replicas computing different trees from the
//! same document would be the worst bug this restructure could have, which is why
//! there is exactly one implementation and it lives here.
//!
//! # The model
//!
//! A project holds **nodes**. Every node has one home (a parent and a position among
//! its siblings), a title, and optionally a body document of its own. There are two
//! virtual roots, which are ids rather than nodes and are never stored:
//!
//! - [`MANUSCRIPTS_ROOT`] holds the **manuscript roots**: nodes of kind
//!   [`Kind::Manuscript`], one per manuscript, ordered by position. A manuscript root is
//!   the book: its subtree, depth first, is the reading order. Manuscripts never nest
//!   and never move anywhere else; nothing but a manuscript may sit here.
//! - [`NOTES_ROOT`] holds the project-wide notes. Anything outside every manuscript is a
//!   note, and a node whose home is lost (see below) lands here.
//!
//! A migrated book becomes a project whose one manuscript root has the **book's id**
//! (so project id = book id = primary manuscript id), its chapters as that root's
//! children, and its notes tree under the notes root. Per-manuscript settings
//! ([`ManuscriptMeta`]: level names, numbering, typography) are stored beside the node,
//! keyed by its id.
//!
//! A node is **included** — counted, exported, shown to beta readers — when it is a
//! manuscript root or sits under one, and neither it nor anything between it and the
//! root is `excluded`. See [`Tree::included`].
//!
//! # Where a node lives: [`Loc`]
//!
//! `loc` is one last-writer-wins value `{parent, pos, stamp, prev}`, so a parent and a
//! position can never be combined from two different writes. `pos` is a fractional key
//! ([`pos`]); siblings sort by `(pos, id)`. `stamp` is a Lamport stamp
//! `(counter, actor)` where the counter is one more than the highest counter the writer
//! has seen ([`Stamp::next`]). `prev` is where the node was before the write, so a move
//! that has to be undone has somewhere to go back to.
//!
//! # Concurrent moves: [`materialize`]
//!
//! Kleppmann et al.'s move semantics. Every node's loc is replayed in stamp order into
//! an initially empty forest:
//!
//! - A loc whose parent **does not exist** (deleted concurrently, or never written)
//!   makes the node an **orphan**: it goes to the notes root and is flagged
//!   [`Recovery`]. It never counts as included. Its own subtree comes with it.
//! - A loc that would make the node **its own ancestor** is **skipped**: that later move
//!   is undone and the node goes back to `prev`. If `prev` is gone or would also make a
//!   cycle, the node goes to the notes root, flagged [`Recovery::NoFallback`].
//!
//! The result never contains a cycle, contains every node exactly once, and depends only
//! on the set of records — not their order. Undone moves and recovered nodes are
//! reported ([`Tree::undone`], [`Tree::recovered`]) so a later UI can say "a move made on
//! another device conflicted with this one".

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{NoteLinks, RelativeTime, TimeSpan};

pub mod pos;

pub use pos::{PosKey, after, before, between, keys_between, plan_order};

/// The virtual root every manuscript root hangs from. Never a stored node.
pub const MANUSCRIPTS_ROOT: &str = "~manuscripts";
/// The virtual root of the project-wide notes, and where orphans are recovered to.
pub const NOTES_ROOT: &str = "~notes";

// ── Identity ─────────────────────────────────────────────────────────────────

/// A node's id: a UUID v4 string for anything new, the chapter's or note's own id for
/// a migrated one. Ids beginning with `~` are reserved for the virtual roots.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub String);

impl NodeId {
    pub fn new(id: impl Into<String>) -> Self {
        NodeId(id.into())
    }

    pub fn notes_root() -> Self {
        NodeId(NOTES_ROOT.to_string())
    }

    pub fn manuscripts_root() -> Self {
        NodeId(MANUSCRIPTS_ROOT.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// One of the virtual roots' namespace (`~…`).
    pub fn is_reserved(&self) -> bool {
        self.0.starts_with('~')
    }

    /// Usable as a stored node's id: non-empty and not reserved.
    pub fn is_node_id(&self) -> bool {
        !self.0.is_empty() && !self.is_reserved()
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for NodeId {
    fn from(s: &str) -> Self {
        NodeId(s.to_string())
    }
}

impl From<String> for NodeId {
    fn from(s: String) -> Self {
        NodeId(s)
    }
}

impl Borrow<str> for NodeId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// What a node is. Fixed when the node is created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A manuscript root. Lives under [`MANUSCRIPTS_ROOT`] and nowhere else.
    Manuscript,
    /// Everything else: parts, chapters, scenes, notes. What it *is* in a manuscript is
    /// its [`Role`]; whether it counts is where it sits and [`NodeRecord::excluded`].
    #[default]
    Node,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Manuscript => "manuscript",
            Kind::Node => "node",
        }
    }

    /// A stored kind. A word this build does not know reads as [`Kind::Node`]: still a
    /// node, never silently promoted to a root.
    pub fn parse(s: &str) -> Kind {
        match s {
            "manuscript" => Kind::Manuscript,
            _ => Kind::Node,
        }
    }
}

/// A node's role in its manuscript ("Part", "Chapter", "Scene"…): a name from the
/// manuscript's level stack, given at creation from the node's depth and never changed
/// by a move (decision 3 of 2026-12-09).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Role(pub String);

/// How a manuscript numbers its nodes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Numbering {
    /// "Chapter 7" counts across parts.
    #[default]
    Continuous,
    /// Numbering restarts inside each parent.
    PerParent,
}

impl Numbering {
    pub fn as_str(&self) -> &'static str {
        match self {
            Numbering::Continuous => "continuous",
            Numbering::PerParent => "per_parent",
        }
    }

    /// A stored word; an unknown one reads as the default.
    pub fn parse(s: &str) -> Numbering {
        match s {
            "per_parent" => Numbering::PerParent,
            _ => Numbering::Continuous,
        }
    }
}

/// Per-manuscript settings, stored beside the manuscript root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManuscriptMeta {
    /// Level names by depth: `["Part", "Chapter", "Scene"]`. Depth 1 (a direct child of
    /// the root) takes the first; anything deeper than the stack takes the last.
    pub levels: Vec<String>,
    pub numbering: Numbering,
    /// Typography, as the stored JSON string (today's `meta.font_settings`, moved here
    /// because typography is per manuscript).
    pub font_settings_json: String,
}

impl ManuscriptMeta {
    /// The role a node created at `depth` gets. See [`default_role`].
    pub fn role_for_depth(&self, depth: usize) -> Option<Role> {
        default_role(&self.levels, depth)
    }
}

/// The role for a new node at `depth` below its manuscript root: `levels[depth - 1]`,
/// the last level for anything deeper, `None` for the root itself or an empty stack.
pub fn default_role(levels: &[String], depth: usize) -> Option<Role> {
    if depth == 0 || levels.is_empty() {
        return None;
    }
    Some(Role(levels[(depth - 1).min(levels.len() - 1)].clone()))
}

// ── Stamps and locations ─────────────────────────────────────────────────────

/// A Lamport stamp. Ordered by counter, then actor, so it is a total order across
/// every replica.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Stamp {
    pub counter: u64,
    pub actor: String,
}

impl Stamp {
    /// The stamp for a new write by `actor`: one more than the highest counter seen.
    /// "Seen" must include every stamp in the writer's document, so a write made after
    /// seeing another always outranks it.
    pub fn next<'a>(seen: impl IntoIterator<Item = &'a Stamp>, actor: &str) -> Stamp {
        let max = seen.into_iter().map(|s| s.counter).max().unwrap_or(0);
        Stamp {
            counter: max + 1,
            actor: actor.to_string(),
        }
    }
}

/// Where a node was before a write moved it: its fallback if the move is undone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prev {
    pub parent: NodeId,
    pub pos: PosKey,
}

/// Where a node lives. Stored as one whole JSON value ([`Loc::to_json`]) so its parent
/// and position always change together:
///
/// ```json
/// {"parent":"…","pos":"V","stamp":{"counter":7,"actor":"…"},"prev":{"parent":"…","pos":"W"}}
/// ```
///
/// `prev` is absent for a node's first placement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loc {
    pub parent: NodeId,
    pub pos: PosKey,
    pub stamp: Stamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<Prev>,
}

impl Loc {
    pub fn to_json(&self) -> String {
        // Plain data with string keys: serialisation cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A stored loc, or `None` if it is not one (a malformed position key included).
    /// Unknown fields are ignored, so a later build can add some.
    pub fn from_json(json: &str) -> Option<Loc> {
        serde_json::from_str(json).ok()
    }

    /// The winner among concurrently written locs: the highest stamp. Two writes with
    /// equal stamps (which no writer here produces) fall back to their JSON, so the
    /// choice is still the same on every replica.
    pub fn latest(values: impl IntoIterator<Item = Loc>) -> Option<Loc> {
        values.into_iter().max_by(|a, b| {
            a.stamp
                .cmp(&b.stamp)
                .then_with(|| a.to_json().cmp(&b.to_json()))
        })
    }
}

// ── Records ──────────────────────────────────────────────────────────────────

/// Everything a note already carries beside its title — today's `book:` facets, plus
/// `collapsed` (which syncs today, so it stays in the document).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facets {
    pub color: Option<String>,
    pub collapsed: bool,
    pub span: Option<TimeSpan>,
    pub relative: Option<RelativeTime>,
    pub entity: bool,
    pub pinned: bool,
    /// Containment in time — a separate hierarchy from the tree, as today.
    pub event_parent: Option<String>,
    /// Edges derived from the body. `Some` even when empty if one is stored, so a
    /// stored empty index survives a round trip.
    pub links: Option<NoteLinks>,
}

/// One node as the project document stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeRecord {
    pub id: NodeId,
    pub title: String,
    pub kind: Kind,
    pub role: Option<Role>,
    /// Takes part in its manuscript's numbering (a prologue is not numbered).
    pub numbered: bool,
    /// Parked: stays where it is but neither it nor its subtree counts.
    pub excluded: bool,
    /// The body document's id, named explicitly: `chapter:X` / `note:Y` for a migrated
    /// node, `node:Z` for a new one. The prefix is just part of the name; nothing may
    /// branch on it.
    pub body: Option<String>,
    pub facets: Facets,
    /// `None` when the stored loc is missing or unreadable: the node is then an orphan.
    pub loc: Option<Loc>,
}

impl NodeRecord {
    /// A blank node of `kind`: numbered, included, no body, no facets, no loc.
    pub fn new(id: impl Into<NodeId>, kind: Kind) -> Self {
        NodeRecord {
            id: id.into(),
            title: String::new(),
            kind,
            role: None,
            numbered: true,
            excluded: false,
            body: None,
            facets: Facets::default(),
            loc: None,
        }
    }
}

// ── The materialised tree ────────────────────────────────────────────────────

/// A node where the tree put it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub record: NodeRecord,
    /// A node id or one of the virtual roots.
    pub parent: NodeId,
    /// The key it sorts by among its siblings (`None`, sorting first, only for an
    /// orphan with no readable loc).
    pub pos: Option<PosKey>,
}

/// A move [`materialize`] had to undo because it would have made a cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoneMove {
    pub node: NodeId,
    /// The move that lost.
    pub attempted: Loc,
    /// Where the node went instead: `prev`'s parent, or [`NOTES_ROOT`].
    pub placed_under: NodeId,
}

/// Why a node was recovered to the notes root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    /// Its parent no longer exists (deleted, typically concurrently with a move into it).
    ParentMissing,
    /// It has no readable loc at all.
    NoLocation,
    /// Its loc names a parent it may not have (the manuscripts root, a reserved id).
    InvalidParent,
    /// Its move was undone and `prev` was gone or would also have made a cycle.
    NoFallback,
}

/// The materialised project tree. Build it with [`materialize`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    nodes: BTreeMap<NodeId, Placed>,
    children: BTreeMap<NodeId, Vec<NodeId>>,
    undone: Vec<UndoneMove>,
    recovered: BTreeMap<NodeId, Recovery>,
}

/// One step of reading order: a node's title, then (if it has one) its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadingStep {
    Title(NodeId),
    Body(NodeId),
}

/// Why [`validate_move`] refused a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveRefusal {
    NoSuchNode,
    NoSuchParent,
    /// Manuscript roots stay under [`MANUSCRIPTS_ROOT`].
    ManuscriptRootsDoNotMove,
    /// Only manuscript roots may sit under [`MANUSCRIPTS_ROOT`].
    NotAManuscript,
    /// A node cannot be its own parent.
    IntoItself,
    /// A node cannot move under its own descendant.
    IntoOwnSubtree,
}

impl fmt::Display for MoveRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MoveRefusal::NoSuchNode => "no such node",
            MoveRefusal::NoSuchParent => "no such parent",
            MoveRefusal::ManuscriptRootsDoNotMove => "a manuscript root cannot move",
            MoveRefusal::NotAManuscript => "only manuscripts sit at the top",
            MoveRefusal::IntoItself => "a node cannot be its own parent",
            MoveRefusal::IntoOwnSubtree => "a node cannot move into its own subtree",
        })
    }
}

impl Tree {
    /// Every placed node, by id.
    pub fn nodes(&self) -> impl Iterator<Item = &Placed> {
        self.nodes.values()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Placed> {
        self.nodes.get(id)
    }

    pub fn record(&self, id: &str) -> Option<&NodeRecord> {
        self.nodes.get(id).map(|p| &p.record)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    /// `parent`'s children in order. `parent` may be a node or a virtual root.
    pub fn children(&self, parent: &str) -> &[NodeId] {
        self.children.get(parent).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The manuscript roots, in order.
    pub fn manuscripts(&self) -> &[NodeId] {
        self.children(MANUSCRIPTS_ROOT)
    }

    /// The top-level notes, in order.
    pub fn top_notes(&self) -> &[NodeId] {
        self.children(NOTES_ROOT)
    }

    pub fn parent(&self, id: &str) -> Option<&NodeId> {
        self.nodes.get(id).map(|p| &p.parent)
    }

    /// `id`'s ancestors, nearest first, up to its top root and **excluding** the
    /// virtual roots: a chapter's is `[manuscript]`, a top-level note's is empty.
    pub fn ancestry(&self, id: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut at = self.parent(id);
        while let Some(p) = at {
            if p.is_reserved() {
                break;
            }
            out.push(p.clone());
            at = self.parent(p.as_str());
        }
        out
    }

    /// The manuscript root `id` belongs to (itself, for a root), or [`NOTES_ROOT`].
    pub fn root_of(&self, id: &str) -> Option<NodeId> {
        let placed = self.nodes.get(id)?;
        if placed.parent.as_str() == MANUSCRIPTS_ROOT {
            return Some(placed.record.id.clone());
        }
        match self.ancestry(id).last() {
            Some(top)
                if self.parent(top.as_str()).map(NodeId::as_str) == Some(MANUSCRIPTS_ROOT) =>
            {
                Some(top.clone())
            }
            _ => Some(NodeId::notes_root()),
        }
    }

    /// Edges between `id` and its root ([`Tree::root_of`]): a manuscript root is at 0,
    /// a chapter or a top-level note at 1.
    pub fn depth(&self, id: &str) -> Option<usize> {
        let placed = self.nodes.get(id)?;
        if placed.parent.as_str() == MANUSCRIPTS_ROOT {
            return Some(0);
        }
        let ancestry = self.ancestry(id);
        let in_manuscript = ancestry.last().is_some_and(|top| {
            self.parent(top.as_str()).map(NodeId::as_str) == Some(MANUSCRIPTS_ROOT)
        });
        Some(if in_manuscript {
            ancestry.len()
        } else {
            ancestry.len() + 1
        })
    }

    /// Whether `node` lies strictly below `of`.
    pub fn is_descendant(&self, node: &str, of: &str) -> bool {
        let mut at = self.parent(node);
        while let Some(p) = at {
            if p.as_str() == of {
                return true;
            }
            at = self.parent(p.as_str());
        }
        false
    }

    /// `id` and everything below it, depth first in sibling order.
    pub fn subtree(&self, id: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        if let Some(p) = self.nodes.get(id) {
            self.preorder(&p.record.id, &mut out);
        }
        out
    }

    fn preorder(&self, id: &NodeId, out: &mut Vec<NodeId>) {
        out.push(id.clone());
        for child in self.children(id.as_str()) {
            self.preorder(child, out);
        }
    }

    /// Whether `id` counts as manuscript text: it is a manuscript root or under one,
    /// nothing from it up to that root is excluded, and it was not recovered.
    pub fn included(&self, id: &str) -> bool {
        let Some(placed) = self.nodes.get(id) else {
            return false;
        };
        if self.recovered.contains_key(id) || placed.record.excluded {
            return false;
        }
        if placed.parent.as_str() == MANUSCRIPTS_ROOT {
            return true;
        }
        let mut at = &placed.parent;
        loop {
            match self.nodes.get(at.as_str()) {
                Some(p) if p.record.excluded => return false,
                Some(p) if p.parent.as_str() == MANUSCRIPTS_ROOT => return true,
                Some(p) => at = &p.parent,
                None => return false,
            }
        }
    }

    /// Reading order below `root` (a node or a virtual root), depth first: each node's
    /// title, then its body if it has one, then its children. The root itself is
    /// included when it is a node.
    pub fn reading_order(&self, root: &str) -> Vec<ReadingStep> {
        self.reading(root, false)
    }

    /// [`Tree::reading_order`] without excluded subtrees: what an export of `root`
    /// prints.
    pub fn included_reading_order(&self, root: &str) -> Vec<ReadingStep> {
        self.reading(root, true)
    }

    fn reading(&self, root: &str, skip_excluded: bool) -> Vec<ReadingStep> {
        let mut out = Vec::new();
        let mut stack: Vec<&NodeId> = Vec::new();
        if let Some(p) = self.nodes.get(root) {
            stack.push(&p.record.id);
        } else {
            stack.extend(self.children(root).iter().rev());
        }
        while let Some(id) = stack.pop() {
            let Some(p) = self.nodes.get(id.as_str()) else {
                continue;
            };
            if skip_excluded && p.record.excluded {
                continue;
            }
            out.push(ReadingStep::Title(id.clone()));
            if p.record.body.is_some() {
                out.push(ReadingStep::Body(id.clone()));
            }
            stack.extend(self.children(id.as_str()).iter().rev());
        }
        out
    }

    /// Moves that [`materialize`] undid, by node id.
    pub fn undone(&self) -> &[UndoneMove] {
        &self.undone
    }

    /// Nodes recovered to the notes root, and why.
    pub fn recovered(&self) -> &BTreeMap<NodeId, Recovery> {
        &self.recovered
    }

    pub fn is_recovered(&self, id: &str) -> bool {
        self.recovered.contains_key(id)
    }

    /// Every stamp in the tree's records — the "seen" set for [`Stamp::next`].
    pub fn stamps(&self) -> impl Iterator<Item = &Stamp> {
        self.nodes
            .values()
            .filter_map(|p| p.record.loc.as_ref().map(|l| &l.stamp))
    }

    /// Keys that put `node` at `index` among `parent`'s children (counted without
    /// `node` itself), re-keying neighbours only when a tie leaves no room. Returns
    /// `(node id, key)` pairs to write; `node`'s own entry is always among them.
    pub fn plan_insert(&self, parent: &str, index: usize, node: &NodeId) -> Vec<(NodeId, PosKey)> {
        let mut items: Vec<(NodeId, Option<PosKey>)> = self
            .children(parent)
            .iter()
            .filter(|c| *c != node)
            .map(|c| {
                (
                    c.clone(),
                    self.nodes.get(c.as_str()).and_then(|p| p.pos.clone()),
                )
            })
            .collect();
        let at = index.min(items.len());
        items.insert(at, (node.clone(), None));
        plan_order(&items)
            .into_iter()
            .map(|(i, key)| (items[i].0.clone(), key))
            .collect()
    }
}

/// Check a move before anything is written. Refuses cycles, moving a manuscript root,
/// putting a non-manuscript at the top, and unknown nodes or parents.
pub fn validate_move(tree: &Tree, node: &str, new_parent: &str) -> Result<(), MoveRefusal> {
    let placed = tree.get(node).ok_or(MoveRefusal::NoSuchNode)?;
    if placed.record.kind == Kind::Manuscript {
        return Err(MoveRefusal::ManuscriptRootsDoNotMove);
    }
    if new_parent == MANUSCRIPTS_ROOT {
        return Err(MoveRefusal::NotAManuscript);
    }
    if new_parent != NOTES_ROOT && !tree.contains(new_parent) {
        return Err(MoveRefusal::NoSuchParent);
    }
    if new_parent == node {
        return Err(MoveRefusal::IntoItself);
    }
    if tree.is_descendant(new_parent, node) {
        return Err(MoveRefusal::IntoOwnSubtree);
    }
    Ok(())
}

/// Of two records claiming the same id, the one to keep: the higher loc stamp, then the
/// greater debug rendering — arbitrary, but the same everywhere.
fn prefer(candidate: &NodeRecord, existing: &NodeRecord) -> bool {
    let stamp = |r: &NodeRecord| r.loc.as_ref().map(|l| l.stamp.clone());
    match stamp(candidate).cmp(&stamp(existing)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => format!("{candidate:?}") > format!("{existing:?}"),
    }
}

enum Target {
    Ok,
    Missing,
    Invalid,
}

/// Build the tree from a set of records. Deterministic and independent of input order;
/// see the module docs for the rules.
///
/// Records with an id that is empty or reserved are ignored (no writer here creates
/// one). If two records share an id, the one with the higher stamp is used.
pub fn materialize(records: impl IntoIterator<Item = NodeRecord>) -> Tree {
    let mut live: BTreeMap<NodeId, NodeRecord> = BTreeMap::new();
    for record in records {
        if !record.id.is_node_id() {
            continue;
        }
        match live.get(&record.id) {
            Some(existing) if !prefer(&record, existing) => {}
            _ => {
                live.insert(record.id.clone(), record);
            }
        }
    }

    // Replay state: who is attached under whom so far.
    let mut parent: HashMap<NodeId, NodeId> = HashMap::new();
    let mut pos: HashMap<NodeId, Option<PosKey>> = HashMap::new();
    let mut undone: Vec<UndoneMove> = Vec::new();
    let mut recovered: BTreeMap<NodeId, Recovery> = BTreeMap::new();

    let target = |id: &NodeId| -> Target {
        if id.as_str() == NOTES_ROOT {
            Target::Ok
        } else if id.is_reserved() || id.0.is_empty() {
            Target::Invalid
        } else if live.contains_key(id) {
            Target::Ok
        } else {
            Target::Missing
        }
    };
    // Would hanging `node` under `under` close a loop, given what is attached so far?
    fn cycles(parent: &HashMap<NodeId, NodeId>, node: &NodeId, under: &NodeId) -> bool {
        let mut at = under;
        loop {
            if at == node {
                return true;
            }
            match parent.get(at) {
                Some(p) => at = p,
                None => return false,
            }
        }
    }

    // Manuscript roots first: they are fixed at the top whatever their loc says.
    for record in live.values().filter(|r| r.kind == Kind::Manuscript) {
        parent.insert(record.id.clone(), NodeId::manuscripts_root());
        pos.insert(
            record.id.clone(),
            record.loc.as_ref().map(|l| l.pos.clone()),
        );
    }

    // Everything else in stamp order (no loc first; they cannot cycle anyway).
    let mut order: Vec<&NodeRecord> = live
        .values()
        .filter(|r| r.kind != Kind::Manuscript)
        .collect();
    order.sort_by(|a, b| {
        let key = |r: &NodeRecord| r.loc.as_ref().map(|l| l.stamp.clone());
        key(a).cmp(&key(b)).then_with(|| a.id.cmp(&b.id))
    });

    let mut pending: Vec<&NodeRecord> = Vec::new();
    for record in order {
        let id = &record.id;
        let Some(loc) = &record.loc else {
            parent.insert(id.clone(), NodeId::notes_root());
            pos.insert(id.clone(), None);
            recovered.insert(id.clone(), Recovery::NoLocation);
            continue;
        };
        let lost = match target(&loc.parent) {
            Target::Missing => Some(Recovery::ParentMissing),
            Target::Invalid => Some(Recovery::InvalidParent),
            Target::Ok => None,
        };
        if let Some(why) = lost {
            // An orphan: its parent is gone. Recovered to the notes root, not to
            // `prev` — the place it was moved *to* no longer exists, so it is shown as
            // recovered rather than quietly put back somewhere.
            parent.insert(id.clone(), NodeId::notes_root());
            pos.insert(id.clone(), Some(loc.pos.clone()));
            recovered.insert(id.clone(), why);
            continue;
        }
        if !cycles(&parent, id, &loc.parent) {
            parent.insert(id.clone(), loc.parent.clone());
            pos.insert(id.clone(), Some(loc.pos.clone()));
            continue;
        }
        // The move would make the node its own ancestor: undo it, back to `prev`.
        match &loc.prev {
            Some(prev)
                if matches!(target(&prev.parent), Target::Ok)
                    && !cycles(&parent, id, &prev.parent) =>
            {
                parent.insert(id.clone(), prev.parent.clone());
                pos.insert(id.clone(), Some(prev.pos.clone()));
                undone.push(UndoneMove {
                    node: id.clone(),
                    attempted: loc.clone(),
                    placed_under: prev.parent.clone(),
                });
            }
            // Decided once everything else is placed.
            _ => pending.push(record),
        }
    }

    // A skipped move whose `prev` was unusable mid-replay: try `prev` once more against
    // the finished tree, else the notes root.
    for record in pending {
        let id = &record.id;
        let Some(loc) = &record.loc else { continue };
        let (under, at) = match &loc.prev {
            Some(prev)
                if matches!(target(&prev.parent), Target::Ok)
                    && !cycles(&parent, id, &prev.parent) =>
            {
                (prev.parent.clone(), prev.pos.clone())
            }
            _ => {
                recovered.insert(id.clone(), Recovery::NoFallback);
                (NodeId::notes_root(), loc.pos.clone())
            }
        };
        parent.insert(id.clone(), under.clone());
        pos.insert(id.clone(), Some(at));
        undone.push(UndoneMove {
            node: id.clone(),
            attempted: loc.clone(),
            placed_under: under,
        });
    }
    undone.sort_by(|a, b| a.node.cmp(&b.node));

    let mut children: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    let mut nodes: BTreeMap<NodeId, Placed> = BTreeMap::new();
    for (id, record) in live {
        let under = parent.remove(&id).unwrap_or_else(NodeId::notes_root);
        let at = pos.remove(&id).flatten();
        children.entry(under.clone()).or_default().push(id.clone());
        nodes.insert(
            id,
            Placed {
                record,
                parent: under,
                pos: at,
            },
        );
    }
    for kids in children.values_mut() {
        kids.sort_by(|a, b| {
            let (pa, pb) = (&nodes[a].pos, &nodes[b].pos);
            pa.cmp(pb).then_with(|| a.cmp(b))
        });
    }

    Tree {
        nodes,
        children,
        undone,
        recovered,
    }
}

#[cfg(test)]
mod tests;
