//! What fades while the author writes, remembered **per device**.
//!
//! Like [`crate::spell::settings`], deliberately not an account setting: whether
//! the sidebar/toolbar/topbar should get out of the way while typing is a property
//! of the screen the author is looking at (a cramped laptop wants the extra room;
//! a wide desktop monitor may not) rather than of who they are. Lives in
//! [`rinch_storage`] next to the spellcheck switch and the dictionary cache, under
//! `chrome/v1/fade`.
//!
//! Default **both** (the sidebar and the toolbar) — the same "discover the switch by being
//! shown one, not by going looking for it" reasoning as the spellcheck switch.
//!
//! The values share the key the on/off switch used: "1" (and nothing stored) is both,
//! "0" is nothing, "sidebar" is the sidebar only. An older build reads anything but "0"
//! as on, so it shows "sidebar" as both.

use crate::local_store::{backend, spawn};
use crate::store::AppStore;

/// What gets out of the way while the author types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChromeFade {
    /// The sidebar, the toolbar and the editor's header.
    #[default]
    Both,
    /// The sidebar (and the tools rail that stands for it); the rest stays.
    Sidebar,
    Nothing,
}

impl ChromeFade {
    /// The value kept on this device, and the picker's.
    pub fn value(self) -> &'static str {
        match self {
            ChromeFade::Both => "1",
            ChromeFade::Sidebar => "sidebar",
            ChromeFade::Nothing => "0",
        }
    }

    /// Anything unknown is the default: a corrupt byte should not silently change a
    /// feature the author never touched.
    pub fn from_value(value: &[u8]) -> Self {
        match value {
            b"0" => ChromeFade::Nothing,
            b"sidebar" => ChromeFade::Sidebar,
            _ => ChromeFade::Both,
        }
    }

    /// Whether typing fades anything.
    pub fn fades(self) -> bool {
        self != ChromeFade::Nothing
    }

    /// Whether the toolbar and what else belongs to the editor fade too.
    pub fn fades_toolbar(self) -> bool {
        self == ChromeFade::Both
    }
}

/// The per-device key. Versioned like the spellcheck switch's, so a future change
/// of shape is a new key rather than a migration.
const KEY: &str = "chrome/v1/fade";

/// Read the choice off this device and publish it to `store.chrome_fade`.
///
/// A device that has never been asked (and one whose storage is unavailable) keeps
/// the default.
pub fn hydrate(store: AppStore) {
    spawn(async move {
        let Ok(backend) = backend().await else { return };
        match backend.get(KEY).await {
            Ok(Some(stored)) => store.chrome_fade.set(ChromeFade::from_value(&stored)),
            Ok(None) => {}
            Err(e) => log::warn!("chrome: could not read the chrome-fade choice: {e}"),
        }
    });
}

/// Remember the choice on this device. Fire-and-forget: the signal was already
/// updated by the caller, and a failed write costs the author one extra click next
/// session.
pub fn persist(fade: ChromeFade) {
    spawn(async move {
        let Ok(backend) = backend().await else { return };
        if let Err(e) = backend.put(KEY, fade.value().as_bytes()).await {
            log::warn!("chrome: could not save the chrome-fade choice: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_switch_stored_is_kept() {
        assert_eq!(ChromeFade::from_value(b"1"), ChromeFade::Both);
        assert_eq!(ChromeFade::from_value(b"0"), ChromeFade::Nothing);
    }

    #[test]
    fn the_sidebar_only_choice_reads_back_and_is_not_off_to_an_older_build() {
        let kept = ChromeFade::Sidebar.value();
        assert_eq!(ChromeFade::from_value(kept.as_bytes()), ChromeFade::Sidebar);
        assert_ne!(kept, "0");
    }

    #[test]
    fn an_unknown_value_is_the_default() {
        for value in [&b""[..], b"2", b"Sidebar", b"\xff"] {
            assert_eq!(ChromeFade::from_value(value), ChromeFade::default());
        }
        assert_eq!(ChromeFade::default(), ChromeFade::Both);
    }
}
