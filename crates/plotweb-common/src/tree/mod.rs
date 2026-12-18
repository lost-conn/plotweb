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
//! its siblings), a title, and optionally a body document of its own. There are three
//! virtual roots, which are ids rather than nodes and are never stored:
//!
//! - [`MANUSCRIPTS_ROOT`] holds the **manuscript roots**: nodes of kind
//!   [`Kind::Manuscript`], one per manuscript, ordered by position. A manuscript root is
//!   the book: its subtree, depth first, is the reading order. Manuscripts never nest
//!   and never move anywhere else (except to the trash); nothing but a manuscript may
//!   sit here.
//! - [`NOTES_ROOT`] holds the project-wide notes. Anything outside every manuscript is a
//!   note, and a node whose home is lost (see below) lands here.
//! - [`TRASH_ROOT`] holds what was deleted. See *Deleting* below.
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
//! # Deleting: the trash
//!
//! Deleting a node is a **move to [`TRASH_ROOT`]**, written on the node the user
//! deleted, together with what it **took**: the ids of its materialised subtree at that
//! moment, itself included ([`NodeRecord::took`]). Nothing under it is written and no
//! stored node is ever removed. A node is deleted exactly when its *materialised*
//! ancestry reaches the trash ([`Tree::is_deleted`]), with one exception below. So a
//! child that another device moved out of the subtree while this one deleted it
//! survives where it was moved. A delete and a move of the same node are two writes of
//! one loc: the higher stamp wins, as for any two moves. Emptying the trash (garbage
//! collection) is later work.
//!
//! **A node placed into a subtree that was deleted concurrently is not deleted with
//! it.** Under a node `T` the trash holds directly, any node that is not in `T`'s
//! `took` was not in `T` when the deleter deleted it: it was moved or created in
//! concurrently (writers here never move anything into the trash's subtrees,
//! [`validate_move`]). It reappears at the notes root, flagged
//! [`Recovery::ParentDeleted`] (so never included), with its own subtree; the nodes in
//! `took` go to the trash with `T`. This is exact: it does not depend on stamps or on
//! how many writes either side made. Concurrent deletes of one node record the union
//! of what each took (a node any deleter saw in `T` was in it). A `T` with no readable
//! `took` (a hostile or damaged document) rescues nothing.
//!
//! `took` is its own field, not part of the loc, so it outlives every later write of
//! `T`'s loc: a settle (see `plotweb_crdt::project`), and a restore that is undone back
//! into the trash, keep it; only the next delete replaces it. Restoring `T` while a
//! node is rescued from it does not move the rescued node: its loc still names its place
//! inside `T`, so once `T` is live again it is back there, unflagged. A node is never
//! shown twice: every node has exactly one parent.
//!
//! # Concurrent moves: [`materialize`]
//!
//! Kleppmann et al.'s move semantics. Every node's loc is replayed in stamp order into
//! an initially empty forest:
//!
//! - A loc whose parent **does not exist** (never written, or a reserved id) makes the
//!   node an **orphan**: it goes to the notes root and is flagged [`Recovery`]. It never
//!   counts as included. Its own subtree comes with it.
//! - A loc that would make the node **its own ancestor** is **skipped**: that later move
//!   is undone and the node goes back to `prev`. If `prev` is gone or would also make a
//!   cycle, the node goes to the notes root, flagged [`Recovery::NoFallback`].
//! - A node whose winning loc **cannot be read** (a newer build's format, say) is not
//!   given an older loc in its place: it goes to the notes root flagged
//!   [`Recovery::UnreadableLocation`]. Nothing rewrites it implicitly, but a user
//!   moving or deleting that node writes a fresh, readable loc over it.
//! - Nothing may sit more than [`MAX_DEPTH`] levels down. A replay step that would have
//!   to look further up than that is treated like a cycle, and a node that still ends
//!   up too deep is cut loose to its branch's top ([`Recovery::TooDeep`]). Writers here
//!   never produce such a tree; this only bounds the work a hostile document causes.
//! - Then nodes placed into a deleted subtree concurrently with the delete are rescued
//!   to the notes root ([`Recovery::ParentDeleted`]; see *Deleting* above).
//!
//! The result never contains a cycle, contains every node exactly once, and depends only
//! on the set of records — not their order. Undone moves and recovered nodes are
//! reported ([`Tree::undone`], [`Tree::recovered`]) so a later UI can say "a move made on
//! another device conflicted with this one".

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{NoteLinks, RelativeTime, TimeSpan};

pub mod cards;
mod pages;
pub mod pos;
mod reading;
pub mod source;

pub use pages::{
    FlowSection, Opening, Page, PageKind, TextEdges, compose, default_page_level, is_plain,
    openings, page_level,
};
pub use cards::Card;
pub use source::{ManuscriptSource, draft_number, draft_title};
pub use reading::{AgentEdit, AgentRefusal, Section, agent_may, heading_level};

pub use pos::{
    MAX_KEY_LEN, PosKey, Salt, after, before, between, between_unique, keys_between,
    keys_between_unique, plan_order,
};

/// The virtual root every manuscript root hangs from. Never a stored node.
pub const MANUSCRIPTS_ROOT: &str = "~manuscripts";
/// The virtual root of the project-wide notes, and where orphans are recovered to.
pub const NOTES_ROOT: &str = "~notes";
/// The virtual root deleted nodes are moved to. See the module docs.
pub const TRASH_ROOT: &str = "~trash";

/// The deepest a node may sit, counting the virtual roots' children as level 1 (a
/// manuscript root, a top-level note). Manuscripts need three or four levels and notes
/// rarely ten; the cap exists to bound the work a hostile document can cause.
pub const MAX_DEPTH: usize = 64;

/// The highest stamp counter anyone may write or read: the largest integer a
/// JavaScript number holds exactly, so every reader agrees on it. A loc with a higher
/// counter is unreadable. Ordinary use gains one per write.
pub const MAX_COUNTER: u64 = (1 << 53) - 1;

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

    pub fn trash_root() -> Self {
        NodeId(TRASH_ROOT.to_string())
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
    /// The level that starts a new page for a reader, by name; `None` (nothing stored,
    /// or a value that is not a word) is the default, and so is a name the stack no
    /// longer has. Read it through [`ManuscriptMeta::page_level`].
    pub page_level: Option<String>,
    /// Whether readers are shown the titles of what flows inside a page (scenes).
    /// `false` (the default, stored only once changed) puts a scene break there instead.
    pub show_titles: bool,
}

impl ManuscriptMeta {
    /// The role a node created at `depth` gets. See [`default_role`].
    pub fn role_for_depth(&self, depth: usize) -> Option<Role> {
        default_role(&self.levels, depth)
    }

    /// The level that starts a new page, as a 1-based place in the stack ([`page_level`]).
    pub fn page_level(&self) -> usize {
        page_level(&self.levels, self.page_level.as_deref())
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
    /// seeing another always outranks it. Saturates at [`MAX_COUNTER`] (unreachable in
    /// practice: a write a second for 285 million years).
    ///
    /// **Saturation is a hostile-peer-only degradation.** Only a peer writing counters
    /// at or near the cap can get there. The document then still converges (stamps
    /// still totally order every write, ties going to the actor), but a write no longer
    /// outranks what it has seen: a later move may tie with or lose to the hostile
    /// value, so placements can stop following the user. Nothing is lost or shown
    /// twice. A counter *above* the cap (or not an integer) makes that loc unreadable
    /// rather than winning silently ([`Recovery::UnreadableLocation`]); the user can
    /// still move or delete that node, which overwrites the value.
    pub fn next<'a>(seen: impl IntoIterator<Item = &'a Stamp>, actor: &str) -> Stamp {
        let max = seen.into_iter().map(|s| s.counter).max().unwrap_or(0);
        Stamp {
            counter: next_counter(max),
            actor: actor.to_string(),
        }
    }
}

/// One more than `seen`, saturating at [`MAX_COUNTER`].
pub fn next_counter(seen: u64) -> u64 {
    seen.saturating_add(1).min(MAX_COUNTER)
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

    /// A stored loc, or `None` if it is not one: malformed JSON, a malformed position
    /// key, or a counter above [`MAX_COUNTER`]. Unknown fields are ignored, so a later
    /// build can add some.
    pub fn from_json(json: &str) -> Option<Loc> {
        serde_json::from_str::<Loc>(json)
            .ok()
            .filter(|loc| loc.stamp.counter <= MAX_COUNTER)
    }

    /// The loc a node uses, from every raw value stored for it (Automerge keeps all of
    /// a conflict's values). The winner is chosen by stamp **before** anything else is
    /// parsed, so a value this build cannot read still wins if its stamp is highest —
    /// and then the result is [`LocRead::Unreadable`], never the best value this build
    /// happens to understand. Falling back silently would show a node where a newer
    /// device no longer has it, and let this build's next write clobber that move.
    ///
    /// Ranking: the stamp's counter (any size) and actor, read leniently; a value with
    /// no readable stamp ranks below every value with one. Ties fall back to the raw
    /// text, so the choice is the same everywhere.
    pub fn read<'a>(raw: impl IntoIterator<Item = &'a str>) -> LocRead {
        let winner = raw
            .into_iter()
            .max_by(|a, b| raw_rank(a).cmp(&raw_rank(b)).then_with(|| a.cmp(b)));
        match winner {
            None => LocRead::Missing,
            Some(raw) => match Loc::from_json(raw) {
                Some(loc) => LocRead::Readable(loc),
                None => LocRead::Unreadable,
            },
        }
    }

    /// The counter of a raw stored value, if it has a readable one no higher than
    /// [`MAX_COUNTER`] — even when the rest of the value is unreadable. A writer's next
    /// counter must outrank these too.
    pub fn raw_counter(raw: &str) -> Option<u64> {
        raw_rank(raw)
            .map(|(counter, _)| counter)
            .filter(|c| *c <= MAX_COUNTER)
    }
}

/// What [`Loc::read`] made of a node's stored values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocRead {
    /// Nothing stored.
    Missing,
    /// The winning value cannot be read.
    Unreadable,
    Readable(Loc),
}

/// `(counter, actor)` read leniently from a raw loc value: as much of the stamp as can
/// be made out, whatever the rest says. A counter beyond `u64` ranks as `u64::MAX`.
fn raw_rank(raw: &str) -> Option<(u64, String)> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let stamp = value.get("stamp")?;
    let counter = stamp.get("counter")?;
    let counter = counter
        .as_u64()
        .or_else(|| counter.as_f64().filter(|f| *f >= 0.0).map(|_| u64::MAX))?;
    let actor = stamp
        .get("actor")
        .and_then(|a| a.as_str())
        .unwrap_or_default()
        .to_string();
    Some((counter, actor))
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
    /// The scene card (phase P, P8): read on every node, shown only on a node with a
    /// role ([`cards::has_card`]). Its *When* is `facets.span`/`facets.relative`.
    pub card: Card,
    /// `None` when the stored loc is missing or unreadable: the node is then an orphan.
    pub loc: Option<Loc>,
    /// The winning stored loc exists but cannot be read ([`LocRead::Unreadable`]):
    /// `loc` is `None`, and the node is recovered as
    /// [`Recovery::UnreadableLocation`] rather than [`Recovery::NoLocation`].
    pub loc_unreadable: bool,
    /// What the node's last delete took: the ids of its materialised subtree when it
    /// was deleted, itself included. Consulted only while the node is in the trash
    /// directly: a node under it that is not listed was placed there concurrently and
    /// is rescued (see the module docs, *Deleting*). Written only by a delete; kept
    /// through every other write. `None`: never deleted, or not readable.
    pub took: Option<BTreeSet<NodeId>>,
    /// Where a copy came from (phase P, P9e; `docs/phase-p9-manuscripts.md` §4.3), as
    /// stored: on a manuscript root made by *Duplicate as draft*, a JSON
    /// [`ManuscriptSource`]; on a node copied with it, the id of the node it was copied
    /// from. Provenance only: no behaviour reads it. Written once, when the server makes
    /// the copy, and never changed or removed ([`source`]).
    pub source: Option<String>,
}

impl NodeRecord {
    /// A blank node of `kind`: numbered, included, no body, no facets, no card, no loc.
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
            card: Card::default(),
            loc: None,
            loc_unreadable: false,
            took: None,
            source: None,
        }
    }

    /// Set the loc from what [`Loc::read`] made of the stored values.
    pub fn set_loc(&mut self, read: LocRead) {
        (self.loc, self.loc_unreadable) = match read {
            LocRead::Missing => (None, false),
            LocRead::Unreadable => (None, true),
            LocRead::Readable(loc) => (Some(loc), false),
        };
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
    /// Its parent does not exist: no node with that id was ever written here.
    ParentMissing,
    /// It was placed inside a subtree that was deleted concurrently (or, from a hostile
    /// document, after), so it is not deleted with it: it is shown at the notes root
    /// instead, with its own subtree. See the module docs, *Deleting*.
    ParentDeleted,
    /// It has no readable loc at all.
    NoLocation,
    /// Its loc names a parent it may not have (the manuscripts root, a reserved id).
    InvalidParent,
    /// Its move was undone and `prev` was gone or would also have made a cycle.
    NoFallback,
    /// Its winning loc cannot be read by this build (a newer format, or damage). It is
    /// shown at the notes root. Nothing here rewrites its loc implicitly (settling and
    /// the legacy adapter leave it alone), but a user moving or deleting it writes a
    /// fresh loc over it.
    UnreadableLocation,
    /// It would have sat deeper than [`MAX_DEPTH`]; it was cut loose to its branch's
    /// top (the notes root, or the trash for a deleted subtree).
    TooDeep,
}

/// The materialised project tree. Build it with [`materialize`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    nodes: BTreeMap<NodeId, Placed>,
    children: BTreeMap<NodeId, Vec<NodeId>>,
    undone: Vec<UndoneMove>,
    recovered: BTreeMap<NodeId, Recovery>,
    /// Everything whose ancestry reaches [`TRASH_ROOT`].
    deleted: BTreeSet<NodeId>,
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
    /// The new parent is deleted (in the trash).
    ParentDeleted,
    /// The trash is reached by deleting, not by moving.
    IntoTrash,
    /// The node, or its subtree, would sit deeper than [`MAX_DEPTH`].
    TooDeep,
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
            MoveRefusal::ParentDeleted => "the new parent is deleted",
            MoveRefusal::IntoTrash => "the trash is reached by deleting",
            MoveRefusal::TooDeep => "the tree would be too deep",
        })
    }
}

impl Tree {
    /// Every placed node, by id — deleted ones included (see [`Tree::is_deleted`]).
    pub fn nodes(&self) -> impl Iterator<Item = &Placed> {
        self.nodes.values()
    }

    /// Every node that is not deleted.
    pub fn live_nodes(&self) -> impl Iterator<Item = &Placed> {
        self.nodes
            .values()
            .filter(|p| !self.deleted.contains(&p.record.id))
    }

    /// Every node, deleted ones included.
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

    /// Whether `id` is a node at all, deleted or not.
    pub fn contains(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    /// Whether `id` is a node that is not deleted.
    pub fn is_live(&self, id: &str) -> bool {
        self.nodes.contains_key(id) && !self.deleted.contains(id)
    }

    /// Whether `id` is deleted: its materialised ancestry reaches [`TRASH_ROOT`].
    pub fn is_deleted(&self, id: &str) -> bool {
        self.deleted.contains(id)
    }

    /// `parent`'s children in order. `parent` may be a node or a virtual root.
    pub fn children(&self, parent: &str) -> &[NodeId] {
        self.children.get(parent).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The manuscript roots, in order (deleted ones are in the trash, not here).
    pub fn manuscripts(&self) -> &[NodeId] {
        self.children(MANUSCRIPTS_ROOT)
    }

    /// The top-level notes, in order.
    pub fn top_notes(&self) -> &[NodeId] {
        self.children(NOTES_ROOT)
    }

    /// The deleted nodes the trash holds directly (each with its subtree), in order.
    pub fn trash(&self) -> &[NodeId] {
        self.children(TRASH_ROOT)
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

    /// The virtual root `id`'s branch hangs from.
    fn top(&self, id: &str) -> Option<&NodeId> {
        let mut at = self.parent(id)?;
        while !at.is_reserved() {
            at = self.parent(at.as_str())?;
        }
        Some(at)
    }

    /// The manuscript root `id` belongs to (itself, for a root), [`NOTES_ROOT`] for a
    /// note, [`TRASH_ROOT`] for a deleted node.
    pub fn root_of(&self, id: &str) -> Option<NodeId> {
        let placed = self.nodes.get(id)?;
        if placed.parent.as_str() == MANUSCRIPTS_ROOT {
            return Some(placed.record.id.clone());
        }
        match self.top(id).map(NodeId::as_str) {
            Some(TRASH_ROOT) => Some(NodeId::trash_root()),
            Some(MANUSCRIPTS_ROOT) => self.ancestry(id).last().cloned(),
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
        let in_manuscript = self.top(id).map(NodeId::as_str) == Some(MANUSCRIPTS_ROOT);
        Some(if in_manuscript {
            ancestry.len()
        } else {
            ancestry.len() + 1
        })
    }

    /// Levels below the virtual roots: 1 for a manuscript root or a top-level note.
    /// What [`MAX_DEPTH`] caps.
    pub fn level(&self, id: &str) -> Option<usize> {
        self.nodes.get(id).map(|_| self.ancestry(id).len() + 1)
    }

    /// Levels in `id`'s subtree, itself included (1 for a leaf).
    pub fn height(&self, id: &str) -> usize {
        let mut deepest = 0;
        let mut stack: Vec<(&NodeId, usize)> = match self.nodes.get(id) {
            Some(p) => vec![(&p.record.id, 1)],
            None => return 0,
        };
        while let Some((at, h)) = stack.pop() {
            deepest = deepest.max(h);
            stack.extend(self.children(at.as_str()).iter().map(|c| (c, h + 1)));
        }
        deepest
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
        let mut stack: Vec<&NodeId> = match self.nodes.get(id) {
            Some(p) => vec![&p.record.id],
            None => return out,
        };
        while let Some(at) = stack.pop() {
            out.push(at.clone());
            stack.extend(self.children(at.as_str()).iter().rev());
        }
        out
    }

    /// Whether `id` counts as manuscript text: it is a manuscript root or under one,
    /// nothing from it up to that root is excluded, and it was not recovered. A deleted
    /// node never counts (its branch ends in the trash).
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

    /// Nodes recovered to the notes root (or, for [`Recovery::TooDeep`] in a deleted
    /// subtree, the trash), and why.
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

    /// The key that puts `node` at `index` among `parent`'s children (counted without
    /// `node` itself), salted so that no other writer can produce it. Only `node` is
    /// written: neighbours are never re-keyed.
    ///
    /// If the two neighbours at `index` share a key (only a hand-edited document or a
    /// salt collision makes one), there is no room between them and `node` goes just
    /// after every sibling holding that key. `None` only when the key would pass
    /// [`MAX_KEY_LEN`].
    pub fn plan_insert(
        &self,
        parent: &str,
        index: usize,
        node: &NodeId,
        salt: &Salt,
    ) -> Option<PosKey> {
        let siblings: Vec<Option<&PosKey>> = self
            .children(parent)
            .iter()
            .filter(|c| *c != node)
            .map(|c| self.nodes.get(c.as_str()).and_then(|p| p.pos.as_ref()))
            .collect();
        let at = index.min(siblings.len());
        let lo = siblings[..at].iter().rev().find_map(|k| *k);
        let mut hi = siblings[at..].iter().find_map(|k| *k);
        if let (Some(l), Some(h)) = (lo, hi)
            && l >= h
        {
            hi = siblings[at..].iter().flatten().find(|k| **k > l).copied();
        }
        between_unique(lo, hi, salt)
    }
}

/// Check a move before anything is written. Refuses cycles, moving a manuscript root,
/// putting a non-manuscript at the top, moving into the trash or a deleted node, a tree
/// deeper than [`MAX_DEPTH`], and unknown nodes or parents. Moving a deleted node to a
/// live parent is allowed: that restores it there. So is moving a node whose loc this
/// build cannot read: it is shown at the notes root, and the move is the user placing
/// it, with a fresh readable loc.
pub fn validate_move(tree: &Tree, node: &str, new_parent: &str) -> Result<(), MoveRefusal> {
    let placed = tree.get(node).ok_or(MoveRefusal::NoSuchNode)?;
    if placed.record.kind == Kind::Manuscript {
        return Err(MoveRefusal::ManuscriptRootsDoNotMove);
    }
    if new_parent == MANUSCRIPTS_ROOT {
        return Err(MoveRefusal::NotAManuscript);
    }
    if new_parent == TRASH_ROOT {
        return Err(MoveRefusal::IntoTrash);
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
    if tree.is_deleted(new_parent) {
        return Err(MoveRefusal::ParentDeleted);
    }
    let parent_level = tree.level(new_parent).unwrap_or(0);
    if parent_level + tree.height(node) > MAX_DEPTH {
        return Err(MoveRefusal::TooDeep);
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

/// Would hanging `node` under `under` close a loop, given what is attached so far? Also
/// `true` when finding out would mean walking more than [`MAX_DEPTH`] levels up: such a
/// placement is refused like a cycle, which bounds the replay at `O(n · MAX_DEPTH)`.
fn cycles(parent: &HashMap<NodeId, NodeId>, node: &NodeId, under: &NodeId) -> bool {
    let mut at = under;
    for _ in 0..=MAX_DEPTH {
        if at == node {
            return true;
        }
        match parent.get(at) {
            Some(p) => at = p,
            None => return false,
        }
    }
    true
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
        if id.as_str() == NOTES_ROOT || id.as_str() == TRASH_ROOT {
            Target::Ok
        } else if id.is_reserved() || id.0.is_empty() {
            Target::Invalid
        } else if live.contains_key(id) {
            Target::Ok
        } else {
            Target::Missing
        }
    };

    // Manuscript roots first: they are fixed at the top (or in the trash) whatever
    // else their loc says.
    for record in live.values().filter(|r| r.kind == Kind::Manuscript) {
        let trashed = record
            .loc
            .as_ref()
            .is_some_and(|l| l.parent.as_str() == TRASH_ROOT);
        let top = if trashed {
            NodeId::trash_root()
        } else {
            NodeId::manuscripts_root()
        };
        parent.insert(record.id.clone(), top);
        // A manuscript root whose loc is unreadable stays at the top (its only other
        // home is the trash, and nothing here can tell); `loc_unreadable` on its record
        // is the flag. Nothing rewrites it implicitly; a user deleting it writes a
        // fresh loc.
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
            let why = if record.loc_unreadable {
                Recovery::UnreadableLocation
            } else {
                Recovery::NoLocation
            };
            recovered.insert(id.clone(), why);
            continue;
        };
        let lost = match target(&loc.parent) {
            Target::Missing => Some(Recovery::ParentMissing),
            Target::Invalid => Some(Recovery::InvalidParent),
            Target::Ok => None,
        };
        if let Some(why) = lost {
            // An orphan: its parent does not exist. Recovered to the notes root, not to
            // `prev` — the place it was moved *to* is not there, so it is shown as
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

    let sort_key = |id: &NodeId, pos: &HashMap<NodeId, Option<PosKey>>| {
        (pos.get(id).cloned().flatten(), id.clone())
    };
    let mut children: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for id in live.keys() {
        let under = parent.get(id).cloned().unwrap_or_else(NodeId::notes_root);
        children.entry(under).or_default().push(id.clone());
    }
    for kids in children.values_mut() {
        kids.sort_by_cached_key(|id| sort_key(id, &pos));
    }

    // Placed into a deleted subtree concurrently: rescued to the notes root. For each
    // node T the trash holds directly, walk down its subtree; a node T's delete did not
    // take (it was not in T's subtree when the deleter deleted T) is shown at the notes
    // root, flagged `ParentDeleted`, with its own subtree, and not walked further.
    // Everything T took stays deleted with it. A T with no readable `took` rescues
    // nothing. Depends only on the records and the replay's result.
    let mut rescued: Vec<NodeId> = Vec::new();
    for top in children.get(TRASH_ROOT).into_iter().flatten() {
        let Some(took) = live.get(top).and_then(|r| r.took.as_ref()) else {
            continue;
        };
        let mut stack: Vec<&NodeId> = children.get(top).into_iter().flatten().collect();
        while let Some(id) = stack.pop() {
            if took.contains(id) {
                stack.extend(children.get(id).into_iter().flatten());
            } else {
                rescued.push(id.clone());
            }
        }
    }
    for id in rescued {
        if let Some(old) = parent.insert(id.clone(), NodeId::notes_root())
            && let Some(kids) = children.get_mut(&old)
        {
            kids.retain(|k| *k != id);
        }
        children
            .entry(NodeId::notes_root())
            .or_default()
            .push(id.clone());
        recovered.insert(id, Recovery::ParentDeleted);
    }

    // Depth: walk down from the virtual roots, cutting anything below MAX_DEPTH loose to
    // its branch's top. The replay is acyclic, so every node is reached exactly once.
    let mut cut: Vec<(NodeId, NodeId)> = Vec::new();
    let mut deleted: BTreeSet<NodeId> = BTreeSet::new();
    for top in [MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT] {
        let home = if top == TRASH_ROOT {
            NodeId::trash_root()
        } else {
            NodeId::notes_root()
        };
        let mut queue: VecDeque<(NodeId, usize)> = children
            .get(top)
            .into_iter()
            .flatten()
            .map(|c| (c.clone(), 1))
            .collect();
        while let Some((id, level)) = queue.pop_front() {
            let level = if level > MAX_DEPTH {
                cut.push((id.clone(), home.clone()));
                1
            } else {
                level
            };
            if top == TRASH_ROOT {
                deleted.insert(id.clone());
            }
            queue.extend(
                children
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .map(|c| (c.clone(), level + 1)),
            );
        }
    }
    for (id, home) in cut {
        if let Some(old) = parent.insert(id.clone(), home.clone())
            && let Some(kids) = children.get_mut(&old)
        {
            kids.retain(|k| *k != id);
        }
        children.entry(home).or_default().push(id.clone());
        recovered.insert(id, Recovery::TooDeep);
    }
    for top in [NOTES_ROOT, TRASH_ROOT] {
        if let Some(kids) = children.get_mut(top) {
            kids.sort_by_cached_key(|id| sort_key(id, &pos));
        }
    }
    children.retain(|_, kids| !kids.is_empty());

    let mut nodes: BTreeMap<NodeId, Placed> = BTreeMap::new();
    for (id, record) in live {
        let under = parent.remove(&id).unwrap_or_else(NodeId::notes_root);
        let at = pos.remove(&id).flatten();
        nodes.insert(
            id,
            Placed {
                record,
                parent: under,
                pos: at,
            },
        );
    }

    Tree {
        nodes,
        children,
        undone,
        recovered,
        deleted,
    }
}

#[cfg(test)]
mod tests;
