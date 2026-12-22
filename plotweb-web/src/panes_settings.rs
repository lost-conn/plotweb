//! The "Split panes" switch (phase P, P10c; `docs/phase-p10-panes.md` §16, Q9),
//! remembered **per device** like [`crate::chrome_settings`]: whether two or three things
//! fit side by side is a property of the screen, not of the author.
//!
//! **On by default** since the narrow screens slice (P10f, §12): a device that has never
//! said otherwise has split panes, and one that turned the switch off (stored `"0"`) keeps
//! it off. With it off the project page is the page it always was: one pane, and nothing of
//! the panes drawn. It is read once,
//! as a project opens; changing it in Settings (a page of its own) takes effect at the next
//! project opened. A layout of several panes stored while it was on is kept while it is off
//! (`pages::book::panes_store`).
//!
//! On the web it is in `localStorage`, not the IndexedDB store the other switches use: the
//! page has to know before it draws, and a reload opens straight into a project.

use crate::store::AppStore;

/// The per-device key. Versioned like the chrome switch's.
const KEY: &str = "panes/v1/split";

/// Whether the switch is on, given what this device stores under [`KEY`]: anything but an
/// explicit "off" (`"0"`) is on, so a device that never touched the switch, or holds a value
/// this build does not know, has split panes (P10f).
pub fn is_on(stored: Option<&[u8]>) -> bool {
    stored != Some(b"0".as_slice())
}

/// Read the switch off this device into `store.split_panes` ([`is_on`]), before this
/// returns: the first project drawn asks for it. On the desktop too, though it reads the
/// device's store: natively that is a file read done by the first poll
/// (`local_store::spawn`), never a wait.
pub fn hydrate(store: AppStore) {
    #[cfg(target_arch = "wasm32")]
    {
        let stored = crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(KEY).ok().flatten());
        store.split_panes.set(is_on(stored.as_deref().map(str::as_bytes)));
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        match backend.get(KEY).await {
            Ok(stored) => store.split_panes.set(is_on(stored.as_deref())),
            Err(e) => log::warn!("panes: could not read the split panes switch: {e}"),
        }
    });
}

/// Remember the switch on this device. Fire and forget, as the other switches.
pub fn persist(enabled: bool) {
    let value = if enabled { "1" } else { "0" };
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(KEY, value);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        if let Err(e) = backend.put(KEY, value.as_bytes()).await {
            log::warn!("panes: could not save the split panes switch: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_on;

    /// The desktop has no `localStorage`: a device that turned split panes off must not open
    /// its first project with them because the answer came after the page.
    #[test]
    fn the_desktop_knows_the_switch_as_soon_as_it_has_been_read() {
        let dir = tempfile::tempdir().unwrap();
        crate::local_store::use_test_backend(std::rc::Rc::new(rinch_storage::FsStore::open(dir.path()).unwrap()));
        super::persist(false);
        let store = crate::store::AppStore::new();
        assert!(store.split_panes.get(), "on until this device says otherwise");
        super::hydrate(store);
        assert!(!store.split_panes.get(), "read by the time `hydrate` returns");
    }

    #[test]
    fn on_unless_this_device_turned_it_off() {
        assert!(is_on(None), "never set: on by default (P10f)");
        assert!(is_on(Some(b"1")));
        assert!(!is_on(Some(b"0")), "turned off here: stays off");
        assert!(is_on(Some(b"")), "a value this build does not know is not an explicit off");
    }
}
