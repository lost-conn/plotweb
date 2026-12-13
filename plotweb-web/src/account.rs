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

use std::cell::RefCell;

use crate::store::AppStore;

thread_local! {
    /// The account the in-memory state belongs to: the one signed in last, `None` once
    /// signed out (or before any sign-in).
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Every place the tab learns who is signed in sets it through here (sign-in, register,
/// sign-out, the session checks at startup and on a beta link): what the previous account
/// left in memory is dropped first, before anything can be fetched or shown for this one.
pub(crate) fn set_user(store: AppStore, user: Option<plotweb_common::User>) {
    signed_in_as(user.as_ref().map(|u| u.id.as_str()), store);
    store.current_user.set(user);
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
    crate::sync::forget_account();
    crate::local_store::release_surfaces();
    crate::local_book::forget_account(store);
    crate::local_user::forget_account();
    rinch_core::untracked(|| {
        store.books.set(Vec::new());
        store.shared_books.set(Vec::new());
        store.open_body.set(None);
        store.rescue_open.set(None);
        store.rescue_text.set(None);
        store.structure_unsent.set(Vec::new());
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
}
