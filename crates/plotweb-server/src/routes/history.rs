//! Version history.
//!
//! For a cut-over book (phase F, F5) the history is **checkpoints** of the canonical
//! store (see [`crate::checkpoint`]), newest first, followed by the book's git log from
//! before checkpoints began, marked `archived` so the panel draws a "before <date>"
//! divider above it. An id in the `{commit}` segment is a checkpoint when it starts
//! with `cp-` and a git commit otherwise.
//!
//! Git-era entries stay previewable and diffable from git (read-only). Restoring any
//! version of a cut-over book writes it forward through the canonical store; git is
//! never rewound. A book that is not cut over keeps the old git-only behaviour.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::AuthSession;
use crate::checkpoint::{self, Checkpoint, Snapshot};
use crate::routes::verify_book_ownership;
use crate::AppState;

#[derive(Deserialize)]
pub struct HistoryQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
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
    match checkpoint::load_snapshot(state, book_id, &all[pos]) {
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

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    if !state.cutover.is_cut_over(&book_id) {
        return match state.books.list_commits(&book_id, query.limit, query.offset).await {
            Ok(commits) => (StatusCode::OK, Json(serde_json::to_value(commits).unwrap())),
            Err(e) => {
                eprintln!("Failed to list history: {}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "failed to list history" })),
                )
            }
        };
    }

    // Checkpoints first, then the git log up to when they began, as one list for
    // `offset`/`limit` to page through.
    let checkpoints = checkpoint::list(&state, &book_id).await;
    let mut out: Vec<CommitInfo> = checkpoints
        .iter()
        .skip(query.offset)
        .take(query.limit)
        .map(|c| CommitInfo {
            oid: c.id.clone(),
            message: c.label.clone(),
            created_at: c.at.clone(),
            archived: false,
        })
        .collect();
    let remaining = query.limit - out.len();
    if remaining > 0 {
        let git_offset = query.offset.saturating_sub(checkpoints.len());
        let until = checkpoint::history_start(&state, &checkpoints)
            .as_deref()
            .and_then(checkpoint::stamp_secs);
        // A book with no git repository (created after F6) simply has no archive.
        let archive = state
            .books
            .list_commits_until(&book_id, until, remaining, git_offset)
            .await
            .unwrap_or_default();
        out.extend(archive.into_iter().map(|c| CommitInfo { archived: true, ..c }));
    }
    (StatusCode::OK, Json(serde_json::to_value(out).unwrap()))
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
                let chapters: Vec<Chapter> = snapshot
                    .chapters
                    .iter()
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
            .chapters
            .iter()
            .enumerate()
            .find(|(_, c)| c.id == chapter_id)
        else {
            return not_found("chapter not found at this version");
        };
        let Some(content) = checkpoint::chapter_content(&state, &book_id, ch) else {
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

pub async fn restore(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, commit)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return not_found("book not found");
    }

    // What to bring back, and what to call it.
    let target = if is_checkpoint_id(&commit) {
        let (all, pos, snapshot) = match checkpoint_snapshot(&state, &book_id, &commit).await {
            Ok(found) => found,
            Err(reply) => return reply,
        };
        let mut chapters = Vec::with_capacity(snapshot.chapters.len());
        for ch in &snapshot.chapters {
            let Some(content) = checkpoint::chapter_content(&state, &book_id, ch) else {
                return not_found(UNAVAILABLE);
            };
            chapters.push(checkpoint::RestoreChapter {
                id: ch.id.clone(),
                title: ch.title.clone(),
                content,
            });
        }
        Some((chapters, format!("{} ({})", all[pos].label, all[pos].at)))
    } else if state.cutover.is_cut_over(&book_id)
        && super::cutover_structure(&state, &book_id).await.is_some()
    {
        // A git-era version of a cut-over book: read it from the archive and write it
        // forward like any other, rather than rewinding git (read-only after F6).
        let chapters = match state.books.list_chapters_at_commit(&book_id, &commit).await {
            Ok(chapters) => chapters,
            Err(e) => {
                eprintln!("Failed to read commit {commit} for restore: {e}");
                return not_found("commit not found");
            }
        };
        let message = state
            .books
            .list_commits(&book_id, usize::MAX, 0)
            .await
            .ok()
            .and_then(|all| all.into_iter().find(|c| c.oid == commit))
            .map(|c| format!("{} ({})", c.message.trim(), c.created_at))
            .unwrap_or_else(|| format!("version {}", &commit[..7.min(commit.len())]));
        let mut chapters: Vec<_> = chapters;
        chapters.sort_by_key(|c| c.sort_order);
        Some((
            chapters
                .into_iter()
                .map(|c| checkpoint::RestoreChapter {
                    id: c.id,
                    title: c.title,
                    content: c.content,
                })
                .collect(),
            message,
        ))
    } else {
        None
    };

    if let Some((chapters, label)) = target {
        return match checkpoint::restore(&state, &book_id, chapters, &label).await {
            Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
            Err(e) => {
                eprintln!("[history] book:{book_id}: restore of {commit} failed: {e}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "failed to restore" })),
                )
            }
        };
    }

    // Not cut over (or no canonical copy yet): git is the source of truth.
    match state.books.restore_to_commit(&book_id, &commit).await {
        Ok(()) => {
            super::apply_cutover_restore(&state, &book_id).await;
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        Err(e) => {
            eprintln!("Failed to restore book: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to restore" })),
            )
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
        // Against the checkpoint before it (none: the book's first, so everything in
        // it is new), or the one asked for.
        let older = match query.against.as_deref() {
            Some(other) => match checkpoint_snapshot(&state, &book_id, other).await {
                Ok((_, _, s)) => Some(s),
                Err(reply) => return reply,
            },
            None => match all.get(pos + 1) {
                Some(prev) => match checkpoint::load_snapshot(&state, &book_id, prev) {
                    Some(s) => Some(s),
                    None => return not_found(UNAVAILABLE),
                },
                None => None,
            },
        };
        let diff = checkpoint::diff(&state, &book_id, older.as_ref(), &snapshot);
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
