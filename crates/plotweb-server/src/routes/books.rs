use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use crate::auth::AuthSession;
use crate::rhype::{quote, Fields};
use crate::routes::{delete_book_beta_metadata, verify_book_ownership};
use crate::AppState;

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
) -> impl IntoResponse {
    let mut rows = state
        .rhype
        .find(format!("Book.filter(.user_id == {})", quote(&user_id)))
        .await
        .unwrap_or_default();

    // The DSL has no ORDER BY; sort newest-first here. created_at is
    // "%Y-%m-%d %H:%M:%S", so lexical order is chronological.
    rows.sort_by(|a, b| b.string("created_at").cmp(&a.string("created_at")));

    let mut books: Vec<Book> = Vec::new();
    for row in rows {
        let id = row.string("uuid").unwrap_or_default();
        let created_at = row.string("created_at").unwrap_or_default();
        // Cut over: the dashboard card is the canonical store's (phase F, F3).
        if let Some(structure) = super::cutover_structure(&state, &id).await {
            let git = state.books.get_book(&id).await.ok();
            books.push(canonical_book(&state, id, &structure, git).await);
            continue;
        }
        // Read extra data from git
        match state.books.get_book(&id).await {
            Ok(data) => {
                let chapter_count = data.chapter_order.len() as i64;
                let word_count = state.books.book_word_count(&id).await;
                let cut_over = state.cutover.is_cut_over(&id);
                books.push(Book {
                    id,
                    title: data.title,
                    description: data.description,
                    created_at: data.created_at,
                    updated_at: data.updated_at,
                    chapter_count: Some(chapter_count),
                    word_count: Some(word_count),
                    font_settings: data.font_settings,
                    cover_image: data.cover_image,
                cutover: cut_over,
                    calendar: data.calendar,
                    span_rule: data.span_rule,
                });
            }
            Err(_) => {
                // Git repo missing — show basic info from the metadata row
                let cut_over = state.cutover.is_cut_over(&id);
                books.push(Book {
                    id,
                    title: row.string("title").unwrap_or_default(),
                    description: String::new(),
                    created_at: created_at.clone(),
                    updated_at: created_at,
                    chapter_count: Some(0),
                    word_count: Some(0),
                    font_settings: None,
                    cover_image: None,
                cutover: cut_over,
                    calendar: None,
                    span_rule: None,
                });
            }
        }
    }

    Json(serde_json::to_value(books).unwrap())
}

pub async fn create(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Json(req): Json<CreateBookRequest>,
) -> impl IntoResponse {
    if req.title.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title is required" })),
        );
    }

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    // Insert ownership row in rhypedb
    let fields = Fields::new()
        .str("uuid", &id)
        .str("user_id", &user_id)
        .str("title", &req.title)
        .str("created_at", &now)
        .render();
    if let Err(e) = state.rhype.create(format!("Book.create({fields})")).await {
        eprintln!("Failed to create book metadata: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to create book" })),
        );
    }

    // Create git repo. On failure, roll back the metadata row so we don't leave
    // a phantom book that has no backing repo.
    if let Err(e) = state
        .books
        .create_book(&id, &req.title, &req.description, &now)
        .await
    {
        eprintln!("Failed to create book git repo: {}", e);
        let _ = state
            .rhype
            .exec(format!("Book.filter(.uuid == {}).delete()", quote(&id)))
            .await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to create book" })),
        );
    }

    let cut_over = state.cutover.is_cut_over(&id);
    let book = Book {
        id,
        title: req.title,
        description: req.description,
        created_at: now.clone(),
        updated_at: now,
        chapter_count: Some(0),
        word_count: Some(0),
        font_settings: None,
        cover_image: None,
    cutover: cut_over,
        calendar: None,
        span_rule: None,
    };
    (StatusCode::CREATED, Json(serde_json::to_value(book).unwrap()))
}

pub async fn get(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // Cut over: everything about the book from the canonical store (phase F, F3) —
    // and still answered when git has no copy of it at all.
    if let Some(structure) = super::cutover_structure(&state, &id).await {
        let git = state.books.get_book(&id).await.ok();
        let book = canonical_book(&state, id, &structure, git).await;
        return (StatusCode::OK, Json(serde_json::to_value(book).unwrap()));
    }

    match state.books.get_book(&id).await {
        Ok(data) => {
            let word_count = state.books.book_word_count(&id).await;
            // No canonical structure (not cut over, or none written yet): git's.
            let book = Book {
                id: id.clone(),
                title: data.title,
                description: data.description,
                created_at: data.created_at,
                updated_at: data.updated_at,
                chapter_count: Some(data.chapter_order.len() as i64),
                word_count: Some(word_count),
                font_settings: data.font_settings,
                cover_image: data.cover_image,
                cutover: state.cutover.is_cut_over(&id),
                calendar: data.calendar,
                span_rule: data.span_rule,
            };
            (StatusCode::OK, Json(serde_json::to_value(book).unwrap()))
        }
        Err(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        ),
    }
}

pub async fn update(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(id): Path<String>,
    Json(req): Json<UpdateBookRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // Reject blank titles (mirrors create).
    if let Some(title) = &req.title {
        if title.trim().is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "title is required" })),
            );
        }
    }

    // A calendar is refused whole rather than stored and then read as the default: every
    // date in the book is read through it, so a broken one would silently re-date them.
    if let Some(Some(calendar)) = &req.calendar
        && let Err(reason) = calendar.validate()
    {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": reason })));
    }

    // Title, description, typography, cover, calendar and span rule all live in the
    // book structure. Canonical first (phase F, F2): only the fields this request
    // carries are written, in their stored form, so a field it leaves out keeps
    // whatever the document holds — including a value a newer client wrote that this
    // build cannot parse.
    let canonical = {
        let req = req.clone();
        super::edit_cutover_structure(&state, &id, move |s| {
            if let Some(title) = req.title {
                s.title = title;
            }
            if let Some(description) = req.description {
                s.description = description;
            }
            if let Some(fs) = req.font_settings {
                s.font_settings_json = plotweb_crdt::font_settings_json(&Some(fs));
            }
            if let Some(cover) = req.cover_image {
                s.cover_ref = cover;
            }
            if let Some(calendar) = req.calendar {
                s.calendar_json = plotweb_crdt::calendar_json(&calendar);
            }
            if let Some(rule) = req.span_rule {
                s.span_rule = plotweb_crdt::span_rule_str(rule);
            }
            Ok(Vec::new())
        })
        .await
    };

    // Then git, as the mirror. Before cutover it is the book, so a failure is a 500 and
    // the metadata row below is left alone rather than drifting ahead of it.
    if let Err(e) = state.books.update_book(&id, &req).await {
        if canonical.is_legacy() {
            eprintln!("Failed to update book in git: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to update book" })),
            );
        }
        eprintln!("[cutover] book:{id}: settings are canonical, git will catch up: {e}");
    }

    // Only now apply the metadata title update.
    if let Some(title) = &req.title {
        let _ = state
            .rhype
            .exec(format!(
                "Book.filter(.uuid == {}).update({})",
                quote(&id),
                Fields::new().str("title", title).render()
            ))
            .await;
    }

    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &id, &[]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

pub async fn delete(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // Cascade: beta links/feedback/replies, then the book row (was ON DELETE
    // CASCADE in SQLite).
    delete_book_beta_metadata(&state, &id).await;
    let _ = state
        .rhype
        .exec(format!("Book.filter(.uuid == {}).delete()", quote(&id)))
        .await;
    // After the row: a checkpoint that was pending or being recorded must find the
    // book gone, or it would recreate the history just deleted.
    crate::checkpoint::delete_book_history(&state, &id).await;

    // Delete git repo
    if let Err(e) = state.books.delete_book(&id).await {
        eprintln!("Failed to delete book git repo: {}", e);
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// A cut-over book as the API serves it, from its canonical structure and the
/// manifests of its documents (phase F, F3).
///
/// - Word count: the sum of each chapter body's cached count, falling back to git's
///   count for a chapter the store has no body for.
/// - `updated_at`: the latest change to the book's structure or to any chapter body.
///   Git reported `book.json`'s mtime, which a chapter edit never touched, so a book
///   being written in looked untouched on the dashboard; this is what "edited" means.
/// - `created_at`: the structure's own record of it.
///
/// `git` is only a fallback, so a book git has no copy of is still served whole.
pub(crate) async fn canonical_book(
    state: &crate::AppState,
    id: String,
    structure: &plotweb_crdt::BookStructure,
    git: Option<plotweb_git::BookData>,
) -> Book {
    let mut git_chapters: Option<Vec<plotweb_git::ChapterData>> = None;
    let mut word_count: u64 = 0;
    let (_, mut updated_at) = super::canonical_times(state, &id, &format!("book:{id}"));
    for (chapter_id, _) in &structure.chapters {
        let doc_id = format!("chapter:{chapter_id}");
        word_count += match super::canonical_word_count(state, &id, &doc_id) {
            Some(count) => count,
            None => {
                if git_chapters.is_none() {
                    git_chapters = Some(state.books.list_chapters(&id).await.unwrap_or_default());
                }
                git_chapters
                    .as_ref()
                    .and_then(|all| all.iter().find(|c| &c.id == chapter_id))
                    .map(|c| c.word_count)
                    .unwrap_or(0)
            }
        };
        // Stamps share one format ("%Y-%m-%d %H:%M:%S"), so lexical order is time order.
        if let (_, Some(changed)) = super::canonical_times(state, &id, &doc_id)
            && updated_at.as_ref().is_none_or(|u| &changed > u)
        {
            updated_at = Some(changed);
        }
    }
    let created_at = if structure.created_at.is_empty() {
        git.as_ref().map(|g| g.created_at.clone()).unwrap_or_default()
    } else {
        structure.created_at.clone()
    };
    Book {
        title: structure.title.clone(),
        description: structure.description.clone(),
        updated_at: updated_at
            .or_else(|| git.as_ref().map(|g| g.updated_at.clone()))
            .unwrap_or_else(|| created_at.clone()),
        created_at,
        chapter_count: Some(structure.chapters.len() as i64),
        word_count: Some(word_count),
        font_settings: serde_json::from_str(&structure.font_settings_json)
            .ok()
            .or_else(|| git.as_ref().and_then(|g| g.font_settings.clone())),
        cover_image: structure.cover_ref.clone(),
        cutover: state.cutover.is_cut_over(&id),
        calendar: structure
            .calendar_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok()),
        // An unrecognised word reads as None (auto SpanRule::Fit), never an error.
        span_rule: structure.span_rule.as_deref().and_then(SpanRule::parse),
        id,
    }
}
