//! Client identity (phase P, slice P0).
//!
//! Every request a PlotWeb client makes names the client: which **schema** of the
//! documents it understands, which build it is, what it runs on, and which install
//! (device) it is. The server records the last time it saw each device, so the author
//! can see in Settings whether every device has updated before a migration that old
//! clients cannot follow (`docs/phase-p-projects.md`, decision 2); and the sync
//! endpoints compare the schema against what a book requires, answering `426 Upgrade
//! Required` to a client too old for it.
//!
//! The wire format is one header, `x-plotweb-client`:
//!
//! ```text
//! x-plotweb-client: schema=1; version=0.1.0; platform=web; device=6f1c…
//! ```
//!
//! Parsing is deliberately lenient. A missing or unreadable header is not an error —
//! it is an *older client* (schema 0), and nothing in P0 refuses one.

use serde::{Deserialize, Serialize};

/// The document schema this build of the client understands.
///
/// **The one place it changes.** Phase P bumped it to 2 in P3, when the client learned
/// to speak project documents (`project:{id}`, the frozen schema-2 tree format of
/// `plotweb_common::tree`); the server requires 2 for project-backed books (P2/P4).
/// P7b bumped it to 3 ([`NATIVE_SCHEMA`]): the client writes a project with native tree
/// operations, so it can edit a book that is no longer flat. P7c bumped it to 4
/// ([`BINDER_SCHEMA`]): the client has the binder. P8b bumped it to 5 ([`CARD_SCHEMA`]):
/// the client shows and edits scene cards. P9c bumped it to 6 ([`MANUSCRIPTS_SCHEMA`]):
/// every surface follows the open manuscript. It is 7 since [`PRESET_SCHEMA`]: a passage
/// may be in a text preset. A device below this shows "needs update"
/// in Settings → Devices.
pub const CLIENT_SCHEMA: u32 = 7;

/// The first schema that speaks project documents. A client below it must never see
/// one: the server answers 426 for a project-backed book.
pub const PROJECT_SCHEMA: u32 = 2;

/// The first schema that writes projects natively (phase P, P7b) rather than through the
/// legacy adapter, which refuses every edit to a project that is not flat. P7a's binder
/// switch required it until P7c raised that to [`BINDER_SCHEMA`]. Every other
/// project-backed book keeps requiring [`PROJECT_SCHEMA`], so neither bump locks anybody
/// out of a book without the binder.
pub const NATIVE_SCHEMA: u32 = 3;

/// The first schema with the binder (phase P, P7c): it shows a nested manuscript, opens
/// a nested scene's text, and runs the binder's ops (roles on entry, Undo). The server
/// requires it for a book whose binder is switched on (`plotweb-server`'s
/// `binder::REQUIRED_SCHEMA`): a P7b build (schema 3) writes natively but has no binder,
/// so it would show a binder book as its top-level chapter list with nested scenes out of
/// reach. Every other project-backed book keeps requiring [`PROJECT_SCHEMA`].
pub const BINDER_SCHEMA: u32 = 4;

/// The first schema that shows and edits scene cards (phase P, P8b;
/// `docs/phase-p8-scene-card.md` §2.9). **Nothing requires it**: a binder book still
/// requires [`BINDER_SCHEMA`]. A P7 build reads no card key and its writes leave them
/// alone, so it loses nothing; it only does not show them. The bump is there so
/// Settings → Devices names the builds that cannot see cards (P7b's precedent).
pub const CARD_SCHEMA: u32 = 5;

/// The first schema whose every surface follows the open manuscript (phase P, P9c;
/// `docs/phase-p9-manuscripts.md` §5, §6): the manuscript view, export, Preview, beta
/// links, typography, history and Find each name the manuscript they are about. A P8
/// build (schema 5) loses nothing in a project with several (its writes are the same
/// tree operations), but all of those silently mean the first one there, so the server
/// requires this for a binder book with **two or more live manuscripts**
/// (`plotweb-server`'s `client_gate::required_schema`); every other binder book keeps
/// requiring [`BINDER_SCHEMA`].
pub const MANUSCRIPTS_SCHEMA: u32 = 6;

/// The first schema whose editor knows the mark of a text preset ([`crate::text_preset`]).
/// An older one cannot open a text that has it, and stops saving one it has open when it
/// arrives. The server therefore requires this for a book with **a body that holds the
/// mark** (`plotweb-server`'s `text_marks`), and for no other: a list of presets nothing uses
/// holds nobody.
pub const PRESET_SCHEMA: u32 = 7;

/// The request header carrying a client's identity.
pub const CLIENT_HEADER: &str = "x-plotweb-client";

/// The same identity as a query parameter, for transports that cannot set headers
/// (a browser `WebSocket`). URL-encoded `CLIENT_HEADER` value.
pub const CLIENT_QUERY: &str = "plotweb_client";

/// What a sync endpoint answers, as JSON with status `426`, when a book needs a newer
/// client than the one asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeRequired {
    /// Always `"upgrade_required"`.
    pub error: String,
    /// The schema the book needs.
    pub required_schema: u32,
    /// The schema the request said it speaks (0 for a client that said nothing).
    #[serde(default)]
    pub client_schema: u32,
}

impl UpgradeRequired {
    pub const ERROR: &'static str = "upgrade_required";

    pub fn new(required_schema: u32, client_schema: u32) -> Self {
        Self {
            error: Self::ERROR.to_string(),
            required_schema,
            client_schema,
        }
    }
}

/// A client's self-description, as parsed from [`CLIENT_HEADER`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientInfo {
    /// The document schema the client speaks. `0` for a client that did not say (every
    /// build before P0) or said something unreadable.
    pub schema: u32,
    /// The client build's version (`plotweb-web`'s crate version).
    pub version: Option<String>,
    /// `web`, `linux`, `windows`, `macos`, …
    pub platform: Option<String>,
    /// The install's stable id, generated once per device.
    pub device: Option<String>,
}

impl ClientInfo {
    /// An older client: no header, or one we could not read.
    pub fn unknown() -> Self {
        Self::default()
    }

    /// Whether the client named its device — the condition for recording it as one.
    pub fn is_identified(&self) -> bool {
        self.device.is_some()
    }

    /// Parse a header value. Never fails: anything unreadable is left out, and a value
    /// with no readable schema is schema 0.
    pub fn parse(value: &str) -> Self {
        let mut info = Self::unknown();
        for part in value.split(';') {
            let Some((key, val)) = part.split_once('=') else {
                continue;
            };
            let val = val.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "schema" => {
                    if let Ok(n) = val.parse::<u32>() {
                        // A schema in the thousands is not a client, it is noise.
                        if n < 10_000 {
                            info.schema = n;
                        }
                    }
                }
                "version" => info.version = clean(val, 32, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_')
                }),
                "platform" => info.platform = clean(val, 16, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
                })
                .map(|p| p.to_ascii_lowercase()),
                "device" => info.device = clean(val, 64, |c| {
                    c.is_ascii_alphanumeric() || c == '-'
                }),
                _ => {}
            }
        }
        info
    }

    /// The header value for this identity.
    pub fn to_header(&self) -> String {
        let mut parts = vec![format!("schema={}", self.schema)];
        if let Some(v) = &self.version {
            parts.push(format!("version={v}"));
        }
        if let Some(p) = &self.platform {
            parts.push(format!("platform={p}"));
        }
        if let Some(d) = &self.device {
            parts.push(format!("device={d}"));
        }
        parts.join("; ")
    }
}

/// `Some(value)` when it is non-empty, within `max` characters, and every character
/// passes `ok`; `None` otherwise. What reaches the database and the Settings page is
/// only ever short and plain.
fn clean(value: &str, max: usize, ok: impl Fn(char) -> bool) -> Option<String> {
    (!value.is_empty() && value.len() <= max && value.chars().all(ok)).then(|| value.to_string())
}

/// One device as `GET /api/devices` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// The install's id, or `legacy:<hash>` for an older client that sent no identity
    /// (keyed by a hash of its session — see the server's `client` module).
    pub device_id: String,
    /// `web`, `linux`, `windows`, … — for a legacy client, a guess from its user agent.
    pub platform: String,
    /// The client build's version; empty for a legacy client.
    pub client_version: String,
    pub schema: u32,
    /// Only kept for legacy clients, which have nothing else to tell them apart.
    pub user_agent: Option<String>,
    pub first_seen: String,
    pub last_seen: String,
    /// An older client that did not identify itself.
    pub legacy: bool,
    /// The device making this request.
    pub this_device: bool,
    /// Below the schema this server's clients speak: it needs updating.
    pub needs_update: bool,
}

/// `GET /api/devices`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevicesResponse {
    /// The schema current clients speak ([`CLIENT_SCHEMA`] as the server was built).
    pub current_schema: u32,
    pub devices: Vec<DeviceInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_well_formed_header_round_trips() {
        let info = ClientInfo {
            schema: 1,
            version: Some("0.1.0".into()),
            platform: Some("web".into()),
            device: Some("6f1c2a9e-0d3b-4c1e-9a55-2f0e4b8d7c11".into()),
        };
        assert_eq!(ClientInfo::parse(&info.to_header()), info);
    }

    #[test]
    fn missing_or_garbage_is_an_unknown_schema_zero_client() {
        assert_eq!(ClientInfo::parse(""), ClientInfo::unknown());
        assert_eq!(ClientInfo::parse("garbage"), ClientInfo::unknown());
        assert_eq!(ClientInfo::parse(";;;=;="), ClientInfo::unknown());
        let bad = ClientInfo::parse("schema=two; device=<script>; platform=; version=1 2");
        assert_eq!(bad, ClientInfo::unknown());
        assert!(!bad.is_identified());
    }

    #[test]
    fn fields_are_independent_and_order_free() {
        let info = ClientInfo::parse(" DEVICE = abc-123 ;schema=7; platform=Linux ; junk");
        assert_eq!(info.schema, 7);
        assert_eq!(info.device.as_deref(), Some("abc-123"));
        assert_eq!(info.platform.as_deref(), Some("linux"));
        assert_eq!(info.version, None);
    }

    #[test]
    fn oversized_values_are_dropped_not_truncated() {
        let long = "a".repeat(65);
        assert_eq!(ClientInfo::parse(&format!("device={long}")).device, None);
        assert_eq!(ClientInfo::parse("schema=99999").schema, 0);
    }
}
