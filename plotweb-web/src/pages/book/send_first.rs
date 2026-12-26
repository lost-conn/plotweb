//! Sending this device's unsent work before asking the server for something it makes from
//! what it holds: a duplicate (P9e) and an export.
//!
//! What is wanted is what this tab holds unsent and what the device's store marks unsent
//! (another tab's work too). It is re-sent every [`RESEND_MS`] so a backoff does not
//! outlast the wait. Offline (or while the server has not been heard from) it is refused at once, as it is when some of that work will
//! not be sent this session (given up, or a sign-in wanted), and a wait that does not end
//! is given up after `binder_model::DUP_WAIT_LIMIT_MS`.

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::binder_model::{self, DupWait, SendFor};

/// What the sheet says while it waits.
pub(super) const SENDING: &str = "Sending this device's last changes first\u{2026}";
/// How often the wait looks again.
const TICK_MS: u32 = 250;
/// How often the wait sends what is still unsent again (cutting a backoff short).
const RESEND_MS: u32 = 2_000;

/// One wait.
pub(super) struct SendFirst {
    pub what: SendFor,
    pub book: String,
    /// The manuscript whose documents are named in a refusal.
    pub root: String,
    /// The documents to send, read again at every look (the structure may move).
    pub wanted: Rc<dyn Fn() -> BTreeSet<String>>,
    /// Whether anyone still waits; else the wait ends quietly.
    pub still: Rc<dyn Fn() -> bool>,
    /// Called when there is something to wait for.
    pub waiting: Rc<dyn Fn()>,
}

/// Why it was not sent.
pub(super) enum Refusal {
    Offline,
    /// What the sheet says for it.
    Other(String),
}

impl SendFirst {
    /// Wait, then call `done`: `Ok` once nothing wanted is unsent.
    pub(super) fn run(self, done: impl FnOnce(Result<(), Refusal>) + 'static) {
        wait(self, 0, Box::new(done));
    }
}

type Done = Box<dyn FnOnce(Result<(), Refusal>)>;

fn wait(job: SendFirst, waited_ms: u32, done: Done) {
    if !(job.still)() {
        return;
    }
    let wanted_docs = (job.wanted)();
    let wanted = move |label: &str| wanted_docs.contains(label);
    crate::local_store::spawn(async move {
        let book = job.book.clone();
        // The device's store first: another tab's unsent work, and markers this tab has
        // not loaded yet, are taken into this tab's unsent set (and so sent below).
        let stored = crate::sync::stored_unsent_among(&book, &wanted).await;
        if !(job.still)() {
            return;
        }
        if let Err(e) = stored {
            log::warn!("send first: could not read this device's unsent set: {e}");
            let not_done = match job.what {
                SendFor::Copy => "the copy was not made",
                SendFor::Export => "nothing was exported",
            };
            done(Err(Refusal::Other(format!(
                "This device's unsent changes could not be checked, so {not_done}. Try again."
            ))));
            return;
        }
        let unsent = crate::sync::unsent_among(&book, &wanted);
        let stuck: Vec<(String, crate::sync::Stuck)> =
            unsent.iter().filter_map(|l| crate::sync::stuck(l).map(|why| (l.clone(), why))).collect();
        let names = |labels: &[String]| {
            crate::local_book::with_open_project(&book, |p| binder_model::unsent_names(&p.tree(), &job.root, labels))
                .unwrap_or_default()
        };
        // A held book takes no write, so no copy; what it holds can still be read, so an
        // export is refused only if something of it is waiting to be sent.
        let held = crate::sync::book_is_held(&book) && (job.what == SendFor::Copy || !unsent.is_empty());
        // Opened without the server and still not heard from: known, so said at once.
        let offline = crate::platform::is_offline() || crate::session::unconfirmed();
        let step = binder_model::dup_wait(offline, held, unsent.len(), stuck.len(), waited_ms);
        match step {
            DupWait::Offline => done(Err(Refusal::Offline)),
            DupWait::Held => done(Err(Refusal::Other(crate::api::HELD_MESSAGE.to_string()))),
            DupWait::Stuck => {
                let sign_in = stuck.iter().any(|(_, why)| *why == crate::sync::Stuck::SignIn);
                let labels: Vec<String> = stuck.into_iter().map(|(label, _)| label).collect();
                done(Err(Refusal::Other(binder_model::stuck_message(job.what, &names(&labels), sign_in))));
            }
            DupWait::TooLong => {
                done(Err(Refusal::Other(binder_model::too_long_message(job.what, &names(&unsent)))))
            }
            DupWait::Ready => done(Ok(())),
            DupWait::Waiting(_) => {
                (job.waiting)();
                if waited_ms % RESEND_MS == 0 {
                    crate::sync::send_now(&book, &unsent);
                }
                rinch_core::reactive::unowned(|| {
                    rinch_core::set_timeout(TICK_MS, move || wait(job, waited_ms + TICK_MS, done))
                });
            }
        }
    });
}
