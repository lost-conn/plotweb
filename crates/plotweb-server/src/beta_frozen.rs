//! What a beta reader sees (phase F, slice F4).
//!
//! A beta link is either **live** — it shows the book as it is now — or **pinned** —
//! it shows the book as it was when the author pinned it, so a reader halfway through
//! a draft is not shifted under their feet by edits.
//!
//! Before F4 both came from git: live links from the working tree (up to thirty
//! seconds behind a book someone is writing in), pinned links from the commit hash in
//! `BetaLink.pinned_commit`. Git is going away (F6), so:
//!
//! - **Live** links read the canonical store through the manuscript walk every reading
//!   surface shares (`crate::manuscript`, phase P, P5): the included sections in tree
//!   order, which for a flat book are exactly its chapters (`list_chapters_inner`).
//! - **Pinned** links read a **frozen copy**: the whole reader-facing book (title,
//!   description, typography, cover, every chapter's title, position and body) written
//!   once, when the pin is made, under `_frozen/beta/{link_id}` in the canonical store.
//!   It is a rendered copy, not a CRDT document, because nothing ever edits it.
//! - Links pinned before F4 hold a git commit and no frozen copy. [`run_boot`]
//!   converts each one from git once (idempotent, logged), keeping the commit hash in
//!   `pinned_commit` for reference; until it has, reads fall back to git at the commit.
//!
//! A new pin's `pinned_commit` is the SHA-256 of its frozen copy (40 hex characters,
//! the width of a commit hash), so the author's "Pinned: abc1234" badge keeps working
//! and still identifies the version.

use std::collections::BTreeMap;

use plotweb_common::link_limit::{Limit, Place, Reach};
use plotweb_common::text_preset::{self, Looks};
use plotweb_common::tree::{self, FlowSection, PageKind, TextEdges};
use plotweb_common::{
    Chapter, FontSettings, ReaderPage, ReaderPageContent, ReaderPageSection,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::beta_limits::Outline;
use crate::manuscript::{PageRead, PageRules, Part, Scope, Which};
use crate::routes::export::Printed;

/// The format version written into every frozen copy.
const FROZEN_VERSION: u32 = 1;

/// Everything a beta reader is shown of a book.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderBook {
    #[serde(default)]
    pub version: u32,
    /// When the copy was frozen; empty for a live read.
    #[serde(default)]
    pub frozen_at: String,
    /// `"canonical"`, or `"git:<commit>"` for a copy converted from a pre-F4 pin.
    #[serde(default)]
    pub source: String,
    pub title: String,
    pub description: String,
    pub font_settings: Option<FontSettings>,
    pub cover_image: Option<String>,
    /// In reading order; `sort_order` is each chapter's position.
    pub chapters: Vec<Chapter>,
    /// Which item of the top level a section is in, excluded items counted, where that is
    /// not its `sort_order` (phase P, P5: a section of a nested manuscript or one after an
    /// excluded chapter). Empty for a flat book and for every copy frozen before P5 (all
    /// flat). All a server from before `places` holds a limit by.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limits: BTreeMap<String, i64>,
    /// Every node of the manuscript as a limit reads it, where the rest does not say it
    /// already ([`ReaderBook::told_places`]): one with excluded nodes, or nested with no
    /// `structure`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// What its pages are composed from: the manuscript's page settings and where each
    /// section sits. `None` when every section is a page of its own: a flat book, and
    /// every copy frozen before there were pages, which stays as its reader knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<ReaderStructure>,
    /// With no `structure`: the level a download prints a section's heading at, where
    /// that is not 1 (0: none, the manuscript root's own text). Not in copies frozen
    /// before there were downloads.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headings: BTreeMap<String, usize>,
    /// How the text of each preset its chapters use looks, as the project had it then
    /// ([`plotweb_common::text_preset`]). Not in copies frozen before there were presets,
    /// whose texts name none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: Looks,
}

/// See [`ReaderBook::structure`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderStructure {
    pub page_level: usize,
    pub show_titles: bool,
    /// By section id.
    pub sections: BTreeMap<String, SectionPlace>,
}

/// Where a section sits, as [`tree::compose`] needs it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SectionPlace {
    pub heading: usize,
    /// Nearest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestors: Vec<String>,
}

impl ReaderStructure {
    /// `None` when the parts compose to a page each ([`tree::is_plain`]).
    fn of(parts: &[Part], rules: PageRules) -> Option<ReaderStructure> {
        let flows: Vec<FlowSection> = parts.iter().map(Part::flow).collect();
        if tree::is_plain(&tree::compose(&flows, rules.page_level)) {
            return None;
        }
        Some(ReaderStructure {
            page_level: rules.page_level,
            show_titles: rules.show_titles,
            sections: parts
                .iter()
                .map(|p| {
                    let place = SectionPlace { heading: p.heading, ancestors: p.ancestors.clone() };
                    (p.chapter.id.clone(), place)
                })
                .collect(),
        })
    }
}

/// One page's text, from its sections `(level, section)` in order.
fn page_content(
    kind: PageKind,
    sections: Vec<(usize, Chapter)>,
    page_level: usize,
    show_titles: bool,
) -> ReaderPageContent {
    let openings = tree::openings(
        sections.iter().map(|(_, c)| (c.title.as_str(), TextEdges::of(&c.content))),
        show_titles,
    );
    let (id, title) = sections
        .first()
        .map(|(_, c)| (c.id.clone(), c.title.clone()))
        .unwrap_or_default();
    ReaderPageContent {
        id,
        title,
        kind,
        sections: sections
            .into_iter()
            .zip(openings)
            .map(|((heading, c), opening)| ReaderPageSection {
                id: c.id,
                opening,
                title: (opening == tree::Opening::Title).then_some(c.title),
                level: heading.saturating_sub(page_level),
                content: c.content,
            })
            .collect(),
        places: Default::default(),
    }
}

impl ReaderBook {
    /// The pages a reader held to `limit` turns through, each with the
    /// chapters on it. Composed from the sections that reader may open and nothing
    /// else, so nothing about the others can reach them.
    fn compose(&self, limit: &Limit) -> Vec<(tree::Page, Vec<&Chapter>)> {
        let shown = self.accessible(limit);
        let flows: Vec<FlowSection> = shown.iter().map(|c| self.flow(c)).collect();
        tree::compose(&flows, self.page_level())
            .into_iter()
            .map(|page| {
                let chapters = shown[page.sections.clone()].to_vec();
                (page, chapters)
            })
            .collect()
    }

    /// A section as the page composition takes it.
    fn flow(&self, chapter: &Chapter) -> FlowSection {
        let place = self.structure.as_ref().and_then(|s| s.sections.get(&chapter.id));
        FlowSection {
            id: chapter.id.as_str().into(),
            ancestors: place
                .map(|p| p.ancestors.iter().map(|a| a.as_str().into()).collect())
                .unwrap_or_default(),
            heading: place.map_or(1, |p| p.heading),
        }
    }

    /// What a download by a reader held to `limit` holds: the sections
    /// that reader may open, as an export prints them, and the rules of their pages.
    pub fn printed(&self, limit: &Limit) -> (Vec<Printed>, PageRules) {
        let sections = self
            .accessible(limit)
            .into_iter()
            .map(|c| {
                let flow = self.flow(c);
                Printed {
                    title: c.title.clone(),
                    content: Some(c.content.clone()),
                    level: self.headings.get(&c.id).copied().unwrap_or(flow.heading),
                    flow,
                }
            })
            .collect();
        let show_titles = self.structure.as_ref().is_some_and(|s| s.show_titles);
        (sections, PageRules { page_level: self.page_level(), show_titles })
    }

    /// The presets of the text a reader held to `limit` may open.
    pub fn presets(&self, limit: &Limit) -> Looks {
        text_preset::used(&self.presets, self.accessible(limit).into_iter().map(|c| c.content.as_str()))
    }

    fn page_level(&self) -> usize {
        self.structure.as_ref().map_or(1, |s| s.page_level)
    }

    /// The contents a reader held to `limit` is given.
    pub fn pages(&self, limit: &Limit) -> Vec<ReaderPage> {
        self.compose(limit)
            .into_iter()
            .map(|(page, chapters)| ReaderPage {
                id: chapters[0].id.clone(),
                title: chapters[0].title.clone(),
                kind: page.kind,
                depth: page.depth,
                sections: chapters.iter().map(|c| c.id.clone()).collect(),
            })
            .collect()
    }

    /// The page section `id` is on, for a reader held to `limit`.
    fn page(&self, id: &str, limit: &Limit) -> ReaderPageRead {
        if !self.chapters.iter().any(|c| c.id == id) {
            return ReaderPageRead::Unknown;
        }
        let found = self
            .compose(limit)
            .into_iter()
            .find(|(_, chapters)| chapters.iter().any(|c| c.id == id));
        let Some((page, chapters)) = found else {
            return ReaderPageRead::Closed;
        };
        let heading = |id: &str| {
            self.structure.as_ref().and_then(|s| s.sections.get(id)).map_or(1, |p| p.heading)
        };
        ReaderPageRead::Page(page_content(
            page.kind,
            chapters.into_iter().map(|c| (heading(&c.id), c.clone())).collect(),
            self.page_level(),
            self.structure.as_ref().is_some_and(|s| s.show_titles),
        ))
    }

    /// Its places as its chapters, `limits` and `structure` tell them.
    fn told_places(&self) -> Vec<Place> {
        let place = |c: &Chapter| {
            let nested = self.structure.as_ref().and_then(|s| s.sections.get(&c.id));
            Place {
                id: c.id.clone(),
                depth: nested.map_or(1, |p| if p.heading == 0 { 0 } else { 1 + p.ancestors.len() }),
                shown: true,
                top: self.limits.get(&c.id).copied().unwrap_or(c.sort_order),
            }
        };
        let mut chapters: Vec<&Chapter> = self.chapters.iter().collect();
        chapters.sort_by_key(|c| c.sort_order);
        chapters.into_iter().map(place).collect()
    }

    fn reach(&self, limit: &Limit) -> Reach {
        if self.places.is_empty() { limit.reach(&self.told_places()) } else { limit.reach(&self.places) }
    }

    /// It as a limit is chosen and told on it.
    pub fn outline(&self) -> Outline {
        Outline {
            places: if self.places.is_empty() { self.told_places() } else { self.places.clone() },
            titles: self.chapters.iter().map(|c| (c.id.clone(), c.title.clone())).collect(),
        }
    }

    /// The chapters a reader held to `limit` may open, in order. Everything a reader is
    /// shown of a book goes by this, or by [`Reach::allows`] where one section is read.
    pub fn accessible(&self, limit: &Limit) -> Vec<&Chapter> {
        let reach = self.reach(limit);
        let mut chapters: Vec<&Chapter> = self.chapters.iter().filter(|c| reach.allows(&c.id)).collect();
        chapters.sort_by_key(|c| c.sort_order);
        chapters
    }
}

/// What [`reader_page`] found.
pub enum ReaderPageRead {
    Page(ReaderPageContent),
    /// Not a section of the book (of the manuscript read).
    Unknown,
    /// A section beyond the reader's limit.
    Closed,
    /// The manuscript asked for is not a live manuscript of the book.
    NoManuscript,
}

/// The manuscript a beta link reads (P9a, §2.5), as [`link_root`] resolved it.
pub fn link_manuscript(manuscript_id: &str) -> Which<'_> {
    Which::param(Some(manuscript_id))
}

/// What a beta link reads (P9a, §2.5, Q9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkRoot {
    /// The root of the manuscript it reads.
    Reads(String),
    /// A live link whose manuscript is not a live manuscript of the book (in the trash,
    /// say): it answers like a deactivated link until the manuscript is restored.
    Paused,
}

/// The manuscript a beta link reads: the one it was made for, or, for a link with
/// none (every link made before P9a), the project's **stored** primary
/// (`meta.primary`; a book with no project: its own id), **never** the first live
/// manuscript the author's surfaces fall back to once the primary is trashed. So a link
/// never moves to another manuscript by itself: a live link whose manuscript is not
/// live is [`LinkRoot::Paused`]. A pinned link reads its frozen copy and is never
/// paused (its root still names the manuscript it was made for).
///
/// Fails closed: when the book's tree cannot be read (logged), only the book's own id
/// is let through (a book with no tree has no other manuscript), and its reads report
/// the error. Asked on every beta request (images and socket keepalives too), so it
/// reads only the project's stored primary and live manuscripts, once per write of the
/// project ([`book_manuscripts`]).
pub async fn link_root(state: &AppState, book_id: &str, field: &str, pinned: bool) -> LinkRoot {
    let field = field.trim();
    let Some(known) = book_manuscripts(state, book_id).await else {
        let root = if field.is_empty() { book_id } else { field };
        return if pinned || root == book_id { LinkRoot::Reads(root.to_string()) } else { LinkRoot::Paused };
    };
    let root = match field {
        "" => known.stored_primary.clone().unwrap_or_else(|| book_id.to_string()),
        named => named.to_string(),
    };
    if pinned || known.live.iter().any(|m| *m == root) {
        LinkRoot::Reads(root)
    } else {
        LinkRoot::Paused
    }
}

/// What a link check needs of a project ([`link_root`]), and which manuscripts have a
/// history (P9b, `routes::history`).
#[derive(Debug, Clone)]
pub(crate) struct Manuscripts {
    /// `meta.primary` as stored, live or not.
    pub stored_primary: Option<String>,
    /// Its live manuscripts' roots, in the project's order.
    pub live: Vec<String>,
    /// The roots of its manuscripts in the trash.
    pub trashed: Vec<String>,
}

impl Manuscripts {
    /// The manuscript a caller naming none reads ([`plotweb_crdt::project::primary_manuscript`]):
    /// the stored primary while it is live, else the first live one.
    pub fn primary(&self) -> Option<&str> {
        match &self.stored_primary {
            Some(p) if self.live.contains(p) => Some(p),
            _ => self.live.first().map(String::as_str),
        }
    }
}

/// The last [`Manuscripts`] read per project, with the project's write count then
/// ([`crate::sync::project_writes`]): a project that has not moved is not read again.
static MANUSCRIPTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (u64, Manuscripts)>>> =
    std::sync::LazyLock::new(Default::default);

/// A project-backed book's [`Manuscripts`]; `None` for a book with no project (served
/// from `book:`, not cut over: one manuscript, its own id) and, logged, for one whose
/// project cannot be read (fails closed in [`link_root`]).
pub(crate) async fn book_manuscripts(state: &AppState, book_id: &str) -> Option<Manuscripts> {
    match book_manuscripts_checked(state, book_id).await {
        Ok(known) => known,
        Err(e) => {
            eprintln!("[beta] book {book_id}: {e}");
            None
        }
    }
}

/// [`book_manuscripts`], telling a book with no project (`Ok(None)`) from one whose
/// project cannot be read (`Err`): for a caller that must not read "unreadable" as
/// "absent" (the history routes answer 500).
pub(crate) async fn book_manuscripts_checked(state: &AppState, book_id: &str) -> Result<Option<Manuscripts>, String> {
    if !state.cutover.is_cut_over(book_id) {
        return Ok(None);
    }
    match crate::projects::ensure(state, book_id).await {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(e) => return Err(format!("which document is live: {e}")),
    }
    let doc = crate::projects::doc_id(book_id);
    // Counted before reading: a write landing meanwhile only makes the next ask read again.
    let writes = crate::sync::project_writes(&doc);
    if let Some((at, known)) = MANUSCRIPTS.lock().ok().and_then(|m| m.get(&doc).cloned())
        && at == writes
    {
        return Ok(Some(known));
    }
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let read = tokio::task::spawn_blocking(move || crate::projects::load_blocking(&crdt_dir, &book)).await;
    let project = match read {
        Ok(Ok(Some((project, _)))) => project,
        Ok(Ok(None)) => return Ok(None),
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(format!("read worker failed: {e}")),
    };
    let tree = project.tree();
    let known = Manuscripts {
        stored_primary: project.meta().primary.map(|p| p.0),
        live: tree
            .manuscripts()
            .iter()
            .filter(|m| tree.is_live(m.as_str()))
            .map(|m| m.0.clone())
            .collect(),
        trashed: tree
            .trash()
            .iter()
            .filter(|m| tree.record(m.as_str()).is_some_and(|r| r.kind == plotweb_common::tree::Kind::Manuscript))
            .map(|m| m.0.clone())
            .collect(),
    };
    if let Ok(mut m) = MANUSCRIPTS.lock() {
        m.insert(doc, (writes, known.clone()));
    }
    Ok(Some(known))
}

/// The manuscript a link made now with none named reads: the one the author's own
/// surfaces show (the primary, or the fallback once it is trashed; a book with no tree:
/// its own id). Stored on the link, so it never moves (§2.5). `None` when the book has
/// no live manuscript.
pub async fn default_root(state: &AppState, book_id: &str) -> Option<String> {
    match crate::manuscript::read(state, book_id).await {
        Some(read) => read.view.primary.map(|p| p.0),
        None => Some(book_id.to_string()),
    }
}

/// Whether `root` is the book's stored primary manuscript, the only one a git version
/// (F4's pre-checkpoint pins) can hold.
pub async fn is_stored_primary(state: &AppState, book_id: &str, root: &str) -> bool {
    match crate::manuscript::read(state, book_id).await {
        Some(read) => read.stored_primary.as_ref().map_or(book_id, |p| p.as_str()) == root,
        None => root == book_id,
    }
}

/// Whether `manuscript_id` is not a live manuscript of the book.
pub async fn manuscript_gone(state: &AppState, book_id: &str, manuscript_id: &str) -> bool {
    match crate::manuscript::read(state, book_id).await {
        Some(read) => read.select(Which::Named(manuscript_id)).is_none(),
        None => manuscript_id != book_id,
    }
}

fn frozen_key(link_id: &str) -> String {
    format!("_frozen/beta/{link_id}")
}

/// Manuscript `which` of the book as it is now, for a live link or a new pin:
/// `Ok(None)` when there is no such book or manuscript, `Err` when a chapter cannot be
/// read. Any manuscript but the primary is shown under its own title and typography,
/// with the project's description and cover (§2.3).
pub async fn live_book(state: &AppState, book_id: &str, which: Which<'_>) -> Result<Option<ReaderBook>, String> {
    // A chapter that cannot be read fails the view (and refuses a pin) rather than
    // showing the reader, or freezing, a blank chapter (phase F, F6).
    let Some(walk) = crate::manuscript::manuscript(state, book_id, which).await? else {
        return Ok(None);
    };
    let (parts, rules, own) = (walk.parts, walk.rules, walk.own);
    let structure = ReaderStructure::of(&parts, rules);
    let tops: BTreeMap<&str, i64> = walk.places.iter().map(|p| (p.id.as_str(), p.top)).collect();
    let limits = parts
        .iter()
        .filter_map(|p| Some((p.chapter.id.clone(), *tops.get(p.chapter.id.as_str())?, p.chapter.sort_order)))
        .filter(|(_, top, order)| top != order)
        .map(|(id, top, _)| (id, top))
        .collect();
    let headings = match structure {
        Some(_) => BTreeMap::new(),
        None => parts.iter().filter(|p| p.heading != 1).map(|p| (p.chapter.id.clone(), p.heading)).collect(),
    };
    let presets = match &walk.view {
        Some(view) => text_preset::used(&view.presets, parts.iter().map(|p| p.chapter.content.as_str())),
        None => Looks::new(),
    };
    let chapters = parts.into_iter().map(|p| p.chapter).collect();
    let mut book = live_book_with(state, book_id, chapters, limits, structure).await;
    if let Some(book) = book.as_mut() {
        if book.told_places() != walk.places {
            book.places = walk.places;
        }
        book.headings = headings;
        book.presets = presets;
    }
    if let (Some(book), Some((title, fonts))) = (book.as_mut(), own) {
        book.title = title;
        book.font_settings = serde_json::from_str(&fonts).ok();
    }
    Ok(book)
}

async fn live_book_with(
    state: &AppState,
    book_id: &str,
    chapters: Vec<Chapter>,
    limits: BTreeMap<String, i64>,
    structure: Option<ReaderStructure>,
) -> Option<ReaderBook> {
    let (title, description, font_settings, cover_image) =
        match crate::routes::cutover_structure(state, book_id).await {
            Some(s) => {
                let fonts = match serde_json::from_str(&s.font_settings_json) {
                    Ok(f) => Some(f),
                    Err(_) => match state.live_git() {
                        Some(git) => git.get_book(book_id).await.ok().and_then(|b| b.font_settings),
                        None => None,
                    },
                };
                (s.title, s.description, fonts, s.cover_ref)
            }
            None => {
                let b = state.live_git()?.get_book(book_id).await.ok()?;
                (b.title, b.description, b.font_settings, b.cover_image)
            }
        };
    Some(ReaderBook {
        version: FROZEN_VERSION,
        frozen_at: String::new(),
        source: "canonical".to_string(),
        title,
        description,
        font_settings,
        cover_image,
        chapters,
        limits,
        places: Vec::new(),
        structure,
        headings: BTreeMap::new(),
        presets: Looks::new(),
    })
}

/// The book as git recorded it at `commit` — the conversion source for a pre-F4 pin.
pub async fn book_at_commit(state: &AppState, book_id: &str, commit: &str) -> Option<ReaderBook> {
    let book = state.books.get_book_at_commit(book_id, commit).await.ok()?;
    let chapters = state
        .books
        .list_chapters_at_commit(book_id, commit)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| Chapter {
            id: c.id,
            book_id: book_id.to_string(),
            title: c.title,
            content: c.content,
            sort_order: c.sort_order,
            word_count: c.word_count,
            created_at: c.created_at,
            updated_at: c.updated_at,
        })
        .collect();
    Some(ReaderBook {
        version: FROZEN_VERSION,
        frozen_at: String::new(),
        source: format!("git:{commit}"),
        title: book.title,
        description: book.description,
        font_settings: book.font_settings,
        cover_image: book.cover_image,
        chapters,
        limits: BTreeMap::new(),
        places: Vec::new(),
        structure: None,
        headings: BTreeMap::new(),
        presets: Looks::new(),
    })
}

/// A link's frozen copy, if it has one.
pub async fn read_frozen(state: &AppState, link_id: &str) -> Option<ReaderBook> {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    let bytes = tokio::task::spawn_blocking(move || crate::sync::store_get(&crdt_dir, &key))
        .await
        .ok()?
        .inspect_err(|e| eprintln!("[beta] {link_id}: frozen copy unreadable: {e}"))
        .ok()??;
    serde_json::from_slice(&bytes)
        .inspect_err(|e| eprintln!("[beta] {link_id}: frozen copy undecodable: {e}"))
        .ok()
}

/// Held over every change to an existing link's row or frozen copy, so two of them
/// never interleave (a pin crossing an unpin would leave a pinned link with no copy).
pub(crate) static LINK_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A copy rendered and not yet stored, with the value it gives `pinned_commit`.
pub(crate) struct Frozen {
    bytes: Vec<u8>,
    pub marker: String,
    /// What a link pinned to it can stop at.
    pub outline: Outline,
}

/// Render `book` as a frozen copy. Its marker is the copy's SHA-256 (40 hex characters),
/// or, when `keep_commit` is given (a copy converted from a git pin), that commit, so
/// the badge the author knows stays put.
fn freeze(mut book: ReaderBook, keep_commit: Option<&str>) -> Result<Frozen, String> {
    book.version = FROZEN_VERSION;
    book.frozen_at = crate::sync::now_stamp();
    let bytes = serde_json::to_vec(&book).map_err(|e| format!("encode: {e}"))?;
    let marker = match keep_commit {
        Some(commit) => commit.to_string(),
        None => hex::encode(Sha256::digest(&bytes))[..40].to_string(),
    };
    Ok(Frozen { bytes, marker, outline: book.outline() })
}

/// Store a rendered copy as `link_id`'s. The write is atomic: when it fails, any copy
/// already there is still there, whole.
pub(crate) async fn store_frozen(state: &AppState, link_id: &str, frozen: Frozen) -> Result<(), String> {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    tokio::task::spawn_blocking(move || crate::sync::store_put(&crdt_dir, &key, &frozen.bytes))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| e.to_string())
}

/// Whether `link_id` has a frozen copy stored, readable or not. `Err` when the store
/// cannot say.
pub(crate) async fn has_frozen(state: &AppState, link_id: &str) -> Result<bool, String> {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    tokio::task::spawn_blocking(move || crate::sync::store_get(&crdt_dir, &key))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map(|found| found.is_some())
        .map_err(|e| e.to_string())
}

/// Freeze `book` as `link_id`'s pinned copy and return the value for `pinned_commit`
/// (see [`freeze`]).
pub async fn write_frozen(
    state: &AppState,
    link_id: &str,
    book: ReaderBook,
    keep_commit: Option<&str>,
) -> Result<String, String> {
    let frozen = freeze(book, keep_commit)?;
    let marker = frozen.marker.clone();
    store_frozen(state, link_id, frozen).await?;
    Ok(marker)
}

/// Drop a link's frozen copy, if it has one.
pub(crate) async fn drop_frozen(state: &AppState, link_id: &str) -> Result<(), String> {
    let crdt_dir = state.crdt_dir.clone();
    let key = frozen_key(link_id);
    tokio::task::spawn_blocking(move || crate::sync::store_delete(&crdt_dir, &key))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map_err(|e| e.to_string())
}

/// [`drop_frozen`] for a link that no longer reads it (unpinned, or never made).
/// Best-effort: a leftover copy is only unreachable bytes.
pub async fn delete_frozen(state: &AppState, link_id: &str) {
    if let Err(e) = drop_frozen(state, link_id).await {
        eprintln!("[beta] {link_id}: could not drop the frozen copy: {e}");
    }
}

/// The copy a pin of `spec` would store, without storing it: `"HEAD"` is manuscript
/// `which` of the book as it is now, anything else a git commit (the pre-F4 API, still
/// accepted while git exists).
pub(crate) async fn prepare_pin(
    state: &AppState,
    book_id: &str,
    which: Which<'_>,
    spec: &str,
) -> Result<Frozen, String> {
    if spec.eq_ignore_ascii_case("HEAD") {
        let book = live_book(state, book_id, which)
            .await?
            .ok_or_else(|| "the book could not be read".to_string())?;
        freeze(book, None)
    } else {
        let book = book_at_commit(state, book_id, spec)
            .await
            .ok_or_else(|| format!("commit {spec} could not be read"))?;
        freeze(book, Some(spec))
    }
}

/// What the reader behind a link is shown: the frozen copy for a pinned link (git at
/// the pinned commit until [`run_boot`] has converted it), the live book otherwise.
pub async fn reader_book(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    pinned: Option<&str>,
    which: Which<'_>,
) -> Result<Option<ReaderBook>, String> {
    match pinned.filter(|p| !p.is_empty()) {
        None => live_book(state, book_id, which).await,
        Some(commit) => Ok(match read_frozen(state, link_id).await {
            Some(book) => Some(book),
            None => book_at_commit(state, book_id, commit).await,
        }),
    }
}

/// What `link` reads as its limit is chosen and told on it: its frozen copy while it is
/// pinned, else its manuscript as it is now. `None` when there is none to tell it on (a
/// live link whose manuscript is in the trash).
pub async fn link_outline(state: &AppState, link: &crate::rhype::RhypeObject) -> Result<Option<Outline>, String> {
    let book_id = link.str("book_id").unwrap_or_default();
    let pinned = link.str("pinned_commit").filter(|p| !p.is_empty());
    if let Some(commit) = pinned {
        let copy = match read_frozen(state, link.str("uuid").unwrap_or_default()).await {
            Some(book) => Some(book),
            None => book_at_commit(state, book_id, commit).await,
        };
        return Ok(copy.map(|book| book.outline()));
    }
    live_outline(state, book_id, link.str("manuscript_id").unwrap_or_default()).await
}

/// The outline a live link with `manuscript_id` stored reads.
pub async fn live_outline(state: &AppState, book_id: &str, manuscript_id: &str) -> Result<Option<Outline>, String> {
    match link_root(state, book_id, manuscript_id, false).await {
        LinkRoot::Reads(root) => crate::manuscript::outline(state, book_id, link_manuscript(&root)).await,
        LinkRoot::Paused => Ok(None),
    }
}

/// One chapter as the reader behind a link sees it, without reading every body for a
/// live link, and whether it is within `limit`.
pub async fn reader_chapter(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    pinned: Option<&str>,
    which: Which<'_>,
    limit: &Limit,
    chapter_id: &str,
) -> Result<Option<(Chapter, bool)>, String> {
    if pinned.is_none_or(|p| p.is_empty()) {
        // Its place (`sort_order`) is its place in the manuscript's reading order, as
        // in the live book. Only a section of the link's own manuscript is found (§2.5).
        return crate::manuscript::chapter_within(state, book_id, which, chapter_id, limit).await;
    }
    Ok(reader_book(state, book_id, link_id, pinned, which).await?.and_then(|b| {
        let allowed = b.reach(limit).allows(chapter_id);
        b.chapters.into_iter().find(|c| c.id == chapter_id).map(|c| (c, allowed))
    }))
}

/// The page section `section_id` is on as the reader behind a link sees it, without
/// reading any other page's text for a live link.
pub async fn reader_page(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    pinned: Option<&str>,
    which: Which<'_>,
    limit: &Limit,
    section_id: &str,
) -> Result<ReaderPageRead, String> {
    if pinned.is_some_and(|p| !p.is_empty()) {
        return Ok(match reader_book(state, book_id, link_id, pinned, which).await? {
            Some(book) => book.page(section_id, limit),
            None => ReaderPageRead::Unknown,
        });
    }
    live_page(state, book_id, Scope::In(which), limit, section_id).await
}

/// [`reader_page`] of the book as it is now: a live link's (its manuscript), and the
/// author's preview (the one asked for, or whichever holds the section).
pub async fn live_page(
    state: &AppState,
    book_id: &str,
    scope: Scope<'_>,
    limit: &Limit,
    section_id: &str,
) -> Result<ReaderPageRead, String> {
    Ok(match crate::manuscript::page(state, book_id, scope, section_id, limit).await? {
        PageRead::Unknown => ReaderPageRead::Unknown,
        PageRead::Closed => ReaderPageRead::Closed,
        PageRead::NoManuscript => ReaderPageRead::NoManuscript,
        PageRead::Page(found) => ReaderPageRead::Page(page_content(
            found.kind,
            found.parts.into_iter().map(|p| (p.heading, p.chapter)).collect(),
            found.rules.page_level,
            found.rules.show_titles,
        )),
    })
}

/// Counts from one conversion pass, for the boot log and tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConvertSummary {
    pub pinned: usize,
    pub converted: usize,
    pub already: usize,
    pub failed: usize,
}

/// Give every link pinned to a git commit a frozen copy of that commit. Links that
/// already have one are left alone, so this is safe to run on every boot.
pub async fn convert_git_pins(state: &AppState) -> ConvertSummary {
    let mut summary = ConvertSummary::default();
    let rows = state.rhype.find("BetaLink").await.unwrap_or_default();
    for row in rows {
        let Some(commit) = row.string("pinned_commit").filter(|c| !c.is_empty()) else {
            continue;
        };
        summary.pinned += 1;
        let link_id = row.string("uuid").unwrap_or_default();
        let book_id = row.string("book_id").unwrap_or_default();
        // The author can be at this link while the server converts.
        let _writes = LINK_WRITES.lock().await;
        let now = state
            .rhype
            .find_one(format!("BetaLink.filter(.uuid == {}).limit(1)", crate::rhype::quote(&link_id)))
            .await;
        if let Ok(now) = now
            && now.and_then(|r| r.string("pinned_commit")).as_deref() != Some(commit.as_str())
        {
            continue;
        }
        if read_frozen(state, &link_id).await.is_some() {
            summary.already += 1;
            continue;
        }
        let converted = match book_at_commit(state, &book_id, &commit).await {
            Some(book) => write_frozen(state, &link_id, book, Some(&commit)).await,
            None => Err(format!("commit {commit} could not be read")),
        };
        match converted {
            Ok(_) => {
                summary.converted += 1;
                println!("[beta] link {link_id}: froze pinned commit {commit}");
            }
            Err(e) => {
                summary.failed += 1;
                eprintln!("[beta] link {link_id} (book {book_id}): could not freeze its pin: {e}");
            }
        }
    }
    summary
}

/// The boot hook, in the background: finish the link deletions an earlier run began, then
/// convert pre-F4 pins and log the result.
pub async fn run_boot(state: AppState) {
    crate::beta_delete::finish(&state).await;
    let s = convert_git_pins(&state).await;
    println!(
        "[beta] {} pinned link(s): {} frozen now, {} already frozen, {} failed",
        s.pinned, s.converted, s.already, s.failed
    );
}
