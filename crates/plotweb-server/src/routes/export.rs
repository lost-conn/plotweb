use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use plotweb_common::text_preset::{self, Looks};
use plotweb_common::tree::{self, FlowSection, Opening, TextEdges};
use plotweb_export::{ExportChapter, ExportFormat, ExportInput, export};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::auth::AuthSession;
use crate::beta_frozen;
use crate::manuscript::{PageRules, Part};
use crate::routes::beta::{manuscript_of, open_link};
use crate::routes::verify_book_ownership;

#[derive(Deserialize)]
pub struct ExportParams {
    /// One of: `md`, `docx`, `epub`, `pdf`. Defaults to `md` when absent.
    #[serde(default)]
    format: Option<String>,
    /// Comma-separated chapter ids to include. Absent/empty = whole book.
    #[serde(default)]
    chapters: Option<String>,
    /// The manuscript to export (phase P, P9a). Absent/empty = the primary; one that is
    /// not a live manuscript of the book is 404, never the primary.
    #[serde(default)]
    manuscript: Option<String>,
}

/// GET /api/books/{book_id}/export?format=md&chapters=id1,id2&manuscript=id
///
/// Builds the manuscript in the requested format and returns it as a file
/// download: the manuscript's included sections in reading order (`crate::manuscript`),
/// composed into the pages its beta readers turn through (`plotweb_common::tree::compose`):
/// a page opens with a heading at its role's level, and what flows in it with a scene
/// break or its title, as the author set.
pub async fn export_book(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(params): Query<ExportParams>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        )
            .into_response();
    }

    let format = match params
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => match ExportFormat::parse(s) {
            Some(f) => f,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "unsupported export format" })),
                )
                    .into_response();
            }
        },
        None => ExportFormat::Markdown,
    };

    // Cut over: title, description and every chapter body from the canonical store
    // (phase F, F3) — an export is a read of the book as it is now, and git is up to
    // thirty seconds behind a book someone is writing in.
    let (title, description) = match super::cutover_structure(&state, &book_id).await {
        Some(structure) => (structure.title, structure.description),
        None => match state.live_git().map(|git| git.get_book(&book_id)) {
            Some(read) => match read.await {
                Ok(b) => (b.title, b.description),
                Err(_) => {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error": "book not found" })),
                    )
                        .into_response();
                }
            },
            // Frozen git (F6) is not a copy of the book.
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "book not found" })),
                )
                    .into_response();
            }
        },
    };

    // The manuscript tree, walked title -> body -> children over included nodes only
    // (phase P, P5); a flat book's sections are exactly its chapter list.
    let which = crate::manuscript::Which::param(params.manuscript.as_deref());
    let (all, rules, own, presets) = match crate::manuscript::manuscript(&state, &book_id, which).await {
        Ok(Some(walk)) => (walk.parts, walk.rules, walk.own, walk.view.map(|v| v.presets).unwrap_or_default()),
        Ok(None) => {
            return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" }))).into_response();
        }
        Err(e) => {
            eprintln!("export: failed to read the manuscript: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "a chapter of this book could not be read" })),
            )
                .into_response();
        }
    };

    // Optional subset filter. Selection is by membership only — output stays in
    // book order, never the order the ids were listed in the query. Selecting a
    // section selects everything nested in it.
    let selected: Option<HashSet<String>> = params
        .chapters
        .as_deref()
        .map(|s| {
            s.split(',')
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect()
        })
        .filter(|set: &HashSet<String>| !set.is_empty());

    let parts: Vec<Part> = all
        .into_iter()
        .filter(|part| {
            selected.as_ref().is_none_or(|set| {
                set.contains(&part.chapter.id) || part.ancestors.iter().any(|a| set.contains(a))
            })
        })
        .collect();
    let printed = parts.into_iter().map(Printed::from).collect();
    // Any manuscript but the primary goes out under its own title (§2.3), and so does
    // its file.
    let title = own.map_or(title, |(own, _)| own);
    download(title, description, printed, rules, &presets, format, ()).await
}

#[derive(Deserialize)]
pub struct DownloadParams {
    /// `epub`, or `pdf`, which the exporters cannot write yet (501).
    format: String,
}

/// GET /api/beta/{token}/download?format=epub
///
/// A beta reader's own copy, where the author allows it on the link: exactly the
/// sections the link lets them read (its manuscript, its chapter limit, its frozen copy
/// when pinned), made as the author's export makes them.
pub async fn reader_download(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Query(params): Query<DownloadParams>,
) -> Response {
    let link = match open_link(&state, &token).await {
        Ok(link) => link,
        Err(answer) => return answer.into_response(),
    };
    let link_id = link.string("uuid").unwrap_or_default();
    if !crate::beta_downloads::allowed(&state.db, &link_id).await {
        return refused(StatusCode::FORBIDDEN, "the author has not allowed downloads on this link");
    }
    let format = match ExportFormat::parse(params.format.trim()) {
        Some(f @ (ExportFormat::Epub | ExportFormat::Pdf)) => f,
        _ => return refused(StatusCode::BAD_REQUEST, "unsupported download format"),
    };
    let Some(held) = state.downloads.start(&link_id) else {
        return refused(StatusCode::TOO_MANY_REQUESTS, "too many downloads at once; try again in a minute");
    };

    let book_id = link.string("book_id").unwrap_or_default();
    let manuscript_id = manuscript_of(&link);
    let read = beta_frozen::reader_book(
        &state,
        &book_id,
        &link_id,
        link.string("pinned_commit").as_deref(),
        beta_frozen::link_manuscript(&manuscript_id),
    )
    .await;
    let book = match read {
        Ok(Some(book)) => book,
        Ok(None) => return refused(StatusCode::NOT_FOUND, "book not found"),
        Err(e) => {
            eprintln!("[beta] book:{book_id}: {e}");
            return refused(StatusCode::INTERNAL_SERVER_ERROR, "a chapter of this book could not be read");
        }
    };
    let (sections, rules) = book.printed(link.i64("max_chapter_index"));
    let mut reply = download(book.title, book.description, sections, rules, &book.presets, format, held).await;
    // The author can turn this off, or change the text, at any moment.
    reply.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    reply
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// `sections` made into a file and answered as a download named after `title`, those of
/// `presets` that they use in it. `held` is dropped once the file is made, also when whoever asked has hung up.
async fn download(
    title: String,
    description: String,
    sections: Vec<Printed>,
    rules: PageRules,
    presets: &Looks,
    format: ExportFormat,
    held: impl Send + 'static,
) -> Response {
    let chapters = compose_export(sections, rules);
    if chapters.is_empty() {
        return refused(StatusCode::BAD_REQUEST, "no chapters to export");
    }
    let filename = format!("{}.{}", slugify(&title), format.extension());
    let input = ExportInput {
        title,
        description,
        presets: text_preset::used(presets, chapters.iter().filter_map(|c| c.content.as_deref())),
        chapters,
    };

    // Rendering is CPU-bound; keep it off the async reactor.
    let made = tokio::task::spawn_blocking(move || {
        let made = export(&input, format);
        drop(held);
        made
    });
    let bytes = match made.await {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            let code = match e {
                plotweb_export::ExportError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
                plotweb_export::ExportError::Render(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            return refused(code, &e.to_string());
        }
        Err(e) => {
            eprintln!("export: render task failed: {}", e);
            return refused(StatusCode::INTERNAL_SERVER_ERROR, "export failed");
        }
    };

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, format.mime().to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", filename),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// A section to print: the author's from the manuscript walk, a reader's from the book
/// their link shows ([`beta_frozen::ReaderBook::printed`]).
pub struct Printed {
    pub flow: FlowSection,
    /// The level its heading is printed at (0: none).
    pub level: usize,
    pub title: String,
    /// `None` for a section with no text of its own.
    pub content: Option<String>,
}

impl From<Part> for Printed {
    fn from(part: Part) -> Printed {
        Printed {
            flow: part.flow(),
            level: part.heading,
            title: part.chapter.title,
            content: part.has_body.then_some(part.chapter.content),
        }
    }
}

/// The sections as the exporters print them, each told how it opens.
fn compose_export(sections: Vec<Printed>, rules: PageRules) -> Vec<ExportChapter> {
    let flows: Vec<FlowSection> = sections.iter().map(|s| s.flow.clone()).collect();
    let mut openings: Vec<(Opening, usize, bool)> = Vec::with_capacity(sections.len());
    for page in tree::compose(&flows, rules.page_level) {
        let on_page = &sections[page.sections.clone()];
        let between = tree::openings(
            on_page.iter().map(|s| (s.title.as_str(), TextEdges::of(s.content.as_deref().unwrap_or_default()))),
            rules.show_titles,
        );
        openings.extend(between.into_iter().enumerate().map(|(i, o)| (o, page.depth, i == 0)));
    }
    sections
        .into_iter()
        .zip(openings)
        .map(|(section, (opening, depth, starts_page))| ExportChapter {
            title: section.title,
            content: section.content,
            level: section.level.min(u8::MAX as usize) as u8,
            opening: match (starts_page, opening) {
                (true, _) => plotweb_export::Opening::Page { depth },
                (false, Opening::Title) => plotweb_export::Opening::Title,
                (false, Opening::Break) => plotweb_export::Opening::Break,
                (false, Opening::Plain) => plotweb_export::Opening::Plain,
            },
        })
        .collect()
}

/// Filesystem-safe ASCII slug for the download filename.
fn slugify(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_dash = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "manuscript".to_string()
    } else {
        trimmed.to_string()
    }
}
