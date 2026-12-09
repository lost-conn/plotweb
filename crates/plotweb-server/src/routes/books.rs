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

    match state.books.get_book(&id).await {
        Ok(data) => {
            let word_count = state.books.book_word_count(&id).await;
            // Cut over: title, description, typography and cover come from the canonical
            // structure. Word count stays git's — the CRDT structure does not hold it,
            // and the body mirror keeps it current.
            let canonical = super::cutover_structure(&state, &id).await;
            let chapter_count = canonical
                .as_ref()
                .map(|s| s.chapters.len())
                .unwrap_or(data.chapter_order.len()) as i64;
            let cut_over = state.cutover.is_cut_over(&id);
            let book = Book {
                id,
                title: canonical.as_ref().map(|s| s.title.clone()).unwrap_or(data.title),
                description: canonical
                    .as_ref()
                    .map(|s| s.description.clone())
                    .unwrap_or(data.description),
                created_at: data.created_at,
                updated_at: data.updated_at,
                chapter_count: Some(chapter_count),
                word_count: Some(word_count),
                font_settings: canonical
                    .as_ref()
                    .and_then(|s| serde_json::from_str(&s.font_settings_json).ok())
                    .or(data.font_settings),
                cover_image: canonical
                    .as_ref()
                    .map(|s| s.cover_ref.clone())
                    .unwrap_or(data.cover_image),
            cutover: cut_over,
                // Structure, like typography: the canonical copy's when cut over.
                calendar: match &canonical {
                    Some(s) => s
                        .calendar_json
                        .as_deref()
                        .and_then(|json| serde_json::from_str(json).ok()),
                    None => data.calendar,
                },
                // Structure, like the calendar: the canonical copy's when cut over. An
                // unrecognised word reads as None (auto SpanRule::Fit), never an error.
                span_rule: match &canonical {
                    Some(s) => s.span_rule.as_deref().and_then(SpanRule::parse),
                    None => data.span_rule,
                },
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
        super::edit_cutover_structure(&state, &id, Vec::new(), move |s| {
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
            Ok(())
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

    // Delete git repo
    if let Err(e) = state.books.delete_book(&id).await {
        eprintln!("Failed to delete book git repo: {}", e);
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}
