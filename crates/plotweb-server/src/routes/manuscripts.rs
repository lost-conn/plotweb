//! Duplicate as draft (phase P, P9e; `docs/phase-p9-manuscripts.md` §4):
//! `POST /api/books/{id}/manuscripts/{root}/duplicate {title}`.
//!
//! A copy of manuscript `root` as a new manuscript of the same project, made by the
//! server because only the server is sure to hold every body (§4.2). Under the project
//! lock (a [`crate::projects::Decision`], so `project:` before any body's lock), it:
//!
//! 1. plans the copy on the stored project ([`plotweb_crdt::project::duplicate::plan`]):
//!    the source's whole live subtree (Q2 (b)), each copied node a fresh id, each body a
//!    new name (`chapter:` under the root, `node:` deeper);
//! 2. reads every source body as the server holds it (this book's only: `owners`) and
//!    writes each as a **new** body document ([`super::apply_cutover_body`]: created from
//!    the text, a fresh yrs document with a fresh lineage, no shared history with the
//!    source, claimed for this book);
//! 3. makes the root and every node in **one** native change
//!    ([`plotweb_crdt::project::duplicate::duplicate`], through
//!    [`crate::projects::edit_native`]), the root recording `source: {manuscript, at}` and
//!    each node the one it was copied from.
//!
//! A refused or failed structure write removes every body step 2 wrote (import's rule):
//! nothing is left behind. Once made, the new manuscript gets a baseline checkpoint of its
//! own ([`crate::checkpoint::record_baseline`]); feedback, beta links and history stay
//! with the source (Q3 (a)). Single-flight per book: a second request while one runs is
//! a 409 ([`DUPLICATE_RUNNING`]).
//!
//! Answers: 201 `{"manuscript": {"id", "title"}, "source": {"manuscript", "at"}}`; 404
//! for a book the user does not own or a `root` that is not a manuscript of it; 409 for a
//! manuscript in the trash ([`IN_THE_TRASH`]), a book without its binder
//! ([`super::import::NO_NEW_MANUSCRIPT`]), a copy already running, or a structure write
//! the project refuses; 500 when a body cannot be read or written (nothing copied). The
//! upgrade gate applies (`client_gate::rest_gate`: a session-authenticated REST write).

use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use plotweb_crdt::project::duplicate::{self, PlanRefusal};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::AuthSession;
use crate::routes::verify_book_ownership;

pub use plotweb_crdt::project::duplicate::IN_THE_TRASH;

/// What a duplicate answers while another of the same book is running.
pub const DUPLICATE_RUNNING: &str = "a copy is already being made in this project; try again in a moment";
/// What it answers when a body of the source cannot be read or a copy cannot be written.
pub const NOT_COPIED: &str = "the manuscript could not be copied; nothing was changed";

#[derive(Debug, Default, serde::Deserialize)]
pub struct DuplicateRequest {
    /// The new manuscript's title; absent or blank, the suggestion ("… — draft 2").
    #[serde(default)]
    pub title: Option<String>,
}

/// The books with a duplicate running.
static RUNNING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// A book's place in [`RUNNING`], given up when dropped.
struct Running(String);

impl Running {
    fn start(book_id: &str) -> Option<Running> {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        running.insert(book_id.to_string()).then(|| Running(book_id.to_string()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

type Reply = (StatusCode, Json<Value>);

fn reply(status: StatusCode, error: &str) -> Reply {
    (status, Json(json!({ "error": error })))
}

/// POST /api/books/{book_id}/manuscripts/{root}/duplicate
pub async fn duplicate(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, root)): Path<(String, String)>,
    Json(req): Json<DuplicateRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return reply(StatusCode::NOT_FOUND, "book not found");
    }
    if !state.is_binder_book(&book_id) {
        return reply(StatusCode::CONFLICT, super::import::NO_NEW_MANUSCRIPT);
    }
    let Some(_running) = Running::start(&book_id) else {
        return reply(StatusCode::CONFLICT, DUPLICATE_RUNNING);
    };
    duplicate_manuscript(&state, &book_id, &root, req.title.as_deref(), uuid::Uuid::new_v4().to_string()).await
}

/// The copy itself (see the module docs), as root `new_root`. Public for the tests,
/// which name the new root to provoke a structure refusal.
#[doc(hidden)]
pub async fn duplicate_manuscript(
    state: &AppState,
    book_id: &str,
    source: &str,
    title: Option<&str>,
    new_root: String,
) -> Reply {
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        crate::projects::Mode::Project => {}
        crate::projects::Mode::Book => return reply(StatusCode::CONFLICT, super::import::NO_NEW_MANUSCRIPT),
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[duplicate] book {book_id}: cannot tell which structure is live: {e}");
            return reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED);
        }
    }
    let made = decision.scope(copy_held(state, book_id, source, title, new_root)).await;
    drop(decision);
    let (made, label) = match made {
        Ok(made) => made,
        Err(reply) => return reply,
    };
    // Its own history starts here (P9b's per manuscript): a baseline, after the lock.
    let root = made["manuscript"]["id"].as_str().unwrap_or_default().to_string();
    if let Err(e) = crate::checkpoint::record_baseline(state, book_id, &root, label).await {
        eprintln!("[duplicate] book {book_id}: manuscript {root}: no baseline checkpoint: {e}");
    }
    (StatusCode::CREATED, Json(made))
}

/// Steps 1–3 under the held decision: the reply's body and the baseline's label, or the
/// answer when nothing was made (every body written removed again).
async fn copy_held(
    state: &AppState,
    book_id: &str,
    source: &str,
    title: Option<&str>,
    new_root: String,
) -> Result<(Value, String), Reply> {
    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let loaded = tokio::task::spawn_blocking(move || crate::projects::load_blocking(&crdt_dir, &book)).await;
    let project = match loaded {
        Ok(Ok(Some((project, _)))) => project,
        Ok(Ok(None)) => return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED)),
        Ok(Err(e)) => {
            eprintln!("[duplicate] book {book_id}: project unreadable: {e}");
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
        Err(e) => {
            eprintln!("[duplicate] book {book_id}: read worker failed: {e}");
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
    };
    let tree = project.tree();
    let plan = match duplicate::plan(&tree, source, &new_root, || uuid::Uuid::new_v4().to_string()) {
        Ok(plan) => plan,
        Err(PlanRefusal::NotAManuscript) => return Err(reply(StatusCode::NOT_FOUND, "manuscript not found")),
        Err(PlanRefusal::InTheTrash) => return Err(reply(StatusCode::CONFLICT, IN_THE_TRASH)),
    };
    let title = duplicate::title_or_suggestion(&tree, source, title);
    let source_title = tree.record(source).map(|r| r.title.clone()).unwrap_or_default();
    let at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    // Every source text first: a body that cannot be read copies nothing.
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    for body in &plan.bodies {
        let text = match super::read_canonical_body(state, book_id, &body.from) {
            super::BodyRead::Content(text) => text,
            // Never written, or another book's: this book holds no text for it.
            super::BodyRead::Absent => String::new(),
            super::BodyRead::Unreadable(e) => {
                eprintln!("[duplicate] book {book_id}: {e}; nothing copied");
                return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
            }
        };
        texts.insert(body.to.clone(), text);
    }

    // Then the new documents: each its own, from the text alone (a new lineage).
    let mut written: Vec<String> = Vec::with_capacity(plan.bodies.len());
    for body in &plan.bodies {
        let doc_type = if body.to.starts_with("chapter:") { "chapter" } else { "node" };
        let stored = super::apply_cutover_body(
            state,
            book_id,
            &body.to,
            doc_type,
            texts.get(&body.to).map(String::as_str).unwrap_or_default(),
            plotweb_crdt::BodyKind::Chapter,
        )
        .await;
        if !stored {
            eprintln!("[duplicate] book {book_id}: {} could not be written; nothing copied", body.to);
            discard(state, book_id, &written).await;
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
        written.push(body.to.clone());
    }

    // The structure, in one change.
    let (tplan, ttitle, tat) = (plan.clone(), title.clone(), at.clone());
    let outcome = crate::projects::edit_native(state, book_id, move |p| {
        duplicate::duplicate(p, &tplan, &ttitle, &tat, &texts)
    })
    .await;
    let changed = matches!(outcome, crate::projects::Outcome::Applied(true));
    match super::project_write(state, book_id, outcome) {
        super::CanonicalWrite::Applied if changed => {}
        super::CanonicalWrite::Applied => {
            // Nothing moved: never, for a copy (it always makes a root).
            discard(state, book_id, &written).await;
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
        super::CanonicalWrite::Refused(e) => {
            discard(state, book_id, &written).await;
            return Err(reply(StatusCode::CONFLICT, &e));
        }
        write => {
            discard(state, book_id, &written).await;
            return Err(write.failed_reply().unwrap_or_else(|| reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED)));
        }
    }
    super::claim_book_bodies(state, book_id).await;
    let label = format!("Copied from \u{201c}{source_title}\u{201d}");
    Ok((
        json!({
            "manuscript": { "id": plan.root.0, "title": title },
            "source": { "manuscript": source, "at": at },
        }),
        label,
    ))
}

/// Remove the bodies a refused copy wrote (fresh documents no structure names).
async fn discard(state: &AppState, book_id: &str, docs: &[String]) {
    for doc in docs {
        super::discard_body(state, book_id, doc, "[duplicate]").await;
    }
}
