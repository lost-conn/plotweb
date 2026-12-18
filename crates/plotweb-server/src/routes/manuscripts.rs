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
//!    writes each as a **new** body document (`write_copy_body`: created from the text, a
//!    fresh yrs document with a fresh lineage, no shared history with the source, claimed
//!    for this book);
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
//! **Idempotent by id.** The client mints the new root's id and sends it (`id`); asked
//! again with the same id (its first answer was lost), the server answers **200** with
//! the copy it already made, if that id is a manuscript whose `source` names this one,
//! and makes nothing (409 [`COPY_IN_THE_TRASH`] if that copy has since been trashed). An
//! id already used for anything else is a 409 ([`ID_IN_USE`]), as is a new body name
//! some document already has (nothing is overwritten); the client then mints a new id.
//! Without an id the server mints one (each request a new copy).
//!
//! Answers: 201 `{"manuscript": {"id", "title"}, "source": {"manuscript", "at"}}` (200
//! for the copy already made); 400 for an id that is not one; 404 for a book the user
//! does not own or a `root` that is not a manuscript of it; 409 for a manuscript in the
//! trash ([`IN_THE_TRASH`]), a book without its binder
//! ([`super::import::NO_NEW_MANUSCRIPT`]), a copy already running ([`DUPLICATE_RUNNING`]),
//! an id in use, or a structure write the project refuses; 500 when a body cannot be read
//! or written (nothing copied). The upgrade gate applies (`client_gate::rest_gate`: a
//! session-authenticated REST write).
//!
//! The copy's own body writes do not mark the checkpoint debounce (they are not edits),
//! so the draft's first checkpoint is the baseline recorded here. A crash between the
//! body writes and the structure change leaves claimed bodies no structure names:
//! harmless (nothing names or reads them, no surface counts them). A retry with the same
//! id gets fresh ids for every node, so it collides only on the root's own front matter
//! (`node:{root}`, when the source root has a body): 409 [`ID_IN_USE`], and the client
//! asks again with a new id. Otherwise the retry makes the copy and the orphans stay.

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

pub use plotweb_crdt::project::duplicate::{COPY_IN_THE_TRASH, ID_IN_USE, IN_THE_TRASH};

/// What a duplicate answers while another of the same book is running.
pub const DUPLICATE_RUNNING: &str = "a copy is already being made in this project; try again in a moment";
/// What it answers when a body of the source cannot be read or a copy cannot be written.
pub const NOT_COPIED: &str = "the manuscript could not be copied; nothing was changed";

#[derive(Debug, Default, serde::Deserialize)]
pub struct DuplicateRequest {
    /// The new manuscript's title; absent or blank, the suggestion ("… — draft 2").
    #[serde(default)]
    pub title: Option<String>,
    /// The new root's id, minted by the client so that asking again is safe; absent,
    /// the server mints one.
    #[serde(default)]
    pub id: Option<String>,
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
    let new_root = match req.id {
        Some(id) if plotweb_common::tree::NodeId::from(id.as_str()).is_node_id() => id,
        Some(_) => return reply(StatusCode::BAD_REQUEST, "id must be a node id"),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let Some(_running) = Running::start(&book_id) else {
        return reply(StatusCode::CONFLICT, DUPLICATE_RUNNING);
    };
    duplicate_manuscript(&state, &book_id, &root, req.title.as_deref(), new_root).await
}

/// Hold `book_id`'s single-flight place as a running copy would (tests: the 409).
#[doc(hidden)]
pub fn hold_running(book_id: &str) -> Option<impl Drop> {
    Running::start(book_id)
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
    // The history lock first (before the decision, as a restore takes them), held until
    // the baseline is recorded: the debounce the structure write marks cannot record
    // the copy as an edit before its baseline.
    let history = crate::checkpoint::hold_history(state, book_id).await;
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
        Ok(Copy::Made(made, label)) => (made, label),
        // Asked again: the copy it already made, nothing new.
        Ok(Copy::Already(made)) => return (StatusCode::OK, Json(made)),
        Err(reply) => return reply,
    };
    // Its own history starts here (P9b's per manuscript): a baseline, after the lock.
    let root = made["manuscript"]["id"].as_str().unwrap_or_default().to_string();
    if let Err(e) = crate::checkpoint::record_baseline(state, &history, book_id, &root, label).await {
        eprintln!("[duplicate] book {book_id}: manuscript {root}: no baseline checkpoint: {e}");
    }
    (StatusCode::CREATED, Json(made))
}

/// What [`copy_held`] did.
enum Copy {
    /// Made it: the reply's body and the baseline's label.
    Made(Value, String),
    /// The id names the copy of this manuscript a request before made: its reply.
    Already(Value),
}

/// Steps 1–3 under the held decision, or the answer when nothing was made (every body
/// written removed again).
async fn copy_held(
    state: &AppState,
    book_id: &str,
    source: &str,
    title: Option<&str>,
    new_root: String,
) -> Result<Copy, Reply> {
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
    // The id already used: the copy of this manuscript an earlier request made (its
    // answer lost), or anything else (refused; nothing is written over it).
    if let Some(record) = tree.record(&new_root) {
        return match record.manuscript_source() {
            Some(made) if made.manuscript.as_str() == source && tree.is_deleted(&new_root) => {
                Err(reply(StatusCode::CONFLICT, COPY_IN_THE_TRASH))
            }
            Some(made) if made.manuscript.as_str() == source => Ok(Copy::Already(json!({
                "manuscript": { "id": new_root, "title": record.title },
                "source": { "manuscript": source, "at": made.at },
            }))),
            _ => Err(reply(StatusCode::CONFLICT, ID_IN_USE)),
        };
    }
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

    // Then the new documents: each its own, from the text alone (a new lineage). A name
    // some document (or owner record) already has is refused before anything of it is
    // touched; past that check the name is recorded *before* its write, so a write that
    // fails after claiming it is removed with the rest.
    let mut written: Vec<String> = Vec::with_capacity(plan.bodies.len());
    for body in &plan.bodies {
        let text = texts.get(&body.to).map(String::as_str).unwrap_or_default();
        match write_copy_body(state, book_id, &body.to, text, &mut written).await {
            Ok(()) => {}
            Err(why) => {
                discard(state, book_id, &written).await;
                return Err(why);
            }
        }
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
    Ok(Copy::Made(
        json!({
            "manuscript": { "id": plan.root.0, "title": title },
            "source": { "manuscript": source, "at": at },
        }),
        label,
    ))
}

/// Write `doc` (a name no document has yet) for `book_id` from `text`: claimed for the
/// book, created from the text alone. Refused with 409 [`ID_IN_USE`] if anything is
/// stored under the name or its owner record, before `doc` is added to `written`;
/// otherwise added first, so the caller removes it whatever happens next. Unlike
/// [`super::apply_cutover_body`] it does not mark the checkpoint debounce: a copy is
/// not an edit, and its first checkpoint is the baseline.
async fn write_copy_body(
    state: &AppState,
    book_id: &str,
    doc: &str,
    text: &str,
    written: &mut Vec<String>,
) -> Result<(), Reply> {
    let lock = state.doc_locks.for_doc(doc);
    let _guard = lock.lock().await;
    let crdt_dir = state.crdt_dir.clone();
    let name = doc.to_string();
    let used = tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let stored = crate::sync::store_list(&crdt_dir, &format!("{name}/")).map_err(|e| e.to_string())?;
        Ok(!stored.is_empty() || crate::owners::owner(&crdt_dir, &name)?.is_some())
    })
    .await;
    match used {
        Ok(Ok(false)) => {}
        Ok(Ok(true)) => {
            eprintln!("[duplicate] book {book_id}: {doc} already exists; nothing copied");
            return Err(reply(StatusCode::CONFLICT, ID_IN_USE));
        }
        Ok(Err(e)) => {
            eprintln!("[duplicate] book {book_id}: {doc}: {e}; nothing copied");
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
        Err(e) => {
            eprintln!("[duplicate] book {book_id}: {doc}: worker failed: {e}");
            return Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED));
        }
    }
    written.push(doc.to_string());
    let crdt_dir = state.crdt_dir.clone();
    let (name, book, text) = (doc.to_string(), book_id.to_string(), text.to_string());
    let stored = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if !crate::owners::claim(&crdt_dir, &name, &book, "write")? {
            return Err("owned by another book".into());
        }
        // Every body's manifest says "chapter", whatever its prefix (as every writer).
        crate::sync::apply_body_content(&crdt_dir, &name, "chapter", &text, plotweb_crdt::BodyKind::Chapter)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await;
    match stored {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            eprintln!("[duplicate] book {book_id}: {doc} could not be written: {e}; nothing copied");
            Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED))
        }
        Err(e) => {
            eprintln!("[duplicate] book {book_id}: {doc}: write worker failed: {e}");
            Err(reply(StatusCode::INTERNAL_SERVER_ERROR, NOT_COPIED))
        }
    }
}

/// Remove the bodies a refused copy wrote (fresh documents no structure names).
async fn discard(state: &AppState, book_id: &str, docs: &[String]) {
    for doc in docs {
        super::discard_body(state, book_id, doc, "[duplicate]").await;
    }
}
