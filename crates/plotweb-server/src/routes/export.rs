use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use plotweb_common::tree::{self, FlowSection, Opening, TextEdges};
use plotweb_export::{ExportChapter, ExportFormat, ExportInput, export};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::auth::AuthSession;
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
    let (all, rules, own) = match crate::manuscript::manuscript(&state, &book_id, which).await {
        Ok(Some(walk)) => (walk.parts, walk.rules, walk.own),
        Ok(None) => {
            return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" }))).into_response();
        }
        Err(e) => {
            eprintln!("export: failed to read the manuscript: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to load chapters" })),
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

    let parts: Vec<crate::manuscript::Part> = all
        .into_iter()
        .filter(|part| {
            selected.as_ref().is_none_or(|set| {
                set.contains(&part.chapter.id) || part.ancestors.iter().any(|a| set.contains(a))
            })
        })
        .collect();
    let chapters = compose_export(parts, rules);

    if chapters.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "no chapters to export" })),
        )
            .into_response();
    }

    // Any manuscript but the primary goes out under its own title (§2.3), and so does
    // its file.
    let title = own.map_or(title, |(own, _)| own);
    let filename = format!("{}.{}", slugify(&title), format.extension());
    let input = ExportInput {
        title,
        description,
        chapters,
    };

    // Rendering is CPU-bound; keep it off the async reactor.
    let bytes = match tokio::task::spawn_blocking(move || export(&input, format)).await {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            let code = match e {
                plotweb_export::ExportError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
                plotweb_export::ExportError::Render(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            return (code, Json(json!({ "error": e.to_string() }))).into_response();
        }
        Err(e) => {
            eprintln!("export: render task failed: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "export failed" })),
            )
                .into_response();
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

/// The sections as the exporters print them, each told how it opens.
fn compose_export(
    parts: Vec<crate::manuscript::Part>,
    rules: crate::manuscript::PageRules,
) -> Vec<ExportChapter> {
    let flows: Vec<FlowSection> = parts.iter().map(|p| p.flow()).collect();
    let mut openings: Vec<(Opening, usize, bool)> = Vec::with_capacity(parts.len());
    for page in tree::compose(&flows, rules.page_level) {
        let on_page = &parts[page.sections.clone()];
        let between = tree::openings(
            on_page.iter().map(|p| (p.chapter.title.as_str(), TextEdges::of(&p.chapter.content))),
            rules.show_titles,
        );
        openings.extend(between.into_iter().enumerate().map(|(i, o)| (o, page.depth, i == 0)));
    }
    parts
        .into_iter()
        .zip(openings)
        .map(|(part, (opening, depth, starts_page))| ExportChapter {
            title: part.chapter.title,
            content: part.has_body.then_some(part.chapter.content),
            level: part.heading.min(u8::MAX as usize) as u8,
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
