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
//! - no page of an account's own is shown, however the tab gets to its address (Back, a
//!   link, a retry): [`crate::router::guard`] shows the sign-in page, and nothing is
//!   fetched for them;
//! - it is sent again on a timer (2 s, doubling, a minute at most), whenever the tab
//!   wakes (focus, `visibilitychange`, `pageshow`) and when the browser says it is back
//!   online ([`try_now`]), whichever comes first: a server that was restarting, a proxy's
//!   `502` or a VPN coming back fire no `online` event;
//! - after a reconnect it goes before anything else (sync's couriers, a page's retry),
//!   which waits for its answer ([`before_reconnect`]), and the couriers send nothing
//!   while it is owed (`sync::run_courier`);
//! - every session check (startup, a beta link) sends it first and trusts no session
//!   until it has gone through ([`check_session`]): a reload never signs the account
//!   back in.
//!
//! A sign-in or registration in the meantime replaces the browser's session, so it settles
//! the debt ([`settled_by_sign_in`]): sending it then would sign the new account out.
//!
//! **A sign-in waits for a sign-out on the wire** ([`when_clear_to_sign_in`]), in this tab
//! or another. The answer to a sign-out that ended the old session removes the browser's
//! session cookie, and a browser has one cookie jar: an answer that arrives after the
//! sign-in would remove the *new* session's cookie and sign that account out. So a sign-in
//! waits for this tab's sign-out on its way, and for another tab's (each tab marks the one
//! it has on the wire under its own `localStorage` key, `SENDING_KEY`), sends one still
//! owed first, and while it is on its way no tab sends one (`SIGNING_IN_KEY`). A mark older
//! than [`MARK_FRESH_MS`] is taken as left by a tab that went away. The server drops the
//! removal from any other answer to a request made under an old session
//! (`auth::keep_session_cookie`).
//!
//! On the desktop app the session cookie lives in the app's own (in-memory) cookie jar, and
//! for a remembered sign-in in a file (`crate::kept_session`), which is removed as the
//! sign-out is asked for. So a sign-out the server did not hear empties the jar instead: the
//! session is left on the server with nobody holding it.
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

/// The `localStorage` keys (`{prefix}{tab}`, the time as value) a tab marks while a
/// sign-out of its is on the wire: one per tab, so one tab's answer never unmarks another's.
#[cfg(target_arch = "wasm32")]
const SENDING_KEY: &str = "plotweb_logout_sending/";
/// The same while a sign-in or registration of a tab's is on the wire.
#[cfg(target_arch = "wasm32")]
const SIGNING_IN_KEY: &str = "plotweb_signing_in/";
/// How long another tab's mark is believed: a request it has had on the wire longer than
/// this is taken as lost (the tab went away, or the request hangs).
const MARK_FRESH_MS: f64 = 15_000.0;
/// How often a sign-in waiting for another tab's sign-out looks again.
const WAIT_STEP_MS: u32 = 200;

thread_local! {
    /// A sign-in or registration of this tab's is on the wire.
    static SIGNING_IN: Cell<bool> = const { Cell::new(false) };
    /// This tab's own name in the marks.
    #[cfg(target_arch = "wasm32")]
    static TAB: String = format!("{:016x}", (js_sys::Math::random() * 2f64.powi(53)) as u64);
    /// Off the web (and in tests): whether a sign-out is owed.
    static PENDING: Cell<bool> = const { Cell::new(false) };
    /// A sign-out is on its way to the server: another is not sent beside it.
    static SENDING: Cell<bool> = const { Cell::new(false) };
    /// Everyone waiting for the answer to the sign-out on its way (a second click, a
    /// session check, coming back online): one request, every one of them answered by it.
    static WAITERS: RefCell<Vec<Box<dyn FnOnce(bool)>>> = const { RefCell::new(Vec::new()) };
    /// The timer that sends an owed sign-out again, and how many times it has.
    static RETRY: RefCell<Option<rinch_core::TimeoutHandle>> = const { RefCell::new(None) };
    static TRIES: Cell<u32> = const { Cell::new(0) };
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

/// Which tab-shared mark.
#[derive(Clone, Copy)]
enum Mark {
    Sending,
    SigningIn,
}

#[cfg(target_arch = "wasm32")]
fn prefix(mark: Mark) -> &'static str {
    match mark {
        Mark::Sending => SENDING_KEY,
        Mark::SigningIn => SIGNING_IN_KEY,
    }
}

/// Mark (or unmark) for every tab that this tab has a request of `mark`'s kind on the wire.
fn set_mark(mark: Mark, on: bool) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let key = TAB.with(|tab| format!("{}{tab}", prefix(mark)));
        let _ = if on { storage.set_item(&key, &js_sys::Date::now().to_string()) } else { storage.remove_item(&key) };
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (mark, on);
}

/// Whether a mark made at `marked_at` is still believed at `now` (milliseconds): made in
/// the last [`MARK_FRESH_MS`]. One dated after `now` (the clock was set back since) is not:
/// it would hold every sign-in until the clock caught up.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn mark_is_fresh(marked_at: f64, now: f64) -> bool {
    marked_at <= now && now - marked_at < MARK_FRESH_MS
}

/// Whether some tab (this one included) has marked a request of `mark`'s kind on the wire,
/// and believed ([`mark_is_fresh`]). Marks no longer believed are removed as they are read,
/// so the ones tabs leave behind (closed mid-request, a clock set back) do not pile up. Off
/// the web there is one window: never.
fn marked(mark: Mark) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) else {
            return false;
        };
        let now = js_sys::Date::now();
        let len = storage.length().unwrap_or(0);
        let keys: Vec<String> = (0..len)
            .filter_map(|i| storage.key(i).ok().flatten())
            .filter(|key| key.starts_with(prefix(mark)))
            .collect();
        let mut any = false;
        for key in keys {
            let fresh = storage
                .get_item(&key)
                .ok()
                .flatten()
                .and_then(|t| t.parse::<f64>().ok())
                .is_some_and(|t| mark_is_fresh(t, now));
            if fresh {
                any = true;
            } else {
                let _ = storage.remove_item(&key);
            }
        }
        any
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mark;
        false
    }
}

/// A sign-in is on the wire, in this tab or another: no sign-out may be sent now (its
/// answer could arrive after the sign-in's and remove the new session's cookie).
fn signing_in() -> bool {
    SIGNING_IN.with(Cell::get) || marked(Mark::SigningIn)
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
    set_mark(Mark::Sending, true);
    api::post::<_, serde_json::Value>("/api/auth/logout", &serde_json::json!({}), move |result| {
        SENDING.with(|s| s.set(false));
        set_mark(Mark::Sending, false);
        let ended = session_ended(&result);
        if ended {
            api::let_session_go();
            set_pending(false);
            cancel_retry();
            TRIES.with(|t| t.set(0));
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
    // Nor does this device open the account again by itself (`session`).
    crate::session::signing_out();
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
        // The app itself holds the session: once it lets go, nobody does.
        api::let_session_go();
        set_pending(false);
    }
    rinch_core::untracked(|| store.logout_unconfirmed.set(true));
    schedule_retry(store);
}

/// How long to wait before sending an owed sign-out again, after `tries` attempts: 2 s,
/// doubling, a minute at most.
fn delay_ms(tries: u32) -> u32 {
    2_000u32.saturating_mul(1 << tries.min(5)).min(60_000)
}

/// Send the owed sign-out again after the next delay, and so on until it is heard (or a
/// sign-in settles it).
fn schedule_retry(store: AppStore) {
    cancel_retry();
    if !pending() {
        return;
    }
    let tries = TRIES.with(|t| t.replace(t.get().saturating_add(1)));
    // Unowned: started from request callbacks; cancelled once nothing is owed.
    let timer = rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(delay_ms(tries), move || {
            RETRY.with(|r| r.borrow_mut().take());
            try_now(store);
        })
    });
    RETRY.with(|r| *r.borrow_mut() = Some(timer));
}

fn cancel_retry() {
    if let Some(timer) = RETRY.with(|r| r.borrow_mut().take()) {
        rinch_core::clear_timeout(timer);
    }
}

/// Send an owed sign-out now (the timer, the tab waking, the browser back online); if it
/// is still not heard, again after the next delay.
pub(crate) fn try_now(store: AppStore) {
    if !pending() {
        return;
    }
    if signing_in() {
        // A sign-in on its way settles it, or fails and the timer tries again.
        schedule_retry(store);
        return;
    }
    send(store, move |ended| {
        if ended {
            log::info!("sign-out: the server has ended the session");
        } else if pending() {
            schedule_retry(store);
        }
    });
}

/// The browser is back online: `then` (sync's couriers, a page's retry) runs once an owed
/// sign-out has been heard, never beside it; while it still is not, `then` does not run
/// (nobody is signed in to run it for: the next sign-in starts the couriers again).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn before_reconnect(store: AppStore, then: impl FnOnce() + 'static) {
    if !pending() {
        then();
        return;
    }
    if signing_in() {
        schedule_retry(store);
        return;
    }
    send(store, move |ended| {
        if ended {
            log::info!("sign-out: the server has ended the session");
            then();
        } else if pending() {
            schedule_retry(store);
        }
    });
}

/// Send an owed sign-out whenever the tab wakes (web), and keep trying one left from the
/// last time the browser was open.
pub(crate) fn install(store: AppStore) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use wasm_bindgen::prelude::Closure;
        let Some(window) = crate::platform::window() else { return };
        let wake = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            try_now(store);
        });
        for event in ["focus", "pageshow"] {
            let _ = window.add_event_listener_with_callback(event, wake.as_ref().unchecked_ref());
        }
        if let Some(document) = window.document() {
            let _ = document.add_event_listener_with_callback("visibilitychange", wake.as_ref().unchecked_ref());
        }
        wake.forget();
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = store;
}

/// Ask the server who is signed in (`GET /api/auth/me`), every session check's way: an
/// owed sign-out is sent first, and while it cannot be, nobody is (no session is trusted
/// until the server has ended the one that was signed out of).
pub(crate) fn check_session(store: AppStore, on_done: impl api::ApiCallback<plotweb_common::User>) {
    if pending() && signing_in() {
        // Another tab is signing in: its sign-in settles what is owed. Ask once it has.
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(WAIT_STEP_MS, move || check_session(store, on_done))
        });
        return;
    }
    if !pending() {
        api::get_patiently::<plotweb_common::User>("/api/auth/me", on_done);
        return;
    }
    send(store, move |ended| {
        if ended {
            api::get_patiently::<plotweb_common::User>("/api/auth/me", on_done);
        } else {
            unheard(store);
            on_done(Err(ApiError { status: 0, message: "signed out on this device".into() }));
        }
    });
}

/// Run `post`, the sign-in or registration request, once no sign-out is on the wire: this
/// tab's on its way is waited for, another tab's (its mark) too, and one still owed is
/// sent first (whatever its answer, the sign-in follows). `waiting` is told, once, if the
/// sign-in has to wait (the page says so). No wait is longer than [`MARK_FRESH_MS`]: a
/// sign-out of this tab's that is still unanswered by then is taken as lost, as another
/// tab's is. Until [`sign_in_answered`], no tab sends a sign-out. See the module's notes.
pub(crate) fn when_clear_to_sign_in(
    store: AppStore,
    waiting: impl FnOnce() + 'static,
    post: impl FnOnce() + 'static,
) {
    clear_then(
        store,
        SignIn { post: Box::new(post), waiting: Some(Box::new(waiting)), tried: false, gave_up_own: false },
    );
}

/// A sign-in waiting to be sent ([`when_clear_to_sign_in`]).
struct SignIn {
    post: Box<dyn FnOnce()>,
    /// Told the first time it waits.
    waiting: Option<Box<dyn FnOnce()>>,
    /// An owed sign-out has been sent for it.
    tried: bool,
    /// This tab's sign-out on its way went unanswered too long: no longer waited for.
    gave_up_own: bool,
}

impl SignIn {
    fn waits(&mut self) {
        if let Some(waiting) = self.waiting.take() {
            waiting();
        }
    }
}

fn clear_then(store: AppStore, mut sign_in: SignIn) {
    if pending() && !sign_in.tried {
        // Sent first; a sign-out already on its way answers for it.
        sign_in.tried = true;
        send(store, |_| {});
    }
    if SENDING.with(Cell::get) && !sign_in.gave_up_own {
        sign_in.waits();
        // Whichever comes first: its answer, or the limit.
        let slot = std::rc::Rc::new(RefCell::new(Some(sign_in)));
        let answered = slot.clone();
        WAITERS.with(|w| {
            w.borrow_mut().push(Box::new(move |_| {
                let taken = answered.borrow_mut().take();
                if let Some(sign_in) = taken {
                    clear_then(store, sign_in);
                }
            }))
        });
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(MARK_FRESH_MS as u32, move || {
                let taken = slot.borrow_mut().take();
                if let Some(mut sign_in) = taken {
                    log::warn!("sign-in: the last sign-out is still unanswered; signing in anyway");
                    sign_in.gave_up_own = true;
                    clear_then(store, sign_in);
                }
            })
        });
        return;
    }
    if marked(Mark::Sending) && !(SENDING.with(Cell::get) && sign_in.gave_up_own) {
        sign_in.waits();
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(WAIT_STEP_MS, move || clear_then(store, sign_in))
        });
        return;
    }
    cancel_retry();
    SIGNING_IN.with(|s| s.set(true));
    set_mark(Mark::SigningIn, true);
    (sign_in.post)();
}

/// The sign-in or registration has been answered, whatever the answer.
pub(crate) fn sign_in_answered(store: AppStore) {
    SIGNING_IN.with(|s| s.set(false));
    set_mark(Mark::SigningIn, false);
    // The sign-in stopped the retries of a sign-out still owed. If it failed, they go on
    // (a successful one settles the debt right after this: `settled_by_sign_in`).
    if pending() {
        schedule_retry(store);
    }
}

/// A sign-in or registration replaced the browser's session: nothing is owed any more.
pub(crate) fn settled_by_sign_in(store: AppStore) {
    set_pending(false);
    cancel_retry();
    TRIES.with(|t| t.set(0));
    rinch_core::untracked(|| store.logout_unconfirmed.set(false));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(status: u16) -> Result<(), ApiError> {
        Err(ApiError { status, message: String::new() })
    }

    #[test]
    fn an_owed_sign_out_is_sent_again_ever_more_slowly() {
        assert_eq!(delay_ms(0), 2_000);
        assert_eq!(delay_ms(1), 4_000);
        assert_eq!(delay_ms(4), 32_000);
        assert_eq!(delay_ms(5), 60_000);
        assert_eq!(delay_ms(40), 60_000);
    }

    #[test]
    fn a_mark_is_believed_for_a_while_and_never_from_the_future() {
        let now = 1_000_000.0;
        assert!(mark_is_fresh(now, now));
        assert!(mark_is_fresh(now - 14_999.0, now));
        assert!(!mark_is_fresh(now - 15_000.0, now), "too old: the tab went away");
        assert!(!mark_is_fresh(now + 1.0, now), "dated ahead: the clock was set back");
        assert!(!mark_is_fresh(now + 3_600_000.0, now));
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
