use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use crate::auth::AuthSession;
use crate::routes::verify_book_ownership;
use crate::AppState;

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(q): Query<super::UnreadableQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    let mut unreadable = super::OnUnreadable::param(q.unreadable.as_deref());
    match list_chapters_inner(&state, &book_id, &mut unreadable).await {
        Ok(chapters) => (StatusCode::OK, Json(json!(Listed::mark(chapters, &unreadable.marked)))),
        // Not an empty list. A failed read and a book with no chapters are different
        // answers, and collapsing them lets the client seed an authoritative local
        // document from a failure — after which the book really is empty until
        // something happens to refill it.
        Err(e) => {
            eprintln!("Failed to list chapters for {book_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to list chapters" })),
            )
        }
    }
}

/// A book's chapters in order, as `GET /api/books/{id}/chapters` serves them (and the
/// MCP tools read them). A body that cannot be read is left to `unreadable`: `Err`, or a mark.
pub(crate) async fn list_chapters_inner(
    state: &AppState,
    book_id: &str,
    unreadable: &mut super::OnUnreadable,
) -> Result<Vec<Chapter>, String> {
    // Cut over: everything comes from the canonical store (phase F, F3) — order and
    // titles from the structure document, bodies, counts and timestamps from each
    // chapter's own document and manifest — with git consulted only for a value the
    // store does not have yet. A chapter the canonical copy knows and git does not is
    // one created on a device whose mirror write has not landed; it is listed rather
    // than hidden, or it would vanish from the sidebar for half a minute after someone
    // adds it on their phone.
    if let Some(structure) = super::cutover_structure(state, book_id).await {
        let git = match state.live_git() {
            Some(git) => git.list_chapters(book_id).await.unwrap_or_default(),
            None => Vec::new(),
        };
        // Each body by the name its node gives (phase P, P7a; `chapter:{id}` on a book
        // not served from a project).
        let names = super::body_names(state, book_id).await?;
        // An unreadable body fails the whole read rather than listing a blank chapter
        // (phase F, F6), unless the caller can show which it is: export, beta and MCP read
        // through here too.
        return structure
            .chapters
            .iter()
            .enumerate()
            .map(|(i, (id, title))| {
                let git = git.iter().find(|c| &c.id == id).cloned();
                let doc = chapter_doc(names.as_ref(), id);
                super::canonical_chapter_from(state, book_id, i, id, title, git, &doc, unreadable)
            })
            .collect();
    }
    // Not a failed read and an empty book: see `list`. Frozen git (F6) is no copy of
    // the book, so a book without a readable canonical structure is a failed read.
    let Some(git) = state.live_git() else {
        return Err(format!("book:{book_id}: no readable canonical structure"));
    };
    let chapters = git
        .list_chapters(book_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(chapters
        .into_iter()
        .map(|ch| Chapter {
            id: ch.id,
            book_id: book_id.to_string(),
            title: ch.title,
            content: ch.content,
            sort_order: ch.sort_order,
            word_count: ch.word_count,
            created_at: ch.created_at,
            updated_at: ch.updated_at,
        })
        .collect())
}

/// The body a chapter of the legacy list reads from: the one its node names on a
/// project-backed book (a node without one reads from `chapter:{id}`, which it does not
/// have: blank), else `chapter:{id}`.
fn chapter_doc(names: Option<&std::collections::HashMap<String, Option<String>>>, id: &str) -> String {
    names
        .and_then(|n| n.get(id).cloned().flatten())
        .unwrap_or_else(|| format!("chapter:{id}"))
}

/// A live node below a manuscript or in the notes of a project, as a chapter (its
/// body read by the name its node gives; position 0, which no caller of a nested node
/// reads). `None` for a node that is not there, is in the trash, is a manuscript root, or
/// has no body (the chapter editor opens that one read-only).
async fn project_node(state: &AppState, book_id: &str, id: &str) -> Result<Option<Chapter>, String> {
    let project = match crate::projects::current(state, book_id).await {
        crate::projects::Current::Project(project) => project,
        crate::projects::Current::NotProject => return Ok(None),
        crate::projects::Current::Unavailable(e) => return Err(e),
    };
    let tree = project.tree();
    let Some(record) = tree.record(id).filter(|r| tree.is_live(id) && r.kind == plotweb_common::tree::Kind::Node)
    else {
        return Ok(None);
    };
    let Some(doc) = record.body.clone() else { return Ok(None) };
    super::canonical_chapter_from(state, book_id, 0, id, &record.title, None, &doc, &mut super::OnUnreadable::refuse())
        .map(Some)
}

pub async fn get(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, chapter_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match get_chapter_inner(&state, &book_id, &chapter_id).await {
        Ok(Some(chapter)) => (StatusCode::OK, Json(serde_json::to_value(chapter).unwrap())),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "chapter not found" })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": CHAPTER_UNREADABLE, "detail": e })),
        ),
    }
}

/// One chapter as `GET /api/books/{id}/chapters/{cid}` serves it (and the MCP tools
/// read it): `Ok(None)` when it does not exist, `Err` when its body exists but cannot
/// be read and there is nothing to serve instead.
pub(crate) async fn get_chapter_inner(
    state: &AppState,
    book_id: &str,
    chapter_id: &str,
) -> Result<Option<Chapter>, String> {
    // Cut over: the canonical structure decides whether the chapter exists at all —
    // one created on a device is readable before git has it, and one deleted on a
    // device is gone before git drops it — and the store supplies the rest (F3).
    if let Some(structure) = super::cutover_structure(state, book_id).await {
        let Some((position, (id, title))) = structure
            .chapters
            .iter()
            .enumerate()
            .find(|(_, (id, _))| id == chapter_id)
        else {
            // The chapter editor opens any node that has a role, wherever it sits (a
            // nested scene, a scene cut to the notes, an excluded one), so it reads any
            // live node of a project by its body (phase P, P7c; since P7d with the
            // binder or without, so a book that opens read-only shows all its text).
            return project_node(state, book_id, chapter_id).await;
        };
        let git = match state.live_git() {
            Some(git) => git.get_chapter(book_id, chapter_id).await.ok(),
            None => None,
        };
        let names = super::body_names(state, book_id).await?;
        let doc = chapter_doc(names.as_ref(), id);
        let refuse = &mut super::OnUnreadable::refuse();
        return super::canonical_chapter_from(state, book_id, position, id, title, git, &doc, refuse).map(Some);
    }
    let Some(git) = state.live_git() else { return Ok(None) };
    let Ok(ch) = git.get_chapter(book_id, chapter_id).await else { return Ok(None) };
    // No canonical structure: git answers, with the body from the canonical document
    // when there is a readable one (see routes::cutover_body).
    let content = match super::cutover_body(
        state,
        book_id,
        &format!("chapter:{}", ch.id),
        &ch.content,
        plotweb_crdt::BodyKind::Chapter,
    ) {
        super::CutoverRead::Git => ch.content,
        super::CutoverRead::Canonical(content) => content,
    };
    Ok(Some(Chapter {
        id: ch.id,
        book_id: book_id.to_string(),
        title: ch.title,
        content,
        sort_order: ch.sort_order,
        word_count: ch.word_count,
        created_at: ch.created_at,
        updated_at: ch.updated_at,
    }))
}

pub async fn create(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<CreateChapterRequest>,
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

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    // Canonical first (phase F, F2): appended to the book document's own chapter list,
    // so nothing else in it is rewritten. Git follows as the mirror.
    let canonical = {
        let (id, title) = (id.clone(), req.title.clone());
        let (tid, ttitle) = (id.clone(), title.clone());
        super::edit_cutover_structure(
            &state,
            &book_id,
            move |s| {
                s.chapters.push((id, title));
                Ok(Vec::new())
            },
            move |p| crate::native::add_chapter(p, &tid, &ttitle),
        )
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.create_chapter(&book_id, &id, &req.title, &now).await,
        None => Err(plotweb_git::error::GitStoreError::ReadOnly),
    };
    match mirrored {
        Ok(ch) => {
            if canonical.is_legacy() {
                super::apply_cutover_structure(&state, &book_id, &[]).await;
            }
            let chapter = Chapter {
                id: ch.id,
                book_id,
                title: ch.title,
                content: ch.content,
                sort_order: ch.sort_order,
                word_count: ch.word_count,
                created_at: ch.created_at,
                updated_at: ch.updated_at,
            };
            (StatusCode::CREATED, Json(serde_json::to_value(chapter).unwrap()))
        }
        // The chapter exists — the canonical document is the book now — and the mirror
        // will land it in git (or, once git is frozen, nothing will: it never needed to).
        // Answer with what was created.
        Err(e) if !canonical.is_legacy() => {
            if state.git_is_live() {
                eprintln!("[cutover] book:{book_id}: chapter {id} is canonical, git will catch up: {e}");
            }
            let sort_order = super::cutover_structure(&state, &book_id)
                .await
                .and_then(|s| s.chapters.iter().position(|(cid, _)| *cid == id))
                .unwrap_or(0) as i64;
            let chapter = Chapter {
                id,
                book_id,
                title: req.title,
                content: String::new(),
                sort_order,
                word_count: 0,
                created_at: now.clone(),
                updated_at: now,
            };
            (StatusCode::CREATED, Json(serde_json::to_value(chapter).unwrap()))
        }
        Err(e) => {
            eprintln!("Failed to create chapter: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to create chapter" })),
            )
        }
    }
}

/// A text write to a top-level node that has no body of its own (phase P, P7a).
pub const NO_TEXT_OF_ITS_OWN: &str = "this part has no text of its own";

pub async fn update(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, chapter_id)): Path<(String, String)>,
    Json(req): Json<UpdateChapterRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // The body is the one the chapter's node names on a project-backed book (phase P,
    // P7a): a scene moved to the top level keeps `node:{id}`, and `chapter:{id}` there
    // would be a document no node names (the text lost). A top-level node with no body
    // (a part, a container) has no text to write: a request carrying some is refused
    // (409), nothing written; the binder gives a node a body (P7c).
    // Only a request carrying text resolves (and owner-checks) the body: a title-only
    // rename touches no body and answers exactly as it always has.
    let legacy_doc = format!("chapter:{chapter_id}");
    let doc_id = if req.content.is_none() {
        legacy_doc
    } else {
        match super::body_target(&state, &book_id, &chapter_id, legacy_doc).await {
            Ok(super::BodyTarget::Doc(doc)) => doc,
            Ok(super::BodyTarget::NoBody) => {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": NO_TEXT_OF_ITS_OWN })),
                );
            }
            Err(e) => {
                eprintln!("[chapters] book:{book_id}: {chapter_id} not saved: {e}");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "failed to save chapter" })),
                );
            }
        }
    };

    // One writer per body. For a cut-over book the canonical document is the source of
    // truth and sync carries the edits, so a whole-state `content` here can only be a
    // stale duplicate: applying it re-inserts text the author has since deleted (the
    // reappearing-sentence bug), and writing it to git would make the two copies
    // disagree. Current clients do not send it; an older one still might, and it is
    // dropped rather than trusted.
    //
    // Anywhere else git *is* the truth and this write is the only thing that reaches
    // it, so it is written exactly as before.
    //
    // The second condition is what two days of silently dropped writes bought: a body
    // is only sync's to carry if the canonical document exists and this build can read
    // it. Without that check a broken canonical copy means git stands down for a writer
    // that cannot deliver, and the edit survives nowhere but the author's browser. When
    // it fails we take the content after all, and say so on the receipt.
    let cut_over = state.cutover.is_cut_over(&book_id);
    let sync_owns_body = cut_over && super::canonical_is_authoritative(&state, &book_id, &doc_id);
    // "Degraded" means git took a body the canonical copy should have carried. With git
    // frozen (F6) the body goes to the canonical copy (creating it if need be), and a
    // write that fails there shows as not durable on the receipt instead.
    let degraded = cut_over && !sync_owns_body && req.content.is_some() && state.git_is_live();

    let carries_content = req.content.is_some();
    let req = UpdateChapterRequest {
        title: req.title,
        content: if sync_owns_body { None } else { req.content },
    };
    // A retitle goes to the canonical document first (phase F, F2), as an edit to this
    // one chapter's title — not as git's whole structure written back.
    let canonical_title = match req.title.clone() {
        Some(title) => {
            let cid = chapter_id.clone();
            let (tid, ttitle) = (cid.clone(), title.clone());
            super::edit_cutover_structure(
                &state,
                &book_id,
                move |s| match s.chapters.iter_mut().find(|(id, _)| *id == cid) {
                    Some(chapter) => {
                        chapter.1 = title;
                        Ok(Vec::new())
                    }
                    None => Err(crate::native::NO_CHAPTER.to_string()),
                },
                move |p| crate::native::rename_chapter(p, &tid, &ttitle),
            )
            .await
        }
        None => super::CanonicalWrite::Legacy,
    };
    if let super::CanonicalWrite::Refused(e) = &canonical_title {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": e })));
    }
    if let Some(reply) = canonical_title.failed_reply() {
        return reply;
    }
    let title_is_canonical = matches!(canonical_title, super::CanonicalWrite::Applied);

    // Once git is frozen (F6) nothing goes there; a body sync does not own is written
    // into the canonical document below instead.
    let mut wrote_to_git = state.git_is_live() && (req.content.is_some() || req.title.is_some());

    let mirrored = match state.live_git() {
        Some(git) => git.update_chapter(&book_id, &chapter_id, &req).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        // A title-only write the canonical document has already taken is done: git is
        // the mirror, and it will catch up. Anything carrying content git was meant to
        // hold is still a failed save.
        if title_is_canonical && req.content.is_none() {
            eprintln!("[cutover] book:{book_id}: title of {chapter_id} is canonical, git will catch up: {e}");
            wrote_to_git = false;
        } else {
            eprintln!("Failed to update chapter: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to save chapter" })),
            );
        }
    }

    // The canonical copy could not carry this body, so stop it advertising itself as a
    // syncing client's responsibility. Until it is repaired, git is where this body
    // lives; a stale claim would make the next write stand down all over again. (With
    // git frozen there is no such place: the write below goes to the canonical copy.)
    if degraded && state.git_is_live() {
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        if let Ok(Err(e)) =
            tokio::task::spawn_blocking(move || crate::sync::disown_canonical(&crdt_dir, &doc))
                .await
        {
            eprintln!("[cutover] {doc_id}: could not clear a stale sync claim: {e}");
        }
    }

    // Cut over: the write also lands *in* the canonical document, as an edit. Git has
    // just taken the same content, which is what keeps it a live mirror — and what
    // makes the flag reversible to current content rather than to cutover-day content.
    // `req.content` is already `None` when sync owns this body, so the canonical
    // document is left to sync — which is the whole point.
    let applied_to_canonical = match req.content.as_deref() {
        Some(content) => {
            super::apply_cutover_body(
                &state,
                &book_id,
                &doc_id,
                "chapter",
                content,
                plotweb_crdt::BodyKind::Chapter,
            )
            .await
        }
        None => false,
    };
    // Only when a title came with the request. An autosave carries content alone, and
    // re-reading the whole book on every keystroke's worth of save would be a real cost
    // for a structure that did not move.
    if req.title.is_some() && !title_is_canonical {
        super::apply_cutover_structure(&state, &book_id, &[]).await;
    }

    let mut receipt = SaveReceipt {
        git: wrote_to_git,
        canonical: applied_to_canonical,
        deferred_to_sync: sync_owns_body,
        warning: None,
    };
    receipt.warning = super::save_warning(degraded, carries_content, receipt.is_durable());
    (StatusCode::OK, Json(serde_json::to_value(receipt).unwrap()))
}

pub async fn delete(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, chapter_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // Removal from the parent index *is* the deletion (§D7); the orphaned body document
    // is left in the store, and phase F decides when unreferenced blobs are collected.
    // Named explicitly in `removable`, because an edit cannot drop what it did not name.
    let canonical = {
        let cid = chapter_id.clone();
        let tid = cid.clone();
        super::edit_cutover_structure(
            &state,
            &book_id,
            move |s| {
                s.chapters.retain(|(id, _)| *id != cid);
                Ok(vec![cid])
            },
            move |p| crate::native::delete_chapter(p, &tid),
        )
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.delete_chapter(&book_id, &chapter_id).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to delete chapter: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to delete chapter" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: {chapter_id} deleted canonically, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[chapter_id.clone()]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

pub async fn reorder(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<ReorderChaptersRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // The requested order, applied to the chapters the book document actually has. A
    // client a sync behind may omit a chapter another device just added (it keeps its
    // place, by the edit's no-silent-removal rule) or list one another device just
    // deleted (dropped here, not resurrected).
    let canonical = {
        let order = req.chapter_ids.clone();
        let torder = order.clone();
        super::edit_cutover_structure(
            &state,
            &book_id,
            move |s| {
                let titles: std::collections::HashMap<String, String> =
                    s.chapters.iter().cloned().collect();
                let mut seen = std::collections::HashSet::new();
                s.chapters = order
                    .into_iter()
                    .filter(|id| seen.insert(id.clone()))
                    .filter_map(|id| titles.get(&id).cloned().map(|title| (id, title)))
                    .collect();
                Ok(Vec::new())
            },
            move |p| crate::native::reorder_chapters(p, torder),
        )
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.reorder_chapters(&book_id, &req.chapter_ids).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to reorder chapters: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to reorder chapters" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: reordered canonically, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}
