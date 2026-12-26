//! Automerge sync endpoints (Phase 2 · sync engine slice 1).
//!
//! Replaces the Phase-0 spike relay that used to live here — an unauthenticated,
//! process-global `HashMap` any caller could write any doc-id into. What it proved
//! (the C→S→C transport carrying opaque CRDT bytes) is recorded in
//! `docs/offline-first-rinch-plan.md` §"Spike ③ results"; the real endpoint below
//! keeps that transport shape and adds the two things the spike had no business
//! having: **authorization** and a **canonical, durable document**.
//!
//! One HTTP request carries one Automerge sync message each way, as raw bytes
//! (`application/octet-stream`). The protocol work is [`crate::sync`]; this module is
//! the authorization boundary and the per-doc lock.
//!
//! Routes are **book-scoped** (`/api/books/{book_id}/sync/{doc_id}`) so authorization
//! is the same ownership check every other book route already makes, rather than a new
//! global doc→owner index. The `user:` index doc, which has no book, is reached at
//! `/api/sync/user` and is *always* the session's own — the user id is never taken
//! from the request.
//!
//! Every book-scoped endpoint here also asks the upgrade gate
//! ([`crate::client_gate::refuse`]) right after the ownership check: a client too old
//! for the book gets `426` before anything else can tell it to unregister or replace
//! its copy. `/api/sync/user` belongs to no book and is not gated.
//!
//! # Project-backed books (phase P, P2)
//!
//! For a book flagged with `PLOTWEB_PROJECTS_BOOKS` the structure document is
//! `project:{id}` (doc type `"project"`, Automerge, the same §D8 guard as `book:`), and
//! its documents are that plus every body its nodes name (`nodes[].body`: `chapter:`,
//! `note:` or `node:` ids, live or in the trash). Asking for its `book:` document is a
//! `410 {"error":"moved_to_project","project":"project:{id}"}` (only a client at schema
//! 2 or later gets that far: older ones have had their 426).
//!
//! Which of the two is live is decided under the `project:{id}` lock
//! ([`crate::projects::decide`], phase P, P4), and a round on either document holds
//! that lock for its whole read-merge-write (then the `book:` lock, for `book:`): a round
//! that was routed on the old flag decides again when it gets the lock, so a flag change
//! can never let a `book:` write in before the fold-back, nor a `project:` write after
//! it. While a book is rolled back (unflagged) its `project:` document is not one of its
//! documents (404, which the P3 client turns into its rollback notice, keeping the local
//! project and its unsent changes); re-flagged, it is served again, the same document,
//! caught up with what was written to `book:` meanwhile.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use plotweb_common::client::ClientInfo;

use crate::auth::AuthSession;
use crate::client::Client;
use crate::sync::{self, SyncError};
use crate::AppState;

/// Body cap for one sync message. Generous: the first message for a fresh device is a
/// whole document, and a long chapter with history is comfortably under this.
pub const MAX_SYNC_BODY: usize = 32 * 1024 * 1024;

/// `POST /api/books/{book_id}/sync/{doc_id}` — one round of the sync protocol for a
/// document belonging to `book_id`.
///
/// Authorization is two checks, both required: the caller owns the book, **and**
/// `doc_id` is one of that book's documents. An id that isn't (a chapter of someone
/// else's book, a typo, a probe) is a 404 — never an implicit create.
pub async fn sync_book_doc(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path((book_id, doc_id)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }
    if let Some(moved) = moved_to_project(&state, &book_id, &doc_id).await {
        return moved;
    }
    let doc_type = match doc_type_in_book(&state, &book_id, &doc_id).await {
        Ok(Some(t)) => t,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(()) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    run_round(&state, Some((&book_id, &client)), &doc_id, doc_type, body).await
}

/// `POST /api/books/{book_id}/sync/{doc_id}/adopt` — take ownership of a document
/// whose canonical copy is still the migration backfill's.
///
/// The body is a full Automerge document (`save()` bytes), not a sync message. See
/// [`crate::sync::adopt_doc`] for why bodies need this: the backfilled blob is frozen
/// at backfill time while git moved on, so it can be neither merged with (disjoint
/// histories concatenate) nor adopted from (stale text would overwrite current text).
///
/// Responds `{"adopted": bool}` — `false` means a client already owns the document and
/// the caller must use the sync protocol instead.
pub async fn adopt_book_doc(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path((book_id, doc_id)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }
    if let Some(moved) = moved_to_project(&state, &book_id, &doc_id).await {
        return moved;
    }
    let doc_type = match doc_type_in_book(&state, &book_id, &doc_id).await {
        Ok(Some(t)) => t,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(()) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if body.len() > MAX_SYNC_BODY {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }

    let _locks = match structure_decision(&state, &book_id, &doc_id).await {
        Ok(Some(decision)) => Held::Decision(decision),
        Ok(None) => Held::Doc(state.doc_locks.for_doc(&doc_id).lock_owned().await),
        Err(refusal) => return refusal,
    };
    if let Some(refusal) = crate::text_marks::refuse_body(&state, &doc_id, &client).await {
        return refusal;
    }

    let crdt_dir = state.crdt_dir.clone();
    let doc_id_owned = doc_id.clone();
    let doc_type = doc_type.to_string();
    let result = tokio::task::spawn_blocking(move || {
        sync::adopt_doc(&crdt_dir, &doc_id_owned, &doc_type, &body)
    })
    .await;

    match result {
        Ok(Ok(outcome)) => {
            if outcome == sync::Adoption::Adopted {
                note_canonical_change(&state, &book_id, &doc_id);
            }
            axum::Json(serde_json::json!({
                "adopted": outcome == sync::Adoption::Adopted,
            }))
            .into_response()
        }
        Ok(Err(SyncError::BadMessage(msg))) => (StatusCode::BAD_REQUEST, msg).into_response(),
        Ok(Err(e @ SyncError::Damaged(_))) => unreadable_body(&doc_id, &e),
        Ok(Err(e)) => {
            eprintln!("[sync] adopt {doc_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] adopt worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Identity headers for a canonical document: which document this is (`lineage`) and
/// how many times it has been rebuilt rather than merged into (`epoch`).
///
/// Headers rather than a body field so the bytes stay exactly a document, and so an
/// older client — which reads neither — is unaffected. A client compares them against
/// what it holds to tell a *fork* (same lineage, higher epoch: the same chapter, rebuilt,
/// reconcilable by text) from a genuinely *unrelated* document (different lineage, not
/// reconcilable by anything but a person).
fn identity_headers(state: &AppState, doc_id: &str) -> Vec<(&'static str, String)> {
    let Ok(store) = rinch_storage::FsStore::open(state.crdt_dir.clone()) else {
        return Vec::new();
    };
    match sync::read_manifest(&store, doc_id) {
        Ok(Some(m)) => {
            let mut out = vec![("x-plotweb-epoch", m.epoch.to_string())];
            if let Some(lineage) = m.lineage.filter(|l| l != crate::stored_body::LOST_LINEAGE) {
                out.push(("x-plotweb-lineage", lineage));
            }
            out
        }
        _ => Vec::new(),
    }
}

/// `GET /api/books/{book_id}/sync/{doc_id}` — the canonical document as a full
/// Automerge snapshot, or `204` when the server holds none.
///
/// The counterpart to adoption. A device whose local document was seeded
/// independently (from REST, pre-sync) shares no history with the canonical one, so
/// it must *replace* its copy rather than merge into it — merging disjoint histories
/// concatenates (`docs/sync-engine-design.md` §D8). Fetching the canonical bytes
/// outright is one request; reconstructing them through the sync protocol would take
/// several and buy nothing.
pub async fn get_canonical_doc(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path((book_id, doc_id)): Path<(String, String)>,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }
    if let Some(moved) = moved_to_project(&state, &book_id, &doc_id).await {
        return moved;
    }
    match doc_type_in_book(&state, &book_id, &doc_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(()) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }

    let crdt_dir = state.crdt_dir.clone();
    let doc_id_owned = doc_id.clone();
    // A project's body as it is becomes this device's too, so it is claimed in the same step
    // (as a sync round that only pulls does), under the lock an adoption takes.
    let claims = sync::is_body_doc(&doc_id) && state.is_project_book(&book_id);
    let _lock = match claims {
        true => Some(state.doc_locks.for_doc(&doc_id).lock_owned().await),
        false => None,
    };
    if let Some(refusal) = crate::text_marks::refuse_body(&state, &doc_id, &client).await {
        return refusal;
    }
    let result =
        tokio::task::spawn_blocking(move || {
            // A body that cannot be read is never handed out as if it were a document.
            if sync::is_body_doc(&doc_id_owned) {
                let body = sync::canonical_body(&crdt_dir, &doc_id_owned)?;
                if claims && body.is_some() {
                    sync::claim_as_is(&crdt_dir, &doc_id_owned)?;
                }
                return Ok(body.map(|(bytes, _)| bytes));
            }
            sync::canonical_snapshot(&crdt_dir, &doc_id_owned)
        })
        .await;

    match result {
        Ok(Ok(Some(bytes))) => {
            let mut response = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/octet-stream")],
                bytes,
            )
                .into_response();
            for (name, value) in identity_headers(&state, &doc_id) {
                if let Ok(v) = value.parse() {
                    response.headers_mut().insert(name, v);
                }
            }
            response
        }
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e @ SyncError::Damaged(_))) => unreadable_body(&doc_id, &e),
        Ok(Err(e)) => {
            eprintln!("[sync] read {doc_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] read worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// `GET /api/books/{book_id}/sync/frozen-book` — a project-backed book's old `book:`
/// document, exactly as the server froze it (phase P, P3). Read-only; `404` for a book
/// that is not project-backed (its `book:` document is live: sync it).
///
/// The **legacy replay** reads it. A device that edited a book's structure in its local
/// `book:` copy (offline, or held by the upgrade gate) and then meets the book as a
/// project needs to know which of its local changes the server never had: the frozen
/// document is precisely the last state of `book:` the server acknowledged, since
/// nothing writes it once the project is seeded (the seed record pins its heads, and a
/// project whose `book:` moved is not served). Everything in the device's copy that is
/// not in this one is the device's own unsent work.
pub async fn get_frozen_book(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path(book_id): Path<String>,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }
    let book_doc = format!("book:{book_id}");
    // Only while the book is (verifiably) served from its project: otherwise its `book:`
    // document is live and this is not the acknowledged state of anything.
    match crate::projects::mode(&state, &book_id).await {
        crate::projects::Mode::Project => {}
        crate::projects::Mode::Book => return StatusCode::NOT_FOUND.into_response(),
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[sync] frozen book:{book_id}: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let crdt_dir = state.crdt_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        sync::canonical_snapshot(&crdt_dir, &book_doc)
    })
    .await;
    match result {
        Ok(Ok(Some(bytes))) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => {
            eprintln!("[sync] read frozen book:{book_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] read worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// `GET /api/books/{book_id}/sync/heads` — the canonical heads of every document in
/// this book, as `{ "chapter:…": ["<hash>", …], … }`.
///
/// One request tells a client which documents have moved since it last looked, so a
/// background sweep can sync only those instead of polling each document in turn.
/// Documents the server has no canonical copy of are absent from the map.
///
/// Note this route is matched before `/sync/{doc_id}`: `heads` is a static segment,
/// and no document id can collide with it (ids always carry a `chapter:` / `note:` /
/// `book:` prefix).
pub async fn get_book_heads(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path(book_id): Path<String>,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }

    // Every document this book owns — the same membership rule the sync and adopt
    // routes authorize against (`doc_type_in_book`): the canonical structure for a
    // cut-over book (every book, once git is frozen), git only while it is live and the
    // book has no canonical structure.
    //
    // A project-backed book (phase P, P2) lists its `project:` document and the bodies
    // of its live nodes instead, and never its frozen `book:` document.
    if let Some(project_docs) = project_heads_docs(&state, &book_id).await {
        let crdt_dir = state.crdt_dir.clone();
        let book = book_id.clone();
        return match tokio::task::spawn_blocking(move || {
            let mine = only_this_books(&crdt_dir, &book, project_docs);
            // Every live body, so that all of a project can be on a device before it is
            // opened there: what the server wrote itself as well.
            sync::canonical_heads(&crdt_dir, &mine, true)
        })
        .await
        {
            Ok(Ok(heads)) => axum::Json(heads).into_response(),
            Ok(Err(e)) => {
                eprintln!("[sync] heads {book_id}: {e}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
            Err(e) => {
                eprintln!("[sync] heads worker panicked: {e}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        };
    }
    let mut doc_ids = vec![format!("book:{book_id}")];
    if let Some(structure) = super::cutover_structure(&state, &book_id).await {
        doc_ids.extend(structure.chapters.iter().map(|(id, _)| format!("chapter:{id}")));
        doc_ids.extend(structure.note_titles.keys().map(|id| format!("note:{id}")));
    } else if let Some(git) = state.live_git() {
        if let Ok(chapters) = git.list_chapters(&book_id).await {
            doc_ids.extend(chapters.iter().map(|c| format!("chapter:{}", c.id)));
        }
        if let Ok((notes, _tree)) = git.list_notes(&book_id).await {
            doc_ids.extend(notes.iter().map(|n| format!("note:{}", n.id)));
        }
    }

    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mine = only_this_books(&crdt_dir, &book, doc_ids);
        sync::canonical_heads(&crdt_dir, &mine, false)
    })
    .await;

    match result {
        Ok(Ok(heads)) => axum::Json(heads).into_response(),
        Ok(Err(e)) => {
            eprintln!("[sync] heads {book_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] heads worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// `POST /api/sync/user` — one round for the caller's own `user:` index doc.
pub async fn sync_user_doc(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    body: Bytes,
) -> Response {
    let doc_id = format!("user:{user_id}");
    run_round(&state, None, &doc_id, "user", body).await
}

/// `GET /api/sync/user` — the canonical `user:` index document, as raw bytes.
///
/// The `user:` counterpart of [`get_canonical_doc`], and it must exist for the same
/// reason: a client resolving a §D8 conflict fetches the canonical copy with a **GET**
/// against the document's own url (`Doc::url()`), whatever kind of document it is.
/// Without this route that GET answered `405`, the resolution could never complete, and
/// the client retried forever — an infinite 409/405 cycle that ran in production until
/// 2026-08-31. `tests::every_doc_url_answers_get` is what stops a future doc type
/// reintroducing it.
pub async fn get_canonical_user_doc(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
) -> Response {
    let doc_id = format!("user:{user_id}");
    let crdt_dir = state.crdt_dir.clone();
    let result =
        tokio::task::spawn_blocking(move || sync::canonical_snapshot(&crdt_dir, &doc_id)).await;

    match result {
        Ok(Ok(Some(bytes))) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        // No canonical copy yet: the client's own document stands, and its first
        // exchange establishes it server-side. Not an error.
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => {
            eprintln!("[sync] read user:{user_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] read worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Serialize on the doc, hand the protocol round to a blocking thread, and map the
/// result onto a binary response.
/// One yrs exchange for a body document: the client sends its state vector, and gets
/// back the update it lacks plus the server's own state vector, framed as
/// `[u32 LE length][diff][server state vector]`.
///
/// Two fixed steps replace Automerge's multi-round loop — the client applies the diff,
/// then posts what the server lacks to `.../update`. Framing beats a second request
/// for the state vector, and beats JSON+base64 for what is already binary.
async fn run_body_exchange(state: &AppState, doc_id: &str, client: Option<&ClientInfo>, body: Bytes) -> Response {
    let lock = state.doc_locks.for_doc(doc_id);
    let _guard = lock.lock().await;
    if let Some(client) = client
        && let Some(refusal) = crate::text_marks::refuse_body(state, doc_id, client).await
    {
        return refusal;
    }

    let crdt_dir = state.crdt_dir.clone();
    let doc_id = doc_id.to_string();
    let result =
        tokio::task::spawn_blocking(move || sync::body_exchange(&crdt_dir, &doc_id, &body)).await;

    match result {
        Ok(Ok(sync::BodyExchange::Diff { diff, state_vector })) => {
            let mut framed = Vec::with_capacity(4 + diff.len() + state_vector.len());
            framed.extend_from_slice(&(diff.len() as u32).to_le_bytes());
            framed.extend_from_slice(&diff);
            framed.extend_from_slice(&state_vector);
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/octet-stream")],
                framed,
            )
                .into_response()
        }
        // 409 rather than a flag in the frame: an older client reads it as an error and
        // backs off — which is the safe outcome — instead of misparsing a new field and
        // merging two unrelated documents. The client fetches the canonical copy and
        // replaces its own.
        Ok(Ok(sync::BodyExchange::Unrelated)) => (
            StatusCode::CONFLICT,
            "this document shares no history with the canonical one; fetch it and replace \
             your copy",
        )
            .into_response(),
        Ok(Err(SyncError::BadMessage(msg))) => (StatusCode::BAD_REQUEST, msg).into_response(),
        Ok(Err(e)) => {
            eprintln!("[sync] {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The stored copy of a body cannot be read, and this request cannot help
/// (`crate::stored_body`). A 500 on purpose: every client backs off from one and keeps what
/// it has, where a 404 would make it forget the document and a 409 replace its own copy.
fn unreadable_body(doc_id: &str, e: &SyncError) -> Response {
    eprintln!("[sync] {doc_id}: {e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(serde_json::json!({ "error": plotweb_common::BODY_UNREADABLE })),
    )
        .into_response()
}

/// Record that a sync write moved the canonical copy of `doc_id`, so the background
/// mirror pass writes it back to git (see [`crate::mirror`]).
///
/// Only for a **cut-over** book. Everywhere else git is still the source of truth and
/// the canonical copy is the mirror, so writing git from the CRDT would have the
/// migration pointing both ways at once; those books stay on the shadow-then-reconcile
/// path, where a difference is reported and resolved with a stated direction.
pub(crate) fn note_canonical_change(state: &AppState, book_id: &str, doc_id: &str) {
    if !state.cutover.is_cut_over(book_id) {
        return;
    }
    if let Some(target) = crate::mirror::target_of_doc(doc_id) {
        state.mirror.mark(book_id, doc_id, target);
        // And version history: one checkpoint once the book goes quiet (F5).
        state.checkpoints.mark(book_id);
    }
}

/// `POST /api/books/{book_id}/sync/{doc_id}/update` — apply a client's yrs update to
/// a body document. The other half of [`run_body_exchange`].
///
/// Answers `{"restored": "whole" | "older" | "unknown"}` when the update took the place of a
/// copy that could not be read, else an empty body.
pub async fn apply_body_update(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Path((book_id, doc_id)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if !super::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(refusal) = crate::client_gate::refuse(&state, &book_id, &client).await {
        return refusal;
    }
    if let Some(moved) = moved_to_project(&state, &book_id, &doc_id).await {
        return moved;
    }
    let doc_type = match doc_type_in_book(&state, &book_id, &doc_id).await {
        Ok(Some(t)) => t,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(()) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !sync::is_body_doc(&doc_id) {
        return (StatusCode::BAD_REQUEST, "not a body document").into_response();
    }
    if body.len() > MAX_SYNC_BODY {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }

    let lock = state.doc_locks.for_doc(&doc_id);
    let _guard = lock.lock().await;

    let crdt_dir = state.crdt_dir.clone();
    let doc_id_owned = doc_id.clone();
    let doc_type = doc_type.to_string();
    let result = tokio::task::spawn_blocking(move || {
        sync::body_apply_told(&crdt_dir, &doc_id_owned, &doc_type, &body)
    })
    .await;

    match result {
        Ok(Ok(applied)) => {
            if applied.changed {
                note_canonical_change(&state, &book_id, &doc_id);
                // A note's text moved: its link index is derived again once it is quiet,
                // in case the device that wrote it never delivers its own (`note_index`).
                // Only marked here; the work runs on its own task, under the project
                // lock, never inside this request's hold of the body's.
                state.note_index.mark(&book_id, &doc_id);
            }
            match applied.restored {
                None => StatusCode::OK.into_response(),
                // Older clients do not read this reply.
                Some(how) => axum::Json(serde_json::json!({ "restored": how.word() })).into_response(),
            }
        }
        Ok(Err(SyncError::BadMessage(msg))) => (StatusCode::BAD_REQUEST, msg).into_response(),
        Ok(Err(e @ SyncError::Damaged(_))) => unreadable_body(&doc_id, &e),
        // As the exchange says it: asked again, the device takes the canonical copy.
        Ok(Err(e @ SyncError::UnrelatedHistory)) => (StatusCode::CONFLICT, e.to_string()).into_response(),
        Ok(Err(e)) => {
            eprintln!("[sync] update {doc_id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] update worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn run_round(
    state: &AppState,
    book: Option<(&str, &ClientInfo)>,
    doc_id: &str,
    doc_type: &str,
    body: Bytes,
) -> Response {
    let book_id = book.map(|(id, _)| id);
    if body.len() > MAX_SYNC_BODY {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    // Bodies are the editor's CRDT, which is yrs since rinch #190; structure docs are
    // ours and stay Automerge.
    if sync::is_body_doc(doc_id) {
        return run_body_exchange(state, doc_id, book.map(|(_, client)| client), body).await;
    }

    // Held across the whole read-modify-write: Automerge merges commute, but the
    // blob rewrite does not. A book's structure documents also hold its project lock,
    // under which which of them is live is decided again (phase P, P4).
    let structure = match book_id {
        Some(book_id) => structure_decision(state, book_id, doc_id).await,
        None => Ok(None),
    };
    let _locks = match structure {
        Ok(Some(decision)) => Held::Decision(decision),
        Ok(None) => Held::Doc(state.doc_locks.for_doc(doc_id).lock_owned().await),
        Err(refusal) => return refusal,
    };

    let crdt_dir = state.crdt_dir.clone();
    let doc_id_owned = doc_id.to_string();
    let doc_type = doc_type.to_string();
    let book = book_id.map(str::to_string);
    let result = tokio::task::spawn_blocking(move || {
        if doc_type != sync::PROJECT_DOC_TYPE {
            return sync::sync_round(&crdt_dir, &doc_id_owned, &doc_type, &body);
        }
        // A pushed project write (phase P, P3) is kept only if it does nothing a correct
        // client never does: see `plotweb_crdt::project::check_push`.
        let book = book.unwrap_or_default();
        let owners_dir = crdt_dir.clone();
        sync::sync_round_checked(&crdt_dir, &doc_id_owned, &doc_type, &body, |before, after| {
            // An owner record that cannot be read is a read error (P2's rule), never
            // "foreign": the round answers 500 and the device retries with nothing set
            // aside, rather than a 409 that would make it replace its copy.
            let unreadable = std::cell::RefCell::new(None::<String>);
            let verdict = plotweb_crdt::project::check_push(before, after, |body| {
                match crate::owners::ownership(&owners_dir, body, &book) {
                    crate::owners::Ownership::Mine => false,
                    crate::owners::Ownership::Foreign => true,
                    crate::owners::Ownership::Unreadable(e) => {
                        unreadable.borrow_mut().get_or_insert(format!("{body}: {e}"));
                        false
                    }
                }
            });
            if let Some(e) = unreadable.into_inner() {
                return Err(SyncError::Store(format!("owner record unreadable: {e}")));
            }
            verdict.map_err(|refusals| {
                SyncError::Refused(
                    refusals
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })
        })
    })
    .await;

    match result {
        Ok(Ok(round)) => {
            // A structure change from a device leaves git owed a write, exactly as a
            // body change does. `user:` has no git representation and marks nothing, and
            // bookkeeping (word goals, new links' defaults) is in no version of the book.
            if round.changed && !round.only_bookkeeping && let Some(book_id) = book_id {
                note_canonical_change(state, book_id, doc_id);
            }
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/octet-stream")],
                round.reply,
            )
                .into_response()
        }
        // A message we can't decode is the client's fault and is not retryable.
        Ok(Err(SyncError::BadMessage(msg))) => (StatusCode::BAD_REQUEST, msg).into_response(),
        // Same answer, and the same reasoning, as the body path: 409 rather than a flag
        // in the reply, so an older client backs off instead of merging two documents
        // that share no origin. The client fetches the canonical copy and replaces its
        // own.
        Ok(Err(SyncError::UnrelatedHistory)) => (
            StatusCode::CONFLICT,
            "this document shares no history with the canonical one; fetch it and replace \
             your copy",
        )
            .into_response(),
        // A pushed project write that breaks the document's rules (phase P, P3): refused
        // whole, nothing stored. 409, like §D8: the device fetches the canonical copy and
        // replaces its own, keeping it as a rescued copy.
        Ok(Err(SyncError::Refused(why))) => {
            eprintln!("[sync] {doc_id}: push refused: {why}");
            (
                StatusCode::CONFLICT,
                axum::Json(serde_json::json!({
                    "error": "invalid_project_write",
                    "reason": why,
                })),
            )
                .into_response()
        }
        Ok(Err(e)) => {
            eprintln!("[sync] {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(e) => {
            eprintln!("[sync] worker panicked: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// `docs` without the bodies another book owns (`owners`): a structure naming them does
/// not make them this book's, so their heads are not listed either.
/// An unknown owner (unreadable record) stays listed: absence from heads must never be
/// how a body disappears, and the round itself then answers 500.
fn only_this_books(crdt_dir: &std::path::Path, book_id: &str, docs: Vec<String>) -> Vec<String> {
    docs.into_iter()
        .filter(|d| {
            !sync::is_body_doc(d)
                || crate::owners::ownership(crdt_dir, d, book_id) != crate::owners::Ownership::Foreign
        })
        .collect()
}

/// For a project-backed book (phase P, P2): its `project:` document and every body its
/// live nodes name — what `/sync/heads` lists. `None` for any other book (and for a
/// flagged book whose project is refused or not creatable yet, which is still served
/// from `book:`). A project that cannot be read lists the `project:` document alone, so
/// the client still learns where the structure is.
async fn project_heads_docs(state: &AppState, book_id: &str) -> Option<Vec<String>> {
    if !state.is_project_book(book_id) {
        return None;
    }
    match crate::projects::ensure(state, book_id).await {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e) => eprintln!("[sync] heads {book_id}: {e}"),
    }
    let mut docs = vec![crate::projects::doc_id(book_id)];
    if let Some(bodies) = crate::projects::body_docs(state, book_id).await {
        docs.extend(bodies.into_iter().filter(|(_, b)| b.live).map(|(id, _)| id));
    }
    Some(docs)
}

/// `410 Gone` for the `book:` document of a project-backed book (phase P, P2): its
/// structure has moved to `project:{id}`, and the `book:` copy is frozen. `500` when
/// which document is live cannot be decided. `None` for anything else — and for a
/// `book:` document only once any fold-back owed is done ([`crate::projects::mode`]), so
/// nothing reads it before.
async fn moved_to_project(state: &AppState, book_id: &str, doc_id: &str) -> Option<Response> {
    if doc_id != format!("book:{book_id}") {
        return None;
    }
    match crate::projects::mode(state, book_id).await {
        crate::projects::Mode::Book => None,
        crate::projects::Mode::Project => Some(gone_to_project(book_id)),
        // The store failed: still refuse, rather than let a client touch `book:`.
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[sync] {doc_id}: {e}");
            Some(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

fn gone_to_project(book_id: &str) -> Response {
    (
        StatusCode::GONE,
        axum::Json(serde_json::json!({
            "error": "moved_to_project",
            "project": crate::projects::doc_id(book_id),
        })),
    )
        .into_response()
}

/// The locks a round (or adoption) holds for its whole read-merge-write.
enum Held {
    /// A book's structure document: the decision and the locks it was made under.
    Decision(#[allow(dead_code)] crate::projects::Decision),
    /// Any other document: its own lock.
    Doc(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>),
}

/// For a round (or adoption) on one of `book_id`'s structure documents: the
/// [`crate::projects::Decision`] it must hold for its whole read-merge-write (the
/// `project:{id}` lock, and the `book:{id}` lock when `book:` is live), made once.
/// `Ok(None)` for any other document (it takes its own lock). `Err` is the answer when
/// the document is not the live one: `410` for `book:` of a project-backed book, `404`
/// for `project:` of a book served from `book:` (rolled back, or refused), `500` when it
/// cannot be decided.
async fn structure_decision(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
) -> Result<Option<crate::projects::Decision>, Response> {
    let project_doc = crate::projects::doc_id(book_id);
    let book_doc = format!("book:{book_id}");
    if doc_id != project_doc && doc_id != book_doc {
        return Ok(None);
    }
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[sync] {doc_id}: cannot tell which structure is live: {e}");
            Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        crate::projects::Mode::Project if doc_id == book_doc => Err(gone_to_project(book_id)),
        crate::projects::Mode::Book if doc_id == project_doc => Err(StatusCode::NOT_FOUND.into_response()),
        crate::projects::Mode::Project | crate::projects::Mode::Book => Ok(Some(decision)),
    }
}

/// The doc type of `doc_id` **if** it is one of `book_id`'s documents, else `None`.
///
/// Membership is the book doc itself, a chapter in its manuscript, or a note in its
/// notes tree. For a cut-over book that is read from the canonical `book:` document
/// (phase F, slice F1): a chapter created on a device becomes syncable the moment its
/// book document reaches the server, rather than when the mirror lands it in git
/// 30s–5min later. Git answers only for a book that is not cut over or has no readable
/// canonical copy yet — absence is not evidence (see `cutover_body`).
///
/// `Err(())` when whose a body is cannot be told (an unreadable owner record, a store
/// error): the route answers 500, never 404, because a client unregisters a document on
/// 404 and this one may well be its own.
async fn doc_type_in_book(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
) -> Result<Option<&'static str>, ()> {
    let Some(doc_type) = named_by_book(state, book_id, doc_id).await? else {
        return Ok(None);
    };
    if !sync::is_body_doc(doc_id) {
        return Ok(Some(doc_type));
    }
    // Named is not enough: the body must be this book's (`owners`). A body nobody owns
    // yet (a chapter made on a device, first pushed now) becomes this book's; one
    // another book owns is not a member, exactly as if it were not named.
    let crdt_dir = state.crdt_dir.clone();
    let (doc, book) = (doc_id.to_string(), book_id.to_string());
    match tokio::task::spawn_blocking(move || crate::owners::claim(&crdt_dir, &doc, &book, "sync")).await {
        Ok(Ok(true)) => Ok(Some(doc_type)),
        Ok(Ok(false)) => {
            eprintln!("[owners] {doc_id}: named by book {book_id} but owned by another book: refused");
            Ok(None)
        }
        Ok(Err(e)) => {
            eprintln!("[owners] {doc_id}: {e}: unavailable");
            Err(())
        }
        Err(e) => {
            eprintln!("[owners] {doc_id}: worker failed: {e}: unavailable");
            Err(())
        }
    }
}

/// Whether `book_id`'s structure names `doc_id`, and as what (before ownership).
///
/// `Err(())` when a project-backed book's project cannot be checked or read (a store
/// error): 500, never the 404 that makes a client drop the document for the session.
async fn named_by_book(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
) -> Result<Option<&'static str>, ()> {
    // A project-backed book (phase P, P2): its project, and the bodies its nodes name.
    if state.is_project_book(book_id) {
        match crate::projects::ensure(state, book_id).await {
            Ok(true) => {
                if doc_id == crate::projects::doc_id(book_id) {
                    return Ok(Some(sync::PROJECT_DOC_TYPE));
                }
                if !sync::is_body_doc(doc_id) {
                    return Ok(None);
                }
                // A verified project that cannot be read now is a read error too.
                let Some(bodies) = crate::projects::body_docs(state, book_id).await else {
                    eprintln!("[sync] {doc_id}: book {book_id}'s project cannot be read: unavailable");
                    return Err(());
                };
                return Ok(bodies.get(doc_id).map(|b| b.doc_type));
            }
            Ok(false) => {}
            Err(e) => {
                eprintln!("[sync] {doc_id}: book {book_id}'s project cannot be checked: {e}: unavailable");
                return Err(());
            }
        }
    }
    Ok(named_by_structure_or_git(state, book_id, doc_id).await)
}

/// [`named_by_book`] for a book served from `book:` (or git, before F6).
async fn named_by_structure_or_git(state: &AppState, book_id: &str, doc_id: &str) -> Option<&'static str> {
    if doc_id == format!("book:{book_id}") {
        return Some("book");
    }
    if let Some(structure) = super::cutover_structure(state, book_id).await {
        return structure_doc_type(&structure, doc_id);
    }
    // Frozen git (F6) says nothing about what a book has now.
    let git = state.live_git()?;
    if let Some(chapter_id) = doc_id.strip_prefix("chapter:") {
        let chapters = git.list_chapters(book_id).await.ok()?;
        return chapters.iter().any(|c| c.id == chapter_id).then_some("chapter");
    }
    if let Some(note_id) = doc_id.strip_prefix("note:") {
        let (notes, _tree) = git.list_notes(book_id).await.ok()?;
        return notes.iter().any(|n| n.id == note_id).then_some("note");
    }
    None
}

/// Membership of a chapter or note body doc in a canonical book structure.
///
/// The canonical document is authoritative here in both directions: a chapter the
/// mirror has not written to git yet is a member, and one deleted on a device (still in
/// git until the mirror catches up) is not.
fn structure_doc_type(structure: &plotweb_crdt::BookStructure, doc_id: &str) -> Option<&'static str> {
    if let Some(chapter_id) = doc_id.strip_prefix("chapter:") {
        return structure
            .chapters
            .iter()
            .any(|(id, _)| id == chapter_id)
            .then_some("chapter");
    }
    if let Some(note_id) = doc_id.strip_prefix("note:") {
        return structure.note_titles.contains_key(note_id).then_some("note");
    }
    None
}
