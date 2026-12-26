//! Feedback live-update WebSocket client.
//!
//! The live-push transport is **web-only** for now: it uses `web_sys::WebSocket`
//! and `window.location`. On native the public functions are no-op stubs so the
//! frontend still compiles for desktop — live feedback push on native needs a
//! cross-platform WebSocket (tracked as an upstream `rinch-ws` card). Beta
//! readers / feedback are online-only anyway, so this is not on the offline path.

use plotweb_common::{BetaFeedback, BetaFeedbackReply};
use serde::{Deserialize, Serialize};

/// A message pushed over the feedback WebSocket. Cross-platform (plain serde);
/// only the transport is web-only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WsMessage {
    NewFeedback(BetaFeedback),
    NewReply {
        feedback_id: String,
        reply: BetaFeedbackReply,
    },
    FeedbackResolved {
        feedback_id: String,
        resolved: bool,
    },
    FeedbackDeleted {
        feedback_id: String,
    },
    /// The author's agent wrote in a note; `by` names it. The author's socket only.
    NoteWrittenByAgent {
        note_id: String,
        title: String,
        by: String,
    },
}

/// Who a feedback socket is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketFor {
    /// The signed-in author (`/api/books/{id}/feedback/ws`): it hears that account's
    /// book, so it is closed when the account changes ([`close_account_sockets`]).
    Account,
    /// A beta link (`/api/beta/{token}/feedback/ws`): the link's, whoever is signed in.
    Link,
}

/// What [`connect_feedback_ws`] opened: [`FeedbackSocket::close`] closes it for good (a
/// closed socket is not reconnected, and hears nothing more). Every page that opens one
/// closes it when it is left, so sockets do not pile up one per page opened.
#[derive(Clone)]
pub struct FeedbackSocket {
    #[cfg(target_arch = "wasm32")]
    inner: std::rc::Rc<web::Inner>,
}

impl FeedbackSocket {
    /// Close the socket and stop reconnecting it. Closing twice does nothing.
    pub fn close(&self) {
        #[cfg(target_arch = "wasm32")]
        self.inner.close();
    }

    /// Whether [`close`](Self::close) has been called (or the account it was for changed).
    pub fn is_closed(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.closed.get()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            true
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{close_account_sockets, connect_feedback_ws, ws_url};

#[cfg(not(target_arch = "wasm32"))]
pub use native_stub::{close_account_sockets, connect_feedback_ws, ws_url};

// ── Native stub ──────────────────────────────────────────────────────────────
// Live feedback push isn't wired on native yet (needs an upstream cross-platform
// WebSocket). These no-ops keep the call sites compiling for desktop.
#[cfg(not(target_arch = "wasm32"))]
mod native_stub {
    use super::{FeedbackSocket, SocketFor, WsMessage};

    /// No-op on native: live feedback push isn't available yet.
    pub fn connect_feedback_ws(
        _url: &str,
        _for: SocketFor,
        _on_message: impl Fn(WsMessage) + 'static,
    ) -> FeedbackSocket {
        FeedbackSocket {}
    }

    /// No-op on native: no socket is ever open.
    pub fn close_account_sockets() {}

    /// On native there is no page location; return the path unchanged (the URL is
    /// only consumed by the no-op `connect_feedback_ws`).
    pub fn ws_url(path: &str) -> String {
        path.to_string()
    }
}

// ── Web implementation ───────────────────────────────────────────────────────
#[cfg(target_arch = "wasm32")]
mod web {
    use super::{FeedbackSocket, SocketFor, WsMessage};
    use std::cell::{Cell, RefCell};
    use std::rc::{Rc, Weak};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen::JsCast;

    /// Holds the live WebSocket plus its event closures so they stay alive without
    /// `.forget()` (which leaked a fresh set of closures on every reconnect). When
    /// a new connection is established, the previous `WsConn` is dropped, releasing
    /// the old closures and socket.
    struct WsConn {
        ws: web_sys::WebSocket,
        _on_msg: Closure<dyn FnMut(web_sys::MessageEvent)>,
        _on_open: Closure<dyn FnMut(web_sys::Event)>,
        _on_close: Closure<dyn FnMut(web_sys::CloseEvent)>,
        _on_err: Closure<dyn FnMut(web_sys::Event)>,
    }

    impl WsConn {
        /// Close the socket with its handlers taken off first, so nothing it still
        /// fires reaches a closure about to be dropped, or reconnects.
        fn shut(self) {
            self.ws.set_onmessage(None);
            self.ws.set_onopen(None);
            self.ws.set_onclose(None);
            self.ws.set_onerror(None);
            let _ = self.ws.close();
        }
    }

    /// One feedback socket, across its reconnects.
    pub(crate) struct Inner {
        /// Closed for good: never reconnected, and messages are no longer delivered.
        pub(crate) closed: Cell<bool>,
        /// Owns the current connection's closures. Replacing its contents on reconnect
        /// drops the previous closure set instead of leaking it.
        slot: RefCell<Option<WsConn>>,
    }

    impl Inner {
        pub(crate) fn close(&self) {
            if self.closed.replace(true) {
                return;
            }
            if let Some(conn) = self.slot.borrow_mut().take() {
                conn.shut();
            }
        }
    }

    /// The last handle gone (its page dropped it): the socket goes with it, rather than
    /// staying open with its handlers' closures dropped.
    impl Drop for Inner {
        fn drop(&mut self) {
            if let Some(conn) = self.slot.get_mut().take() {
                conn.shut();
            }
        }
    }

    thread_local! {
        /// The open sockets that belong to the signed-in account ([`SocketFor::Account`]).
        static ACCOUNT_SOCKETS: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
    }

    /// Close every socket opened for the signed-in account: it signed out, or another
    /// account signed in (`account::forget`). A socket opened under one account must not
    /// go on hearing that account's books under the next.
    pub fn close_account_sockets() {
        let open = ACCOUNT_SOCKETS.with(|s| std::mem::take(&mut *s.borrow_mut()));
        for inner in open.iter().filter_map(Weak::upgrade) {
            inner.close();
        }
    }

    /// Connect to a feedback WebSocket and call `on_message` for each incoming
    /// message. Automatically reconnects with exponential backoff on disconnection,
    /// until the returned socket is closed.
    pub fn connect_feedback_ws(
        url: &str,
        socket_for: SocketFor,
        on_message: impl Fn(WsMessage) + 'static,
    ) -> FeedbackSocket {
        let url = url.to_string();
        let on_message = Rc::new(on_message);
        // Shared current-backoff cell: reset to the initial delay on every
        // successful open, and grown (exponential, capped) on each close.
        let backoff = Rc::new(Cell::new(1000));
        let inner = Rc::new(Inner { closed: Cell::new(false), slot: RefCell::new(None) });
        if socket_for == SocketFor::Account {
            ACCOUNT_SOCKETS.with(|s| {
                let mut s = s.borrow_mut();
                s.retain(|w| w.upgrade().is_some_and(|i| !i.closed.get()));
                s.push(Rc::downgrade(&inner));
            });
        }
        do_connect(url, on_message, backoff, Rc::downgrade(&inner));
        FeedbackSocket { inner }
    }

    fn do_connect(
        url: String,
        on_message: Rc<dyn Fn(WsMessage)>,
        backoff: Rc<Cell<i32>>,
        socket: Weak<Inner>,
    ) {
        // Closed (or its page gone) while a reconnect was waiting: stays closed.
        let Some(inner) = socket.upgrade().filter(|i| !i.closed.get()) else { return };
        let ws = match web_sys::WebSocket::new(&url) {
            Ok(ws) => ws,
            Err(e) => {
                log::warn!("WebSocket connect failed: {:?}", e);
                return;
            }
        };
        ws.set_binary_type(web_sys::BinaryType::Arraybuffer);

        // onmessage
        let on_msg_cb = on_message.clone();
        let socket_for_msg = socket.clone();
        let on_msg = Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
            if socket_for_msg.upgrade().is_none_or(|i| i.closed.get()) {
                return;
            }
            if let Some(text) = event.data().as_string() {
                if let Ok(msg) = serde_json::from_str::<WsMessage>(&text) {
                    on_msg_cb(msg);
                }
            }
        }) as Box<dyn FnMut(_)>);
        ws.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));

        // onopen — reset backoff to the initial delay so a brief blip doesn't
        // leave us stuck at the maximum reconnect interval.
        let backoff_for_open = backoff.clone();
        let on_open = Closure::wrap(Box::new(move |_: web_sys::Event| {
            log::info!("WebSocket connected");
            backoff_for_open.set(1000);
        }) as Box<dyn FnMut(_)>);
        ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));

        // onclose — reconnect with exponential backoff
        let url_for_close = url.clone();
        let on_message_for_close = on_message.clone();
        let backoff_for_close = backoff.clone();
        let socket_for_close = socket.clone();
        let on_close = Closure::wrap(Box::new(move |_: web_sys::CloseEvent| {
            if socket_for_close.upgrade().is_none_or(|i| i.closed.get()) {
                return;
            }
            // Current delay drives this reconnect; the next one doubles (capped).
            let cur = backoff_for_close.get();
            backoff_for_close.set((cur * 2).min(30_000));
            log::info!("WebSocket closed, reconnecting in {}ms", cur);
            let url2 = url_for_close.clone();
            let cb2 = on_message_for_close.clone();
            let backoff2 = backoff_for_close.clone();
            let socket2 = socket_for_close.clone();
            let closure = Closure::once(move || {
                do_connect(url2, cb2, backoff2, socket2);
            });
            web_sys::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    closure.as_ref().unchecked_ref(),
                    cur,
                )
                .ok();
            closure.forget();
        }) as Box<dyn FnMut(_)>);
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));

        // onerror
        let on_err = Closure::wrap(Box::new(move |_: web_sys::Event| {
            log::warn!("WebSocket error");
        }) as Box<dyn FnMut(_)>);
        ws.set_onerror(Some(on_err.as_ref().unchecked_ref()));

        // Take ownership of this connection's closures, dropping the previous set
        // (and its socket) instead of leaking them via forget().
        *inner.slot.borrow_mut() = Some(WsConn {
            ws,
            _on_msg: on_msg,
            _on_open: on_open,
            _on_close: on_close,
            _on_err: on_err,
        });
    }

    /// Build the WebSocket URL from the current page location.
    /// In dev mode (Trunk on :8080), connects directly to the API server on :3000
    /// since Trunk's HTTP proxy doesn't support WebSocket upgrades.
    pub fn ws_url(path: &str) -> String {
        let window = web_sys::window().unwrap();
        let location = window.location();
        let protocol = location.protocol().unwrap_or_default();
        let hostname = location.hostname().unwrap_or_default();
        let port = location.port().unwrap_or_default();
        let ws_proto = if protocol == "https:" { "wss:" } else { "ws:" };

        // If running on Trunk dev server (port 8080), route WS to API server (3000)
        let ws_port = if port == "8080" { "3000".to_string() } else { port };

        if ws_port.is_empty() {
            format!("{}//{}{}", ws_proto, hostname, path)
        } else {
            format!("{}//{}:{}{}", ws_proto, hostname, ws_port, path)
        }
    }
}
