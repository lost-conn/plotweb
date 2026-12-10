//! The legacy replay, client side (phase P, P3, decision 2).
//!
//! A device that edited a book's structure while the book was on `book:` — offline, or
//! held by the P0 upgrade gate — keeps that work in its local `book:{id}` document. When
//! the book later opens as a project (`crate::local_book`'s project mode), the work is
//! carried into the project once:
//!
//! 1. **Diff basis: the server's frozen `book:`** (`GET …/sync/frozen-book`), the last
//!    state of `book:` the server acknowledged — nothing writes it after the project is
//!    seeded. Whatever the device's copy holds beyond it is the device's own unsent work
//!    (`plotweb_crdt::project::local_work`). The device's copy alone could not say this:
//!    it has no record of which of its changes ever reached the server.
//! 2. **Delivery: a local legacy edit** on the device's project copy
//!    (`plotweb_crdt::project::replay_plan` three-way merge, then
//!    `local_book::apply_to_project`), the same path as every P3 structure edit: one
//!    atomic change under the P1 rules, persisted on this device first and pushed by
//!    the normal project sync (whose server-side checks it passes like any other).
//!    Going through REST instead would have meant one request per change, each able to
//!    fail half-way, and none of it possible offline once the frozen copy is known.
//! 3. **Idempotence: `_replayed/book:{id}`** records the `book:` heads replayed, written
//!    only once the project write is durable. A later replay starts from there, so
//!    nothing is replayed twice; a `book:` that has not moved since is not even
//!    fetched against.
//! 4. **Conflicts** (the same thing changed elsewhere too) keep the project's version;
//!    the rest still lands, and one line says what did not. A replay that cannot be
//!    applied at all is not marked: nothing changes, it is tried again next time, and
//!    one line says so. The old `book:` document is never deleted either way.
//!
//! Bodies need nothing here: they are the same `chapter:` / `note:` documents before and
//! after, delivered by the sync engine's unsent-body delivery (a new chapter's body
//! waits for the project push that makes it a member, then goes).

use automerge::{AutoCommit, ChangeHash};
use plotweb_crdt::project::{local_work, replay_plan};

use crate::local_store::{DocStore, spawn};

/// Replay `book_id`'s left-over `book:` work into its open project, if there is any.
/// Fire and forget; safe to call on every open.
pub fn start(book_id: &str) {
    let book_id = book_id.to_string();
    spawn(async move {
        let label = format!("book:{book_id}");
        let ds = match DocStore::open(&label).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("replay {label}: {e}");
                return;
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
                    return;
                }
            },
            // Never opened here as a book: nothing to replay.
            Ok(None) => return,
            Err(e) => {
                log::warn!("replay {label}: {e}");
                return;
            }
        };
        let replayed = match crate::local_store::replayed_heads(&book_id).await {
            Ok(r) => r,
            Err(e) => {
                // Without the marker a replay could run twice: wait for a readable one.
                log::warn!("replay {label}: the replay marker cannot be read: {e}");
                return;
            }
        };
        let heads = heads_of(&local);
        if replayed.as_ref() == Some(&heads) {
            settle_unsent(&book_id);
            return;
        }
        let replayed: Option<Vec<ChangeHash>> = replayed.map(|r| r.iter().filter_map(|h| h.parse().ok()).collect());
        let url = format!("/api/books/{book_id}/sync/frozen-book");
        crate::api::get_bytes(&url, move |result| match result {
            Ok(Some(bytes)) => match AutoCommit::load(&bytes) {
                Ok(frozen) => replay(&book_id, &local, &frozen, replayed, heads),
                Err(e) => log::warn!("replay {label}: the frozen copy does not load: {e}"),
            },
            // The server holds no `book:` document for it: nothing this device did can
            // be told apart from it, and nothing was ever synced through one.
            Ok(None) => log::info!("replay {label}: the server has no frozen copy; nothing to replay"),
            Err(e) if e.status == 426 => crate::sync::hold_book_for_rest(&book_id, &e.message),
            // Offline, or the book is not a project after all: try again next open.
            Err(e) => log::info!("replay {label}: frozen copy unavailable ({}); later", e.status),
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
    local: &AutoCommit,
    frozen: &AutoCommit,
    replayed: Option<Vec<ChangeHash>>,
    heads: Vec<String>,
) {
    let label = format!("book:{book_id}");
    match local_work(local, frozen, replayed.as_deref()) {
        Ok(None) => {
            log::info!("replay {label}: nothing unsent");
            mark(book_id, heads);
        }
        Err(e) => {
            log::info!("replay {label}: not replayed: {e}");
            if crate::sync::label_has_unsent(&label) {
                crate::local_book::notice(
                    "Changes this device made to this book's chapters or notes before the \
                     update could not be carried over; they are kept on this device.",
                );
            }
        }
        Ok(Some((base, ours))) => {
            let Some(theirs) = crate::local_book::project_view(book_id) else {
                return;
            };
            let plan = replay_plan(&base, &ours, &theirs);
            let applied = if plan.after == theirs {
                Ok(false)
            } else {
                crate::local_book::apply_to_project(book_id, &theirs, &plan.after)
            };
            match applied {
                Ok(changed) => {
                    log::info!(
                        "replay {label}: {} ({} conflict(s))",
                        if changed { "replayed" } else { "nothing left to apply" },
                        plan.conflicts.len()
                    );
                    for c in &plan.conflicts {
                        log::info!("replay {label}: kept the other version: {c}");
                    }
                    if let Some(first) = plan.conflicts.first() {
                        let more = match plan.conflicts.len() {
                            1 => String::new(),
                            n => format!(" (and {} more)", n - 1),
                        };
                        crate::local_book::notice(format!(
                            "Some changes made on this device before the update were also made \
                             elsewhere, so the other version was kept: {first}{more}. Your old copy \
                             stays on this device."
                        ));
                    }
                    // Only once the project write is durable here: a marker that landed
                    // first would skip the replay for good if the write were lost.
                    let book = book_id.to_string();
                    crate::local_book::on_settled(book_id, move || mark(&book, heads));
                }
                Err(why) => {
                    log::warn!("replay {label}: refused: {why}");
                    crate::local_book::notice(
                        "Changes this device made to this book's chapters or notes before the \
                         update could not be replayed (the book changed elsewhere); they are \
                         kept on this device and will be tried again.",
                    );
                }
            }
        }
    }
}

/// Record the replay and clear the `book:` document's unsent marker: what it held has
/// been carried over (and the project's own marker now tracks its delivery).
fn mark(book_id: &str, heads: Vec<String>) {
    let book = book_id.to_string();
    spawn(async move {
        if let Err(e) = crate::local_store::remember_replayed(&book, &heads).await {
            log::warn!("replay book:{book}: could not record the replay: {e}");
            return;
        }
        settle_unsent(&book);
    });
}

fn settle_unsent(book_id: &str) {
    crate::sync::forget_unsent_label(&format!("book:{book_id}"));
}
