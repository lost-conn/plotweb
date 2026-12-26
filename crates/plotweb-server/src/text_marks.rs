//! Which books hold a text with a passage in a text preset, and what a client that does not
//! know its mark is given ([`plotweb_common::text_preset`]).
//!
//! A client below [`PRESET_SCHEMA`] cannot open a text that has the mark, and one that has the
//! text open when a mark arrives stops writing down what is typed. So it must never be handed
//! one; and since what it is shown instead has no mark, it must never put a text of its own in
//! a marked one's place. The project's list of presets does not matter here: such a client
//! leaves it as it is, and a book with presets and no text in one holds nobody.
//!
//! # A book
//!
//! - **Plain**: no body it names holds a mark. It requires what it did before.
//! - **Marked**: at least one does (in the trash counts: that body syncs too). It requires
//!   schema 7, through the ordinary upgrade gate ([`crate::client_gate`]).
//!
//! Plain → marked when a stored body gains its first mark, whoever wrote it: a device's
//! update or adoption, a version restored, a draft copied, a body newly named. Marked → plain
//! when the last one goes. Nothing is recorded for it: the answer is read from the bodies
//! themselves, each once per write of it ([`crate::sync::doc_writes`]), and only when a client
//! below schema 7 asks. A body or a structure that cannot be read keeps its last answer (with
//! none: plain, so nobody is locked out by a read error; the check below still holds).
//!
//! # A client below schema 7
//!
//! | it | and the book | then |
//! | --- | --- | --- |
//! | asks anything of sync | plain | as ever |
//! | asks anything of sync, or writes by REST | marked | 426: it holds the book, keeps every edit on the device, says why |
//! | has the book open | becomes marked | the same, at its next request (its 20 s poll at the latest) |
//! | asked while plain, is answered once marked | | asked again under the body's lock ([`refuse_body`]), before the bytes are sent or an adoption is made |
//! | its update was let through and lands on the mark | | merged: it can only say what it typed, never that a mark is gone |
//! | its REST text was let through and lands on the mark | | dropped, as every REST text for a body that has a document is |
//! | reads by REST (never gated: it shows the book under its banner) | either | the text without the mark ([`for_older_clients`]) |
//! | is updated | | what it typed onto a copy with the document's history merges; onto a text it had from REST, the 409 carry: a paragraph it left alone takes the server's, mark and all, and where both changed one, its copy is kept as a rescued copy |
//!
//! # A value nobody checked
//!
//! A mark that names no preset is kept and shown as normal text. One whose value is
//! no value at all (a list, a fraction) would make the whole text unreadable for everybody,
//! so an update that brings one is refused, 400, nothing stored ([`check`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use plotweb_common::client::{ClientInfo, UpgradeRequired, PRESET_SCHEMA};
use plotweb_common::text_preset::{mentions, without_marks};

use crate::sync::{doc_writes, SyncError};
use crate::AppState;

/// What was last read, by document, with how often it had been written then.
#[derive(Default)]
struct Known {
    bodies: HashMap<String, (u64, bool)>,
    /// The bodies a book names.
    named: HashMap<String, ((u64, u64), Arc<Vec<String>>)>,
}

/// The answers so far.
#[derive(Clone, Default)]
pub struct TextMarks(Arc<Mutex<Known>>);

impl TextMarks {
    /// Whether body `doc_id` holds a mark. Blocking.
    fn holds(&self, crdt_dir: &std::path::Path, doc_id: &str) -> bool {
        // Counted before reading: a write landing meanwhile only makes the next ask read again.
        let writes = doc_writes(doc_id);
        let last = self.0.lock().ok().and_then(|k| k.bodies.get(doc_id).copied());
        if let Some((at, holds)) = last
            && at == writes
        {
            return holds;
        }
        let holds = match crate::sync::canonical_body(crdt_dir, doc_id) {
            Ok(body) => body.is_some_and(|(bytes, _)| plotweb_crdt::body_holds_preset(&bytes)),
            Err(SyncError::Damaged(_)) => last.is_some_and(|(_, holds)| holds),
            Err(e) => {
                eprintln!("[text marks] {doc_id}: {e}");
                return last.is_some_and(|(_, holds)| holds);
            }
        };
        if let Ok(mut known) = self.0.lock() {
            known.bodies.insert(doc_id.to_string(), (writes, holds));
        }
        holds
    }

    fn named(&self, book_id: &str, at: Option<(u64, u64)>) -> Option<Arc<Vec<String>>> {
        let known = self.0.lock().ok()?;
        let (was, docs) = known.named.get(book_id)?;
        at.is_none_or(|at| at == *was).then(|| docs.clone())
    }
}

/// Whether `book_id` is marked (see the module docs).
pub async fn book_is_marked(state: &AppState, book_id: &str) -> bool {
    let at = (doc_writes(&crate::projects::doc_id(book_id)), doc_writes(&format!("book:{book_id}")));
    let named = match state.text_marks.named(book_id, Some(at)) {
        Some(named) => named,
        None => match crate::owners::named_bodies(state, book_id).await {
            Ok(docs) => {
                let docs = Arc::new(docs);
                if let Ok(mut known) = state.text_marks.0.lock() {
                    known.named.insert(book_id.to_string(), (at, docs.clone()));
                }
                docs
            }
            Err(e) => {
                eprintln!("[text marks] book {book_id}: what it names cannot be read: {e}");
                state.text_marks.named(book_id, None).unwrap_or_default()
            }
        },
    };
    let (marks, crdt_dir) = (state.text_marks.clone(), state.crdt_dir.clone());
    tokio::task::spawn_blocking(move || named.iter().any(|doc| marks.holds(&crdt_dir, doc)))
        .await
        .unwrap_or(false)
}

/// `Some(426)` when `client` does not know the mark and body `doc_id` holds one. For a
/// caller holding the body's lock, just before it hands the body out or lets it be replaced:
/// the book's own gate was asked before the lock.
pub async fn refuse_body(state: &AppState, doc_id: &str, client: &ClientInfo) -> Option<Response> {
    if client.schema >= PRESET_SCHEMA || !crate::sync::is_body_doc(doc_id) {
        return None;
    }
    let (marks, crdt_dir, doc) = (state.text_marks.clone(), state.crdt_dir.clone(), doc_id.to_string());
    let holds = tokio::task::spawn_blocking(move || marks.holds(&crdt_dir, &doc)).await.unwrap_or(true);
    holds.then(|| {
        let upgrade = UpgradeRequired::new(PRESET_SCHEMA, client.schema);
        (StatusCode::UPGRADE_REQUIRED, axum::Json(upgrade)).into_response()
    })
}

/// Whether the body `after` may be stored, `before` being what it would replace: refused when
/// it names a mark and no longer reads, and did. (What did not read before is no news.)
pub(crate) fn check(before: Option<&[u8]>, after: &[u8]) -> Result<(), SyncError> {
    if !mentions(after) {
        return Ok(());
    }
    match crate::stored_body::reads(after) {
        Err(e) if before.is_none_or(|b| crate::stored_body::reads(b).is_ok()) => {
            Err(SyncError::BadMessage(format!("the text would no longer read: {e}")))
        }
        _ => Ok(()),
    }
}

/// Middleware: a JSON answer to a client that does not know the mark has none in the texts
/// it carries, wherever they come from (chapters, notes, versions, a reader's page). Inside
/// [`crate::client::track`], which parses the client.
pub async fn for_older_clients(req: Request, next: Next) -> Response {
    let client = req
        .extensions()
        .get::<ClientInfo>()
        .cloned()
        .unwrap_or_else(|| crate::client::client_info(req.headers(), req.uri().query()));
    let response = next.run(req).await;
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if client.schema >= PRESET_SCHEMA || !json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match without_marks(&bytes) {
        None => Response::from_parts(parts, Body::from(bytes)),
        Some(plain) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            Response::from_parts(parts, Body::from(plain))
        }
    }
}
