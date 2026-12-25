//! The manuscript as every reading surface walks it (phase P, slice P5).
//!
//! Export, the dashboard's word count, beta readers' live views and the MCP tools
//! (outline, read, search, stats, review comments) all read a book through here: its
//! tree ([`ManuscriptView`]: the project's own for a project-backed book, the tree its
//! project would have for one still served from `book:`), walked title → body →
//! children over **included** nodes only ([`plotweb_common::tree::Tree::sections`]).
//! Nothing outside the manuscript (notes, the trash, recovered orphans) and nothing
//! excluded is ever read, counted, exported or shown.
//!
//! A flat book — every book today — reads as its chapters, in order, each with its
//! `chapter:` body, exactly as `routes::chapters::list_chapters_inner` lists them: a
//! `chapter:{id}` body is read through the very same `routes::canonical_chapter_from`
//! (git fallback while git is live included), so every surface's output for such a
//! book is unchanged byte for byte. Other bodies (`node:` bodies, a body on a
//! container, a note moved into a manuscript) are read from the canonical store, owner
//! checked, like any body: the legacy readers could not see them at all.
//!
//! A reader does not turn through sections but through **pages**: [`manuscript`] carries
//! the manuscript's page settings beside its parts, and export, preview and beta links
//! compose them with the one [`plotweb_common::tree::compose`] (see
//! [`crate::beta_frozen::ReaderBook::pages`] and [`page`]).
//!
//! A book that is not cut over has no tree to walk: it is read through the legacy git
//! path as before, each chapter a level-1 section.
//!
//! **Which manuscript** (phase P, P9a; `docs/phase-p9-manuscripts.md` §2.2): every read
//! names one ([`Which`]). [`Which::Primary`] is what every caller that names none gets,
//! so a one-manuscript project reads byte for byte as before. A named manuscript that is
//! not a live manuscript of the book (unknown, trashed) is **not read** (`Ok(None)`:
//! 404 on REST), never the primary in its place. A section read ([`part_and_view`], [`page`]) can
//! also ask for whichever manuscript holds the section ([`Scope::Holding`]).

use std::collections::BTreeMap;

use plotweb_common::Chapter;
use plotweb_common::link_limit::{self, Limit, Place};
use plotweb_common::tree::{FlowSection, ManuscriptMeta, NodeId, Section};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::ManuscriptView;
use crate::routes::OnUnreadable;

use crate::AppState;
use crate::beta_limits::Outline;

/// Which manuscript of a book a read is about (P9a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which<'a> {
    /// The project's primary manuscript (`meta.primary`, else the first live one): what
    /// a caller naming none gets.
    Primary,
    /// A manuscript by its root id. One that is not a live manuscript is not read.
    Named(&'a str),
}

impl<'a> Which<'a> {
    /// A request's optional `manuscript` parameter: absent or empty is the primary.
    pub fn param(param: Option<&'a str>) -> Which<'a> {
        match param.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => Which::Named(m),
            None => Which::Primary,
        }
    }
}

/// Which manuscript a section read looks in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope<'a> {
    /// That manuscript only (a beta link's: a section elsewhere is not found).
    In(Which<'a>),
    /// Whichever manuscript holds the section (the author's own surfaces: the preview's
    /// page, MCP `read_chapter`, a review comment), so a caller need not know where a
    /// section lives.
    Holding,
}

/// A cut-over book's structure as today's routes see it, with the tree it came from.
#[derive(Clone)]
pub struct Read {
    /// The legacy shape (the project's legacy view, or `book:` itself): always the
    /// primary manuscript's, whichever manuscript `view` reads.
    pub structure: BookStructure,
    /// The manuscript this read is about ([`Read::select`]; the primary from [`read`]).
    pub view: ManuscriptView,
    /// Every manuscript's stored settings, to turn the view to another one.
    settings: BTreeMap<NodeId, ManuscriptMeta>,
    /// The primary manuscript as stored (`meta.primary`; a `book:`-served book's own
    /// id), live or not: never the first-live fallback `view.primary` may be. What a
    /// beta link made before P9 (no manuscript of its own) reads.
    pub stored_primary: Option<NodeId>,
}

impl Read {
    /// This read turned to manuscript `which`; `None` when that is not a live
    /// manuscript of the book.
    pub fn select(self, which: Which<'_>) -> Option<Read> {
        let Which::Named(root) = which else {
            let primary = self.view.primary.clone();
            return match primary {
                Some(p) if self.view.manuscript.as_ref() != Some(&p) => self.select(Which::Named(p.as_str())),
                _ => Some(self),
            };
        };
        let settings = self.settings.get(&NodeId::from(root)).cloned().unwrap_or_default();
        let Read { structure, view, settings: all, stored_primary } = self;
        let view = view.for_manuscript(root, settings)?;
        Some(Read { structure, view, settings: all, stored_primary })
    }

    /// This read turned to manuscript `root` **in the trash** (version history only:
    /// the last checkpoint of a manuscript deleted inside the debounce, P9b). `None`
    /// unless `root` is a manuscript the trash holds. No reading surface uses this: a
    /// trashed manuscript is never read as text.
    pub fn select_trashed(self, root: &str) -> Option<Read> {
        let tree = &self.view.tree;
        let trashed = tree.trash().iter().any(|t| t.as_str() == root)
            && tree.record(root).is_some_and(|r| r.kind == plotweb_common::tree::Kind::Manuscript);
        if !trashed {
            return None;
        }
        let settings = self.settings.get(&NodeId::from(root)).cloned().unwrap_or_default();
        let Read { structure, mut view, settings: all, stored_primary } = self;
        view.manuscript = Some(NodeId::from(root));
        view.page_level = settings.page_level();
        view.show_titles = settings.show_titles;
        view.font_settings_json = settings.font_settings_json;
        view.levels = settings.levels;
        Some(Read { structure, view, settings: all, stored_primary })
    }

    /// The roots of the book's manuscripts in the trash, in the trash's order.
    pub fn trashed_manuscripts(&self) -> Vec<String> {
        let tree = &self.view.tree;
        tree.trash()
            .iter()
            .filter(|t| tree.record(t.as_str()).is_some_and(|r| r.kind == plotweb_common::tree::Kind::Manuscript))
            .map(|t| t.0.clone())
            .collect()
    }

    /// This read turned to the manuscript holding node `id`, if one does.
    fn holding(self, id: &str) -> Option<Read> {
        let root = plotweb_crdt::project::binder::manuscript_of(&self.view.tree, id)?;
        self.select(Which::Named(root.as_str()))
    }

    /// The book's live manuscripts in the project's order, each as a view.
    pub fn manuscripts(&self) -> Vec<ManuscriptView> {
        self.view
            .tree
            .manuscripts()
            .iter()
            .filter_map(|root| {
                let settings = self.settings.get(root).cloned().unwrap_or_default();
                self.view.clone().for_manuscript(root.as_str(), settings)
            })
            .collect()
    }

    /// The title readers and exports show for the manuscript read (§2.3): the project's
    /// for the primary (so a one-manuscript project reads as before), else the
    /// manuscript's own (the project's while it has none).
    pub fn title(&self) -> String {
        if self.view.is_primary() {
            return self.structure.title.clone();
        }
        title_of(&self.view, &self.structure)
    }

    /// What a beta link's limit is asked of ([`link_limit`]).
    fn places(&self) -> Vec<Place> {
        self.view.manuscript.as_ref().map(|root| link_limit::places(&self.view.tree, root.as_str())).unwrap_or_default()
    }
}

/// A manuscript's own title: its root's, or the project's when the root has none.
pub fn title_of(view: &ManuscriptView, structure: &BookStructure) -> String {
    let own = view.manuscript.as_ref().map(|m| view.title(m.as_str())).unwrap_or_default();
    if own.is_empty() { structure.title.clone() } else { own.to_string() }
}

/// The book's tree, from whichever structure document is live; `None` when the book is
/// not cut over or has no readable structure (the caller falls back exactly as it does
/// when `routes::cutover_structure` answers `None`).
pub async fn read(state: &AppState, book_id: &str) -> Option<Read> {
    match read_checked(state, book_id).await {
        Ok(found) => found,
        Err(e) => {
            eprintln!("[manuscript] book {book_id}: {e}");
            None
        }
    }
}

/// [`read`], telling a book with no tree (not cut over, or no structure document yet:
/// `Ok(None)`) from one whose tree cannot be read (`Err`), for a caller that must fail
/// closed (the MCP write rule).
pub async fn read_checked(state: &AppState, book_id: &str) -> Result<Option<Read>, String> {
    if !state.cutover.is_cut_over(book_id) {
        return Ok(None);
    }
    // Which document is live: decided (and any create, catch-up or fold-back done)
    // exactly as `cutover_structure` does it.
    let project = crate::projects::ensure(state, book_id).await?;
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    tokio::task::spawn_blocking(move || read_blocking(&crdt_dir, &book, project))
        .await
        .map_err(|e| format!("read worker failed: {e}"))?
}

/// [`read`] once it is known which document is live (`project`). Blocking.
pub fn read_blocking(
    crdt_dir: &std::path::Path,
    book_id: &str,
    project: bool,
) -> Result<Option<Read>, String> {
    Ok(read_blocking_with_heads(crdt_dir, book_id, project)?.map(|(read, _)| read))
}

/// [`read_blocking`], with the heads of the structure document read (the project's,
/// or `book:`'s): what version history records beside a snapshot. Blocking.
pub fn read_blocking_with_heads(
    crdt_dir: &std::path::Path,
    book_id: &str,
    project: bool,
) -> Result<Option<(Read, Vec<String>)>, String> {
    if project {
        return match crate::projects::load_blocking(crdt_dir, book_id)? {
            Some((project, heads)) => {
                // One materialisation: the legacy shape is derived from the same tree.
                let view = ManuscriptView::of_project(&project);
                let read = Read {
                    structure: view.legacy_view(),
                    view,
                    settings: project.manuscripts(),
                    stored_primary: project.meta().primary,
                };
                Ok(Some((read, heads)))
            }
            None => Err(format!("{}: no project document", crate::projects::doc_id(book_id))),
        };
    }
    let doc = format!("book:{book_id}");
    let Some((bytes, heads)) =
        crate::sync::snapshot_with_heads(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))?
    else {
        return Ok(None);
    };
    let structure =
        plotweb_crdt::materialize_book_structure(&bytes).map_err(|e| format!("{doc}: unreadable: {e}"))?;
    let view = book_view(book_id, &structure)?;
    let read = Read { structure, view, settings: BTreeMap::new(), stored_primary: Some(NodeId::from(book_id)) };
    Ok(Some((read, heads)))
}

/// The tree a `book:`-served book's project would have (written nowhere).
///
/// A chapter no tree can hold (an empty or reserved id, or the book's own: nothing the
/// server or a client writes, only a damaged document) is left out with a loud log
/// line rather than failing every surface of the book.
pub fn book_view(book_id: &str, structure: &BookStructure) -> Result<ManuscriptView, String> {
    match ManuscriptView::of_book(book_id, structure) {
        Ok(view) => Ok(view),
        Err(refusal) => {
            let usable = |id: &str| {
                plotweb_common::tree::NodeId::from(id).is_node_id() && id != book_id
            };
            let skipped: Vec<&str> = structure
                .chapters
                .iter()
                .map(|(id, _)| id.as_str())
                .filter(|id| !usable(id))
                .collect();
            eprintln!(
                "[manuscript] book:{book_id}: {refusal}; reading it without the chapter(s) {skipped:?}"
            );
            let mut kept = structure.clone();
            kept.chapters.retain(|(id, _)| usable(id));
            ManuscriptView::of_book(book_id, &kept)
                .map_err(|e| format!("book:{book_id} cannot be read as a tree: {e}"))
        }
    }
}

/// One section of the manuscript with its text, as a surface shows it.
#[derive(Debug, Clone)]
pub struct Part {
    /// Id, title, text, count and times; `sort_order` is its place in reading order.
    pub chapter: Chapter,
    /// The heading level it is printed under (1 for a chapter; 0: none, the
    /// manuscript root's own body).
    pub heading: usize,
    /// It names a body document (a container without one has empty `content`).
    pub has_body: bool,
    /// The body document it names.
    pub body: Option<String>,
    /// Edges below the manuscript root (1 for a chapter, 0 for the root's own body).
    pub depth: usize,
    /// Its ancestors below the manuscript root, nearest first.
    pub ancestors: Vec<String>,
}

impl Part {
    /// This section as the page composition takes it.
    pub fn flow(&self) -> FlowSection {
        FlowSection {
            id: self.chapter.id.as_str().into(),
            ancestors: self.ancestors.iter().map(|a| a.as_str().into()).collect(),
            heading: self.heading,
        }
    }
}

/// How a manuscript's readers see it in pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRules {
    /// The level that starts a page ([`plotweb_common::tree::page_level`]).
    pub page_level: usize,
    /// Whether what flows inside a page shows its title.
    pub show_titles: bool,
}

impl PageRules {
    /// What a book with no tree reads by: every chapter a page.
    const LEGACY: PageRules = PageRules { page_level: 1, show_titles: false };

    fn of(view: &ManuscriptView) -> PageRules {
        PageRules { page_level: view.page_level, show_titles: view.show_titles }
    }
}

/// A manuscript as a reading surface walks it: [`manuscript`]'s answer.
pub struct Walk {
    /// Its included sections with their text, in reading order.
    pub parts: Vec<Part>,
    /// Every node of it, excluded ones too, as a beta link's limit reads them.
    pub places: Vec<Place>,
    /// The rules their pages are composed by.
    pub rules: PageRules,
    /// The tree it was read from (`None` for a book with none).
    pub view: Option<ManuscriptView>,
    /// For a manuscript other than the primary, its own title and typography (stored
    /// JSON), which readers and exports show (§2.3, §2.4). `None` for the primary: the
    /// project's title and the book's typography, exactly as before.
    pub own: Option<(String, String)>,
}

/// Manuscript `which` of the book, every section with its text, in reading order.
/// `Ok(None)` when `which` names no live manuscript of the book. A body that exists but
/// cannot be read fails the whole read (never a blank section), as the chapter list does.
pub async fn manuscript(state: &AppState, book_id: &str, which: Which<'_>) -> Result<Option<Walk>, String> {
    manuscript_marking(state, book_id, which, &mut OnUnreadable::refuse()).await
}

/// [`manuscript`], a body that cannot be read left to `unreadable`.
async fn manuscript_marking(
    state: &AppState,
    book_id: &str,
    which: Which<'_>,
    unreadable: &mut OnUnreadable,
) -> Result<Option<Walk>, String> {
    let Some(read) = read(state, book_id).await else {
        if !legacy_is(book_id, which) {
            return Ok(None);
        }
        let parts = legacy_parts(state, book_id, unreadable).await?;
        return Ok(Some(legacy_walk(parts)));
    };
    let Some(read) = read.select(which) else {
        return Ok(None);
    };
    Ok(Some(walk(state, book_id, read, unreadable).await?))
}

/// Every live manuscript of the book in the project's order, each walked as
/// [`manuscript`] walks it (a book with no tree: its chapter list, as one).
pub async fn every_manuscript(state: &AppState, book_id: &str) -> Result<Vec<Walk>, String> {
    every_manuscript_marking(state, book_id, &mut OnUnreadable::refuse()).await
}

async fn every_manuscript_marking(
    state: &AppState,
    book_id: &str,
    unreadable: &mut OnUnreadable,
) -> Result<Vec<Walk>, String> {
    let Some(read) = read(state, book_id).await else {
        let parts = legacy_parts(state, book_id, unreadable).await?;
        return Ok(vec![legacy_walk(parts)]);
    };
    let roots: Vec<NodeId> = read.view.tree.manuscripts().to_vec();
    let Read { structure, view, settings, stored_primary } = read;
    let mut out = Vec::new();
    for root in roots {
        let one = Read {
            structure: structure.clone(),
            view: view.clone(),
            settings: settings.clone(),
            stored_primary: stored_primary.clone(),
        };
        if let Some(one) = one.select(Which::Named(root.as_str())) {
            out.push(walk(state, book_id, one, unreadable).await?);
        }
    }
    Ok(out)
}

/// A book with no tree is one manuscript, its root the book's id.
fn legacy_is(book_id: &str, which: Which<'_>) -> bool {
    match which {
        Which::Primary => true,
        Which::Named(m) => m == book_id,
    }
}

async fn walk(state: &AppState, book_id: &str, read: Read, unreadable: &mut OnUnreadable) -> Result<Walk, String> {
    let rules = PageRules::of(&read.view);
    let git = match state.live_git() {
        Some(git) if read.view.is_primary() => git.list_chapters(book_id).await.unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for (index, section) in read.view.sections().into_iter().enumerate() {
        let git = git.iter().find(|c| c.id == section.id.as_str()).cloned();
        out.push(build_part(state, book_id, &read, index, &section, git, unreadable)?);
    }
    let own = (!read.view.is_primary()).then(|| (read.title(), read.view.font_settings_json.clone()));
    Ok(Walk { parts: out, places: read.places(), rules, view: Some(read.view), own })
}

/// A page of a live book, with the text of its sections.
pub struct PageParts {
    pub kind: plotweb_common::tree::PageKind,
    pub parts: Vec<Part>,
    pub rules: PageRules,
}

/// What [`page`] found.
pub enum PageRead {
    Page(PageParts),
    /// No such section (in the manuscript looked in).
    Unknown,
    /// A section beyond the limit.
    Closed,
    /// The manuscript asked for is not a live manuscript of the book.
    NoManuscript,
}

/// The read a section read in `scope` looks at: `Err(true)` when the manuscript asked
/// for is not live, `Err(false)` when no manuscript holds the section.
fn scoped(read: Read, scope: Scope<'_>, id: &str) -> Result<Read, bool> {
    match scope {
        Scope::In(which) => read.select(which).ok_or(true),
        Scope::Holding => read.holding(id).ok_or(false),
    }
}

/// The page section `id` is on, among the sections of the manuscript `scope` names
/// within `limit`, reading no body but that page's.
pub async fn page(
    state: &AppState,
    book_id: &str,
    scope: Scope<'_>,
    id: &str,
    limit: &Limit,
) -> Result<PageRead, String> {
    let Some(read) = read(state, book_id).await else {
        if let Scope::In(which) = scope
            && !legacy_is(book_id, which)
        {
            return Ok(PageRead::NoManuscript);
        }
        // No tree: each chapter is a page.
        let part = crate::routes::chapters::get_chapter_inner(state, book_id, id).await?.map(legacy_part);
        return Ok(match part {
            None => PageRead::Unknown,
            Some(_) if !legacy_allows(state, book_id, id, limit).await? => PageRead::Closed,
            Some(part) => PageRead::Page(PageParts {
                kind: plotweb_common::tree::PageKind::Text,
                parts: vec![part],
                rules: PageRules::LEGACY,
            }),
        });
    };
    let read = match scoped(read, scope, id) {
        Ok(read) => read,
        Err(true) => return Ok(PageRead::NoManuscript),
        Err(false) => return Ok(PageRead::Unknown),
    };
    let sections = read.view.sections();
    let Some(asked) = sections.iter().position(|s| s.id.as_str() == id) else {
        return Ok(PageRead::Unknown);
    };
    let reach = limit.reach(&read.places());
    // (its place in the manuscript, the section, what the composition needs of it)
    let mut shown = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if reach.allows(section.id.as_str()) {
            shown.push((index, section, read.view.flow_section(section)));
        }
    }
    let Some(asked) = shown.iter().position(|(index, _, _)| *index == asked) else {
        return Ok(PageRead::Closed);
    };
    let rules = PageRules::of(&read.view);
    let flows: Vec<FlowSection> = shown.iter().map(|(_, _, flow)| flow.clone()).collect();
    let page = plotweb_common::tree::compose(&flows, rules.page_level)
        .into_iter()
        .find(|p| p.sections.contains(&asked))
        .ok_or_else(|| format!("book {book_id}: section {id} is on no page"))?;
    let mut parts = Vec::new();
    for (index, section, _) in &shown[page.sections.clone()] {
        let git = match state.live_git() {
            Some(git) if read.view.is_primary() && is_own_chapter_body(&read.view, section) => {
                git.get_chapter(book_id, section.id.as_str()).await.ok()
            }
            _ => None,
        };
        parts.push(build_part(state, book_id, &read, *index, section, git, &mut OnUnreadable::refuse())?);
    }
    Ok(PageRead::Page(PageParts { kind: page.kind, parts, rules }))
}

/// Section `id` of manuscript `which` with its text, and whether it is within `limit`;
/// `None` when it is not a section of it, or that manuscript is not live.
pub async fn chapter_within(
    state: &AppState,
    book_id: &str,
    which: Which<'_>,
    id: &str,
    limit: &Limit,
) -> Result<Option<(Chapter, bool)>, String> {
    let Some((Some(part), view)) = part_and_view(state, book_id, Scope::In(which), id).await? else {
        return Ok(None);
    };
    let allowed = match &view {
        Some(view) => {
            let root = view.manuscript.as_ref().map_or("", NodeId::as_str);
            limit.reach(&link_limit::places(&view.tree, root)).allows(id)
        }
        None => legacy_allows(state, book_id, id, limit).await?,
    };
    Ok(Some((part.chapter, allowed)))
}

/// Manuscript `which` as a beta link's limit is chosen and told on it, reading no text;
/// `None` when it is not a live manuscript of the book.
pub async fn outline(state: &AppState, book_id: &str, which: Which<'_>) -> Result<Option<Outline>, String> {
    let Some(read) = read_checked(state, book_id).await? else {
        if !legacy_is(book_id, which) {
            return Ok(None);
        }
        let chapters = legacy_parts(state, book_id, &mut OnUnreadable::refuse()).await?;
        return Ok(Some(Outline {
            places: legacy_places(&chapters),
            titles: chapters.into_iter().map(|p| (p.chapter.id, p.chapter.title)).collect(),
        }));
    };
    let Some(read) = read.select(which) else { return Ok(None) };
    let places = read.places();
    let titles = places.iter().map(|p| (p.id.clone(), read.view.title(&p.id).to_string())).collect();
    Ok(Some(Outline { places, titles }))
}

/// One section with its text, if `id` is a section of the manuscript `scope` names, with
/// the tree it was read from (`None` for a book with none). `Ok(None)` when `scope` names
/// a manuscript that is not live.
pub async fn part_and_view(
    state: &AppState,
    book_id: &str,
    scope: Scope<'_>,
    id: &str,
) -> Result<Option<(Option<Part>, Option<ManuscriptView>)>, String> {
    let Some(read) = read(state, book_id).await else {
        if let Scope::In(which) = scope
            && !legacy_is(book_id, which)
        {
            return Ok(None);
        }
        let part = crate::routes::chapters::get_chapter_inner(state, book_id, id).await?.map(legacy_part);
        return Ok(Some((part, None)));
    };
    let read = match scoped(read, scope, id) {
        Ok(read) => read,
        Err(true) => return Ok(None),
        Err(false) => return Ok(Some((None, None))),
    };
    let Some((index, section)) = read.view.section(id) else {
        return Ok(Some((None, Some(read.view))));
    };
    let git = match state.live_git() {
        Some(git) if read.view.is_primary() && is_own_chapter_body(&read.view, &section) => {
            git.get_chapter(book_id, id).await.ok()
        }
        _ => None,
    };
    let refuse = &mut OnUnreadable::refuse();
    let part = build_part(state, book_id, &read, index, &section, git, refuse)?;
    Ok(Some((Some(part), Some(read.view))))
}

/// The sections of manuscript `which` as plain chapters, in reading order (`sort_order` =
/// place in that manuscript), or with `None` every manuscript's, manuscript by manuscript in
/// the project's order. `Ok(None)` when `which` is not a live manuscript. A section whose
/// body cannot be read is left to `unreadable`.
pub async fn chapters(
    state: &AppState,
    book_id: &str,
    which: Option<Which<'_>>,
    unreadable: &mut OnUnreadable,
) -> Result<Option<Vec<Chapter>>, String> {
    let walks = match which {
        Some(which) => match manuscript_marking(state, book_id, which, unreadable).await? {
            Some(walk) => vec![walk],
            None => return Ok(None),
        },
        None => every_manuscript_marking(state, book_id, unreadable).await?,
    };
    Ok(Some(walks.into_iter().flat_map(|w| w.parts.into_iter().map(|p| p.chapter)).collect()))
}

/// Whether a section's body is the `chapter:{id}` document a chapter list would read.
fn is_own_chapter_body(view: &ManuscriptView, section: &Section) -> bool {
    view.body(section.id.as_str()) == Some(format!("chapter:{}", section.id).as_str())
}

#[allow(clippy::too_many_arguments)]
fn build_part(
    state: &AppState,
    book_id: &str,
    read: &Read,
    index: usize,
    section: &Section,
    git: Option<plotweb_git::ChapterData>,
    unreadable: &mut OnUnreadable,
) -> Result<Part, String> {
    let view = &read.view;
    let id = section.id.as_str();
    let title = view.title(id);
    let chapter = match view.body(id) {
        // A chapter's own body: exactly what the chapter list serves for it.
        Some(body) if is_own_chapter_body(view, section) => {
            crate::routes::canonical_chapter_from(state, book_id, index, id, title, git, body, unreadable)?
        }
        Some(body) => {
            let (content, word_count) = match crate::routes::read_canonical_body(state, book_id, body) {
                crate::routes::BodyRead::Content(c) => {
                    let n = plotweb_git::chapter::count_words(&c);
                    (c, n)
                }
                crate::routes::BodyRead::Absent => (String::new(), 0),
                crate::routes::BodyRead::Unreadable(e) => {
                    unreadable.met(id, e)?;
                    (String::new(), crate::routes::canonical_word_count(state, book_id, body).unwrap_or(0))
                }
            };
            let (created_at, updated_at) = crate::routes::canonical_times(state, book_id, body);
            Chapter {
                id: id.to_string(),
                book_id: book_id.to_string(),
                title: title.to_string(),
                content,
                sort_order: index as i64,
                word_count,
                created_at: created_at.unwrap_or_default(),
                updated_at: updated_at.unwrap_or_default(),
            }
        }
        None => Chapter {
            id: id.to_string(),
            book_id: book_id.to_string(),
            title: title.to_string(),
            content: String::new(),
            sort_order: index as i64,
            word_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        },
    };
    let flow = view.flow_section(section);
    let ancestors: Vec<String> = flow.ancestors.into_iter().map(|a| a.0).collect();
    Ok(Part {
        chapter,
        heading: section.heading,
        has_body: section.has_body,
        body: view.body(id).map(str::to_string),
        depth: section.depth,
        ancestors,
    })
}

fn legacy_walk(parts: Vec<Part>) -> Walk {
    Walk { places: legacy_places(&parts), parts, rules: PageRules::LEGACY, view: None, own: None }
}

fn legacy_places(parts: &[Part]) -> Vec<Place> {
    let place = |p: &Part| Place { id: p.chapter.id.clone(), depth: 1, shown: true, top: p.chapter.sort_order };
    parts.iter().map(place).collect()
}

/// Whether chapter `id` of a book with no tree is within `limit`.
async fn legacy_allows(state: &AppState, book_id: &str, id: &str, limit: &Limit) -> Result<bool, String> {
    if *limit == Limit::All {
        return Ok(true);
    }
    let parts = legacy_parts(state, book_id, &mut OnUnreadable::refuse()).await?;
    Ok(limit.reach(&legacy_places(&parts)).allows(id))
}

fn legacy_part(chapter: Chapter) -> Part {
    Part {
        body: Some(format!("chapter:{}", chapter.id)),
        chapter,
        heading: 1,
        depth: 1,
        has_body: true,
        ancestors: Vec::new(),
    }
}

/// A book with no tree to walk (not cut over): its git chapter list, each a chapter.
async fn legacy_parts(state: &AppState, book_id: &str, unreadable: &mut OnUnreadable) -> Result<Vec<Part>, String> {
    Ok(crate::routes::chapters::list_chapters_inner(state, book_id, unreadable)
        .await?
        .into_iter()
        .map(legacy_part)
        .collect())
}

/// The body documents the manuscript's included sections are made of, in reading
/// order, as `(node id, body document id)`: what the dashboard counts and dates.
pub fn body_docs(view: &ManuscriptView) -> Vec<(String, String)> {
    view.sections()
        .into_iter()
        .filter_map(|s| view.body(s.id.as_str()).map(|b| (s.id.0.clone(), b.to_string())))
        .collect()
}
