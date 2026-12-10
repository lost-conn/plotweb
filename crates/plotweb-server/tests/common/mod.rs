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

pub struct TestApp {
    router: axum::Router,
    // A clone of the app's own state, so a test can drive in-process tooling (the
    // migration passes) against the SAME open stores the router is serving from —
    // rhypedb is single-writer, so a second handle on the same dir would fail. Held as
    // an `Option` because `restart` must DROP it (it owns a rhypedb handle, and the
    // rebuilt app cannot take the data-dir lock until every old handle is gone).
    state: Option<AppState>,
    cookie: Option<String>,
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
        TestApp {
            router: test_router(state.clone()).await,
            state: Some(state),
            cookie: None,
            headers: Vec::new(),
            db_url,
            book_dir,
            rhype_dir,
            crdt_dir,
            backup_root,
            mode,
            _dir: dir,
        }
    }

    /// Restart the way production boots (`boot_state`): the F6 transition runs if it is
    /// due, with `opts` (`None`: the defaults, backups under this app's backup root), and
    /// the app comes back in whichever mode it decided.
    pub async fn boot(&mut self, opts: Option<plotweb_server::f6::Options>) {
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
        self.state = Some(state.clone());
        self.router = test_router(state).await;
    }

    async fn send(&mut self, mut req: Request<Body>) -> Resp {
        if let Some(c) = &self.cookie {
            req.headers_mut()
                .insert("cookie", c.parse().expect("cookie header"));
        }
        self.apply_headers(&mut req);
        let resp = self.router.clone().oneshot(req).await.expect("response");

        // Capture session cookie for subsequent requests.
        if let Some(sc) = resp.headers().get("set-cookie") {
            if let Ok(s) = sc.to_str() {
                // Keep just the `name=value` pair (drop attributes after `;`).
                let pair = s.split(';').next().unwrap_or(s).to_string();
                self.cookie = Some(pair);
            }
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
