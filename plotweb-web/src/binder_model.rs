//! The binder's view of a project (phase P, P7c; `docs/phase-p7-binder.md` §1).
//!
//! Pure: rows from a [`Project`], where a drop lands, what a refusal or a move is told
//! as, and the undone-move notices. The page (`pages::book::binder`) renders these and
//! `crate::local_project` writes the moves; nothing here touches a signal, so all of it
//! is tested on the host.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use plotweb_common::tree::{
    Kind, ManuscriptMeta, MoveRefusal, NOTES_ROOT, NodeId, Numbering, Recovery, TRASH_ROOT, Tree,
};
use plotweb_crdt::project::{Project, binder};

/// Which part of the binder a row is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Area {
    /// Under manuscript root `.0` (the root row itself too).
    Manuscript(String),
    Notes,
    Trash,
}

/// Which editor a row opens in (decision 2, Q2: by role).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// The manuscript view (a manuscript root).
    Manuscript,
    /// The manuscript (chapter) editor: the node has a role, or counts as manuscript
    /// text without one (a merge can leave that; the ops never do).
    Chapter,
    /// The note editor: no role, and not included.
    Note,
}

/// Which editor node `id` opens in: the manuscript view for a manuscript root, the
/// chapter editor for a node with a role **or** an included one, the note editor only
/// for a role-less node that does not count (an included node's text is manuscript
/// text: the note editor would refuse its saves).
pub fn opens_of(tree: &Tree, id: &str) -> Option<Opens> {
    let record = tree.record(id)?;
    Some(if record.kind == Kind::Manuscript {
        Opens::Manuscript
    } else if plotweb_crdt::project::native::edits_as_note(tree, id) {
        // The one rule, shared with the server's re-derivation of a note's link index
        // (`native::reindex_body`): only what opens here has its body scanned for sigils.
        Opens::Note
    } else {
        Opens::Chapter
    })
}

/// One visible row of the binder.
#[derive(Clone, Debug, PartialEq)]
pub struct BinderRow {
    pub id: String,
    pub area: Area,
    /// Indent: 0 for a manuscript root, a top-level note or a trashed item.
    pub depth: usize,
    pub title: String,
    pub role: Option<String>,
    /// The number shown before the title (§1.3).
    pub numeral: Option<u32>,
    /// Counted as manuscript text.
    pub included: bool,
    /// Its own `excluded` flag (a dimmed row whose subtree follows).
    pub excluded: bool,
    /// Inside a manuscript but not counted (its own flag or an ancestor's).
    pub dimmed: bool,
    pub numbered: bool,
    /// Why the tree put it at the notes root, in plain words.
    pub recovered: Option<String>,
    pub has_children: bool,
    pub collapsed: bool,
    pub body: Option<String>,
    /// Facet glyphs (notes).
    pub entity: bool,
    pub event: bool,
    pub color: Option<String>,
    pub opens: Opens,
    /// The body documents counted for this row's word count: its own and every included
    /// one below it, for an included row; none for an excluded row or a note (§1.2).
    pub counted: Vec<String>,
    /// Its role is the stack's last level, reached by nesting deeper than the stack
    /// goes (Q1: shown, not silently surprising).
    pub beyond_stack: bool,
    /// Its scene card's status (P8b, Q6 (a)): the dot before the word count.
    pub status: Option<crate::scene_card_model::StatusView>,
    /// Its scene card's POV, by title (the row's tooltip).
    pub pov: Option<String>,
}

impl BinderRow {
    /// The row's tooltip: its role (and why, beyond the stack), then the card's status
    /// and POV (Q6 (a)).
    pub fn tip(&self) -> String {
        let role = match (&self.role, self.beyond_stack) {
            (Some(role), true) => format!(
                "{role}: nested deeper than the level stack goes, so it takes its last level. Set the levels in the manuscript view."
            ),
            (Some(role), false) => role.clone(),
            (None, _) => String::new(),
        };
        let card = crate::scene_card_model::row_tip(self.status.as_ref(), self.pov.as_deref());
        match (role.is_empty(), card.is_empty()) {
            (_, true) => role,
            (true, false) => card,
            (false, false) => format!("{role} \u{b7} {card}"),
        }
    }
}

/// Everything the binder renders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BinderView {
    /// The project it is of: the page of another one must not show it.
    pub book_id: String,
    pub rows: Vec<BinderRow>,
    /// The manuscripts' and the notes' rows as if nothing were collapsed: what a filter
    /// shows, so a match under a collapsed row is never counted and hidden (display only;
    /// the collapse state is not touched).
    pub open_rows: Vec<BinderRow>,
    /// Manuscript roots, in order, with their settings.
    pub manuscripts: Vec<(String, ManuscriptMeta)>,
    /// Body documents of the included sections of every manuscript (the header total).
    pub included_bodies: Vec<String>,
    pub trash_count: usize,
    /// How many live notes the notes root holds (top level).
    pub notes_count: usize,
    /// Every scene card (P8b), by node id, trashed nodes' too.
    pub cards: BTreeMap<String, crate::scene_card_model::CardData>,
    /// What each node a card names is now (live, in the trash, missing).
    pub named: BTreeMap<String, crate::scene_card_model::Named>,
    /// The project's status list (`meta.statuses`, or the starting one).
    pub statuses: Vec<plotweb_common::tree::cards::Status>,
    /// Every live scene, for the timeline's Manuscripts zone and the note rail (P8c).
    pub scenes: Vec<crate::scenes_model::SceneLine>,
    /// Each note's "Appears in", for every note some card names (one walk, P8c).
    pub appears: BTreeMap<String, crate::scenes_model::AppearsView>,
    /// The manuscripts in binder order: (root id, title).
    pub manuscript_titles: Vec<(String, String)>,
    /// Every node of every manuscript, collapsed ones' children too, depth first (the
    /// manuscript filter's walk, P8d: [`filter_rows`]).
    pub ms_nodes: Vec<MsNode>,
}

/// One node of a manuscript, as the manuscript filter reads it (P8d).
#[derive(Clone, Debug, PartialEq)]
pub struct MsNode {
    pub id: String,
    /// `None` for the manuscript root.
    pub parent: Option<String>,
    /// It has a scene card (a node with a role, Q1 (b)): what the filter narrows.
    pub card: bool,
    /// Counted as manuscript text.
    pub included: bool,
    /// Its own body (its words, when it matches).
    pub body: Option<String>,
    pub role: Option<String>,
}

impl BinderView {
    pub fn row(&self, id: &str) -> Option<&BinderRow> {
        self.rows.iter().find(|r| r.id == id)
    }

    /// The level stack of the manuscript `id` belongs to (the first manuscript's for a
    /// note).
    pub fn levels_for(&self, id: &str) -> Vec<String> {
        let root = match self.row(id).map(|r| &r.area) {
            Some(Area::Manuscript(root)) => Some(root.clone()),
            _ => None,
        };
        self.manuscripts
            .iter()
            .find(|(m, _)| root.as_deref().is_none_or(|r| r == m))
            .map(|(_, meta)| meta.levels.clone())
            .unwrap_or_default()
    }
}

/// Plain words for a recovery reason (§1.2), naming the deleted parent when known.
pub fn recovery_text(why: Recovery) -> &'static str {
    match why {
        Recovery::ParentDeleted => "was moved into something on another device while that was being deleted",
        Recovery::ParentMissing => "its place was never synced here",
        Recovery::NoLocation | Recovery::UnreadableLocation => "its place could not be read",
        Recovery::InvalidParent => "its place was not a valid one",
        Recovery::NoFallback => "two moves on two devices crossed, and neither place was left",
        Recovery::TooDeep => "it would have been nested too deeply",
    }
}

/// The rows of `project`'s binder: each manuscript's tree, the notes tree, and the
/// trash's own items (not their contents). Children of a collapsed row are left out.
pub fn build(book_id: &str, project: &Project) -> BinderView {
    let tree = project.tree();
    let metas = project.manuscripts();
    let mut view = BinderView { book_id: book_id.to_string(), ..Default::default() };
    (view.cards, view.named) = crate::scene_card_model::collect(&tree);
    view.statuses = project.statuses();
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    for root in tree.manuscripts() {
        let meta = metas.get(root).cloned().unwrap_or_default();
        let numerals = binder::numerals(&tree, root.as_str(), &meta);
        crate::scenes_model::labels_of(&tree, root.as_str(), &meta, &numerals, &mut labels);
        let deepest_hidden = meta.levels.len() > 1;
        let deepest = meta.levels.last().cloned();
        let ctx = Ctx {
            tree: &tree,
            statuses: &view.statuses,
            area: Area::Manuscript(root.0.clone()),
            numerals: &numerals,
            hide_numeral_of: if deepest_hidden { deepest } else { None },
            levels: meta.levels.clone(),
        };
        push(&ctx, root, 0, false, &mut view.rows);
        push(&ctx, root, 0, true, &mut view.open_rows);
        for section in tree.sections(root.as_str(), &meta.levels) {
            if let Some(body) = tree.record(section.id.as_str()).and_then(|r| r.body.clone()) {
                view.included_bodies.push(body);
            }
        }
        for id in tree.subtree(root.as_str()) {
            let Some(record) = tree.record(id.as_str()) else { continue };
            view.ms_nodes.push(MsNode {
                parent: (id != *root).then(|| tree.parent(id.as_str()).map(|p| p.0.clone())).flatten(),
                card: plotweb_common::tree::cards::has_card(&tree, id.as_str()),
                included: tree.included(id.as_str()),
                body: record.body.clone(),
                role: record.role.as_ref().map(|r| r.0.clone()),
                id: id.0,
            });
        }
        view.manuscripts.push((root.0.clone(), meta));
    }
    let none = BTreeMap::new();
    let statuses = view.statuses.clone();
    let ctx = Ctx { tree: &tree, statuses: &statuses, area: Area::Notes, numerals: &none, hide_numeral_of: None, levels: Vec::new() };
    for note in tree.top_notes() {
        push(&ctx, note, 0, false, &mut view.rows);
        push(&ctx, note, 0, true, &mut view.open_rows);
    }
    view.notes_count = tree.top_notes().len();
    for gone in tree.trash() {
        if let Some(mut row) = row_of(&Ctx { area: Area::Trash, ..ctx.clone() }, gone, 0) {
            row.has_children = false;
            row.dimmed = true;
            view.rows.push(row);
        }
    }
    view.trash_count = tree.trash().len();
    view.scenes = crate::scenes_model::scene_lines(&tree, &labels, &view.statuses);
    // Which scenes are units: in a manuscript, by [`units`]; a cut one, by the rule for
    // an excluded node (no live child with a card), since nothing under it is read.
    let ms_units: BTreeSet<String> = units(&view).into_iter().map(str::to_string).collect();
    let in_ms: BTreeSet<String> = view.ms_nodes.iter().map(|n| n.id.clone()).collect();
    for line in &mut view.scenes {
        line.unit = if in_ms.contains(&line.id) {
            ms_units.contains(line.id.as_str())
        } else {
            !tree
                .children(line.id.as_str())
                .iter()
                .any(|c| tree.is_live(c.as_str()) && plotweb_common::tree::cards::has_card(&tree, c.as_str()))
        };
    }
    view.appears = crate::scenes_model::appears_views(&tree, &labels);
    view.manuscript_titles = crate::scenes_model::manuscript_titles(&tree);
    view
}

#[derive(Clone)]
struct Ctx<'a> {
    tree: &'a Tree,
    statuses: &'a [plotweb_common::tree::cards::Status],
    area: Area,
    numerals: &'a BTreeMap<NodeId, u32>,
    hide_numeral_of: Option<String>,
    levels: Vec<String>,
}

/// `id`'s row and its descendants', a collapsed row's children left out unless
/// `all_open`.
fn push(ctx: &Ctx, id: &NodeId, depth: usize, all_open: bool, out: &mut Vec<BinderRow>) {
    let Some(row) = row_of(ctx, id, depth) else { return };
    let open = all_open || !row.collapsed;
    out.push(row);
    if open {
        for child in ctx.tree.children(id.as_str()) {
            push(ctx, child, depth + 1, all_open, out);
        }
    }
}

fn row_of(ctx: &Ctx, id: &NodeId, depth: usize) -> Option<BinderRow> {
    let tree = ctx.tree;
    let record = tree.record(id.as_str())?;
    let in_manuscript = matches!(ctx.area, Area::Manuscript(_));
    let is_root = record.kind == Kind::Manuscript;
    let included = in_manuscript && tree.included(id.as_str());
    let role = record.role.as_ref().map(|r| r.0.clone());
    let numeral = ctx.numerals.get(id).copied().filter(|_| {
        ctx.hide_numeral_of.is_none() || role.as_deref() != ctx.hide_numeral_of.as_deref()
    });
    let counted = if included || is_root {
        let mut docs = Vec::new();
        collect_counted(tree, id, &mut docs);
        docs
    } else {
        Vec::new()
    };
    let tree_depth = tree.depth(id.as_str()).unwrap_or(0);
    let card = plotweb_common::tree::cards::has_card(tree, id.as_str()).then_some(&record.card);
    let beyond_stack = in_manuscript
        && !is_root
        && !ctx.levels.is_empty()
        && tree_depth > ctx.levels.len()
        && role.as_deref() == ctx.levels.last().map(|s| s.as_str());
    Some(BinderRow {
        id: id.0.clone(),
        area: ctx.area.clone(),
        depth,
        title: record.title.clone(),
        role: role.clone(),
        numeral,
        included,
        excluded: record.excluded,
        dimmed: in_manuscript && !is_root && !included,
        numbered: record.numbered,
        recovered: tree.recovered().get(id).map(|why| recovery_text(*why).to_string()),
        has_children: !tree.children(id.as_str()).is_empty(),
        collapsed: record.facets.collapsed,
        body: record.body.clone(),
        entity: record.facets.entity,
        event: record.facets.span.is_some() || record.facets.relative.is_some(),
        color: record.facets.color.clone(),
        opens: opens_of(tree, id.as_str()).unwrap_or(Opens::Note),
        counted,
        beyond_stack,
        status: card
            .and_then(|c| c.status.as_deref())
            .map(|k| crate::scene_card_model::status_view(ctx.statuses, k)),
        pov: card.and_then(|c| c.pov.as_ref()).map(|p| crate::scene_card_model::target_name(tree, p.as_str())),
    })
}

/// `id`'s own body and every included body below it.
fn collect_counted(tree: &Tree, id: &NodeId, out: &mut Vec<String>) {
    if let Some(body) = tree.record(id.as_str()).and_then(|r| r.body.clone()) {
        out.push(body);
    }
    for child in tree.children(id.as_str()) {
        if tree.included(child.as_str()) {
            collect_counted(tree, child, out);
        }
    }
}

/// The sum of `docs`' counts in `counts`.
pub fn words_of(docs: &[String], counts: &HashMap<String, u64>) -> u64 {
    docs.iter().filter_map(|d| counts.get(d)).sum()
}

// ── The manuscript view's outline (P8b) ──────────────────────────────────────

/// One item of the manuscript view's outline (§1.2; the mockup's `outline()`): a node
/// that holds others is a heading, and the nodes that hold nothing are cards, those
/// side by side grouped into one row of cards.
#[derive(Clone, Debug, PartialEq)]
pub enum OutlineItem {
    Heading(Tile),
    Cards(Vec<Tile>),
}

/// A section in the outline: what its heading or card shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: String,
    /// Nesting below the manuscript root (1 for the top level).
    pub depth: usize,
    pub numeral: Option<u32>,
    pub role: Option<String>,
    pub title: String,
    /// The card's synopsis, else "" (a card), or "3 items" for a heading.
    pub line: String,
    /// The card's POV, by title.
    pub pov: Option<String>,
    pub status: Option<crate::scene_card_model::StatusView>,
    /// The bodies its word count adds up (none when it is not counted).
    pub counted: Vec<String>,
    /// Inside the manuscript but not counted (excluded, or under an excluded node).
    pub dimmed: bool,
    /// Shown only because something under it matches the manuscript filter (P8d).
    pub muted: bool,
    pub opens: Opens,
}

/// The outline of manuscript `root` of `project`: every section, collapsed rows
/// included, in binder order. Numerals are the binder's.
pub fn outline(project: &Project, root: &str) -> Vec<OutlineItem> {
    let tree = project.tree();
    let meta = project.manuscripts().get(root).cloned().unwrap_or_default();
    let numerals = binder::numerals(&tree, root, &meta);
    let hide = (meta.levels.len() > 1).then(|| meta.levels.last().cloned()).flatten();
    let statuses = project.statuses();
    let mut out = Vec::new();
    outline_walk(&tree, root, 1, &numerals, hide.as_deref(), &statuses, &mut out);
    out
}

fn outline_walk(
    tree: &Tree,
    id: &str,
    depth: usize,
    numerals: &BTreeMap<NodeId, u32>,
    hide: Option<&str>,
    statuses: &[plotweb_common::tree::cards::Status],
    out: &mut Vec<OutlineItem>,
) {
    for child in tree.children(id) {
        let Some(record) = tree.record(child.as_str()) else { continue };
        let kids = tree.children(child.as_str()).len();
        let role = record.role.as_ref().map(|r| r.0.clone());
        let included = tree.included(child.as_str());
        let card = plotweb_common::tree::cards::has_card(tree, child.as_str()).then_some(&record.card);
        let tile = Tile {
            id: child.0.clone(),
            depth,
            numeral: numerals.get(child).copied().filter(|_| hide.is_none() || role.as_deref() != hide),
            role: role.clone(),
            title: record.title.clone(),
            line: match (kids, card.and_then(|c| c.synopsis.clone())) {
                (_, Some(text)) if kids == 0 => text,
                (0, None) => String::new(),
                (1, _) => "1 item".to_string(),
                (n, _) => format!("{n} items"),
            },
            pov: card.and_then(|c| c.pov.as_ref()).map(|p| crate::scene_card_model::target_name(tree, p.as_str())),
            status: card.and_then(|c| c.status.as_deref()).map(|k| crate::scene_card_model::status_view(statuses, k)),
            counted: if included {
                let mut docs = Vec::new();
                collect_counted(tree, child, &mut docs);
                docs
            } else {
                Vec::new()
            },
            dimmed: !included,
            muted: false,
            opens: opens_of(tree, child.as_str()).unwrap_or(Opens::Chapter),
        };
        if kids == 0 {
            match out.last_mut() {
                Some(OutlineItem::Cards(row)) if row.last().is_some_and(|t| t.depth == depth) => row.push(tile),
                _ => out.push(OutlineItem::Cards(vec![tile])),
            }
        } else {
            out.push(OutlineItem::Heading(tile));
            outline_walk(tree, child.as_str(), depth + 1, numerals, hide, statuses, out);
        }
    }
}

// ── The manuscript filter (P8d) ──────────────────────────────────────────────

/// One thing the manuscript filter's chips filter on (§5): a status of the list (or a
/// key a scene still holds that the list no longer has), no status, a note that is some
/// scene's POV, or no POV. The label is what the chip read when it was switched on;
/// the bar reads the current one ([`scene_chips`]).
#[derive(Clone, Debug, PartialEq)]
pub enum SceneTerm {
    Status { key: String, label: String },
    NoStatus,
    Pov { id: String, title: String },
    NoPov,
}

impl crate::pages::book::notes_filter::ChipTerm for SceneTerm {
    fn key(&self) -> String {
        match self {
            SceneTerm::Status { key, .. } => format!("status:{key}"),
            SceneTerm::NoStatus => "status:-".to_string(),
            SceneTerm::Pov { id, .. } => format!("pov:{id}"),
            SceneTerm::NoPov => "pov:-".to_string(),
        }
    }

    fn label(&self) -> String {
        match self {
            SceneTerm::Status { label, .. } => label.clone(),
            SceneTerm::NoStatus => "no status".to_string(),
            SceneTerm::Pov { title, .. } => title.clone(),
            SceneTerm::NoPov => "no POV".to_string(),
        }
    }
}

impl SceneTerm {
    /// Whether a scene whose card is `card` holds this term.
    pub fn held_by(&self, card: &crate::scene_card_model::CardData) -> bool {
        match self {
            SceneTerm::Status { key, .. } => card.status.as_deref() == Some(key.as_str()),
            SceneTerm::NoStatus => card.status.is_none(),
            SceneTerm::Pov { id, .. } => card.pov.as_deref() == Some(id.as_str()),
            SceneTerm::NoPov => card.pov.is_none(),
        }
    }

    /// Which group of the bar the chip sits in.
    pub fn is_status(&self) -> bool {
        matches!(self, SceneTerm::Status { .. } | SceneTerm::NoStatus)
    }
}

/// The manuscript filter: the notes filter's chips and rule
/// ([`crate::pages::book::notes_filter::ChipFilter`]), over scene terms.
pub type SceneFilter = crate::pages::book::notes_filter::ChipFilter<SceneTerm>;

/// The chips the manuscript's bar offers (§5): every status of the list in its order,
/// then every key a unit of a manuscript ([`units`]) holds that the list no longer has
/// (so nothing vanishes, §2.4), then *no status*; every note that is the POV of a unit,
/// by title, then *no POV*. A status or POV set only on a container (a chapter holding
/// scenes) offers no chip: it could match nothing.
pub fn scene_chips(view: &BinderView) -> Vec<SceneTerm> {
    let units = units(view);
    let mut out: Vec<SceneTerm> = view
        .statuses
        .iter()
        .map(|s| SceneTerm::Status { key: s.key.clone(), label: s.label.clone() })
        .collect();
    let mut stray: BTreeSet<&str> = BTreeSet::new();
    let mut povs: BTreeMap<&str, String> = BTreeMap::new();
    for node in view.ms_nodes.iter().filter(|n| units.contains(n.id.as_str())) {
        let Some(card) = view.cards.get(&node.id).filter(|c| c.live) else { continue };
        if let Some(key) = card.status.as_deref()
            && !view.statuses.iter().any(|s| s.key == key)
        {
            stray.insert(key);
        }
        if let Some(pov) = card.pov.as_deref() {
            povs.entry(pov).or_insert_with(|| {
                let chip = crate::scene_card_model::Chip {
                    id: pov.to_string(),
                    named: view.named.get(pov).cloned().unwrap_or(crate::scene_card_model::Named::Missing),
                };
                chip.shown()
            });
        }
    }
    out.extend(stray.into_iter().map(|k| SceneTerm::Status { key: k.to_string(), label: k.to_string() }));
    out.push(SceneTerm::NoStatus);
    let mut povs: Vec<(String, &str)> = povs.into_iter().map(|(id, title)| (title, id)).collect();
    povs.sort();
    out.extend(povs.into_iter().map(|(title, id)| SceneTerm::Pov { id: id.to_string(), title }));
    out.push(SceneTerm::NoPov);
    out
}

/// What the manuscript filter does to the manuscripts (§5), worked out once per write of
/// the project or change of the filter ([`filter_rows`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneRows {
    /// A filter is on (one of its chips is still offered).
    pub active: bool,
    /// Manuscript nodes shown: a match, an ancestor of one, or a manuscript root.
    pub shown: BTreeSet<String>,
    /// Of those, the ones shown only on the way to a match (dimmed), roots excepted.
    pub muted: BTreeSet<String>,
    /// The manuscript's units (its included leaves, [`is_unit`]) that match, and all of
    /// them (the header's count).
    pub matched: usize,
    pub total: usize,
    /// Of the matches, those a reader meets (included) or not: "nothing matches" is said
    /// only when there are none of either.
    pub matched_shown: usize,
    /// The matching units' own bodies, and the manuscripts' included bodies (every
    /// root row's `counted`, the words the binder shows with no filter). A container's
    /// own text (a chapter's opening before its scenes) is in the total only: it is not
    /// a match.
    pub matched_bodies: Vec<String>,
    pub total_bodies: Vec<String>,
    /// What the units are called: their role, when they all have the same one
    /// ("scenes"), else "sections".
    pub noun: String,
    /// Every live scene, cut ones too, whose card matches: the timeline's ticks.
    pub scenes: BTreeSet<String>,
}

impl SceneRows {
    pub fn is_shown(&self, id: &str) -> bool {
        !self.active || self.shown.contains(id)
    }

    pub fn is_muted(&self, id: &str) -> bool {
        self.active && self.muted.contains(id)
    }

    /// "12 of 48 scenes"; with no filter, "48 scenes".
    pub fn count_text(&self) -> String {
        if self.active {
            format!("{} of {} {}", self.matched, self.total, self.noun)
        } else {
            format!("{} {}", self.total, self.noun)
        }
    }
}

/// Whether `node` is one of the manuscript's units, what the filter matches and counts
/// (§5: "12 of 48 scenes"): a node with a card at the manuscript's leaf level. For an
/// included node that is one with no included child (in a flat book, the chapters; in
/// a nested one, the scenes, and a chapter that holds none); for an excluded one, one
/// with no child that has a card. A container (a part, a chapter holding scenes) is
/// never a unit: it is shown only on the way to a match.
fn is_unit(node: &MsNode, children: &BTreeMap<&str, Vec<&MsNode>>) -> bool {
    let kids = children.get(node.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
    node.card
        && node.parent.is_some()
        && if node.included { !kids.iter().any(|k| k.included) } else { !kids.iter().any(|k| k.card) }
}

/// The manuscripts' units ([`is_unit`]): what the filter matches, its chips are drawn
/// from, and the binder's and the timeline's counts count.
pub fn units(view: &BinderView) -> BTreeSet<&str> {
    let mut children: BTreeMap<&str, Vec<&MsNode>> = BTreeMap::new();
    for node in &view.ms_nodes {
        if let Some(parent) = node.parent.as_deref() {
            children.entry(parent).or_default().push(node);
        }
    }
    view.ms_nodes.iter().filter(|n| is_unit(n, &children)).map(|n| n.id.as_str()).collect()
}

/// `filter` applied to `view`'s manuscripts (§5): a unit ([`is_unit`]) that matches is
/// shown; its ancestors stay, dimmed, so a match has somewhere to hang; the rest is
/// hidden. A node without a card (a chapter-local note) is never a match. Terms whose
/// chip is no longer offered ([`scene_chips`]) are left out, so a filter never narrows
/// by something the bar does not show. Numerals are not touched (they are the
/// manuscript's). Pure, and run once per write or filter change, never per row.
pub fn filter_rows(view: &BinderView, filter: &SceneFilter) -> SceneRows {
    use crate::pages::book::notes_filter::ChipTerm;
    let offered: BTreeSet<String> = scene_chips(view).iter().map(ChipTerm::key).collect();
    let mut live = SceneFilter::default();
    for state in [
        crate::pages::book::notes_filter::ChipState::Must,
        crate::pages::book::notes_filter::ChipState::AnyOf,
        crate::pages::book::notes_filter::ChipState::Without,
    ] {
        for term in filter.terms_in(state) {
            if offered.contains(&term.key()) {
                while live.state_of(term) != state {
                    live = live.cycled(term);
                }
            }
        }
    }
    let active = !live.is_empty();
    let matches = |id: &str| -> bool {
        view.cards.get(id).is_some_and(|card| live.matches_by(|t| t.held_by(card)))
    };
    let mut out = SceneRows { active, ..SceneRows::default() };
    let mut children: BTreeMap<&str, Vec<&MsNode>> = BTreeMap::new();
    for node in &view.ms_nodes {
        if let Some(parent) = node.parent.as_deref() {
            children.entry(parent).or_default().push(node);
        }
    }
    let units = units(view);
    let mut roles: BTreeSet<&str> = BTreeSet::new();
    for node in view.ms_nodes.iter().filter(|n| units.contains(n.id.as_str())) {
        let hit = !active || matches(&node.id);
        if hit {
            out.matched_shown += 1;
        }
        if !node.included {
            continue;
        }
        out.total += 1;
        roles.insert(node.role.as_deref().unwrap_or(""));
        if hit {
            out.matched += 1;
            out.matched_bodies.extend(node.body.clone());
        }
    }
    // The words the filter is out of: the manuscripts' included words, as their rows
    // count them with no filter (a container's own text, a chapter's opening before its
    // scenes, too), so a book whose text sits in its chapters never reads "0 of 0".
    for root in view.ms_nodes.iter().filter(|n| n.parent.is_none()) {
        if let Some(row) = view.row(&root.id) {
            out.total_bodies.extend(row.counted.iter().cloned());
        }
    }
    out.noun = match roles.len() {
        1 => roles.into_iter().next().filter(|r| !r.is_empty()).map(plural).unwrap_or_else(|| "sections".into()),
        _ => "sections".to_string(),
    };
    fn walk<'a>(
        node: &'a MsNode,
        children: &BTreeMap<&str, Vec<&'a MsNode>>,
        hit: &dyn Fn(&MsNode) -> bool,
        out: &mut SceneRows,
        depth: usize,
    ) -> bool {
        let mut below = false;
        if depth < 512 {
            for child in children.get(node.id.as_str()).into_iter().flatten() {
                below |= walk(child, children, hit, out, depth + 1);
            }
        }
        let hit = hit(node);
        let root = node.parent.is_none();
        if hit || below || root {
            out.shown.insert(node.id.clone());
            if !hit && !root {
                out.muted.insert(node.id.clone());
            }
        }
        hit || below
    }
    if active {
        let hit = |n: &MsNode| units.contains(n.id.as_str()) && matches(&n.id);
        for root in view.ms_nodes.iter().filter(|n| n.parent.is_none()) {
            walk(root, &children, &hit, &mut out, 0);
        }
    }
    // The timeline's ticks: a manuscript's units that match (a container is never a
    // match there either), and every cut scene that does.
    out.scenes = view
        .scenes
        .iter()
        .filter(|s| !active || (s.unit && matches(&s.id)))
        .map(|s| s.id.clone())
        .collect();
    out
}

/// "chapter" → "chapters", "Part" → "parts", "story" → "stories", "Box" → "boxes".
fn plural(role: &str) -> String {
    let word = role.to_lowercase();
    let vowel_y = |w: &str| w.len() >= 2 && matches!(w.as_bytes()[w.len() - 2], b'a' | b'e' | b'i' | b'o' | b'u');
    if word.ends_with('y') && !vowel_y(&word) {
        format!("{}ies", &word[..word.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"].iter().any(|e| word.ends_with(e)) {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// The outline (`outline`) as the manuscript filter leaves it: a heading shown only
/// while something under it matches (or it does), dimmed when it is only the way to a
/// match; a card shown only when it matches; a row of cards left with none is dropped.
pub fn filter_outline(items: Vec<OutlineItem>, rows: &SceneRows) -> Vec<OutlineItem> {
    if !rows.active {
        return items;
    }
    items
        .into_iter()
        .filter_map(|item| match item {
            OutlineItem::Heading(mut tile) if rows.is_shown(&tile.id) => {
                tile.muted = rows.is_muted(&tile.id);
                Some(OutlineItem::Heading(tile))
            }
            OutlineItem::Heading(_) => None,
            OutlineItem::Cards(tiles) => {
                let kept: Vec<Tile> = tiles
                    .into_iter()
                    .filter(|t| rows.is_shown(&t.id))
                    .map(|mut t| {
                        t.muted = rows.is_muted(&t.id);
                        t
                    })
                    .collect();
                (!kept.is_empty()).then_some(OutlineItem::Cards(kept))
            }
        })
        .collect()
}

/// What a drag among the manuscript's rows is told while the filter is on (§5): "drop
/// after X" is ambiguous when X's hidden siblings sit between.
pub const FILTER_DRAG: &str = "Clear the filter to rearrange the manuscript. Move to\u{2026} still works.";

/// [`plan_drop`], with the manuscript filter on or off: while it is on, a drop on a row
/// of a manuscript is refused with [`FILTER_DRAG`] (the notes, the Notes and Trash
/// headers still take drops: none of them is filtered). **Move to…** does not come
/// through here: it places against the whole tree.
pub fn plan_drop_filtered(tree: &Tree, dragged: &str, target: &Target, filtering: bool) -> Result<Drop, NoDrop> {
    if filtering
        && let Target::Row(id, _) = target
        && (binder::manuscript_of(tree, id).is_some() || tree.manuscripts().iter().any(|m| m.as_str() == id))
    {
        return Err(NoDrop(Some(FILTER_DRAG)));
    }
    plan_drop(tree, dragged, target)
}

// ── Drops ────────────────────────────────────────────────────────────────────

/// Where on a row a drag is over (the notes tree's geometry: top 28% before, bottom
/// 28% after, the middle into).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Before,
    After,
    Into,
}

/// The zone for a pointer `y` within a row `height` tall.
pub fn zone_at(y: f64, height: f64) -> Zone {
    if height <= 0.0 {
        return Zone::Into;
    }
    let f = y / height;
    if f < 0.28 {
        Zone::Before
    } else if f > 0.72 {
        Zone::After
    } else {
        Zone::Into
    }
}

/// What a drag is dropped on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Row(String, Zone),
    /// The Notes header: the end of the notes root.
    NotesHeader,
    /// The Trash header: delete.
    TrashHeader,
}

/// What a drop does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drop {
    /// Move to `index` among `parent`'s children (counted without the node).
    Move { parent: String, index: usize },
    Delete,
}

/// Why a drop is not made: `None` text means no highlight and nothing said (into itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoDrop(pub Option<&'static str>);

/// What the author is told for a refused move (§1.6).
pub fn refusal_text(why: MoveRefusal) -> Option<&'static str> {
    match why {
        MoveRefusal::IntoItself | MoveRefusal::IntoOwnSubtree => None,
        MoveRefusal::ManuscriptRootsDoNotMove => Some("Manuscripts stay at the top level of a project."),
        MoveRefusal::NotAManuscript => Some("Only manuscripts sit at the top."),
        MoveRefusal::ParentDeleted => Some("That is in the trash. Restore it first."),
        MoveRefusal::IntoTrash => Some("Delete it to put it in the trash."),
        MoveRefusal::TooDeep => Some("That would nest it too deeply."),
        MoveRefusal::NoSuchNode | MoveRefusal::NoSuchParent => {
            Some("That is no longer in this project (it changed on another device).")
        }
    }
}

/// What the author is told when the binder refuses to take the role off a part that
/// counts (the row changed under its menu; the menu offers no "None" for it).
pub const NEEDS_ROLE_NOTICE: &str =
    "A part that counts needs a role. Exclude it or cut it to the notes first, then take its role off.";

/// What the author is told for a binder op's own refusal (`NativeError::Refused`), when
/// it is one they can act on: `None` for the rest, which are only logged.
pub fn op_refusal_text(why: &str) -> Option<&'static str> {
    (why == binder::INCLUDED_NEEDS_ROLE).then_some(NEEDS_ROLE_NOTICE)
}

/// Where dropping `dragged` on `target` puts it, checked by `validate_move` first.
pub fn plan_drop(tree: &Tree, dragged: &str, target: &Target) -> Result<Drop, NoDrop> {
    let (parent, index) = match target {
        Target::TrashHeader => {
            if tree.is_deleted(dragged) {
                return Err(NoDrop(None));
            }
            if tree.record(dragged).is_some_and(|r| r.kind == Kind::Manuscript) {
                return Err(NoDrop(refusal_text(MoveRefusal::ManuscriptRootsDoNotMove)));
            }
            return Ok(Drop::Delete);
        }
        Target::NotesHeader => (NOTES_ROOT.to_string(), usize::MAX),
        Target::Row(id, zone) => {
            if id == dragged {
                return Err(NoDrop(None));
            }
            if tree.is_deleted(id) {
                return Err(NoDrop(None));
            }
            match zone {
                Zone::Into => (id.clone(), usize::MAX),
                Zone::Before | Zone::After => {
                    let Some(parent) = tree.parent(id).cloned() else {
                        return Err(NoDrop(refusal_text(MoveRefusal::NoSuchParent)));
                    };
                    let siblings: Vec<&NodeId> =
                        tree.children(parent.as_str()).iter().filter(|c| c.as_str() != dragged).collect();
                    let at = siblings.iter().position(|c| c.as_str() == id).unwrap_or(siblings.len());
                    (parent.0.clone(), if *zone == Zone::Before { at } else { at + 1 })
                }
            }
        }
    };
    if parent == TRASH_ROOT {
        return Err(NoDrop(None));
    }
    plotweb_common::tree::validate_move(tree, dragged, &parent)
        .map_err(|why| NoDrop(refusal_text(why)))?;
    Ok(Drop::Move { parent, index })
}

/// The toast for a move that landed (§1.6), given the moved node's title, the counted
/// words it carried, and the titles of the manuscripts involved.
pub fn move_message(
    moved: &binder::Moved,
    words: u64,
    manuscript_title: impl Fn(&NodeId) -> String,
) -> Option<String> {
    if moved.restored && !moved.was_included {
        return Some("Restored.".to_string());
    }
    match (moved.was_included, moved.now_included) {
        (true, false) => {
            let from = moved.from_manuscript.as_ref().map(&manuscript_title).unwrap_or_default();
            Some(format!(
                "Moved out of {from}. {} stop counting and beta readers won't see it. Nothing is deleted.",
                words_phrase(words)
            ))
        }
        (false, true) => {
            let to = moved.to_manuscript.as_ref().map(&manuscript_title).unwrap_or_default();
            let role = moved
                .role_taken
                .as_ref()
                .map(|r| format!(" It takes the role {} from the level stack.", r.0))
                .unwrap_or_default();
            Some(format!("Now part of {to}: counted, exported, and in the next beta snapshot.{role}"))
        }
        _ if moved.restored => Some("Restored.".to_string()),
        _ => None,
    }
}

fn words_phrase(words: u64) -> String {
    match words {
        1 => "1 word".to_string(),
        n => format!("{} words", group(n)),
    }
}

/// `1980` → `1,980`.
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ── Export ───────────────────────────────────────────────────────────────────

/// Which of a binder book's sections (`ids`, the included sections in reading order)
/// the export dialog offers a checkbox for: the top-level ones only (direct children of
/// a manuscript root). The server's export selects by part, and **selecting a section
/// selects everything nested in it** (P5), so a nested scene comes with its chapter and
/// is never offered alone: a checkbox that could be unticked without effect would
/// promise what the export does not do.
pub fn export_choices<'a>(tree: &Tree, ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    ids.into_iter()
        .filter(|id| {
            tree.parent(id)
                .and_then(|p| tree.record(p.as_str()))
                .is_some_and(|r| r.kind == Kind::Manuscript)
        })
        .map(str::to_string)
        .collect()
}

// ── Undone moves ─────────────────────────────────────────────────────────────

/// The undone-move notice for moves in `tree` not already in `seen` (decision 1): **one**
/// notice naming every node whose move this merge undid, and `seen` grows by exactly
/// those it names (so what is marked told is what was shown). A merge that undoes
/// nothing new says nothing.
pub fn undone_notice(tree: &Tree, seen: &mut BTreeSet<String>) -> Option<String> {
    let mut titles: Vec<String> = Vec::new();
    for undone in tree.undone() {
        let key = format!("{}@{:?}", undone.node.0, undone.attempted);
        if !seen.insert(key) {
            continue;
        }
        titles.push(
            tree.record(undone.node.as_str())
                .map(|r| r.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Something".to_string()),
        );
    }
    match titles.len() {
        0 => None,
        1 => Some(format!("{} was moved on two devices at once; the later move was undone.", titles[0])),
        n => Some(format!(
            "{} and {} were moved on two devices at once; the later moves were undone.",
            titles[..n - 1].join(", "),
            titles[n - 1]
        )),
    }
}

/// Every undone move in `tree`, as [`undone_notice`] keys them (what a book opens with:
/// those were there before this session and are not news).
pub fn undone_keys(tree: &Tree) -> BTreeSet<String> {
    tree.undone().iter().map(|u| format!("{}@{:?}", u.node.0, u.attempted)).collect()
}

// ── The manuscript view ──────────────────────────────────────────────────────

/// Numbering in words, for the manuscript view's setting.
pub fn numbering_label(n: Numbering) -> &'static str {
    match n {
        Numbering::Continuous => "Across the manuscript",
        Numbering::PerParent => "Restart in each part",
    }
}

/// Roman numerals for "Part I" (1..=3999; beyond that, digits).
pub fn roman(mut n: u32) -> String {
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"),
        (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut out = String::new();
    for (v, s) in TABLE {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

#[cfg(test)]
mod filter_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_crdt::BookStructure;
    use plotweb_crdt::project::native::apply;
    use plotweb_crdt::project::binder::NewNode;
    use plotweb_crdt::project::project_from_book;

    fn book() -> Project {
        let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
        b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into()), ("c3".into(), "Three".into())];
        b.add_note("n1", "Cast", None, None);
        project_from_book("b", &b).unwrap().project
    }

    fn root(p: &Project) -> String {
        p.tree().manuscripts()[0].0.clone()
    }

    #[test]
    fn a_migrated_book_reads_as_its_chapter_list_and_notes() {
        let p = book();
        let v = build("b", &p);
        let ids: Vec<&str> = v.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec![root(&p).as_str(), "c1", "c2", "c3", "n1"]);
        let nums: Vec<Option<u32>> = v.rows.iter().map(|r| r.numeral).collect();
        assert_eq!(nums, vec![None, Some(1), Some(2), Some(3), None], "a one-level stack numbers 1..n");
        assert_eq!(v.rows[0].opens, Opens::Manuscript);
        assert_eq!(v.rows[1].opens, Opens::Chapter);
        assert_eq!(v.rows[4].opens, Opens::Note);
        assert_eq!(v.rows[4].area, Area::Notes);
        assert!(v.rows[1].included && !v.rows[4].included);
        assert_eq!(v.rows[1].counted, vec!["chapter:c1"]);
        assert!(v.rows[4].counted.is_empty(), "notes show no count");
        assert_eq!(v.included_bodies, vec!["chapter:c1", "chapter:c2", "chapter:c3"]);
    }

    #[test]
    fn nesting_cutting_excluding_and_the_trash_show_in_the_rows() {
        let mut p = book();
        let m = root(&p);
        apply(&mut p, |p| binder::set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
        apply(&mut p, |p| binder::create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
        apply(&mut p, |p| binder::set_excluded(p, "c2", true)).unwrap();
        apply(&mut p, |p| binder::cut_to_notes(p, "c3")).unwrap();
        apply(&mut p, |p| binder::delete(p, "n1")).unwrap();
        let v = build("b", &p);
        let s1 = v.row("s1").unwrap();
        assert_eq!((s1.depth, s1.numeral, s1.role.as_deref()), (2, None, Some("Scene")), "scenes are not numbered");
        assert_eq!(v.row("c1").unwrap().counted, vec!["chapter:c1", "node:s1"]);
        let c2 = v.row("c2").unwrap();
        assert!(c2.excluded && c2.dimmed && !c2.included && c2.numeral.is_none());
        let c3 = v.row("c3").unwrap();
        assert_eq!(c3.area, Area::Notes);
        assert_eq!(c3.opens, Opens::Chapter, "a cut scene stays prose");
        let n1 = v.row("n1").unwrap();
        assert_eq!(n1.area, Area::Trash);
        assert_eq!(v.trash_count, 1);
        assert_eq!(v.row("c1").unwrap().numeral, Some(1));
        assert_eq!(v.included_bodies, vec!["chapter:c1", "node:s1"]);
    }

    #[test]
    fn an_included_node_opens_in_the_chapter_editor_with_or_without_a_role() {
        let mut p = book();
        let m = root(&p);
        apply(&mut p, |p| binder::set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
        // "New note here" is a role-less excluded note: the note editor.
        apply(&mut p, |p| binder::create(p, "l1", "Local", "c1", 0, NewNode::Note)).unwrap();
        assert_eq!(build("b", &p).row("l1").unwrap().opens, Opens::Note);
        // Include: it takes the role of its depth, and opens as prose.
        apply(&mut p, |p| binder::set_excluded(p, "l1", false)).unwrap();
        let row = build("b", &p).row("l1").cloned().unwrap();
        assert_eq!((row.opens, row.role.as_deref()), (Opens::Chapter, Some("Scene")));
        // An included node a merge left role-less still opens in the chapter editor
        // (the note editor would refuse every save of manuscript text).
        apply(&mut p, |p| Ok::<_, plotweb_crdt::project::native::NativeError>(
            p.set_fields(&NodeId::from("c2"), |r| r.role = None)?,
        ))
        .unwrap();
        let t = p.tree();
        assert!(t.included("c2") && t.record("c2").unwrap().role.is_none());
        assert_eq!(build("b", &p).row("c2").unwrap().opens, Opens::Chapter);
        assert_eq!(opens_of(&t, "c2"), Some(Opens::Chapter));
        // Excluded and role-less: a note.
        apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
        apply(&mut p, |p| binder::set_role(p, "c3", None)).unwrap();
        assert_eq!(build("b", &p).row("c3").unwrap().opens, Opens::Note);
        assert_eq!(opens_of(&p.tree(), &m), Some(Opens::Manuscript));
    }

    #[test]
    fn a_nest_beyond_the_stack_is_flagged() {
        let mut p = book();
        apply(&mut p, |p| binder::create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
        let v = build("b", &p);
        assert!(v.row("s1").unwrap().beyond_stack, "a Chapter under a Chapter (Q1)");
        assert!(!v.row("c1").unwrap().beyond_stack);
    }

    #[test]
    fn collapsed_rows_hide_their_children() {
        let mut p = book();
        apply(&mut p, |p| binder::create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
        apply(&mut p, |p| binder::set_collapsed(p, "c1", true)).unwrap();
        let v = build("b", &p);
        assert!(v.row("s1").is_none());
        assert!(v.row("c1").unwrap().has_children && v.row("c1").unwrap().collapsed);
    }

    #[test]
    fn drops_follow_the_table() {
        let mut p = book();
        apply(&mut p, |p| binder::create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
        let t = p.tree();
        let m = root(&p);
        let row = |id: &str, z| Target::Row(id.to_string(), z);
        // Into itself or its own subtree: nothing.
        assert_eq!(plan_drop(&t, "c1", &row("c1", Zone::Into)), Err(NoDrop(None)));
        assert_eq!(plan_drop(&t, "c1", &row("s1", Zone::Into)), Err(NoDrop(None)));
        // A manuscript root anywhere.
        assert_eq!(
            plan_drop(&t, &m, &Target::NotesHeader),
            Err(NoDrop(Some("Manuscripts stay at the top level of a project.")))
        );
        // Beside the manuscript root.
        assert_eq!(plan_drop(&t, "c1", &row(&m, Zone::Before)), Err(NoDrop(Some("Only manuscripts sit at the top."))));
        // Before/after count without the dragged node.
        assert_eq!(plan_drop(&t, "c1", &row("c3", Zone::Before)), Ok(Drop::Move { parent: m.clone(), index: 1 }));
        assert_eq!(plan_drop(&t, "c3", &row("c1", Zone::After)), Ok(Drop::Move { parent: m.clone(), index: 1 }));
        assert_eq!(plan_drop(&t, "n1", &row("c2", Zone::Into)), Ok(Drop::Move { parent: "c2".into(), index: usize::MAX }));
        assert_eq!(plan_drop(&t, "s1", &Target::NotesHeader), Ok(Drop::Move { parent: NOTES_ROOT.into(), index: usize::MAX }));
        assert_eq!(plan_drop(&t, "c2", &Target::TrashHeader), Ok(Drop::Delete));
        assert_eq!(zone_at(1.0, 30.0), Zone::Before);
        assert_eq!(zone_at(15.0, 30.0), Zone::Into);
        assert_eq!(zone_at(29.0, 30.0), Zone::After);
    }

    #[test]
    fn move_messages_say_what_changed() {
        let title = |_: &NodeId| "The Salt Road".to_string();
        let out = binder::Moved {
            was_included: true,
            from_manuscript: Some(NodeId::from("m")),
            ..Default::default()
        };
        assert_eq!(
            move_message(&out, 1980, title).unwrap(),
            "Moved out of The Salt Road. 1,980 words stop counting and beta readers won't see it. Nothing is deleted."
        );
        let into = binder::Moved {
            now_included: true,
            to_manuscript: Some(NodeId::from("m")),
            role_taken: Some(plotweb_common::tree::Role("Scene".into())),
            ..Default::default()
        };
        assert_eq!(
            move_message(&into, 0, title).unwrap(),
            "Now part of The Salt Road: counted, exported, and in the next beta snapshot. It takes the role Scene from the level stack."
        );
        let within = binder::Moved { was_included: true, now_included: true, ..Default::default() };
        assert_eq!(move_message(&within, 10, title), None);
        let restored = binder::Moved { restored: true, ..Default::default() };
        assert_eq!(move_message(&restored, 0, title).unwrap(), "Restored.");
        assert_eq!(roman(1994), "MCMXCIV");
    }

    #[test]
    fn the_export_offers_top_level_sections_only() {
        let mut p = book();
        let m = root(&p);
        apply(&mut p, |p| binder::create(p, "s1", "Scene", "c1", 0, NewNode::Section)).unwrap();
        let v = build("b", &p);
        let sections: Vec<&str> = v.rows.iter().filter(|r| r.included && r.id != m).map(|r| r.id.as_str()).collect();
        assert_eq!(sections, vec!["c1", "s1", "c2", "c3"]);
        assert_eq!(export_choices(&p.tree(), sections), vec!["c1", "c2", "c3"], "the scene comes with One");
        assert!(export_choices(&p.tree(), [m.as_str()]).is_empty(), "never the root itself");
    }

    #[test]
    fn an_undone_move_is_told_once() {
        let mut a = book();
        let mut b = Project::load(&a.save()).unwrap();
        b.doc_mut().set_actor(automerge::ActorId::random());
        apply(&mut a, |p| binder::move_node(p, "c3", "c1", 0)).unwrap();
        apply(&mut b, |p| binder::move_node(p, "c1", "c3", 0)).unwrap();
        let mut seen = undone_keys(&a.tree());
        assert_eq!(undone_notice(&a.tree(), &mut seen), None, "nothing new before the merge");
        a.merge(&mut b).unwrap();
        let notice = undone_notice(&a.tree(), &mut seen).unwrap();
        assert!(notice.ends_with("was moved on two devices at once; the later move was undone."), "{notice}");
        assert_eq!(undone_notice(&a.tree(), &mut seen), None, "told once");
    }

    #[test]
    fn every_move_one_merge_undoes_is_told_in_one_notice() {
        let mut a = book();
        let m = root(&a);
        apply(&mut a, |p| binder::create(p, "c4", "Four", &m, usize::MAX, NewNode::Section)).unwrap();
        let mut b = Project::load(&a.save()).unwrap();
        b.doc_mut().set_actor(automerge::ActorId::random());
        // Two crossed pairs: one move of each pair is undone by the merge.
        apply(&mut a, |p| binder::move_node(p, "c1", "c2", 0)).unwrap();
        apply(&mut a, |p| binder::move_node(p, "c3", "c4", 0)).unwrap();
        apply(&mut b, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
        apply(&mut b, |p| binder::move_node(p, "c4", "c3", 0)).unwrap();
        let mut seen = undone_keys(&a.tree());
        a.merge(&mut b).unwrap();
        let undone = a.tree().undone().len();
        assert!(undone >= 2, "both pairs crossed: {undone}");
        let notice = undone_notice(&a.tree(), &mut seen).unwrap();
        assert!(notice.ends_with("were moved on two devices at once; the later moves were undone."), "{notice}");
        let named = ["One", "Two", "Three", "Four"].iter().filter(|t| notice.contains(*t)).count();
        assert_eq!(named, undone, "every undone move named: {notice}");
        // Every one shown is marked told; nothing more is said.
        assert_eq!(seen.len(), undone_keys(&a.tree()).len());
        assert_eq!(undone_notice(&a.tree(), &mut seen), None);
    }


    #[test]
    fn taking_the_role_off_a_part_that_counts_has_its_own_words() {
        let mut p = book();
        let refused = apply(&mut p, |p| binder::set_role(p, "c1", None)).unwrap_err();
        let plotweb_crdt::project::native::NativeError::Refused(why) = refused else {
            panic!("an op refusal, not {refused:?}")
        };
        assert_eq!(op_refusal_text(&why), Some(NEEDS_ROLE_NOTICE));
        assert_ne!(NEEDS_ROLE_NOTICE, crate::local_book::CONFLICT_NOTICE);
        assert_eq!(op_refusal_text("no such node"), None);
    }
}
