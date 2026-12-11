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
//! `chapter:{id}` body is read through the very same `routes::canonical_chapter`
//! (git fallback while git is live included), so every surface's output for such a
//! book is unchanged byte for byte. Other bodies (`node:` bodies, a body on a
//! container, a note moved into a manuscript) are read from the canonical store, owner
//! checked, like any body: the legacy readers could not see them at all.
//!
//! A book that is not cut over has no tree to walk: it is read through the legacy git
//! path as before, each chapter a level-1 section.

use plotweb_common::Chapter;
use plotweb_common::tree::Section;
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::ManuscriptView;

use crate::AppState;

/// A cut-over book's structure as today's routes see it, with the tree it came from.
pub struct Read {
    /// The legacy shape (the project's legacy view, or `book:` itself).
    pub structure: BookStructure,
    pub view: ManuscriptView,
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
    if project {
        return match crate::projects::load_blocking(crdt_dir, book_id)? {
            Some((project, _)) => {
                // One materialisation: the legacy shape is derived from the same tree.
                let view = ManuscriptView::of_project(&project);
                Ok(Some(Read { structure: view.legacy_view(), view }))
            }
            None => Err(format!("{}: no project document", crate::projects::doc_id(book_id))),
        };
    }
    let doc = format!("book:{book_id}");
    let Some(bytes) = crate::sync::canonical_snapshot(crdt_dir, &doc).map_err(|e| format!("{doc}: {e}"))?
    else {
        return Ok(None);
    };
    let structure =
        plotweb_crdt::materialize_book_structure(&bytes).map_err(|e| format!("{doc}: unreadable: {e}"))?;
    let view = book_view(book_id, &structure)?;
    Ok(Some(Read { structure, view }))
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
    /// What a beta reader's chapter limit (`max_chapter_index`) counts it as: the place,
    /// in the top-level chapter list the author sets that limit from (the legacy
    /// chapter list, excluded chapters included), of the top-level node it sits in.
    /// Equal to `chapter.sort_order` for a flat book. The manuscript root's own body
    /// counts as 0 (it comes before the first chapter); a section whose top-level node
    /// is not in that list is never within a limit (`i64::MAX`).
    pub limit: i64,
}

/// Every section of the book with its text, in reading order. A body that exists but
/// cannot be read fails the whole read (never a blank section), as the chapter list does.
pub async fn parts(state: &AppState, book_id: &str) -> Result<Vec<Part>, String> {
    let Some(read) = read(state, book_id).await else {
        return legacy_parts(state, book_id).await;
    };
    let git = match state.live_git() {
        Some(git) => git.list_chapters(book_id).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let mut out = Vec::new();
    for (index, section) in read.view.sections().into_iter().enumerate() {
        let git = git.iter().find(|c| c.id == section.id.as_str()).cloned();
        out.push(build_part(state, book_id, &read, index, &section, git)?);
    }
    Ok(out)
}

/// One section with its text, if `id` is a section of the book's manuscript.
pub async fn part(state: &AppState, book_id: &str, id: &str) -> Result<Option<Part>, String> {
    let Some(read) = read(state, book_id).await else {
        return Ok(crate::routes::chapters::get_chapter_inner(state, book_id, id)
            .await?
            .map(legacy_part));
    };
    let Some((index, section)) = read.view.section(id) else {
        return Ok(None);
    };
    let git = match state.live_git() {
        Some(git) if is_own_chapter_body(&read.view, &section) => git.get_chapter(book_id, id).await.ok(),
        _ => None,
    };
    build_part(state, book_id, &read, index, &section, git).map(Some)
}

/// The sections of the book as plain chapters, in reading order (`sort_order` = place).
pub async fn chapters(state: &AppState, book_id: &str) -> Result<Vec<Chapter>, String> {
    Ok(parts(state, book_id).await?.into_iter().map(|p| p.chapter).collect())
}

/// Whether a section's body is the `chapter:{id}` document a chapter list would read.
fn is_own_chapter_body(view: &ManuscriptView, section: &Section) -> bool {
    view.body(section.id.as_str()) == Some(format!("chapter:{}", section.id).as_str())
}

fn build_part(
    state: &AppState,
    book_id: &str,
    read: &Read,
    index: usize,
    section: &Section,
    git: Option<plotweb_git::ChapterData>,
) -> Result<Part, String> {
    let view = &read.view;
    let id = section.id.as_str();
    let title = view.title(id);
    let chapter = match view.body(id) {
        // A chapter's own body: exactly what the chapter list serves for it.
        Some(_) if is_own_chapter_body(view, section) => {
            crate::routes::canonical_chapter(state, book_id, index, id, title, git)?
        }
        Some(body) => {
            let (content, word_count) = match crate::routes::read_canonical_body(state, book_id, body) {
                crate::routes::BodyRead::Content(c) => {
                    let n = plotweb_git::chapter::count_words(&c);
                    (c, n)
                }
                crate::routes::BodyRead::Absent => (String::new(), 0),
                crate::routes::BodyRead::Unreadable(e) => return Err(e),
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
    let ancestors: Vec<String> = view
        .tree
        .ancestry(id)
        .into_iter()
        .filter(|a| view.manuscript.as_ref() != Some(a))
        .map(|a| a.0)
        .collect();
    let limit = if section.depth == 0 {
        0
    } else {
        let top = ancestors.last().map(String::as_str).unwrap_or(id);
        read.structure
            .chapters
            .iter()
            .position(|(c, _)| c == top)
            .map_or(i64::MAX, |i| i as i64)
    };
    Ok(Part {
        chapter,
        heading: section.heading,
        has_body: section.has_body,
        body: view.body(id).map(str::to_string),
        depth: section.depth,
        ancestors,
        limit,
    })
}

fn legacy_part(chapter: Chapter) -> Part {
    Part {
        limit: chapter.sort_order,
        body: Some(format!("chapter:{}", chapter.id)),
        chapter,
        heading: 1,
        depth: 1,
        has_body: true,
        ancestors: Vec::new(),
    }
}

/// A book with no tree to walk (not cut over): its git chapter list, each a chapter.
async fn legacy_parts(state: &AppState, book_id: &str) -> Result<Vec<Part>, String> {
    Ok(crate::routes::chapters::list_chapters_inner(state, book_id)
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
