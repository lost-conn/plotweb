//! The spellcheck switch this device kept before it became each manuscript's own,
//! synced with the project (`plotweb_crdt::project::spellcheck`). Nothing reads it.

use crate::local_store::{backend, spawn};

const OLD_KEY: &str = "spell/v1/enabled";

/// Take the old choice off this device.
pub fn forget() {
    spawn(async move {
        let Ok(backend) = backend().await else { return };
        if let Err(e) = backend.delete(OLD_KEY).await {
            log::warn!("spell: could not remove the old spellcheck switch: {e}");
        }
    });
}
