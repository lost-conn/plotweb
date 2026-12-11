//! Version history.
//!
//! For a cut-over book with checkpoints (phase F, F5) the history is **checkpoints** of
//! the canonical store (see [`crate::checkpoint`]), newest first, followed by the
//! book's git log from before its first checkpoint, marked `archived` so the panel
//! draws a "before <date>" divider above it. An id in the `{commit}` segment is a
//! checkpoint when it starts with `cp-` and a git commit otherwise.
//!
//! A book with no checkpoints — not cut over, no canonical copy yet, or one whose
//! capture keeps failing — lists its whole git log, exactly as before F5.
//!
//! The two parts page separately with `?archived=false` (checkpoints; for a book
//! without any, its git log) and `?archived=true` (the archive), so neither can push
//! the other out of reach. Without `archived` the response is the two concatenated
//! and paged as one list, which is what clients before that change read.
//!
//! Git-era entries stay previewable and diffable from git (read-only). Restoring any
//! version of a book that has a canonical copy writes it forward through the
//! canonical store; git is never rewound. Anything else keeps the old git restore.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::AuthSession;
use crate::checkpoint::{self, Checkpoint, RestoreError, Snapshot};
use crate::routes::verify_book_ownership;
use crate::AppState;

#[derive(Deserialize)]
pub struct HistoryQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
    /// `false`: only the recent part (checkpoints, or the git log of a book without
    /// any); `true`: only the archive. Absent: both, as one list.
    pub archived: Option<bool>,
}

fn default_limit() -> usize {
    50
}

#[derive(Deserialize)]
pub struct DiffQuery {
    /// Compare against this checkpoint instead of the one before.
    pub against: Option<String>,
}

type Reply = (StatusCode, Json<Value>);

fn not_found(msg: &str) -> Reply {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}

fn server_error(msg: &str) -> Reply {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": msg })))
}

const UNAVAILABLE: &str = "this version is no longer available";

/// A checkpoint of this book and its snapshot. `Err` is the reply to send.
async fn checkpoint_snapshot(
    state: &AppState,
    book_id: &str,
    id: &str,
) -> Result<(Vec<Checkpoint>, usize, Snapshot), Reply> {
    let all = checkpoint::list(state, book_id).await;
    let Some(pos) = all.iter().position(|c| c.id == id) else {
        return Err(not_found("version not found"));
    };
    match checkpoint::load_snapshot(state, book_id, &all[pos]).await {
        Some(snapshot) => Ok((all, pos, snapshot)),
        None => Err(not_found(UNAVAILABLE)),
    }
}

fn git_chapter(book_id: &str, ch: plotweb_git::ChapterData) -> Chapter {
    Chapter {
        id: ch.id,
        book_id: book_id.to_string(),
        title: ch.title,
        content: ch.content,
        sort_order: ch.sort_order,
        word_count: ch.word_count,
        created_at: ch.created_at,
        updated_at: ch.updated_at,
    }
}

fn entry(c: &Checkpoint) -> CommitInfo {
    CommitInfo {
        oid: c.id.clone(),
        message: c.label.clone(),
        created_at: c.at.clone(),
        archived: false,
    }
}

fn ok_list(list: Vec<CommitInfo>) -> Reply {
    (StatusCode::OK, Json(serde_json::to_value(list).unwrap()))
}

/// The book's checkpoints: empty for a book that is not cut over.
async fn checkpoints_of(state: &AppState, book_id: &str) -> Vec<Checkpoint> {
    if state.cutover.is_cut_over(book_id) {
        checkpoint::list(state, book_id).await
    } else {
        Vec::new()
    }
}

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    let checkpoints = checkpoints_of(&state, &book_id).await;
    let Some(start) = checkpoint::history_start(&checkpoints) else {
        // No checkpoints: the git log is the whole history, and nothing is archived.
        if query.archived == Some(true) {
            return ok_list(Vec::new());
        }
        // A book created after git was frozen (F6) has no repository, and until its
        // first checkpoint no history at all.
        if !state.books.has_repo(&book_id) {
            return ok_list(Vec::new());
        }
        return match state.books.list_commits(&book_id, query.limit, query.offset).await {
            Ok(commits) => ok_list(commits),
            Err(e) => {
                eprintln!("Failed to list history: {}", e);
                server_error("failed to list history")
            }
        };
    };
    let until = checkpoint::stamp_secs(&start);
    // A book with no git repository (created after F6) simply has no archive.
    let archive = |limit: usize, offset: usize| {
        let state = state.clone();
        let book_id = book_id.clone();
        async move {
            state
                .books
                .list_commits_until(&book_id, until, limit, offset)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|c| CommitInfo { archived: true, ..c })
                .collect::<Vec<_>>()
        }
    };

    match query.archived {
        Some(false) => ok_list(
            checkpoints
                .iter()
                .skip(query.offset)
                .take(query.limit)
                .map(entry)
                .collect(),
        ),
        Some(true) => ok_list(archive(query.limit, query.offset).await),
        None => {
            // Checkpoints first, then the archive, as one list for `offset`/`limit`.
            let mut out: Vec<CommitInfo> = checkpoints
                .iter()
                .skip(query.offset)
                .take(query.limit)
                .map(entry)
                .collect();
            let remaining = query.limit - out.len();
            if remaining > 0 {
                let git_offset = query.offset.saturating_sub(checkpoints.len());
                out.extend(archive(remaining, git_offset).await);
            }
            ok_list(out)
        }
    }
}

/// `GET /api/books/{book_id}/history-start` — when the book's version history began
/// (its first checkpoint), the date the panel puts on the divider above the archive.
/// `{"started_at": null}` for a book without checkpoints.
pub async fn start(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }
    let checkpoints = checkpoints_of(&state, &book_id).await;
    (
        StatusCode::OK,
        Json(json!({ "started_at": checkpoint::history_start(&checkpoints) })),
    )
}

pub async fn list_chapters(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    if is_checkpoint_id(&commit) {
        // Titles, order and counts only: the panel fetches a chapter's body when it is
        // opened, and loading every body of a long book to list it is wasted work.
        return match checkpoint_snapshot(&state, &book_id, &commit).await {
            Ok((all, pos, snapshot)) => {
                let at = all[pos].at.clone();
                // What a reader saw at that version (phase P, P5): its included nodes in
                // reading order (a version 1 snapshot: every chapter). Text a restore
                // kept from outside the manuscript is not one of them (`aside`).
                let chapters: Vec<Chapter> = snapshot
                    .included()
                    .into_iter()
                    .enumerate()
                    .map(|(i, ch)| Chapter {
                        id: ch.id.clone(),
                        book_id: book_id.clone(),
                        title: ch.title.clone(),
                        content: String::new(),
                        sort_order: i as i64,
                        word_count: ch.words,
                        created_at: at.clone(),
                        updated_at: at.clone(),
                    })
                    .collect();
                (StatusCode::OK, Json(serde_json::to_value(chapters).unwrap()))
            }
            Err(reply) => reply,
        };
    }

    match state.books.list_chapters_at_commit(&book_id, &commit).await {
        Ok(chapters) => {
            let chapters: Vec<Chapter> =
                chapters.into_iter().map(|ch| git_chapter(&book_id, ch)).collect();
            (StatusCode::OK, Json(serde_json::to_value(chapters).unwrap()))
        }
        Err(e) => {
            eprintln!("Failed to list chapters at commit: {}", e);
            not_found("commit not found")
        }
    }
}

/// `GET /api/books/{book_id}/history/{commit}/aside`: the text a checkpoint kept from
/// outside the manuscript (phase P, P5: `Snapshot::aside`, recorded just before a
/// restore wrote over it), with its content. Not chapters of the version: restoring
/// the checkpoint does not bring them back. Empty for every other checkpoint and for a
/// git commit.
pub async fn list_aside(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }
    if !is_checkpoint_id(&commit) {
        return (StatusCode::OK, Json(json!([])));
    }
    let (_, _, snapshot) = match checkpoint_snapshot(&state, &book_id, &commit).await {
        Ok(found) => found,
        Err(reply) => return reply,
    };
    let mut out = Vec::new();
    for ch in &snapshot.aside {
        let Some(content) = checkpoint::chapter_content(&state, &book_id, ch).await else {
            return not_found(UNAVAILABLE);
        };
        out.push(json!({
            "id": ch.id,
            "title": ch.title,
            "document": ch.body_doc(),
            "content": content,
            "word_count": ch.words,
        }));
    }
    (StatusCode::OK, Json(Value::Array(out)))
}

pub async fn get_chapter(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit, chapter_id)): Path<(String, String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    if is_checkpoint_id(&commit) {
        let (all, pos, snapshot) = match checkpoint_snapshot(&state, &book_id, &commit).await {
            Ok(found) => found,
            Err(reply) => return reply,
        };
        let Some((i, ch)) = snapshot
            .included()
            .into_iter()
            .enumerate()
            .find(|(_, c)| c.id == chapter_id)
        else {
            return not_found("chapter not found at this version");
        };
        let Some(content) = checkpoint::chapter_content(&state, &book_id, ch).await else {
            return not_found(UNAVAILABLE);
        };
        let at = all[pos].at.clone();
        let chapter = Chapter {
            id: ch.id.clone(),
            book_id,
            title: ch.title.clone(),
            content,
            sort_order: i as i64,
            word_count: ch.words,
            created_at: at.clone(),
            updated_at: at,
        };
        return (StatusCode::OK, Json(serde_json::to_value(chapter).unwrap()));
    }

    match state
        .books
        .get_chapter_at_commit(&book_id, &chapter_id, &commit)
        .await
    {
        Ok(ch) => (
            StatusCode::OK,
            Json(serde_json::to_value(git_chapter(&book_id, ch)).unwrap()),
        ),
        Err(e) => {
            eprintln!("Failed to get chapter at commit: {}", e);
            not_found("chapter not found at commit")
        }
    }
}

/// A git-era version as the chapters a restore writes, and its label.
async fn git_target(
    state: &AppState,
    book_id: &str,
    commit: &str,
) -> Result<(Vec<checkpoint::RestoreChapter>, String), Reply> {
    let mut chapters = match state.books.list_chapters_at_commit(book_id, commit).await {
        Ok(chapters) => chapters,
        Err(e) => {
            eprintln!("Failed to read commit {commit} for restore: {e}");
            return Err(not_found("commit not found"));
        }
    };
    let message = state
        .books
        .list_commits(book_id, usize::MAX, 0)
        .await
        .ok()
        .and_then(|all| all.into_iter().find(|c| c.oid == commit))
        .map(|c| format!("{} ({})", c.message.trim(), c.created_at))
        .unwrap_or_else(|| format!("version {}", &commit[..7.min(commit.len())]));
    chapters.sort_by_key(|c| c.sort_order);
    Ok((
        chapters
            .into_iter()
            .map(|c| checkpoint::RestoreChapter::chapter(c.id, c.title, c.content))
            .collect(),
        message,
    ))
}

/// Restore through git: rewind the repository, then carry that into the canonical
/// copy if there is one to carry it into. Books that are not cut over, or have no
/// canonical copy yet.
async fn git_restore(state: &AppState, book_id: &str, commit: &str) -> Reply {
    // Rewinding a repository is a git write: never once git is frozen (F6).
    let Some(git) = state.live_git() else {
        eprintln!("[history] book:{book_id}: no canonical copy to restore {commit} into, and git is frozen");
        return server_error("this book has no copy to restore into");
    };
    match git.restore_to_commit(book_id, commit).await {
        Ok(()) => {
            super::apply_cutover_restore(state, book_id).await;
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        Err(e) => {
            eprintln!("Failed to restore book: {}", e);
            server_error("failed to restore")
        }
    }
}

pub async fn restore(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    let checkpoint_id = is_checkpoint_id(&commit);
    if !state.cutover.is_cut_over(&book_id) {
        if checkpoint_id {
            // Checkpoints write into the canonical copy, which a book that is not cut
            // over does not read from.
            return not_found("version not found");
        }
        return git_restore(&state, &book_id, &commit).await;
    }

    // What to bring back, and what to call it.
    let target = if checkpoint_id {
        let (all, pos, snapshot) = match checkpoint_snapshot(&state, &book_id, &commit).await {
            Ok(found) => found,
            Err(reply) => return reply,
        };
        let mut chapters = Vec::with_capacity(snapshot.chapters.len());
        for ch in &snapshot.chapters {
            let Some(content) = checkpoint::chapter_content(&state, &book_id, ch).await else {
                return not_found(UNAVAILABLE);
            };
            chapters.push(checkpoint::RestoreChapter::of_snapshot(&snapshot, ch, content));
        }
        (chapters, format!("{} ({})", all[pos].label, all[pos].at))
    } else {
        // A git-era version of a cut-over book: read it from the archive and write it
        // forward like any other, rather than rewinding git (read-only after F6).
        match git_target(&state, &book_id, &commit).await {
            Ok(found) => found,
            Err(reply) => return reply,
        }
    };

    let (chapters, label) = target;
    match checkpoint::restore(&state, &book_id, chapters, &label).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        // No canonical copy to write forward into: git is still the source of truth.
        Err(RestoreError::NoCanonical) if !checkpoint_id => {
            git_restore(&state, &book_id, &commit).await
        }
        Err(RestoreError::Conflict(e)) => {
            eprintln!("[history] book:{book_id}: restore of {commit} refused: {e}");
            super::conflict_reply()
        }
        Err(RestoreError::Unexpressible(e)) => {
            eprintln!("[history] book:{book_id}: restore of {commit} refused: {e}");
            (StatusCode::CONFLICT, Json(json!({ "error": e })))
        }
        Err(e) => {
            eprintln!("[history] book:{book_id}: restore of {commit} failed: {e}");
            let msg = match &e {
                RestoreError::Partial(_) => e.to_string(),
                RestoreError::NoCanonical => "this book has no copy to restore into".into(),
                RestoreError::Failed(_) | RestoreError::Conflict(_) | RestoreError::Unexpressible(_) => {
                    "failed to restore".into()
                }
            };
            server_error(&msg)
        }
    }
}

pub async fn diff(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit)): Path<(String, String)>,
    Query(query): Query<DiffQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    if is_checkpoint_id(&commit) {
        let (all, pos, snapshot) = match checkpoint_snapshot(&state, &book_id, &commit).await {
            Ok(found) => found,
            Err(reply) => return reply,
        };
        // Against the checkpoint before it, or the one asked for. The baseline — the
        // book as it stood when history began — is not a change, so it has no diff.
        let older = match query.against.as_deref() {
            Some(other) => match checkpoint_snapshot(&state, &book_id, other).await {
                Ok((_, _, s)) => Some(s),
                Err(reply) => return reply,
            },
            None => match all.get(pos + 1) {
                Some(prev) => match checkpoint::load_snapshot(&state, &book_id, prev).await {
                    Some(s) => Some(s),
                    None => return not_found(UNAVAILABLE),
                },
                None if all[pos].kind == "baseline" => {
                    let empty = CommitDiff {
                        changed_chapters: Vec::new(),
                    };
                    return (StatusCode::OK, Json(serde_json::to_value(empty).unwrap()));
                }
                None => None,
            },
        };
        let diff = checkpoint::diff(&state, &book_id, older, snapshot).await;
        return (StatusCode::OK, Json(serde_json::to_value(diff).unwrap()));
    }

    match state.books.diff_commit(&book_id, &commit).await {
        Ok(diff) => (StatusCode::OK, Json(serde_json::to_value(diff).unwrap())),
        Err(e) => {
            eprintln!("Failed to compute diff: {}", e);
            not_found("commit not found")
        }
    }
}
