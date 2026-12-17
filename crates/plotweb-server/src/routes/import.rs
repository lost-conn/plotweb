use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use axum_extra::extract::Multipart;
use plotweb_common::*;
use serde_json::json;

use crate::auth::AuthSession;
use crate::manuscript::Which;
use crate::routes::beta::ManuscriptQuery;
use crate::routes::verify_book_ownership;
use crate::AppState;

/// Where an import goes (P9a, `?manuscript=`): `Ok(None)` for the primary (the legacy
/// path, exactly as before), `Ok(Some(root))` for another live manuscript, `Err` (404)
/// for one that is not a live manuscript of the book.
async fn target(
    state: &AppState,
    book_id: &str,
    q: &ManuscriptQuery,
) -> Result<Option<String>, (StatusCode, Json<serde_json::Value>)> {
    let Which::Named(m) = Which::param(q.manuscript.as_deref()) else {
        return Ok(None);
    };
    let missing = || (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" })));
    match crate::manuscript::read(state, book_id).await {
        Some(read) => match read.select(Which::Named(m)) {
            None => Err(missing()),
            Some(read) if read.view.is_primary() => Ok(None),
            Some(_) => Ok(Some(m.to_string())),
        },
        None if m == book_id => Ok(None),
        None => Err(missing()),
    }
}

/// Read a single file field from the multipart upload.
async fn read_file_field(multipart: &mut Multipart) -> Result<(String, Vec<u8>), String> {
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            let filename = field
                .file_name()
                .unwrap_or("unknown.txt")
                .to_string();
            let data = field
                .bytes()
                .await
                .map_err(|e| format!("failed to read file: {}", e))?;
            return Ok((filename, data.to_vec()));
        }
    }
    Err("no file uploaded".to_string())
}

/// Parse an uploaded file, returning the detected chapters and filename.
fn parse_upload(
    filename: &str,
    data: &[u8],
) -> Result<Vec<plotweb_import::DetectedChapter>, (StatusCode, serde_json::Value)> {
    let format = plotweb_import::ImportFormat::from_filename(filename).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            json!({ "error": "Unsupported file format. Please upload a .md, .txt, or .docx file." }),
        )
    })?;

    plotweb_import::parse_manuscript(data, format).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("Failed to parse file: {}", e) }),
        )
    })
}

/// POST /api/books/{book_id}/import/preview
///
/// Accepts a multipart file upload, parses the manuscript, and returns
/// a preview of the detected chapters without creating anything. `?manuscript=` names
/// where a confirm would put them (404 when that is not a live manuscript).
pub async fn preview(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(q): Query<ManuscriptQuery>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }
    if let Err(answer) = target(&state, &book_id, &q).await {
        return answer;
    }

    let (filename, data) = match read_file_field(&mut multipart).await {
        Ok(v) => v,
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
    };

    let chapters = match parse_upload(&filename, &data) {
        Ok(c) => c,
        Err((status, val)) => return (status, Json(val)),
    };

    let preview_chapters: Vec<ImportPreviewChapter> = chapters
        .iter()
        .map(|ch| {
            let word_count = ch.content.split_whitespace().count();
            let preview = if ch.content.chars().count() > 200 {
                let truncated: String = ch.content.chars().take(200).collect();
                format!("{truncated}...")
            } else {
                ch.content.clone()
            };
            ImportPreviewChapter {
                title: ch.title.clone(),
                content_preview: preview,
                word_count,
            }
        })
        .collect();

    let resp = ImportPreviewResponse {
        chapters: preview_chapters,
        filename,
    };
    (StatusCode::OK, Json(serde_json::to_value(resp).unwrap()))
}

/// POST /api/books/{book_id}/import/confirm
///
/// Accepts a multipart file upload, re-parses the manuscript, and creates
/// all detected chapters in the book: at the end of the primary manuscript, or (P9a,
/// `?manuscript=`) of the manuscript named, each taking the top level's role from that
/// manuscript's level stack.
pub async fn confirm(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(q): Query<ManuscriptQuery>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }
    let into = match target(&state, &book_id, &q).await {
        Ok(into) => into,
        Err(answer) => return answer,
    };

    let (filename, data) = match read_file_field(&mut multipart).await {
        Ok(v) => v,
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
    };

    let detected = match parse_upload(&filename, &data) {
        Ok(c) => c,
        Err((status, val)) => return (status, Json(val)),
    };

    if detected.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "no chapters detected" })),
        );
    }

    let import_chapters: Vec<ImportChapter> = detected
        .into_iter()
        .map(|ch| ImportChapter {
            title: ch.title,
            content: plotweb_import::markdown_to_docnode_json(&ch.content),
        })
        .collect();

    // Once git is frozen (F6) the chapters go straight into the canonical store; so do
    // chapters for a manuscript other than the primary, which git (the primary's legacy
    // mirror) never holds.
    let Some(git) = state.live_git().filter(|_| into.is_none()) else {
        return import_canonical(&state, &book_id, import_chapters, into).await;
    };
    match git.import_chapters(&book_id, &import_chapters).await {
        Ok(chapters) => {
            // Import mints the chapter ids in git, so git goes first here. A cut-over
            // book reads its chapter list from the canonical `book:` document, which has
            // to be told or the whole import would be invisible — and it is told only
            // about these chapters, appended, rather than having git's whole structure
            // written back over changes a device has synced (phase F, F2).
            let added: Vec<(String, String)> =
                chapters.iter().map(|c| (c.id.clone(), c.title.clone())).collect();
            let tadded = added.clone();
            let canonical = super::edit_cutover_structure(
                &state,
                &book_id,
                move |s| {
                    for chapter in added {
                        if !s.chapters.iter().any(|(id, _)| *id == chapter.0) {
                            s.chapters.push(chapter);
                        }
                    }
                    Ok(Vec::new())
                },
                move |p| {
                    for (id, title) in &tadded {
                        crate::native::add_chapter(p, id, title)?;
                    }
                    Ok(())
                },
            )
            .await;
            if canonical.is_legacy() {
                super::apply_cutover_structure(&state, &book_id, &[]).await;
            }
            let chapters: Vec<Chapter> = chapters
                .into_iter()
                .map(|ch| Chapter {
                    id: ch.id,
                    book_id: book_id.clone(),
                    title: ch.title,
                    content: ch.content,
                    sort_order: ch.sort_order,
                    word_count: ch.word_count,
                    created_at: ch.created_at,
                    updated_at: ch.updated_at,
                })
                .collect();
            (
                StatusCode::CREATED,
                Json(serde_json::to_value(chapters).unwrap()),
            )
        }
        Err(e) => {
            eprintln!("Failed to import chapters: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to import chapters" })),
            )
        }
    }
}

/// Remove the bodies an import wrote for `chapter_ids` (fresh ids no structure names)
/// and their owner records, after the import was refused. Each under its lock.
async fn discard_bodies(state: &AppState, book_id: &str, chapter_ids: &[String]) {
    for id in chapter_ids {
        super::discard_body(state, book_id, &format!("chapter:{id}"), "[import]").await;
    }
}

/// Import into the canonical store alone, for a frozen-git server (phase F, F6).
///
/// Ids are minted here, every body is written as its chapter's first canonical document,
/// and only then are the chapters appended to the book's structure in one edit — the
/// same order as a note created with a body: a syncing client learns a chapter id from
/// the structure, so its body must already exist when it does.
///
/// Public for the tests alone: a manuscript trashed between the route's check and the
/// structure edit is refused inside the lock, and that path cannot be raced from a
/// request (`tests/manuscripts.rs`).
#[doc(hidden)]
pub async fn import_canonical(
    state: &AppState,
    book_id: &str,
    chapters: Vec<ImportChapter>,
    into: Option<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut added: Vec<(String, String, String)> = Vec::with_capacity(chapters.len());
    for ch in chapters {
        let id = uuid::Uuid::new_v4().to_string();
        let stored = super::apply_cutover_body(
            state,
            book_id,
            &format!("chapter:{id}"),
            "chapter",
            &ch.content,
            plotweb_crdt::BodyKind::Chapter,
        )
        .await;
        if !stored {
            eprintln!("[import] book:{book_id}: chapter \"{}\" could not be stored", ch.title);
            let written: Vec<String> = added.iter().map(|(id, _, _)| id.clone()).collect();
            discard_bodies(state, book_id, &written).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to import chapters" })),
            );
        }
        added.push((id, ch.title, ch.content));
    }

    let entries: Vec<(String, String)> = added.iter().map(|(id, t, _)| (id.clone(), t.clone())).collect();
    let tentries = entries.clone();
    let tinto = into.clone();
    // Only a project has a manuscript but the primary (checked by `target`): a `book:`
    // book's legacy edit is the primary's chapter list.
    let canonical = super::edit_cutover_structure(
        state,
        book_id,
        move |s| {
            for entry in entries {
                if !s.chapters.iter().any(|(id, _)| *id == entry.0) {
                    s.chapters.push(entry);
                }
            }
            Ok(Vec::new())
        },
        move |p| {
            for (id, title) in &tentries {
                match &tinto {
                    None => crate::native::add_chapter(p, id, title)?,
                    Some(root) => crate::native::add_chapter_to(p, root, id, title)?,
                }
            }
            Ok(())
        },
    )
    .await;
    // Refused (409 for a conflict, a store failure, an edit refusal): the chapters never
    // reached the structure, so the bodies written for them are orphans nothing names.
    // Removed, so a refused import leaves the store as it found it.
    if let Some(reply) = canonical.failed_reply() {
        let written: Vec<String> = added.iter().map(|(id, _, _)| id.clone()).collect();
        discard_bodies(state, book_id, &written).await;
        return reply;
    }
    if let super::CanonicalWrite::Refused(e) = canonical {
        let written: Vec<String> = added.iter().map(|(id, _, _)| id.clone()).collect();
        discard_bodies(state, book_id, &written).await;
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    }

    // Each chapter's place in the top level of the manuscript it went into.
    let order: Vec<String> = match &into {
        None => super::cutover_structure(state, book_id)
            .await
            .map(|s| s.chapters.into_iter().map(|(id, _)| id).collect())
            .unwrap_or_default(),
        Some(root) => match crate::manuscript::read(state, book_id).await {
            Some(read) => read.view.tree.children(root).iter().map(|c| c.0.clone()).collect(),
            None => Vec::new(),
        },
    };
    let chapters: Vec<Chapter> = added
        .into_iter()
        .map(|(id, title, content)| Chapter {
            sort_order: order.iter().position(|o| *o == id).unwrap_or(0) as i64,
            word_count: plotweb_git::chapter::count_words(&content),
            id,
            book_id: book_id.to_string(),
            title,
            content,
            created_at: now.clone(),
            updated_at: now.clone(),
        })
        .collect();
    (StatusCode::CREATED, Json(serde_json::to_value(chapters).unwrap()))
}
