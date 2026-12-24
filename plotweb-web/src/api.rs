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

use rinch_http::{fetch, HttpError, Request, Response};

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

impl ApiError {
    /// Whether this is the 426 hold ([`HELD_MESSAGE`]).
    pub fn is_held(&self) -> bool {
        self.message == HELD_MESSAGE
    }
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
    req.header(plotweb_common::client::CLIENT_HEADER, crate::client_id::header_value())
}

/// Turn a raw [`rinch_http`] result into the deserialized `T` or an [`ApiError`].
///
/// Runs inside the fetch callback (on the UI thread). A 4xx/5xx response carries
/// its body, so we surface the server's `{ "error": ... }` message when present.
fn parse<T: DeserializeOwned>(url: &str, result: Result<Response, HttpError>) -> Result<T, ApiError> {
    let resp = result.map_err(|e| ApiError {
        status: 0,
        message: e.to_string(),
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
        return Err(ApiError {
            status,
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

/// `GET url`, deserializing the JSON body into `T`.
pub fn get<T: DeserializeOwned + 'static>(url: &str, on_done: impl ApiCallback<T>) {
    let req = ours(Request::get(&full_url(url))).header("Content-Type", "application/json");
    let url = url.to_string();
    fetch(req, move |res| on_done(parse::<T>(&url, res)));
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
    let url = url.to_string();
    fetch(req, move |res| on_done(parse::<T>(&url, res)));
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
    let url = url.to_string();
    fetch(req, move |res| {
        let error_body = res
            .as_ref()
            .ok()
            .filter(|r| r.status >= 400)
            .and_then(|r| serde_json::from_str::<serde_json::Value>(&r.text()).ok());
        on_done(parse::<T>(&url, res), error_body)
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
    let url = url.to_string();
    fetch(req, move |res| on_done(parse::<T>(&url, res)));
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

/// `GET url`, yielding the raw response bytes. `Ok(None)` for `204 No Content`.
///
/// Used to fetch a canonical Automerge document whole — see the sync engine's
/// provenance handshake.
pub fn get_bytes(url: &str, on_done: impl FnOnce(Result<Option<Vec<u8>>, BinError>) + 'static) {
    let req = ours(Request::get(&full_url(url)));
    fetch(req, move |res| {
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
    fetch(req, move |res| {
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
    fetch(req, move |res| {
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
    let url = url.to_string();
    fetch(req, move |res| on_done(parse::<T>(&url, res)));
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
            .map_err(|e| ApiError {
                status: 0,
                message: format!("{:?}", e),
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
