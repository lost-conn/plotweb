use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use crate::auth::AuthSession;
use crate::rhype::{quote, Fields};
use crate::routes::verify_book_ownership;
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
        // Cut over: the dashboard card is the canonical store's (phase F, F3), its word
        // count the manuscript tree's included sections (phase P, P5).
        if let Some(read) = crate::manuscript::read(&state, &id).await {
            let git = match state.live_git() {
                Some(git) => git.get_book(&id).await.ok(),
                None => None,
            };
            books.push(canonical_book(&state, id, &read, git).await);
            continue;
        }
        // Read extra data from git — while it is live. Once it is frozen (F6) a book
        // with no canonical structure has nothing current to show but its row.
        let git = match state.live_git() {
            Some(git) => git.get_book(&id).await.map_err(|e| e.to_string()),
            None => Err("git is a frozen archive".to_string()),
        };
        match git {
            Ok(data) => {
                let chapter_count = data.chapter_order.len() as i64;
                let word_count = state.books.book_word_count(&id).await;
                let cut_over = state.cutover.is_cut_over(&id);
                books.push(Book {
                    title: data.title.clone(),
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
                    model: StructureModel::Book,
                    manuscripts: one_manuscript(&id, &data.title, word_count, data.chapter_order.len()),
                    note_count: git_note_count(&state, &id).await,
                    binder: None,
                    id,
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
                    model: StructureModel::Book,
                    manuscripts: None,
                    note_count: None,
                    binder: None,
                });
            }
        }
    }

    Json(serde_json::to_value(books).unwrap())
}

/// `POST /api/books/missing`: which of these ids have no book on this server.
///
/// The client's own book list (`user:{id}`) can name a book that was deleted elsewhere,
/// and it hides such a card only on this answer. So it has to be a reliable one, which
/// neither [`list`] nor [`get`] gives: a failed lookup reads as an empty list there and
/// as a 404 here. This looks the rows up and says 500 if it cannot. A book that exists
/// is never missing, whoever owns it and whatever state its documents are in.
pub async fn missing(
    State(state): State<AppState>,
    AuthSession(_user_id): AuthSession,
    Json(req): Json<MissingBooksRequest>,
) -> impl IntoResponse {
    if req.ids.len() > MAX_MISSING_BOOK_IDS {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "too many ids" })),
        );
    }
    let mut missing = Vec::new();
    for id in req.ids {
        let q = format!("Book.filter(.uuid == {}).limit(1)", quote(&id));
        match state.rhype.exists(q).await {
            Ok(true) => {}
            Ok(false) => missing.push(id),
            Err(e) => {
                eprintln!("[books] could not look up {id}: {e}");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "could not look the books up" })),
                );
            }
        }
    }
    (
        StatusCode::OK,
        Json(serde_json::to_value(MissingBooksResponse { missing }).unwrap()),
    )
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

    // Create the book's store: a git repo while git is live, and once it is frozen
    // (F6) the canonical structure document alone — no repository is ever made. On
    // failure, roll back the metadata row so we don't leave a phantom book with nothing
    // behind it.
    let created = match state.live_git() {
        Some(git) => git
            .create_book(&id, &req.title, &req.description, &now)
            .await
            .map_err(|e| format!("git repo: {e}")),
        None => create_canonical_book(&state, &id, &req.title, &req.description, &now).await,
    };
    // A book flagged as a project (phase P, P2) gets its project now, from the `book:`
    // document just written, rather than on first touch: no client sees it otherwise.
    if created.is_ok()
        && state.is_project_book(&id)
        && let Err(e) = crate::projects::ensure(&state, &id).await
    {
        eprintln!("[projects] book {id}: created, but its project could not be: {e}");
    }
    if let Err(e) = created {
        eprintln!("Failed to create book {id}: {e}");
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
    let model = crate::projects::model_of(&state, &id);
    // A new project is one manuscript (the book's id is its root's), empty, no notes.
    let manuscripts = one_manuscript(&id, &req.title, 0, 0);
    let binder = state.is_binder_book(&id).then_some(true);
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
        binder,
        model,
        manuscripts,
        note_count: Some(0),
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
    if let Some(read) = crate::manuscript::read(&state, &id).await {
        let git = match state.live_git() {
            Some(git) => git.get_book(&id).await.ok(),
            None => None,
        };
        let book = canonical_book(&state, id, &read, git).await;
        return (StatusCode::OK, Json(serde_json::to_value(book).unwrap()));
    }

    // Frozen git (F6) is not a copy of anything current.
    let Some(git) = state.live_git() else {
        eprintln!("[f6] book:{id}: no readable canonical structure");
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    };
    match git.get_book(&id).await {
        Ok(data) => {
            let word_count = state.books.book_word_count(&id).await;
            // No canonical structure (not cut over, or none written yet): git's.
            let book = Book {
                id: id.clone(),
                manuscripts: one_manuscript(&id, &data.title, word_count, data.chapter_order.len()),
                note_count: git_note_count(&state, &id).await,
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
                model: StructureModel::Book,
                binder: None,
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

    // Typography for a named manuscript (P9a, §2.4): one that is not a live manuscript
    // of the book is refused (404), and one other than the primary never reaches the
    // book-level copies (the legacy `book:` fields, git), which are the primary's.
    let mut req = req;
    let other_manuscript = match req.manuscript.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        None => None,
        Some(m) => match crate::manuscript::read(&state, &id).await {
            Some(read) => match read.select(crate::manuscript::Which::Named(m)) {
                None => return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" }))),
                Some(read) if read.view.is_primary() => None,
                Some(_) => Some(m.to_string()),
            },
            None if m == id => None,
            None => return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" }))),
        },
    };
    req.manuscript = other_manuscript.clone();

    // Title, description, typography, cover, calendar and span rule all live in the
    // book structure. Canonical first (phase F, F2): only the fields this request
    // carries are written, in their stored form, so a field it leaves out keeps
    // whatever the document holds — including a value a newer client wrote that this
    // build cannot parse.
    let canonical = {
        let req = req.clone();
        let meta = crate::native::MetaEdit {
            title: req.title.clone(),
            description: req.description.clone(),
            font_settings_json: req
                .font_settings
                .clone()
                .map(|fs| plotweb_crdt::font_settings_json(&Some(fs))),
            cover_ref: req.cover_image.clone(),
            calendar_json: req.calendar.clone().map(|c| plotweb_crdt::calendar_json(&c)),
            span_rule: req.span_rule.clone().map(plotweb_crdt::span_rule_str),
            manuscript: req.manuscript.clone().map(plotweb_common::tree::NodeId::from),
        };
        // A `book:`-served book has one manuscript, the primary (checked above).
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
        }, move |p| crate::native::set_book_meta(p, meta))
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    // Then git, as the mirror, while it is live. Before cutover it is the book, so a
    // failure is a 500 and the metadata row below is left alone rather than drifting
    // ahead of it.
    let mirrored = match state.live_git() {
        Some(git) => {
            let mut req = req.clone();
            if other_manuscript.is_some() {
                req.font_settings = None;
            }
            git.update_book(&id, &req).await
        }
        None => Ok(()),
    };
    if let Err(e) = mirrored {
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

/// `GET /api/books/{id}/word-counts` (phase P, P7a): `{doc_id: words}` for every body
/// document the book's structure names — for a project-backed book every node's body,
/// trashed ones included; otherwise its chapters' and notes' — from the canonical store's
/// cached counts ([`super::canonical_word_count`], owner-checked: a body another book
/// owns, or one with no count yet, is left out). What the binder shows beside each row;
/// the client overlays the live count of the body open in its editor.
pub async fn word_counts(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }
    let docs: Vec<String> = match crate::projects::current(&state, &id).await {
        crate::projects::Current::Project(project) => {
            crate::projects::bodies(&project).into_keys().collect()
        }
        crate::projects::Current::Unavailable(e) => {
            eprintln!("[books] book:{id}: word counts: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "this book's structure could not be read" })),
            );
        }
        crate::projects::Current::NotProject => match super::cutover_structure(&state, &id).await {
            Some(structure) => crate::owners::structure_bodies(&structure),
            None => Vec::new(),
        },
    };
    let book = id.clone();
    let counts = tokio::task::spawn_blocking(move || {
        docs.into_iter()
            .filter_map(|doc| super::canonical_word_count(&state, &book, &doc).map(|n| (doc, n)))
            .collect::<std::collections::BTreeMap<String, u64>>()
    })
    .await;
    match counts {
        Ok(counts) => (StatusCode::OK, Json(json!(counts))),
        Err(e) => {
            eprintln!("[books] book:{id}: word count worker failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "word counts could not be read" })),
            )
        }
    }
}

/// `GET /api/books/{id}/sections` (phase P, P7c): the manuscript's **included sections**
/// with their text, in reading order (`crate::manuscript::chapters`: nested scenes
/// included, excluded and cut ones not) — what export and beta read. The binder's client
/// searches and previews this rather than the top-level `/chapters` list, so a nested
/// scene is never hidden. A flat book answers exactly its chapter list. Read-only.
///
/// `?manuscript={id}` (P9a) reads that manuscript (404 when it is not a live one), and
/// `?manuscript=all` every manuscript's sections, manuscript by manuscript in the
/// project's order (each `sort_order` its place in its own manuscript). Absent: the
/// primary, as before.
pub async fn sections(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(id): Path<String>,
    axum::extract::Query(q): axum::extract::Query<super::beta::ManuscriptQuery>,
    axum::extract::Query(on): axum::extract::Query<super::UnreadableQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }
    let which = match q.manuscript.as_deref().map(str::trim) {
        Some("all") => None,
        m => Some(crate::manuscript::Which::param(m)),
    };
    let mut unreadable = super::OnUnreadable::param(on.unreadable.as_deref());
    match crate::manuscript::chapters(&state, &id, which, &mut unreadable).await {
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" }))),
        Ok(Some(chapters)) => (StatusCode::OK, Json(json!(Listed::mark(chapters, &unreadable.marked)))),
        Err(e) => {
            eprintln!("[books] book:{id}: sections: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "the manuscript could not be read" })),
            )
        }
    }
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

    // Archive first, delete second: the book's directory (repositories and images)
    // moves out of DATA_DIR, and copies of its canonical documents and checkpoint
    // history go beside it, so a deletion can be undone (phase F, F6). If the archive
    // cannot be made, nothing is deleted.
    let docs = match canonical_book_docs(&state, &id) {
        Ok(docs) => docs,
        Err(e) => {
            eprintln!("[books] book:{id}: not deleted, its documents cannot all be listed: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "the book could not be archived, so it was not deleted",
                    "detail": e,
                })),
            );
        }
    };
    let archive = match archive_book(&state, &id, &docs).await {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[books] book:{id}: not deleted, the archive could not be made: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "the book could not be archived, so it was not deleted",
                    "detail": e,
                })),
            );
        }
    };

    // Its beta links and what readers left through them, then the book's row. If either
    // fails the book stays, its directory put back and its documents untouched, and the
    // delete can be asked for again (a link already gone stays gone).
    let unlisted = match crate::beta_delete::delete_for_book(&state, &id).await {
        Ok(()) => state
            .rhype
            .exec(format!("Book.filter(.uuid == {}).delete()", quote(&id)))
            .await
            .map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    if let Err(e) = unlisted {
        eprintln!("[books] book:{id}: not deleted: {e}");
        tokio::task::spawn_blocking(move || archive.undo()).await.ok();
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "the book could not be deleted", "detail": e })),
        );
    }
    // After the row: a checkpoint that was pending or being recorded must find the
    // book gone, or it would recreate the history just deleted.
    crate::checkpoint::delete_book_history(&state, &id).await;
    // Its bodies' pending link-index work too: the book is gone (`note_index`).
    state.note_index.forget(&id);

    // Once git is frozen the canonical documents are the book, so they go with it
    // (their copies are in the archive).
    if !state.git_is_live() {
        delete_canonical_book(&state, &id, &docs).await;
    }
    println!(
        "[books] book:{id} deleted; archived at {}{}",
        archive.dest.display(),
        if archive.moved_repository() { " (with its repository)" } else { "" }
    );

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// A new book's canonical `book:` document, with no git repository behind it — how a
/// book is created once git is frozen (phase F, F6). Every field the API serves about a
/// book lives in it (title, description, typography, cover, calendar, span rule,
/// created date, chapter order, notes tree); `updated_at` comes from the documents'
/// manifests.
async fn create_canonical_book(
    state: &AppState,
    id: &str,
    title: &str,
    description: &str,
    now: &str,
) -> Result<(), String> {
    let input = plotweb_crdt::BookStructureInput {
        title: title.to_string(),
        description: description.to_string(),
        font_settings: None,
        cover_ref: None,
        created_at: now.to_string(),
        calendar: None,
        span_rule: None,
        chapters: Vec::new(),
        root_order: Vec::new(),
        children: std::collections::HashMap::new(),
        collapsed: Vec::new(),
        notes: Vec::new(),
    };
    let doc_id = format!("book:{id}");
    let lock = state.doc_locks.for_doc(&doc_id);
    let _guard = lock.lock().await;
    let crdt_dir = state.crdt_dir.clone();
    let book = id.to_string();
    tokio::task::spawn_blocking(move || crate::sync::apply_structure(&crdt_dir, &book, &input, &[]))
        .await
        .map_err(|e| format!("worker: {e}"))?
        .map(|_| ())
        .map_err(|e| format!("canonical structure: {e}"))
}

/// Remove a deleted book's canonical documents: its structure and every chapter and
/// note body it lists (phase F, F6). Bodies of chapters deleted earlier are orphans no
/// path reads and are left, as before.
/// The canonical documents that make up a book: its chapters and notes (as its
/// structure lists them) and the `book:` document itself, last.
///
/// A book with a `project:` document (phase P, P2) adds every body its project names,
/// trashed nodes' included (a restore would bring them back, so the archive keeps
/// them), and the project document itself, just before `book:` — the frozen rollback
/// copy, archived too. Keyed on the project document existing, not on the flag, so a
/// book flagged once and unflagged since still takes its project with it.
///
/// `Err` when the list cannot be complete — a project document that exists but cannot
/// be read, or a store error asking whether there is one: the delete is then refused
/// rather than archiving (and deleting) part of the book.
///
/// Only this book's bodies (`owners`): a body its structure names but another book owns
/// is neither archived nor deleted with it. One nobody owns yet is claimed for it first.
fn canonical_book_docs(state: &AppState, id: &str) -> Result<Vec<String>, String> {
    let book_doc = format!("book:{id}");
    let mut named: Vec<String> = Vec::new();
    if let Ok(Some(bytes)) = crate::sync::canonical_snapshot(&state.crdt_dir, &book_doc)
        && let Ok(structure) = plotweb_crdt::materialize_book_structure(&bytes)
    {
        named.extend(crate::owners::structure_bodies(&structure));
    }
    let project_doc = crate::projects::doc_id(id);
    let has_project = crate::sync::doc_exists(&state.crdt_dir, &project_doc)
        .map_err(|e| format!("{project_doc}: could not tell whether it exists: {e}"))?;
    if has_project {
        match crate::projects::load_blocking(&state.crdt_dir, id) {
            Ok(Some((project, _))) => {
                for body in crate::projects::bodies(&project).into_keys() {
                    if !named.contains(&body) {
                        named.push(body);
                    }
                }
            }
            Ok(None) => return Err(format!("{project_doc}: exists but has no readable snapshot")),
            Err(e) => return Err(format!("{project_doc}: its bodies cannot be listed: {e}")),
        }
    }
    let mut docs = Vec::with_capacity(named.len() + 2);
    for body in named {
        match crate::owners::claim(&state.crdt_dir, &body, id, "delete") {
            Ok(true) => docs.push(body),
            Ok(false) => eprintln!("[owners] {body}: named by book {id} but owned by another book; left alone"),
            Err(e) => return Err(format!("{body}: {e}")),
        }
    }
    if has_project {
        docs.push(project_doc);
    }
    docs.push(book_doc);
    Ok(docs)
}

/// Make a deleted book's archive (see [`crate::f6::BookArchive`]): move its directory,
/// copy its canonical documents (each under its lock) and checkpoint history. On any
/// failure everything is put back and nothing has been deleted.
async fn archive_book(
    state: &AppState,
    id: &str,
    docs: &[String],
) -> Result<crate::f6::BookArchive, String> {
    let data_dir = state.books.base_dir().clone();
    let root = state.storage.archive_root().to_path_buf();
    let book = id.to_string();
    let archive = tokio::task::spawn_blocking(move || crate::f6::BookArchive::begin(&data_dir, &root, &book))
        .await
        .map_err(|e| format!("archive worker failed: {e}"))??;
    let archive = std::sync::Arc::new(archive);
    let result: Result<(), String> = async {
        for doc in docs.iter().cloned() {
            let lock = state.doc_locks.for_doc(&doc);
            let _guard = lock.lock().await;
            let a = archive.clone();
            let crdt_dir = state.crdt_dir.clone();
            tokio::task::spawn_blocking(move || a.copy_doc(&crdt_dir, &doc))
                .await
                .map_err(|e| format!("archive worker failed: {e}"))??;
        }
        let rows: Vec<serde_json::Value> = crate::checkpoint::list(state, id)
            .await
            .into_iter()
            .map(|c| {
                json!({
                    "id": c.id, "at": c.at, "label": c.label, "kind": c.kind, "snapshot": c.snapshot,
                    "manuscript_id": c.manuscript,
                })
            })
            .collect();
        let rows = json!({ "book_id": id, "checkpoints": rows });
        let a = archive.clone();
        let crdt_dir = state.crdt_dir.clone();
        let book = id.to_string();
        tokio::task::spawn_blocking(move || {
            a.copy_history(&crdt_dir, &book, &rows)?;
            a.sync()
        })
        .await
        .map_err(|e| format!("archive worker failed: {e}"))?
    }
    .await;
    let archive = std::sync::Arc::try_unwrap(archive).map_err(|_| "archive still in use".to_string())?;
    match result {
        Ok(()) => Ok(archive),
        Err(e) => {
            tokio::task::spawn_blocking(move || archive.undo()).await.ok();
            Err(e)
        }
    }
}

async fn delete_canonical_book(state: &AppState, id: &str, docs: &[String]) {
    for doc in docs.iter().cloned() {
        let lock = state.doc_locks.for_doc(&doc);
        let _guard = lock.lock().await;
        let crdt_dir = state.crdt_dir.clone();
        let d = doc.clone();
        match tokio::task::spawn_blocking(move || crate::sync::delete_doc(&crdt_dir, &d)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("[books] {doc}: could not remove the canonical copy: {e}"),
            Err(e) => eprintln!("[books] {doc}: remove worker failed: {e}"),
        }
    }
    // Its owner records and project seed record go with the documents.
    let crdt_dir = state.crdt_dir.clone();
    let (book, docs) = (id.to_string(), docs.to_vec());
    let released = tokio::task::spawn_blocking(move || {
        crate::owners::release(&crdt_dir, &book, &docs)?;
        crate::sync::store_delete(&crdt_dir, &crate::projects::seed_key(&book)).map_err(|e| e.to_string())
    })
    .await;
    match released {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("[books] book:{id}: owner records not all removed: {e}"),
        Err(e) => eprintln!("[books] book:{id}: owner release worker failed: {e}"),
    }
}

/// A cut-over book as the API serves it, from its canonical structure and the
/// manifests of its documents (phase F, F3).
///
/// - Word count: the sum of the cached counts of the bodies of the manuscript's
///   **included** sections (phase P, P5: nothing excluded, in the trash or outside
///   the manuscript counts; a flat book's sections are its chapters), falling back to
///   git's count for a chapter the store has no body for.
/// - Chapter count: [`chapter_count`].
/// - `updated_at`: the latest change to the book's structure or to any of those bodies.
///   Git reported `book.json`'s mtime, which a chapter edit never touched, so a book
///   being written in looked untouched on the dashboard; this is what "edited" means.
/// - `created_at`: the structure's own record of it.
///
/// `git` is only a fallback, so a book git has no copy of is still served whole.
pub(crate) async fn canonical_book(
    state: &crate::AppState,
    id: String,
    read: &crate::manuscript::Read,
    git: Option<plotweb_git::BookData>,
) -> Book {
    let structure = &read.structure;
    let mut git_chapters: Option<Vec<plotweb_git::ChapterData>> = None;
    let mut word_count: u64 = 0;
    // The structure's own document: the project for a project-backed book (phase P,
    // P2), whose frozen `book:` copy stops moving once the project exists.
    let book_doc = format!("book:{id}");
    let mut updated_at = if state.is_project_book(&id) {
        let (created, updated) = super::canonical_times(state, &id, &crate::projects::doc_id(&id));
        // Making the project (the migration's write, not the author's) is not an edit:
        // until it changes, the structure was last edited when its `book:` copy was.
        if created.is_some() && created == updated {
            super::canonical_times(state, &id, &book_doc).1.or(updated)
        } else {
            updated
        }
    } else {
        super::canonical_times(state, &id, &book_doc).1
    };
    for (chapter_id, doc_id) in crate::manuscript::body_docs(&read.view) {
        word_count += match super::canonical_word_count(state, &id, &doc_id) {
            Some(count) => count,
            // Git's count, while it is live, for a chapter's own body only.
            None if doc_id != format!("chapter:{chapter_id}") => 0,
            None => {
                if git_chapters.is_none() {
                    git_chapters = Some(match state.live_git() {
                        Some(git) => git.list_chapters(&id).await.unwrap_or_default(),
                        None => Vec::new(),
                    });
                }
                git_chapters
                    .as_ref()
                    .and_then(|all| all.iter().find(|c| c.id == chapter_id))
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
    // Decision Q5 (P7; every book since P7d): a note edit counts as an edit. Every live
    // body outside the manuscript's included sections (notes, chapter-local notes, cut
    // text parked in place); nothing in the trash.
    let counted: std::collections::BTreeSet<String> =
        crate::manuscript::body_docs(&read.view).into_iter().map(|(_, doc)| doc).collect();
    let mut others: Vec<String> =
        read.view.tree.live_nodes().into_iter().filter_map(|placed| placed.record.body.clone()).collect();
    if read.view.notes_left_out {
        // A refused migration's tree holds the chapters only.
        others.extend(read.structure.note_titles.keys().map(|note| format!("note:{note}")));
    }
    for doc_id in others.iter().filter(|doc| !counted.contains(*doc)) {
        if let (_, Some(changed)) = super::canonical_times(state, &id, doc_id)
            && updated_at.as_ref().is_none_or(|u| &changed > u)
        {
            updated_at = Some(changed);
        }
    }
    let (manuscripts, note_count) = project_card(state, &id, read, word_count);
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
        chapter_count: Some(chapter_count(read)),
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
        // Read after `cutover_structure` served this structure, so a project-backed
        // book has been ensured (and verified) by then.
        model: crate::projects::model_of(state, &id),
        manuscripts: Some(manuscripts),
        note_count: Some(note_count),
        binder: state.is_binder_book(&id).then_some(true),
        id,
    }
}

/// How many chapters the manuscript has, for the dashboard card: its included sections
/// at the level named "Chapter", wherever they sit, so a manuscript of parts does not
/// count its parts. A level stack with no such level counts its top-level list, as a
/// flat book's always was.
fn chapter_count(read: &crate::manuscript::Read) -> i64 {
    chapters_in(&read.view, read.structure.chapters.len())
}

/// [`chapter_count`] of the manuscript `view` reads, by its own level stack; `top` is
/// what a stack with no "Chapter" level counts (its top-level list).
fn chapters_in(view: &plotweb_crdt::project::ManuscriptView, top: usize) -> i64 {
    let level = view.levels.iter().position(|l| l.trim().eq_ignore_ascii_case("chapter"));
    match level {
        Some(i) => view.sections().iter().filter(|s| s.depth > 0 && s.heading == i + 1).count() as i64,
        None => top as i64,
    }
}

/// A book with no tree (git's, before cutover): how many notes its live repository
/// holds, `None` when that cannot be read.
async fn git_note_count(state: &crate::AppState, id: &str) -> Option<u64> {
    let git = state.live_git()?;
    git.list_notes(id).await.ok().map(|(notes, _)| notes.len() as u64)
}

/// A book with no tree (git's, before cutover) as the one manuscript it is.
fn one_manuscript(id: &str, title: &str, word_count: u64, chapters: usize) -> Option<Vec<ManuscriptSummary>> {
    Some(vec![ManuscriptSummary {
        id: id.to_string(),
        title: title.to_string(),
        word_count,
        chapter_count: Some(chapters as u64),
    }])
}

/// What the dashboard's project card shows beyond the book fields (phase P, P6): the
/// project's manuscripts in its order, each with its included word count, and how many
/// notes it holds.
///
/// `primary_words` is the primary manuscript's count as [`canonical_book`] computed it
/// (git fallback included), so a one-manuscript project's only manuscript reads exactly
/// the book's `word_count`. Another manuscript (none exists before P9) counts the
/// cached counts of its included bodies, owner-checked like every count.
///
/// A `book:`-served book's tree is the one its project would have ([`ManuscriptView`]):
/// one manuscript, its root the book's id. Notes are the live nodes under the notes
/// root, recovered orphans included (they are shown there); a `book:`-served book whose
/// notes its tree could not hold (a migration refusal, read chapters only:
/// `ManuscriptView::notes_left_out`) counts its legacy notes.
///
/// [`ManuscriptView`]: plotweb_crdt::project::ManuscriptView
fn project_card(
    state: &crate::AppState,
    id: &str,
    read: &crate::manuscript::Read,
    primary_words: u64,
) -> (Vec<ManuscriptSummary>, u64) {
    let view = &read.view;
    let tree = &view.tree;
    // Each manuscript read with its own settings (P9a: its own level stack counts its
    // chapters; words do not depend on it).
    let manuscripts = read
        .manuscripts()
        .iter()
        .map(|m| {
            let root = m.manuscript.clone().unwrap_or_default();
            let (word_count, chapter_count) = if view.manuscript.as_ref() == Some(&root) {
                (primary_words, chapter_count(read))
            } else {
                let words = crate::manuscript::body_docs(m)
                    .iter()
                    .map(|(_, doc)| super::canonical_word_count(state, id, doc).unwrap_or(0))
                    .sum();
                (words, chapters_in(m, tree.children(root.as_str()).len()))
            };
            ManuscriptSummary {
                id: root.0.clone(),
                title: crate::manuscript::title_of(m, &read.structure),
                word_count,
                chapter_count: Some(chapter_count.max(0) as u64),
            }
        })
        .collect();
    (manuscripts, note_count(read))
}

/// How many notes the project holds: live nodes under the notes root, recovered
/// orphans included (they are shown there).
pub(crate) fn note_count(read: &crate::manuscript::Read) -> u64 {
    let tree = &read.view.tree;
    let notes = tree
        .live_nodes()
        .filter(|placed| {
            tree.root_of(placed.record.id.as_str())
                .is_some_and(|root| root.as_str() == plotweb_common::tree::NOTES_ROOT)
        })
        .count();
    // A tree read chapters-only (a refused migration) holds no notes at all: the book's
    // own note list is the count, never a guess from an empty tree.
    let notes = if read.view.notes_left_out { read.structure.note_titles.len() } else { notes };
    notes as u64
}
