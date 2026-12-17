//! Shared harness for in-process HTTP integration tests.
//!
//! Builds the real Axum app (via `plotweb_server::test_router`) over tempdir
//! SQLite + rhypedb + git stores, and drives it with `tower::ServiceExt::oneshot`.
//! A `TestApp` keeps a cookie jar so session auth works across requests.
//!
//! Not every test binary uses every helper, so silence per-binary dead-code.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use plotweb_server::{build_state_with, test_router, AppState, Mode};

// Unique per-test SQLite filename so parallel tests never share a DB.
static SEQ: AtomicU64 = AtomicU64::new(0);

/// `PLOTWEB_TEST_PROJECTS=1`: run the suite with every book flagged as a project
/// (phase P, P2) — `PLOTWEB_PROJECTS_BOOKS=*` on every app this harness builds — and
/// with a schema-2 client header on every request (a test that sets its own header
/// still wins). The whole server suite is meant to pass either way.
pub fn projects_everywhere() -> bool {
    std::env::var("PLOTWEB_TEST_PROJECTS").is_ok_and(|v| v == "1")
}

/// The client header a schema-2 client sends (phase P: what a project-backed book
/// requires).
pub const SCHEMA_2_CLIENT: &str = "schema=2; version=test; platform=test; device=test-device";

/// A book's live canonical structure, as the server reads it: its project's legacy view
/// when it has a project document (phase P, P2), else its `book:` document. For tests
/// that inspect the stored structure directly.
pub fn canonical_structure(app: &TestApp, book_id: &str) -> plotweb_crdt::BookStructure {
    plotweb_server::projects::stored_structure_blocking(app.crdt_dir(), book_id)
        .expect("store read")
        .expect("a canonical structure")
}

/// The project each emulated schema-2 device last synced, by the actor of its
/// book-shaped document (see [`sync_book_doc`]).
static DEVICE_PROJECTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>> =
    std::sync::LazyLock::new(Default::default);

/// One device's sync of a book's structure, as a test's device makes it: `doc` is the
/// device's copy in the `book:` document's shape, edited directly by the test.
///
/// For a book that is not project-backed this is exactly the sync loop the tests always
/// ran against `book:{id}` (every round must answer 200). For a project-backed book
/// (phase P, P2; `PLOTWEB_TEST_PROJECTS=1` flags every book) `book:` is refused, so the
/// device is played as a **schema-2 client**: it keeps its own copy of the project,
/// turns whatever the test changed in `doc` into tree operations on that copy
/// (`apply_legacy_edit` against the view it last saw), syncs the project, and gets `doc`
/// back rebuilt from the merged project's legacy view (same actor), so the test reads
/// and edits it exactly as before.
pub async fn sync_book_doc(app: &mut TestApp, book_id: &str, doc: &mut automerge::AutoCommit) {
    use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
    use automerge::ReadDoc;

    let project_backed = app.state().is_project_book(book_id);
    if !project_backed {
        let uri = format!("/api/books/{book_id}/sync/book:{book_id}");
        let mut state = SyncState::new();
        for _ in 0..20 {
            let Some(msg) = doc.sync().generate_sync_message(&mut state) else {
                return;
            };
            let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
            assert_eq!(status, StatusCode::OK, "sync round failed");
            if reply.is_empty() {
                return;
            }
            let reply = SyncMessage::decode(&reply).expect("decodable reply");
            doc.sync().receive_sync_message(&mut state, reply).expect("integrate reply");
        }
        panic!("sync did not converge");
    }

    let uri = format!("/api/books/{book_id}/sync/project:{book_id}");
    let actor = doc.get_actor().clone();
    let key = format!("{book_id}/{actor}");
    let held = DEVICE_PROJECTS.lock().unwrap().get(&key).cloned();
    let mut project = match held {
        Some(bytes) => plotweb_crdt::project::Project::load(&bytes).expect("device project"),
        None => {
            let (status, bytes) = app.get_bytes(&uri).await;
            assert_eq!(status, StatusCode::OK, "project pull");
            plotweb_crdt::project::Project::load(&bytes).expect("a project document")
        }
    };
    // What the test changed on the device, as tree operations on its own copy.
    if doc.keys(automerge::ROOT).next().is_some() {
        let after = plotweb_crdt::materialize_book_structure(&doc.save()).expect("device doc");
        let before = plotweb_crdt::project::legacy_view(&project);
        if after != before {
            plotweb_crdt::project::apply_legacy_edit(&mut project, &before, &after)
                .expect("the device's edit, as tree operations");
        }
    }
    let mut state = SyncState::new();
    let mut converged = false;
    for _ in 0..20 {
        let Some(msg) = project.doc_mut().sync().generate_sync_message(&mut state) else {
            converged = true;
            break;
        };
        let (status, reply) = app.post_bytes(&uri, &msg.encode()).await;
        assert_eq!(status, StatusCode::OK, "sync round failed");
        if reply.is_empty() {
            converged = true;
            break;
        }
        let reply = SyncMessage::decode(&reply).expect("decodable reply");
        project
            .doc_mut()
            .sync()
            .receive_sync_message(&mut state, reply)
            .expect("integrate reply");
    }
    assert!(converged, "sync did not converge");
    let view = plotweb_crdt::project::legacy_view(&project);
    let bytes = plotweb_crdt::book_doc_from_structure(&view).expect("book-shaped copy");
    let mut fresh = automerge::AutoCommit::load(&bytes).expect("load");
    fresh.set_actor(actor);
    *doc = fresh;
    DEVICE_PROJECTS.lock().unwrap().insert(key, project.save());
}

/// Move a book's canonical structure the way a device's sync would, without git: the
/// whole structure `input` describes, keeping what it does not mention unless named in
/// `removable` (`sync::apply_structure`'s rule). Through the project for a
/// project-backed book (phase P, P2), whose `book:` document is frozen.
pub fn apply_structure_as_device(
    app: &TestApp,
    book_id: &str,
    input: &plotweb_crdt::BookStructureInput,
    removable: &[String],
) {
    if plotweb_server::projects::has_project(app.crdt_dir(), book_id) {
        let want = input.structure();
        let removable = removable.to_vec();
        match plotweb_server::projects::edit_blocking(app.crdt_dir(), book_id, move |s| {
            *s = want;
            Ok::<_, String>(removable)
        }) {
            plotweb_server::projects::Outcome::Applied(_) => {}
            other => panic!("project edit: {other:?}"),
        }
    } else {
        plotweb_server::sync::apply_structure(app.crdt_dir(), book_id, input, removable)
            .expect("apply structure");
    }
}

/// [`apply_structure_as_device`] for a single edit of the stored structure
/// (`sync::edit_structure`'s shape).
pub fn edit_structure_as_device<E: std::fmt::Debug>(
    app: &TestApp,
    book_id: &str,
    edit: impl FnOnce(&mut plotweb_crdt::BookStructure) -> Result<Vec<String>, E>,
) {
    if plotweb_server::projects::has_project(app.crdt_dir(), book_id) {
        match plotweb_server::projects::edit_blocking(app.crdt_dir(), book_id, edit) {
            plotweb_server::projects::Outcome::Applied(_) => {}
            other => panic!("project edit: {other:?}"),
        }
    } else {
        plotweb_server::sync::edit_structure(app.crdt_dir(), book_id, edit).expect("edit structure");
    }
}

/// Start with no book project-backed and no binder, whatever is unset in the environment
/// (since P7d an unset variable means every book): a test flags what it needs.
fn switch_off(state: &AppState) {
    state.projects.set("off");
    state.binder.set("off");
}

/// What a test names, as the variables spell it since P7d: `""` is `off`.
fn or_off(spec: &str) -> &str {
    if spec.is_empty() { "off" } else { spec }
}

/// The same for the binder, where a bare list is no limit: `id,id` is `off,id,id`.
fn binder_spec(spec: &str) -> String {
    match spec {
        "" => "off".into(),
        s if s == "*" || s.starts_with('@') || s.starts_with("off") => s.into(),
        ids => format!("off,{ids}"),
    }
}

/// Flag every book on `state` when the suite runs with `PLOTWEB_TEST_PROJECTS=1`, with
/// the pre-projects backup taken first (phase P, P4), as `boot_state` does in production.
fn flag_for_suite(state: &AppState, paths: &BackupPaths) {
    if projects_everywhere() {
        state.projects.set("*");
        state.projects.set_coverage(paths.take(plotweb_server::f6::DEFAULT_RESERVE, &state.projects.wanted()));
    }
}

/// What the pre-projects backup copies, and where to (phase P, P4).
struct BackupPaths {
    db_url: String,
    rhype_dir: PathBuf,
    crdt_dir: PathBuf,
    backup_root: PathBuf,
}

impl BackupPaths {
    /// [`plotweb_server::projects::backup::prepare`] over these stores (open: fine for
    /// a test, which writes nothing meanwhile).
    fn take(
        &self,
        reserve: u64,
        wanted: &plotweb_server::projects::backup::Wanted,
    ) -> plotweb_server::projects::backup::Coverage {
        past_wal_checkpoints(|| {
            plotweb_server::projects::backup::prepare(
                &self.db_url,
                &self.rhype_dir,
                &self.crdt_dir,
                &self.backup_root,
                reserve,
                wanted,
            )
        })
    }

    /// The pre-binder backup pass (phase P, P7a), as `boot_state` runs it.
    fn take_binder(
        &self,
        reserve: u64,
        wanted: &plotweb_server::projects::backup::Wanted,
    ) -> plotweb_server::projects::backup::Coverage {
        past_wal_checkpoints(|| {
            plotweb_server::projects::backup::prepare_kind(
                &plotweb_server::binder::backup::BINDER,
                &self.db_url,
                &self.rhype_dir,
                &self.crdt_dir,
                &self.backup_root,
                reserve,
                wanted,
            )
        })
    }
}

/// Run a boot-time backup pass again if SQLite resized its `-wal` file while it was
/// copied. At boot the copy is made before the database opens; here the app is running,
/// and a checkpoint may fall in the middle. Any other failure is the test's to see.
fn past_wal_checkpoints(
    pass: impl Fn() -> plotweb_server::projects::backup::Coverage,
) -> plotweb_server::projects::backup::Coverage {
    let mut coverage = pass();
    for _ in 0..5 {
        if !coverage.failed.as_ref().is_some_and(|why| why.contains("-wal is short")) {
            break;
        }
        coverage = pass();
    }
    coverage
}

pub struct TestApp {
    router: axum::Router,
    // A clone of the app's own state, so a test can drive in-process tooling (the
    // migration passes) against the SAME open stores the router is serving from —
    // rhypedb is single-writer, so a second handle on the same dir would fail. Held as
    // an `Option` because `restart` must DROP it (it owns a rhypedb handle, and the
    // rebuilt app cannot take the data-dir lock until every old handle is gone).
    state: Option<AppState>,
    cookie: Option<String>,
    /// The `Set-Cookie` headers of the last answer (`send`).
    last_set_cookies: Vec<String>,
    /// Headers sent with every request this app makes (`set_header`) — how a test
    /// plays a particular client (`x-plotweb-client`, `user-agent`).
    headers: Vec<(String, String)>,
    // On-disk store paths, kept so the app can be rebuilt over the SAME stores
    // to simulate a server restart (see `restart`).
    db_url: String,
    book_dir: PathBuf,
    rhype_dir: PathBuf,
    crdt_dir: PathBuf,
    /// Where backups, the F6 marker and deleted books' repositories go.
    backup_root: PathBuf,
    /// F5 (git a live mirror) or F6 (git frozen). `restart` keeps it.
    mode: Mode,
    /// What `flag_projects` last set, so `restart` keeps it.
    flagged: Option<String>,
    // Held for the lifetime of the test so the tempdir isn't deleted early.
    _dir: tempfile::TempDir,
}

pub struct Resp {
    pub status: StatusCode,
    pub json: Value,
}

impl Resp {
    /// Convenience: the `id` field of a JSON object response.
    pub fn id(&self) -> String {
        self.json
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("response has no `id`: {}", self.json))
            .to_string()
    }
}

impl TestApp {
    /// An app in F5 mode: git is a live mirror, nothing is cut over unless a test says so.
    pub async fn new() -> Self {
        Self::with_mode(Mode::Mirror).await
    }

    /// An app in F6 mode from the start: git frozen, every book cut over, no backup
    /// (there is nothing to back up). For the transition itself, see `boot`.
    pub async fn new_frozen() -> Self {
        Self::with_mode(Mode::Frozen).await
    }

    /// A server that has never run: paths, and nothing at any of them. Boot it with
    /// [`Self::boot_as_deployed`].
    pub fn undeployed() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        TestApp {
            router: axum::Router::new(),
            state: None,
            cookie: None,
            last_set_cookies: Vec::new(),
            headers: Vec::new(),
            db_url: format!("sqlite:{}", dir.path().join("plotweb.db").display()),
            book_dir: dir.path().join("books"),
            rhype_dir: dir.path().join("rhype"),
            crdt_dir: dir.path().join("crdt"),
            backup_root: dir.path().join("backups"),
            mode: Mode::Mirror,
            flagged: None,
            _dir: dir,
        }
    }

    async fn with_mode(mode: Mode) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let db_path = dir.path().join(format!("test_{n}.db"));
        let db_url = format!("sqlite:{}", db_path.display());
        let book_dir = dir.path().join("books");
        let rhype_dir = dir.path().join("rhype");
        let crdt_dir = dir.path().join("crdt");
        let backup_root = dir.path().join("backups");

        let state = build_state_with(
            &db_url,
            book_dir.clone(),
            &rhype_dir,
            crdt_dir.clone(),
            None,
            mode.clone(),
            Some(backup_root.clone()),
        )
        .await;
        switch_off(&state);
        flag_for_suite(
            &state,
            &BackupPaths {
                db_url: db_url.clone(),
                rhype_dir: rhype_dir.clone(),
                crdt_dir: crdt_dir.clone(),
                backup_root: backup_root.clone(),
            },
        );
        let headers = if projects_everywhere() {
            vec![("x-plotweb-client".to_string(), SCHEMA_2_CLIENT.to_string())]
        } else {
            Vec::new()
        };
        TestApp {
            router: test_router(state.clone()).await,
            state: Some(state),
            cookie: None,
            last_set_cookies: Vec::new(),
            headers,
            db_url,
            book_dir,
            rhype_dir,
            crdt_dir,
            backup_root,
            mode,
            flagged: None,
            _dir: dir,
        }
    }

    /// Restart the way production boots (`boot_state`): the F6 transition runs if it is
    /// due, with `opts` (`None`: the defaults, backups under this app's backup root), and
    /// the app comes back in whichever mode it decided.
    ///
    /// No book is project-backed or has the binder afterwards unless the environment
    /// says which (see [`Self::boot_as_deployed`] for what an unset variable does).
    pub async fn boot(&mut self, opts: Option<plotweb_server::f6::Options>) {
        self.boot_as_deployed(opts).await;
        if std::env::var_os(plotweb_server::projects::ENV).is_none() {
            self.state().projects.set("off");
        }
        if std::env::var_os(plotweb_server::binder::ENV).is_none() {
            self.state().binder.set("off");
        }
        flag_for_suite(self.state(), &self.backup_paths());
    }

    /// [`Self::boot`] with what the environment says left as it is, unset included.
    pub async fn boot_as_deployed(&mut self, opts: Option<plotweb_server::f6::Options>) {
        self.router = axum::Router::new();
        self.state = None;
        let opts = opts.unwrap_or_else(|| plotweb_server::f6::Options::new(self.backup_root.clone()));
        let state = plotweb_server::boot_state(
            &self.db_url,
            self.book_dir.clone(),
            &self.rhype_dir,
            self.crdt_dir.clone(),
            None,
            &opts,
        )
        .await;
        self.mode = if state.git_is_live() { Mode::Mirror } else { Mode::Frozen };
        self.state = Some(state.clone());
        self.router = test_router(state).await;
    }

    /// Where backups, the F6 marker and deleted books' repositories go.
    pub fn backup_root(&self) -> &PathBuf {
        &self.backup_root
    }

    /// The SQLite URL this app's database lives at.
    pub fn db_url(&self) -> &str {
        &self.db_url
    }

    /// The rhypedb directory.
    pub fn rhype_dir(&self) -> &PathBuf {
        &self.rhype_dir
    }

    /// The git `DATA_DIR` these stores live under — so a test can point the
    /// lock-free migration backfill/audit at the same books it created over HTTP.
    pub fn book_dir(&self) -> &PathBuf {
        &self.book_dir
    }

    /// The app's live `AppState` — for driving in-process tooling (e.g. the
    /// ownership-aware `user:` backfill) against the same open stores.
    pub fn state(&self) -> &AppState {
        self.state.as_ref().expect("app state")
    }

    /// Cut `book_id` over to the canonical store, as `PLOTWEB_CUTOVER_BOOKS` would in
    /// production — set on the state rather than the process environment, so tests
    /// running in parallel can't cut each other's books over.
    pub async fn cut_over(&mut self, book_id: &str) {
        let mut state = self.state.take().expect("app state");
        state.cutover = plotweb_server::cutover::Cutover::parse(book_id);
        self.state = Some(state.clone());
        self.router = test_router(state).await;
    }

    /// The canonical Automerge blob store (`PLOTWEB_CRDT_DIR`) this app syncs into —
    /// so a test can point the migration backfill at it, or inspect what sync wrote.
    pub fn crdt_dir(&self) -> &PathBuf {
        &self.crdt_dir
    }

    /// Rebuild the app over the SAME on-disk stores (simulating a server
    /// restart), keeping the client's session cookie. The SQLite-backed session
    /// store must return the still-valid session afterwards.
    pub async fn restart(&mut self) {
        // Drop the old app first: its `RhypeStore` holds an exclusive lock on the
        // rhype data dir, so the new `build_state` can't open it until the old
        // one is released. That means BOTH holders: the router and our state clone.
        self.router = axum::Router::new();
        self.state = None;
        let state = build_state_with(
            &self.db_url,
            self.book_dir.clone(),
            &self.rhype_dir,
            self.crdt_dir.clone(),
            None,
            self.mode.clone(),
            Some(self.backup_root.clone()),
        )
        .await;
        switch_off(&state);
        // Keep whatever books were flagged before the restart, as the variable would.
        let flagged = self.flagged.clone();
        match &flagged {
            Some(spec) => {
                state.projects.set(or_off(spec));
                state
                    .projects
                    .set_coverage(self.backup_paths().take(plotweb_server::f6::DEFAULT_RESERVE, &state.projects.wanted()));
            }
            None => flag_for_suite(&state, &self.backup_paths()),
        }
        self.state = Some(state.clone());
        self.router = test_router(state).await;
    }

    /// Flag books as projects (phase P, P2), as `PLOTWEB_PROJECTS_BOOKS` would: `*`,
    /// or comma-separated ids. Shared by every clone of the state, and kept across
    /// `restart`. Projects are created lazily, on the book's next use; call
    /// [`Self::boot_projects`] to run the boot pass instead.
    ///
    /// Runs the boot-time pre-projects backup pass first (phase P, P4: nothing creates
    /// a project unless a backup covers its book), as `boot_state` does: a backup is
    /// taken only for flagged books without a project that no earlier one covers. See
    /// [`Self::flag_projects_without_backup`].
    pub fn flag_projects(&mut self, spec: &str) {
        self.state().projects.set(or_off(spec));
        self.flagged = Some(spec.to_string());
        let wanted = self.state().projects.wanted();
        let coverage = self.backup_paths().take(plotweb_server::f6::DEFAULT_RESERVE, &wanted);
        self.state().projects.set_coverage(coverage);
    }

    /// [`Self::flag_projects`] leaving the pre-projects backup as it stands.
    pub fn flag_projects_without_backup(&mut self, spec: &str) {
        self.state().projects.set(or_off(spec));
        self.flagged = Some(spec.to_string());
    }

    /// Run the boot-time pre-projects backup pass now for what is flagged (`reserve`:
    /// free space it must leave) and record its outcome on the state, as `boot_state`
    /// does. The same reserve applies to runtime backups afterwards.
    pub fn take_projects_backup(&mut self, reserve: u64) -> plotweb_server::projects::backup::Coverage {
        let wanted = self.state().projects.wanted();
        let coverage = self.backup_paths().take(reserve, &wanted);
        self.state().projects.set_coverage(coverage.clone());
        self.state().projects.set_reserve(reserve);
        coverage
    }

    fn backup_paths(&self) -> BackupPaths {
        BackupPaths {
            db_url: self.db_url.clone(),
            rhype_dir: self.rhype_dir.clone(),
            crdt_dir: self.crdt_dir.clone(),
            backup_root: self.backup_root.clone(),
        }
    }

    /// Name books for the binder (phase P, P7a; `PLOTWEB_BINDER_BOOKS`) and run the
    /// boot-time pre-binder backup pass for them, as `boot_state` does. Returns the
    /// pass's coverage.
    pub fn flag_binder(&mut self, spec: &str) -> plotweb_server::projects::backup::Coverage {
        self.state().binder.set(&binder_spec(spec));
        let wanted = self.state().binder.wanted();
        let coverage = self.backup_paths().take_binder(plotweb_server::f6::DEFAULT_RESERVE, &wanted);
        self.state().binder.set_coverage(coverage.clone());
        coverage
    }

    /// The boot-time pre-binder backup pass for what is named now, with `reserve` to leave
    /// free (`u64::MAX`: it fails), here and in runtime backups afterwards.
    pub fn take_binder_backup(&mut self, reserve: u64) -> plotweb_server::projects::backup::Coverage {
        let wanted = self.state().binder.wanted();
        let coverage = self.backup_paths().take_binder(reserve, &wanted);
        self.state().binder.set_coverage(coverage.clone());
        self.state().binder.set_reserve(reserve);
        coverage
    }

    /// [`Self::flag_binder`] leaving the pre-binder backup as it stands.
    pub fn flag_binder_without_backup(&mut self, spec: &str) {
        self.state().binder.set(&binder_spec(spec));
    }

    /// Run the projects boot pass, as `main` does before serving.
    pub async fn boot_projects(&self) -> plotweb_server::projects::BootSummary {
        plotweb_server::projects::boot(self.state()).await
    }

    async fn send(&mut self, mut req: Request<Body>) -> Resp {
        if let Some(c) = &self.cookie {
            req.headers_mut()
                .insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let resp = self.router.clone().oneshot(req).await.expect("response");

        // Capture the session cookie for subsequent requests, as a browser would: a
        // removal (empty value, `Max-Age=0`) deletes it.
        self.last_set_cookies = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_string))
            .collect();
        for s in &self.last_set_cookies {
            // Keep just the `name=value` pair (drop attributes after `;`).
            let pair = s.split(';').next().unwrap_or(s).trim().to_string();
            let removal = pair.ends_with('=') || s.to_ascii_lowercase().contains("max-age=0");
            self.cookie = if removal { None } else { Some(pair) };
        }

        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Resp { status, json }
    }

    pub async fn get(&mut self, uri: &str) -> Resp {
        let req = Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        self.send(req).await
    }

    pub async fn post(&mut self, uri: &str, body: &Value) -> Resp {
        self.body_req("POST", uri, body).await
    }

    pub async fn put(&mut self, uri: &str, body: &Value) -> Resp {
        self.body_req("PUT", uri, body).await
    }

    pub async fn delete(&mut self, uri: &str) -> Resp {
        let req = Request::builder()
            .method("DELETE")
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        self.send(req).await
    }

    async fn body_req(&mut self, method: &str, uri: &str, body: &Value) -> Resp {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(body).unwrap()))
            .unwrap();
        self.send(req).await
    }

    /// POST raw bytes and read raw bytes back — the sync endpoints' wire format
    /// (`application/octet-stream`), which is not JSON in either direction.
    pub async fn post_bytes(&mut self, uri: &str, body: &[u8]) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/octet-stream")
            .body(Body::from(body.to_vec()))
            .unwrap();
        if let Some(c) = &self.cookie {
            req.headers_mut()
                .insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let resp = self.router.clone().oneshot(req).await.expect("response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, bytes.to_vec())
    }

    /// GET raw bytes — the canonical-document endpoint's wire format.
    pub async fn get_bytes(&mut self, uri: &str) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        if let Some(c) = &self.cookie {
            req.headers_mut()
                .insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let resp = self.router.clone().oneshot(req).await.expect("response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, bytes.to_vec())
    }

    /// GET raw bytes plus the response headers — for the identity headers a client
    /// reads to tell a rebuilt document from an unrelated one.
    pub async fn get_bytes_with_headers(
        &mut self,
        uri: &str,
    ) -> (StatusCode, axum::http::HeaderMap) {
        let mut req = Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        if let Some(c) = &self.cookie {
            req.headers_mut()
                .insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let resp = self.router.clone().oneshot(req).await.expect("response");
        (resp.status(), resp.headers().clone())
    }

    /// POST a multipart file upload (single `file` field).
    pub async fn post_multipart(&mut self, uri: &str, filename: &str, data: &[u8]) -> Resp {
        let boundary = "----plotwebtestboundary";
        let mut body = Vec::new();
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        self.send(req).await
    }

    /// Send a request with an explicit `Authorization` header (or none) and
    /// **without** the session cookie — how an agent holding a personal access
    /// token talks to the server. The stored cookie is left untouched, so the
    /// test's session carries on afterwards.
    pub async fn bearer(
        &mut self,
        method: &str,
        uri: &str,
        authorization: Option<&str>,
        body: Option<&Value>,
    ) -> Resp {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(auth) = authorization {
            builder = builder.header("authorization", auth);
        }
        let req = match body {
            Some(b) => builder
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(b).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let resp = self.router.clone().oneshot(req).await.expect("response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Resp { status, json }
    }

    /// Send a fully built request as-is — no session cookie, no added headers — and
    /// return the raw response. For transports whose headers matter (the MCP endpoint
    /// negotiates on `Accept` and answers JSON or SSE).
    pub async fn send_raw(
        &mut self,
        req: Request<Body>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let resp = self.router.clone().oneshot(req).await.expect("response");
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, headers, bytes.to_vec())
    }

    /// Send `name: value` with every later request (`None` stops sending it).
    pub fn set_header(&mut self, name: &str, value: Option<&str>) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        if let Some(v) = value {
            self.headers.push((name.to_string(), v.to_string()));
        }
    }

    /// Play a client that identifies itself (`x-plotweb-client`), or (`None`) one from
    /// before P0 that sends nothing.
    pub fn set_client(&mut self, header: Option<&str>) {
        self.set_header("x-plotweb-client", header);
    }

    /// A request made on its own task, with this app's session and headers, that does not
    /// borrow the app: for tests that race a request against something else. `body` is
    /// JSON when given; `raw` sends bytes instead (a sync round).
    pub fn detached(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        raw: Option<Vec<u8>>,
    ) -> tokio::task::JoinHandle<(StatusCode, Vec<u8>)> {
        let mut builder = Request::builder().method(method).uri(uri);
        let payload = match (body, raw) {
            (Some(json), _) => {
                builder = builder.header("content-type", "application/json");
                Body::from(json.to_string())
            }
            (None, Some(bytes)) => {
                builder = builder.header("content-type", "application/octet-stream");
                Body::from(bytes)
            }
            (None, None) => Body::empty(),
        };
        let mut req = builder.body(payload).unwrap();
        if let Some(c) = &self.cookie {
            req.headers_mut().insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let router = self.router.clone();
        tokio::spawn(async move {
            let resp = router.oneshot(req).await.expect("response");
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.expect("body");
            (status, bytes.to_vec())
        })
    }

    fn apply_headers(&self, req: &mut Request<Body>) {
        for (name, value) in &self.headers {
            req.headers_mut().insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).expect("header name"),
                value.parse().expect("header value"),
            );
        }
    }

    /// Drop any stored session cookie (simulate a fresh, unauthenticated client).
    pub fn logout_local(&mut self) {
        self.cookie = None;
    }

    /// The `Set-Cookie` headers the last answer carried.
    pub fn last_set_cookies(&self) -> &[String] {
        &self.last_set_cookies
    }

    /// Whether the last answer removed the session cookie.
    pub fn last_removed_session_cookie(&self) -> bool {
        self.last_set_cookies
            .iter()
            .any(|c| c.starts_with("id=;") || (c.starts_with("id=") && c.to_ascii_lowercase().contains("max-age=0")))
    }

    /// The session cookie held now (`name=value`), if any.
    pub fn session_cookie(&self) -> Option<String> {
        self.cookie.clone()
    }

    /// Hold `cookie` as the session cookie: a client still sending an old one.
    pub fn use_session_cookie(&mut self, cookie: Option<String>) {
        self.cookie = cookie;
    }

    // ── High-level helpers ──────────────────────────────────────────

    /// Register a user and leave the session authenticated. Returns the user id.
    pub async fn register(&mut self, username: &str, password: &str) -> String {
        let r = self
            .post(
                "/api/auth/register",
                &json!({
                    "username": username,
                    "email": format!("{username}@example.com"),
                    "password": password,
                }),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "register: {}", r.json);
        r.id()
    }

    pub async fn login(&mut self, username: &str, password: &str) -> Resp {
        self.post(
            "/api/auth/login",
            &json!({ "username": username, "password": password }),
        )
        .await
    }

    /// Create a book, returning its id (session must be authenticated).
    pub async fn create_book(&mut self, title: &str) -> String {
        let r = self
            .post(
                "/api/books",
                &json!({ "title": title, "description": "desc" }),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "create_book: {}", r.json);
        r.id()
    }

    /// Create a chapter, returning its id.
    pub async fn create_chapter(&mut self, book_id: &str, title: &str) -> String {
        let r = self
            .post(
                &format!("/api/books/{book_id}/chapters"),
                &json!({ "title": title }),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "create_chapter: {}", r.json);
        r.id()
    }
}

// ── Phase P, P5: non-flat manuscripts ────────────────────────────────────────

/// Edit a project-backed book's stored project in place, as a schema-2 device whose
/// change has synced would leave it (the book must already have its project).
pub fn edit_project(app: &TestApp, book_id: &str, edit: impl FnOnce(&mut plotweb_crdt::project::Project)) {
    let (mut project, _) = plotweb_server::projects::load_blocking(app.crdt_dir(), book_id)
        .expect("store read")
        .expect("the book has a project");
    edit(&mut project);
    plotweb_server::sync::save_project_doc(
        app.crdt_dir(),
        &plotweb_server::projects::doc_id(book_id),
        &project.save(),
    )
    .expect("save project");
}

/// Write a body document of `book_id` (any name: `chapter:`, `node:`, …) as a device's
/// first push would leave it: claimed for the book, holding `content`.
pub fn write_body(app: &TestApp, book_id: &str, doc_id: &str, content: &str) {
    assert!(
        plotweb_server::owners::claim(app.crdt_dir(), doc_id, book_id, "test").expect("claim"),
        "{doc_id} belongs to another book"
    );
    plotweb_server::sync::apply_body_content(
        app.crdt_dir(),
        doc_id,
        "chapter",
        content,
        plotweb_crdt::BodyKind::Chapter,
    )
    .expect("write body");
}

/// A one-paragraph editor document, in the key order the store gives it back in.
pub fn paragraph_doc(text: &str) -> String {
    let text = serde_json::to_string(text).expect("a JSON string");
    format!(r#"{{"type":"doc","content":[{{"type":"paragraph","content":[{{"type":"text","text":{text}}}]}}]}}"#)
}

// ── The two-manuscript project (P9) ─────────────────────────────────────────

/// A plain node record for a test project.
pub fn node(id: &str, title: &str, body: Option<&str>) -> plotweb_common::tree::NodeRecord {
    use plotweb_common::tree::{Kind, NodeId, NodeRecord};
    let mut r = NodeRecord::new(NodeId::new(id), Kind::Node);
    r.title = title.into();
    r.body = body.map(str::to_string);
    r
}

/// The *Salt Road* project (phase P, P9; `docs/phase-p9-manuscripts.md`): *The Salt
/// Road* (the primary, the book's own root: chapters "Harbour" and "Inland", with prose)
/// served from its project, plus *Tidewater* (`ms2`, Chapter › Scene, typography Lora):
///
/// ```text
/// Low water   chapter:t1  "Tide out at dawn."
///   Mudflats  node:s1     "Birds on the mud."
/// Flood       chapter:t2  "The water comes back."
/// (Cut)       chapter:t3  excluded
/// ```
///
/// Returns the app, the book id and the primary's chapter ids.
pub async fn salt_road() -> (TestApp, String, Vec<String>) {
    use plotweb_common::tree::{self, ManuscriptMeta, NodeId, PosKey};
    let mut app = TestApp::new_frozen().await;
    app.flag_projects("");
    app.set_client(Some(SCHEMA_2_CLIENT));
    app.register("author", "password123").await;
    let book = app.create_book("The Salt Road").await;
    let mut chapters = Vec::new();
    for (title, text) in [("Harbour", "Salt on the wind."), ("Inland", "The road climbs.")] {
        let ch = app.create_chapter(&book, title).await;
        let r = app
            .put(&format!("/api/books/{book}/chapters/{ch}"), &json!({ "content": paragraph_doc(text) }))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        chapters.push(ch);
    }
    app.flag_projects(&book);
    app.boot_projects().await;
    assert!(
        plotweb_server::projects::load_blocking(app.crdt_dir(), &book).unwrap().is_some(),
        "the project exists"
    );
    edit_project(&app, &book, |p| {
        let meta = ManuscriptMeta {
            levels: vec!["Chapter".into(), "Scene".into()],
            font_settings_json: r#"{"body":"Lora"}"#.into(),
            ..Default::default()
        };
        p.create_manuscript(&NodeId::new("ms2"), "Tidewater", &meta, tree::after(&PosKey::first())).unwrap();
        let ms2 = NodeId::new("ms2");
        p.create_at(node("t1", "Low water", Some("chapter:t1")), &ms2, 0).unwrap();
        p.create_at(node("s1", "Mudflats", Some("node:s1")), &NodeId::new("t1"), 0).unwrap();
        p.create_at(node("t2", "Flood", Some("chapter:t2")), &ms2, 1).unwrap();
        p.create_at(node("t3", "Cut", Some("chapter:t3")), &ms2, 2).unwrap();
        p.set_fields(&NodeId::new("t3"), |r| r.excluded = true).unwrap();
    });
    write_body(&app, &book, "chapter:t1", &paragraph_doc("Tide out at dawn."));
    write_body(&app, &book, "node:s1", &paragraph_doc("Birds on the mud."));
    write_body(&app, &book, "chapter:t2", &paragraph_doc("The water comes back."));
    write_body(&app, &book, "chapter:t3", &paragraph_doc("Never shown."));
    (app, book, chapters)
}
