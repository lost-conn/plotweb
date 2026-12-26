//! A book's manuscript as the reading surfaces see it (phase P, slice P5).
//!
//! Export, word counts, search, beta readers, version history and the MCP tools all
//! walk the same tree: the project's own for a project-backed book, and for a book
//! still served from `book:` (never flagged, refused, or rolled back) the tree its
//! project *would* have — built in memory by the very records [`super::project_from_book`]
//! seeds, written nowhere. So there is one tree-walking path per surface, not a tree
//! path beside a chapter-list path, and a flat book reads identically either way.

use plotweb_common::text_preset::Looks;
use plotweb_common::tree::cards::Status;
use plotweb_common::tree::{self, FlowSection, Kind, NodeId, NodeRecord, Section, Tree};

use super::{
    MIGRATED_LEVELS, MigrationRefusal, Project, ProjectMeta, normalize_book, primary_manuscript,
    seed_actor, seed_records,
};
use crate::book::BookStructure;

/// A book's tree and the settings of the manuscript the surfaces read: its primary
/// manuscript ([`Self::of_project`]), or one the caller names (P9,
/// [`Self::of_project_manuscript`], [`Self::for_manuscript`]).
#[derive(Clone, Debug)]
pub struct ManuscriptView {
    pub meta: ProjectMeta,
    /// The manuscript's typography (stored JSON), as `book:` keeps it.
    pub font_settings_json: String,
    /// The manuscript's root, `None` when the project has none.
    pub manuscript: Option<NodeId>,
    /// The manuscript's level stack (heading levels come from it).
    pub levels: Vec<String>,
    /// The level (a 1-based place in `levels`) that starts a new page for a reader.
    pub page_level: usize,
    /// Whether readers see the titles of what flows inside a page.
    pub show_titles: bool,
    pub tree: Tree,
    /// The tree holds the book's chapters only: a `book:`-served book a migration
    /// refuses is read without its notes ([`Self::of_book`]'s fallback), so the tree
    /// says nothing about them and a caller counting notes must ask the book itself.
    /// False for a project and for every book a migration accepts.
    pub notes_left_out: bool,
    /// The project's scene status list (P8; the starting list for a `book:` book, which
    /// has no cards).
    pub statuses: Vec<Status>,
    /// How the text of each of the project's presets looks ([`super::presets`]; none for a
    /// `book:` book).
    pub presets: Looks,
    /// The project's primary manuscript ([`primary_manuscript`]), whatever this view
    /// reads: what [`Self::legacy_view`] serves.
    pub primary: Option<NodeId>,
    /// The primary manuscript's typography, for [`Self::legacy_view`].
    pub primary_font_settings_json: String,
}

impl ManuscriptView {
    /// A stored project's primary manuscript.
    pub fn of_project(project: &Project) -> ManuscriptView {
        let meta = project.meta();
        let tree = project.tree();
        let manuscript = primary_manuscript(&meta, &tree);
        let settings = manuscript
            .as_ref()
            .and_then(|m| project.manuscripts().remove(m))
            .unwrap_or_default();
        ManuscriptView {
            meta,
            page_level: settings.page_level(),
            show_titles: settings.show_titles,
            primary_font_settings_json: settings.font_settings_json.clone(),
            font_settings_json: settings.font_settings_json,
            primary: manuscript.clone(),
            manuscript,
            levels: settings.levels,
            tree,
            notes_left_out: false,
            statuses: project.statuses(),
            presets: super::presets::looks(project),
        }
    }

    /// A stored project's manuscript `root` (P9): `None` unless `root` is a live
    /// manuscript of it (an unknown, trashed or non-manuscript id is never read as the
    /// primary).
    pub fn of_project_manuscript(project: &Project, root: &str) -> Option<ManuscriptView> {
        let settings = project.manuscripts().remove(&NodeId::from(root)).unwrap_or_default();
        ManuscriptView::of_project(project).for_manuscript(root, settings)
    }

    /// This view turned to manuscript `root` of the same tree, read by `settings` (its
    /// stored [`super::ManuscriptMeta`]). `None` unless `root` is a live manuscript.
    /// The view's own manuscript comes back unchanged, whatever `settings` say.
    pub fn for_manuscript(
        mut self,
        root: &str,
        settings: super::ManuscriptMeta,
    ) -> Option<ManuscriptView> {
        if self.manuscript.as_ref().is_some_and(|m| m.as_str() == root) {
            return Some(self);
        }
        let live = self.tree.is_live(root)
            && self.tree.record(root).is_some_and(|r| r.kind == Kind::Manuscript)
            && self.tree.manuscripts().iter().any(|m| m.as_str() == root);
        if !live {
            return None;
        }
        self.manuscript = Some(NodeId::from(root));
        self.page_level = settings.page_level();
        self.show_titles = settings.show_titles;
        self.font_settings_json = settings.font_settings_json;
        self.levels = settings.levels;
        Some(self)
    }

    /// Whether this view reads the project's primary manuscript (what a caller that
    /// names none gets).
    pub fn is_primary(&self) -> bool {
        self.manuscript == self.primary
    }

    /// A book served from `book:`, as the tree its project would be (built in memory,
    /// written nowhere): the book repaired exactly as a migration repairs it, one
    /// manuscript with the book's id, its chapters at level 1.
    ///
    /// A book a migration would refuse (an id that is both a chapter and a note, say)
    /// is read with its chapters only: the notes are not part of any manuscript, so no
    /// reading surface loses anything. Refused only when even the chapters cannot be
    /// held (an empty or reserved chapter id, or one equal to the book's).
    pub fn of_book(book_id: &str, book: &BookStructure) -> Result<ManuscriptView, MigrationRefusal> {
        let (normalized, notes_left_out) = match normalize_book(book, book_id) {
            Ok((normalized, _)) => (normalized, false),
            Err(_) => {
                let chapters_only = BookStructure {
                    chapters: book.chapters.clone(),
                    title: book.title.clone(),
                    description: book.description.clone(),
                    font_settings_json: book.font_settings_json.clone(),
                    cover_ref: book.cover_ref.clone(),
                    created_at: book.created_at.clone(),
                    calendar_json: book.calendar_json.clone(),
                    span_rule: book.span_rule.clone(),
                    ..BookStructure::default()
                };
                (normalize_book(&chapters_only, book_id)?.0, true)
            }
        };
        let manuscript = NodeId::from(book_id);
        let levels: Vec<String> = MIGRATED_LEVELS.iter().map(|s| s.to_string()).collect();
        let actor = seed_actor(book_id).to_hex_string();
        let records = seed_records(&manuscript, &normalized, &levels, &actor);
        Ok(ManuscriptView {
            meta: ProjectMeta {
                title: normalized.title.clone(),
                description: normalized.description.clone(),
                cover_ref: normalized.cover_ref.clone(),
                created_at: normalized.created_at.clone(),
                calendar_json: normalized.calendar_json.clone(),
                span_rule: normalized.span_rule.clone(),
                primary: Some(manuscript.clone()),
            },
            font_settings_json: normalized.font_settings_json.clone(),
            primary_font_settings_json: normalized.font_settings_json.clone(),
            primary: Some(manuscript.clone()),
            manuscript: Some(manuscript),
            page_level: tree::page_level(&levels, None),
            show_titles: false,
            levels,
            tree: tree::materialize(records),
            notes_left_out,
            statuses: tree::cards::starting_statuses(),
            presets: Looks::new(),
        })
    }

    /// The book as today's code sees it, from this tree: [`super::legacy_view`] without
    /// materialising the project a second time (for a project-backed book; for a
    /// `book:` book, the normalized book).
    /// Always the primary manuscript's, whichever manuscript this view reads.
    pub fn legacy_view(&self) -> BookStructure {
        super::legacy_view_of(
            self.meta.clone(),
            self.primary_font_settings_json.clone(),
            self.primary.as_ref(),
            &self.tree,
        )
    }

    /// The manuscript's included nodes in reading order ([`Tree::sections`]).
    pub fn sections(&self) -> Vec<Section> {
        match &self.manuscript {
            Some(root) => self.tree.sections(root.as_str(), &self.levels),
            None => Vec::new(),
        }
    }

    /// A section as [`tree::compose`] takes it, with its ancestors below the root.
    pub fn flow_section(&self, section: &Section) -> FlowSection {
        FlowSection {
            id: section.id.clone(),
            ancestors: self
                .tree
                .ancestry(section.id.as_str())
                .into_iter()
                .filter(|a| self.manuscript.as_ref() != Some(a))
                .collect(),
            heading: section.heading,
        }
    }

    /// The section `id` and its place in [`Self::sections`], if it is one.
    pub fn section(&self, id: &str) -> Option<(usize, Section)> {
        self.sections().into_iter().enumerate().find(|(_, s)| s.id.as_str() == id)
    }

    pub fn record(&self, id: &str) -> Option<&NodeRecord> {
        self.tree.record(id)
    }

    /// A node's title ("" for an unknown id).
    pub fn title(&self, id: &str) -> &str {
        self.record(id).map(|r| r.title.as_str()).unwrap_or_default()
    }

    /// The body document a node names.
    pub fn body(&self, id: &str) -> Option<&str> {
        self.record(id).and_then(|r| r.body.as_deref())
    }

    /// Every node of the manuscript below its root, depth first in sibling order,
    /// excluded subtrees included (they are the manuscript's, though no reader sees
    /// them): what a checkpoint records.
    pub fn manuscript_nodes(&self) -> Vec<NodeId> {
        let Some(root) = &self.manuscript else {
            return Vec::new();
        };
        let mut all = self.tree.subtree(root.as_str());
        all.retain(|id| id != root);
        all
    }

    /// Whether the manuscript is what today's chapter list shows exactly: every node
    /// below the root a direct child that is neither excluded nor nested, carrying its
    /// own `chapter:{id}` body, and the root without a body of its own. True for every
    /// book that was never edited by a client from a later slice.
    pub fn is_flat(&self) -> bool {
        let Some(root) = &self.manuscript else {
            return true;
        };
        if self.body(root.as_str()).is_some() {
            return false;
        }
        self.manuscript_nodes().iter().all(|id| {
            let Some(r) = self.record(id.as_str()) else {
                return false;
            };
            r.kind == Kind::Node
                && self.tree.parent(id.as_str()) == Some(root)
                && !r.excluded
                && r.body.as_deref() == Some(format!("chapter:{id}").as_str())
        })
    }
}
