//! Which of the page's bars are collapsed, remembered **per device** like
//! [`crate::panes_settings`]: how much room the sidebar, the header and the toolbar may take
//! is a property of the screen the author is looking at, not of who they are.
//!
//! None until the author collapses one. How a collapsed bar behaves is
//! `pages::book::bars_model`. On the web in `localStorage`, so the page knows before it draws
//! and nothing jumps; on the desktop in the device's store, read by the first poll.
//!
//! `chrome/v1/fade`, what used to fade while the author wrote, is not read any more.

use crate::store::AppStore;

/// The per-device key. Versioned like the other switches'.
const KEY: &str = "chrome/v2/collapsed";

/// A bar of the book page that can be collapsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bar {
    Sidebar,
    /// The header of a scene or a note, in every pane at once.
    Header,
    /// The formatting toolbar, in every pane at once.
    Toolbar,
}

impl Bar {
    pub const ALL: [Bar; 3] = [Bar::Sidebar, Bar::Header, Bar::Toolbar];

    /// What it is called: on its buttons, in the page's attributes and where it is kept.
    pub fn name(self) -> &'static str {
        match self {
            Bar::Sidebar => "sidebar",
            Bar::Header => "header",
            Bar::Toolbar => "toolbar",
        }
    }
}

/// The bars this device has collapsed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Collapsed([bool; 3]);

impl Collapsed {
    pub fn has(self, bar: Bar) -> bool {
        self.0[bar as usize]
    }

    pub fn with(mut self, bar: Bar, collapsed: bool) -> Self {
        self.0[bar as usize] = collapsed;
        self
    }

    /// As kept: the names of the collapsed ones.
    fn value(self) -> String {
        Bar::ALL.into_iter().filter(|b| self.has(*b)).map(Bar::name).collect::<Vec<_>>().join(",")
    }

    /// A name this build does not know collapses nothing.
    fn from_value(value: &str) -> Self {
        Bar::ALL.into_iter().fold(Self::default(), |c, bar| c.with(bar, value.split(',').any(|n| n == bar.name())))
    }
}

/// Read the choice off this device into `store.collapsed`.
pub fn hydrate(store: AppStore) {
    #[cfg(target_arch = "wasm32")]
    {
        let stored = crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(KEY).ok().flatten());
        store.collapsed.set(Collapsed::from_value(&stored.unwrap_or_default()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        match backend.get(KEY).await {
            Ok(stored) => {
                let stored = stored.unwrap_or_default();
                store.collapsed.set(Collapsed::from_value(&String::from_utf8_lossy(&stored)));
            }
            Err(e) => log::warn!("chrome: could not read the collapsed bars: {e}"),
        }
    });
}

/// Remember the choice on this device. Fire and forget, as the other switches.
pub fn persist(collapsed: Collapsed) {
    let value = collapsed.value();
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(KEY, &value);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let Ok(backend) = crate::local_store::backend().await else { return };
        if let Err(e) = backend.put(KEY, value.as_bytes()).await {
            log::warn!("chrome: could not save the collapsed bars: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_reads_back() {
        for n in 0..8 {
            let c = Bar::ALL.into_iter().fold(Collapsed::default(), |c, b| c.with(b, n & (1 << b as usize) != 0));
            assert_eq!(Collapsed::from_value(&c.value()), c);
        }
    }

    #[test]
    fn nothing_is_collapsed_until_it_is_asked_for() {
        for value in ["", "1", "0", "sidebars", "footer"] {
            assert_eq!(Collapsed::from_value(value), Collapsed::default(), "{value:?}");
        }
        assert_eq!(Collapsed::from_value("footer,toolbar"), Collapsed::default().with(Bar::Toolbar, true));
    }

    #[test]
    fn the_desktop_keeps_it_and_does_not_read_what_used_to_fade() {
        let dir = tempfile::tempdir().unwrap();
        crate::local_store::use_test_backend(std::rc::Rc::new(rinch_storage::FsStore::open(dir.path()).unwrap()));
        crate::local_store::spawn(async {
            crate::local_store::backend().await.unwrap().put("chrome/v1/fade", b"sidebar").await.unwrap();
        });
        let store = AppStore::new();
        hydrate(store);
        assert_eq!(store.collapsed.get(), Collapsed::default());
        let kept = Collapsed::default().with(Bar::Sidebar, true).with(Bar::Toolbar, true);
        persist(kept);
        hydrate(store);
        assert_eq!(store.collapsed.get(), kept, "read by the time `hydrate` returns");
    }
}
