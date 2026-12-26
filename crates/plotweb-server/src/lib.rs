//! PlotWeb server library.
//!
//! The Axum app is constructed here (rather than inline in `main`) so it can be
//! built in-process by integration tests. `main.rs` is a thin wrapper that wires
//! up real env-based state, adds static-file serving, and serves.

pub mod audit;
pub mod auth;
pub mod backfill;
pub mod backup;
pub mod beta_anchors;
pub mod beta_delete;
pub mod beta_downloads;
pub mod beta_frozen;
pub mod beta_limits;
pub mod binder;
pub mod checkpoint;
pub mod client;
pub mod client_gate;
pub mod cutover;
pub mod db;
pub mod doc_times;
pub mod email;
pub mod f6;
pub mod line_diff;
pub mod manuscript;
pub mod mcp;
pub mod mirror;
pub mod native;
pub mod note_index;
pub mod note_text;
pub mod owners;
pub mod projects;
pub mod quarantine;
pub mod rhype;
pub mod rhype_migrate;
pub mod reconcile;
pub mod reports;
pub mod routes;
pub mod schema_backup;
pub mod session_renewal;
pub mod shadow;
pub mod stored_body;
pub mod structure;
pub mod text_marks;
pub mod sync;
pub mod token_auth;
pub mod ws;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::Router;
use plotweb_git::BookStore;
use sqlx::SqlitePool;
use tower_sessions::cookie::SameSite;
use tower_sessions::{Expiry, SessionManagerLayer};
use tower_sessions_sqlx_store::SqliteStore;

use crate::auth::AuthSession;
use crate::email::EmailService;
use crate::ws::FeedbackBroadcaster;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    /// Embedded rhypedb metadata store. Added alongside `db` during the SQLite→
    /// rhypedb migration; query sites move over incrementally, then `db` is
    /// removed.
    pub rhype: rhype::RhypeStore,
    pub books: Arc<BookStore>,
    pub broadcaster: Arc<FeedbackBroadcaster>,
    pub email: Option<Arc<EmailService>>,
    /// Canonical Automerge blob store (`PLOTWEB_CRDT_DIR`) — the phase-C backfill's
    /// output, and what the sync endpoints read and write. Nothing else touches it,
    /// so deleting it reverts the system to git-only.
    pub crdt_dir: PathBuf,
    /// Per-document serialization for canonical sync writes (see [`sync::DocLocks`]).
    pub doc_locks: sync::DocLocks,
    /// Books reading from the canonical store rather than git (phase E).
    pub cutover: cutover::Cutover,
    /// Documents whose canonical copy has moved and owe git a mirror write.
    pub mirror: mirror::MirrorQueue,
    /// Cut-over books whose canonical documents moved since their last version-history
    /// checkpoint (phase F, F5; see [`checkpoint`]).
    pub checkpoints: checkpoint::CheckpointQueue,
    /// Note bodies that moved, whose notes' link index the server derives again once
    /// they are quiet (see [`note_index`]).
    pub note_index: note_index::NoteIndexQueue,
    /// Which bodies have a passage in a text preset (see [`text_marks`]).
    pub text_marks: text_marks::TextMarks,
    /// Whether git is still a live mirror (F5) or a frozen archive (F6), decided once at
    /// boot — see [`f6`].
    pub storage: f6::Storage,
    /// The devices each account syncs from, recorded (throttled) by [`client::track`].
    pub devices: client::DeviceTracker,
    /// The client schema each book's sync requires (phase P, P0: nothing, unless
    /// `PLOTWEB_REQUIRE_SCHEMA` says otherwise) — see [`client_gate`].
    pub client_gate: client_gate::ClientGate,
    /// Books whose live structure is a `project:` document (phase P, P2;
    /// `PLOTWEB_PROJECTS_BOOKS`, every book by default) — see [`projects`].
    pub projects: projects::Projects,
    /// Books whose binder is switched on (phase P, P7a; `PLOTWEB_BINDER_BOOKS`, every
    /// project-backed book by default) — see [`binder`].
    pub binder: binder::Binder,
    /// The accounts that may read every report users send (`PLOTWEB_INBOX_ACCOUNTS`, nobody
    /// by default) — see [`reports`].
    pub inbox: reports::InboxAccounts,
    /// How often each beta link may make a file to download.
    pub downloads: beta_downloads::Limits,
    /// The books whose beta links' limits are kept up as they change ([`beta_limits`]).
    pub beta_limits: beta_limits::Watch,
}

impl AppState {
    /// Whether `book_id` is to be project-backed: cut over, and flagged, **or** held by
    /// the guard (P7d, `docs/phase-p7-binder.md` §9): its binder was switched on once and
    /// its project is no longer flat, so `book:` could show only part of it. Such a book
    /// is not rolled back by `PLOTWEB_PROJECTS_BOOKS`, and says so once.
    pub(crate) fn is_flagged_book(&self, book_id: &str) -> bool {
        if !self.cutover.is_cut_over(book_id) {
            return false;
        }
        if self.projects.is_flagged(book_id) {
            return true;
        }
        // An unreadable record counts as none, as for the binder.
        if !matches!(self.binder.has_record(&self.crdt_dir, book_id), Ok(true)) {
            return false;
        }
        match self.binder.flatness(&self.crdt_dir, book_id) {
            binder::Flatness::Flat => false,
            binder::Flatness::NotFlat(why) | binder::Flatness::Unknown(why) => {
                self.projects.log_held(book_id, &why);
                true
            }
        }
    }

    /// Whether `book_id`'s live structure is its `project:` document: flagged, cut over,
    /// and not refused at creation (phase P, P2). A book this is true for may still be
    /// waiting for its project to be created (lazily, on first touch) — but only if
    /// a project may be created for it in this process (phase P, P4: a pre-projects
    /// backup covers it, or none has failed so one can still be taken); otherwise only a
    /// book whose project already exists counts (seen once, cached), so a flagged book
    /// that cannot get one is never gated, not even before its first touch. (A store
    /// error counts as existing: gated until the touch decides.)
    pub fn is_project_book(&self, book_id: &str) -> bool {
        self.is_flagged_book(book_id)
            && !self.projects.is_refused(book_id)
            && (self.projects.may_create(book_id)
                || self.projects.is_verified(book_id)
                || self.projects.project_exists_cached(&self.crdt_dir, book_id))
    }

    /// Whether `book_id`'s binder is switched on (phase P, P7a): named by
    /// `PLOTWEB_BINDER_BOOKS` (since P7d every book, unless it says `off`), project-backed,
    /// and covered by a pre-binder backup. Such a book requires client schema 4
    /// (`binder::REQUIRED_SCHEMA`) and reads `Book::binder = Some(true)`, and gets its
    /// `_binder/{id}` record the first time.
    /// A named book that is not (yet) project-backed or covered stays off, logged once.
    /// **Except** (§3.2, P7c's guard): a project-backed book that **has the record** (it
    /// was switched on once) and whose project is not flat stays on whatever the list or
    /// the backups say, logged loudly (`binder::Binder::log_held`). A book that was never
    /// switched on is never held. Cheap: the record is read once per process and
    /// flatness once per write of the project (`binder::Binder::flatness`).
    pub fn is_binder_book(&self, book_id: &str) -> bool {
        let named = self.binder.is_named(book_id);
        if !self.is_project_book(book_id) {
            if named {
                self.binder.warn_once(book_id, "it is not project-backed");
            }
            return false;
        }
        if named && self.binder.is_covered(book_id) {
            self.binder.record_on(&self.crdt_dir, book_id);
            return true;
        }
        let off = || {
            if named {
                self.binder.warn_once(book_id, "no pre-binder backup covers it");
            }
            false
        };
        // Only a book switched on before can be held (§3.2).
        match self.binder.has_record(&self.crdt_dir, book_id) {
            Ok(true) => {}
            Ok(false) => return off(),
            Err(e) => {
                self.binder.log_unreadable(
                    book_id,
                    &format!("its binder record cannot be read ({e}): taken as absent, binder off"),
                );
                return off();
            }
        }
        let off_because = if named {
            "No pre-binder backup covers it"
        } else {
            "PLOTWEB_BINDER_BOOKS switches it off"
        };
        match self.binder.flatness(&self.crdt_dir, book_id) {
            binder::Flatness::NotFlat(why) => {
                self.binder.log_held(book_id, off_because, &why);
                true
            }
            binder::Flatness::Flat => off(),
            binder::Flatness::Unknown(e) => {
                self.binder.log_unreadable(
                    book_id,
                    &format!("{e}, and nothing was decided before: its record keeps the binder on"),
                );
                true
            }
        }
    }

    /// Whether git is still written and read as a live copy (F5). `false` once it is a
    /// frozen archive (F6).
    pub fn git_is_live(&self) -> bool {
        !self.storage.is_frozen()
    }

    /// Git as a **live** store — the mirror routes write and the fallback reads consult —
    /// or `None` once it is a frozen archive (F6). Every write and every fallback read of
    /// live content goes through this; archive reads (history before the divider, pins
    /// made before F4) use `books` directly.
    pub fn live_git(&self) -> Option<&BookStore> {
        if self.storage.is_frozen() {
            None
        } else {
            Some(&self.books)
        }
    }
}

/// Which mode to build the state in.
#[derive(Clone, Debug)]
pub enum Mode {
    /// F5: git is a live mirror. Cutover comes from `PLOTWEB_CUTOVER_BOOKS`.
    Mirror,
    /// F6: git is a frozen archive and every book is cut over.
    Frozen,
}

/// Build `AppState` from explicit paths. Used by `main` (via env) and by tests
/// (via tempdirs). Runs the same migration sequence as production minus the
/// one-time data migrations, which are no-ops on an empty store.
pub async fn build_state(
    db_url: &str,
    book_dir: PathBuf,
    rhype_dir: impl AsRef<Path>,
    crdt_dir: PathBuf,
    email: Option<Arc<EmailService>>,
) -> AppState {
    build_state_with(db_url, book_dir, rhype_dir, crdt_dir, email, Mode::Mirror, None).await
}

/// The production boot: decide F5 or F6 (doing the one-time F6 backup if it is due —
/// see [`f6::prepare`]) **before** any store is opened, then build the state in that
/// mode. `main` uses this; tests that exercise the transition do too.
pub async fn boot_state(
    db_url: &str,
    book_dir: PathBuf,
    rhype_dir: impl AsRef<Path>,
    crdt_dir: PathBuf,
    email: Option<Arc<EmailService>>,
    opts: &f6::Options,
) -> AppState {
    // A build whose metadata schema is new to this store: everything is copied first, or the
    // server stops here with the stores as the build before it left them.
    {
        let (db, rhype, crdt, root, reserve) = (
            db_url.to_string(),
            rhype_dir.as_ref().to_path_buf(),
            crdt_dir.clone(),
            opts.backup_root.clone(),
            opts.reserve_bytes,
        );
        let copied =
            tokio::task::spawn_blocking(move || schema_backup::prepare(&db, &rhype, &crdt, &root, reserve))
                .await
                .unwrap_or_else(|e| Err(format!("the backup worker panicked: {e}")));
        if let Err(why) = copied {
            panic!(
                "[schema] NOT STARTING: the copy due before this build first opens the stores failed: {why}. \
                 Nothing was changed: fix the cause (usually disk space), or go back to the build before."
            );
        }
    }
    let decision = f6::prepare(db_url, &book_dir, rhype_dir.as_ref(), &crdt_dir, opts).await;
    let mode = match decision {
        f6::Decision::Frozen(_) => Mode::Frozen,
        f6::Decision::Mirror(reason) => {
            f6::log_staying_in_f5(&reason);
            Mode::Mirror
        }
    };
    // Phase P, P4: the pre-projects backup — before the stores open, like F6's — for
    // flagged books that have no project and no backup covering them yet. Nothing
    // flagged, nothing taken; nor where no book is cut over, since none can become a
    // project there.
    let any_cut_over = matches!(mode, Mode::Frozen) || !cutover::Cutover::from_env().is_empty();
    let nothing = projects::backup::Wanted::Books(Vec::new());
    projects::Projects::log_invalid_env();
    binder::Binder::log_invalid_env();
    let wanted = if any_cut_over { projects::Projects::from_env().wanted() } else { nothing.clone() };
    let projects_backup = {
        let (db, rhype, crdt, root, reserve) = (
            db_url.to_string(),
            rhype_dir.as_ref().to_path_buf(),
            crdt_dir.clone(),
            opts.backup_root.clone(),
            opts.reserve_bytes,
        );
        tokio::task::spawn_blocking(move || projects::backup::prepare(&db, &rhype, &crdt, &root, reserve, &wanted))
            .await
            .unwrap_or_else(|e| projects::backup::Coverage {
                failed: Some(format!("the backup worker panicked: {e}")),
                ..Default::default()
            })
    };
    // Phase P, P7a: the pre-binder backup, the same way, for books named by
    // `PLOTWEB_BINDER_BOOKS` that no pre-binder backup covers. Nothing named, nothing
    // taken.
    let wanted = if any_cut_over { binder::Binder::from_env().wanted() } else { nothing };
    let binder_backup = binder_backup_at_boot(db_url, rhype_dir.as_ref(), &crdt_dir, opts, wanted).await;
    let state = build_state_with(
        db_url,
        book_dir,
        rhype_dir,
        crdt_dir,
        email,
        mode,
        Some(opts.backup_root.clone()),
    )
    .await;
    state.projects.set_coverage(projects_backup);
    state.projects.set_reserve(opts.reserve_bytes);
    state.binder.set_coverage(binder_backup);
    state.binder.set_reserve(opts.reserve_bytes);
    state
}

/// The boot-time pre-binder backup (see [`binder`]), before the stores open. Blocking
/// work on a worker.
pub async fn binder_backup_at_boot(
    db_url: &str,
    rhype_dir: &Path,
    crdt_dir: &Path,
    opts: &f6::Options,
    wanted: projects::backup::Wanted,
) -> projects::backup::Coverage {
    let (db, rhype, crdt, root, reserve) = (
        db_url.to_string(),
        rhype_dir.to_path_buf(),
        crdt_dir.to_path_buf(),
        opts.backup_root.clone(),
        opts.reserve_bytes,
    );
    tokio::task::spawn_blocking(move || {
        projects::backup::prepare_kind(&binder::backup::BINDER, &db, &rhype, &crdt, &root, reserve, &wanted)
    })
    .await
    .unwrap_or_else(|e| projects::backup::Coverage {
        failed: Some(format!("the backup worker panicked: {e}")),
        ..Default::default()
    })
}

/// [`build_state`] in an explicit [`Mode`], without the F6 transition (tests build a
/// frozen app directly this way). `archive_root` is where deleted books' directories are
/// moved; `None` means the default beside `book_dir`.
pub async fn build_state_with(
    db_url: &str,
    book_dir: PathBuf,
    rhype_dir: impl AsRef<Path>,
    crdt_dir: PathBuf,
    email: Option<Arc<EmailService>>,
    mode: Mode,
    archive_root: Option<PathBuf>,
) -> AppState {
    let frozen = matches!(mode, Mode::Frozen);
    let archive_root = archive_root.unwrap_or_else(|| f6::default_backup_root(&book_dir));
    let pool = db::init_db_with(db_url).await;
    let books = Arc::new(BookStore::new(book_dir.clone()));
    if frozen {
        books.freeze();
    }

    // One-time data migrations. The SQLite→git pass reads the *pre-003* `books`
    // schema, so it is only meaningful before 003 has slimmed that table down —
    // afterwards its `SELECT … description … FROM books` cannot parse, and it
    // reported `data migration failed: no such column: description` on every boot of
    // every deployment that had already migrated. Nothing was wrong, which is the
    // problem: a real failure of this pass looked exactly the same.
    //
    // Both write git, so neither runs once git is frozen (F6): by then every
    // deployment has long since been through them.
    if !frozen && db::has_legacy_books_schema(&pool).await {
        if let Err(e) = plotweb_git::migrate::migrate_sqlite_to_git(&pool, &book_dir).await {
            eprintln!("Warning: data migration failed: {e}");
        }
    }
    if !frozen && let Err(e) = plotweb_git::migrate::migrate_to_split_repos(&book_dir) {
        eprintln!("Warning: split repos migration failed: {e}");
    }
    db::run_migration_003(&pool).await;

    let rhype_dir = rhype_dir.as_ref();
    let rhype = rhype::RhypeStore::open(rhype_dir).expect("failed to open rhypedb store");
    if let Err(e) = schema_backup::stamp(rhype_dir) {
        eprintln!("[schema] could not record the store's schema (the next boot copies everything again): {e}");
    }
    rhype_migrate::migrate_sqlite_to_rhype(&pool, &rhype).await;

    AppState {
        db: pool,
        rhype,
        books,
        broadcaster: Arc::new(FeedbackBroadcaster::new()),
        email,
        crdt_dir,
        doc_locks: sync::DocLocks::new(),
        // Frozen git leaves nothing to fall back to, so every book reads and writes the
        // canonical store whatever the variable says.
        cutover: if frozen {
            cutover::Cutover::every_book()
        } else {
            cutover::Cutover::from_env()
        },
        mirror: if frozen {
            mirror::MirrorQueue::disabled()
        } else {
            mirror::MirrorQueue::new()
        },
        checkpoints: checkpoint::CheckpointQueue::new(),
        note_index: note_index::NoteIndexQueue::new(),
        text_marks: text_marks::TextMarks::default(),
        storage: if frozen {
            f6::Storage::frozen(archive_root)
        } else {
            f6::Storage::mirror(archive_root)
        },
        devices: client::DeviceTracker::new(),
        client_gate: client_gate::ClientGate::from_env(),
        projects: projects::Projects::from_env(),
        binder: binder::Binder::from_env(),
        inbox: reports::InboxAccounts::from_env(),
        downloads: beta_downloads::Limits::default(),
        beta_limits: beta_limits::Watch::default(),
    }
}

/// The session layer (cookie-based, SQLite-backed store over the shared DB
/// pool). Sessions persist to disk, so a signed-in user stays signed in across
/// server restarts. `migrate()` creates the session table if it doesn't exist.
/// The layer dates a session at its sign-in only; [`with_sessions`] renews it as it is used.
pub async fn session_layer(pool: sqlx::SqlitePool) -> SessionManagerLayer<SqliteStore> {
    let store = SqliteStore::new(pool);
    store
        .migrate()
        .await
        .expect("failed to migrate session store");
    SessionManagerLayer::new(store)
        .with_same_site(SameSite::Lax)
        .with_expiry(Expiry::OnInactivity(session_renewal::REMEMBERED))
}

/// All `/api/*` routes plus `/health`, with state attached. No session layer and
/// no static-file serving — callers add those.
pub fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/auth/register", post(routes::auth::register))
        .route("/api/auth/login", post(routes::auth::login))
        .route("/api/auth/logout", post(routes::auth::logout))
        .route("/api/auth/me", get(routes::auth::me))
        .route(
            "/api/auth/forgot-password",
            post(routes::auth::forgot_password),
        )
        .route(
            "/api/auth/reset-password",
            post(routes::auth::reset_password),
        )
        // Automerge sync (Phase 2). Book-scoped so authorization is the existing
        // ownership check; `user:` is implicitly the session's own doc.
        .route(
            "/api/books/{book_id}/sync/{doc_id}",
            post(routes::sync::sync_book_doc)
                .layer(DefaultBodyLimit::max(routes::sync::MAX_SYNC_BODY)),
        )
        .route(
            "/api/books/{book_id}/sync/{doc_id}",
            get(routes::sync::get_canonical_doc),
        )
        // Static segment, matched ahead of `{doc_id}` above.
        .route(
            "/api/books/{book_id}/sync/heads",
            get(routes::sync::get_book_heads),
        )
        // Static too: a project-backed book's frozen `book:` (phase P, P3 legacy replay).
        .route(
            "/api/books/{book_id}/sync/frozen-book",
            get(routes::sync::get_frozen_book),
        )
        // Migration-era ownership handover for a doc still holding the backfill's
        // canonical copy (see routes::sync::adopt_book_doc).
        .route(
            "/api/books/{book_id}/sync/{doc_id}/update",
            post(routes::sync::apply_body_update)
                .layer(DefaultBodyLimit::max(routes::sync::MAX_SYNC_BODY)),
        )
        .route(
            "/api/books/{book_id}/sync/{doc_id}/adopt",
            post(routes::sync::adopt_book_doc)
                .layer(DefaultBodyLimit::max(routes::sync::MAX_SYNC_BODY)),
        )
        .route(
            "/api/sync/user",
            post(routes::sync::sync_user_doc)
                .layer(DefaultBodyLimit::max(routes::sync::MAX_SYNC_BODY))
                // A client resolves a §D8 conflict by GETting the document's own url,
                // so every doc url must answer GET — see `get_canonical_user_doc`.
                .get(routes::sync::get_canonical_user_doc),
        )
        .route("/api/fonts", get(routes::fonts::list))
        // Bundled Hunspell assets — public and immutable; see routes::dictionaries.
        .route(
            "/api/dictionaries/en_US.aff",
            get(routes::dictionaries::en_us_aff),
        )
        .route(
            "/api/dictionaries/en_US.dic",
            get(routes::dictionaries::en_us_dic),
        )
        // The signed-in account's custom spellcheck words. The body limit is a
        // route-level layer (not a router-level one) so it clamps this PUT alone and
        // leaves the sync endpoints' much larger limit intact.
        .route(
            "/api/me/dictionary",
            get(routes::user_dictionary::get)
                .put(routes::user_dictionary::update)
                .layer(DefaultBodyLimit::max(
                    routes::user_dictionary::MAX_DICTIONARY_BODY,
                )),
        )
        // Personal access tokens. Management is session-only (a token can never
        // mint, list or revoke tokens); `whoami` is bearer-only. See routes::tokens.
        .route(
            "/api/tokens",
            get(routes::tokens::list).post(routes::tokens::create),
        )
        .route("/api/tokens/whoami", get(routes::tokens::whoami))
        .route("/api/tokens/{id}", delete(routes::tokens::revoke))
        // The devices this account syncs from (phase P, P0). Session-only.
        .route("/api/devices", get(routes::devices::list))
        .route("/api/devices/{device_id}", delete(routes::devices::forget))
        // Problems and ideas sent to whoever runs this server (not beta feedback): one's
        // own, and the whole inbox for the accounts named in PLOTWEB_INBOX_ACCOUNTS.
        .route(
            "/api/reports",
            get(routes::reports::mine)
                .post(routes::reports::create)
                .layer(DefaultBodyLimit::max(routes::reports::MAX_BODY)),
        )
        .route(
            "/api/reports/seen",
            post(routes::reports::seen).layer(DefaultBodyLimit::max(routes::reports::MAX_BODY)),
        )
        .route("/api/reports/summary", get(routes::reports::summary))
        .route("/api/reports/inbox", get(routes::reports::inbox))
        .route(
            "/api/reports/inbox/{id}",
            put(routes::reports::update).layer(DefaultBodyLimit::max(routes::reports::MAX_BODY)),
        )
        .route("/api/books", get(routes::books::list))
        .route("/api/books", post(routes::books::create))
        .route("/api/books/missing", post(routes::books::missing))
        .route("/api/books/{id}", get(routes::books::get))
        .route("/api/books/{id}", put(routes::books::update))
        .route("/api/books/{id}", delete(routes::books::delete))
        .route("/api/books/{id}/word-counts", get(routes::books::word_counts))
        .route("/api/books/{id}/sections", get(routes::books::sections))
        .route(
            "/api/books/{book_id}/manuscripts/{root}/duplicate",
            post(routes::manuscripts::duplicate),
        )
        .route("/api/books/{id}/reader", get(routes::beta::preview_view))
        .route(
            "/api/books/{book_id}/reader/pages/{id}",
            get(routes::beta::preview_page),
        )
        .route("/api/books/{book_id}/chapters", get(routes::chapters::list))
        .route("/api/books/{book_id}/chapters", post(routes::chapters::create))
        .route(
            "/api/books/{book_id}/chapters/reorder",
            put(routes::chapters::reorder),
        )
        .route("/api/books/{book_id}/chapters/{id}", get(routes::chapters::get))
        .route("/api/books/{book_id}/chapters/{id}", put(routes::chapters::update))
        .route(
            "/api/books/{book_id}/chapters/{id}",
            delete(routes::chapters::delete),
        )
        .route("/api/books/{book_id}/notes", get(routes::notes::list))
        .route("/api/books/{book_id}/notes", post(routes::notes::create))
        .route("/api/books/{book_id}/notes/move", put(routes::notes::move_note))
        .route("/api/books/{book_id}/notes/tree", put(routes::notes::update_tree))
        .route("/api/books/{book_id}/notes/{id}", get(routes::notes::get))
        .route("/api/books/{book_id}/notes/{id}", put(routes::notes::update))
        .route("/api/books/{book_id}/notes/{id}", delete(routes::notes::delete))
        .route("/api/books/{book_id}/history", get(routes::history::list))
        .route("/api/books/{book_id}/history-start", get(routes::history::start))
        .route(
            "/api/books/{book_id}/history/{commit}/chapters",
            get(routes::history::list_chapters),
        )
        .route(
            "/api/books/{book_id}/history/{commit}/chapters/{id}",
            get(routes::history::get_chapter),
        )
        .route(
            "/api/books/{book_id}/history/{commit}/aside",
            get(routes::history::list_aside),
        )
        .route(
            "/api/books/{book_id}/history/{commit}/restore",
            post(routes::history::restore),
        )
        .route(
            "/api/books/{book_id}/history/{commit}/diff",
            get(routes::history::diff),
        )
        .route(
            "/api/books/{book_id}/images",
            post(routes::images::upload).layer(DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        .route(
            "/api/books/{book_id}/images/{filename}",
            get(routes::images::serve),
        )
        .route(
            "/api/books/{book_id}/images/{filename}",
            delete(routes::images::delete),
        )
        .route(
            "/api/beta/{token}/images/{filename}",
            get(routes::images::serve_beta),
        )
        .route("/api/books/{book_id}/export", get(routes::export::export_book))
        .route(
            "/api/books/{book_id}/import/preview",
            post(routes::import::preview),
        )
        .route(
            "/api/books/{book_id}/import/confirm",
            post(routes::import::confirm),
        )
        .route("/api/shared-books", get(routes::beta::list_shared_books))
        .route("/api/books/{book_id}/beta-links", get(routes::beta::list_links))
        .route("/api/books/{book_id}/beta-links", post(routes::beta::create_link))
        .route(
            "/api/books/{book_id}/beta-links/{id}",
            put(routes::beta::update_link),
        )
        .route(
            "/api/books/{book_id}/beta-links/{id}",
            delete(routes::beta::delete_link),
        )
        .route(
            "/api/books/{book_id}/beta-links/{id}/outline",
            get(routes::beta::link_outline),
        )
        .route(
            "/api/books/{book_id}/feedback",
            get(routes::beta::list_book_feedback),
        )
        .route(
            "/api/books/{book_id}/feedback/{id}/resolve",
            put(routes::beta::resolve_feedback),
        )
        .route(
            "/api/books/{book_id}/feedback/{id}",
            delete(routes::beta::delete_feedback),
        )
        .route(
            "/api/books/{book_id}/feedback/{id}/replies",
            post(routes::beta::author_reply_to_feedback),
        )
        .route("/api/beta/{token}/claim", post(routes::beta::claim_link))
        .route("/api/beta/{token}", get(routes::beta::reader_view))
        .route(
            "/api/beta/{token}/chapters/{id}",
            get(routes::beta::reader_chapter),
        )
        .route(
            "/api/beta/{token}/pages/{id}",
            get(routes::beta::reader_page),
        )
        .route("/api/beta/{token}/download", get(routes::export::reader_download))
        .route(
            "/api/beta/{token}/feedback",
            get(routes::beta::reader_list_feedback),
        )
        .route(
            "/api/beta/{token}/feedback",
            post(routes::beta::reader_create_feedback),
        )
        .route(
            "/api/beta/{token}/feedback/{id}/replies",
            post(routes::beta::reader_reply_to_feedback),
        )
        .route(
            "/api/beta/{token}/progress",
            put(routes::beta::reader_update_progress),
        )
        .route(
            "/api/beta/{token}/bookmarks",
            get(routes::beta::reader_list_bookmarks),
        )
        .route(
            "/api/beta/{token}/bookmarks",
            post(routes::beta::reader_create_bookmark),
        )
        .route(
            "/api/beta/{token}/bookmarks/{id}",
            delete(routes::beta::reader_delete_bookmark),
        )
        .route("/api/books/{book_id}/feedback/ws", get(ws_author_feedback))
        .route("/api/beta/{token}/feedback/ws", get(ws_reader_feedback))
        // A client older than a book requires may not write to it through REST either
        // (phase P, P2). Inside `track`, which parses the client for it.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            client_gate::rest_gate,
        ))
        // What such a client reads has no mark it does not know.
        .layer(axum::middleware::from_fn(text_marks::for_older_clients))
        // Every route above learns which client is asking and records its device (see
        // `client`). Before the MCP merge on purpose: the agent's bearer requests have
        // no session and no device to record.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            client::track,
        ))
        // The MCP endpoint for the author's AI agent: bearer-token only, its own
        // auth layer (see mcp.rs). A separate router so that layer covers it alone.
        .merge(mcp::router(state.clone()))
        .with_state(state)
}

/// A complete, ready-to-serve router for tests: api routes + session layer, no
/// static-file serving.
pub async fn test_router(state: AppState) -> Router {
    let db = state.db.clone();
    let layer = session_layer(db.clone()).await;
    with_sessions(api_router(state), layer, db)
}

/// `router` with sessions: the session layer, inside it the renewal of a session in use
/// ([`session_renewal::renew`]), and around it the guard that keeps a stale request's answer
/// from removing a newer session's cookie (`auth::keep_session_cookie`). `db` is the
/// session store's pool.
pub fn with_sessions(router: Router, sessions: SessionManagerLayer<SqliteStore>, db: sqlx::SqlitePool) -> Router {
    router
        .layer(axum::middleware::from_fn_with_state(db, session_renewal::renew))
        .layer(sessions)
        .layer(axum::middleware::from_fn(auth::keep_session_cookie))
}

/// Liveness probe — returns 200 OK. Used by the jkbase health check.
pub async fn health() -> StatusCode {
    StatusCode::OK
}

/// The listener's router while the server boots.
///
/// The F6 transition (see [`f6::prepare`]) backs everything up before any store opens,
/// and the backup takes as long as the data is big. jkbase health-checks `/health`
/// every 10 s with a 5 s timeout and restarts a container that keeps failing — so a
/// server that did not listen until the backup finished could be restarted mid-backup,
/// on every boot, forever. Instead `main` binds the port first and serves this: `/health`
/// answers 200 straight away and every other request 503 ("starting"), until
/// [`BootGate::open`] hands over to the real app, which from then on serves everything
/// (its own `/health` included).
#[derive(Clone, Default)]
pub struct BootGate {
    app: Arc<std::sync::OnceLock<Router>>,
}

impl BootGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// The router to serve: the boot responses until [`Self::open`], the app after.
    pub fn router(&self) -> Router {
        let app = self.app.clone();
        Router::new().fallback(move |req: axum::extract::Request| {
            let app = app.get().cloned();
            async move {
                use tower::ServiceExt;
                match app {
                    Some(app) => match app.oneshot(req).await {
                        Ok(resp) => resp.into_response(),
                        Err(never) => match never {},
                    },
                    None if req.uri().path() == "/health" => StatusCode::OK.into_response(),
                    None => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        [(axum::http::header::RETRY_AFTER, "5")],
                        "PlotWeb is starting up (taking the one-time backup can take a while); \
                         try again shortly",
                    )
                        .into_response(),
                }
            }
        })
    }

    /// Start serving `app`. Later calls are ignored.
    pub fn open(&self, app: Router) {
        let _ = self.app.set(app);
    }

    pub fn is_open(&self) -> bool {
        self.app.get().is_some()
    }
}

/// WebSocket endpoint for author feedback (authenticated via session).
pub async fn ws_author_feedback(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    AxumPath(book_id): AxumPath<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if !crate::routes::verify_book_ownership(&state, &book_id, &user_id).await {
        return StatusCode::NOT_FOUND.into_response();
    }
    // The author hears the book's shared channel and their own: agent comments are
    // broadcast only on the latter (see `ws::author_channel`).
    let channels = vec![book_id.clone(), crate::ws::author_channel(&book_id)];
    ws.on_upgrade(move |socket| handle_feedback_ws(socket, state, channels, None))
        .into_response()
}

/// The channel a reader's socket on link `token` hears: that link's own
/// (`ws::reader_channel`), so a reader never hears of another reader's feedback. `None`
/// for a link that cannot be opened (unknown, deactivated, or its manuscript paused):
/// the socket is closed at once.
pub async fn reader_socket_channel(state: &AppState, token: &str) -> Option<String> {
    let link = crate::routes::beta::open_link(state, token).await.ok()?;
    Some(crate::ws::reader_channel(&link.string("uuid")?))
}

/// WebSocket endpoint for reader feedback (public, token-based).
pub async fn ws_reader_feedback(
    State(state): State<AppState>,
    AxumPath(token): AxumPath<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let channels: Vec<String> = reader_socket_channel(&state, &token).await.into_iter().collect();
    ws.on_upgrade(move |socket| handle_feedback_ws(socket, state, channels, Some(token)))
}

/// Relay every message on `channels` to the socket until it closes. A reader's socket
/// (`reader` = its link's token) is closed at the first keepalive after its link stops
/// opening (deactivated, deleted, its manuscript trashed).
async fn handle_feedback_ws(mut socket: WebSocket, state: AppState, channels: Vec<String>, reader: Option<String>) {
    let Some(first) = channels.first().cloned() else {
        return;
    };
    let mut rx = state.broadcaster.subscribe(&first);
    // A second channel (the author's own) or a receiver that never yields: holding the
    // sender half keeps it open without registering any channel.
    let (_never_tx, never_rx) = tokio::sync::broadcast::channel::<String>(1);
    let mut second_rx = match channels.get(1) {
        Some(channel) => state.broadcaster.subscribe(channel),
        None => never_rx,
    };

    // Keepalive ping so dead half-open connections are detected.
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(30));
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    Ok(text) => {
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            msg = second_rx.recv() => {
                match msg {
                    Ok(text) => {
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {} // Ignore other incoming messages
                }
            }
            _ = ping.tick() => {
                if let Some(token) = &reader
                    && reader_socket_channel(&state, token).await.as_ref() != Some(&first)
                {
                    break;
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }

    // Drop our subscriptions and prune the channels if no listeners remain.
    drop(rx);
    drop(second_rx);
    for channel in &channels {
        state.broadcaster.cleanup(channel);
    }
}
