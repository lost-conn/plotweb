//! The export sheet's button.
//!
//! The server makes the file from what it holds, so this device's unsent work in what is
//! exported (its project, and the bodies of the chosen sections) is sent first and waited
//! for (`send_first`), as for a duplicate; if it cannot be, nothing is exported and the
//! sheet says why. An export of only some chapters waits for those alone.

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::api;
use crate::binder_model::{self, SendFor};
use crate::store::AppStore;

use super::send_first::{Refusal, SendFirst};
use super::state::BookState;

const OFFLINE: &str = "Exporting needs a connection. Try again when you are back online.";

/// What the sheet offers, by the name the open manuscript gives its top level.
pub(super) fn unit(state: BookState, store: AppStore) -> String {
    let root = super::open_ms::current(state, store).unwrap_or_default();
    super::beta_links::unit_of(store, &root)
}

pub(super) fn start(state: BookState, store: AppStore) {
    // One file at a time.
    if state.export_loading.get() {
        return;
    }
    // What was typed just now is in the file too.
    super::flush::flush_all(state, store);
    let sel = state.export_selected.get();
    let bid = state.bid_signal.get();
    let fmt = state.export_format.get();
    let root = super::open_ms::current(state, store);
    let offered = crate::local_book::export_choices(&bid, &store.chapters.get(), root.as_deref());
    let chosen: Vec<String> = offered.iter().filter(|c| sel.contains(&c.id)).map(|c| c.id.clone()).collect();
    if chosen.is_empty() {
        state.export_error.set(Some(format!("Select at least one {}.", unit(state, store))));
        return;
    }
    // Named only when the project has several (P9c, §5.3).
    let ms = super::open_ms::query(super::open_ms::param(state, store).as_deref(), '&');
    // Whole book → omit the chapters param entirely.
    let whole = chosen.len() == offered.len();
    let url = if whole {
        format!("/api/books/{bid}/export?format={fmt}{ms}")
    } else {
        format!("/api/books/{bid}/export?format={fmt}&chapters={}{ms}", chosen.join(","))
    };
    let run = state.export_run.get() + 1;
    state.export_run.set(run);
    state.export_loading.set(true);
    state.export_sending.set(false);
    state.export_error.set(None);
    state.export_saved.set(None);

    let root = root.unwrap_or_default();
    let wanted = {
        let (book, root) = (bid.clone(), root.clone());
        move || {
            crate::local_book::with_open_project(&book, |p| {
                let chosen = (!whole).then_some(chosen.as_slice());
                let mut docs = binder_model::export_docs(&p.tree(), &root, chosen);
                docs.insert(format!("project:{book}"));
                docs
            })
            // No project here (the book is read-only): its text alone.
            .unwrap_or_else(|| chosen.iter().map(|id| format!("chapter:{id}")).collect::<BTreeSet<_>>())
        }
    };
    let still = move || state.live() && state.show_export_modal.get() && state.export_run.get() == run;
    SendFirst {
        what: SendFor::Export,
        book: bid,
        root,
        wanted: Rc::new(wanted),
        still: Rc::new(still),
        waiting: Rc::new(move || state.export_sending.set(true)),
    }
    .run(move |sent| {
        state.export_sending.set(false);
        if let Err(refusal) = sent {
            state.export_loading.set(false);
            state.export_error.set(Some(match refusal {
                Refusal::Offline => OFFLINE.to_string(),
                Refusal::Other(why) => why,
            }));
            return;
        }
        api::save_file(&url, &format!("manuscript.{fmt}"), move |saved| {
            if !state.live() {
                return;
            }
            state.export_loading.set(false);
            match saved {
                // The browser shows its own download.
                Ok(None) => state.show_export_modal.set(false),
                Ok(Some(path)) => state.export_saved.set(Some(path)),
                Err(e) => state.export_error.set(Some(e.message)),
            }
        });
    });
}
