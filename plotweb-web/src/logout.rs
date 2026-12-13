//! Signing out, even when the server cannot be reached.
//!
//! A sign-out has two halves: this tab lets go of the account ([`crate::account::set_user`]
//! with `None`), and the server ends the session the browser's cookie names. Only the
//! server can do the second: the session cookie is `HttpOnly`, so a page cannot remove it.
//! A sign-out made offline used to do only the first half, so the next reload's session
//! check found the account still signed in and opened it again: on a shared computer the
//! next person got the last one's projects.
//!
//! So the sign-out is recorded as **owed** before it is sent (`localStorage[PENDING_KEY]`,
//! shared by every tab of the browser), and stays owed until the server answers it. While
//! it is owed:
//!
//! - the tab is signed out anyway (the author asked to leave), and the sign-in page says
//!   that the server could not be reached and the session there is still open
//!   ([`AppStore::logout_unconfirmed`]);
//! - it is sent again as soon as the browser is back online ([`back_online`]);
//! - every session check (startup, a beta link) sends it first and trusts no session
//!   until it has gone through ([`check_session`]): a reload never signs the account
//!   back in.
//!
//! A sign-in or registration in the meantime replaces the browser's session, so it settles
//! the debt ([`settled_by_sign_in`]): sending it then would sign the new account out.
//!
//! On the desktop app the session cookie lives in the app's own (in-memory) cookie jar, so
//! a sign-out the server did not hear empties the jar instead: the session is left on the
//! server with nobody holding it.
//!
//! Nothing stored on the device is touched either way: unsent work stays stored and
//! marked, and goes to its book once its owner signs in again.

use std::cell::{Cell, RefCell};

use crate::api::{self, ApiError};
use crate::router;
use crate::store::{AppStore, Route};

/// The `localStorage` key a sign-out the server has not answered yet is recorded under.
#[cfg(target_arch = "wasm32")]
const PENDING_KEY: &str = "plotweb_logout_pending";

thread_local! {
    /// Off the web (and in tests): whether a sign-out is owed.
    static PENDING: Cell<bool> = const { Cell::new(false) };
    /// A sign-out is on its way to the server: another is not sent beside it.
    static SENDING: Cell<bool> = const { Cell::new(false) };
    /// Everyone waiting for the answer to the sign-out on its way (a second click, a
    /// session check, coming back online): one request, every one of them answered by it.
    static WAITERS: RefCell<Vec<Box<dyn FnOnce(bool)>>> = const { RefCell::new(Vec::new()) };
}

/// Whether the server's answer to `POST /api/auth/logout` means the session there is over:
/// it answered `2xx` (the server always does once it ends a session, or finds none), or
/// `401` (no session to end). No answer, or any other error, means it may still be open.
pub(crate) fn session_ended<T>(result: &Result<T, ApiError>) -> bool {
    match result {
        Ok(_) => true,
        Err(e) => e.status == 401,
    }
}

/// Whether a sign-out is owed to the server.
pub(crate) fn pending() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(PENDING_KEY).ok().flatten())
            .is_some()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        PENDING.with(Cell::get)
    }
}

fn set_pending(owed: bool) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = if owed { storage.set_item(PENDING_KEY, "1") } else { storage.remove_item(PENDING_KEY) };
    }
    PENDING.with(|p| p.set(owed));
}

/// Send the owed sign-out; `on_done` hears whether the server's session is over now. A
/// sign-out already on its way answers this one too: never two beside each other, so a
/// second click cannot be answered differently from the first.
fn send(store: AppStore, on_done: impl FnOnce(bool) + 'static) {
    WAITERS.with(|w| w.borrow_mut().push(Box::new(on_done)));
    if SENDING.with(|s| s.replace(true)) {
        return;
    }
    api::post::<_, serde_json::Value>("/api/auth/logout", &serde_json::json!({}), move |result| {
        SENDING.with(|s| s.set(false));
        let ended = session_ended(&result);
        if ended {
            set_pending(false);
            // Whatever said the session was still open is no longer true.
            rinch_core::untracked(|| store.logout_unconfirmed.set(false));
        } else if let Err(e) = &result {
            log::warn!("sign-out: the server could not be reached ({}); the session there is still open", e.message);
        }
        for waiter in WAITERS.with(|w| std::mem::take(&mut *w.borrow_mut())) {
            waiter(ended);
        }
    });
}

/// The author signs out (the dashboard's and the project page's sign-out button). The tab
/// lets go of the account whatever the server answers; if it did not answer, the sign-in
/// page says so and the sign-out is sent again until it is heard.
pub(crate) fn sign_out(store: AppStore) {
    // Owed from before it is sent: a reload while it is on its way still ends it.
    set_pending(true);
    // A sign-out already on its way (a second click, sent again on coming back online)
    // answers this one too.
    send(store, move |ended| {
        if !ended {
            unheard(store);
        }
        // Off the page first (its cleanups write what is still waiting), then the
        // account's state goes.
        router::navigate(Route::Login);
        crate::account::set_user(store, None);
    });
}

/// The server did not hear the sign-out.
fn unheard(store: AppStore) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The app's own cookie jar holds the session: emptied, nobody holds it.
        rinch_http::clear_cookies();
        set_pending(false);
    }
    rinch_core::untracked(|| store.logout_unconfirmed.set(true));
}

/// The browser is back online: send an owed sign-out (web: the `online` event).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn back_online(store: AppStore) {
    if !pending() {
        return;
    }
    send(store, move |ended| {
        if ended {
            log::info!("sign-out: the server has ended the session");
        }
    });
}

/// Ask the server who is signed in (`GET /api/auth/me`), every session check's way: an
/// owed sign-out is sent first, and while it cannot be, nobody is (no session is trusted
/// until the server has ended the one that was signed out of).
pub(crate) fn check_session(store: AppStore, on_done: impl api::ApiCallback<plotweb_common::User>) {
    if !pending() {
        api::get::<plotweb_common::User>("/api/auth/me", on_done);
        return;
    }
    send(store, move |ended| {
        if ended {
            api::get::<plotweb_common::User>("/api/auth/me", on_done);
        } else {
            unheard(store);
            on_done(Err(ApiError { status: 0, message: "signed out on this device".into() }));
        }
    });
}

/// A sign-in or registration replaced the browser's session: nothing is owed any more.
pub(crate) fn settled_by_sign_in(store: AppStore) {
    set_pending(false);
    rinch_core::untracked(|| store.logout_unconfirmed.set(false));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(status: u16) -> Result<(), ApiError> {
        Err(ApiError { status, message: String::new() })
    }

    #[test]
    fn only_the_servers_answer_ends_the_session() {
        assert!(session_ended(&Ok(())), "the server ended it");
        assert!(session_ended(&err(401)), "there was none");
        assert!(!session_ended(&err(0)), "no answer: offline");
        assert!(!session_ended(&err(502)), "a proxy answered, not the server");
        assert!(!session_ended(&err(500)), "the server could not end it");
    }
}
