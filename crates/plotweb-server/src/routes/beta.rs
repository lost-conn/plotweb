use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::link_limit::Limit;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use tower_sessions::Session;

use crate::auth::AuthSession;
use crate::beta_limits::{Change, Refused};
use crate::rhype::{quote, Fields, RhypeObject};
use crate::routes::verify_book_ownership;
use crate::ws::WsMessage;
use crate::AppState;

/// Rewrite a stored cover URL (`/api/books/{id}/images/{file}`) to the
/// token-scoped path (`/api/beta/{token}/images/{file}`) so beta readers and
/// non-owner viewers can fetch it without the owner-only ACL rejecting them.
fn rewrite_cover_for_beta(cover: Option<String>, token: &str) -> Option<String> {
    let url = cover?;
    if let Some(rest) = url.strip_prefix("/api/books/") {
        if let Some(idx) = rest.find("/images/") {
            let filename = &rest[idx + "/images/".len()..];
            if !filename.is_empty() && !filename.contains('/') {
                return Some(format!("/api/beta/{}/images/{}", token, filename));
            }
        }
    }
    Some(url)
}

/// Resolve an optional username to its user UUID. Returns `Ok(None)` for an
/// absent/blank username, `Ok(Some(uuid))` when found, else the refusal: 400 when a
/// non-blank username matches no user, 500 when that could not be looked up.
async fn resolve_username(state: &AppState, username: Option<&str>) -> Result<Option<String>, LinkReply> {
    let Some(name) = username else { return Ok(None) };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match state
        .rhype
        .find_one(format!("User.filter(.username == {}).limit(1)", quote(trimmed)))
        .await
    {
        Ok(Some(u)) => Ok(u.string("uuid")),
        Ok(None) => Err(refused(StatusCode::BAD_REQUEST, "user not found")),
        Err(e) => {
            eprintln!("[beta] a username could not be looked up: {e}");
            Err(refused(StatusCode::INTERNAL_SERVER_ERROR, "could not look up this username"))
        }
    }
}

/// Look up the author's email (and book title) for a book, for notifications.
async fn author_email_and_title(state: &AppState, book_id: &str) -> Option<(String, String)> {
    let book = state
        .rhype
        .find_one(format!("Book.filter(.uuid == {}).limit(1)", quote(book_id)))
        .await
        .ok()
        .flatten()?;
    let title = book.string("title").unwrap_or_default();
    let owner_id = book.string("user_id")?;
    let user = state
        .rhype
        .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(&owner_id)))
        .await
        .ok()
        .flatten()?;
    let email = user.string("email")?;
    Some((email, title))
}

/// `?manuscript=` on the author's reading routes (P9a): absent or empty is the primary.
#[derive(Debug, Default, serde::Deserialize)]
pub struct ManuscriptQuery {
    #[serde(default)]
    pub manuscript: Option<String>,
}

// ── Beta Link CRUD (authenticated, book owner) ──────────────────────────────

pub async fn list_links(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    if let Err(e) = crate::beta_limits::refresh(&state, &book_id).await {
        eprintln!("[beta] book {book_id}: its links' limits could not be kept up: {e}");
    }
    let mut rows = state
        .rhype
        .find(format!("BetaLink.filter(.book_id == {})", quote(&book_id)))
        .await
        .unwrap_or_default();
    rows.sort_by(|a, b| b.string("created_at").cmp(&a.string("created_at")));

    let downloads = crate::beta_downloads::allowed_in(&state.db, &book_id).await;
    let mut links: Vec<BetaReaderLink> = Vec::new();
    // What the live links read, by the manuscript named on them.
    let mut outlines = std::collections::HashMap::new();
    for row in rows {
        let limit = told_limit(&state, &row, &mut outlines).await;
        // LEFT JOIN users → username (only if a user is attached).
        let link_user_id = row.string("user_id");
        let username = match &link_user_id {
            Some(uid) => state
                .rhype
                .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(uid)))
                .await
                .ok()
                .flatten()
                .and_then(|u| u.string("username")),
            None => None,
        };
        let id = row.string("uuid").unwrap_or_default();
        links.push(BetaReaderLink {
            allow_downloads: downloads.contains(&id),
            limit,
            id,
            book_id: row.string("book_id").unwrap_or_default(),
            token: row.string("token").unwrap_or_default(),
            reader_name: row.string("reader_name").unwrap_or_default(),
            max_chapter_index: row.i64("max_chapter_index"),
            active: row.bool("active").unwrap_or(false),
            created_at: row.string("created_at").unwrap_or_default(),
            pinned_commit: row.string("pinned_commit"),
            user_id: link_user_id,
            username,
            manuscript_id: Some(manuscript_of(&row)).filter(|m| !m.is_empty()),
        });
    }

    (StatusCode::OK, Json(serde_json::to_value(links).unwrap()))
}

/// How far a link reads, in its manuscript's words ([`crate::beta_limits::told`]).
async fn told_limit(
    state: &AppState,
    row: &RhypeObject,
    outlines: &mut std::collections::HashMap<String, Option<crate::beta_limits::Outline>>,
) -> Option<LinkLimit> {
    row.i64("max_chapter_index")?;
    let read = async || {
        crate::beta_frozen::link_outline(state, row).await.unwrap_or_else(|e| {
            eprintln!("[beta] link {}: {e}", row.str("uuid").unwrap_or_default());
            None
        })
    };
    if row.str("pinned_commit").is_some_and(|p| !p.is_empty()) {
        return crate::beta_limits::told(state, row, read().await.as_ref()).await;
    }
    let manuscript = manuscript_of(row);
    if !outlines.contains_key(&manuscript) {
        outlines.insert(manuscript.clone(), read().await);
    }
    crate::beta_limits::told(state, row, outlines[&manuscript].as_ref()).await
}

/// `GET /api/books/{id}/beta-links/{link}/outline`: where the link's reader can be made to
/// stop, in what the link reads (a pinned one's copy). Owner only.
pub async fn link_outline(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, link_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return refused(StatusCode::NOT_FOUND, "book not found");
    }
    let filter = format!("BetaLink.filter(.uuid == {} && .book_id == {}).limit(1)", quote(&link_id), quote(&book_id));
    let outline = match state.rhype.find_one(filter).await {
        Ok(Some(row)) => crate::beta_frozen::link_outline(&state, &row).await,
        Ok(None) => return refused(StatusCode::NOT_FOUND, "link not found"),
        Err(e) => Err(e.to_string()),
    };
    match outline {
        Ok(Some(outline)) => (StatusCode::OK, Json(json!(outline.choices()))),
        Ok(None) => refused(StatusCode::CONFLICT, "this link's manuscript is not available right now"),
        Err(e) => {
            eprintln!("[beta] link {link_id}: {e}");
            refused(StatusCode::INTERNAL_SERVER_ERROR, "the chapters could not be read")
        }
    }
}

const NOT_THERE: &str = "The chapter to stop at is not on the server yet, or not in the manuscript any more. \
     Try again in a moment, or choose another.";

pub async fn create_link(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<CreateBetaLinkRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    if req.reader_name.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "reader_name is required" })));
    }

    // The manuscript it reads (P9a), stored on the link so it never moves by itself:
    // the one named (one that is not a live manuscript of the book is refused, never
    // read as the primary), else the one the author's surfaces show now (an older
    // client names none).
    let named = req.manuscript_id.as_deref().map(str::trim).filter(|m| !m.is_empty());
    if let Some(m) = named
        && crate::beta_frozen::manuscript_gone(&state, &book_id, m).await
    {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" })));
    }
    let manuscript_id = match named {
        Some(m) => Some(m.to_string()),
        None => crate::beta_frozen::default_root(&state, &book_id).await,
    };
    let manuscript_id = manuscript_id.as_deref();
    let which = crate::manuscript::Which::param(manuscript_id);
    if let Some(pc) = req.pinned_commit.as_deref()
        && let Some(refusal) = git_pin_refused(&state, &book_id, pc, manuscript_id.unwrap_or_default()).await
    {
        return refusal;
    }

    // Everything that can refuse is asked before a copy is frozen.
    let resolved_user_id = match resolve_username(&state, req.username.as_deref()).await {
        Ok(uid) => uid,
        Err(refusal) => return refusal,
    };
    let resolved_username = if resolved_user_id.is_some() {
        req.username.as_ref().map(|u| u.trim().to_string())
    } else {
        None
    };

    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    // Pinning freezes a copy of the book for this link (F4): "HEAD" means the book
    // as it is now; anything else is a git commit (the pre-F4 API).
    let not_pinned = |e: String| {
        eprintln!("[beta] could not pin a new link for book {book_id}: {e}");
        refused(StatusCode::INTERNAL_SERVER_ERROR, "could not pin this version")
    };
    let frozen = match req.pinned_commit.as_deref() {
        None => None,
        Some(pc) => match crate::beta_frozen::prepare_pin(&state, &book_id, which, pc).await {
            Ok(frozen) => Some(frozen),
            Err(e) => return not_pinned(e),
        },
    };
    let limit = match req.limit_node.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        None => None,
        Some(node) => {
            let outline = match &frozen {
                Some(frozen) => Ok(Some(frozen.outline.clone())),
                None => crate::manuscript::outline(&state, &book_id, which).await,
            };
            let made = match outline {
                Ok(Some(outline)) => Change::of_new(&book_id, &id, &outline, node),
                Ok(None) => Err(Refused::NotThere),
                Err(e) => Err(Refused::Failed(e)),
            };
            match made {
                Ok(change) => Some(change),
                Err(Refused::NotThere) => return refused(StatusCode::UNPROCESSABLE_ENTITY, NOT_THERE),
                Err(Refused::Failed(e)) => {
                    eprintln!("[beta] a new link for book {book_id}: {e}");
                    return refused(StatusCode::INTERNAL_SERVER_ERROR, "failed to create link");
                }
            }
        }
    };
    let max_chapter_index = limit.as_ref().map_or(req.max_chapter_index, |l| l.count);
    let pinned_commit = match frozen {
        None => None,
        Some(frozen) => {
            let marker = frozen.marker.clone();
            if let Err(e) = crate::beta_frozen::store_frozen(&state, &id, frozen).await {
                return not_pinned(e);
            }
            Some(marker)
        }
    };

    let fields = Fields::new()
        .str("uuid", &id)
        .str("book_id", &book_id)
        .str("token", &token)
        .str("reader_name", req.reader_name.trim())
        .opt_int("max_chapter_index", max_chapter_index)
        .bool("active", true)
        .opt_str("pinned_commit", pinned_commit.as_deref())
        .opt_str("user_id", resolved_user_id.as_deref())
        .opt_str("manuscript_id", manuscript_id)
        .str("created_at", &now)
        .render();

    // Before the link: rows no link names are never read.
    let made = async {
        // Not between a link's row and its limit's: `refresh` drops one with no link.
        let _writes = crate::beta_frozen::LINK_WRITES.lock().await;
        crate::beta_downloads::set(&state.db, &book_id, &id, req.allow_downloads).await.map_err(|e| e.to_string())?;
        if let Some(limit) = &limit {
            limit.begin(&state).await?;
        }
        state.rhype.create(format!("BetaLink.create({fields})")).await.map(|_| ()).map_err(|e| e.to_string())
    };
    if let Err(e) = made.await {
        eprintln!("Failed to create beta link: {e}");
        let _ = crate::beta_downloads::forget(&state.db, &id).await;
        let _ = crate::beta_limits::forget(&state.db, &id).await;
        if pinned_commit.is_some() {
            crate::beta_frozen::delete_frozen(&state, &id).await;
        }
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to create link" })),
        );
    }

    // As `list_links` gives it.
    let row = RhypeObject {
        id: 0,
        fields: [
            ("uuid", json!(id)),
            ("book_id", json!(book_id)),
            ("max_chapter_index", json!(max_chapter_index)),
            ("pinned_commit", json!(pinned_commit)),
            ("manuscript_id", json!(manuscript_id)),
        ]
        .map(|(key, value)| (key.to_string(), value))
        .into_iter()
        .collect(),
    };
    let limit = told_limit(&state, &row, &mut Default::default()).await;
    let link = BetaReaderLink {
        id,
        book_id,
        token,
        reader_name: req.reader_name.trim().to_string(),
        max_chapter_index,
        limit,
        active: true,
        created_at: now,
        pinned_commit,
        user_id: resolved_user_id,
        username: resolved_username,
        manuscript_id: manuscript_id.map(str::to_string),
        allow_downloads: req.allow_downloads,
    };

    (StatusCode::CREATED, Json(serde_json::to_value(link).unwrap()))
}

/// An update's body as the patch it means.
///
/// Clients from before [`UpdateBetaLinkRequest`] left unchanged fields out (desktop 0.2.0,
/// a tab not reloaded since) send all five every time, `null` for unchanged. A `null`
/// `reader_name` or `active` marks such a body, since neither can be cleared. Its `null`
/// username and pin are then "unchanged": its dialog writes an unpin or a detach the same
/// way, and doing neither keeps the link tied to its account and its frozen copy. Its
/// pause toggle (no `reader_name`) says nothing about the chapter limit either; its dialog
/// save always does, so `null` there is "all chapters".
fn update_patch(body: serde_json::Value) -> serde_json::Result<UpdateBetaLinkRequest> {
    let is_null = |key: &str| body.get(key).is_some_and(serde_json::Value::is_null);
    let no_name = is_null("reader_name");
    let full_form = no_name || is_null("active");
    let mut req: UpdateBetaLinkRequest = serde_json::from_value(body)?;
    if full_form {
        req.username = req.username.filter(Option::is_some);
        req.pinned_commit = req.pinned_commit.filter(Option::is_some);
    }
    if no_name {
        req.max_chapter_index = req.max_chapter_index.filter(Option::is_some);
    }
    Ok(req)
}

/// A reply to a change of an existing link.
type LinkReply = (StatusCode, Json<serde_json::Value>);

fn refused(status: StatusCode, error: &str) -> LinkReply {
    (status, Json(json!({ "error": error })))
}

pub async fn update_link(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, link_id)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return refused(StatusCode::NOT_FOUND, "book not found");
    }
    let req = match update_patch(body) {
        Ok(req) => req,
        Err(e) => return refused(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()),
    };
    if req.reader_name.as_deref().is_some_and(|name| name.trim().is_empty()) {
        return refused(StatusCode::BAD_REQUEST, "reader_name is required");
    }
    // In a task of its own: a client that hangs up never stops a change halfway between
    // the link's row and its frozen copy.
    tokio::spawn(apply_update(state, book_id, link_id, req))
        .await
        .unwrap_or_else(|e| {
            eprintln!("[beta] link update failed: {e}");
            refused(StatusCode::INTERNAL_SERVER_ERROR, "could not save the link")
        })
}

/// Change a link of `book_id`. Everything that can refuse is asked first; then the row
/// and the frozen copy are written in an order that never leaves a pinned link without
/// a copy, nor loses the copy of one still pinned:
///
/// - **first pin**: the copy, then the row (a copy no row names is never read);
/// - **re-pin**: the row, then the copy, which is replaced atomically (and the row put
///   back if it cannot be), so the old copy stands until the new one is whole;
/// - **unpin**: the row, then the copy is dropped.
///
/// How far it reads has an order of its own round these ([`Change`]).
///
/// The download setting, in a store of its own, is written last: nothing above it can
/// then be refused.
async fn apply_update(
    state: AppState,
    book_id: String,
    link_id: String,
    req: UpdateBetaLinkRequest,
) -> LinkReply {
    let _writes = crate::beta_frozen::LINK_WRITES.lock().await;
    let downloads = req.allow_downloads;
    let reply = apply_row_update(&state, &book_id, &link_id, req).await;
    if let Some(allow) = downloads
        && reply.0.is_success()
        && let Err(e) = crate::beta_downloads::set(&state.db, &book_id, &link_id, allow).await
    {
        eprintln!("[beta] link {link_id}: could not save whether it allows downloads: {e}");
        return refused(StatusCode::INTERNAL_SERVER_ERROR, "could not save whether downloads are allowed");
    }
    reply
}

/// [`apply_update`]'s row and frozen copy. Under [`crate::beta_frozen::LINK_WRITES`].
async fn apply_row_update(
    state: &AppState,
    book_id: &str,
    link_id: &str,
    req: UpdateBetaLinkRequest,
) -> LinkReply {
    let failed = || refused(StatusCode::INTERNAL_SERVER_ERROR, "could not save the link");
    let filter = format!(
        "BetaLink.filter(.uuid == {} && .book_id == {})",
        quote(link_id),
        quote(book_id)
    );
    let row = match state.rhype.find_one(format!("{filter}.limit(1)")).await {
        Ok(Some(row)) => row,
        Ok(None) => return refused(StatusCode::NOT_FOUND, "link not found"),
        Err(e) => {
            eprintln!("[beta] link {link_id}: could not be read: {e}");
            return failed();
        }
    };

    // The change, and what puts the row back as it was.
    let mut fields = Fields::new();
    let mut undo = Fields::new();
    let mut any = false;
    let old_str = |fields: Fields, key: &str| match row.str(key) {
        Some(v) => fields.str(key, v),
        None => fields.null(key),
    };

    if let Some(name) = &req.reader_name {
        fields = fields.str("reader_name", name.trim());
        undo = old_str(undo, "reader_name");
        any = true;
    }
    if let Some(active) = req.active {
        fields = fields.bool("active", active);
        undo = undo.bool("active", row.bool("active").unwrap_or(false));
        any = true;
    }
    if let Some(ref username_opt) = req.username {
        let resolved_user_id = match resolve_username(state, username_opt.as_deref()).await {
            Ok(uid) => uid,
            Err(refusal) => return refusal,
        };
        fields = match resolved_user_id {
            Some(uid) => fields.str("user_id", &uid),
            None => fields.null("user_id"),
        };
        undo = old_str(undo, "user_id");
        any = true;
    }

    // The new copy, rendered but not stored, and whether it replaces one the link reads.
    let mut pin = None;
    let mut replaces = false;
    let mut unpin = false;
    match req.pinned_commit.as_ref().map(Option::as_deref) {
        None => {}
        Some(None) => {
            fields = fields.null("pinned_commit");
            undo = old_str(undo, "pinned_commit");
            unpin = true;
            any = true;
        }
        Some(Some(pc)) => {
            // A pin freezes the link's own manuscript (P9a; a link with none: the stored
            // primary, never a fallback).
            let manuscript_id =
                match crate::beta_frozen::link_root(state, book_id, &manuscript_of(&row), true).await {
                    crate::beta_frozen::LinkRoot::Reads(root) => root,
                    // Not expected for a pin (never paused), but never a panic.
                    crate::beta_frozen::LinkRoot::Paused => {
                        return refused(
                            StatusCode::CONFLICT,
                            "this link's manuscript is not available right now",
                        );
                    }
                };
            if let Some(refusal) = git_pin_refused(state, book_id, pc, &manuscript_id).await {
                return refusal;
            }
            let which = crate::beta_frozen::link_manuscript(&manuscript_id);
            let frozen = match crate::beta_frozen::prepare_pin(state, book_id, which, pc).await {
                Ok(frozen) => frozen,
                Err(e) => {
                    eprintln!("[beta] link {link_id}: could not pin: {e}");
                    return refused(StatusCode::INTERNAL_SERVER_ERROR, "could not pin this version");
                }
            };
            if row.str("pinned_commit").is_some_and(|p| !p.is_empty()) {
                replaces = match crate::beta_frozen::has_frozen(state, link_id).await {
                    Ok(there) => there,
                    Err(e) => {
                        eprintln!("[beta] link {link_id}: could not look for its copy: {e}");
                        return failed();
                    }
                };
            }
            fields = fields.str("pinned_commit", &frozen.marker);
            undo = old_str(undo, "pinned_commit");
            pin = Some(frozen);
            any = true;
        }
    }

    // How far it reads, on the text it will read.
    let node = req.limit_node.as_deref();
    let limit = Change::of_request(state, &row, node, req.max_chapter_index, pin.is_some() || unpin, async || {
        if let Some(frozen) = &pin {
            return Ok(Some(frozen.outline.clone()));
        }
        if unpin {
            return crate::beta_frozen::live_outline(state, book_id, &manuscript_of(&row)).await;
        }
        crate::beta_frozen::link_outline(state, &row).await
    });
    let limit = match limit.await {
        Ok(limit) => limit,
        Err(Refused::NotThere) => return refused(StatusCode::UNPROCESSABLE_ENTITY, NOT_THERE),
        Err(Refused::Failed(e)) => {
            eprintln!("[beta] link {link_id}: its limit could not be read: {e}");
            return failed();
        }
    };
    let Some(limit) = limit else {
        return if any { write_row(state, &filter, link_id, fields, undo, pin, replaces, unpin).await } else { ok() };
    };
    if let Err(e) = limit.begin(state).await {
        eprintln!("[beta] link {link_id}: its limit could not be saved: {e}");
        return failed();
    }
    fields = match limit.count {
        Some(count) => fields.int("max_chapter_index", count),
        None => fields.null("max_chapter_index"),
    };
    let reply = write_row(state, &filter, link_id, fields, undo, pin, replaces, unpin).await;
    if reply.0.is_success() {
        limit.settle(state).await;
    } else {
        limit.undo(state).await;
    }
    reply
}

fn ok() -> LinkReply {
    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// [`apply_row_update`]'s writes: `fields` on the row, and its copy in the order
/// [`apply_update`] says; `undo` puts the row back.
#[allow(clippy::too_many_arguments)]
async fn write_row(
    state: &AppState,
    filter: &str,
    link_id: &str,
    fields: Fields,
    undo: Fields,
    mut pin: Option<crate::beta_frozen::Frozen>,
    replaces: bool,
    unpin: bool,
) -> LinkReply {
    let failed = || refused(StatusCode::INTERNAL_SERVER_ERROR, "could not save the link");

    // A first pin's copy goes in before the row says the link is pinned.
    if !replaces && let Some(frozen) = pin.take() {
        if let Err(e) = crate::beta_frozen::store_frozen(state, link_id, frozen).await {
            eprintln!("[beta] link {link_id}: could not pin: {e}");
            return refused(StatusCode::INTERNAL_SERVER_ERROR, "could not pin this version");
        }
        if let Err(e) = state.rhype.exec(format!("{filter}.update({})", fields.render())).await {
            eprintln!("[beta] link {link_id}: could not be saved: {e}");
            // A pin from before F4 with no copy goes back to being read from git.
            crate::beta_frozen::delete_frozen(state, link_id).await;
            return failed();
        }
        return ok();
    }

    if let Err(e) = state.rhype.exec(format!("{filter}.update({})", fields.render())).await {
        eprintln!("[beta] link {link_id}: could not be saved: {e}");
        return failed();
    }
    if let Some(frozen) = pin
        && let Err(e) = crate::beta_frozen::store_frozen(state, link_id, frozen).await
    {
        eprintln!("[beta] link {link_id}: could not pin again: {e}");
        if let Err(e) = state.rhype.exec(format!("{filter}.update({})", undo.render())).await {
            eprintln!("[beta] link {link_id}: could not be put back: {e}");
        }
        return refused(StatusCode::INTERNAL_SERVER_ERROR, "could not pin this version");
    }
    if unpin {
        crate::beta_frozen::delete_frozen(state, link_id).await;
    }

    ok()
}

pub async fn delete_link(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, link_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    // In a task of its own, as an update: a client that hangs up leaves nothing half done.
    let link = link_id.clone();
    let deleted = tokio::spawn(async move { crate::beta_delete::delete_link(&state, &book_id, &link).await })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(e) = deleted {
        eprintln!("[beta] link {link_id}: could not be deleted: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "could not delete the link" })),
        );
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

// ── Public Reader Endpoints (token-based, no auth) ──────────────────────────

/// Fetch a beta link by token. Returns the row only if it exists.
async fn link_by_token(state: &AppState, token: &str) -> Option<RhypeObject> {
    state
        .rhype
        .find_one(format!("BetaLink.filter(.token == {}).limit(1)", quote(token)))
        .await
        .ok()
        .flatten()
}

/// A link a reader may use now, and how far it reads.
pub(crate) struct OpenLink {
    row: RhypeObject,
    pub limit: Limit,
}

impl std::ops::Deref for OpenLink {
    type Target = RhypeObject;

    fn deref(&self) -> &RhypeObject {
        &self.row
    }
}

/// A link a reader may use now: found, active, and (a live link on a manuscript other
/// than the primary) its manuscript not in the trash. A paused link answers like a
/// deactivated one, with its own words, until the manuscript is restored (P9a, Q9).
pub(crate) async fn open_link(
    state: &AppState,
    token: &str,
) -> Result<OpenLink, LinkReply> {
    let Some(mut link) = link_by_token(state, token).await else {
        return Err((StatusCode::NOT_FOUND, Json(json!({ "error": "link not found" }))));
    };
    if !link.bool("active").unwrap_or(false) {
        return Err((StatusCode::FORBIDDEN, Json(json!({ "error": "this link has been deactivated" }))));
    }
    let book_id = link.string("book_id").unwrap_or_default();
    let pinned = link.string("pinned_commit").is_some_and(|p| !p.is_empty());
    match crate::beta_frozen::link_root(state, &book_id, &manuscript_of(&link), pinned).await {
        // The opened row carries the manuscript it reads, resolved (an empty field is
        // the stored primary), for every route after this to read by name.
        crate::beta_frozen::LinkRoot::Reads(root) => {
            link.fields.insert("manuscript_id".to_string(), serde_json::Value::String(root));
            let limit = crate::beta_limits::of(state, &link).await;
            Ok(OpenLink { row: link, limit })
        }
        crate::beta_frozen::LinkRoot::Paused => Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": plotweb_common::MANUSCRIPT_PAUSED })),
        )),
    }
}

/// A git version (F4's pre-checkpoint pin, anything but `HEAD`) holds the primary
/// manuscript only: refused for a link on any other (P9a).
async fn git_pin_refused(
    state: &AppState,
    book_id: &str,
    pinned: &str,
    root: &str,
) -> Option<(StatusCode, Json<serde_json::Value>)> {
    if pinned.eq_ignore_ascii_case("HEAD") || crate::beta_frozen::is_stored_primary(state, book_id, root).await {
        return None;
    }
    Some((
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": "a version from before checkpoints holds only the primary manuscript; pin HEAD instead" })),
    ))
}

/// A link row's manuscript (empty: the primary).
pub(crate) fn manuscript_of(link: &RhypeObject) -> String {
    link.string("manuscript_id").unwrap_or_default()
}

/// Get book info + chapter list for a beta reader.
pub async fn reader_view(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let book_id = link.string("book_id").unwrap_or_default();
    let reader_name = link.string("reader_name").unwrap_or_default();
    let pinned_commit = link.string("pinned_commit");
    let manuscript_id = manuscript_of(&link);
    let which = crate::beta_frozen::link_manuscript(&manuscript_id);

    // The frozen copy for a pinned link, the canonical book for a live one (F4): the
    // link's own manuscript (P9a).
    let book = match crate::beta_frozen::reader_book(&state, &book_id, &link_id, pinned_commit.as_deref(), which).await {
        Ok(Some(book)) => book,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" }))),
        Err(e) => {
            eprintln!("[beta] book:{book_id}: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "a chapter of this book could not be read" })),
            );
        }
    };
    let (summaries, pages) = contents(&book, &link.limit);
    let presets = book.presets(&link.limit);

    // Improved reader mode: resume position + bookmarks. Only surface a saved
    // position/bookmark for a chapter this reader can still access (mirrors the
    // guard on what it may open).
    let accessible = |cid: &str| summaries.iter().any(|s| s.id == cid);
    let last_chapter_id = link
        .string("last_chapter_id")
        .filter(|cid| !cid.is_empty() && accessible(cid));
    let last_page = link.i64("last_page").unwrap_or(0).max(0);
    let bookmarks = fetch_bookmarks_for_link(&state, &link_id)
        .await
        .into_iter()
        .filter(|b| accessible(&b.chapter_id))
        .collect();

    let view = BetaReaderView {
        book_title: book.title,
        book_description: book.description,
        reader_name,
        chapters: summaries,
        font_settings: book.font_settings,
        cover_image: rewrite_cover_for_beta(book.cover_image, &token),
        last_chapter_id,
        last_page,
        bookmarks,
        pages,
        downloads: crate::beta_downloads::allowed(&state.db, &link_id).await,
        presets,
    };

    (StatusCode::OK, Json(serde_json::to_value(view).unwrap()))
}

/// What a reader held to `limit` finds in the contents: the sections one
/// by one, and the pages they compose into unless each is simply a page of its own.
fn contents(
    book: &crate::beta_frozen::ReaderBook,
    limit: &Limit,
) -> (Vec<BetaChapterSummary>, Option<Vec<ReaderPage>>) {
    let summaries = book
        .accessible(limit)
        .into_iter()
        .map(|ch| BetaChapterSummary {
            id: ch.id.clone(),
            title: ch.title.clone(),
            sort_order: ch.sort_order,
        })
        .collect();
    let pages = book.structure.is_some().then(|| book.pages(limit));
    (summaries, pages)
}

/// `GET /api/books/{id}/reader`: the author's preview, exactly what a beta reader with
/// no limit is shown of the book as it is now. Owner only; nothing is recorded.
pub async fn preview_view(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(q): Query<ManuscriptQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }
    let which = crate::manuscript::Which::param(q.manuscript.as_deref());
    if let crate::manuscript::Which::Named(m) = which
        && crate::beta_frozen::manuscript_gone(&state, &book_id, m).await
    {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" })));
    }
    let book = match crate::beta_frozen::live_book(&state, &book_id, which).await {
        Ok(Some(book)) => book,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" }))),
        Err(e) => {
            eprintln!("[preview] book:{book_id}: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "a chapter of this book could not be read" })),
            );
        }
    };
    let (chapters, pages) = contents(&book, &Limit::All);
    let view = BetaReaderView {
        book_title: book.title,
        book_description: book.description,
        reader_name: "Preview".to_string(),
        chapters,
        font_settings: book.font_settings,
        cover_image: book.cover_image,
        last_chapter_id: None,
        last_page: 0,
        bookmarks: Vec::new(),
        pages,
        downloads: false,
        presets: book.presets,
    };
    (StatusCode::OK, Json(json!(view)))
}

/// `GET /api/books/{id}/reader/pages/{section}`: one page of the preview, the one
/// `section` is on: in `?manuscript=` when given (404 when that is not a live
/// manuscript, or the section is not in it), else in whichever manuscript holds it.
pub async fn preview_page(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, section_id)): Path<(String, String)>,
    Query(q): Query<ManuscriptQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }
    let scope = match crate::manuscript::Which::param(q.manuscript.as_deref()) {
        crate::manuscript::Which::Primary => crate::manuscript::Scope::Holding,
        which => crate::manuscript::Scope::In(which),
    };
    let read = crate::beta_frozen::live_page(&state, &book_id, scope, &Limit::All, &section_id).await;
    page_answer(read, |content| content)
}

/// `GET /api/beta/{token}/pages/{section}`: one page of the book, the one `section` is
/// on, composed from the sections this reader may open.
pub async fn reader_page(
    State(state): State<AppState>,
    Path((token, section_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };
    let book_id = link.string("book_id").unwrap_or_default();
    let manuscript_id = manuscript_of(&link);
    let read = crate::beta_frozen::reader_page(
        &state,
        &book_id,
        &link.string("uuid").unwrap_or_default(),
        link.string("pinned_commit").as_deref(),
        crate::beta_frozen::link_manuscript(&manuscript_id),
        &link.limit,
        &section_id,
    )
    .await;
    let mut read = read;
    if let Ok(crate::beta_frozen::ReaderPageRead::Page(page)) = &mut read {
        let sections = page.sections.iter().map(|s| (s.id.clone(), s.content.clone())).collect();
        page.places = crate::beta_anchors::on_page(&state, &link.string("uuid").unwrap_or_default(), sections).await;
    }
    page_answer(read, |content| images_for_reader(content, &book_id, &token))
}

/// Answer a page read, each section's text passed through `text`.
fn page_answer(
    read: Result<crate::beta_frozen::ReaderPageRead, String>,
    text: impl Fn(String) -> String,
) -> (StatusCode, Json<serde_json::Value>) {
    use crate::beta_frozen::ReaderPageRead;
    match read {
        Ok(ReaderPageRead::Page(mut page)) => {
            for section in &mut page.sections {
                section.content = text(std::mem::take(&mut section.content));
            }
            (StatusCode::OK, Json(json!(page)))
        }
        Ok(ReaderPageRead::Unknown) => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": "chapter not found" })))
        }
        Ok(ReaderPageRead::Closed) => {
            (StatusCode::FORBIDDEN, Json(json!({ "error": "chapter not accessible" })))
        }
        Ok(ReaderPageRead::NoManuscript) => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": "manuscript not found" })))
        }
        Err(e) => {
            eprintln!("[reader] {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "this chapter could not be read" })),
            )
        }
    }
}

/// Point a book's image URLs at the token's copy, which a reader without the author's
/// session can fetch.
fn images_for_reader(content: String, book_id: &str, token: &str) -> String {
    content.replace(
        &format!("/api/books/{book_id}/images/"),
        &format!("/api/beta/{token}/images/"),
    )
}

/// Get a specific chapter for a beta reader.
pub async fn reader_chapter(
    State(state): State<AppState>,
    Path((token, chapter_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let book_id = link.string("book_id").unwrap_or_default();
    let pinned_commit = link.string("pinned_commit");

    let ch_result = crate::beta_frozen::reader_chapter(
        &state,
        &book_id,
        &link_id,
        pinned_commit.as_deref(),
        crate::beta_frozen::link_manuscript(&manuscript_of(&link)),
        &link.limit,
        &chapter_id,
    )
    .await;
    let ch_result = match ch_result {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[beta] {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "this chapter could not be read" })),
            );
        }
    };

    match ch_result {
        Some((ch, allowed)) => {
            if !allowed {
                return (StatusCode::FORBIDDEN, Json(json!({ "error": "chapter not accessible" })));
            }

            let places = crate::beta_anchors::on_page(&state, &link_id, vec![(ch.id.clone(), ch.content.clone())]).await;
            // Rewrite image URLs so beta readers can access them via their token
            let content = images_for_reader(ch.content, &book_id, &token);
            let chapter = Chapter {
                id: ch.id,
                book_id,
                title: ch.title,
                content,
                sort_order: ch.sort_order,
                word_count: ch.word_count,
                created_at: ch.created_at,
                updated_at: ch.updated_at,
            };
            (StatusCode::OK, Json(json!(ReaderChapter { chapter, places })))
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "chapter not found" }))),
    }
}

// ── Improved Reader Mode: progress + bookmarks (token-based, no auth) ────────

/// True if `chapter_id` exists in the link's book and is within the reader's
/// allowed range. Mirrors the access check used by `reader_chapter`.
async fn reader_can_access_chapter(
    state: &AppState,
    link: &OpenLink,
    chapter_id: &str,
) -> bool {
    let link_id = link.string("uuid").unwrap_or_default();
    let book_id = link.string("book_id").unwrap_or_default();
    let pinned_commit = link.string("pinned_commit");
    let ch = crate::beta_frozen::reader_chapter(
        state,
        &book_id,
        &link_id,
        pinned_commit.as_deref(),
        crate::beta_frozen::link_manuscript(&manuscript_of(link)),
        &link.limit,
        chapter_id,
    )
    .await;
    match ch {
        Ok(Some((_, allowed))) => allowed,
        _ => false,
    }
}

/// Chapter count and unread count for a beta link, for the dashboard's shared
/// shelf: the pages this link can actually reach (respecting its limit and
/// `pinned_commit`), a chapter with its scenes being one, and those after the page that
/// holds `last_chapter_id` ([`plotweb_common::reader_chapter_counts`]). If that is
/// absent or on no page any more (deleted, cut), everything is unread.
async fn read_progress_for_link(
    state: &AppState,
    link: &RhypeObject,
    book_id: &str,
) -> (Option<i64>, Option<i64>) {
    let limit = crate::beta_limits::of(state, link).await;
    let pinned_commit = link.string("pinned_commit");
    let link_id = link.string("uuid").unwrap_or_default();

    let Ok(Some(book)) =
        crate::beta_frozen::reader_book(
            state,
            book_id,
            &link_id,
            pinned_commit.as_deref(),
            crate::beta_frozen::link_manuscript(&manuscript_of(link)),
        )
        .await
    else {
        return (None, None);
    };
    let last = link.string("last_chapter_id").filter(|id| !id.is_empty());
    let (total, unread) = reader_chapter_counts(&book.pages(&limit), last.as_deref());
    (Some(total as i64), Some(unread as i64))
}

/// Update the reader's last-read position (auto last-page). Idempotent.
pub async fn reader_update_progress(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Json(req): Json<UpdateReadingProgressRequest>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    // Only persist a position within the reader's allowed range.
    if !reader_can_access_chapter(&state, &link, &req.chapter_id).await {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "chapter not accessible" })));
    }

    let fields = Fields::new()
        .str("last_chapter_id", &req.chapter_id)
        .int("last_page", req.page.max(0))
        .render();
    let _ = state
        .rhype
        .exec(format!(
            "BetaLink.filter(.token == {}).update({})",
            quote(&token),
            fields
        ))
        .await;

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// List the reader's bookmarks (oldest first).
pub async fn reader_list_bookmarks(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let mut bookmarks = Vec::new();
    for bookmark in fetch_bookmarks_for_link(&state, &link_id).await {
        if link.limit == Limit::All || reader_can_access_chapter(&state, &link, &bookmark.chapter_id).await {
            bookmarks.push(bookmark);
        }
    }
    (StatusCode::OK, Json(serde_json::to_value(bookmarks).unwrap()))
}

/// Create a bookmark for the current chapter+page.
pub async fn reader_create_bookmark(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Json(req): Json<CreateBookmarkRequest>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    if !reader_can_access_chapter(&state, &link, &req.chapter_id).await {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "chapter not accessible" })));
    }

    let link_id = link.string("uuid").unwrap_or_default();
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let page = req.page.max(0);

    let fields = Fields::new()
        .str("uuid", &id)
        .str("link_id", &link_id)
        .str("chapter_id", &req.chapter_id)
        .int("page", page)
        .str("label", req.label.trim())
        .str("created_at", &now)
        .render();
    if let Err(e) = state.rhype.create(format!("BetaBookmark.create({fields})")).await {
        eprintln!("Failed to create bookmark: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to create bookmark" })),
        );
    }

    let bookmark = BetaBookmark {
        id,
        chapter_id: req.chapter_id,
        page,
        label: req.label.trim().to_string(),
        created_at: now,
    };
    (StatusCode::CREATED, Json(serde_json::to_value(bookmark).unwrap()))
}

/// Delete a bookmark (only if it belongs to this link).
pub async fn reader_delete_bookmark(
    State(state): State<AppState>,
    Path((token, bookmark_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let _ = state
        .rhype
        .exec(format!(
            "BetaBookmark.filter(.uuid == {} && .link_id == {}).delete()",
            quote(&bookmark_id),
            quote(&link_id)
        ))
        .await;

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// Submit feedback as a beta reader.
pub async fn reader_create_feedback(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Json(req): Json<CreateBetaFeedbackRequest>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let book_id = link.string("book_id").unwrap_or_default();
    let reader_name = link.string("reader_name").unwrap_or_default();
    let pinned_commit = link.string("pinned_commit");

    if req.comment.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "comment is required" })));
    }

    // Verify the chapter exists and is within this reader's allowed range
    // (mirrors reader_chapter's access check).
    let ch_result = crate::beta_frozen::reader_chapter(
        &state,
        &book_id,
        &link_id,
        pinned_commit.as_deref(),
        crate::beta_frozen::link_manuscript(&manuscript_of(&link)),
        &link.limit,
        &req.chapter_id,
    )
    .await;
    let (chapter, allowed) = match ch_result {
        Ok(Some(found)) => found,
        Err(e) => {
            eprintln!("[beta] {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "this chapter could not be read" })));
        }
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({ "error": "chapter not found" }))),
    };
    if !allowed {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "chapter not accessible" })));
    }
    let chapter_title = chapter.title.clone();

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let fields = Fields::new()
        .str("uuid", &id)
        .str("link_id", &link_id)
        .str("chapter_id", &req.chapter_id)
        .str("selected_text", &req.selected_text)
        .str("context_block", &req.context_block)
        .str("comment", req.comment.trim())
        .bool("resolved", false)
        // Not needed to find a reader's feedback (that goes through the link), but it
        // makes the row self-describing now that agent feedback shares the type.
        .str("book_id", &book_id)
        .str("source", FEEDBACK_SOURCE_READER)
        .str("created_at", &now)
        .render();
    let _ = state.rhype.create(format!("BetaFeedback.create({fields})")).await;

    let comment = req.comment.trim().to_string();
    let anchor = crate::beta_anchors::on_comment(
        &state,
        crate::beta_anchors::Left {
            feedback_id: &id,
            link_id: &link_id,
            book_id: &book_id,
            section_id: &req.chapter_id,
            quote: &req.selected_text,
            spot: req.spot.as_ref(),
        },
    )
    .await;

    let feedback = BetaFeedback {
        id: id.clone(),
        link_id: link_id.clone(),
        chapter_id: req.chapter_id.clone(),
        selected_text: req.selected_text.clone(),
        context_block: req.context_block.clone(),
        comment: comment.clone(),
        reader_name: reader_name.clone(),
        resolved: false,
        created_at: now,
        replies: Vec::new(),
        source: FEEDBACK_SOURCE_READER.to_string(),
        anchor: None,
    };
    // The reader's own tabs, and the author, whose alone the anchor is.
    state.broadcaster.broadcast(&crate::ws::reader_channel(&link_id), &WsMessage::NewFeedback(feedback.clone()));
    state.broadcaster.broadcast(&book_id, &WsMessage::NewFeedback(BetaFeedback { anchor, ..feedback }));

    // Email notification to the book author
    if let Some(ref email_service) = state.email {
        let email_service = email_service.clone();
        let state2 = state.clone();
        let book_id = book_id.clone();
        let chapter_title = chapter_title.clone();
        tokio::spawn(async move {
            if let Some((email, book_title)) = author_email_and_title(&state2, &book_id).await {
                email_service
                    .notify_new_feedback(&email, &book_title, &chapter_title, &reader_name, &comment, &book_id)
                    .await;
            }
        });
    }

    (StatusCode::CREATED, Json(json!({ "ok": true, "id": id })))
}

/// Get feedback for a beta reader's link.
pub async fn reader_list_feedback(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let reader_name = link.string("reader_name").unwrap_or_default();

    // Readers never see anything the author's AI agent wrote — not even a reply on
    // their own comment. The agent assists the author; it is not part of the
    // conversation the reader signed up for.
    let feedback = fetch_feedback_for_link(&state, &link_id, &reader_name, false).await;
    (StatusCode::OK, Json(serde_json::to_value(feedback).unwrap()))
}

/// Reply to feedback as a beta reader.
pub async fn reader_reply_to_feedback(
    State(state): State<AppState>,
    Path((token, feedback_id)): Path<(String, String)>,
    Json(req): Json<CreateBetaReplyRequest>,
) -> impl IntoResponse {
    let link = match open_link(&state, &token).await {
        Ok(l) => l,
        Err(answer) => return answer,
    };

    let link_id = link.string("uuid").unwrap_or_default();
    let book_id = link.string("book_id").unwrap_or_default();
    let reader_name = link.string("reader_name").unwrap_or_default();

    // Verify the feedback belongs to this link
    let owned = state
        .rhype
        .find_one(format!(
            "BetaFeedback.filter(.uuid == {} && .link_id == {}).limit(1)",
            quote(&feedback_id),
            quote(&link_id)
        ))
        .await
        .ok()
        .flatten();
    if owned.is_none() {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "feedback not found" })));
    }

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let fields = Fields::new()
        .str("uuid", &id)
        .str("feedback_id", &feedback_id)
        .str("author_type", "reader")
        .str("author_name", &reader_name)
        .str("content", req.content.trim())
        .str("created_at", &now)
        .render();
    let _ = state.rhype.create(format!("BetaReply.create({fields})")).await;

    let reply_content = req.content.trim().to_string();

    broadcast_for(&state, &book_id, Some(&link_id), false, &WsMessage::NewReply {
        feedback_id: feedback_id.clone(),
        reply: BetaFeedbackReply {
            id: id.clone(),
            feedback_id,
            author_type: "reader".to_string(),
            author_name: reader_name.clone(),
            content: reply_content.clone(),
            created_at: now,
        },
    });

    // Email notification to the book author
    if let Some(ref email_service) = state.email {
        let email_service = email_service.clone();
        let state2 = state.clone();
        let book_id = book_id.clone();
        tokio::spawn(async move {
            if let Some((email, book_title)) = author_email_and_title(&state2, &book_id).await {
                email_service
                    .notify_reader_reply(&email, &book_title, &reader_name, &reply_content, &book_id)
                    .await;
            }
        });
    }

    (StatusCode::CREATED, Json(json!({ "ok": true, "id": id })))
}

// ── Author Feedback Management (authenticated) ─────────────────────────────

/// Get all feedback for a book: every beta reader's, plus the author's AI agent's
/// review comments, newest first.
pub async fn list_book_feedback(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    let mut feedback = book_feedback(&state, &book_id).await;
    crate::beta_anchors::attach(&state, &book_id, &mut feedback).await;
    (StatusCode::OK, Json(serde_json::to_value(feedback).unwrap()))
}

/// Resolve/unresolve feedback.
pub async fn resolve_feedback(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, feedback_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    // Load the feedback and confirm it belongs to this book.
    let Some(fb) = feedback_in_book(&state, &book_id, &feedback_id).await else {
        return (StatusCode::OK, Json(json!({ "ok": true })));
    };

    let resolved = !fb.bool("resolved").unwrap_or(false);
    let _ = state
        .rhype
        .exec(format!(
            "BetaFeedback.filter(.uuid == {}).update({})",
            quote(&feedback_id),
            Fields::new().bool("resolved", resolved).render()
        ))
        .await;

    broadcast_for(&state, &book_id, thread_link(&fb).as_deref(), row_is_agent(&fb), &WsMessage::FeedbackResolved {
        feedback_id: feedback_id.clone(),
        resolved,
    });

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// Delete feedback.
pub async fn delete_feedback(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, feedback_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    // Confirm the feedback belongs to this book, then delete it + replies.
    let fb = feedback_in_book(&state, &book_id, &feedback_id).await;
    let agent = fb.as_ref().is_some_and(row_is_agent);
    if fb.is_some() {
        let _ = state
            .rhype
            .exec(format!(
                "BetaReply.filter(.feedback_id == {}).delete()",
                quote(&feedback_id)
            ))
            .await;
        let _ = state
            .rhype
            .exec(format!("BetaFeedback.filter(.uuid == {}).delete()", quote(&feedback_id)))
            .await;
        // A row left behind is dropped at the next start (`beta_anchors::catch_up`).
        if let Err(e) = crate::beta_anchors::forget(&state.db, &feedback_id).await {
            eprintln!("[beta] comment {feedback_id}: its place was not removed: {e}");
        }
    }

    // An id that was never an agent's goes to the author (and its thread's link when it
    // was a row); an agent comment's id is news only to the author's own channel.
    let link = fb.as_ref().and_then(thread_link);
    broadcast_for(&state, &book_id, link.as_deref(), agent, &WsMessage::FeedbackDeleted {
        feedback_id: feedback_id.clone(),
    });

    (StatusCode::OK, Json(json!({ "ok": true })))
}

/// Reply to feedback as the book author.
pub async fn author_reply_to_feedback(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, feedback_id)): Path<(String, String)>,
    Json(req): Json<CreateBetaReplyRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "book not found" })));
    }

    // Confirm the feedback belongs to this book before replying.
    let Some(fb) = feedback_in_book(&state, &book_id, &feedback_id).await else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "feedback not found" })));
    };
    let agent = row_is_agent(&fb);

    // Get author username
    let username = state
        .rhype
        .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(&user_id)))
        .await
        .ok()
        .flatten()
        .and_then(|u| u.string("username"))
        .unwrap_or_else(|| "Author".to_string());

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let fields = Fields::new()
        .str("uuid", &id)
        .str("feedback_id", &feedback_id)
        .str("author_type", "owner")
        .str("author_name", &username)
        .str("content", req.content.trim())
        .str("created_at", &now)
        .render();
    let _ = state.rhype.create(format!("BetaReply.create({fields})")).await;

    let reply_content = req.content.trim().to_string();

    broadcast_for(&state, &book_id, thread_link(&fb).as_deref(), agent, &WsMessage::NewReply {
        feedback_id: feedback_id.clone(),
        reply: BetaFeedbackReply {
            id: id.clone(),
            feedback_id: feedback_id.clone(),
            author_type: "owner".to_string(),
            author_name: username.clone(),
            content: reply_content.clone(),
            created_at: now,
        },
    });

    // Email notification to the beta reader (if they have an account). An agent's
    // comment has no reader to tell.
    if let (false, Some(email_service)) = (agent, state.email.as_ref()) {
        let email_service = email_service.clone();
        let state2 = state.clone();
        let book_id = book_id.clone();
        tokio::spawn(async move {
            // feedback → link_id
            let Some(fb) = state2
                .rhype
                .find_one(format!("BetaFeedback.filter(.uuid == {}).limit(1)", quote(&feedback_id)))
                .await
                .ok()
                .flatten()
            else {
                return;
            };
            let Some(link_id) = fb.string("link_id") else { return };

            // link → reader user_id + token
            let Some(link) = state2
                .rhype
                .find_one(format!("BetaLink.filter(.uuid == {}).limit(1)", quote(&link_id)))
                .await
                .ok()
                .flatten()
            else {
                return;
            };
            let (Some(reader_user_id), Some(token)) = (link.string("user_id"), link.string("token"))
            else {
                return;
            };

            // reader user → email
            let Some(reader) = state2
                .rhype
                .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(&reader_user_id)))
                .await
                .ok()
                .flatten()
            else {
                return;
            };
            let Some(email) = reader.string("email") else { return };

            let book_title = state2
                .rhype
                .find_one(format!("Book.filter(.uuid == {}).limit(1)", quote(&book_id)))
                .await
                .ok()
                .flatten()
                .and_then(|b| b.string("title"))
                .unwrap_or_default();

            email_service
                .notify_author_reply(&email, &book_title, &username, &reply_content, &token)
                .await;
        });
    }

    (StatusCode::CREATED, Json(json!({ "ok": true, "id": id })))
}

// ── Shared Books & Claim ────────────────────────────────────────────────────

/// List books shared with the current user via beta reader links.
pub async fn list_shared_books(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
) -> impl IntoResponse {
    let mut rows = state
        .rhype
        .find(format!(
            "BetaLink.filter(.user_id == {} && .active == true)",
            quote(&user_id)
        ))
        .await
        .unwrap_or_default();
    rows.sort_by(|a, b| b.string("created_at").cmp(&a.string("created_at")));

    let mut shared: Vec<SharedBook> = Vec::new();
    for link in rows {
        let token = link.string("token").unwrap_or_default();
        let reader_name = link.string("reader_name").unwrap_or_default();
        let book_id = link.string("book_id").unwrap_or_default();

        // book → title + author user_id
        let Some(book) = state
            .rhype
            .find_one(format!("Book.filter(.uuid == {}).limit(1)", quote(&book_id)))
            .await
            .ok()
            .flatten()
        else {
            continue;
        };
        let book_title = book.string("title").unwrap_or_default();
        let author_username = match book.string("user_id") {
            Some(owner_id) => state
                .rhype
                .find_one(format!("User.filter(.uuid == {}).limit(1)", quote(&owner_id)))
                .await
                .ok()
                .flatten()
                .and_then(|u| u.string("username"))
                .unwrap_or_default(),
            None => String::new(),
        };

        // The book's own copy: canonical once cut over (always, once git is frozen),
        // git only while it is live and the book has no canonical structure.
        let (description, cover_image) = match crate::routes::cutover_structure(&state, &book_id).await {
            Some(s) => (s.description, s.cover_ref),
            None => match state.live_git() {
                Some(git) => git
                    .get_book(&book_id)
                    .await
                    .map(|b| (b.description, b.cover_image))
                    .unwrap_or_default(),
                None => Default::default(),
            },
        };
        let cover_image = rewrite_cover_for_beta(cover_image, &token);

        let (chapter_count, unread_count) = read_progress_for_link(&state, &link, &book_id).await;

        shared.push(SharedBook {
            book_title,
            book_description: description,
            token,
            reader_name,
            author_username,
            cover_image,
            chapter_count,
            unread_count,
        });
    }

    (StatusCode::OK, Json(serde_json::to_value(shared).unwrap()))
}

/// Claim a beta reader link for the current user (auto-attach).
/// Uses Session directly instead of AuthSession so it's a no-op (not 401)
/// when the user isn't logged in.
pub async fn claim_link(
    State(state): State<AppState>,
    session: Session,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let user_id: Option<String> = session.get("user_id").await.ok().flatten();

    if let Some(user_id) = user_id {
        // Only claim if the link opens (exists, is active, its manuscript not paused)
        // and has no user attached.
        if let Ok(link) = open_link(&state, &token).await {
            let unattached = link.string("user_id").is_none();
            if unattached {
                let _ = state
                    .rhype
                    .exec(format!(
                        "BetaLink.filter(.token == {}).update({})",
                        quote(&token),
                        Fields::new().str("user_id", &user_id).render()
                    ))
                    .await;
            }
        }
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

// ── Helpers ─────────────────────────────────────────────────────────────────

/// A feedback item's replies, oldest first. `include_agent` is false on every path a
/// beta reader can see, so nothing the author's AI agent wrote ever reaches one.
async fn fetch_replies(
    state: &AppState,
    feedback_id: &str,
    include_agent: bool,
) -> Vec<BetaFeedbackReply> {
    let mut rows = state
        .rhype
        .find(format!("BetaReply.filter(.feedback_id == {})", quote(feedback_id)))
        .await
        .unwrap_or_default();
    rows.sort_by(|a, b| a.string("created_at").cmp(&b.string("created_at")));

    rows.into_iter()
        .map(|r| BetaFeedbackReply {
            id: r.string("uuid").unwrap_or_default(),
            feedback_id: r.string("feedback_id").unwrap_or_default(),
            author_type: r.string("author_type").unwrap_or_default(),
            author_name: r.string("author_name").unwrap_or_default(),
            content: r.string("content").unwrap_or_default(),
            created_at: r.string("created_at").unwrap_or_default(),
        })
        .filter(|r| include_agent || r.author_type != REPLY_AUTHOR_AGENT)
        .collect()
}

/// Load a link's bookmarks (oldest first), mapped to the shared type.
async fn fetch_bookmarks_for_link(state: &AppState, link_id: &str) -> Vec<BetaBookmark> {
    let mut rows = state
        .rhype
        .find(format!("BetaBookmark.filter(.link_id == {})", quote(link_id)))
        .await
        .unwrap_or_default();
    rows.sort_by(|a, b| a.string("created_at").cmp(&b.string("created_at")));

    rows.into_iter()
        .map(|r| BetaBookmark {
            id: r.string("uuid").unwrap_or_default(),
            chapter_id: r.string("chapter_id").unwrap_or_default(),
            page: r.i64("page").unwrap_or(0),
            label: r.string("label").unwrap_or_default(),
            created_at: r.string("created_at").unwrap_or_default(),
        })
        .collect()
}

async fn fetch_feedback_for_link(
    state: &AppState,
    link_id: &str,
    reader_name: &str,
    include_agent_replies: bool,
) -> Vec<BetaFeedback> {
    let mut rows = state
        .rhype
        .find(format!("BetaFeedback.filter(.link_id == {})", quote(link_id)))
        .await
        .unwrap_or_default();
    rows.sort_by(|a, b| b.string("created_at").cmp(&a.string("created_at")));

    let mut feedback = Vec::new();
    for row in rows {
        // Belt and braces: a row reached through a reader's link is a reader's.
        if row_is_agent(&row) {
            continue;
        }
        feedback.push(row_to_feedback(state, &row, reader_name, include_agent_replies).await);
    }
    feedback
}

/// Map a stored `BetaFeedback` row (with its replies) to the shared type.
///
/// Rows written before agent comments existed carry no `source`; they are readers'.
async fn row_to_feedback(
    state: &AppState,
    row: &RhypeObject,
    reader_name: &str,
    include_agent_replies: bool,
) -> BetaFeedback {
    let id = row.string("uuid").unwrap_or_default();
    let replies = fetch_replies(state, &id, include_agent_replies).await;
    BetaFeedback {
        id,
        link_id: row.string("link_id").unwrap_or_default(),
        chapter_id: row.string("chapter_id").unwrap_or_default(),
        selected_text: row.string("selected_text").unwrap_or_default(),
        context_block: row.string("context_block").unwrap_or_default(),
        comment: row.string("comment").unwrap_or_default(),
        reader_name: reader_name.to_string(),
        resolved: row.bool("resolved").unwrap_or(false),
        created_at: row.string("created_at").unwrap_or_default(),
        replies,
        source: row
            .string("source")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| FEEDBACK_SOURCE_READER.to_string()),
        anchor: None,
    }
}

/// Whether a stored `BetaFeedback` row is an agent's review comment.
pub(crate) fn row_is_agent(row: &RhypeObject) -> bool {
    row.str("source") == Some(FEEDBACK_SOURCE_AGENT)
}

/// Send a feedback event to the right audience: for reader feedback, the book's
/// shared channel (the author) and the channel of the link the thread was begun on
/// (`link_id`, [`thread_link`]); for anything touching an agent's comment, the author's
/// channel alone — readers must never learn about those, not even by id.
///
/// Never wider than the link: the other readers of a manuscript are other people. A
/// thread's events follow its link wherever its section goes (another manuscript, the
/// notes, the trash).
pub(crate) fn broadcast_for(state: &AppState, book_id: &str, link_id: Option<&str>, author_only: bool, msg: &WsMessage) {
    if author_only {
        state
            .broadcaster
            .broadcast(&crate::ws::author_channel(book_id), msg);
        return;
    }
    state.broadcaster.broadcast(book_id, msg);
    if let Some(link_id) = link_id {
        state.broadcaster.broadcast(&crate::ws::reader_channel(link_id), msg);
    }
}

/// The link a feedback row's thread was begun on. `None` for an agent's row or a row
/// with no link.
fn thread_link(row: &RhypeObject) -> Option<String> {
    if row_is_agent(row) {
        return None;
    }
    row.string("link_id").filter(|l| !l.is_empty())
}

/// Every piece of feedback on a book the author sees: each beta reader's, plus the
/// author's AI agent's review comments, newest first, with all replies.
pub(crate) async fn book_feedback(state: &AppState, book_id: &str) -> Vec<BetaFeedback> {
    // No JOIN: gather feedback per link of the book...
    let links = state
        .rhype
        .find(format!("BetaLink.filter(.book_id == {})", quote(book_id)))
        .await
        .unwrap_or_default();

    let mut feedback: Vec<BetaFeedback> = Vec::new();
    for link in links {
        let link_id = link.string("uuid").unwrap_or_default();
        let reader_name = link.string("reader_name").unwrap_or_default();
        feedback.extend(fetch_feedback_for_link(state, &link_id, &reader_name, true).await);
    }

    // ...then the agent's, which arrive through no link and are keyed by book.
    let agent_rows = state
        .rhype
        .find(format!("BetaFeedback.filter(.book_id == {})", quote(book_id)))
        .await
        .unwrap_or_default();
    for row in agent_rows.iter().filter(|r| row_is_agent(r)) {
        let name = row.string("author_name").unwrap_or_default();
        feedback.push(row_to_feedback(state, row, &name, true).await);
    }

    feedback.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    feedback
}

/// Load a feedback row if it belongs to `book_id`: through its reader's link, or — for
/// an agent's comment, which has no link — by its own `book_id`.
pub(crate) async fn feedback_in_book(
    state: &AppState,
    book_id: &str,
    feedback_id: &str,
) -> Option<RhypeObject> {
    let fb = state
        .rhype
        .find_one(format!("BetaFeedback.filter(.uuid == {}).limit(1)", quote(feedback_id)))
        .await
        .ok()
        .flatten()?;
    let link_id = fb.string("link_id").unwrap_or_default();
    let belongs = if link_id.is_empty() {
        row_is_agent(&fb) && fb.str("book_id") == Some(book_id)
    } else {
        state
            .rhype
            .exists(format!(
                "BetaLink.filter(.uuid == {} && .book_id == {}).limit(1)",
                quote(&link_id),
                quote(book_id)
            ))
            .await
            .unwrap_or(false)
    };
    belongs.then_some(fb)
}

/// Store a review comment from the author's AI agent and tell the author's rail.
///
/// The caller has already checked the token may reach the book, that the chapter
/// exists, and that `selected_text` really is in it. `author_name` is the token's
/// label now — a snapshot, so renaming or revoking the token later does not rewrite
/// who said what.
pub(crate) async fn create_agent_feedback(
    state: &AppState,
    book_id: &str,
    chapter_id: &str,
    selected_text: &str,
    context_block: &str,
    comment: &str,
    token_id: &str,
    author_name: &str,
) -> Result<BetaFeedback, String> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let fields = Fields::new()
        .str("uuid", &id)
        .str("link_id", "")
        .str("book_id", book_id)
        .str("chapter_id", chapter_id)
        .str("selected_text", selected_text)
        .str("context_block", context_block)
        .str("comment", comment)
        .bool("resolved", false)
        .str("source", FEEDBACK_SOURCE_AGENT)
        .str("agent_token_id", token_id)
        .str("author_name", author_name)
        .str("created_at", &now)
        .render();
    state
        .rhype
        .create(format!("BetaFeedback.create({fields})"))
        .await
        .map_err(|e| e.to_string())?;

    let anchor = crate::beta_anchors::on_comment(
        state,
        crate::beta_anchors::Left {
            feedback_id: &id,
            link_id: "",
            book_id,
            section_id: chapter_id,
            quote: selected_text,
            spot: None,
        },
    )
    .await;
    let feedback = BetaFeedback {
        id,
        link_id: String::new(),
        chapter_id: chapter_id.to_string(),
        selected_text: selected_text.to_string(),
        context_block: context_block.to_string(),
        comment: comment.to_string(),
        reader_name: author_name.to_string(),
        resolved: false,
        created_at: now,
        replies: Vec::new(),
        source: FEEDBACK_SOURCE_AGENT.to_string(),
        anchor,
    };
    broadcast_for(state, book_id, None, true, &WsMessage::NewFeedback(feedback.clone()));
    Ok(feedback)
}

/// Append a reply from the author's AI agent to a feedback item of `book_id`.
///
/// Returns `None` when the feedback does not exist or belongs to another book. The
/// reply goes to the author's channel only, and is filtered out of every reader view.
pub(crate) async fn create_agent_reply(
    state: &AppState,
    book_id: &str,
    feedback_id: &str,
    author_name: &str,
    content: &str,
) -> Option<Result<BetaFeedbackReply, String>> {
    feedback_in_book(state, book_id, feedback_id).await?;

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let fields = Fields::new()
        .str("uuid", &id)
        .str("feedback_id", feedback_id)
        .str("author_type", REPLY_AUTHOR_AGENT)
        .str("author_name", author_name)
        .str("content", content)
        .str("created_at", &now)
        .render();
    if let Err(e) = state.rhype.create(format!("BetaReply.create({fields})")).await {
        return Some(Err(e.to_string()));
    }

    let reply = BetaFeedbackReply {
        id,
        feedback_id: feedback_id.to_string(),
        author_type: REPLY_AUTHOR_AGENT.to_string(),
        author_name: author_name.to_string(),
        content: content.to_string(),
        created_at: now,
    };
    broadcast_for(state, book_id, None, true, &WsMessage::NewReply {
        feedback_id: feedback_id.to_string(),
        reply: reply.clone(),
    });
    Some(Ok(reply))
}
