//! The binder's view of a project (phase P, P7c; `docs/phase-p7-binder.md` §1).
//!
//! Pure: rows from a [`Project`], where a drop lands, what a refusal or a move is told
//! as, and the undone-move notices. The page (`pages::book::binder`) renders these and
//! `crate::local_project` writes the moves; nothing here touches a signal, so all of it
//! is tested on the host.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use plotweb_common::link_limit::{Limit, Place, Stop};
use plotweb_common::tree::{
    Kind, ManuscriptMeta, MoveRefusal, NOTES_ROOT, NodeId, Numbering, Recovery, TRASH_ROOT, Tree,
};
use plotweb_crdt::project::{Project, binder, native};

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
    /// A manuscript root's **+**: a new chapter in it.
    pub add: Option<AddChapter>,
}

/// The **+** on a manuscript's own row.
#[derive(Clone, Debug, PartialEq)]
pub struct AddChapter {
    /// Its tooltip: "New chapter" (one manuscript, whatever its stack's top level is
    /// called), "New chapter in Tidewater" (one of several).
    pub tip: String,
    /// The title the section made starts with, by its level ("New part").
    pub title: String,
}

impl BinderRow {
    /// Whether the row offers the preview at its place: a reader turns through included
    /// sections only.
    pub fn previews(&self) -> bool {
        self.included && self.opens != Opens::Manuscript && matches!(self.area, Area::Manuscript(_))
    }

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

/// Which manuscripts are not spellchecked (`plotweb_crdt::project::spellcheck`), published
/// for every open project, with its binder or without.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spelling {
    /// The roots of the manuscripts with it off. Empty, so is all the rest.
    off: BTreeSet<String>,
    /// The manuscript each node is in (kept only while some manuscript has it off).
    of: BTreeMap<String, String>,
    primary: Option<String>,
}

impl Spelling {
    pub fn of(project: &Project, view: &BinderView) -> Spelling {
        let off: BTreeSet<String> = view
            .manuscripts
            .iter()
            .filter(|(root, _)| !plotweb_crdt::project::spellcheck::on(project, root))
            .map(|(root, _)| root.clone())
            .collect();
        if off.is_empty() {
            return Spelling::default();
        }
        let of = view.manuscript_of.iter().map(|(node, root)| (node.clone(), root.clone())).collect();
        Spelling { off, of, primary: view.primary.clone() }
    }

    /// Whether manuscript `root` is spellchecked.
    pub fn manuscript(&self, root: &str) -> bool {
        !self.off.contains(root)
    }

    /// Whether an editor showing `node` (`None` for a note) is spellchecked, in a pane
    /// whose open manuscript is `open`: by the node's own manuscript, else the open one,
    /// else the primary.
    pub fn editor(&self, node: Option<&str>, open: Option<&str>) -> bool {
        node.and_then(|id| self.of.get(id).map(String::as_str))
            .or(open)
            .or(self.primary.as_deref())
            .is_none_or(|root| self.manuscript(root))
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
    /// Body documents of each manuscript's included sections (its root's own text too),
    /// by root (P9c: a manuscript's words are its own, never every manuscript's summed).
    pub included: BTreeMap<String, Vec<String>>,
    /// The manuscript a caller naming none reads
    /// ([`plotweb_crdt::project::primary_manuscript`]: the stored primary while it is
    /// live, else the first live one).
    pub primary: Option<String>,
    /// `meta.primary` as stored, live or not: the manuscript a beta link with none of its
    /// own reads (P9a).
    pub stored_primary: Option<String>,
    /// What each manuscript's new beta links start from, by root (the ones that say).
    pub link_defaults: BTreeMap<String, plotweb_common::link_defaults::LinkDefaults>,
    /// Every node inside a manuscript (the root too) → that manuscript's root (P9c).
    pub manuscript_of: BTreeMap<String, String>,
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
    /// The notes filed inside a chapter (excluded, with no role), which the notes list
    /// (`AppStore::notes`) leaves out: Connections joins them like any other.
    pub local_notes: Vec<plotweb_common::Note>,
    /// Every node's place among them all by when it was made ([`Project::oldest_first`]):
    /// what the map of Connections places the notes by.
    pub ages: HashMap<String, usize>,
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

    /// The body documents counted for manuscript `root`'s words (none for an unknown one).
    pub fn included_bodies(&self, root: &str) -> &[String] {
        self.included.get(root).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Whether the project has more than one manuscript: only then does a surface name
    /// the one it is about (P9c, §5.3: a one-manuscript project's requests are unchanged).
    pub fn several(&self) -> bool {
        self.manuscripts.len() > 1
    }

    /// The open manuscript (P9c, §5.1): `wanted` while it is a live manuscript, else the
    /// primary, else the first. `None` only for a project with no manuscript.
    pub fn open_manuscript(&self, wanted: Option<&str>) -> Option<String> {
        let live = |id: &str| self.manuscripts.iter().any(|(m, _)| m == id);
        wanted
            .filter(|w| live(w))
            .or(self.primary.as_deref().filter(|p| live(p)))
            .map(str::to_string)
            .or_else(|| self.manuscripts.first().map(|(m, _)| m.clone()))
    }

    /// Whether `id` is a live manuscript's root.
    pub fn is_manuscript(&self, id: &str) -> bool {
        self.manuscripts.iter().any(|(m, _)| m == id)
    }

    /// The settings of manuscript `root`.
    pub fn meta_of(&self, root: &str) -> Option<&ManuscriptMeta> {
        self.manuscripts.iter().find(|(m, _)| m == root).map(|(_, meta)| meta)
    }

    /// The title of manuscript `root` (live or in the trash), "Untitled" for an empty one.
    pub fn manuscript_title(&self, root: &str) -> Option<String> {
        self.manuscript_titles
            .iter()
            .find(|(m, _)| m == root)
            .map(|(_, t)| t.clone())
            .or_else(|| self.row(root).map(|r| r.title.clone()))
            .map(|t| if t.trim().is_empty() { "Untitled".to_string() } else { t })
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
    let meta = project.meta();
    view.primary = plotweb_crdt::project::primary_manuscript(&meta, &tree).map(|m| m.0);
    view.stored_primary = meta.primary.map(|m| m.0);
    (view.cards, view.named) = crate::scene_card_model::collect(&tree);
    view.statuses = project.statuses();
    view.ages = project.oldest_first().into_iter().enumerate().map(|(i, id)| (id, i)).collect();
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    for root in tree.manuscripts() {
        let meta = metas.get(root).cloned().unwrap_or_default();
        let links = plotweb_crdt::project::link_defaults::defaults(project, root.as_str());
        if links != Default::default() {
            view.link_defaults.insert(root.0.clone(), links);
        }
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
        let bodies = view.included.entry(root.0.clone()).or_default();
        for section in tree.sections(root.as_str(), &meta.levels) {
            if let Some(body) = tree.record(section.id.as_str()).and_then(|r| r.body.clone()) {
                bodies.push(body);
            }
        }
        for id in tree.subtree(root.as_str()) {
            view.manuscript_of.insert(id.0.clone(), root.0.clone());
            let Some(record) = tree.record(id.as_str()) else { continue };
            if record.role.is_none() && native::is_note(&tree, id.as_str()) {
                view.local_notes.push(crate::local_book::record_as_note(book_id, record));
            }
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
        add: (in_manuscript && is_root).then(|| {
            let level = ctx.levels.first().map_or("chapter".to_string(), |l| l.to_lowercase());
            let title = if record.title.trim().is_empty() { "Untitled" } else { &record.title };
            AddChapter {
                tip: if tree.manuscripts().len() > 1 { format!("New chapter in {title}") } else { "New chapter".to_string() },
                title: format!("New {level}"),
            }
        }),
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
pub fn plural(role: &str) -> String {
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
        // From one manuscript into another (P9c, §3.4, Q4): counted there now, and read
        // by that manuscript's live links instead (a pinned link keeps its frozen copy;
        // a limited one reads it only if its limit reaches it).
        (true, true) if !moved.restored && moved.from_manuscript != moved.to_manuscript => {
            let (Some(from), Some(to)) = (&moved.from_manuscript, &moved.to_manuscript) else { return None };
            let (from, to) = (manuscript_title(from), manuscript_title(to));
            Some(format!("Moved to {to}: counted there now. Live links to {from} no longer show it; live links to {to} do, up to their limit."))
        }
        _ if moved.restored => Some("Restored.".to_string()),
        _ => None,
    }
}

/// "1 word", "1,980 words".
pub fn words_phrase(words: u64) -> String {
    format!("{} {}", group(words), word_noun(words))
}

/// "word" for one, else "words", after a count written another way.
pub fn word_noun(n: u64) -> &'static str {
    if n == 1 { "word" } else { "words" }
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
///
/// Only manuscript `root`'s, when one is named (P9c, §2.6: the server exports one
/// manuscript, so a chapter of another would be dropped from the file).
pub fn export_choices<'a>(tree: &Tree, ids: impl IntoIterator<Item = &'a str>, root: Option<&str>) -> Vec<String> {
    ids.into_iter()
        .filter(|id| {
            tree.parent(id).is_some_and(|p| {
                root.is_none_or(|r| p.as_str() == r)
                    && tree.record(p.as_str()).is_some_and(|r| r.kind == Kind::Manuscript)
            })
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

// ── Making and deleting manuscripts (P9d) ────────────────────────────────────

/// The level stack the New manuscript dialog starts with (§3.1): the stack of the
/// manuscript the author is in, else one level, "Chapter".
pub fn new_manuscript_levels(from: Option<&ManuscriptMeta>) -> Vec<String> {
    from.map(|m| m.levels.clone())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| vec!["Chapter".to_string()])
}

/// The settings a new manuscript is made with (§3.1): everything of `from` (the
/// manuscript the author is in: numbering, reader pages, scene titles, typography) but
/// its level stack, which is `levels` as the dialog has it. A page level the new stack
/// does not name falls back to the default. No front matter and no cover: those are not
/// settings.
pub fn new_manuscript_meta(from: Option<&ManuscriptMeta>, levels: Vec<String>) -> ManuscriptMeta {
    let mut meta = from.cloned().unwrap_or_default();
    meta.levels = levels;
    if meta.page_level.as_ref().is_some_and(|l| !meta.levels.contains(l)) {
        meta.page_level = None;
    }
    meta
}

/// The manuscript `link` reads: its own, or (none named, every link from before P9) the
/// **stored** primary, or the book's id when none is recorded (as the server's
/// `beta_frozen::link_root`), never the first live one.
pub fn link_root(view: &BinderView, link: &plotweb_common::BetaReaderLink) -> String {
    link.manuscript_id
        .clone()
        .filter(|m| !m.is_empty())
        .or_else(|| view.stored_primary.clone())
        .unwrap_or_else(|| view.book_id.clone())
}

/// What a beta link's limit counts: the manuscript's top-level parts, by the name its level
/// stack gives them ("chapter" where there is none to ask).
pub fn link_unit(meta: Option<&ManuscriptMeta>) -> String {
    meta.and_then(|m| m.levels.first()).map_or_else(|| "chapter".to_string(), |l| l.to_lowercase())
}

/// How far a link reads: "Access: up to Low water", "Access: all chapters".
pub fn link_access(link: &plotweb_common::BetaReaderLink, unit: &str) -> String {
    let to = match (&link.limit, link.max_chapter_index) {
        (_, None) => format!("all {}", plural(unit)),
        (Some(plotweb_common::LinkLimit { after: Some(title), .. }), _) => format!("up to {title}"),
        (Some(plotweb_common::LinkLimit { gone: Some(_), .. }), _) => "nothing".to_string(),
        (_, Some(max)) if max < 0 => "nothing".to_string(),
        // An older server, or a title that could not be read there.
        (_, Some(max)) => format!("up to {unit} {}", max + 1),
    };
    format!("Access: {to}")
}

/// What the author is told of a link whose chapter is gone; `None` for any other.
pub fn link_gone(link: &plotweb_common::BetaReaderLink) -> Option<String> {
    let limit = link.limit.as_ref()?;
    let gone = limit.gone.as_ref()?;
    let now = match &limit.after {
        Some(title) => format!("The link stops after \u{201c}{title}\u{201d} now, and chapters added since are not shown."),
        None => "Nothing before it is left, so the link shows nothing now.".to_string(),
    };
    Some(format!("\u{201c}{gone}\u{201d}, where this link stopped, is not in the manuscript any more. {now} Edit the link to choose again."))
}

/// A place a beta link may stop at.
#[derive(Clone, Debug, PartialEq)]
pub struct StopRow {
    pub id: String,
    pub numeral: Option<u32>,
    pub title: String,
    /// 1 for the top level.
    pub depth: usize,
}

impl BinderView {
    /// Every row below manuscript `root`, excluded ones too.
    fn below<'a>(&'a self, root: &'a str) -> impl Iterator<Item = &'a BinderRow> {
        self.open_rows
            .iter()
            .filter(move |r| r.depth > 0 && matches!(&r.area, Area::Manuscript(m) if m == root))
    }

    /// Where manuscript `root`'s readers may be stopped: what they are shown of it.
    pub fn stops(&self, root: &str) -> Vec<StopRow> {
        let titled = |t: &str| if t.trim().is_empty() { "Untitled".to_string() } else { t.to_string() };
        self.below(root)
            .filter(|r| r.included)
            .map(|r| StopRow { id: r.id.clone(), numeral: r.numeral, title: titled(&r.title), depth: r.depth })
            .collect()
    }

    /// Manuscript `root` as a limit is asked of it.
    pub fn places(&self, root: &str) -> Vec<Place> {
        let mut top = -1;
        self.below(root)
            .map(|r| {
                top += i64::from(r.depth == 1);
                Place { id: r.id.clone(), depth: r.depth, shown: r.included, top }
            })
            .collect()
    }

    /// The title of `id`, while it is in manuscript `root` (excluded or not).
    pub fn title_in(&self, root: &str, id: &str) -> Option<String> {
        let row = self.below(root).find(|r| r.id == id)?;
        Some(if row.title.trim().is_empty() { "Untitled".to_string() } else { row.title.clone() })
    }

    /// What the first `n` parts of manuscript `root` end with.
    pub fn title_of_first(&self, root: &str, n: u64) -> Option<String> {
        match Limit::First(i64::try_from(n).ok()? - 1).reach(&self.places(root)).stop {
            Stop::After(id) => self.title_in(root, &id),
            _ => None,
        }
    }
}

/// A manuscript's beta links, as the delete confirm counts them (Q9): how many are live
/// (active and not pinned: they pause while it is in the trash) and how many are pinned
/// to a version (active, and they keep serving their copy). A link with no manuscript
/// of its own reads `default_root`: the **stored** primary, or the book's id when none
/// is recorded (as the server's `beta_frozen::link_root`), never the first live one.
pub fn links_of_manuscript(
    links: &[plotweb_common::BetaReaderLink],
    root: &str,
    default_root: &str,
) -> (usize, usize) {
    let reads = |l: &plotweb_common::BetaReaderLink| match l.manuscript_id.as_deref().filter(|m| !m.is_empty()) {
        Some(m) => m == root,
        None => default_root == root,
    };
    let mine: Vec<_> = links.iter().filter(|l| l.active && reads(l)).collect();
    let pinned = mine.iter().filter(|l| l.pinned_commit.as_deref().is_some_and(|p| !p.is_empty())).count();
    (mine.len() - pinned, pinned)
}

/// How much feedback waits for the author on each manuscript (its root): every comment not
/// resolved, the AI agent's too, as the editor's "unresolved" counts them. A comment is
/// counted where its section is now; one whose section is in no manuscript any more, on
/// the manuscript its link reads (none named, or no link: the stored primary, as
/// [`links_of_manuscript`]), so it is not lost sight of.
pub fn feedback_waiting(
    view: &BinderView,
    feedback: &[plotweb_common::BetaFeedback],
    links: &[plotweb_common::BetaReaderLink],
) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for f in feedback.iter().filter(|f| !f.resolved) {
        let root = view.manuscript_of.get(&f.chapter_id).cloned().unwrap_or_else(|| {
            let link = links.iter().find(|l| l.id == f.link_id);
            link.and_then(|l| l.manuscript_id.clone())
                .filter(|m| !m.is_empty())
                .or_else(|| view.stored_primary.clone())
                .unwrap_or_else(|| view.book_id.clone())
        });
        *out.entry(root).or_default() += 1;
    }
    out
}

/// `name` with how many comments wait ("Beta readers: 2 comments waiting").
pub fn waiting_text(name: &str, waiting: usize) -> String {
    match waiting {
        0 => name.to_string(),
        1 => format!("{name}: 1 comment waiting"),
        n => format!("{name}: {n} comments waiting"),
    }
}

/// What the confirm for deleting a manuscript says (§3.2, Q9): its words and parts (the
/// role counts, in its stack's order), that it all goes to the trash, what happens to
/// its beta links (live ones stop until it is restored, pinned ones keep their copy),
/// and that feedback is kept.
pub fn delete_manuscript_text(
    title: &str,
    words: u64,
    counts: &[(String, usize)],
    live_links: usize,
    pinned_links: usize,
) -> String {
    let title = if title.trim().is_empty() { "Untitled" } else { title };
    let mut what = vec![words_phrase(words)];
    what.extend(counts.iter().map(|(role, n)| {
        let role = role.to_lowercase();
        if *n == 1 { format!("1 {role}") } else { format!("{n} {role}s") }
    }));
    let mut text = format!("{title} ({}) moves to the trash with everything in it.", what.join(", "));
    match live_links {
        0 => {}
        1 => text.push_str(" Its beta link stops working until you restore it."),
        n => text.push_str(&format!(" Its {n} beta links stop working until you restore it.")),
    }
    match pinned_links {
        0 => {}
        1 => text.push_str(" A link pinned to a version keeps showing that version."),
        n => text.push_str(&format!(" {n} links pinned to a version keep showing that version.")),
    }
    text.push_str(" Feedback is kept.");
    text
}

/// Where an import goes (Q1 (c)): into a manuscript the author picks, or as a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportInto {
    Manuscript(String),
    New,
}

/// The import dialog's choices (Q1 (c)): "Into *title*" for each live manuscript, in
/// order, then "As a new manuscript". A project with none offers only the last.
pub fn import_choices(view: &BinderView) -> Vec<(ImportInto, String)> {
    let mut out: Vec<(ImportInto, String)> = view
        .manuscripts
        .iter()
        .map(|(root, _)| {
            let title = view.manuscript_title(root).unwrap_or_else(|| "Untitled".to_string());
            (ImportInto::Manuscript(root.clone()), format!("Into {title}"))
        })
        .collect();
    out.push((ImportInto::New, "As a new manuscript".to_string()));
    out
}

/// Where the import dialog starts: as a new manuscript only when the binder is built
/// and lists none (`no_manuscript`); otherwise into the open manuscript, or (none known
/// yet, e.g. the binder not built) the request a one-manuscript project has always sent.
pub fn import_default(no_manuscript: bool, open: Option<String>) -> ImportInto {
    if no_manuscript { ImportInto::New } else { ImportInto::Manuscript(open.unwrap_or_default()) }
}

/// The query an import's preview and confirm carry. Into a manuscript: named only while
/// the project has several (§5.3: a one-manuscript project's requests are unchanged).
/// As a new one: `new_manuscript=true`, and `like=` the manuscript whose settings it
/// copies (the open one, named only while there are several; the server's default, the
/// primary, is the only one otherwise).
pub fn import_query(into: &ImportInto, several: bool, open: Option<&str>) -> String {
    let named = |id: &str| crate::pages::book::manuscript_query(Some(id), '&');
    match into {
        ImportInto::Manuscript(m) if several && !m.is_empty() => crate::pages::book::manuscript_query(Some(m), '?'),
        ImportInto::Manuscript(_) => String::new(),
        ImportInto::New => {
            let like = open.filter(|_| several).map(|m| named(m).replacen("manuscript=", "like=", 1));
            format!("?new_manuscript=true{}", like.unwrap_or_default())
        }
    }
}

// ── Duplicate as draft (P9e, `docs/phase-p9-manuscripts.md` §4) ────────────────

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// What the manuscript view says of a manuscript made by *Duplicate as draft* (§4.3):
/// "Copied from *The Salt Road* on 16 December 2026" (the source's title as it is now,
/// in the trash or not; "another manuscript" once there is no such node), the date
/// where the reader is (`local_date` of the copy's UTC seconds: `platform::local_date`;
/// the UTC date when it says nothing). `None` for any other manuscript.
pub fn copied_from_text(
    tree: &Tree,
    root: &str,
    local_date: impl Fn(i64) -> Option<(i32, u32, u32)>,
) -> Option<String> {
    let source = tree.record(root)?.manuscript_source()?;
    let title = tree
        .record(source.manuscript.as_str())
        .map(|r| r.title.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "another manuscript".to_string());
    let date = source.epoch_secs().and_then(local_date).or_else(|| source.date());
    Some(match date {
        Some((year, month, day)) => format!("Copied from {title} on {day} {} {year}", MONTHS[month as usize - 1]),
        None => format!("Copied from {title}"),
    })
}

/// The manuscript menu's entry for copying `root` (§4.4): "Draft 2 from this
/// manuscript", numbered as the suggested title is.
pub fn draft_label(tree: &Tree, root: &str) -> String {
    format!("Draft {} from this manuscript", plotweb_common::tree::draft_number(tree, root))
}

/// Every body document manuscript `root` names (its root's own text too, live nodes
/// only): what a duplicate copies, so what this device must have sent first.
pub fn manuscript_docs(tree: &Tree, root: &str) -> BTreeSet<String> {
    tree.subtree(root)
        .iter()
        .filter_map(|id| tree.record(id.as_str()).and_then(|r| r.body.clone()))
        .collect()
}

/// How long a duplicate waits for this device's unsent work before it gives up.
pub const DUP_WAIT_LIMIT_MS: u32 = 30_000;

/// Where a duplicate stands before it asks the server (§4.2): the server copies what it
/// holds, so this device's unsent work in the manuscript goes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DupWait {
    /// No connection: refused at once.
    Offline,
    /// The book is held for an update: nothing of it is sent.
    Held,
    /// Some of it will not be sent this session without the author (given up, or a
    /// sign-in wanted): refused at once, naming it.
    Stuck,
    /// This many documents still to send.
    Waiting(usize),
    /// Nothing unsent: ask the server.
    Ready,
    /// Waited [`DUP_WAIT_LIMIT_MS`] and something is still unsent.
    TooLong,
}

pub fn dup_wait(offline: bool, held: bool, unsent: usize, stuck: usize, waited_ms: u32) -> DupWait {
    if offline {
        DupWait::Offline
    } else if held {
        DupWait::Held
    } else if stuck > 0 {
        DupWait::Stuck
    } else if unsent == 0 {
        DupWait::Ready
    } else if waited_ms >= DUP_WAIT_LIMIT_MS {
        DupWait::TooLong
    } else {
        DupWait::Waiting(unsent)
    }
}

/// The documents a duplicate waits on, as the author knows them: each body by its node's
/// title, `project:{id}` as the binder (its structure), in tree order, each once.
pub fn unsent_names(tree: &Tree, root: &str, labels: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if labels.iter().any(|l| l.starts_with("project:")) {
        names.push("the binder".to_string());
    }
    for id in tree.subtree(root) {
        let Some(record) = tree.record(id.as_str()) else { continue };
        if record.body.as_ref().is_some_and(|b| labels.contains(b)) {
            let title = record.title.trim();
            names.push(format!("\u{201c}{}\u{201d}", if title.is_empty() { "Untitled" } else { title }));
        }
    }
    let known = names.len();
    let bodies = labels.iter().filter(|l| !l.starts_with("project:")).count();
    let named_bodies = known - usize::from(labels.iter().any(|l| l.starts_with("project:")));
    if bodies > named_bodies {
        names.push("a passage no longer in it".to_string());
    }
    names
}

/// `names` as one phrase: "A", "A and B", "A, B and C", "A, B, C and 2 more".
pub fn name_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] if first.len() < 3 => format!("{} and {last}", first.join(", ")),
        _ => format!("{} and {} more", names[..3].join(", "), names.len() - 3),
    }
}

/// What waits for this device's unsent work and then asks the server for what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendFor {
    Copy,
    Export,
}

/// What the sheet says when `what` is refused because `names` will not be sent this
/// session (`sign_in`: the server wants a sign-in; else delivery was given up).
pub fn stuck_message(what: SendFor, names: &[String], sign_in: bool) -> String {
    let (not_done, then) = match what {
        SendFor::Copy => ("The copy was not made", "make the copy"),
        SendFor::Export => ("Nothing was exported", "export"),
    };
    let fix = if sign_in {
        format!("Sign in again to send them, then {then}.")
    } else {
        format!("They are kept on this device; reload PlotWeb to try sending them again, then {then}.")
    };
    format!(
        "{not_done}: this device's changes to {} could not be sent to the server. {fix}",
        what_is_unsent(names)
    )
}

/// What the sheet says when the wait ran out with `names` still unsent.
pub fn too_long_message(what: SendFor, names: &[String]) -> String {
    let not_done = match what {
        SendFor::Copy => "the copy was not made",
        SendFor::Export => "nothing was exported",
    };
    format!(
        "This device's last changes to {} have not reached the server yet, so {not_done}. Try again in a moment.",
        what_is_unsent(names)
    )
}

/// [`name_list`], with something to say when nothing can be named (no tree to read).
fn what_is_unsent(names: &[String]) -> String {
    if names.is_empty() { "this project".to_string() } else { name_list(names) }
}

/// The bodies an export of manuscript `root` prints, so what this device must have sent
/// first: those of the included nodes under each `chosen` section (`None`: under the
/// manuscript itself, its own text too).
pub fn export_docs(tree: &Tree, root: &str, chosen: Option<&[String]>) -> BTreeSet<String> {
    let tops: Vec<&str> = match chosen {
        Some(ids) => ids.iter().map(String::as_str).collect(),
        None => vec![root],
    };
    tops.into_iter()
        .flat_map(|top| tree.subtree(top))
        .filter(|id| tree.included(id.as_str()))
        .filter_map(|id| tree.record(id.as_str()).and_then(|r| r.body.clone()))
        .collect()
}

/// The export sheet's button, `unit` being what it offers ([`link_unit`]: the open
/// manuscript's top-level sections).
pub fn export_button_label(chosen: usize, unit: &str) -> String {
    format!("Export {chosen} {}", if chosen == 1 { unit.to_string() } else { plural(unit) })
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
    fn a_draft_says_where_it_came_from_and_a_duplicate_waits_for_unsent_work() {
        use plotweb_crdt::project::duplicate;
        let mut p = book();
        let src = root(&p);
        let tree = p.tree();
        assert_eq!(copied_from_text(&tree, &src, |_| None), None, "an original says nothing");
        assert_eq!(draft_label(&tree, &src), "Draft 2 from this manuscript");
        let docs = manuscript_docs(&tree, &src);
        assert!(["chapter:c1", "chapter:c2", "chapter:c3"].iter().all(|d| docs.contains(*d)), "{docs:?}");
        assert!(!docs.contains("note:n1"), "the project's notes are not the manuscript's");

        let mut n = 0;
        let cp = duplicate::plan(&tree, &src, "d2", || {
            n += 1;
            format!("k{n}")
        })
        .unwrap();
        apply(&mut p, |p| duplicate::duplicate(p, &cp, "Salt, again", "2026-12-16T09:30:00Z", &Default::default()))
            .unwrap();
        let tree = p.tree();
        assert_eq!(copied_from_text(&tree, "d2", |_| None).as_deref(), Some("Copied from Salt on 16 December 2026"));
        // Where the reader is: 09:30 UTC is already the 17th ten hours east and more.
        let east = |secs: i64| {
            assert_eq!(secs, 1_797_413_400);
            Some((2026, 12, 17))
        };
        assert_eq!(copied_from_text(&tree, "d2", east).as_deref(), Some("Copied from Salt on 17 December 2026"));
        assert_eq!(copied_from_text(&tree, "k1", |_| None), None, "only a manuscript says it");
        assert_eq!(draft_label(&tree, &src), "Draft 3 from this manuscript");
        apply(&mut p, |p| Ok(p.set_fields(&NodeId::new(src.as_str()), |r| r.title = "Brine".into())?)).unwrap();
        assert_eq!(
            copied_from_text(&p.tree(), "d2", |_| None).as_deref(),
            Some("Copied from Brine on 16 December 2026"),
            "the source's title as it is now"
        );

        assert_eq!(dup_wait(true, false, 0, 0, 0), DupWait::Offline);
        assert_eq!(dup_wait(false, true, 3, 0, 0), DupWait::Held);
        assert_eq!(dup_wait(false, false, 2, 1, 0), DupWait::Stuck, "refused at once, not waited out");
        assert_eq!(dup_wait(false, false, 0, 0, 0), DupWait::Ready);
        assert_eq!(dup_wait(false, false, 2, 0, 250), DupWait::Waiting(2));
        assert_eq!(dup_wait(false, false, 2, 0, DUP_WAIT_LIMIT_MS), DupWait::TooLong);

        // Named as the author knows them.
        let tree = p.tree();
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let names = unsent_names(&tree, &src, &labels(&["chapter:c2", "project:b", "chapter:c1"]));
        assert_eq!(names, ["the binder", "\u{201c}One\u{201d}", "\u{201c}Two\u{201d}"]);
        assert_eq!(name_list(&names), "the binder, \u{201c}One\u{201d} and \u{201c}Two\u{201d}");
        assert_eq!(
            unsent_names(&tree, &src, &labels(&["chapter:gone"])),
            ["a passage no longer in it"]
        );
        let five: Vec<String> = ["A", "B", "C", "D", "E"].iter().map(|s| s.to_string()).collect();
        assert_eq!(name_list(&five), "A, B, C and 2 more");
        assert!(stuck_message(SendFor::Copy, &names[1..2], false).contains("\u{201c}One\u{201d} could not be sent"));
        assert!(stuck_message(SendFor::Copy, &names[1..2], true).contains("Sign in again"));
        assert!(too_long_message(SendFor::Copy, &names[2..]).contains("changes to \u{201c}Two\u{201d} have not reached"));
    }

    #[test]
    fn an_export_waits_only_for_what_it_prints_and_says_so() {
        let mut p = book();
        let src = root(&p);
        let chosen = ["c2".to_string()];
        let docs = |p: &Project, chosen: Option<&[String]>| export_docs(&p.tree(), &src, chosen).into_iter().collect::<Vec<_>>();
        assert_eq!(docs(&p, None), ["chapter:c1", "chapter:c2", "chapter:c3"], "no note's");
        assert_eq!(docs(&p, Some(&chosen)), ["chapter:c2"], "only the chosen section's");
        plotweb_crdt::project::binder::set_excluded(&mut p, "c2", true).unwrap();
        assert_eq!(docs(&p, None), ["chapter:c1", "chapter:c3"], "an excluded one is not printed");

        assert_eq!(export_button_label(0, "chapter"), "Export 0 chapters");
        assert_eq!(export_button_label(1, "chapter"), "Export 1 chapter");
        assert_eq!(export_button_label(2, "chapter"), "Export 2 chapters");
        let parts = ManuscriptMeta { levels: vec!["Part".into(), "Chapter".into()], ..Default::default() };
        assert_eq!(export_button_label(1, &link_unit(Some(&parts))), "Export 1 part");
        assert_eq!(export_button_label(3, &link_unit(Some(&parts))), "Export 3 parts");
        let one = ["\u{201c}One\u{201d}".to_string()];
        assert!(stuck_message(SendFor::Export, &one, false).starts_with("Nothing was exported: "));
        assert!(stuck_message(SendFor::Export, &one, true).ends_with("Sign in again to send them, then export."));
        assert!(too_long_message(SendFor::Export, &[]).contains("changes to this project have not reached"));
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
        assert_eq!(v.included_bodies(&root(&p)), ["chapter:c1", "chapter:c2", "chapter:c3"]);
        assert_eq!(v.primary.as_deref(), Some(root(&p).as_str()));
        assert!(!v.several());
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
        assert_eq!(v.included_bodies(&m), ["chapter:c1", "node:s1"]);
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
    fn a_note_inside_a_chapter_is_listed_and_no_other_node_is() {
        let mut p = book();
        apply(&mut p, |p| binder::create(p, "l1", "Local", "c1", 0, NewNode::Note)).unwrap();
        // Excluded, but a scene with a card still.
        apply(&mut p, |p| binder::set_excluded(p, "c2", true)).unwrap();
        let v = build("b", &p);
        assert_eq!(v.local_notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["Local"]);
        apply(&mut p, |p| binder::delete(p, "l1")).unwrap();
        assert!(build("b", &p).local_notes.is_empty());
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
        assert_eq!(export_choices(&p.tree(), sections.clone(), None), vec!["c1", "c2", "c3"], "the scene comes with One");
        assert_eq!(export_choices(&p.tree(), sections, Some(m.as_str())), vec!["c1", "c2", "c3"]);
        assert!(export_choices(&p.tree(), [m.as_str()], None).is_empty(), "never the root itself");
    }

    /// *The Salt Road* (c1..c3) and *Tidewater* (t1 with its scene s1, t2), P9c.
    fn two_manuscripts() -> (Project, String) {
        use plotweb_common::tree::{PosKey, after};
        let mut p = book();
        let m = root(&p);
        let meta = ManuscriptMeta { levels: vec!["Chapter".into(), "Scene".into()], ..Default::default() };
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, after(&PosKey::first())).unwrap();
        apply(&mut p, |p| binder::create(p, "t1", "Low water", "ms2", 0, NewNode::Section)).unwrap();
        apply(&mut p, |p| binder::create(p, "s1", "Mudflats", "t1", 0, NewNode::Section)).unwrap();
        apply(&mut p, |p| binder::create(p, "t2", "Flood", "ms2", 1, NewNode::Section)).unwrap();
        (p, m)
    }

    #[test]
    fn each_manuscript_counts_its_own_words_and_adds_to_itself() {
        let (p, m) = two_manuscripts();
        let v = build("b", &p);
        assert!(v.several());
        assert_eq!(v.included_bodies(&m), ["chapter:c1", "chapter:c2", "chapter:c3"], "never Tidewater's");
        let tide = v.included_bodies("ms2");
        assert_eq!(tide.len(), 3, "{tide:?}");
        assert!(tide.contains(&"chapter:t1".to_string()) && tide.contains(&"chapter:t2".to_string()));
        assert!(!tide.contains(&"chapter:c1".to_string()));
        // The root row's own count is the same set: what the view and the sidebar show.
        assert_eq!(v.row("ms2").unwrap().counted.len(), 3);
        let words: HashMap<String, u64> =
            [("chapter:c1", 10), ("chapter:t1", 3), ("chapter:t2", 4)].map(|(d, n)| (d.to_string(), n)).into();
        assert_eq!(words_of(v.included_bodies(&m), &words), 10);
        assert_eq!(words_of(v.included_bodies("ms2"), &words), 7);

        // Which manuscript each node is in.
        assert_eq!(v.manuscript_of.get("s1").map(String::as_str), Some("ms2"));
        assert_eq!(v.manuscript_of.get("c2").map(String::as_str), Some(m.as_str()));
        assert_eq!(v.manuscript_of.get("ms2").map(String::as_str), Some("ms2"));
        assert!(!v.manuscript_of.contains_key("n1"), "a note is in none");

        // Each root row's + adds to its own, named by it; no other row has one.
        let add = |v: &BinderView, id: &str| v.row(id).unwrap().add.clone().map(|a| (a.tip, a.title));
        let said = |tip: &str, title: &str| Some((tip.to_string(), title.to_string()));
        assert_eq!(add(&v, &m), said("New chapter in Salt", "New chapter"));
        assert_eq!(add(&v, "ms2"), said("New chapter in Tidewater", "New chapter"));
        assert_eq!(v.rows.iter().filter(|r| r.add.is_some()).count(), 2);

        // With one manuscript it needs no name.
        let one = book();
        assert_eq!(add(&build("b", &one), &root(&one)), said("New chapter", "New chapter"));
        // A stack topped by parts makes a part, under the tooltip it always had.
        let mut p = book();
        let m = root(&p);
        apply(&mut p, |p| binder::set_levels(p, &m, &["Part".into(), "Chapter".into()])).unwrap();
        assert_eq!(add(&build("b", &p), &m), said("New chapter", "New part"));
    }

    #[test]
    fn only_included_sections_offer_a_preview() {
        let (mut p, m) = two_manuscripts();
        apply(&mut p, |p| {
            binder::set_excluded(p, "t1", true)?;
            binder::delete(p, "c2")
        })
        .unwrap();
        let v = build("b", &p);
        let offers = |id: &str| v.rows.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no row {id}")).previews();
        assert!(offers("c1") && offers("t2"));
        // Excluded, inside what is, in the trash, a note, a manuscript itself.
        for id in ["t1", "s1", "c2", "n1", &m, "ms2"] {
            assert!(!offers(id), "{id}");
        }
    }

    #[test]
    fn feedback_waits_on_the_manuscript_its_section_is_in() {
        let (p, m) = two_manuscripts();
        let v = build("b", &p);
        let fb = |id: &str, section: &str, link: &str, resolved: bool| -> plotweb_common::BetaFeedback {
            serde_json::from_value(serde_json::json!({
                "id": id, "link_id": link, "chapter_id": section, "selected_text": "", "context_block": "",
                "comment": "", "reader_name": "Wren", "resolved": resolved, "created_at": "", "replies": [],
                "source": if link.is_empty() { "agent" } else { "reader" },
            }))
            .unwrap()
        };
        let link = |id: &str, ms: Option<&str>| -> plotweb_common::BetaReaderLink {
            serde_json::from_value(serde_json::json!({
                "id": id, "book_id": "b", "token": "t", "reader_name": "Wren", "max_chapter_index": null,
                "active": true, "created_at": "", "manuscript_id": ms,
            }))
            .unwrap()
        };
        let links = [link("salt", None), link("tide", Some("ms2"))];
        let feedback = [
            fb("1", "c1", "salt", false),
            fb("2", "c1", "salt", true),
            // The agent's own waits too.
            fb("3", "c2", "", false),
            // A scene, wherever its link reads now.
            fb("4", "s1", "salt", false),
            // Cut since, or gone: with its link's manuscript, else the primary.
            fb("5", "gone", "tide", false),
            fb("6", "n1", "salt", false),
            fb("7", "gone", "deleted-link", false),
        ];
        let waiting = feedback_waiting(&v, &feedback, &links);
        assert_eq!(waiting, [(m, 4), ("ms2".to_string(), 2)].into());
        assert!(feedback_waiting(&v, &feedback[1..2], &links).is_empty());
        assert_eq!(waiting_text("Beta readers", 0), "Beta readers");
        assert_eq!(waiting_text("Beta readers", 1), "Beta readers: 1 comment waiting");
        assert_eq!(waiting_text("Beta readers", 2), "Beta readers: 2 comments waiting");
    }

    #[test]
    fn the_open_manuscript_is_the_one_asked_for_while_it_is_live() {
        let (mut p, m) = two_manuscripts();
        let v = build("b", &p);
        assert_eq!(v.open_manuscript(Some("ms2")).as_deref(), Some("ms2"));
        assert_eq!(v.open_manuscript(None).as_deref(), Some(m.as_str()), "none: the primary");
        assert_eq!(v.open_manuscript(Some("gone")).as_deref(), Some(m.as_str()), "unknown: the primary");
        assert_eq!(v.open_manuscript(Some("c1")).as_deref(), Some(m.as_str()), "a chapter is no manuscript");
        // What may be made the open one ("Set the levels" once passed "").
        assert!(v.is_manuscript("ms2") && v.is_manuscript(&m));
        assert!(!v.is_manuscript("") && !v.is_manuscript("c1") && !v.is_manuscript("gone"));
        // Tidewater in the trash: the primary.
        p.delete_subtree(&NodeId::from("ms2")).unwrap();
        let v = build("b", &p);
        assert_eq!(v.open_manuscript(Some("ms2")).as_deref(), Some(m.as_str()));
        assert!(!v.is_manuscript("ms2"), "a trashed manuscript is not opened");
        // The primary in the trash (Tidewater back): the first live one, Tidewater.
        p.restore(&NodeId::from("ms2")).unwrap();
        p.delete_subtree(&NodeId::from(m.as_str())).unwrap();
        let v = build("b", &p);
        assert_eq!(v.stored_primary.as_deref(), Some(m.as_str()), "stored as it was");
        assert_eq!(v.open_manuscript(None).as_deref(), Some("ms2"));
        assert_eq!(v.open_manuscript(Some(m.as_str())).as_deref(), Some("ms2"));
        // No manuscript at all: none.
        p.delete_subtree(&NodeId::from("ms2")).unwrap();
        assert_eq!(build("b", &p).open_manuscript(Some("ms2")), None);
    }

    #[test]
    fn a_filter_keeps_every_manuscripts_own_row() {
        let (p, m) = two_manuscripts();
        let v = build("b", &p);
        // Nothing matches: each root row stays, with its +.
        let without = (0..3).fold(SceneFilter::default(), |f, _| f.cycled(&SceneTerm::NoStatus));
        let shown = filter_rows(&v, &without);
        assert!(shown.active && shown.matched_shown == 0);
        assert!(shown.is_shown(&m) && shown.is_shown("ms2") && !shown.is_shown("c1"));
    }

    #[test]
    fn the_export_offers_only_the_open_manuscripts_chapters() {
        let (p, m) = two_manuscripts();
        let tree = p.tree();
        let all = ["c1", "c2", "c3", "t1", "s1", "t2"];
        assert_eq!(export_choices(&tree, all, Some(m.as_str())), ["c1", "c2", "c3"]);
        assert_eq!(export_choices(&tree, all, Some("ms2")), ["t1", "t2"], "the scene goes with its chapter");
        assert_eq!(export_choices(&tree, all, None), ["c1", "c2", "c3", "t1", "t2"]);
    }

    #[test]
    fn a_move_between_manuscripts_says_where_it_is_counted_now() {
        let title = |id: &NodeId| if id.as_str() == "ms2" { "Tidewater".to_string() } else { "The Salt Road".to_string() };
        let across = binder::Moved {
            was_included: true,
            now_included: true,
            from_manuscript: Some(NodeId::from("m")),
            to_manuscript: Some(NodeId::from("ms2")),
            ..Default::default()
        };
        assert_eq!(
            move_message(&across, 1980, title).unwrap(),
            "Moved to Tidewater: counted there now. Live links to The Salt Road no longer show it; live links to Tidewater do, up to their limit."
        );
        // The real op says so too: Two moved into Tidewater.
        let (mut p, _) = two_manuscripts();
        let moved = apply(&mut p, |p| binder::move_node(p, "c2", "ms2", 0)).unwrap();
        assert_eq!(
            move_message(&moved, 1, title).unwrap(),
            "Moved to Tidewater: counted there now. Live links to The Salt Road no longer show it; live links to Tidewater do, up to their limit."
        );
        // Within one manuscript: nothing, as before.
        let within = binder::Moved {
            was_included: true,
            now_included: true,
            from_manuscript: Some(NodeId::from("m")),
            to_manuscript: Some(NodeId::from("m")),
            ..Default::default()
        };
        assert_eq!(move_message(&within, 10, title), None);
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

    // ── P9d: making and deleting manuscripts ─────────────────────────────────

    #[test]
    fn a_new_manuscript_starts_with_the_open_ones_settings_and_its_own_stack() {
        let open = ManuscriptMeta {
            levels: vec!["Part".into(), "Chapter".into(), "Scene".into()],
            numbering: Numbering::PerParent,
            font_settings_json: r#"{"body":"Lora"}"#.into(),
            page_level: Some("Part".into()),
            show_titles: true,
        };
        assert_eq!(new_manuscript_levels(Some(&open)), ["Part", "Chapter", "Scene"]);
        assert_eq!(new_manuscript_levels(None), ["Chapter"]);
        let meta = new_manuscript_meta(Some(&open), vec!["Chapter".into(), "Scene".into()]);
        assert_eq!(meta.levels, ["Chapter", "Scene"]);
        assert_eq!(meta.numbering, Numbering::PerParent);
        assert_eq!(meta.font_settings_json, open.font_settings_json, "its typography");
        assert!(meta.show_titles);
        assert_eq!(meta.page_level, None, "Part is not in the new stack: the default");
        let same = new_manuscript_meta(Some(&open), open.levels.clone());
        assert_eq!(same, open, "nothing changed in the dialog: a copy");
        assert_eq!(new_manuscript_meta(None, vec!["Story".into()]).levels, ["Story"]);
    }

    fn link(ms: Option<&str>, active: bool, pinned: Option<&str>) -> plotweb_common::BetaReaderLink {
        plotweb_common::BetaReaderLink {
            id: "l".into(),
            book_id: "b".into(),
            token: "t".into(),
            reader_name: "Wren".into(),
            active,
            pinned_commit: pinned.map(str::to_string),
            manuscript_id: ms.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn the_delete_confirm_counts_the_manuscripts_own_links() {
        let links = [
            link(Some("ms2"), true, None),
            link(Some("ms2"), true, None),
            link(Some("ms2"), true, Some("cp-1")),
            link(Some("ms2"), false, None),
            link(None, true, None),
            link(Some(""), true, None),
            link(Some("ms3"), true, None),
        ];
        assert_eq!(links_of_manuscript(&links, "ms2", "b"), (2, 1));
        // A link naming none reads the stored primary, or with none recorded the book's
        // own root (the caller passes whichever applies, as the server's `link_root`
        // resolves it), never the first live manuscript.
        assert_eq!(links_of_manuscript(&links, "b", "b"), (2, 0));
        assert_eq!(links_of_manuscript(&links, "ms3", "b"), (1, 0));
        assert_eq!(links_of_manuscript(&links, "ms3", "ms3"), (3, 0));
    }

    #[test]
    fn a_links_limit_is_told_in_its_own_manuscripts_top_level() {
        use plotweb_common::LinkLimit;
        let mut v = BinderView { book_id: "b".into(), ..Default::default() };
        assert_eq!(link_root(&v, &link(None, true, None)), "b", "none recorded: the book's own root");
        v.stored_primary = Some("ms1".into());
        assert_eq!(link_root(&v, &link(Some(""), true, None)), "ms1");
        assert_eq!(link_root(&v, &link(Some("ms2"), true, None)), "ms2");
        let parts = ManuscriptMeta { levels: vec!["Part".into(), "Chapter".into()], ..Default::default() };
        let mut l = link(None, true, None);
        assert_eq!(link_access(&l, &link_unit(Some(&parts))), "Access: all parts");
        assert_eq!(link_access(&l, &link_unit(None)), "Access: all chapters");
        l.max_chapter_index = Some(2);
        assert_eq!(link_access(&l, &link_unit(Some(&parts))), "Access: up to part 3", "an older server");
        l.limit = Some(LinkLimit { after: Some("Low water".into()), ..Default::default() });
        assert_eq!((link_access(&l, "part").as_str(), link_gone(&l)), ("Access: up to Low water", None));
        l.limit = Some(LinkLimit { node: Some("x".into()), after: Some("Low water".into()), gone: Some("Flood".into()) });
        assert_eq!(link_access(&l, "part"), "Access: up to Low water");
        assert_eq!(
            link_gone(&l).as_deref(),
            Some("\u{201c}Flood\u{201d}, where this link stopped, is not in the manuscript any more. The link stops after \u{201c}Low water\u{201d} now, and chapters added since are not shown. Edit the link to choose again.")
        );
        l.limit = Some(LinkLimit { node: Some("x".into()), after: None, gone: Some("Flood".into()) });
        assert_eq!(link_access(&l, "part"), "Access: nothing");
        assert!(link_gone(&l).unwrap().contains("shows nothing now"));
    }

    #[test]
    fn a_links_stops_are_what_its_readers_see_and_its_places_all_there_is() {
        let (mut p, m) = two_manuscripts();
        apply(&mut p, |p| binder::set_excluded(p, "t1", true)).unwrap();
        apply(&mut p, |p| binder::create(p, "s2", "Storm", "t2", 0, NewNode::Section)).unwrap();
        let v = build("b", &p);
        let stops: Vec<_> = v.stops("ms2").into_iter().map(|s| (s.id, s.title, s.depth)).collect();
        assert_eq!(stops, [("t2".into(), "Flood".into(), 1), ("s2".into(), "Storm".into(), 2)]);
        assert_eq!(v.places("ms2"), plotweb_common::link_limit::places(&p.tree(), "ms2"));
        assert_eq!(v.title_in("ms2", "t1").as_deref(), Some("Low water"), "excluded, and still in it");
        assert_eq!(v.title_in(&m, "t1"), None);
        assert_eq!(v.title_of_first("ms2", 2).as_deref(), Some("Flood"));
        assert_eq!(v.title_of_first("ms2", 9).as_deref(), Some("Flood"));
    }

    #[test]
    fn an_editor_is_spellchecked_by_its_own_manuscript_else_the_open_one() {
        let (mut p, m) = two_manuscripts();
        assert_eq!(Spelling::of(&p, &build("b", &p)), Spelling::default(), "everything is on");
        p.change(|p| plotweb_crdt::project::spellcheck::set(p, "ms2", false)).unwrap();
        let v = build("b", &p);
        let s = Spelling::of(&p, &v);
        assert!(s.manuscript(&m) && !s.manuscript("ms2"));
        let in_ms2 = v.manuscript_of.iter().find(|(id, root)| *root == "ms2" && *id != "ms2").map(|(id, _)| id.clone());
        let in_m = v.manuscript_of.iter().find(|(id, root)| **root == m && **id != m).map(|(id, _)| id.clone());
        // A scene goes by its own manuscript, whichever is open.
        assert!(!s.editor(Some(&in_ms2.expect("a part of ms2")), Some(&m)));
        assert!(s.editor(Some(&in_m.expect("a part of the first")), Some("ms2")));
        // A note, and a node in no manuscript, by the open one, else the primary.
        assert!(!s.editor(None, Some("ms2")));
        assert!(!s.editor(Some("a-note"), Some("ms2")));
        assert!(s.editor(None, Some(&m)));
        assert!(s.editor(None, None), "the primary is on");
    }

    #[test]
    fn the_view_says_what_each_manuscripts_new_links_start_from() {
        use plotweb_common::link_defaults::{LinkDefaults, StartLimit};
        let (mut p, m) = two_manuscripts();
        assert!(build("b", &p).link_defaults.is_empty());
        let want = LinkDefaults { limit: StartLimit::First(3), pinned: false };
        p.change(|p| plotweb_crdt::project::link_defaults::set(p, "ms2", &want)).unwrap();
        let v = build("b", &p);
        assert_eq!(v.link_defaults.get("ms2"), Some(&want));
        assert_eq!(v.link_defaults.get(&m), None);
    }

    #[test]
    fn the_delete_confirm_says_what_goes_and_what_is_kept() {
        let counts = vec![("Chapter".to_string(), 3), ("Scene".to_string(), 14)];
        assert_eq!(
            delete_manuscript_text("Tidewater", 6910, &counts, 2, 0),
            "Tidewater (6,910 words, 3 chapters, 14 scenes) moves to the trash with everything in it. \
             Its 2 beta links stop working until you restore it. Feedback is kept."
        );
        assert_eq!(
            delete_manuscript_text("Tidewater", 1, &[("Chapter".to_string(), 1)], 1, 1),
            "Tidewater (1 word, 1 chapter) moves to the trash with everything in it. \
             Its beta link stops working until you restore it. \
             A link pinned to a version keeps showing that version. Feedback is kept."
        );
        assert_eq!(
            delete_manuscript_text("", 0, &[], 0, 3),
            "Untitled (0 words) moves to the trash with everything in it. \
             3 links pinned to a version keep showing that version. Feedback is kept."
        );
    }

    #[test]
    fn deleting_a_manuscript_leaves_the_binder_on_the_next_and_its_trash_row_opens_it() {
        let (mut p, m) = two_manuscripts();
        apply(&mut p, |p| binder::delete(p, "ms2")).unwrap();
        let v = build("b", &p);
        assert!(!v.several() && !v.is_manuscript("ms2"));
        assert_eq!(v.open_manuscript(Some("ms2")).as_deref(), Some(m.as_str()), "the open one falls back");
        let row = v.row("ms2").expect("its trash row");
        assert_eq!((row.area.clone(), row.opens), (Area::Trash, Opens::Manuscript));
        assert_eq!(v.manuscript_title("ms2").as_deref(), Some("Tidewater"), "named while in the trash");
        assert!(v.row("t1").is_none(), "its parts are not rows of their own");
        // The last one too: no manuscript, no header; the open one is none.
        apply(&mut p, |p| binder::delete(p, &m)).unwrap();
        let v = build("b", &p);
        assert!(v.manuscripts.is_empty());
        assert_eq!(v.open_manuscript(Some(&m)), None);
        assert_eq!(import_choices(&v), vec![(ImportInto::New, "As a new manuscript".to_string())]);
    }

    #[test]
    fn an_import_names_its_manuscript_only_when_there_are_several() {
        let (p, m) = two_manuscripts();
        let v = build("b", &p);
        let choices: Vec<String> = import_choices(&v).into_iter().map(|(_, l)| l).collect();
        assert_eq!(choices, ["Into Salt", "Into Tidewater", "As a new manuscript"]);
        let tide = ImportInto::Manuscript("ms2".into());
        assert_eq!(import_query(&tide, true, Some(&m)), "?manuscript=ms2");
        assert_eq!(import_query(&ImportInto::Manuscript(m.clone()), false, Some(&m)), "");
        assert_eq!(import_query(&ImportInto::New, true, Some("ms2")), "?new_manuscript=true&like=ms2");
        assert_eq!(import_query(&ImportInto::New, false, Some(&m)), "?new_manuscript=true");
        assert_eq!(import_query(&ImportInto::New, true, None), "?new_manuscript=true");
        // None named (the binder not built yet): the old request, nothing made.
        assert_eq!(import_query(&ImportInto::Manuscript(String::new()), true, None), "");
    }

    /// Review round 1: an import is a new manuscript by default only when the binder
    /// is built and lists none, never because it is not built yet.
    #[test]
    fn an_import_defaults_to_a_new_manuscript_only_when_there_is_none() {
        assert_eq!(import_default(true, None), ImportInto::New);
        assert_eq!(import_default(false, None), ImportInto::Manuscript(String::new()));
        assert_eq!(import_query(&import_default(false, None), false, None), "");
        assert_eq!(import_default(false, Some("ms2".into())), ImportInto::Manuscript("ms2".into()));
    }
}
