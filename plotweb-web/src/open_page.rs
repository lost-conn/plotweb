//! Which project's page is open, and trying again what it could not fetch.
//!
//! The page's content lives in signals every page shares ([`crate::store::AppStore`]),
//! and it arrives late: requests, this device's storage, timers. So each opening of a
//! project's page gets a number ([`begin`]), everything asked for on its behalf keeps
//! that number, and an answer is used only while it is still the page's ([`is_current`]).
//! Without it a slow project answering after the author has moved on replaces the one now
//! open (P7d review).
//!
//! A request that failed for a reason that can pass is made again ([`retry`]): after a
//! growing delay, and at once when the browser says it is back online. Only while the page
//! is open, and one at a time (a page's requests follow one another).

use std::cell::RefCell;

struct Page {
    token: u64,
    /// The page has been left, and no other opened since.
    left: bool,
}

struct Retry {
    token: u64,
    timer: rinch_core::TimeoutHandle,
    run: Box<dyn FnOnce()>,
}

thread_local! {
    static PAGE: RefCell<Page> = const { RefCell::new(Page { token: 0, left: false }) };
    static RETRY: RefCell<Option<Retry>> = const { RefCell::new(None) };
}

/// A project's page opens, in place of any other. Returns its number.
pub(crate) fn begin() -> u64 {
    cancel_retry();
    PAGE.with(|p| {
        let mut p = p.borrow_mut();
        *p = Page { token: p.token + 1, left: false };
        p.token
    })
}

/// Page `token` is left: nothing more is asked for on its behalf. (What was asked already
/// may still land: it belongs to the same project, and no other page is open.)
pub(crate) fn leave(token: u64) {
    if !is_current(token) {
        return;
    }
    PAGE.with(|p| p.borrow_mut().left = true);
    cancel_retry();
    // Work this device could not store is tried once more as the author leaves it.
    crate::unstored::try_again_now();
}

/// The tab changed hands ([`crate::account`]): no page is open, and nothing asked for on
/// behalf of one opened before may land or be asked again.
pub(crate) fn forget() {
    cancel_retry();
    PAGE.with(|p| {
        let mut p = p.borrow_mut();
        *p = Page { token: p.token + 1, left: true };
    });
}

/// The number of the page opened last.
pub(crate) fn current() -> u64 {
    PAGE.with(|p| p.borrow().token)
}

/// Whether no other page has been opened since `token`.
pub(crate) fn is_current(token: u64) -> bool {
    current() == token
}

/// Whether a request answered `status` (0: no answer) may be answered differently if it is
/// made again.
pub(crate) fn may_pass(status: u16) -> bool {
    matches!(status, 0 | 408 | 429) || status >= 500
}

/// How long to wait before attempt `tries` + 1: 2 s, doubling, a minute at most.
pub(crate) fn delay_ms(tries: u32) -> u32 {
    2_000u32.saturating_mul(1 << tries.min(5)).min(60_000)
}

/// Run `again` after the delay for `tries`, or as soon as the browser is back online, if
/// page `token` is still open then.
pub(crate) fn retry(token: u64, tries: u32, again: impl FnOnce() + 'static) {
    if !is_current(token) || PAGE.with(|p| p.borrow().left) {
        return;
    }
    cancel_retry();
    // Unowned: this is called from request callbacks, and cancelled by `leave`.
    let timer = rinch_core::reactive::unowned(|| rinch_core::set_timeout(delay_ms(tries), run_retry));
    RETRY.with(|r| *r.borrow_mut() = Some(Retry { token, timer, run: Box::new(again) }));
}

/// The browser is back online: a waiting retry runs now.
pub(crate) fn back_online() {
    run_retry();
}

fn run_retry() {
    let Some(mut retry) = RETRY.with(|r| r.borrow_mut().take()) else { return };
    rinch_core::clear_timeout(retry.timer);
    // Nor while the server has not said who is signed in: it runs once it has.
    if is_current(retry.token) && crate::session::unconfirmed() {
        retry.timer = rinch_core::reactive::unowned(|| rinch_core::set_timeout(delay_ms(5), run_retry));
        RETRY.with(|r| *r.borrow_mut() = Some(retry));
        return;
    }
    // Never for a session the author has signed out of (the server may not have heard yet).
    if is_current(retry.token) && !crate::logout::pending() {
        (retry.run)();
    }
}

fn cancel_retry() {
    if let Some(retry) = RETRY.with(|r| r.borrow_mut().take()) {
        rinch_core::clear_timeout(retry.timer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn an_answer_belongs_to_the_page_that_asked() {
        let a = begin();
        assert!(is_current(a));
        // Left for the dashboard: what it asked for may still land.
        leave(a);
        assert!(is_current(a));
        let b = begin();
        assert!(!is_current(a) && is_current(b));
    }

    #[test]
    fn a_retry_runs_once_while_its_page_is_open() {
        let ran = Rc::new(Cell::new(0));
        let again = || {
            let ran = ran.clone();
            move || ran.set(ran.get() + 1)
        };
        let a = begin();
        retry(a, 0, again());
        back_online();
        back_online();
        assert_eq!(ran.get(), 1);

        // Left, or another page opened: never.
        retry(a, 1, again());
        leave(a);
        back_online();
        retry(a, 2, again());
        back_online();
        assert_eq!(ran.get(), 1);
        let b = begin();
        retry(b, 0, again());
        let c = begin();
        back_online();
        assert_eq!(ran.get(), 1);
        // The old page closing after the new one opened takes nothing from it.
        retry(c, 0, again());
        leave(b);
        back_online();
        assert_eq!(ran.get(), 2);
    }

    #[test]
    fn only_what_can_pass_is_tried_again_and_less_and_less_often() {
        for passing in [0, 408, 429, 500, 503] {
            assert!(may_pass(passing), "{passing}");
        }
        for answer in [200, 401, 403, 404, 410, 426] {
            assert!(!may_pass(answer), "{answer}");
        }
        assert_eq!([0, 1, 2, 4, 5, 40].map(delay_ms), [2_000, 4_000, 8_000, 32_000, 60_000, 60_000]);
    }
}
