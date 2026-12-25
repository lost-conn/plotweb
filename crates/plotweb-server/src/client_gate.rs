//! The upgrade gate (phase P, P0): which client schema a book's sync requires.
//!
//! Every sync endpoint for a book asks [`refuse`] first. When the asking client speaks
//! an older schema than [`required_schema`] says the book needs, the answer is
//! `426 Upgrade Required` with `{"error": "upgrade_required", "required_schema": N}`,
//! and the client holds that book: it stops syncing it, keeps every edit on the device
//! and tells the author to update (`plotweb-web/src/sync.rs`). Clients from before P0
//! do not know 426 and treat it like any server error — back off and retry, local work
//! intact — so the gate holds them safely too; they just cannot say why.
//!
//! # Who is refused
//!
//! A book flagged as a project (`PLOTWEB_PROJECTS_BOOKS`, phase P, P2; empty in
//! production) requires schema 2: every sync request for it from an older client gets
//! the 426, and so does every session-authenticated write to it through the REST API
//! ([`rest_gate`]). Bearer (MCP) requests, beta-reader routes and every read are never
//! gated: the agent and readers do not go through the client, and the client needs its
//! reads to show the upgrade banner.
//!
//! A book with its binder on (P7a; every book since P7d) requires schema 4, and 6
//! ([`MANUSCRIPTS_SCHEMA`], P9c) while its project has two or more live manuscripts: a
//! build from before P9c shows every surface for the first manuscript only, so it
//! would export, preview, share and restore the wrong one. Whether a project has
//! several is decided once per write of it ([`several_manuscripts`]).
//!
//! Whatever the book, it requires schema 7 while one of its texts has a passage in a
//! text preset, which an older client cannot open; see [`crate::text_marks`], where a client
//! already in the book when that begins is dealt with too.
//!
//! Any other book requires 0 unless `PLOTWEB_REQUIRE_SCHEMA` says otherwise, and
//! production leaves it unset. The knob exists so tests, e2e and the desktop smoke can
//! drive the client's upgrade state; it can only raise what a book requires, and it gates
//! sync only, never REST.
//!
//! `PLOTWEB_REQUIRE_SCHEMA` holds rules, comma- or whitespace-separated:
//!
//! ```text
//! PLOTWEB_REQUIRE_SCHEMA="<book id>=2,<other book id>=2"
//! PLOTWEB_REQUIRE_SCHEMA="*=2"                  # every book
//! PLOTWEB_REQUIRE_SCHEMA="@/path/to/rules"      # rules read from a file
//! ```
//!
//! A file is re-read whenever it changes (and a missing file means no rules), so the
//! gate can be turned on and off without a restart — which is how the e2e suite lifts
//! it mid-test. Malformed entries are ignored, with a warning.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use plotweb_common::client::{ClientInfo, UpgradeRequired, PRESET_SCHEMA};

use crate::AppState;

/// The variable the gate reads at startup.
pub const ENV: &str = "PLOTWEB_REQUIRE_SCHEMA";

/// Required schemas: one for every book (`*`) and/or per book. The strictest applies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    all: Option<u32>,
    books: HashMap<String, u32>,
}

impl Rules {
    /// Parse `book=N` / `*=N` entries separated by commas or whitespace; `#` starts a
    /// comment that runs to the end of the line.
    pub fn parse(spec: &str) -> Self {
        let mut rules = Rules::default();
        for line in spec.lines() {
            let line = line.split('#').next().unwrap_or("");
            for entry in line.split(|c: char| c == ',' || c.is_whitespace()) {
                if entry.is_empty() {
                    continue;
                }
                let parsed = entry
                    .split_once('=')
                    .and_then(|(k, v)| Some((k.trim(), v.trim().parse::<u32>().ok()?)))
                    .filter(|(k, _)| !k.is_empty());
                match parsed {
                    Some(("*", n)) => rules.all = Some(rules.all.map_or(n, |m| m.max(n))),
                    Some((book, n)) => {
                        let slot = rules.books.entry(book.to_string()).or_insert(n);
                        *slot = (*slot).max(n);
                    }
                    None => eprintln!("[{ENV}] ignoring malformed entry {entry:?}"),
                }
            }
        }
        rules
    }

    fn required_for(&self, book_id: &str) -> u32 {
        let all = self.all.unwrap_or(0);
        let book = self.books.get(book_id).copied().unwrap_or(0);
        all.max(book)
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_none() && self.books.is_empty()
    }
}

#[derive(Debug)]
enum Source {
    Inline(Rules),
    File {
        path: PathBuf,
        /// The file's modification time and length when `rules` was read; `None` for a
        /// file that was missing.
        stamp: Option<(SystemTime, u64)>,
        rules: Rules,
    },
}

#[derive(Debug)]
struct Inner {
    source: Source,
    /// Set by tests (`set_book`/`set_all`), on top of the source. Never set in
    /// production code.
    overrides: Rules,
}

/// The gate's configuration, shared by every clone of the app state.
#[derive(Clone, Debug)]
pub struct ClientGate {
    inner: Arc<RwLock<Inner>>,
}

impl Default for ClientGate {
    fn default() -> Self {
        Self::off()
    }
}

impl ClientGate {
    /// No rules: every book requires schema 0, so nothing is refused.
    pub fn off() -> Self {
        Self::with_source(Source::Inline(Rules::default()))
    }

    /// From `PLOTWEB_REQUIRE_SCHEMA`; unset or empty is [`Self::off`].
    pub fn from_env() -> Self {
        let gate = Self::parse(&std::env::var(ENV).unwrap_or_default());
        if !gate.is_off() {
            eprintln!("[{ENV}] the upgrade gate is configured: {gate:?}");
        }
        gate
    }

    /// From a rules string, or `@path` for a rules file.
    pub fn parse(spec: &str) -> Self {
        let spec = spec.trim();
        match spec.strip_prefix('@') {
            Some(path) => Self::with_source(Source::File {
                path: PathBuf::from(path.trim()),
                stamp: None,
                rules: Rules::default(),
            }),
            None => Self::with_source(Source::Inline(Rules::parse(spec))),
        }
    }

    fn with_source(source: Source) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Inner {
                source,
                overrides: Rules::default(),
            })),
        }
    }

    /// Whether nothing is configured (no rules, no file, no overrides).
    pub fn is_off(&self) -> bool {
        let Ok(inner) = self.inner.read() else {
            return false;
        };
        inner.overrides.is_empty() && matches!(&inner.source, Source::Inline(r) if r.is_empty())
    }

    /// Require `schema` for `book_id` (tests). `0` lifts the requirement.
    pub fn set_book(&self, book_id: &str, schema: u32) {
        if let Ok(mut inner) = self.inner.write() {
            if schema == 0 {
                inner.overrides.books.remove(book_id);
            } else {
                inner.overrides.books.insert(book_id.to_string(), schema);
            }
        }
    }

    /// Require `schema` for every book (tests). `None` lifts it.
    pub fn set_all(&self, schema: Option<u32>) {
        if let Ok(mut inner) = self.inner.write() {
            inner.overrides.all = schema;
        }
    }

    /// The schema `book_id` requires under the current rules.
    pub fn required_for(&self, book_id: &str) -> u32 {
        self.refresh();
        let Ok(inner) = self.inner.read() else {
            return 0;
        };
        let source = match &inner.source {
            Source::Inline(rules) => rules.required_for(book_id),
            Source::File { rules, .. } => rules.required_for(book_id),
        };
        source.max(inner.overrides.required_for(book_id))
    }

    /// Re-read a rules file whose modification time or length has changed.
    fn refresh(&self) {
        let path = match self.inner.read() {
            Ok(inner) => match &inner.source {
                Source::File { path, .. } => path.clone(),
                Source::Inline(_) => return,
            },
            Err(_) => return,
        };
        let stamp = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        let Ok(mut inner) = self.inner.write() else {
            return;
        };
        if let Source::File {
            stamp: held,
            rules,
            ..
        } = &mut inner.source
            && *held != stamp
        {
            *rules = match stamp {
                Some(_) => Rules::parse(&std::fs::read_to_string(&path).unwrap_or_default()),
                None => Rules::default(),
            };
            *held = stamp;
            eprintln!("[{ENV}] rules from {}: {rules:?}", path.display());
        }
    }
}

/// The client schema `book_id` requires of `client`: what [`structure_schema`] says, or
/// [`PRESET_SCHEMA`] (7) if a text of it holds the mark that came with it. Only an older
/// client has that looked up: no other can be refused for it.
pub async fn required_schema(state: &AppState, book_id: &str, client: &ClientInfo) -> u32 {
    let required = structure_schema(state, book_id).await;
    if client.schema >= PRESET_SCHEMA || required >= PRESET_SCHEMA {
        return required;
    }
    match crate::text_marks::book_is_marked(state, book_id).await {
        true => PRESET_SCHEMA,
        false => required,
    }
}

/// The client schema `book_id`'s structure requires: [`MANUSCRIPTS_SCHEMA`] (6) for a book whose
/// binder is switched on and whose project has **two or more live manuscripts** (phase
/// P, P9c: [`several_manuscripts`]), [`crate::binder::REQUIRED_SCHEMA`] (4) for any
/// other book whose binder is switched on ([`AppState::is_binder_book`], phase P, P7a),
/// [`crate::projects::REQUIRED_SCHEMA`] (2) for any other project-backed book
/// ([`AppState::is_project_book`], phase P, P2), else 0 — and never less than
/// `PLOTWEB_REQUIRE_SCHEMA`'s rules ask, which stay as a test and drill knob.
async fn structure_schema(state: &AppState, book_id: &str) -> u32 {
    let rules = state.client_gate.required_for(book_id);
    if state.is_binder_book(book_id) {
        let binder = if several_manuscripts(state, book_id).await {
            MANUSCRIPTS_SCHEMA
        } else {
            crate::binder::REQUIRED_SCHEMA
        };
        rules.max(binder)
    } else if state.is_project_book(book_id) {
        rules.max(crate::projects::REQUIRED_SCHEMA)
    } else {
        rules
    }
}

/// The schema a binder book with several live manuscripts requires (P9c, §6): a P8
/// build (schema 5) would show their view, export, Preview, beta links, typography,
/// history and Find as the first manuscript's.
pub const MANUSCRIPTS_SCHEMA: u32 = plotweb_common::client::MANUSCRIPTS_SCHEMA;

/// The last answer of [`several_manuscripts`] per book, kept for when its project
/// cannot be read.
static SEVERAL: std::sync::LazyLock<std::sync::Mutex<HashMap<String, bool>>> =
    std::sync::LazyLock::new(Default::default);

/// Whether `book_id`'s project has two or more live manuscripts. Read once per write of
/// the project in this process (`crate::beta_frozen::book_manuscripts_checked`, keyed by
/// [`crate::sync::project_writes`], as the binder's flatness is), so a project that did
/// not move costs no store read. One that cannot be read keeps the last answer (with
/// none: one manuscript, so nobody is locked out by a read error), logged.
pub async fn several_manuscripts(state: &AppState, book_id: &str) -> bool {
    match crate::beta_frozen::book_manuscripts_checked(state, book_id).await {
        Ok(known) => {
            let several = known.is_some_and(|m| m.live.len() >= 2);
            if let Ok(mut last) = SEVERAL.lock() {
                last.insert(book_id.to_string(), several);
            }
            several
        }
        Err(e) => {
            let last = SEVERAL.lock().ok().and_then(|m| m.get(book_id).copied());
            eprintln!(
                "[gate] book {book_id}: how many manuscripts it has cannot be read ({e}); {}",
                match last {
                    Some(true) => "keeping the last answer: several",
                    Some(false) => "keeping the last answer: one",
                    None => "taken as one",
                }
            );
            last.unwrap_or(false)
        }
    }
}

/// `Some(426 response)` when `client` is too old for `book_id`; `None` to carry on.
///
/// Called by every book-scoped sync endpoint after the ownership check (so a book the
/// caller cannot see stays a 404) and before anything else, so a held client is
/// refused before membership checks or a `409` could tell it to unregister or replace
/// its copy.
pub async fn refuse(state: &AppState, book_id: &str, client: &ClientInfo) -> Option<Response> {
    let required = required_schema(state, book_id, client).await;
    (client.schema < required).then(|| {
        (
            StatusCode::UPGRADE_REQUIRED,
            axum::Json(UpgradeRequired::new(required, client.schema)),
        )
            .into_response()
    })
}

/// The book a REST path is about: `/api/books/{id}` or `/api/books/{id}/…`.
fn rest_book_id(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/books/")?;
    let id = rest.split('/').next()?;
    (!id.is_empty()).then_some(id)
}

/// Middleware: refuse a session-authenticated **write** (POST, PUT, PATCH, DELETE) to a
/// book-scoped REST route when the client is older than the book requires (phase P,
/// P2: an old client is blocked from a project-backed book entirely, decision 2).
///
/// Only a project-backed book is gated here. `PLOTWEB_REQUIRE_SCHEMA` rules gate sync
/// alone, as in P0: they drive the client's upgrade hold, and a schema-1 client reports a
/// refused REST save as "Save failed" rather than holding (it only knows 426 from sync).
///
/// Sync paths are left to [`refuse`] in their handlers. Requests without a session user
/// (bearer tokens, beta readers, which have their own `/api/beta/…` routes anyway) and
/// books the user does not own (the handler's 404 stays a 404) pass untouched, as does
/// every read. Layered inside [`crate::client::track`], which parses the client.
pub async fn rest_gate(
    axum::extract::State(state): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use axum::http::Method;
    let is_write = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    let path = req.uri().path();
    let book_id = match rest_book_id(path) {
        Some(id) if is_write && !crate::client::is_sync_path(path) => id.to_string(),
        _ => return next.run(req).await,
    };
    if !state.is_project_book(&book_id) {
        return next.run(req).await;
    }
    let client = req
        .extensions()
        .get::<ClientInfo>()
        .cloned()
        .unwrap_or_else(|| crate::client::client_info(req.headers(), req.uri().query()));
    let required = required_schema(&state, &book_id, &client).await;
    if client.schema >= required {
        return next.run(req).await;
    }
    let session = req.extensions().get::<tower_sessions::Session>().cloned();
    let user = match session {
        Some(session) => session
            .get::<String>(crate::auth::USER_ID_KEY)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let Some(user_id) = user else {
        return next.run(req).await;
    };
    if !crate::routes::verify_book_ownership(&state, &book_id, &user_id).await {
        return next.run(req).await;
    }
    (
        StatusCode::UPGRADE_REQUIRED,
        axum::Json(UpgradeRequired::new(required, client.schema)),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_paths_name_their_book() {
        assert_eq!(rest_book_id("/api/books/b1"), Some("b1"));
        assert_eq!(rest_book_id("/api/books/b1/chapters/c"), Some("b1"));
        assert_eq!(rest_book_id("/api/books"), None);
        assert_eq!(rest_book_id("/api/books/"), None);
        assert_eq!(rest_book_id("/api/beta/t/feedback"), None);
    }

    #[test]
    fn rules_parse_per_book_and_wildcard() {
        let r = Rules::parse("b1=2, b2=3\n*=1 # everything else\n# a comment line");
        assert_eq!(r.required_for("b1"), 2);
        assert_eq!(r.required_for("b2"), 3);
        assert_eq!(r.required_for("other"), 1);
    }

    #[test]
    fn malformed_entries_are_ignored() {
        let r = Rules::parse("b1, =2, b2=two, b3=2");
        assert_eq!(r.required_for("b1"), 0);
        assert_eq!(r.required_for("b2"), 0);
        assert_eq!(r.required_for("b3"), 2);
    }

    #[test]
    fn empty_means_off() {
        let gate = ClientGate::parse("");
        assert!(gate.is_off());
        assert_eq!(gate.required_for("any"), 0);
    }

    #[test]
    fn a_rules_file_is_re_read_when_it_changes_and_missing_means_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rules");
        let gate = ClientGate::parse(&format!("@{}", path.display()));
        assert_eq!(gate.required_for("b1"), 0, "a missing file is no rules");
        std::fs::write(&path, "b1=2").unwrap();
        assert_eq!(gate.required_for("b1"), 2);
        std::fs::write(&path, "b1=2 b2=4").unwrap();
        assert_eq!(gate.required_for("b2"), 4, "a changed file is re-read");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(gate.required_for("b1"), 0, "removing the file lifts the gate");
    }

    #[test]
    fn overrides_stack_on_the_source() {
        let gate = ClientGate::parse("b1=1");
        gate.set_book("b1", 3);
        assert_eq!(gate.required_for("b1"), 3);
        gate.set_book("b1", 0);
        assert_eq!(gate.required_for("b1"), 1);
        gate.set_all(Some(2));
        assert_eq!(gate.required_for("zz"), 2);
    }
}
