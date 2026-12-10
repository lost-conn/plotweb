//! This install's identity, sent with every request to our server (phase P, P0).
//!
//! `x-plotweb-client: schema=1; version=0.1.0; platform=web; device=<uuid>` — see
//! [`plotweb_common::client`]. The server records the device against the account (the
//! Settings → Devices list) and its sync endpoints compare the schema with what a book
//! needs, answering `426` to a client too old for it (`crate::sync`'s upgrade hold).
//!
//! The device id is generated once per install and kept:
//! - **web**: `localStorage["plotweb_device_id"]` — per browser profile, which is also
//!   the scope of the local document store, so "a device" means one copy of the
//!   author's local work;
//! - **desktop**: `device-id` under [`crate::platform::native_data_dir`], beside the
//!   local document store.
//!
//! If it cannot be stored, this run uses a fresh id: still distinct, just not stable.

use std::sync::OnceLock;

use plotweb_common::client::{ClientInfo, CLIENT_SCHEMA, PROJECT_SCHEMA};

/// The client build's version — what Settings shows and the server records.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(target_arch = "wasm32")]
const STORAGE_KEY: &str = "plotweb_device_id";

/// The schema this run speaks: [`CLIENT_SCHEMA`], unless a **test override** asks for an
/// older one (`localStorage["plotweb_client_schema"]` on web, `PLOTWEB_CLIENT_SCHEMA` on
/// desktop). An override can only go *down*, and an older schema behaves as that build
/// did: below [`PROJECT_SCHEMA`] the client never opens a project document and the
/// server holds it with a 426 for a project-backed book — how the e2e suite plays a P0-era
/// device on a P3 build. Read once per run.
pub fn schema() -> u32 {
    static SCHEMA: OnceLock<u32> = OnceLock::new();
    *SCHEMA.get_or_init(|| match schema_override() {
        Some(n) if n < CLIENT_SCHEMA => {
            log::warn!("client id: speaking schema {n} (test override), not {CLIENT_SCHEMA}");
            n
        }
        _ => CLIENT_SCHEMA,
    })
}

/// Whether this run speaks project documents (phase P, P3).
pub fn speaks_projects() -> bool {
    schema() >= PROJECT_SCHEMA
}

#[cfg(target_arch = "wasm32")]
fn schema_override() -> Option<u32> {
    let storage = crate::platform::window().and_then(|w| w.local_storage().ok().flatten())?;
    storage.get_item("plotweb_client_schema").ok().flatten()?.trim().parse().ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn schema_override() -> Option<u32> {
    std::env::var("PLOTWEB_CLIENT_SCHEMA").ok()?.trim().parse().ok()
}

/// `web`, or the desktop OS (`linux`, `windows`, `macos`).
pub fn platform() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        std::env::consts::OS
    }
}

/// This install's device id (generated and stored on first use).
pub fn device_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(load_or_create)
}

/// The `x-plotweb-client` header value. Built once: nothing in it changes at runtime.
pub fn header_value() -> &'static str {
    static HEADER: OnceLock<String> = OnceLock::new();
    HEADER.get_or_init(|| identity(device_id()).to_header())
}

fn identity(device: &str) -> ClientInfo {
    ClientInfo {
        schema: schema(),
        version: Some(VERSION.to_string()),
        platform: Some(platform().to_string()),
        device: Some(device.to_string()),
    }
}

fn fresh_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A stored id is used only if the server would accept it as one; anything else is
/// replaced, so a corrupted value cannot leave the install anonymous for good.
fn usable(id: &str) -> bool {
    ClientInfo::parse(&format!("device={id}")).device.as_deref() == Some(id)
}

#[cfg(target_arch = "wasm32")]
fn load_or_create() -> String {
    let storage = crate::platform::window().and_then(|w| w.local_storage().ok().flatten());
    if let Some(storage) = &storage
        && let Ok(Some(id)) = storage.get_item(STORAGE_KEY)
        && usable(&id)
    {
        return id;
    }
    let id = fresh_id();
    if let Some(storage) = storage
        && storage.set_item(STORAGE_KEY, &id).is_err()
    {
        log::warn!("client id: could not keep the device id; it will change on reload");
    }
    id
}

#[cfg(not(target_arch = "wasm32"))]
fn load_or_create() -> String {
    match crate::platform::native_data_dir() {
        Some(dir) => load_or_create_in(&dir),
        None => fresh_id(),
    }
}

/// Native: read `dir/device-id`, or create it.
#[cfg(not(target_arch = "wasm32"))]
fn load_or_create_in(dir: &std::path::Path) -> String {
    let path = dir.join("device-id");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let id = text.trim();
        if usable(id) {
            return id.to_string();
        }
    }
    let id = fresh_id();
    let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, &id));
    if let Err(e) = written {
        log::warn!("client id: could not keep the device id at {}: {e}", path.display());
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_names_schema_version_platform_and_device() {
        let parsed = ClientInfo::parse(&identity("6f1c2a9e-0d3b-4c1e-9a55-2f0e4b8d7c11").to_header());
        assert_eq!(parsed.schema, CLIENT_SCHEMA);
        assert_eq!(parsed.version.as_deref(), Some(VERSION));
        assert_eq!(parsed.platform.as_deref(), Some(platform()));
        assert_eq!(parsed.device.as_deref(), Some("6f1c2a9e-0d3b-4c1e-9a55-2f0e4b8d7c11"));
    }

    #[test]
    fn a_generated_id_is_one_the_server_accepts() {
        assert!(usable(&fresh_id()));
        assert!(!usable(""));
        assert!(!usable("has spaces"));
    }

    #[test]
    fn the_native_id_is_created_once_and_then_kept() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_in(dir.path());
        assert!(usable(&first));
        assert_eq!(load_or_create_in(dir.path()), first, "stable across runs");

        // A corrupted file is replaced rather than sent.
        std::fs::write(dir.path().join("device-id"), "not a usable id!").unwrap();
        let replaced = load_or_create_in(dir.path());
        assert_ne!(replaced, first);
        assert!(usable(&replaced));
    }
}
