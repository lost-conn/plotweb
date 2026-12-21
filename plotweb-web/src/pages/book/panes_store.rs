//! Where this device keeps a project's pane layout (phase P, P10b;
//! `docs/phase-p10-panes.md` §2.3, §2.4).
//!
//! One record per project and device: `localStorage["plotweb_panes/{book}"]` on the web,
//! the same key in the device's local store on the desktop, the layout as
//! `panes_model::Layout::to_json` writes it (format `v1`). Per device, never synced.
//!
//! **With "Split panes" off** (`crate::panes_settings`) the page opens as it always has, one
//! pane on the manuscript view, and the record is not applied, only kept. **With it on**
//! (P10c) the record is the page's layout: [`super::stage`] puts it up once the binder is
//! here to check what it names. Either way:
//!
//! - it is read as the page opens and repaired ([`decide`]); a record this build cannot
//!   read, or one from a later format, is **set aside** under `….unread` (kept, never
//!   overwritten) and a fresh one written;
//! - a readable record this page does not show is **left as it is**, and nothing is written
//!   over it this session: several panes with the switch off (they come back with it);
//!   with it on every readable record is the page's (columns since P10c, panes stacked in
//!   them since P10d; a P10c build left a stacked record alone, so one written here survives
//!   a downgrade);
//! - otherwise the page's layout is written a moment after it changes
//!   ([`save_soon`], 500ms) and when the page is hidden or left ([`save_now`]);
//! - and every write first reads what is stored again ([`over`]): a record written since
//!   by a later build (another tab, or this one before a reload) is never written over,
//!   and an unchanged one is not written again.

use crate::panes_model::{Layout, Stored};

use super::state::BookState;

/// The key the layout of `book` is kept under on this device.
pub(super) fn key(book: &str) -> String {
    format!("plotweb_panes/{book}")
}

/// Where a record this build cannot read is kept.
fn unread_key(book: &str) -> String {
    format!("plotweb_panes/{book}.unread")
}

/// Whether the page may write its layout over the stored record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Writes {
    /// The record has not been read yet: nothing is written before it is.
    NotRead,
    /// Write the page's layout.
    Allowed,
    /// A later build's layout is stored: left as it is.
    Held,
}

/// What reading the stored record comes to.
#[derive(Debug, PartialEq)]
pub(super) enum Loaded {
    /// Nothing stored, or a layout this page can show (repaired; its repairs listed): the
    /// page's to write.
    Ours(Option<Layout>, usize),
    /// One this page does not show (several panes with the switch off): left alone.
    Newer(Layout),
    /// Unreadable, or a later format: kept aside, a fresh record written.
    SetAside,
}

/// Read a stored record (`None`: nothing stored) for a page with split panes on or off
/// (`split`). Pure, for the host tests.
pub(super) fn decide(stored: Option<&str>, split: bool) -> Loaded {
    let Some(text) = stored.filter(|t| !t.trim().is_empty()) else {
        return Loaded::Ours(None, 0);
    };
    match Layout::from_json(text) {
        Stored::SetAside => Loaded::SetAside,
        Stored::Layout(mut layout) => {
            // Only the record's own shape is checked here (caps, ids, a view named twice):
            // what its views name is checked once it is put up (`stage::apply_wanted`).
            let repairs = layout.repair(|_| None).len();
            let shown = split || layout.pane_count() == 1;
            if !shown {
                Loaded::Newer(layout)
            } else {
                Loaded::Ours(Some(layout), repairs)
            }
        }
    }
}

/// What a write of `ours` does with what is stored now (`stored`).
#[derive(Debug, PartialEq)]
pub(super) enum Over {
    /// Write it.
    Write,
    /// The stored record is this one already: nothing to write.
    Same,
    /// Panes this page does not show are stored ([`Loaded::Newer`]): leave them, and write
    /// nothing more.
    Hold,
    /// Unreadable or a later format: keep it aside, then write.
    SetAsideThenWrite,
}

/// Decide a write ([`Over`]). Pure, for the host tests.
pub(super) fn over(stored: Option<&str>, ours: &str, split: bool) -> Over {
    if stored == Some(ours) {
        return Over::Same;
    }
    match decide(stored, split) {
        Loaded::Ours(..) => Over::Write,
        Loaded::Newer(_) => Over::Hold,
        Loaded::SetAside => Over::SetAsideThenWrite,
    }
}

/// Read the record as the page opens (§2.4).
pub(super) fn restore(state: BookState) {
    let book = state.bid_signal.get();
    #[cfg(target_arch = "wasm32")]
    {
        let storage = crate::platform::window().and_then(|w| w.local_storage().ok().flatten());
        let stored = storage.as_ref().and_then(|s| s.get_item(&key(&book)).ok().flatten());
        settle(state, &book, stored);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let stored = match crate::local_store::backend().await {
            Ok(backend) => match backend.get(&key(&book)).await {
                Ok(bytes) => bytes.map(|b| String::from_utf8_lossy(&b).into_owned()),
                Err(e) => {
                    log::warn!("panes: could not read the layout of {book}: {e}");
                    return;
                }
            },
            Err(_) => return,
        };
        if state.live() {
            settle(state, &book, stored);
        }
    });
}

fn settle(state: BookState, book: &str, stored: Option<String>) {
    match decide(stored.as_deref(), state.split) {
        Loaded::Ours(layout, repairs) => {
            if repairs > 0 {
                log::info!("panes: the stored layout of {book} needed {repairs} repair(s)");
            }
            // Put up before anything is written over it (`stage::apply_wanted`, which then
            // allows the writes).
            if state.split && layout.is_some() {
                state.layout_wanted.set(layout);
                return;
            }
            state.layout_writes.set(Writes::Allowed);
            save_soon(state);
        }
        Loaded::Newer(layout) => {
            log::info!("panes: {book} has a layout of {} panes not shown here; kept, not written over", layout.pane_count());
            state.layout_writes.set(Writes::Held);
        }
        Loaded::SetAside => {
            log::warn!("panes: the stored layout of {book} cannot be read here; kept aside");
            if let Some(text) = stored {
                put(&unread_key(book), &text);
            }
            state.layout_writes.set(Writes::Allowed);
            save_soon(state);
        }
    }
}

/// The layout changed: write it a moment from now (500ms after the last change).
pub(super) fn save_soon(state: BookState) {
    if state.layout_writes.get() != Writes::Allowed {
        return;
    }
    if let Some(h) = state.layout_timer.get() {
        rinch_core::clear_timeout(h);
    }
    state.layout_timer.set(Some(rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(500, move || {
            if state.live() {
                state.layout_timer.set(None);
                save_now(state);
            }
        })
    })));
}

/// Write the layout now (the page is being hidden or left).
pub(super) fn save_now(state: BookState) {
    if let Some(h) = state.layout_timer.get() {
        rinch_core::clear_timeout(h);
        state.layout_timer.set(None);
    }
    if state.layout_writes.get() != Writes::Allowed {
        return;
    }
    let text = state.layout.with(|l| l.to_json());
    let book = state.bid_signal.get();
    #[cfg(target_arch = "wasm32")]
    {
        let storage = crate::platform::window().and_then(|w| w.local_storage().ok().flatten());
        let stored = storage.as_ref().and_then(|s| s.get_item(&key(&book)).ok().flatten());
        write_over(state, &book, stored, &text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        let stored = match backend.get(&key(&book)).await {
            Ok(bytes) => bytes.map(|b| String::from_utf8_lossy(&b).into_owned()),
            Err(e) => {
                log::warn!("panes: could not read the layout of {book} before writing it: {e}");
                return;
            }
        };
        write_over(state, &book, stored, &text);
    });
}

fn write_over(state: BookState, book: &str, stored: Option<String>, text: &str) {
    match over(stored.as_deref(), text, state.split) {
        Over::Same => {}
        Over::Write => put(&key(book), text),
        Over::Hold => {
            log::info!("panes: {book} now has a layout of panes not shown here; kept, not written over");
            if state.live() {
                state.layout_writes.set(Writes::Held);
            }
        }
        Over::SetAsideThenWrite => {
            log::warn!("panes: the stored layout of {book} cannot be read here; kept aside");
            if let Some(stored) = stored {
                put(&unread_key(book), &stored);
            }
            put(&key(book), text);
        }
    }
}

fn put(key: &str, text: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(key, text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (key, text) = (key.to_string(), text.to_string());
        crate::local_store::spawn(async move {
            let Ok(backend) = crate::local_store::backend().await else { return };
            if let Err(e) = backend.put(&key, text.as_bytes()).await {
                log::warn!("panes: could not keep the layout: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes_model::{Placement, View};

    #[test]
    fn nothing_stored_is_ours_to_write() {
        for split in [false, true] {
            assert_eq!(decide(None, split), Loaded::Ours(None, 0));
            assert_eq!(decide(Some("  "), split), Loaded::Ours(None, 0));
        }
    }

    #[test]
    fn a_one_pane_record_is_ours_and_repaired() {
        let layout = Layout::single(View::Timeline);
        match decide(Some(&layout.to_json()), false) {
            Loaded::Ours(Some(read), 0) => assert_eq!(read, layout),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn several_panes_are_left_alone_only_with_the_switch_off() {
        let mut layout = Layout::single(View::Manuscript(None));
        let first = layout.focus;
        assert!(matches!(layout.open(View::Timeline, Placement::Right(first)), crate::panes_model::Opened::Placed(_)));
        assert!(matches!(decide(Some(&layout.to_json()), false), Loaded::Newer(_)));
        // With the switch on they are the page's own, put up and written.
        assert_eq!(decide(Some(&layout.to_json()), true), Loaded::Ours(Some(layout.clone()), 0));
        // Stacked ones too (P10d): left alone only with the switch off.
        let top = layout.focus;
        assert!(matches!(layout.open(View::Calendar, Placement::Below(top)), crate::panes_model::Opened::Placed(_)));
        assert!(matches!(decide(Some(&layout.to_json()), false), Loaded::Newer(_)));
        assert_eq!(decide(Some(&layout.to_json()), true), Loaded::Ours(Some(layout.clone()), 0));
    }

    #[test]
    fn a_write_never_goes_over_a_later_builds_record() {
        let ours = Layout::single(View::Manuscript(None)).to_json();
        let mut later = Layout::single(View::Manuscript(None));
        let first = later.focus;
        later.open(View::Timeline, Placement::Right(first));
        assert_eq!(over(None, &ours, false), Over::Write);
        assert_eq!(over(Some(&ours), &ours, false), Over::Same);
        assert_eq!(over(Some(&Layout::single(View::Timeline).to_json()), &ours, false), Over::Write);
        assert_eq!(over(Some(&later.to_json()), &ours, false), Over::Hold);
        assert_eq!(over(Some(r#"{"v":9}"#), &ours, false), Over::SetAsideThenWrite);
        // Two tabs with different layouts and the switch on: the last to change wins.
        assert_eq!(over(Some(&later.to_json()), &ours, true), Over::Write);
    }

    #[test]
    fn an_unreadable_or_later_format_record_is_set_aside() {
        assert_eq!(decide(Some("{not json"), true), Loaded::SetAside);
        assert_eq!(decide(Some(r#"{"v":2,"columns":[]}"#), true), Loaded::SetAside);
    }
}
