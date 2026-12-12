//! The legacy replay, client side (phase P, P3, decision 2).
//!
//! A device that edited a book's structure while the book was on `book:` — offline, or
//! held by the P0 upgrade gate — keeps that work in its local `book:{id}` document. When
//! the book later opens as a project (`crate::local_book`'s project mode), the work is
//! carried into the project once:
//!
//! 1. **When: after the first successful project sync of the session** for that book
//!    ([`project_synced`], called by the sync engine), so the replay is planned against
//!    the server's current structure rather than whatever this device last saw, and
//!    never runs while the project cannot be pushed anyway.
//! 2. **Diff basis: the server's frozen `book:`** (`GET …/sync/frozen-book`), the last
//!    state of `book:` the server acknowledged — nothing writes it after the project is
//!    seeded. Whatever the device's copy holds beyond it is the device's own unsent work
//!    (`plotweb_crdt::project::local_work`). The device's copy alone could not say this:
//!    it has no record of which of its changes ever reached the server.
//! 3. **Delivery: a local legacy edit** on the device's project copy
//!    (`plotweb_crdt::project::replay_plan` three-way merge, then
//!    `local_book::apply_to_project`), the path every P3 structure edit took (P7b's
//!    native writes do not, but the replay's input is a legacy `book:` diff): one
//!    atomic change under the P1 rules, pushed by the normal project sync (whose
//!    server-side checks it passes like any other). A re-add of a node the project
//!    already has — live, or in its trash — is left out and reported, never restored
//!    (`local_book::skip_existing_adds`): a second replay of the same work, by another
//!    tab or after a lost marker, adds nothing.
//! 4. **Idempotence: `_replayed/book:{id}`** records the `book:` heads replayed. It is
//!    written, and the `book:` document's unsent marker cleared, **only once the server
//!    holds the replayed changes**: the first successful project round that confirms
//!    everything sent after the replay landed. A refusal (`409`: the project is replaced
//!    by the server's) rolls the replay back instead ([`project_replaced`]): no marker,
//!    and it is tried again next session. A later replay starts from the marker, so
//!    nothing is replayed twice; a `book:` that has not moved since is not even fetched
//!    against.
//! 5. **Single flight across tabs**: a `localStorage` lease per book
//!    (`plotweb_replay_lock/{id}`, [`LOCK_TTL_MS`]) is taken before anything is read and
//!    held until the replay is confirmed or rolled back. A tab that finds it taken tries
//!    again after its next successful sync round, by when the marker usually says there
//!    is nothing left to do. The desktop app is one process: the per-session state
//!    below already makes it single flight.
//! 6. **Conflicts** (the same thing changed elsewhere too) keep the project's version;
//!    the rest still lands, and one line says what did not. A replay that cannot be
//!    applied at all — the project is no longer flat (the binder, or a newer device,
//!    nested it), the legacy edit is refused, or the work cannot be read against the
//!    frozen copy — would be refused again on every later try, so since P7b it is
//!    **set aside** once ([`set_aside`]): the device's whole `book:` copy is kept as a
//!    rescued copy (the rescue viewer shows its chapters and notes), one line says so,
//!    and the replay is marked done. If the copy cannot be kept, nothing is marked and
//!    the next session tries again. The old `book:` document is kept either way while
//!    the book is a project. If the book is later served from `book:` again (a P4 rollback) and that
//!    copy holds nothing beyond the marker's heads, it is replaced by the server's copy
//!    and the marker cleared (`local_book::legacy_copy_after_replay`): pushing it would
//!    send already-replayed work again as `book:` changes, concurrent with the server's
//!    fold-back, reverting project-era renames or bringing back deleted chapters. A copy
//!    that moved after the replay is kept and logged.
//!
//! Bodies need nothing here: they are the same `chapter:` / `note:` documents before and
//! after, delivered by the sync engine's unsent-body delivery (a new chapter's body
//! waits for the project push that makes it a member, then goes).

use std::cell::RefCell;
use std::collections::HashMap;

use automerge::{AutoCommit, ChangeHash, ReadDoc as _};
use plotweb_crdt::project::{local_work, replay_plan};

use crate::local_store::{AppliedReplay, DocStore, spawn};

/// How long a tab's replay lease lasts if it is never released (a closed tab).
pub const LOCK_TTL_MS: f64 = 120_000.0;

/// Where one book's replay stands this session.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Run {
    /// Reading the local copy or fetching the frozen one.
    Running { token: String },
    /// Applied to the project; waiting for the server to hold it.
    Awaiting(Awaiting),
    /// Nothing more to do this session (done, nothing to do, or rolled back).
    Over,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Awaiting {
    token: String,
    /// The project's heads right after the replay landed.
    project_heads: Vec<ChangeHash>,
    /// The local `book:` heads replayed (the marker, once confirmed).
    book_heads: Vec<String>,
}

thread_local! {
    static RUNS: RefCell<HashMap<String, Run>> = RefCell::new(HashMap::new());
}

/// What a successful project round means for a replay waiting on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ack {
    /// The server holds the replayed changes: mark it.
    Confirmed,
    /// The project no longer holds them (replaced after a refusal): roll back.
    RolledBack,
    /// Not yet known (something sent since is unconfirmed, or the book is not open).
    Wait,
}

/// `contains`: whether the open project still holds the replay's changes (`None`: not
/// open). `all_sent`: whether the round confirmed everything this device had sent.
pub(crate) fn ack(contains: Option<bool>, all_sent: bool) -> Ack {
    match contains {
        Some(false) => Ack::RolledBack,
        Some(true) if all_sent => Ack::Confirmed,
        _ => Ack::Wait,
    }
}

/// A project round for `book_id` ended well (`all_sent`: nothing this device has is
/// unconfirmed). Starts this session's replay the first time; confirms a waiting one.
pub fn project_synced(book_id: &str, all_sent: bool) {
    if crate::local_book::open_project_id().as_deref() != Some(book_id) {
        return;
    }
    let run = RUNS.with(|r| r.borrow().get(book_id).cloned());
    match run {
        None => start(book_id, all_sent),
        Some(Run::Awaiting(waiting)) => {
            let contains = crate::local_book::project_contains(book_id, &waiting.project_heads);
            match ack(contains, all_sent) {
                Ack::Confirmed => {
                    lock::release(book_id, &waiting.token);
                    set(book_id, Run::Over);
                    mark(book_id, waiting.book_heads);
                }
                Ack::RolledBack => rolled_back(book_id, &waiting.token),
                Ack::Wait => {}
            }
        }
        Some(Run::Running { .. } | Run::Over) => {}
    }
}

/// The open project was replaced by the server's copy (a refusal). A replay still
/// waiting for the server's word went with it: roll it back.
pub fn project_replaced(book_id: &str) {
    let waiting = RUNS.with(|r| match r.borrow().get(book_id) {
        Some(Run::Awaiting(w)) => Some(w.token.clone()),
        _ => None,
    });
    if let Some(token) = waiting {
        rolled_back(book_id, &token);
    }
}

fn rolled_back(book_id: &str, token: &str) {
    log::warn!("replay book:{book_id}: the server refused the replayed changes; not marked");
    lock::release(book_id, token);
    set(book_id, Run::Over);
    let book = book_id.to_string();
    spawn(async move { forget_applied(&book).await });
}

async fn forget_applied(book_id: &str) {
    if let Err(e) = crate::local_store::forget_applied_replay(book_id).await {
        log::warn!("replay book:{book_id}: could not forget the applied replay: {e}");
    }
}

/// What an earlier session's applied replay ([`AppliedReplay`]) means for this one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Resume {
    /// There is none, or the project does not hold it (it never landed, or was replaced
    /// after a refusal): replay as if it had not been made.
    Replay,
    /// It is in the project, which this round confirmed: these `book:` heads are replayed.
    Confirmed(Vec<String>),
    /// It is in the project, but not all of that is confirmed: wait, as the session that
    /// applied it did.
    Await(Vec<ChangeHash>, Vec<String>),
    /// The book closed meanwhile: later.
    Later,
}

fn resume(
    applied: Option<AppliedReplay>,
    contains: impl FnOnce(&[ChangeHash]) -> Option<bool>,
    all_sent: bool,
) -> Resume {
    let Some(applied) = applied else { return Resume::Replay };
    let Some(heads) = applied.heads() else { return Resume::Replay };
    match contains(&heads) {
        None => Resume::Later,
        Some(false) => Resume::Replay,
        Some(true) if all_sent => Resume::Confirmed(applied.book_heads),
        Some(true) => Resume::Await(heads, applied.book_heads),
    }
}

impl AppliedReplay {
    /// The project heads, if every one parses (and there is one: no heads prove nothing).
    fn heads(&self) -> Option<Vec<ChangeHash>> {
        let heads: Option<Vec<ChangeHash>> =
            self.project_heads.iter().map(|h| h.parse().ok()).collect();
        heads.filter(|heads| !heads.is_empty())
    }
}

/// The server holds `delivered`, a project sent while its book was closed (`sync.rs`,
/// "Delivering a closed book's project"). If a replay this device applied is in it, that
/// replay is done: mark it now, as [`project_synced`] does for an open book. Left for the
/// next open, it would be made again over what other devices have done meanwhile.
pub(crate) async fn delivered_closed(book_id: &str, delivered: &plotweb_crdt::project::Project) {
    let applied = match crate::local_store::applied_replay(book_id).await {
        Ok(Some(applied)) => applied,
        Ok(None) => return,
        Err(e) => {
            log::warn!("replay book:{book_id}: the applied replay cannot be read: {e}");
            return;
        }
    };
    let held = applied
        .heads()
        .is_some_and(|heads| heads.iter().all(|h| delivered.doc().get_change_by_hash(h).is_some()));
    if !held {
        return;
    }
    // This session may be the one that applied it, its book left before the round.
    let waiting = RUNS.with(|r| match r.borrow().get(book_id) {
        Some(Run::Awaiting(w)) => Some(w.token.clone()),
        _ => None,
    });
    if let Some(token) = waiting {
        lock::release(book_id, &token);
        set(book_id, Run::Over);
    }
    log::info!("replay book:{book_id}: delivered with the book closed");
    mark_now(book_id, &applied.book_heads).await;
}

fn set(book_id: &str, run: Run) {
    RUNS.with(|r| r.borrow_mut().insert(book_id.to_string(), run));
}

/// End this session's attempt: `retry` lets the next successful round try again
/// (something transient), else it waits for the next session.
fn give_up(book_id: &str, token: &str, retry: bool) {
    lock::release(book_id, token);
    RUNS.with(|r| {
        let mut map = r.borrow_mut();
        if retry {
            map.remove(book_id);
        } else {
            map.insert(book_id.to_string(), Run::Over);
        }
    });
}

/// Replay `book_id`'s left-over `book:` work into its open project, if there is any.
///
/// `all_sent`: the round that started this confirmed everything the project holds here.
fn start(book_id: &str, all_sent: bool) {
    let token = uuid::Uuid::new_v4().to_string();
    if !lock::acquire(book_id, &token) {
        log::info!("replay book:{book_id}: another tab is replaying this book; later");
        return;
    }
    set(book_id, Run::Running { token: token.clone() });
    let book_id = book_id.to_string();
    spawn(async move {
        let label = format!("book:{book_id}");
        let ds = match DocStore::open(&label).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("replay {label}: {e}");
                return give_up(&book_id, &token, false);
            }
        };
        let local = match ds.load().await {
            Ok(Some(persisted)) => match AutoCommit::load(&persisted.snapshot) {
                Ok(mut doc) => {
                    for delta in &persisted.deltas {
                        let _ = doc.load_incremental(delta);
                    }
                    doc
                }
                Err(e) => {
                    log::warn!("replay {label}: this device's copy does not load: {e}");
                    return give_up(&book_id, &token, false);
                }
            },
            // Never opened here as a book: nothing to replay.
            Ok(None) => return give_up(&book_id, &token, false),
            Err(e) => {
                log::warn!("replay {label}: {e}");
                return give_up(&book_id, &token, false);
            }
        };
        // Read under the lease: another tab may have just finished.
        let replayed = match crate::local_store::replayed_heads(&book_id).await {
            Ok(r) => r,
            Err(e) => {
                // Without the marker a replay could run twice: wait for a readable one.
                log::warn!("replay {label}: the replay marker cannot be read: {e}");
                return give_up(&book_id, &token, false);
            }
        };
        let applied = match crate::local_store::applied_replay(&book_id).await {
            Ok(applied) => applied,
            Err(e) => {
                log::warn!("replay {label}: the applied replay cannot be read: {e}");
                return give_up(&book_id, &token, false);
            }
        };
        // Edits made while the store was read are not what that round confirmed, but they
        // are not the replay either: it was in the project before this session began.
        let contains = |h: &[ChangeHash]| crate::local_book::project_contains(&book_id, h);
        let replayed = match resume(applied, contains, all_sent) {
            Resume::Replay => replayed,
            Resume::Confirmed(book_heads) => {
                log::info!("replay {label}: an earlier session's replay has landed");
                mark_now(&book_id, &book_heads).await;
                Some(book_heads)
            }
            Resume::Await(project_heads, book_heads) => {
                let waiting = Awaiting { token, project_heads, book_heads };
                return set(&book_id, Run::Awaiting(waiting));
            }
            Resume::Later => return give_up(&book_id, &token, true),
        };
        let heads = heads_of(&local);
        if replayed.as_ref() == Some(&heads) {
            settle_unsent(&book_id);
            return give_up(&book_id, &token, false);
        }
        let replayed: Option<Vec<ChangeHash>> =
            replayed.map(|r| r.iter().filter_map(|h| h.parse().ok()).collect());
        let url = format!("/api/books/{book_id}/sync/frozen-book");
        crate::api::get_bytes(&url, move |result| match result {
            Ok(Some(bytes)) => match AutoCommit::load(&bytes) {
                Ok(frozen) => replay(&book_id, &token, &local, &frozen, replayed, heads),
                Err(e) => {
                    log::warn!("replay {label}: the frozen copy does not load: {e}");
                    give_up(&book_id, &token, false);
                }
            },
            // The server holds no `book:` document for it: nothing this device did can
            // be told apart from it, and nothing was ever synced through one.
            Ok(None) => {
                log::info!("replay {label}: the server has no frozen copy; nothing to replay");
                give_up(&book_id, &token, false);
            }
            Err(e) if e.status == 426 => {
                crate::sync::hold_book_for_rest(&book_id, &e.message);
                give_up(&book_id, &token, false);
            }
            // Offline again, or a server hiccup: the next good round tries again.
            Err(e) => {
                log::info!("replay {label}: frozen copy unavailable ({}); later", e.status);
                give_up(&book_id, &token, true);
            }
        });
    });
}

fn heads_of(doc: &AutoCommit) -> Vec<String> {
    let mut heads: Vec<String> = doc.clone().get_heads().iter().map(ToString::to_string).collect();
    heads.sort();
    heads
}

fn replay(
    book_id: &str,
    token: &str,
    local: &AutoCommit,
    frozen: &AutoCommit,
    replayed: Option<Vec<ChangeHash>>,
    heads: Vec<String>,
) {
    let label = format!("book:{book_id}");
    match local_work(local, frozen, replayed.as_deref()) {
        Ok(None) => {
            // Nothing for the project to carry: the marker can go now.
            log::info!("replay {label}: nothing unsent");
            give_up(book_id, token, false);
            mark(book_id, heads);
        }
        Err(e) => {
            log::info!("replay {label}: not replayed: {e}");
            if crate::sync::label_has_unsent(&label) {
                // Unreadable as work against the frozen copy now, and so on every later
                // try: set aside once (P7b) rather than say "kept" every session.
                set_aside(book_id, token, local, heads, &e.to_string());
            } else {
                give_up(book_id, token, false);
            }
        }
        Ok(Some((base, ours))) => {
            let (Some(theirs), Some(existing)) = (
                crate::local_book::project_view(book_id),
                crate::local_book::project_node_ids(book_id),
            ) else {
                return give_up(book_id, token, true);
            };
            // The legacy replay carries a flat book's work into a flat project. One that
            // is no longer flat (nested by the binder, or by a newer device) refuses every
            // legacy edit, now and on every later try: set the device's copy aside once
            // instead (phase P, P7b), where the rescue viewer shows it.
            if crate::local_book::project_is_flat(book_id) == Some(false) {
                return set_aside(book_id, token, local, heads, "the project is no longer a flat book");
            }
            let mut plan = replay_plan(&base, &ours, &theirs);
            let mut left_out = std::mem::take(&mut plan.conflicts);
            left_out.extend(crate::local_book::skip_existing_adds(&existing, &theirs, &mut plan.after));
            let applied = if plan.after == theirs {
                Ok(false)
            } else {
                crate::local_book::apply_to_project(book_id, &theirs, &plan.after)
            };
            match applied {
                Ok(changed) => {
                    log::info!(
                        "replay {label}: {} ({} item(s) left out)",
                        if changed { "replayed" } else { "nothing left to apply" },
                        left_out.len()
                    );
                    for c in &left_out {
                        log::info!("replay {label}: left out: {c}");
                    }
                    if let Some(first) = left_out.first() {
                        let more = match left_out.len() {
                            1 => String::new(),
                            n => format!(" (and {} more)", n - 1),
                        };
                        crate::local_book::notice(format!(
                            "Some changes made on this device before the update were not carried \
                             over: {first}{more}. Your old copy stays on this device."
                        ));
                    }
                    match crate::local_book::project_heads(book_id).filter(|_| changed) {
                        // Marked only once the server holds it (`project_synced`).
                        Some(project_heads) => {
                            // And durably, for a session that ends before that.
                            let applied = AppliedReplay {
                                project_heads: project_heads.iter().map(ToString::to_string).collect(),
                                book_heads: heads.clone(),
                            };
                            let book = book_id.to_string();
                            spawn(async move {
                                if let Err(e) =
                                    crate::local_store::remember_applied_replay(&book, &applied).await
                                {
                                    log::warn!("replay book:{book}: could not note the applied replay: {e}");
                                }
                            });
                            set(
                                book_id,
                                Run::Awaiting(Awaiting {
                                    token: token.to_string(),
                                    project_heads,
                                    book_heads: heads,
                                }),
                            );
                        }
                        // Nothing was written: nothing to wait for.
                        None => {
                            give_up(book_id, token, false);
                            mark(book_id, heads);
                        }
                    }
                }
                // A refusal now is a refusal on every later try (the replay plans against
                // the project as it stands): set the copy aside, once, never "tried again".
                Err(why) => set_aside(book_id, token, local, heads, &why),
            }
        }
    }
}

/// End a replay that cannot be made (phase P, P7b): keep this device's whole `book:`
/// copy as a rescued copy (the rescue viewer shows it as the chapters and notes it
/// held), say so once, and record the replay as done, so it is not tried again every
/// session. If the copy cannot be kept, nothing is recorded: the next session tries
/// again rather than lose it.
fn set_aside(book_id: &str, token: &str, local: &AutoCommit, heads: Vec<String>, why: &str) {
    let label = format!("book:{book_id}");
    log::warn!("replay {label}: not replayed ({why}); setting this device's copy aside");
    give_up(book_id, token, false);
    let bytes = local.clone().save();
    let book = book_id.to_string();
    spawn(async move {
        match crate::local_store::preserve_local_bytes(&format!("book:{book}"), &bytes).await {
            Ok(_) => {
                crate::local_book::notice(
                    "Changes this device made to this project's chapters or notes before the \
                     update could not be carried over (the project has changed shape since). \
                     They are kept on this device as a saved copy you can open and copy from.",
                );
                mark(&book, heads);
            }
            Err(e) => log::warn!("replay book:{book}: could not keep this device's copy: {e}"),
        }
    });
}

/// Record the replay and clear the `book:` document's unsent marker: what it held has
/// reached the server through the project.
fn mark(book_id: &str, heads: Vec<String>) {
    let book = book_id.to_string();
    spawn(async move { mark_now(&book, &heads).await });
}

async fn mark_now(book_id: &str, heads: &[String]) {
    if let Err(e) = crate::local_store::remember_replayed(book_id, heads).await {
        log::warn!("replay book:{book_id}: could not record the replay: {e}");
        return;
    }
    forget_applied(book_id).await;
    settle_unsent(book_id);
}

fn settle_unsent(book_id: &str) {
    crate::sync::forget_unsent_label(&format!("book:{book_id}"));
}

/// The cross-tab lease. Best effort (`localStorage` has no compare-and-set: write, then
/// read back); a lost race costs at most a second replay, which adds nothing.
#[cfg(target_arch = "wasm32")]
mod lock {
    use super::LOCK_TTL_MS;

    fn storage() -> Option<web_sys::Storage> {
        crate::platform::window()?.local_storage().ok().flatten()
    }

    fn key(book_id: &str) -> String {
        format!("plotweb_replay_lock/{book_id}")
    }

    pub fn acquire(book_id: &str, token: &str) -> bool {
        let Some(storage) = storage() else { return true };
        let now = js_sys::Date::now();
        if let Ok(Some(held)) = storage.get_item(&key(book_id))
            && super::held_by_other(&held, token, now)
        {
            return false;
        }
        let _ = storage.set_item(&key(book_id), &format!("{token} {}", now + LOCK_TTL_MS));
        storage
            .get_item(&key(book_id))
            .ok()
            .flatten()
            .is_some_and(|v| v.split_once(' ').is_some_and(|(owner, _)| owner == token))
    }

    pub fn release(book_id: &str, token: &str) {
        let Some(storage) = storage() else { return };
        if let Ok(Some(held)) = storage.get_item(&key(book_id))
            && held.split_once(' ').is_some_and(|(owner, _)| owner == token)
        {
            let _ = storage.remove_item(&key(book_id));
        }
    }
}

/// One process, one thread: [`RUNS`] already keeps the replay single flight.
#[cfg(not(target_arch = "wasm32"))]
mod lock {
    pub fn acquire(_book_id: &str, _token: &str) -> bool {
        true
    }
    pub fn release(_book_id: &str, _token: &str) {}
}

/// Whether a stored lease (`"{token} {expires_ms}"`) belongs to someone else and has
/// not expired. An unreadable lease is no lease.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn held_by_other(held: &str, token: &str, now_ms: f64) -> bool {
    match held.split_once(' ') {
        Some((owner, expires)) => {
            owner != token && expires.parse::<f64>().is_ok_and(|expires| expires > now_ms)
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replay_is_marked_only_once_the_server_holds_it() {
        // Still in the project, everything confirmed: marked.
        assert_eq!(ack(Some(true), true), Ack::Confirmed);
        // Something sent since is unconfirmed: wait for a round that confirms it.
        assert_eq!(ack(Some(true), false), Ack::Wait);
        // The project was replaced after a refusal: rolled back, never marked.
        assert_eq!(ack(Some(false), true), Ack::RolledBack);
        assert_eq!(ack(Some(false), false), Ack::RolledBack);
        // The book closed: nothing is known.
        assert_eq!(ack(None, true), Ack::Wait);
    }

    /// What an earlier session's replay, applied but never seen confirmed, means now.
    #[test]
    fn an_applied_replay_is_settled_from_the_project_not_made_again() {
        use automerge::transaction::Transactable as _;
        let mut doc = AutoCommit::new();
        doc.put(automerge::ROOT, "k", 1).unwrap();
        let heads = doc.get_heads();
        let applied = AppliedReplay {
            project_heads: heads.iter().map(ToString::to_string).collect(),
            book_heads: vec!["b1".into()],
        };
        let some = || Some(applied.clone());
        let book = || vec!["b1".to_string()];
        // In the project and confirmed (a courier sent it, or this round did).
        assert_eq!(resume(some(), |h| Some(h == heads), true), Resume::Confirmed(book()));
        assert_eq!(resume(some(), |_| Some(true), false), Resume::Await(heads.clone(), book()));
        // It never landed, or a refusal replaced the project: replayed afresh.
        assert_eq!(resume(some(), |_| Some(false), true), Resume::Replay);
        assert_eq!(resume(some(), |_| None, true), Resume::Later);
        assert_eq!(resume(None, |_| Some(true), true), Resume::Replay);
        // Heads that prove nothing are no proof.
        for project_heads in [vec![], vec!["garbage".to_string()]] {
            let unreadable = AppliedReplay { project_heads, book_heads: book() };
            assert_eq!(resume(Some(unreadable), |_| Some(true), true), Resume::Replay);
        }
    }

    #[test]
    fn a_lease_held_by_another_tab_blocks_until_it_expires() {
        assert!(held_by_other("tab-a 2000", "tab-b", 1000.0));
        assert!(!held_by_other("tab-a 2000", "tab-b", 3000.0), "expired");
        assert!(!held_by_other("tab-b 2000", "tab-b", 1000.0), "our own");
        assert!(!held_by_other("garbage", "tab-b", 1000.0), "unreadable is no lease");
    }
}
