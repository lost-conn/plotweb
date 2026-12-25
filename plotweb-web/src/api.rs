//! Cross-platform HTTP API helpers over [`rinch_http`].
//!
//! The request/response calls (`get`/`post`/`put`/`delete_req`) are **callback-
//! based** and work on both web (wasm, `web_sys::fetch`) and native (`ureq`) —
//! `rinch_http` invokes the callback on the UI thread, so the closure can update
//! rinch Signals directly. JSON (de)serialization and error extraction stay here.
//!
//! [`save_file`] saves a file on both (the author's export and a beta reader's copy).
//! File upload (`upload_file`/`upload_image`) is still web-only (it uses `web_sys`
//! File/Blob); native file dialogs are a later phase.

use serde::de::DeserializeOwned;
use serde::Serialize;

#[cfg(target_arch = "wasm32")]
use rinch_http::fetch;
use rinch_http::{HttpError, Request, Response};

#[derive(Debug)]
pub struct ApiError {
    pub message: String,
    /// The HTTP status the server answered with (0: no answer, or not an HTTP error).
    pub status: u16,
}

/// What a REST call reports when the server answered 426 for its book: this build is
/// too old for that book, which is now held exactly as a sync 426 holds it (phase P;
/// the banner says so). An edit is in this device's store meanwhile, so an autosave
/// counts it as saved on this device rather than failed.
pub const HELD_MESSAGE: &str = "This project needs a newer PlotWeb. Update to keep syncing.";

/// What a request that got no answer says, wherever it is shown.
pub const NOT_REACHED: &str = "PlotWeb could not be reached. Check your connection and try again.";
/// The same for a change the server was asked for and that was given up on: it may have
/// been made all the same, so nobody may say that it was not.
pub const NOT_ANSWERED: &str = "PlotWeb did not answer in time, so this may have been done all the same. Check before trying again.";
/// The same for one the server, or something before it, could not answer properly.
const IN_TROUBLE: &str = "PlotWeb is not answering properly just now. Try again in a moment.";

impl ApiError {
    /// Whether this is the 426 hold ([`HELD_MESSAGE`]).
    pub fn is_held(&self) -> bool {
        self.message == HELD_MESSAGE
    }

    /// Whether what was asked for may have been done all the same ([`NOT_ANSWERED`]).
    pub fn is_unsure(&self) -> bool {
        self.message == NOT_ANSWERED
    }

    /// What to show for a change that failed: `not_done` ("“X” was not deleted.") and why,
    /// or without it when nobody knows that.
    pub fn after(&self, not_done: &str) -> String {
        if self.is_unsure() { self.message.clone() } else { format!("{not_done} {}", self.message) }
    }
}

/// What a request given up on fails with, on web ([`patient`]).
#[cfg(target_arch = "wasm32")]
const GAVE_UP: &str = "the server did not answer in time";

/// Whether `e` is a request given up on once it was with the server, or on its way there:
/// what it asked for may have been done.
fn gave_up(e: &HttpError) -> bool {
    let (HttpError::Network(why) | HttpError::Body(why)) = e else { return false };
    #[cfg(target_arch = "wasm32")]
    return why == GAVE_UP;
    // ureq's words. (Never reached: it was neither looked up nor connected to.)
    #[cfg(not(target_arch = "wasm32"))]
    return why.strip_prefix("timeout: ").is_some_and(|phase| phase != "connect" && phase != "resolve");
}

/// The book a REST path is about (`/api/books/{id}[/…]`).
pub fn book_of(url: &str) -> Option<&str> {
    let id = url.strip_prefix("/api/books/")?.split(['/', '?']).next()?;
    (!id.is_empty()).then_some(id)
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

// Mirrors `rinch_http::HttpCallback`: invoked on the UI thread on both targets and
// never crosses a thread boundary, so it need not be `Send` — letting callbacks
// capture `!Send` UI state such as the Rc-based editor handles.
pub trait ApiCallback<T>: FnOnce(Result<T, ApiError>) + 'static {}
impl<T, F> ApiCallback<T> for F where F: FnOnce(Result<T, ApiError>) + 'static {}

/// The origin prepended to API paths.
///
/// Empty on web — relative `/api/...` paths resolve against the page origin. On
/// native there is no page origin and `ureq` needs an absolute URL, so we prepend
/// the hosted server's address (override with `PLOTWEB_SERVER`).
#[cfg(target_arch = "wasm32")]
fn base_url() -> String {
    String::new()
}

#[cfg(not(target_arch = "wasm32"))]
fn base_url() -> String {
    std::env::var("PLOTWEB_SERVER")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

/// The server a desktop build talks to when `PLOTWEB_SERVER` is unset.
///
/// A downloaded build has no wrapper script to set the variable, so a release
/// build defaults to the hosted server; a debug build keeps defaulting to a local
/// dev server. `PLOTWEB_DEFAULT_SERVER` at *compile* time overrides both (for a
/// build aimed at another deployment).
#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_SERVER: &str = match option_env!("PLOTWEB_DEFAULT_SERVER") {
    Some(s) => s,
    None if cfg!(debug_assertions) => "http://127.0.0.1:3000",
    None => "https://pw.lostconnection.dev",
};

/// Resolve an API path to the full URL for the current platform.
fn full_url(path: &str) -> String {
    format!("{}{}", base_url(), path)
}

/// The address people reach this app's server at, for a link to be opened elsewhere: the
/// page's own origin on web, the configured server on desktop.
pub fn server_origin() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        crate::platform::window().and_then(|w| w.location().origin().ok()).unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        base_url()
    }
}

/// A request to **our** server: names this client (`x-plotweb-client`, phase P) so the
/// server can record the device and gate sync by schema. Every request built in this
/// module goes through here; requests to anyone else (Google Fonts) must not.
fn ours(req: Request) -> Request {
    let req = req.header(plotweb_common::client::CLIENT_HEADER, crate::client_id::header_value());
    // Desktop: the session kept from the last launch, which the cookie jar does not have.
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(cookie) = crate::kept_session::cookie_to_send() {
        return req.header("Cookie", cookie);
    }
    req
}

/// Desktop: `rinch_http::fetch`, for a request to our server ([`ours`]). A session cookie its
/// answer sets goes into the app's cookie jar, and `kept_session` hears of it.
#[cfg(not(target_arch = "wasm32"))]
fn fetch(req: Request, on_done: impl FnOnce(Result<Response, HttpError>) + 'static) {
    rinch_http::fetch(req, move |res| {
        if let Ok(res) = &res {
            if let Some(set) = res.header("set-cookie") {
                crate::kept_session::heard(set);
            }
            crate::pictures::server_answered();
        }
        on_done(res)
    });
}

/// Desktop: a picture of our server's at `path` (`/api/…`), waited for on this thread, one
/// of rinch's that load pictures (`crate::pictures`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_picture(path: &str) -> Result<Response, HttpError> {
    let res = rinch_http::fetch_blocking(ours(Request::get(full_url(path))))?;
    if let Some(set) = res.header("set-cookie").map(str::to_string) {
        // What is kept is written on the main thread only.
        rinch_core::run_on_main_thread(move || crate::kept_session::heard(&set));
    }
    Ok(res)
}

/// The session is over, or the author left it: desktop, the app holds it no more. (A
/// browser's cookie is the server's to remove.)
pub(crate) fn let_session_go() {
    #[cfg(not(target_arch = "wasm32"))]
    crate::kept_session::let_go();
}

/// What a request asked for: its url, and whether it changes something there.
struct Asked {
    url: String,
    change: bool,
}

/// Turn a raw [`rinch_http`] result into the deserialized `T` or an [`ApiError`].
///
/// Runs inside the fetch callback (on the UI thread). A 4xx/5xx response carries
/// its body, so we surface the server's `{ "error": ... }` message when present.
fn parse<T: DeserializeOwned>(asked: &Asked, result: Result<Response, HttpError>) -> Result<T, ApiError> {
    let Asked { url, change } = asked;
    let resp = result.map_err(|e| {
        log::info!("{url}: {e}");
        let message = if *change && gave_up(&e) { NOT_ANSWERED } else { NOT_REACHED };
        ApiError { status: 0, message: message.to_string() }
    })?;
    let status = resp.status;
    let text = resp.text();

    if status == 426 && let Some(book_id) = book_of(url) {
        crate::sync::hold_book_for_rest(book_id, &text);
        return Err(ApiError { status: 0, message: HELD_MESSAGE.to_string() });
    }

    if status >= 400 {
        if let Ok(err) = serde_json::from_str::<plotweb_common::ApiError>(&text) {
            return Err(ApiError { status, message: err.error });
        }
        if status >= 500 {
            // A proxy's page, or an error the server did not word.
            log::warn!("{url}: HTTP {status}");
            return Err(ApiError { status, message: IN_TROUBLE.to_string() });
        }
        return Err(ApiError {
            status,
            message: format!("HTTP {}: {}", status, text),
        });
    }

    serde_json::from_str(&text).map_err(|e| {
        log::warn!("{url}: the answer does not read: {e}");
        ApiError { status: 0, message: NOT_REACHED.to_string() }
    })
}

// Each of these is given up on when nothing comes ([`fetch_patiently`]): a failure with
// status 0. None is ever asked again from here, so a change is made once at most for each
// call; who calls again for a change must be sure it may be made twice.

/// `GET url`, deserializing the JSON body into `T`.
///
/// A project's, while the server has not said who is signed in ([`crate::session`]), fails
/// as when nothing answers, and at once: this device's copy is shown for it, which must not
/// wait for a connection that hangs.
pub fn get<T: DeserializeOwned + 'static>(url: &str, on_done: impl ApiCallback<T>) {
    if book_of(url).is_some() && crate::session::unconfirmed() {
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(0, move || {
                on_done(Err(ApiError { status: 0, message: NOT_REACHED.to_string() }))
            })
        });
        return;
    }
    let req = ours(Request::get(&full_url(url))).header("Content-Type", "application/json");
    let asked = Asked { url: url.to_string(), change: false };
    fetch_patiently(req, move |res| on_done(parse::<T>(&asked, res)));
}

/// `POST url` with a JSON `body`, deserializing the JSON response into `T`.
pub fn post<B: Serialize, T: DeserializeOwned + 'static>(
    url: &str,
    body: &B,
    on_done: impl ApiCallback<T>,
) {
    let json = serde_json::to_string(body).unwrap_or_default();
    let req = ours(Request::post(&full_url(url)))
        .header("Content-Type", "application/json")
        .body_str(&json);
    let asked = Asked { url: url.to_string(), change: true };
    fetch_patiently(req, move |res| on_done(parse::<T>(&asked, res)));
}

/// `POST url` like [`post`], also handing over an error reply's JSON body: a reply that
/// failed can still say what happened before it did (a restore stopped partway names
/// what it took back from other manuscripts, P9c).
pub fn post_keeping_error_body<B: Serialize, T: DeserializeOwned + 'static>(
    url: &str,
    body: &B,
    on_done: impl FnOnce(Result<T, ApiError>, Option<serde_json::Value>) + 'static,
) {
    let json = serde_json::to_string(body).unwrap_or_default();
    let req = ours(Request::post(&full_url(url)))
        .header("Content-Type", "application/json")
        .body_str(&json);
    let asked = Asked { url: url.to_string(), change: true };
    fetch_patiently(req, move |res| {
        let error_body = res
            .as_ref()
            .ok()
            .filter(|r| r.status >= 400)
            .and_then(|r| serde_json::from_str::<serde_json::Value>(&r.text()).ok());
        on_done(parse::<T>(&asked, res), error_body)
    });
}

/// `PUT url` with a JSON `body`, deserializing the JSON response into `T`.
pub fn put<B: Serialize, T: DeserializeOwned + 'static>(
    url: &str,
    body: &B,
    on_done: impl ApiCallback<T>,
) {
    let json = serde_json::to_string(body).unwrap_or_default();
    let req = ours(Request::put(&full_url(url)))
        .header("Content-Type", "application/json")
        .body_str(&json);
    let asked = Asked { url: url.to_string(), change: true };
    fetch_patiently(req, move |res| on_done(parse::<T>(&asked, res)));
}

/// How long a text this device holds is waited for from the server.
const TEXT_PATIENCE_MS: u32 = 4_000;

/// [`get`] for the text of body `doc`: if the server is silent for a few seconds and this
/// device stores that body, it fails as when nothing answers, so that the stored text is
/// opened. What the server has comes by sync. `None`: only the server can have it.
pub fn get_text<T: DeserializeOwned + 'static>(url: &str, doc: Option<String>, on_done: impl ApiCallback<T>) {
    let Some(doc) = doc else { return get(url, on_done) };
    let once = std::rc::Rc::new(std::cell::RefCell::new(Some(on_done)));
    let answered = once.clone();
    get(url, move |result| {
        let done = answered.borrow_mut().take();
        if let Some(done) = done {
            done(result);
        }
    });
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(TEXT_PATIENCE_MS, move || {
            if once.borrow().is_none() {
                return;
            }
            crate::local_store::spawn(async move {
                if !matches!(crate::local_store::stored_body_content(&doc).await, Ok(Some(_))) {
                    return;
                }
                let done = once.borrow_mut().take();
                if let Some(done) = done {
                    log::info!("{doc}: no answer yet; opening this device's copy");
                    done(Err(ApiError { status: 0, message: NOT_REACHED.to_string() }));
                }
            });
        })
    });
}

// ── Custom dictionary ────────────────────────────────────────────────────────
// Thin wrappers over `get`/`put` so the two spellcheck endpoints are named once
// rather than spelled out at every call site. See `crate::local_dictionary`.

/// `GET /api/me/dictionary` — the signed-in account's custom spellcheck words.
pub fn get_user_dictionary(on_done: impl ApiCallback<plotweb_common::UserDictionary>) {
    get("/api/me/dictionary", on_done);
}

/// `PUT /api/me/dictionary` — replace the account's custom spellcheck words.
///
/// A replace, not an append: the client holds the union of every device's words and
/// pushes that whole set (see `crate::local_dictionary`).
pub fn put_user_dictionary(
    words: &[String],
    on_done: impl ApiCallback<plotweb_common::UserDictionary>,
) {
    let body = plotweb_common::UpdateUserDictionaryRequest {
        words: words.to_vec(),
    };
    put("/api/me/dictionary", &body, on_done);
}

/// A failed binary request: the HTTP status (0 = transport failure, i.e. offline)
/// plus a message. The sync engine branches on `status` — 401 is a *state*
/// (signed out), not an error to retry.
#[derive(Debug, Clone)]
pub struct BinError {
    pub status: u16,
    pub message: String,
}

// ── Requests that must end ───────────────────────────────────────────────────
//
// The sync engine runs one exchange of a document at a time and waits for its answer, so a
// request that never gets one (a connection that died without a word, a server that hangs)
// would stop that document for the rest of the session with nothing having failed; and a
// page waiting for one would wait for good. Every request made in this module (but the
// files a browser sends and saves by itself, `web_files`) therefore gives up, and answers as
// when offline (status 0).
//
// - **Web**: the browser has no useful limit of its own. The fetch is aborted, so its
//   connection is let go and no late answer can arrive.
// - **Desktop**: rinch's client gives up by itself, after a minute.

/// How long the server may stay silent: well past what a busy one takes, and past the
/// other requests of a page full of images going first on a phone's connection.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const SILENCE_MS: u32 = 60_000;

/// How long each request is waited for, by its url.
#[derive(Default)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
struct Patience {
    /// Times each url was given up on since it last answered in ordinary time.
    given_up: std::collections::HashMap<String, u32>,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
impl Patience {
    /// How long to wait for `url` to begin its answer, `sending` bytes going up first. The
    /// browser does not tell how far they are, so they are given the time a very poor
    /// connection needs (4 KB a second); and one given up on is waited for twice as long the
    /// next time, up to eight times, so a slow connection is not cut off again and again.
    fn wait_ms(&self, url: &str, silence_ms: u32, sending: usize) -> u32 {
        let sending_ms = u32::try_from(sending / 4).unwrap_or(u32::MAX).min(600_000);
        silence_ms.saturating_add(sending_ms) << self.given_up.get(url).copied().unwrap_or(0).min(3)
    }

    fn gave_up(&mut self, url: &str) {
        *self.given_up.entry(url.to_string()).or_insert(0) += 1;
    }

    /// `url` answered after `took_ms`. One that needed more than the ordinary time goes on
    /// getting it.
    fn answered(&mut self, url: &str, silence_ms: u32, took_ms: f64) {
        if took_ms < f64::from(silence_ms) {
            self.given_up.remove(url);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_patiently(req: Request, on_done: impl FnOnce(Result<Response, HttpError>) + 'static) {
    fetch(req, on_done);
}

#[cfg(target_arch = "wasm32")]
use patient::fetch_patiently;

/// `rinch_http::fetch` for the browser, given up on when nothing comes ([`Patience`]).
/// rinch's own takes no abort signal.
#[cfg(target_arch = "wasm32")]
mod patient {
    use super::{HttpError, Patience, Request, Response, SILENCE_MS};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    thread_local! {
        static PATIENCE: RefCell<Patience> = RefCell::default();
    }

    /// [`SILENCE_MS`], or what a test asks for (`localStorage["plotweb_sync_wait_ms"]`).
    fn silence_ms() -> u32 {
        crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item("plotweb_sync_wait_ms").ok().flatten())
            .and_then(|ms| ms.trim().parse().ok())
            .unwrap_or(SILENCE_MS)
    }

    /// Aborts a request unless it is told in time to wait on.
    struct Watch {
        controller: web_sys::AbortController,
        timer: Cell<Option<rinch_core::TimeoutHandle>>,
        gave_up: Rc<Cell<bool>>,
    }

    impl Watch {
        fn wait(&self, ms: u32) {
            self.stop();
            let (controller, gave_up) = (self.controller.clone(), self.gave_up.clone());
            self.timer.set(Some(rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(ms, move || {
                    gave_up.set(true);
                    controller.abort();
                })
            })));
        }

        fn stop(&self) {
            if let Some(timer) = self.timer.take() {
                rinch_core::clear_timeout(timer);
            }
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            self.stop();
        }
    }

    pub(super) fn fetch_patiently(req: Request, on_done: impl FnOnce(Result<Response, HttpError>) + 'static) {
        wasm_bindgen_futures::spawn_local(async move {
            let result = run(&req).await;
            // One reactive transaction, as rinch's own fetch answers.
            rinch_core::batch(|| on_done(result));
        });
    }

    async fn run(req: &Request) -> Result<Response, HttpError> {
        let controller = web_sys::AbortController::new().map_err(network)?;
        let watch = Watch { controller, timer: Cell::new(None), gave_up: Rc::default() };
        let silence = silence_ms();
        let began = js_sys::Date::now();
        let sending = req.body.as_ref().map_or(0, Vec::len);
        watch.wait(PATIENCE.with(|p| p.borrow().wait_ms(&req.url, silence, sending)));
        let result = exchange(req, &watch, silence).await;
        watch.stop();
        PATIENCE.with(|p| {
            let mut patience = p.borrow_mut();
            if result.is_ok() {
                patience.answered(&req.url, silence, js_sys::Date::now() - began);
            } else if watch.gave_up.get() {
                patience.gave_up(&req.url);
            }
        });
        match result {
            Err(_) if watch.gave_up.get() => Err(HttpError::Network(super::GAVE_UP.into())),
            result => result,
        }
    }

    async fn exchange(req: &Request, watch: &Watch, silence: u32) -> Result<Response, HttpError> {
        let invalid = |e: JsValue| HttpError::InvalidRequest(format!("{e:?}"));
        let init = web_sys::RequestInit::new();
        init.set_method(req.method.as_str());
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        init.set_signal(Some(&watch.controller.signal()));
        if let Some(body) = &req.body {
            init.set_body(&js_sys::Uint8Array::from(&body[..]).into());
        }
        let request = web_sys::Request::new_with_str_and_init(&req.url, &init).map_err(invalid)?;
        for (name, value) in &req.headers {
            request.headers().set(name, value).map_err(invalid)?;
        }
        let window = crate::platform::window().ok_or_else(|| HttpError::Network("no window".into()))?;
        let resp: web_sys::Response =
            JsFuture::from(window.fetch_with_request(&request)).await.map_err(network)?.unchecked_into();

        let mut headers = Vec::new();
        for pair in js_sys::try_iter(&resp.headers()).ok().flatten().into_iter().flatten().flatten() {
            let pair: js_sys::Array = pair.unchecked_into();
            if let (Some(name), Some(value)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
                headers.push((name, value));
            }
        }
        // Read as it comes: a long document on a slow connection is no silence.
        let mut body = Vec::new();
        if let Some(stream) = resp.body() {
            let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
            loop {
                watch.wait(PATIENCE.with(|p| p.borrow().wait_ms(&req.url, silence, 0)));
                let chunk = JsFuture::from(reader.read()).await.map_err(read)?;
                if js_sys::Reflect::get(&chunk, &"done".into()).map_err(read)?.is_truthy() {
                    break;
                }
                let value = js_sys::Reflect::get(&chunk, &"value".into()).map_err(read)?;
                body.extend(js_sys::Uint8Array::new(&value).to_vec());
            }
        }
        Ok(Response { status: resp.status(), headers, body })
    }

    fn network(e: JsValue) -> HttpError {
        HttpError::Network(format!("{e:?}"))
    }

    fn read(e: JsValue) -> HttpError {
        HttpError::Body(format!("{e:?}"))
    }
}

#[cfg(test)]
mod patience_tests {
    use super::*;

    /// What may have been done is never said to have failed, and nothing else reads so.
    #[test]
    fn a_change_given_up_on_is_not_said_to_have_failed() {
        let said = |change, e: &str| {
            let asked = Asked { url: "/api/books".into(), change };
            let e = parse::<serde_json::Value>(&asked, Err(HttpError::Network(e.into()))).unwrap_err();
            assert_eq!(e.status, 0);
            e
        };
        for late in ["timeout: per read", "timeout: per write", "timeout: global"] {
            let e = said(true, late);
            assert!(e.is_unsure(), "{late}");
            assert!(!e.after("The book was not created.").contains("not created"));
            assert!(!said(false, late).is_unsure(), "reading changes nothing");
        }
        for never in ["timeout: connect", "timeout: resolve", "io: Connection refused"] {
            let e = said(true, never);
            assert_eq!(e.after("The book was not created."), format!("The book was not created. {NOT_REACHED}"));
        }
        // The words rinch passes on are ureq's; were they others, a change given up on
        // would be said to have failed.
        assert!(gave_up(&HttpError::Body("timeout: per read".into())));
    }

    #[test]
    fn a_long_body_and_a_slow_connection_are_given_more_time() {
        let mut p = Patience::default();
        assert_eq!(p.wait_ms("/a", SILENCE_MS, 40), 60_010);
        // A long chapter's whole document at 4 KB a second.
        assert!(p.wait_ms("/a", SILENCE_MS, 1_000_000) >= 60_000 + 240_000);
        for expected in [120_000, 240_000, 480_000, 480_000] {
            p.gave_up("/a");
            assert_eq!(p.wait_ms("/a", SILENCE_MS, 0), expected);
        }
        assert_eq!(p.wait_ms("/b", SILENCE_MS, 0), 60_000, "another request's own");
        p.answered("/a", SILENCE_MS, 200_000.0);
        assert_eq!(p.wait_ms("/a", SILENCE_MS, 0), 480_000, "it answers, but needs the time");
        p.answered("/a", SILENCE_MS, 300.0);
        assert_eq!(p.wait_ms("/a", SILENCE_MS, 0), 60_000);
        for _ in 0..4 {
            p.gave_up("/a");
        }
        assert!(p.wait_ms("/a", SILENCE_MS, usize::MAX) >= 660_000, "and never overflows");
    }
}

/// `GET url`, yielding the raw response bytes. `Ok(None)` for `204 No Content`.
///
/// Used to fetch a canonical Automerge document whole — see the sync engine's
/// provenance handshake.
pub fn get_bytes(url: &str, on_done: impl FnOnce(Result<Option<Vec<u8>>, BinError>) + 'static) {
    let req = ours(Request::get(&full_url(url)));
    fetch_patiently(req, move |res| {
        on_done(match res {
            Err(e) => Err(BinError {
                status: 0,
                message: e.to_string(),
            }),
            Ok(resp) if resp.status == 204 => Ok(None),
            Ok(resp) if resp.status >= 400 => Err(BinError {
                status: resp.status,
                message: resp.text(),
            }),
            Ok(resp) => Ok(Some(resp.body)),
        })
    });
}

/// A canonical document, with the identity the server reports beside it.
///
/// `lineage` says *which document* this is; `epoch` says how many times it has been
/// rebuilt rather than merged into. A client compares them against what it holds to
/// tell a fork (same lineage, higher epoch — the same chapter, rebuilt) from a document
/// that is simply not the same one.
pub struct CanonicalDoc {
    pub bytes: Option<Vec<u8>>,
    pub lineage: Option<String>,
    pub epoch: u64,
}

/// `GET url`, yielding the canonical document together with its identity headers.
pub fn get_canonical(url: &str, on_done: impl FnOnce(Result<CanonicalDoc, BinError>) + 'static) {
    let req = ours(Request::get(&full_url(url)));
    fetch_patiently(req, move |res| {
        on_done(match res {
            Err(e) => Err(BinError {
                status: 0,
                message: e.to_string(),
            }),
            Ok(resp) if resp.status >= 400 => Err(BinError {
                status: resp.status,
                message: resp.text(),
            }),
            Ok(resp) => {
                let header = |name: &str| {
                    resp.headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.clone())
                };
                Ok(CanonicalDoc {
                    bytes: if resp.status == 204 {
                        None
                    } else {
                        Some(resp.body.clone())
                    },
                    lineage: header("x-plotweb-lineage"),
                    epoch: header("x-plotweb-epoch")
                        .and_then(|e| e.parse().ok())
                        .unwrap_or(0),
                })
            }
        })
    });
}

/// `POST url` with a raw byte body, yielding the raw response bytes.
///
/// The sync endpoints speak `application/octet-stream` in both directions
/// (Automerge sync messages), so neither side of this goes through JSON.
pub fn post_bytes(
    url: &str,
    body: Vec<u8>,
    on_done: impl FnOnce(Result<Vec<u8>, BinError>) + 'static,
) {
    let req = ours(Request::post(&full_url(url)))
        .header("Content-Type", "application/octet-stream")
        .body(body);
    fetch_patiently(req, move |res| {
        on_done(match res {
            // A transport error means we could not reach the server at all.
            Err(e) => Err(BinError {
                status: 0,
                message: e.to_string(),
            }),
            Ok(resp) if resp.status >= 400 => Err(BinError {
                status: resp.status,
                message: resp.text(),
            }),
            Ok(resp) => Ok(resp.body),
        })
    });
}

/// `DELETE url`, deserializing the JSON response into `T`.
pub fn delete_req<T: DeserializeOwned + 'static>(url: &str, on_done: impl ApiCallback<T>) {
    let req = ours(Request::delete(&full_url(url))).header("Content-Type", "application/json");
    let asked = Asked { url: url.to_string(), change: true };
    fetch_patiently(req, move |res| on_done(parse::<T>(&asked, res)));
}

/// Save a file our server makes (`GET url`) where the reader keeps downloads: the browser's
/// own download on web, the Downloads folder on desktop. `on_done` gets the path when
/// nothing but the caller will show it (desktop).
pub fn save_file(url: &str, fallback_name: &str, on_done: impl ApiCallback<Option<String>>) {
    #[cfg(target_arch = "wasm32")]
    {
        let (url, fallback) = (url.to_string(), fallback_name.to_string());
        wasm_bindgen_futures::spawn_local(async move {
            on_done(web_files::download_file(&url, &fallback).await.map(|()| None));
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let fallback = fallback_name.to_string();
        fetch(ours(Request::get(&full_url(url))), move |res| {
            let failed = |message: String| ApiError { status: 0, message };
            on_done(match res {
                Err(e) => Err(failed(e.to_string())),
                Ok(resp) if resp.status >= 400 => Err(ApiError {
                    status: resp.status,
                    message: serde_json::from_str::<plotweb_common::ApiError>(&resp.text())
                        .map(|e| e.error)
                        .unwrap_or_else(|_| format!("HTTP {}", resp.status)),
                }),
                Ok(resp) => {
                    let name = resp
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-disposition"))
                        .and_then(|(_, v)| content_disposition_filename(v))
                        .unwrap_or(fallback);
                    crate::platform::native_downloads_dir()
                        .ok_or_else(|| failed("There is no Downloads folder to save to.".into()))
                        .and_then(|dir| {
                            write_new(&dir, &name, &resp.body)
                                .map_err(|e| failed(format!("Could not save to {}: {e}", dir.display())))
                        })
                        .map(|path| Some(path.display().to_string()))
                }
            });
        });
    }
}

/// Write `bytes` as `name` in `dir`, or as "name (1)", "name (2)", … so nothing already
/// there is replaced.
#[cfg(not(target_arch = "wasm32"))]
fn write_new(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    // The name comes from the server: never a path.
    let name = std::path::Path::new(name).file_name().and_then(|n| n.to_str()).unwrap_or("download");
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    let mut n = 0;
    loop {
        let path = dir.join(if n == 0 { name.to_string() } else { format!("{stem} ({n}){ext}") });
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                return match file.write_all(bytes) {
                    Ok(()) => Ok(path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&path);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// The file name in a `Content-Disposition` header.
fn content_disposition_filename(cd: &str) -> Option<String> {
    let start = cd.find("filename=")? + "filename=".len();
    let name = cd[start..].split(';').next()?.trim().trim_matches('"');
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod save_tests {
    use super::*;

    #[test]
    fn a_saved_file_never_replaces_one_nor_leaves_its_folder() {
        let dir = std::env::temp_dir().join(format!("plotweb-save-{}", uuid::Uuid::new_v4()));
        let named = |p: std::path::PathBuf| p.strip_prefix(&dir).unwrap().display().to_string();
        assert_eq!(named(write_new(&dir, "salt.epub", b"one").unwrap()), "salt.epub");
        assert_eq!(named(write_new(&dir, "salt.epub", b"two").unwrap()), "salt (1).epub");
        assert_eq!(std::fs::read(dir.join("salt.epub")).unwrap(), b"one");
        assert_eq!(named(write_new(&dir, "../../salt.epub", b"three").unwrap()), "salt (2).epub");
        std::fs::remove_dir_all(&dir).unwrap();
        let cd = "attachment; filename=\"tidewater.epub\"";
        assert_eq!(content_disposition_filename(cd).as_deref(), Some("tidewater.epub"));
        assert_eq!(content_disposition_filename("attachment"), None);
    }
}

// ── Web-only file transfer ───────────────────────────────────────────────────
// These use web_sys File/Blob/anchor. Native file dialogs / filesystem I/O are a
// later phase; the call sites are web-only UI flows for now.

#[cfg(target_arch = "wasm32")]
mod web_files {
    use super::ApiError;
    use serde::de::DeserializeOwned;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestCredentials, RequestInit, Response};

    /// The same client identity `super::ours` puts on every other request.
    fn identity_headers() -> Option<web_sys::Headers> {
        let headers = web_sys::Headers::new().ok()?;
        headers
            .append(
                plotweb_common::client::CLIENT_HEADER,
                crate::client_id::header_value(),
            )
            .ok()?;
        Some(headers)
    }

    async fn parse_response<T: DeserializeOwned>(resp: Response) -> Result<T, ApiError> {
        let status = resp.status();
        let text = JsFuture::from(resp.text().unwrap())
            .await
            .map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
            })?;
        let text = text.as_string().unwrap_or_default();

        if status >= 400 {
            if let Ok(err) = serde_json::from_str::<plotweb_common::ApiError>(&text) {
                return Err(ApiError { status: 0, message: err.error });
            }
            return Err(ApiError {
                status: 0,
                message: format!("HTTP {}: {}", status, text),
            });
        }

        serde_json::from_str(&text).map_err(|e| ApiError {
            status: 0,
            message: format!(
                "JSON parse error: {} (body: {})",
                e,
                text.get(..200).unwrap_or(&text)
            ),
        })
    }

    /// Trigger a browser download of a binary GET endpoint (session credentials),
    /// saving via a temporary object URL + synthetic `<a download>` click. The
    /// filename comes from `Content-Disposition`, falling back to `fallback_name`.
    pub(super) async fn download_file(url: &str, fallback_name: &str) -> Result<(), ApiError> {
        let init = RequestInit::new();
        init.set_method("GET");
        init.set_credentials(RequestCredentials::SameOrigin);
        if let Some(headers) = identity_headers() {
            init.set_headers(&headers);
        }
        let request = Request::new_with_str_and_init(url, &init).map_err(|e| ApiError {
            status: 0,
            message: format!("{:?}", e),
        })?;

        let window = web_sys::window().unwrap();
        let resp_value = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
            })?;
        let resp: Response = resp_value.dyn_into().map_err(|_| ApiError {
            status: 0,
            message: "response is not a Response".into(),
        })?;

        let status = resp.status();
        if status >= 400 {
            let text = JsFuture::from(resp.text().unwrap())
                .await
                .ok()
                .and_then(|t| t.as_string())
                .unwrap_or_default();
            if let Ok(err) = serde_json::from_str::<plotweb_common::ApiError>(&text) {
                return Err(ApiError { status, message: err.error });
            }
            return Err(ApiError {
                status,
                message: format!("HTTP {}", status),
            });
        }

        let filename = resp
            .headers()
            .get("Content-Disposition")
            .ok()
            .flatten()
            .and_then(|cd| super::content_disposition_filename(&cd))
            .unwrap_or_else(|| fallback_name.to_string());

        let blob_promise = resp.blob().map_err(|e| ApiError {
            status: 0,
            message: format!("{:?}", e),
        })?;
        let blob_value = JsFuture::from(blob_promise).await.map_err(|e| ApiError {
            status: 0,
            message: format!("{:?}", e),
        })?;
        let blob: web_sys::Blob = blob_value.dyn_into().map_err(|_| ApiError {
            status: 0,
            message: "response body is not a Blob".into(),
        })?;

        let object_url =
            web_sys::Url::create_object_url_with_blob(&blob).map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
            })?;

        let document = web_sys::window().unwrap().document().unwrap();
        let anchor: web_sys::HtmlAnchorElement = document
            .create_element("a")
            .map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
            })?
            .dyn_into()
            .map_err(|_| ApiError {
                status: 0,
                message: "failed to create anchor".into(),
            })?;
        anchor.set_href(&object_url);
        anchor.set_download(&filename);
        anchor.click();
        web_sys::Url::revoke_object_url(&object_url).ok();

        Ok(())
    }

    /// Upload an image for a book via multipart form data.
    pub async fn upload_image(
        book_id: &str,
        file: &web_sys::File,
    ) -> Result<plotweb_common::ImageUploadResponse, ApiError> {
        upload_file(&format!("/api/books/{}/images", book_id), file).await
    }

    /// Upload a file via multipart form data. Does NOT set Content-Type (the
    /// browser sets it with the boundary automatically for FormData).
    pub async fn upload_file<T: DeserializeOwned>(
        url: &str,
        file: &web_sys::File,
    ) -> Result<T, ApiError> {
        let form_data = web_sys::FormData::new().map_err(|e| ApiError {
            status: 0,
            message: format!("{:?}", e),
        })?;
        form_data
            .append_with_blob_and_filename("file", file, &file.name())
            .map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
            })?;

        let init = RequestInit::new();
        init.set_method("POST");
        init.set_credentials(RequestCredentials::SameOrigin);
        init.set_body(&form_data);
        // Only our header: Content-Type is left for the browser to set with the
        // multipart boundary.
        if let Some(headers) = identity_headers() {
            init.set_headers(&headers);
        }

        let request = Request::new_with_str_and_init(url, &init).map_err(|e| ApiError {
            status: 0,
            message: format!("{:?}", e),
        })?;

        let window = web_sys::window().unwrap();
        let resp_value = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(|e| {
                log::info!("{url}: {e:?}");
                ApiError { status: 0, message: super::NOT_REACHED.to_string() }
            })?;
        let resp: Response = resp_value.dyn_into().map_err(|_| ApiError {
            status: 0,
            message: "response is not a Response".into(),
        })?;

        parse_response(resp).await
    }
}

#[cfg(target_arch = "wasm32")]
pub use web_files::{upload_file, upload_image};

// Native stubs: file upload needs OS file dialogs (Phase 3, "fonts + images on
// native"). For now they fail cleanly so the call sites compile for desktop.
// (Downloads are [`save_file`].)
#[cfg(not(target_arch = "wasm32"))]
mod native_files {
    use super::ApiError;
    use serde::de::DeserializeOwned;

    pub async fn upload_image(
        _book_id: &str,
        _file: &web_sys::File,
    ) -> Result<plotweb_common::ImageUploadResponse, ApiError> {
        Err(ApiError {
            status: 0,
            message: "image upload is not supported on native yet".into(),
        })
    }

    pub async fn upload_file<T: DeserializeOwned>(
        _url: &str,
        _file: &web_sys::File,
    ) -> Result<T, ApiError> {
        Err(ApiError {
            status: 0,
            message: "file upload is not supported on native yet".into(),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_files::{upload_file, upload_image};
