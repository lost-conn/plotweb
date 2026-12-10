use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use crate::auth::AuthSession;
use crate::routes::verify_book_ownership;
use crate::AppState;

/// A note as git holds it, with its link index derived from the body git holds.
///
/// The one adaptation, so a facet cannot reach the list and miss the single-note read.
/// Edges are derived rather than stored (see `plotweb_common::note_links`), and this is
/// the non-cut-over path — a cut-over read overlays the canonical structure's copy on
/// top, because git's body lags it by the mirror's debounce.
fn git_note(book_id: &str, n: plotweb_git::note::NoteData, index: &LinkIndex) -> Note {
    Note {
        links: extract_note_links_in(&n.content, index),
        id: n.id,
        book_id: book_id.to_string(),
        title: n.title,
        content: n.content,
        color: n.color,
        created_at: n.created_at,
        updated_at: n.updated_at,
        span: n.span,
        relative: n.relative,
        is_entity: n.is_entity,
        event_parent: n.event_parent,
        pinned: n.pinned,
    }
}

/// One note of a cut-over book, as the API serves it: title, colour, facets and edges
/// from the canonical structure; body and timestamps from the note's own document and
/// manifest; git's copy (`git`, when it has the note) only where the store has none.
fn canonical_note(
    state: &AppState,
    book_id: &str,
    id: &str,
    structure: &plotweb_crdt::BookStructure,
    git: Option<plotweb_git::note::NoteData>,
) -> Result<Note, String> {
    let doc_id = format!("note:{id}");
    let (created_at, updated_at) = super::canonical_times(state, book_id, &doc_id);
    let content = super::body_for_api(state, book_id, &doc_id, git.as_ref().map(|n| n.content.as_str()))?;
    Ok(Note {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: structure.note_titles.get(id).cloned().unwrap_or_default(),
        content,
        color: structure.note_colors.get(id).cloned(),
        created_at: created_at
            .or_else(|| git.as_ref().map(|n| n.created_at.clone()))
            .unwrap_or_default(),
        updated_at: updated_at
            .or_else(|| git.as_ref().map(|n| n.updated_at.clone()))
            .unwrap_or_default(),
        span: structure.note_spans.get(id).cloned(),
        relative: structure.note_relatives.get(id).cloned(),
        is_entity: structure.note_entities.contains(id),
        event_parent: structure.note_event_parents.get(id).cloned(),
        pinned: structure.note_pinned.contains(id),
        links: structure.note_links.get(id).cloned().unwrap_or_default(),
    })
}

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match list_notes_checked(&state, &book_id).await {
        Ok(resp) => (StatusCode::OK, Json(serde_json::to_value(resp).unwrap())),
        Err(e) => {
            eprintln!("[notes] book:{book_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "a note could not be read", "detail": e })),
            )
        }
    }
}

/// A book's notes and tree for callers that only need ids, titles and the tree: a note
/// whose body cannot be read is listed with an empty body rather than failing the list.
/// Anything that serves bodies uses [`list_notes_checked`].
pub(crate) async fn list_notes_inner(state: &AppState, book_id: &str) -> NotesResponse {
    list_notes_impl(state, book_id, false).await.unwrap_or_else(|_| unreachable_notes())
}

/// A book's notes and tree, as `GET /api/books/{id}/notes` serves them. `Err` when a
/// note's canonical body is unreadable and there is nothing to serve instead — never a
/// blank body (phase F, F6).
pub(crate) async fn list_notes_checked(state: &AppState, book_id: &str) -> Result<NotesResponse, String> {
    list_notes_impl(state, book_id, true).await
}

fn unreachable_notes() -> NotesResponse {
    NotesResponse {
        notes: Vec::new(),
        tree: NoteTree {
            root_order: Vec::new(),
            children: std::collections::HashMap::new(),
            collapsed: Vec::new(),
        },
    }
}

/// A git read failure answers an empty list, as the route always has.
async fn list_notes_impl(state: &AppState, book_id: &str, strict: bool) -> Result<NotesResponse, String> {
    let book_id = book_id.to_string();
    // Cut over: notes, tree, bodies and timestamps all from the canonical store
    // (phase F, F3), git consulted only for a value the store lacks.
    if let Some(structure) = super::cutover_structure(state, &book_id).await {
        let git = match state.live_git() {
            Some(git) => git.list_notes(&book_id).await.map(|(n, _)| n).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut notes = Vec::with_capacity(structure.note_titles.len());
        for id in structure.note_titles.keys() {
            let g = git.iter().find(|n| &n.id == id).cloned();
            match canonical_note(state, &book_id, id, &structure, g) {
                Ok(n) => notes.push(n),
                Err(e) if strict => return Err(e),
                Err(_) => {
                    let mut n = canonical_note_shell(&book_id, id, &structure);
                    n.content = String::new();
                    notes.push(n);
                }
            }
        }
        let tree = NoteTree {
            root_order: structure.root_order.clone(),
            children: structure.children.clone().into_iter().collect(),
            collapsed: structure.collapsed.iter().cloned().collect(),
        };
        return Ok(NotesResponse { notes, tree });
    }
    // Frozen git (F6) is no copy of the book: without a canonical structure there is
    // nothing current to list.
    let listed = match state.live_git() {
        Some(git) => git.list_notes(&book_id).await.map_err(|e| e.to_string()),
        None => Err("git is a frozen archive".to_string()),
    };
    match listed {
        Ok((notes, tree)) => {
            // No canonical structure: git's notes and tree, with edges resolved here.
            let index = crate::structure::read_link_index(&state.books, &book_id).await;
            let notes = notes.into_iter().map(|n| git_note(&book_id, n, &index)).collect();
            let tree = NoteTree {
                root_order: tree.root_order,
                children: tree.children,
                collapsed: tree.collapsed,
            };
            Ok(NotesResponse { notes, tree })
        }
        Err(_) => Ok(unreachable_notes()),
    }
}

/// A note's structure-side fields with no body, for an id/tree listing.
fn canonical_note_shell(book_id: &str, id: &str, structure: &plotweb_crdt::BookStructure) -> Note {
    Note {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: structure.note_titles.get(id).cloned().unwrap_or_default(),
        content: String::new(),
        color: structure.note_colors.get(id).cloned(),
        created_at: String::new(),
        updated_at: String::new(),
        span: structure.note_spans.get(id).cloned(),
        relative: structure.note_relatives.get(id).cloned(),
        is_entity: structure.note_entities.contains(id),
        event_parent: structure.note_event_parents.get(id).cloned(),
        pinned: structure.note_pinned.contains(id),
        links: structure.note_links.get(id).cloned().unwrap_or_default(),
    }
}

pub async fn get(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match get_note_inner(&state, &book_id, &note_id).await {
        Ok(Some(note)) => (StatusCode::OK, Json(serde_json::to_value(note).unwrap())),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "note not found" })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "this note could not be read", "detail": e })),
        ),
    }
}

/// One note as `GET /api/books/{id}/notes/{nid}` serves it (and the MCP tools read it):
/// `Ok(None)` when it does not exist, `Err` when its body exists but cannot be read.
pub(crate) async fn get_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
) -> Result<Option<Note>, String> {
    // Cut over: the canonical structure decides whether the note exists, so one filed
    // on a device is readable before git has it (F3).
    if let Some(structure) = super::cutover_structure(state, book_id).await {
        if !structure.note_titles.contains_key(note_id) {
            return Ok(None);
        }
        let git = match state.live_git() {
            Some(git) => git.get_note(book_id, note_id).await.ok(),
            None => None,
        };
        return canonical_note(state, book_id, note_id, &structure, git).map(Some);
    }
    let Some(git) = state.live_git() else { return Ok(None) };
    let Ok(n) = git.get_note(book_id, note_id).await else { return Ok(None) };
    // Cut over: the body comes from the canonical document, with git as the
    // fallback when there is no canonical copy (see routes::cutover_body).
    let content = match super::cutover_body(
        state,
        book_id,
        &format!("note:{}", n.id),
        &n.content,
        plotweb_crdt::BodyKind::Note,
    ) {
        super::CutoverRead::Git => n.content.clone(),
        super::CutoverRead::Canonical(content) => content,
    };
    let index = crate::structure::read_link_index(&state.books, book_id).await;
    let mut note = git_note(book_id, n, &index);
    note.content = content;
    Ok(Some(note))
}

pub async fn create(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<CreateNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    if req.title.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title is required" })),
        );
    }

    match create_note_inner(
        &state,
        &book_id,
        &req.title,
        req.parent_id.as_deref(),
        req.color.as_deref(),
        None,
    )
    .await
    {
        Ok(note) => (
            StatusCode::CREATED,
            Json(serde_json::to_value(note).unwrap()),
        ),
        Err(e) if e == super::CONFLICT_ERROR => super::conflict_reply(),
        Err(e) => {
            eprintln!("Failed to create note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to create note" })),
            )
        }
    }
}

/// Create a note, optionally with an initial body — the shared half of
/// `POST /api/books/{id}/notes` (which never sends a body) and the MCP `create_note`
/// tool (which may).
///
/// # Why an initial body is safe here when a later REST body write is not
///
/// For a cut-over book, sync is the only writer of a body *that already has a
/// canonical document* — `update` drops a REST body there, deliberately. A note being
/// created has no canonical document and no client can have one either: its id does
/// not exist anywhere until this function records it. So the body is written to git
/// and projected as the note's first canonical document **before** the note is
/// published into the book's structure, which is the only way a syncing client learns
/// the id. Nothing can race it into a sync-owned state, and both stores agree from the
/// first moment the note is visible. (A client that later claims the provisional
/// document seeds its claim from the REST read, which serves this same body.)
///
/// Returns the note as the single-note read would serve it.
pub(crate) async fn create_note_inner(
    state: &AppState,
    book_id: &str,
    title: &str,
    parent_id: Option<&str>,
    color: Option<&str>,
    body: Option<&str>,
) -> Result<Note, String> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();

    let body = body.filter(|b| !b.trim().is_empty());

    let Some(body) = body else {
        // Canonical first (phase F, F2): filed into the book document's own tree, so
        // nothing else in it is rewritten. Git follows as the mirror.
        let canonical = {
            let (id, title) = (id.clone(), title.to_string());
            let (parent, color) = (parent_id.map(str::to_string), color.map(str::to_string));
            super::edit_cutover_structure(state, book_id, move |s| {
                if let Some(parent) = &parent
                    && !s.has_note(parent)
                {
                    return Err("parent note not found".to_string());
                }
                s.add_note(&id, &title, parent.as_deref(), color.as_deref());
                Ok(Vec::new())
            })
            .await
        };
        if let super::CanonicalWrite::Refused(e) = canonical {
            return Err(e);
        }
        if let super::CanonicalWrite::Failed(e) = canonical {
            return Err(e);
        }
        if let super::CanonicalWrite::Conflict(e) = canonical {
            eprintln!("[projects] note {id} not created: {e}");
            return Err(super::CONFLICT_ERROR.to_string());
        }
        let created = match state.live_git() {
            Some(git) => git.create_note(book_id, &id, title, parent_id, color, &now).await,
            None => Err(plotweb_git::error::GitStoreError::ReadOnly),
        };
        if canonical.is_legacy() {
            let n = created.map_err(|e| e.to_string())?;
            super::apply_cutover_structure(state, book_id, &[]).await;
            // A new note is lore — no span, no entity mark, no event parent, and an
            // empty body, so no edges either. Facets only ever arrive by a later edit.
            return Ok(git_note(book_id, n, &LinkIndex::new()));
        }
        // The note exists — the canonical document is the book — whether or not git
        // took it (a parent filed on a device has not reached git yet, say).
        let n = created.unwrap_or_else(|e| {
            if state.git_is_live() {
                eprintln!("[cutover] book:{book_id}: note {id} is canonical, git will catch up: {e}");
            }
            plotweb_git::note::NoteData {
                id: id.clone(),
                title: title.to_string(),
                content: String::new(),
                color: color.map(str::to_string),
                created_at: now.clone(),
                updated_at: now.clone(),
                span: None,
                relative: None,
                is_entity: false,
                event_parent: None,
                pinned: false,
            }
        });
        return Ok(git_note(book_id, n, &LinkIndex::new()));
    };

    // With a body, the body is stored (and projected) before the note is published into
    // the structure, which is how a syncing client learns the id — see above.
    //
    // While git is live it goes first: it is the store every read falls back to.
    if let Some(git) = state.live_git() {
        git.create_note(book_id, &id, title, parent_id, color, &now)
            .await
            .map_err(|e| e.to_string())?;
        git.update_note(
            book_id,
            &id,
            None,
            Some(body),
            None,
            plotweb_git::note::NoteFacetPatch::default(),
        )
        .await
        .map_err(|e| format!("note created, but its body could not be saved: {e}"))?;
    }
    // Then the canonical document, for a cut-over book. There is none yet, so this is
    // a fresh projection rather than an edit (see `sync::apply_body_content`). While git
    // is live a failure is logged there and git still holds the body, which the read
    // path falls back to — the same degradation every REST write accepts. Once git is
    // frozen (F6) this is the only copy, so a failure fails the create before the note
    // is published anywhere.
    let stored = super::apply_cutover_body(
        state,
        book_id,
        &format!("note:{id}"),
        "note",
        body,
        plotweb_crdt::BodyKind::Note,
    )
    .await;
    if !stored && !state.git_is_live() {
        return Err(format!("note {id}: its body could not be stored"));
    }
    // Only now publish the note into the book's structure, with its link index derived
    // from the body just written — as one edit to the canonical document.
    let canonical = {
        let (nid, title, body) = (id.clone(), title.to_string(), body.to_string());
        let (parent, color) = (parent_id.map(str::to_string), color.map(str::to_string));
        super::edit_cutover_structure(state, book_id, move |s| {
            s.add_note(&nid, &title, parent.as_deref(), color.as_deref());
            set_links(s, &nid, &body);
            Ok(Vec::new())
        })
        .await
    };
    if let super::CanonicalWrite::Failed(e) = canonical {
        return Err(e);
    }
    if let super::CanonicalWrite::Conflict(e) = canonical {
        eprintln!("[projects] note {id} not created: {e}");
        return Err(super::CONFLICT_ERROR.to_string());
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure_with_note_body(state, book_id, &id, body).await;
    }

    get_note_inner(state, book_id, &id)
        .await?
        .ok_or_else(|| "note created, but could not be read back".to_string())
}

pub async fn update(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
    Json(req): Json<UpdateNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match update_note_inner(&state, &book_id, &note_id, req).await {
        Ok(receipt) => (StatusCode::OK, Json(serde_json::to_value(receipt).unwrap())),
        Err(e) if e == super::CONFLICT_ERROR => super::conflict_reply(),
        Err(e) => {
            eprintln!("Failed to update note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to save note" })),
            )
        }
    }
}

/// The shared half of `PUT /api/books/{id}/notes/{nid}` and the MCP `update_note` tool
/// (which never sends `content` — see there).
pub(crate) async fn update_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    req: UpdateNoteRequest,
) -> Result<SaveReceipt, String> {
    // See `chapters::update`: for a cut-over book sync is the only writer of a body,
    // and only where the server can confirm the canonical document is one it can
    // actually read — otherwise nothing carries the edit at all. Title and colour are
    // structure, which REST still carries for every book.
    let doc_id = format!("note:{note_id}");
    let cut_over = state.cutover.is_cut_over(book_id);
    let sync_owns_body = cut_over && super::canonical_is_authoritative(state, book_id, &doc_id);
    let degraded = cut_over && !sync_owns_body && req.content.is_some() && state.git_is_live();

    let carries_content = req.content.is_some();
    let content = if sync_owns_body { None } else { req.content.clone() };

    // Facets are structure, like the title: REST carries them for every book, cut over
    // or not, and they go to git even when sync owns the body.
    let facets = plotweb_git::note::NoteFacetPatch {
        span: req.span.clone(),
        relative: req.relative.clone(),
        is_entity: req.is_entity,
        event_parent: req.event_parent.clone(),
        pinned: req.pinned,
    };
    let wrote_to_git = state.git_is_live()
        && (content.is_some() || req.title.is_some() || req.color.is_some() || !facets.is_empty());

    // Title, colour, facets and — when a body came with the request — the link index
    // derived from it are structure: canonical first (phase F, F2), as an edit to this
    // one note. The body is used for its links even when sync owns it, because git has
    // not seen this text yet and the canonical structure must not wait for it.
    let touches_structure =
        req.title.is_some() || req.color.is_some() || !facets.is_empty() || req.content.is_some();
    let canonical = if touches_structure {
        let nid = note_id.to_string();
        let (title, color, body, facets) =
            (req.title.clone(), req.color.clone(), req.content.clone(), facets.clone());
        super::edit_cutover_structure(state, book_id, move |s| {
            if !s.has_note(&nid) {
                return Err("note not found".to_string());
            }
            if let Some(title) = title {
                s.note_titles.insert(nid.clone(), title);
            }
            if let Some(color) = color {
                s.note_colors.insert(nid.clone(), color);
            }
            apply_facets(s, &nid, facets);
            if let Some(body) = body {
                set_links(s, &nid, &body);
            }
            Ok(Vec::new())
        })
        .await
    } else {
        super::CanonicalWrite::Legacy
    };
    if let super::CanonicalWrite::Refused(e) = canonical {
        return Err(e);
    }
    if let super::CanonicalWrite::Failed(e) = canonical {
        return Err(e);
    }
    if let super::CanonicalWrite::Conflict(e) = canonical {
        eprintln!("[projects] note {note_id} not saved: {e}");
        return Err(super::CONFLICT_ERROR.to_string());
    }
    let structure_is_canonical = matches!(canonical, super::CanonicalWrite::Applied);

    // For color, if it's present in the request we pass Some(value), otherwise None (don't update)
    let color = req.color.as_ref().map(|c| Some(c.as_str()));

    let mut wrote_to_git = wrote_to_git;
    let mirrored = match state.live_git() {
        Some(git) => {
            git.update_note(
                book_id,
                note_id,
                req.title.as_deref(),
                content.as_deref(),
                color,
                facets.clone(),
            )
            .await
        }
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        // Structure the canonical document has already taken is saved; git is the
        // mirror and will catch up. A body git was meant to hold is still a failure.
        if structure_is_canonical && content.is_none() {
            eprintln!("[cutover] book:{book_id}: note {note_id} is canonical, git will catch up: {e}");
            wrote_to_git = false;
        } else {
            return Err(e.to_string());
        }
    }

    // The canonical copy could not carry it: clear the claim, so the next write does
    // not stand down for a writer that cannot deliver.
    if degraded {
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        if let Ok(Err(e)) =
            tokio::task::spawn_blocking(move || crate::sync::disown_canonical(&crdt_dir, &doc))
                .await
        {
            eprintln!("[cutover] {doc_id}: could not clear a stale sync claim: {e}");
        }
    }

    let applied_to_canonical = match content.as_deref() {
        Some(content) => {
            super::apply_cutover_body(
                state,
                book_id,
                &doc_id,
                "note",
                content,
                plotweb_crdt::BodyKind::Note,
            )
            .await
        }
        None => false,
    };
    // A note's title, colour and facets live in the book structure — and so, since the
    // notes revamp, does the link index derived from its body. So an autosave of the
    // body alone no longer skips the book read: the timeline is drawn from the structure
    // document, and stale `$ref` edges there would put a character in the wrong scene.
    //
    // The body is passed through rather than re-read, because when sync owns it git has
    // not seen this text yet and would yield the *previous* index.
    if !structure_is_canonical {
        match req.content.as_deref() {
            Some(content) => {
                super::apply_cutover_structure_with_note_body(state, book_id, note_id, content)
                    .await
            }
            None if req.title.is_some() || req.color.is_some() || !facets.is_empty() => {
                super::apply_cutover_structure(state, book_id, &[]).await
            }
            None => {}
        }
    }

    let mut receipt = SaveReceipt {
        git: wrote_to_git,
        canonical: applied_to_canonical,
        deferred_to_sync: sync_owns_body,
        warning: None,
    };
    receipt.warning = super::save_warning(degraded, carries_content, receipt.is_durable());
    Ok(receipt)
}

pub async fn delete(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // As with chapters: removal from the tree is the deletion (§D7), and stated rather
    // than inferred from absence. Git deletes the whole subtree, so the canonical edit
    // does too — including notes filed under this one on a device git has not seen.
    let canonical = {
        let nid = note_id.clone();
        super::edit_cutover_structure(&state, &book_id, move |s| Ok(s.remove_note_subtree(&nid)))
            .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.delete_note(&book_id, &note_id).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to delete note: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to delete note" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: note {note_id} deleted canonically, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[note_id.clone()]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

pub async fn move_note(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<MoveNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match move_note_inner(&state, &book_id, &req.note_id, req.new_parent_id.as_deref(), req.index)
        .await
    {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(plotweb_git::error::GitStoreError::CircularReference) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "cannot move note into its own subtree" })),
        ),
        Err(plotweb_git::error::GitStoreError::Task(e)) if e == super::CONFLICT_ERROR => {
            super::conflict_reply()
        }
        Err(e) => {
            eprintln!("Failed to move note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to move note" })),
            )
        }
    }
}

/// The shared half of `PUT /api/books/{id}/notes/move` and the MCP `update_note` tool.
pub(crate) async fn move_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    new_parent_id: Option<&str>,
    index: usize,
) -> Result<(), plotweb_git::error::GitStoreError> {
    use plotweb_git::error::GitStoreError;
    let canonical = {
        let (nid, parent) = (note_id.to_string(), new_parent_id.map(str::to_string));
        super::edit_cutover_structure(state, book_id, move |s| {
            if let Some(parent) = &parent
                && !s.has_note(parent)
            {
                return Err(MOVE_NO_PARENT.to_string());
            }
            match s.move_note(&nid, parent.as_deref(), index) {
                Ok(()) => Ok(Vec::new()),
                Err(plotweb_crdt::MoveError::IntoOwnSubtree) => Err(MOVE_CIRCULAR.to_string()),
                Err(plotweb_crdt::MoveError::NoSuchNote) => Err(MOVE_NO_NOTE.to_string()),
            }
        })
        .await
    };
    match &canonical {
        super::CanonicalWrite::Refused(e) if e == MOVE_CIRCULAR => {
            return Err(GitStoreError::CircularReference);
        }
        super::CanonicalWrite::Refused(e) if e == MOVE_NO_PARENT => {
            return Err(GitStoreError::NoteNotFound(new_parent_id.unwrap_or_default().to_string()));
        }
        super::CanonicalWrite::Refused(_) => {
            return Err(GitStoreError::NoteNotFound(note_id.to_string()));
        }
        super::CanonicalWrite::Failed(e) => {
            return Err(GitStoreError::Task(e.clone()));
        }
        super::CanonicalWrite::Conflict(e) => {
            eprintln!("[projects] note {note_id} not moved: {e}");
            return Err(GitStoreError::Task(super::CONFLICT_ERROR.to_string()));
        }
        _ => {}
    }

    let moved = match state.live_git() {
        Some(git) => git.move_note(book_id, note_id, new_parent_id, index).await,
        None => Ok(()),
    };
    if canonical.is_legacy() {
        moved?;
        super::apply_cutover_structure(state, book_id, &[]).await;
    } else if let Err(e) = moved {
        eprintln!("[cutover] book:{book_id}: note {note_id} moved canonically, git will catch up: {e}");
    }
    Ok(())
}

const MOVE_CIRCULAR: &str = "cannot move note into its own subtree";
const MOVE_NO_PARENT: &str = "parent note not found";
const MOVE_NO_NOTE: &str = "note not found";

/// Record `body`'s link index for one note, resolved against the structure's titles.
/// An empty index is stored as no entry, as a projection would.
fn set_links(s: &mut plotweb_crdt::BookStructure, note_id: &str, body: &str) {
    let links = extract_note_links_in(body, &s.link_index());
    if links.is_empty() {
        s.note_links.remove(note_id);
    } else {
        s.note_links.insert(note_id.to_string(), links);
    }
}

/// A facet patch, applied to the stored structure the way `plotweb_git` applies it to a
/// note file: absent leaves a facet alone, `null` clears it, a value sets it.
fn apply_facets(
    s: &mut plotweb_crdt::BookStructure,
    note_id: &str,
    facets: plotweb_git::note::NoteFacetPatch,
) {
    let id = note_id.to_string();
    match facets.span {
        Some(Some(span)) => {
            s.note_spans.insert(id.clone(), span);
        }
        Some(None) => {
            s.note_spans.remove(&id);
        }
        None => {}
    }
    match facets.relative {
        Some(Some(relative)) => {
            s.note_relatives.insert(id.clone(), relative);
        }
        Some(None) => {
            s.note_relatives.remove(&id);
        }
        None => {}
    }
    match facets.event_parent {
        Some(Some(parent)) => {
            s.note_event_parents.insert(id.clone(), parent);
        }
        Some(None) => {
            s.note_event_parents.remove(&id);
        }
        None => {}
    }
    if let Some(entity) = facets.is_entity {
        if entity {
            s.note_entities.insert(id.clone());
        } else {
            s.note_entities.remove(&id);
        }
    }
    if let Some(pinned) = facets.pinned {
        if pinned {
            s.note_pinned.insert(id);
        } else {
            s.note_pinned.remove(&id);
        }
    }
}

pub async fn update_tree(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<UpdateNoteTreeRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    let tree = plotweb_git::note::NotesTreeJson {
        root_order: req.tree.root_order,
        children: req.tree.children,
        collapsed: req.tree.collapsed,
    };

    // Canonical first (phase F, F2). A tree from a client a sync behind can omit notes
    // another device has filed since; `replace_note_tree` keeps those where they were
    // rather than leaving them in the book but filed nowhere.
    let canonical = {
        let tree = tree.clone();
        super::edit_cutover_structure(&state, &book_id, move |s| {
            s.replace_note_tree(tree.root_order, tree.children, tree.collapsed);
            Ok(Vec::new())
        })
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.update_note_tree(&book_id, &tree).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to update note tree: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to save note tree" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: note tree is canonical, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}
