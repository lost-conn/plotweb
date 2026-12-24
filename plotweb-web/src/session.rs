//! Who is signed in, when the server cannot be asked.
//!
//! The work is on this device, so a start without the server opens it: as the account this
//! device last knew to be signed in, and only when the server gave no answer. An answer
//! always decides.
//!
//! ```text
//!              no answer, an account kept here
//!  Checking ─────────────────────────────────────▶ Offline ──┐ no answer: asked again
//!     │  │                                          │ │ │ ◀──┘ (2 s, doubling to a minute;
//!     │  └─ 401/403, or nothing kept ▶ SignedOut    │ │ │       the browser back online, the
//!     │                                 ▲   │       │ │ │       tab waking)
//!     └─ signed in ▶ Confirmed ─────────┤   │       │ │ └─ 401/403 ▶ Ended (signed out there:
//!                     ▲  ▲   sign-out   │   │       │ │     the open work stays, a banner says so)
//!                     │  └── sign-in ───┼───┘       │ └─ another account ▶ Confirmed as that one
//!                     └─────────────────┼───────────┘ the same account ▶ Confirmed, sync goes on
//! ```
//!
//! A sign-out leaves every state for `SignedOut`, answered or not. That it is still **owed**
//! to the server is `crate::logout`'s to know, and outranks everything here: while one is
//! owed nothing opens, and no answer is believed.
//!
//! - **What is kept** is the account's [`User`] and nothing secret. It is kept past the
//!   browser (or the app) only for a sign-in with "Remember me", whose session outlives it
//!   too. On web any other sign-in's is kept for the tab (`sessionStorage`), so a reload
//!   opens and a browser started again does not: the page cannot see the session cookie, so
//!   where it cannot tell it asks for a sign-in. On the desktop the others are not kept, and
//!   a remembered one's session cookie is kept with it (`crate::kept_session`), so that the
//!   next launch is signed in.
//! - **It is forgotten** by a sign-out as it is asked for, before the server hears of it, and
//!   by a `401`/`403`. On web it also counts for nothing unless the browser's shared record
//!   (`crate::account`) names the same account, so no tab opens an account another signed
//!   out of.
//! - **Until the server has confirmed the account nothing is sent for it** ([`unconfirmed`]):
//!   sync's requests are answered here as if offline, so what is typed is counted unsent and
//!   said to be on this device, and goes once the account is confirmed ([`confirm`]).
//! - Every question has a number, and only the last one's answer counts. An answer to a
//!   question asked before another tab changed the account says nothing of the account now.

use std::cell::{Cell, RefCell};

use plotweb_common::User;

use crate::api::ApiError;
use crate::store::{AppStore, Route};

/// Where the session stands (see the module's notes).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    SignedOut,
    /// The app is starting, and the server has been asked.
    Checking,
    /// The server said so.
    Confirmed,
    /// Opened from this device: the server has not answered yet.
    Offline,
    /// It answered, after that, that nobody is signed in.
    Ended,
}

/// What the server's answer to "who is signed in" says.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Answer {
    Account(String),
    /// Nobody: `401`, `403`.
    Refused,
    /// None, or one that may be different the next time (a proxy's `502`, a sign-in page of
    /// somebody's wifi).
    NoAnswer,
    /// Some other refusal: it says neither who is signed in nor that nobody is.
    Other,
}

fn answer_of(result: &Result<User, ApiError>) -> Answer {
    match result {
        Ok(user) => Answer::Account(user.id.clone()),
        Err(e) if matches!(e.status, 401 | 403) => Answer::Refused,
        Err(e) if crate::open_page::may_pass(e.status) => Answer::NoAnswer,
        Err(_) => Answer::Other,
    }
}

/// What an answer is weighed against.
#[derive(Clone, Copy, Default)]
struct Here<'a> {
    /// The account this tab holds.
    held: Option<&'a str>,
    /// An account is kept here that may be opened without the server.
    openable: bool,
    /// A sign-out is owed to the server.
    owed: bool,
    /// The browser's account changed since the question was asked.
    moved: bool,
}

/// What to do about an answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Next {
    /// Open (or go on) as the account the server named.
    Confirm,
    /// As [`Next::Confirm`], for another account than the one opened offline.
    Switch,
    OpenOffline,
    /// The sign-in page; `forget`: the server said that nobody is signed in.
    SignIn { forget: bool },
    /// The answer is about an account the browser has left: ask again.
    AskAgain,
    /// Go on offline, and ask again later.
    Wait,
    /// Signed out there while working offline.
    End,
    Nothing,
}

fn next(phase: Phase, answer: &Answer, here: Here) -> Next {
    match phase {
        Phase::Checking => match answer {
            Answer::Account(_) | Answer::Refused if here.owed || here.moved => Next::AskAgain,
            Answer::Account(_) => Next::Confirm,
            Answer::Refused => Next::SignIn { forget: true },
            Answer::NoAnswer if here.openable && !here.owed => Next::OpenOffline,
            Answer::NoAnswer | Answer::Other => Next::SignIn { forget: false },
        },
        // The sign-out, or the other tab's account, is on its way here by itself.
        Phase::Offline if here.owed || here.moved => Next::Wait,
        Phase::Offline => match answer {
            Answer::Account(id) if here.held == Some(id.as_str()) => Next::Confirm,
            Answer::Account(_) => Next::Switch,
            Answer::Refused => Next::End,
            Answer::NoAnswer | Answer::Other => Next::Wait,
        },
        // Signed in, or out, meanwhile.
        Phase::SignedOut | Phase::Confirmed | Phase::Ended => Next::Nothing,
    }
}

/// How long the app's start waits for the server's word before it opens what this device has.
const SLOW_START_MS: u32 = 8_000;
/// A question younger than this is not asked again because the tab woke.
const FRESH_SECS: i64 = 5;

#[derive(Default)]
struct Check {
    /// The last question's number.
    no: u64,
    asked_at: i64,
    /// It has not been answered.
    waiting: bool,
    /// How many times in a row there was no answer.
    tries: u32,
    timer: Option<rinch_core::TimeoutHandle>,
    /// The page the app was started for.
    requested: Option<Route>,
}

thread_local! {
    static PHASE: Cell<Phase> = const { Cell::new(Phase::SignedOut) };
    static CHECK: RefCell<Check> = RefCell::new(Check::default());
}

/// The state for the engine (the page reads `AppStore::session`, which follows).
fn enter(store: AppStore, phase: Phase) {
    PHASE.with(|p| p.set(phase));
    if rinch_core::untracked(|| store.session.get()) != phase {
        store.session.set(phase);
    }
}

fn phase() -> Phase {
    PHASE.with(Cell::get)
}

/// Whether the account open here is one the server has not confirmed (or no longer does), so
/// that nothing may be sent for it.
pub(crate) fn unconfirmed() -> bool {
    matches!(phase(), Phase::Offline | Phase::Ended)
}

/// Forget every question asked, and the next one planned.
fn stop_asking() {
    CHECK.with(|c| {
        let mut c = c.borrow_mut();
        c.no += 1;
        c.waiting = false;
        c.tries = 0;
        if let Some(timer) = c.timer.take() {
            rinch_core::clear_timeout(timer);
        }
    });
}

/// The app starts, for page `requested`: find out who is signed in, and open it.
pub(crate) fn start(store: AppStore, requested: Route) {
    enter(store, Phase::Checking);
    // Desktop: under the session of the last launch, if that was to be remembered.
    #[cfg(all(not(target_arch = "wasm32"), not(test)))]
    crate::kept_session::resume();
    CHECK.with(|c| c.borrow_mut().requested = Some(requested));
    ask(store);
    let no = CHECK.with(|c| c.borrow().no);
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(SLOW_START_MS, move || {
            let still = CHECK.with(|c| c.borrow().no == no && c.borrow().waiting);
            if still && phase() == Phase::Checking && !crate::logout::pending() && let Some(user) = openable() {
                log::info!("session: no answer yet; opening what this device has");
                open_offline(store, user);
            }
        })
    });
}

fn ask(store: AppStore) {
    let no = CHECK.with(|c| {
        let mut c = c.borrow_mut();
        c.no += 1;
        c.waiting = true;
        c.asked_at = crate::platform::now_epoch_secs();
        if let Some(timer) = c.timer.take() {
            rinch_core::clear_timeout(timer);
        }
        c.no
    });
    let shared = crate::account::shared();
    // Unowned: asked from timers and events, for the session and not for a page.
    rinch_core::reactive::unowned(|| {
        crate::logout::check_session(store, move |result| {
            let last = CHECK.with(|c| {
                let mut c = c.borrow_mut();
                let last = c.no == no;
                c.waiting &= !last;
                last
            });
            if last {
                answered(store, result, crate::account::shared() != shared);
            }
        })
    });
}

fn answered(store: AppStore, result: Result<User, ApiError>, moved: bool) {
    let held = crate::account::current();
    let kept = openable();
    let here = Here {
        held: held.as_deref(),
        openable: kept.is_some(),
        owed: crate::logout::pending(),
        moved,
    };
    match next(phase(), &answer_of(&result), here) {
        Next::Confirm => {
            if let Ok(user) = result {
                let starting = phase() == Phase::Checking;
                confirm(store, user);
                if starting {
                    open_requested(store);
                }
            }
        }
        Next::Switch => {
            if let Ok(user) = result {
                log::info!("session: another account is signed in than the one opened offline");
                confirm(store, user);
                crate::router::navigate(Route::Dashboard);
            }
        }
        Next::OpenOffline => {
            if let Some(user) = kept {
                log::info!("session: the server did not answer; opening what this device has");
                open_offline(store, user);
            }
        }
        Next::SignIn { forget } => {
            if forget {
                kept::refused();
            }
            enter(store, Phase::SignedOut);
            let route = match CHECK.with(|c| c.borrow_mut().requested.take()) {
                Some(Route::Register) => Route::Register,
                _ => Route::Login,
            };
            show(store, route);
        }
        Next::AskAgain => ask(store),
        Next::Wait => ask_later(store),
        Next::End => {
            log::info!("session: signed out on the server; what was typed here stays here");
            stop_asking();
            kept::refused();
            enter(store, Phase::Ended);
        }
        Next::Nothing => {}
    }
}

/// The server named `user` as the account signed in, by a session check: the browser's
/// session was made some time ago, and whether to be remembered is not known here.
pub(crate) fn confirm(store: AppStore, user: User) {
    kept::refresh(&user);
    confirmed(store, user);
}

/// `user` just signed in or registered. `remember`: the session outlives the browser.
pub(crate) fn signed_in(store: AppStore, user: User, remember: bool) {
    kept::keep(&user, remember);
    confirmed(store, user);
}

fn confirmed(store: AppStore, user: User) {
    let was_unconfirmed = unconfirmed();
    stop_asking();
    let id = user.id.clone();
    // First: what the rest starts may be sent.
    PHASE.with(|p| p.set(Phase::Confirmed));
    crate::account::set_user(store, Some(user));
    enter(store, Phase::Confirmed);
    if was_unconfirmed {
        crate::sync::session_confirmed(&id);
        crate::open_page::back_online();
        reached(store);
    }
}

/// The server can be reached again: what could not be opened without it is opened now.
pub(crate) fn reached(store: AppStore) {
    store.reached.update(|n| *n += 1);
}

fn open_offline(store: AppStore, user: User) {
    enter(store, Phase::Offline);
    crate::account::open_unconfirmed(store, user);
    open_requested(store);
    ask_later(store);
}

/// Show the page the app was started for.
fn open_requested(store: AppStore) {
    let route = match CHECK.with(|c| c.borrow_mut().requested.take()) {
        Some(Route::Login | Route::Register) | None => Route::Dashboard,
        Some(other) => other,
    };
    show(store, route);
}

fn show(store: AppStore, route: Route) {
    crate::router::replace_state(&route);
    store.current_route.set(route);
    store.loading.set(false);
}

/// Ask again after the next delay, while the session is open unconfirmed.
fn ask_later(store: AppStore) {
    if phase() != Phase::Offline {
        return;
    }
    CHECK.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(timer) = c.timer.take() {
            rinch_core::clear_timeout(timer);
        }
        let delay = crate::open_page::delay_ms(c.tries);
        c.tries = c.tries.saturating_add(1);
        c.timer = Some(rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(delay, move || {
                CHECK.with(|c| c.borrow_mut().timer = None);
                recheck(store);
            })
        }));
    });
}

fn recheck(store: AppStore) {
    if phase() != Phase::Offline {
        return;
    }
    // `logout` sends that by itself, and the session ends with it.
    if crate::logout::pending() {
        ask_later(store);
        return;
    }
    ask(store);
}

/// The browser says it is back online, or the tab woke: ask now, not after the delay.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn wake(store: AppStore) {
    let fresh = CHECK.with(|c| {
        let c = c.borrow();
        c.waiting && crate::platform::now_epoch_secs() - c.asked_at < FRESH_SECS
    });
    if !fresh {
        recheck(store);
    }
}

/// The author signs out: nothing opens as this account again, whatever the server answers.
pub(crate) fn signing_out() {
    kept::forget(None);
}

/// Nobody is signed in in this tab any more. `account`: whose work it let go of.
pub(crate) fn signed_out(store: AppStore, account: Option<&str>) {
    stop_asking();
    kept::forget(account);
    enter(store, Phase::SignedOut);
}

/// Ask as soon as the tab wakes (web), while the session is open unconfirmed.
pub(crate) fn install(store: AppStore) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use wasm_bindgen::prelude::Closure;
        let Some(window) = crate::platform::window() else { return };
        let awake = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            if crate::platform::document().is_none_or(|d| !d.hidden()) {
                wake(store);
            }
        });
        for event in ["focus", "pageshow"] {
            let _ = window.add_event_listener_with_callback(event, awake.as_ref().unchecked_ref());
        }
        if let Some(document) = window.document() {
            let _ = document.add_event_listener_with_callback("visibilitychange", awake.as_ref().unchecked_ref());
        }
        awake.forget();
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = store;
}

/// The account kept here, if it may be opened without the server.
fn openable() -> Option<User> {
    kept::read().into_iter().find(|user| crate::account::is_browsers(&user.id))
}

/// The account last known to be signed in, as this device keeps it.
#[cfg(all(target_arch = "wasm32", not(test)))]
mod kept {
    use plotweb_common::User;

    /// In `localStorage` for a session that outlives the browser, else in `sessionStorage`.
    const KEY: &str = "plotweb_last_user";

    fn places() -> [Option<web_sys::Storage>; 2] {
        let window = crate::platform::window();
        [
            window.as_ref().and_then(|w| w.local_storage().ok().flatten()),
            window.as_ref().and_then(|w| w.session_storage().ok().flatten()),
        ]
    }

    fn held(place: &Option<web_sys::Storage>) -> Option<User> {
        serde_json::from_str(&place.as_ref()?.get_item(KEY).ok().flatten()?).ok()
    }

    pub(super) fn read() -> Vec<User> {
        places().iter().filter_map(held).collect()
    }

    pub(super) fn keep(user: &User, remember: bool) {
        let [lasting, tab] = places();
        let (place, other) = if remember { (lasting, tab) } else { (tab, lasting) };
        if let Some(other) = other {
            let _ = other.remove_item(KEY);
        }
        if let (Some(place), Ok(json)) = (place, serde_json::to_string(user)) {
            let _ = place.set_item(KEY, &json);
        }
    }

    /// `user` is signed in still: kept where it was, and for the tab if it was nowhere.
    pub(super) fn refresh(user: &User) {
        let lasting = held(&places()[0]).is_some_and(|u| u.id == user.id);
        keep(user, lasting);
    }

    /// The server says nobody is signed in.
    pub(super) fn refused() {
        forget(None);
    }

    /// Forget `account`, or whichever is kept.
    pub(super) fn forget(account: Option<&str>) {
        for place in places() {
            if account.is_none_or(|id| held(&place).is_some_and(|u| u.id == id))
                && let Some(place) = place
            {
                let _ = place.remove_item(KEY);
            }
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
mod kept {
    use plotweb_common::User;

    use crate::kept_session;

    pub(super) fn read() -> Vec<User> {
        kept_session::read().map(|kept| kept.user).into_iter().collect()
    }

    pub(super) fn keep(user: &User, remember: bool) {
        if remember {
            kept_session::keep(user);
        } else {
            kept_session::forget();
        }
    }

    pub(super) fn refresh(user: &User) {
        kept_session::refresh(user);
    }

    pub(super) fn refused() {
        kept_session::refused();
    }

    pub(super) fn forget(account: Option<&str>) {
        if account.is_none_or(|id| kept_session::read().is_some_and(|kept| kept.user.id == id)) {
            kept_session::forget();
        }
    }
}

/// Tests: kept in memory.
#[cfg(test)]
mod kept {
    use super::*;

    thread_local! {
        static KEPT: RefCell<Option<User>> = const { RefCell::new(None) };
    }

    pub(super) fn read() -> Vec<User> {
        KEPT.with(|k| k.borrow().clone()).into_iter().collect()
    }

    pub(super) fn keep(user: &User, _remember: bool) {
        KEPT.with(|k| *k.borrow_mut() = Some(user.clone()));
    }

    pub(super) fn refresh(user: &User) {
        keep(user, false);
    }

    pub(super) fn refused() {
        forget(None);
    }

    pub(super) fn forget(account: Option<&str>) {
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            if account.is_none_or(|id| k.as_ref().is_some_and(|u| u.id == id)) {
                *k = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str) -> User {
        User { id: id.into(), username: id.into(), email: String::new(), created_at: String::new() }
    }

    fn err(status: u16) -> Result<User, ApiError> {
        Err(ApiError { status, message: String::new() })
    }

    #[test]
    fn only_no_answer_is_no_answer() {
        assert_eq!(answer_of(&Ok(user("a"))), Answer::Account("a".into()));
        for status in [401, 403] {
            assert_eq!(answer_of(&err(status)), Answer::Refused, "{status}");
        }
        // Offline, a timeout, a server or a proxy in trouble.
        for status in [0, 408, 429, 500, 502, 503, 504] {
            assert_eq!(answer_of(&err(status)), Answer::NoAnswer, "{status}");
        }
        for status in [400, 404, 410, 426] {
            assert_eq!(answer_of(&err(status)), Answer::Other, "{status}");
        }
    }

    #[test]
    fn a_start_opens_offline_only_without_an_answer_and_with_an_account_kept() {
        let kept = Here { openable: true, ..Default::default() };
        let start = |answer: Answer, here| next(Phase::Checking, &answer, here);
        assert_eq!(start(Answer::NoAnswer, kept), Next::OpenOffline);
        assert_eq!(start(Answer::NoAnswer, Here::default()), Next::SignIn { forget: false });
        assert_eq!(start(Answer::Refused, kept), Next::SignIn { forget: true }, "signed out: it says so");
        assert_eq!(start(Answer::Other, kept), Next::SignIn { forget: false });
        assert_eq!(start(Answer::Account("a".into()), kept), Next::Confirm);
    }

    #[test]
    fn an_owed_sign_out_opens_nothing_and_believes_no_session() {
        let owed = Here { openable: true, owed: true, ..Default::default() };
        // The check itself reports it so when the server could not be told.
        assert_eq!(next(Phase::Checking, &Answer::NoAnswer, owed), Next::SignIn { forget: false });
        // Signed out in another tab while this one asked.
        assert_eq!(next(Phase::Checking, &Answer::Account("a".into()), owed), Next::AskAgain);
        let owed = Here { held: Some("a"), ..owed };
        assert_eq!(next(Phase::Offline, &Answer::Account("a".into()), owed), Next::Wait);
    }

    #[test]
    fn an_answer_about_an_account_the_browser_has_left_is_not_believed() {
        let moved = Here { held: Some("a"), openable: true, moved: true, ..Default::default() };
        assert_eq!(next(Phase::Checking, &Answer::Account("a".into()), moved), Next::AskAgain);
        assert_eq!(next(Phase::Checking, &Answer::Refused, moved), Next::AskAgain);
        assert_eq!(next(Phase::Offline, &Answer::Account("a".into()), moved), Next::Wait);
        assert_eq!(next(Phase::Offline, &Answer::Refused, moved), Next::Wait);
    }

    #[test]
    fn working_offline_ends_with_the_servers_word() {
        let here = Here { held: Some("a"), openable: true, ..Default::default() };
        let offline = |answer: Answer| next(Phase::Offline, &answer, here);
        assert_eq!(offline(Answer::Account("a".into())), Next::Confirm);
        assert_eq!(offline(Answer::Account("b".into())), Next::Switch);
        assert_eq!(offline(Answer::Refused), Next::End, "the session ran out meanwhile");
        assert_eq!(offline(Answer::NoAnswer), Next::Wait);
        assert_eq!(offline(Answer::Other), Next::Wait);
    }

    #[test]
    fn a_late_answer_changes_nothing_once_signed_in_or_out() {
        let here = Here { held: Some("a"), openable: true, ..Default::default() };
        for phase in [Phase::SignedOut, Phase::Confirmed, Phase::Ended] {
            for answer in [Answer::Account("b".into()), Answer::Refused, Answer::NoAnswer] {
                assert_eq!(next(phase, &answer, here), Next::Nothing, "{phase:?} {answer:?}");
            }
        }
    }

    /// The whole of it: opened from this device, nothing sent, then signed out while offline.
    #[test]
    fn a_sign_out_while_offline_leaves_nothing_to_open() {
        let store = AppStore::new();
        kept::keep(&user("a"), true);
        crate::account::take_account_for_test(Some("a"));
        crate::account::sign_in_for_test(None);
        PHASE.with(|p| p.set(Phase::Checking));
        CHECK.with(|c| c.borrow_mut().requested = Some(Route::Project("b1".into())));
        answered(store, err(502), false);
        assert_eq!(store.session.get(), Phase::Offline);
        assert_eq!(store.current_route.get(), Route::Project("b1".into()), "where the author was");
        assert_eq!(crate::account::current().as_deref(), Some("a"));
        assert!(unconfirmed());

        signing_out();
        crate::account::set_user(store, None);
        assert_eq!(store.session.get(), Phase::SignedOut);
        assert!(openable().is_none());
        PHASE.with(|p| p.set(Phase::Checking));
        answered(store, err(0), false);
        assert_eq!(store.current_route.get(), Route::Login);
        assert!(store.current_user.get().is_none());
    }

    #[test]
    fn no_tab_opens_an_account_another_signed_out_of() {
        kept::keep(&user("a"), false);
        crate::account::take_account_for_test(Some("a"));
        assert!(openable().is_some());
        crate::account::other_tab_for_test(None);
        assert!(openable().is_none(), "this tab's own copy counts for nothing now");
        crate::account::other_tab_for_test(Some("b"));
        assert!(openable().is_none());
        kept::forget(None);
    }

    #[test]
    fn a_session_that_ran_out_keeps_the_work_open_and_is_not_opened_again() {
        let store = AppStore::new();
        kept::keep(&user("a"), true);
        crate::account::take_account_for_test(Some("a"));
        store.current_user.set(Some(user("a")));
        PHASE.with(|p| p.set(Phase::Offline));
        answered(store, err(401), false);
        assert_eq!(store.session.get(), Phase::Ended);
        assert!(store.current_user.get().is_some(), "the work stays open");
        assert!(unconfirmed(), "and is not sent");
        assert!(openable().is_none());
        PHASE.with(|p| p.set(Phase::SignedOut));
        crate::account::sign_in_for_test(None);
    }
}
