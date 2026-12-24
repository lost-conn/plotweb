//! Whose page this is: what is kept in memory belongs to the account that opened it.
//!
//! One browser tab can be signed out of one account and into another. Everything a project's
//! page holds in memory (the open project, the binder, the chapters, what sync and the
//! couriers have registered) was fetched for, and is only the business of, the account that
//! opened it. So the moment the tab is signed out, or a sign-in or session check finds an
//! account other than the one before, all of it is dropped ([`signed_in_as`]): the next
//! account starts from nothing, and the previous one's pages can no longer be shown, even
//! from memory (P7d review round 2).
//!
//! Nothing stored on this device is touched: unsent work stays stored and marked, and goes
//! to its book's server when its owner signs in again (the couriers run under whoever is
//! signed in, and a server refuses work for a book the account does not own).
//!
//! A `401` in the middle of a session drops nothing by itself: the author's work stays open
//! (it can be written but not sent) and the sign-in that follows decides.
//!
//! **Tabs share the account** (round 3). Every tab of a browser shares its session cookie,
//! so a sign-out or sign-in in one tab is one in all of them. Each tab records the account
//! it set in `localStorage[SHARED_KEY]` with a counter that moves whenever that account
//! changes ([`publish`]). A tab still holding another account's work learns of it from the
//! `storage` event, on waking (focus, `visibilitychange`, `pageshow`, `resume`), and at the
//! start of every write to the device's store ([`writes_allowed`], checked by
//! `local_store::AccountGate`), and then lets go of everything exactly as a switch in the
//! tab itself does, and goes to the sign-in page saying why ([`follow_other_tab`]). From
//! the moment another account signs in anywhere in the browser, no tab stores anything for
//! the previous one: what it had stored before stays, and goes to its owner's books as
//! after any switch; an edit made in between (only the moment the event takes to arrive) is
//! not stored, and goes to neither account's book.
//!
//! An account opened without the server's word ([`open_unconfirmed`], `crate::session`) is
//! held by the same rules, but is not recorded: the record says already that it is the
//! browser's, which is what lets it open.

use std::cell::{Cell, RefCell};

use crate::store::AppStore;

thread_local! {
    /// The account the in-memory state belongs to: the one signed in last, `None` once
    /// signed out (or before any sign-in).
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The counter of the shared record this tab last wrote or caught up with.
    static SEEN: Cell<Option<u64>> = const { Cell::new(None) };
    /// A [`follow_other_tab`] is already on its way.
    static FOLLOWING: Cell<bool> = const { Cell::new(false) };
    /// The app's store, for letting go from an event ([`install`]).
    static STORE: Cell<Option<AppStore>> = const { Cell::new(None) };
    /// Tests: what `localStorage` would hold.
    #[cfg(test)]
    static SHARED_FOR_TEST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The `localStorage` key every tab of the browser records the signed-in account under:
/// `"{counter}:{user id}"`, the id empty once signed out.
const SHARED_KEY: &str = "plotweb_account";

/// Every place the tab learns who is signed in sets it through here (sign-in, register,
/// sign-out, the session checks at startup and on a beta link): what the previous account
/// left in memory is dropped first, before anything can be fetched or shown for this one.
pub(crate) fn set_user(store: AppStore, user: Option<plotweb_common::User>) {
    let user_id = user.as_ref().map(|u| u.id.clone());
    signed_in_as(user_id.as_deref(), store);
    if user.is_none() {
        crate::session::signed_out(store, None);
    }
    // Every other tab learns of it before anything is fetched or stored for this account.
    publish(user_id.as_deref());
    if user.is_some() {
        settle_in(store);
        // A sign-in replaced the browser's session: a sign-out still owed for the last
        // one must not be sent now (it would end this one).
        crate::logout::settled_by_sign_in(store);
    }
    store.current_user.set(user);
}

/// `user` is the browser's account ([`is_browsers`]) and the server cannot be asked: open
/// what this device holds of it. Nothing is recorded for the other tabs, and a sign-out in
/// any of them from now on is this tab's too.
pub(crate) fn open_unconfirmed(store: AppStore, user: plotweb_common::User) {
    signed_in_as(Some(&user.id), store);
    SEEN.with(|s| s.set(read_shared().map(|(seq, _)| seq)));
    settle_in(store);
    store.current_user.set(Some(user));
}

/// An account is signed in here now: what waited on this device for one.
fn settle_in(store: AppStore) {
    store.signed_elsewhere.set(false);
    // Note saves kept in `localStorage` past their age, whoever made them.
    crate::local_project::sweep_kept_saves();
    crate::word_goals::sweep();
    // What this account typed as an earlier page went away.
    crate::unstored::restore_all();
}

/// What the browser records of its account now: it differs once a tab signs out, or in.
pub(crate) fn shared() -> Option<(u64, String)> {
    read_shared()
}

/// Whether `user_id` is the account the browser was last signed in as, by any tab: not if
/// that is not recorded. (The desktop app is one window, and has only its own word.)
pub(crate) fn is_browsers(user_id: &str) -> bool {
    if cfg!(all(not(test), not(target_arch = "wasm32"))) {
        return true;
    }
    read_shared().is_some_and(|(_, account)| account == user_id)
}

/// Record `user_id` (`None`: signed out) as the browser's account, moving the counter only
/// if that is a change (a session check that finds the same account changes nothing).
fn publish(user_id: Option<&str>) {
    let account = user_id.unwrap_or("");
    let shared = read_shared();
    let seq = next_seq(shared.as_ref().map(|(seq, a)| (*seq, a.as_str())), account);
    if shared.as_ref().map(|(s, a)| (*s, a.as_str())) != Some((seq, account)) {
        write_shared(&format!("{seq}:{account}"));
    }
    SEEN.with(|s| s.set(Some(seq)));
}

/// The counter to record `account` under, the browser holding `shared`.
fn next_seq(shared: Option<(u64, &str)>, account: &str) -> u64 {
    match shared {
        Some((seq, held)) if held == account => seq,
        Some((seq, _)) => seq.wrapping_add(1),
        None => 1,
    }
}

fn parse_shared(value: &str) -> Option<(u64, String)> {
    let (seq, account) = value.split_once(':')?;
    Some((seq.parse().ok()?, account.to_string()))
}

#[cfg(test)]
fn read_shared() -> Option<(u64, String)> {
    SHARED_FOR_TEST.with(|s| s.borrow().as_deref().and_then(parse_shared))
}

#[cfg(test)]
fn write_shared(value: &str) {
    SHARED_FOR_TEST.with(|s| *s.borrow_mut() = Some(value.to_string()));
}

#[cfg(all(not(test), target_arch = "wasm32"))]
fn local_storage() -> Option<web_sys::Storage> {
    crate::platform::window()?.local_storage().ok().flatten()
}

#[cfg(all(not(test), target_arch = "wasm32"))]
fn read_shared() -> Option<(u64, String)> {
    parse_shared(&local_storage()?.get_item(SHARED_KEY).ok().flatten()?)
}

#[cfg(all(not(test), target_arch = "wasm32"))]
fn write_shared(value: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(SHARED_KEY, value);
    }
}

/// The desktop app is one window: no other tab to hear from.
#[cfg(all(not(test), not(target_arch = "wasm32")))]
fn read_shared() -> Option<(u64, String)> {
    None
}

#[cfg(all(not(test), not(target_arch = "wasm32")))]
fn write_shared(_value: &str) {}

/// Whether a tab holding `last`'s work, which last saw counter `seen`, must let it go, the
/// browser now recording `shared`. Any change of the counter means the account changed in
/// between, even if it is `last` again (signed out and back in while this tab slept): what
/// was typed here meanwhile cannot be told apart from what the other account typed.
fn other_tab_switched(last: Option<&str>, seen: Option<u64>, shared: Option<(u64, &str)>) -> bool {
    let (Some(last), Some((seq, account))) = (last, shared) else {
        return false;
    };
    seen != Some(seq) || account != last
}

/// Whether this tab may store anything now: not if another tab has signed out, or in as
/// someone else, since this one took its account. Then it lets go at once (on the next
/// turn: the caller is in the middle of a write) and the write is refused.
pub(crate) fn writes_allowed() -> bool {
    let shared = read_shared();
    let stale = other_tab_switched(
        current().as_deref(),
        SEEN.with(Cell::get),
        shared.as_ref().map(|(seq, account)| (*seq, account.as_str())),
    );
    #[cfg(not(test))]
    if stale && !FOLLOWING.with(|f| f.replace(true)) {
        rinch_core::reactive::unowned(|| rinch_core::set_timeout(0, follow_other_tab));
    }
    !stale
}

/// Another tab signed out, or in as someone else: let go of everything this tab holds for
/// its account, as a switch here does, and go to the sign-in page, which says why. Nothing
/// stored is touched.
fn follow_other_tab() {
    FOLLOWING.with(|f| f.set(false));
    let shared = read_shared();
    let stale = other_tab_switched(
        current().as_deref(),
        SEEN.with(Cell::get),
        shared.as_ref().map(|(seq, account)| (*seq, account.as_str())),
    );
    if let Some((seq, _)) = &shared {
        SEEN.with(|s| s.set(Some(*seq)));
    }
    if !stale {
        return;
    }
    let Some(store) = STORE.with(Cell::get) else { return };
    log::info!("account: another tab signed out or in as someone else; dropping what this tab held");
    let last = LAST.with(|l| l.borrow_mut().take());
    crate::session::signed_out(store, last.as_deref());
    forget(store);
    rinch_core::untracked(|| {
        store.current_user.set(None);
        store.signed_elsewhere.set(true);
    });
    crate::router::navigate(crate::store::Route::Login);
}

/// Listen for the other tabs (web only): their changes of account, and this tab waking.
pub(crate) fn install(store: AppStore) {
    STORE.with(|s| s.set(Some(store)));
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use wasm_bindgen::prelude::Closure;
        let Some(window) = crate::platform::window() else { return };
        let check = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            writes_allowed();
        });
        for event in ["storage", "focus", "pageshow"] {
            let _ = window.add_event_listener_with_callback(event, check.as_ref().unchecked_ref());
        }
        if let Some(document) = window.document() {
            for event in ["visibilitychange", "resume"] {
                let _ = document.add_event_listener_with_callback(event, check.as_ref().unchecked_ref());
            }
        }
        check.forget();
    }
}

/// The account signed in now, as far as this tab knows.
pub(crate) fn current() -> Option<String> {
    LAST.with(|l| l.borrow().clone())
}

/// Tests: the account signed in, with nothing else done.
#[cfg(test)]
pub(crate) fn sign_in_for_test(user_id: Option<&str>) {
    LAST.with(|l| *l.borrow_mut() = user_id.map(str::to_string));
}

/// Tests: this tab took `user_id`, recording it as the browser's account.
#[cfg(test)]
pub(crate) fn take_account_for_test(user_id: Option<&str>) {
    sign_in_for_test(user_id);
    publish(user_id);
}

/// Tests: another tab of the browser recorded `user_id`.
#[cfg(test)]
pub(crate) fn other_tab_for_test(user_id: Option<&str>) {
    let account = user_id.unwrap_or("");
    let seq = next_seq(read_shared().as_ref().map(|(s, a)| (*s, a.as_str())), account);
    write_shared(&format!("{seq}:{account}"));
}

/// The app's store, once it runs ([`install`]).
pub(crate) fn app_store() -> Option<AppStore> {
    STORE.with(Cell::get)
}

/// Whether going from `last` to `now` must drop what is held for `last`.
fn must_forget(last: Option<&str>, now: Option<&str>) -> bool {
    match (last, now) {
        (Some(_), None) => true,
        (Some(last), Some(now)) => last != now,
        (None, _) => false,
    }
}

/// The tab is now signed in as `user_id` (`None`: signed out). Drops every account-scoped
/// thing kept in memory if that is another account than before. Returns whether it did.
pub(crate) fn signed_in_as(user_id: Option<&str>, store: AppStore) -> bool {
    if must_forget(current().as_deref(), user_id) {
        // What this device has not stored yet is dropped with the rest below: kept, as over a
        // reload, for the account's next sign-in. Under its own name still, and not at all if
        // another tab switched account first.
        crate::unstored::keep_now();
    }
    let last = LAST.with(|l| l.replace(user_id.map(str::to_string)));
    if last.as_deref() != user_id {
        // The banner lists only the copies the account signed in now kept.
        crate::local_store::spawn(crate::local_store::announce_rescues());
    }
    if !must_forget(last.as_deref(), user_id) {
        return false;
    }
    log::info!("account: {}; dropping what this tab held for the previous one", match user_id {
        Some(_) => "another account signed in",
        None => "signed out",
    });
    forget(store);
    true
}

fn forget(store: AppStore) {
    // Answers still on their way for the last account's page are not the next one's.
    crate::open_page::forget();
    // A feedback socket opened for the last account must not go on hearing its books.
    crate::ws::close_account_sockets();
    // Nor may its custom spellcheck words be the next account's.
    crate::local_dictionary::forget_account(store);
    crate::sync::forget_account();
    crate::unstored::forget_account();
    crate::local_store::release_surfaces();
    crate::local_book::forget_account(store);
    crate::local_user::forget_account();
    rinch_core::untracked(|| {
        store.books.set(Vec::new());
        store.shared_books.set(Vec::new());
        store.open_body.set(Default::default());
        store.rescue_open.set(None);
        store.rescue_text.set(None);
        store.structure_unsent.set(Vec::new());
        store.bodies_kept.set(Vec::new());
        store.not_stored.set(Vec::new());
        store.report_draft.set(Default::default());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sign_out_or_another_account_drops_anything() {
        assert!(!must_forget(None, None), "nothing was held");
        assert!(!must_forget(None, Some("a")), "the first sign-in, or the same account after a sign-out");
        assert!(!must_forget(Some("a"), Some("a")), "the same account again (a session check)");
        assert!(must_forget(Some("a"), None), "signed out");
        assert!(must_forget(Some("a"), Some("b")), "another account");
    }

    #[test]
    fn a_tab_lets_go_once_another_tab_changes_the_account() {
        // The counter moves only when the account does.
        assert_eq!(next_seq(None, "a"), 1);
        assert_eq!(next_seq(Some((4, "a")), "a"), 4, "a session check");
        assert_eq!(next_seq(Some((4, "a")), ""), 5, "signed out");
        assert_eq!(next_seq(Some((5, "")), "b"), 6, "someone else");
        assert_eq!(parse_shared("6:b"), Some((6, "b".to_string())));
        assert_eq!(parse_shared("7:"), Some((7, String::new())));
        assert_eq!(parse_shared("garbage"), None);

        let a = Some("a");
        assert!(!other_tab_switched(a, Some(4), Some((4, "a"))), "nothing changed");
        assert!(!other_tab_switched(a, Some(4), None), "no record: nothing to go by");
        assert!(!other_tab_switched(None, Some(4), Some((9, "b"))), "this tab holds nobody's work");
        assert!(other_tab_switched(a, Some(4), Some((5, ""))), "signed out in another tab");
        assert!(other_tab_switched(a, Some(4), Some((6, "b"))), "someone else signed in");
        assert!(other_tab_switched(a, Some(4), Some((6, "a"))), "out and in again while this tab slept");
        assert!(other_tab_switched(a, None, Some((1, "b"))), "this tab never recorded its own");
    }

    #[test]
    fn writes_stop_the_moment_another_tab_signs_in_as_someone_else() {
        SHARED_FOR_TEST.with(|s| *s.borrow_mut() = None);
        take_account_for_test(Some("a"));
        assert!(writes_allowed());
        other_tab_for_test(Some("a"));
        assert!(writes_allowed(), "the same account checked again elsewhere");
        other_tab_for_test(None);
        other_tab_for_test(Some("b"));
        assert!(!writes_allowed(), "signed out and in as someone else in another tab");
        // This tab signs in itself: its own again.
        take_account_for_test(Some("b"));
        assert!(writes_allowed());
    }
}
