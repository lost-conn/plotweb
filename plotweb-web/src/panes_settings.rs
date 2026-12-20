//! The "Split panes" switch (phase P, P10c; `docs/phase-p10-panes.md` §16, Q9),
//! remembered **per device** like [`crate::chrome_settings`]: whether two or three things
//! fit side by side is a property of the screen, not of the author.
//!
//! **Off by default** until the narrow screens slice (P10f). With it off the project page
//! is the page it always was: one pane, and nothing of the panes drawn. It is read once,
//! as a project opens; changing it in Settings (a page of its own) takes effect at the next
//! project opened. A layout of several panes stored while it was on is kept while it is off
//! (`pages::book::panes_store`).
//!
//! On the web it is in `localStorage`, not the IndexedDB store the other switches use: the
//! page has to know before it draws, and a reload opens straight into a project.

use crate::store::AppStore;

/// The per-device key. Versioned like the chrome switch's.
const KEY: &str = "panes/v1/split";

/// Read the switch off this device into `store.split_panes`. Anything but an explicit "on"
/// is off.
pub fn hydrate(store: AppStore) {
    #[cfg(target_arch = "wasm32")]
    {
        let stored = crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(KEY).ok().flatten());
        store.split_panes.set(stored.as_deref() == Some("1"));
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        match backend.get(KEY).await {
            Ok(stored) => store.split_panes.set(stored.as_deref() == Some(b"1".as_slice())),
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
