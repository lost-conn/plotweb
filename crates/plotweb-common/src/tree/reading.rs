//! Reading a manuscript, and what an AI agent may change (phase P, slice P5).
//!
//! Every surface that shows a manuscript to someone other than the author's own binder
//! (export, word counts, search, beta readers, version history, the MCP tools) reads it
//! the same way: [`Tree::sections`], the manuscript's **included** nodes in reading
//! order (title, then body, then children), each with the heading level its role gives
//! it. A flat book (today's every book) reads as its chapters, in order, each at level 1,
//! exactly as the chapter list always did.
//!
//! [`agent_may`] is the rule the MCP tools enforce: an agent may organise notes, but
//! nothing inside a manuscript that a reader would see, and no scene card (P8).

use std::fmt;

use super::{MANUSCRIPTS_ROOT, NOTES_ROOT, NodeId, Role, Tree};

/// One included node of a manuscript, in reading order. See [`Tree::sections`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub id: NodeId,
    /// Edges below the manuscript root: 0 for the root itself, 1 for a chapter of a
    /// migrated book.
    pub depth: usize,
    /// The heading level it is printed under ([`heading_level`]): 1 for the top of the
    /// level stack, 0 for the manuscript root (whose title is the book's, printed as
    /// the book's title or not at all).
    pub heading: usize,
    /// It names a body document.
    pub has_body: bool,
}

/// The heading level of a node with `role` at `depth` below its manuscript root, given
/// the manuscript's level stack: the role's place in the stack (1-based), so a
/// "Chapter" is a chapter heading wherever a move put it (roles are never changed by a
/// move). A node with no role, or a role the stack does not name, falls back to its
/// depth. The root (`depth` 0) has none: 0.
pub fn heading_level(levels: &[String], role: Option<&Role>, depth: usize) -> usize {
    if depth == 0 {
        return 0;
    }
    role.and_then(|r| levels.iter().position(|l| *l == r.0))
        .map(|i| i + 1)
        .unwrap_or(depth)
}

impl Tree {
    /// The **included** nodes of manuscript `root`, in reading order: each node's
    /// title, then its body, then its children, depth first. An excluded node and its
    /// whole subtree are left out, and so is everything that is not under `root`
    /// (notes, the trash, recovered orphans, which sit at the notes root). The root
    /// itself is a section only when it carries a body of its own (depth 0, heading 0).
    ///
    /// Empty when `root` is not a live manuscript root.
    pub fn sections(&self, root: &str, levels: &[String]) -> Vec<Section> {
        let is_root = self
            .get(root)
            .is_some_and(|p| p.parent.as_str() == MANUSCRIPTS_ROOT);
        if !is_root {
            return Vec::new();
        }
        let mut out = Vec::new();
        for step in self.included_reading_order(root) {
            let super::ReadingStep::Title(id) = step else {
                continue;
            };
            // `included_reading_order` already skips excluded subtrees; `included` also
            // rules out anything recovered (never under a manuscript, but cheap to say).
            if !self.included(id.as_str()) {
                continue;
            }
            let Some(record) = self.record(id.as_str()) else {
                continue;
            };
            let has_body = record.body.is_some();
            let depth = self.depth(id.as_str()).unwrap_or(0);
            if depth == 0 && !has_body {
                continue;
            }
            out.push(Section {
                heading: heading_level(levels, record.role.as_ref(), depth),
                depth,
                has_body,
                id,
            });
        }
        out
    }

    /// Whether a node that is not itself excluded would be included if it sat directly
    /// under `parent`: `parent` is a manuscript root or an included node. A virtual
    /// root never includes anything below it this way (only manuscripts sit under
    /// [`MANUSCRIPTS_ROOT`]).
    pub fn includes_children(&self, parent: &str) -> bool {
        !NodeId::from(parent).is_reserved() && self.included(parent)
    }
}

// ── What an agent may change ─────────────────────────────────────────────────

/// A change an AI agent (the MCP tools, `crates/plotweb-server/src/mcp.rs`) asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentEdit<'a> {
    /// A new node (not excluded) under `parent`: a node id or [`NOTES_ROOT`].
    Create { parent: &'a str },
    /// A new title.
    Rename { node: &'a str },
    /// Writing the node's body.
    WriteBody { node: &'a str },
    /// Turning `excluded` on or off.
    SetExcluded { node: &'a str },
    /// A move under `parent` (a node id or [`NOTES_ROOT`]), at any position.
    Move { node: &'a str, parent: &'a str },
    /// Colour, timeline facets, pin: planning data, never prose. Refused on a node with
    /// a role (P8): there `span` and `relative` are its scene card's *When*.
    SetFacets { node: &'a str },
    /// Any field of a scene card (P8, decision Q7 (a)): refused on every node.
    SetCard { node: &'a str },
}

/// Why [`agent_may`] refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentRefusal {
    /// The node is not in the tree.
    NoSuchNode(String),
    /// The node is part of a manuscript a reader sees (included): its title, body and
    /// place are the author's.
    Included(String),
    /// The change would put a node into a manuscript (or take one out of it).
    ChangesManuscript(String),
    /// Excluding or including is the author's call, wherever the node is.
    Exclusion(String),
    /// A scene card (and a scene's time, its *When*) is the author's plan (P8).
    Card(String),
    /// The text of an excluded or cut scene: prose, though no reader sees it now.
    SceneText(String),
}

impl fmt::Display for AgentRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentRefusal::NoSuchNode(id) => write!(f, "{id} is not in this book"),
            AgentRefusal::Included(id) => write!(
                f,
                "{id} is part of the manuscript; its title, text and place are the author's"
            ),
            AgentRefusal::ChangesManuscript(id) => write!(
                f,
                "that would move {id} into or out of the manuscript, which only the author does"
            ),
            AgentRefusal::Exclusion(id) => write!(
                f,
                "only the author decides whether {id} counts as part of the manuscript"
            ),
            AgentRefusal::SceneText(id) => write!(
                f,
                "{id} is a scene or chapter the author has set aside, not a note: its text is the author's"
            ),
            AgentRefusal::Card(id) => write!(
                f,
                "{id} is a scene: its card and its time are the author's plan; suggest a change in a review comment"
            ),
        }
    }
}

impl std::error::Error for AgentRefusal {}

/// Whether an AI agent may make `edit` (phase P, P5: **the ban is anything inside a
/// manuscript**). An agent may never:
///
/// - rename, write the body of, or move an **included** node (a moved chapter is a
///   reordered manuscript, which no tool may do);
/// - move or create a node so that it **becomes** included (prose by the back door);
/// - write the body of a node with a **role**, wherever it is: an excluded or cut scene
///   is prose the author has set aside, not a note;
/// - toggle `excluded` on anything;
/// - write a scene card, on any node (P8, decision Q7 (a): read only), or set the facets
///   of a node with a role, whose `span`/`relative` are its card's *When*.
///
/// Everything else is allowed: notes outside every manuscript (and nodes a manuscript
/// holds but excludes, such as chapter-local notes) can be created, renamed, moved and
/// given facets as before, and facets are planning data even on an included node
/// without a role.
/// Validity of the move itself (cycles, the trash) is [`super::validate_move`]'s job.
pub fn agent_may(tree: &Tree, edit: AgentEdit<'_>) -> Result<(), AgentRefusal> {
    let known = |id: &str| {
        if tree.contains(id) {
            Ok(())
        } else {
            Err(AgentRefusal::NoSuchNode(id.to_string()))
        }
    };
    let parent_ok = |parent: &str| {
        if parent == NOTES_ROOT || tree.contains(parent) {
            Ok(())
        } else {
            Err(AgentRefusal::NoSuchNode(parent.to_string()))
        }
    };
    match edit {
        AgentEdit::Create { parent } => {
            parent_ok(parent)?;
            if parent == MANUSCRIPTS_ROOT || tree.includes_children(parent) {
                return Err(AgentRefusal::ChangesManuscript("a new node".to_string()));
            }
            Ok(())
        }
        AgentEdit::Rename { node } => {
            known(node)?;
            if tree.included(node) {
                return Err(AgentRefusal::Included(node.to_string()));
            }
            Ok(())
        }
        AgentEdit::WriteBody { node } => {
            known(node)?;
            if tree.included(node) {
                return Err(AgentRefusal::Included(node.to_string()));
            }
            // An excluded or cut scene is still the author's prose.
            if super::cards::has_card(tree, node) {
                return Err(AgentRefusal::SceneText(node.to_string()));
            }
            Ok(())
        }
        AgentEdit::SetExcluded { node } => {
            known(node)?;
            Err(AgentRefusal::Exclusion(node.to_string()))
        }
        AgentEdit::Move { node, parent } => {
            known(node)?;
            // Only a manuscript root sits at the top of the manuscripts: never a move
            // there, whatever the node (an excluded one included).
            if parent == MANUSCRIPTS_ROOT {
                return Err(AgentRefusal::ChangesManuscript(node.to_string()));
            }
            parent_ok(parent)?;
            if tree.included(node) {
                return Err(AgentRefusal::Included(node.to_string()));
            }
            let excluded = tree.record(node).is_some_and(|r| r.excluded);
            if !excluded && tree.includes_children(parent) {
                return Err(AgentRefusal::ChangesManuscript(node.to_string()));
            }
            Ok(())
        }
        AgentEdit::SetFacets { node } => {
            known(node)?;
            if super::cards::has_card(tree, node) {
                return Err(AgentRefusal::Card(node.to_string()));
            }
            Ok(())
        }
        AgentEdit::SetCard { node } => {
            known(node)?;
            Err(AgentRefusal::Card(node.to_string()))
        }
    }
}
