use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use axum_extra::extract::Multipart;
use plotweb_common::*;
use serde_json::json;

use crate::auth::AuthSession;
use crate::routes::verify_book_ownership;
use crate::AppState;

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
/// a preview of the detected chapters without creating anything.
pub async fn preview(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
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
/// all detected chapters in the book.
pub async fn confirm(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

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

    // Once git is frozen (F6) the chapters go straight into the canonical store.
    let Some(git) = state.live_git() else {
        return import_canonical(&state, &book_id, import_chapters).await;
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
        let doc = format!("chapter:{id}");
        let lock = state.doc_locks.for_doc(&doc);
        let _guard = lock.lock().await;
        let crdt_dir = state.crdt_dir.clone();
        let (d, book) = (doc.clone(), book_id.to_string());
        let removed = tokio::task::spawn_blocking(move || {
            crate::sync::delete_doc(&crdt_dir, &d).map_err(|e| e.to_string())?;
            crate::owners::release(&crdt_dir, &book, std::slice::from_ref(&d))
        })
        .await;
        match removed {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("[import] {doc}: could not remove the refused import's body: {e}"),
            Err(e) => eprintln!("[import] {doc}: remove worker failed: {e}"),
        }
    }
}

/// Import into the canonical store alone, for a frozen-git server (phase F, F6).
///
/// Ids are minted here, every body is written as its chapter's first canonical document,
/// and only then are the chapters appended to the book's structure in one edit — the
/// same order as a note created with a body: a syncing client learns a chapter id from
/// the structure, so its body must already exist when it does.
async fn import_canonical(
    state: &AppState,
    book_id: &str,
    chapters: Vec<ImportChapter>,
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
                crate::native::add_chapter(p, id, title)?;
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

    let order: Vec<String> = super::cutover_structure(state, book_id)
        .await
        .map(|s| s.chapters.into_iter().map(|(id, _)| id).collect())
        .unwrap_or_default();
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
