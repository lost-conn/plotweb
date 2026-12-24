//! The experimental "two columns in the editor" switch, remembered **per device** like
//! [`crate::panes_settings`]: whether a scene fits side by side with itself is a property of
//! the screen, not of the author.
//!
//! **Off by default**, and web only: the columns are the browser's multi-column layout
//! (`pages::book::columns`), which rinch does not have natively, so the desktop never offers
//! the switch and never turns it on. In `localStorage`, as the split panes switch is there:
//! the page knows before it draws.

use crate::store::AppStore;

/// The per-device key. Versioned like the other switches'.
#[cfg(target_arch = "wasm32")]
const KEY: &str = "editor/v1/columns";

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    crate::platform::window()?.local_storage().ok().flatten()
}

/// Whether the switch is on, given what this device stores: only an explicit "on" is.
#[cfg(any(target_arch = "wasm32", test))]
fn is_on(stored: Option<&str>) -> bool {
    stored == Some("1")
}

/// Read the switch off this device into `store.editor_columns`.
pub fn hydrate(store: AppStore) {
    let _ = store;
    #[cfg(target_arch = "wasm32")]
    store
        .editor_columns
        .set(is_on(storage().and_then(|s| s.get_item(KEY).ok().flatten()).as_deref()));
}

/// Remember the switch on this device.
pub fn persist(enabled: bool) {
    let _ = enabled;
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = storage() {
        let _ = storage.set_item(KEY, if enabled { "1" } else { "0" });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn off_unless_this_device_turned_it_on() {
        assert!(!super::is_on(None));
        assert!(!super::is_on(Some("0")));
        assert!(!super::is_on(Some("")));
        assert!(super::is_on(Some("1")));
    }
}
