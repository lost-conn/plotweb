//! The signed update manifest: what it says, and when it is believed.
//!
//! One file, so that a release published between two requests can never pair one
//! release's manifest with another's signature: a first line
//! `plotweb-update-v1 <signature, 128 hex digits>`, then the JSON exactly as it was
//! signed (`scripts/sign-desktop-update.sh`). The signature covers the version and, per
//! file, its platform, packaging, size and SHA-256, so a valid signature is of no use
//! with an older version's file or another platform's.

use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::Deserialize;

/// The release asset holding the manifest.
pub const FILE: &str = "PlotWeb-update.manifest";
/// Far more than a manifest needs; what is longer is not read.
pub const MAX_BYTES: u64 = 64 * 1024;
/// No build of PlotWeb is near this. Even a signed manifest may not ask for more.
pub const MAX_ASSET_BYTES: u64 = 1024 * 1024 * 1024;

const MAGIC: &str = "plotweb-update-v1 ";
const PRODUCT: &str = "plotweb-desktop";

pub type PublicKey = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    /// [`super::PLATFORM`]'s values, e.g. `linux-x86_64`.
    pub platform: String,
    /// `appimage` or `binary` ([`super::Packaging::name`]).
    pub packaging: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Raw {
    product: String,
    version: String,
    assets: Vec<Asset>,
}

/// The keys in `update-key.pub`: one a line, `#` starts a comment. A line that is not a
/// key makes the whole file unusable rather than quietly dropping one.
pub fn parse_keys(text: &str) -> Result<Vec<PublicKey>, String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let mut key = [0u8; 32];
            hex::decode_to_slice(l, &mut key).map_err(|e| format!("not a public key: {e}"))?;
            Ok(key)
        })
        .collect()
}

impl Manifest {
    /// Read `signed` if one of `keys` signed it. Nothing in it is looked at before that.
    pub fn open(signed: &str, keys: &[PublicKey]) -> Result<Manifest, String> {
        let (head, payload) = signed.split_once('\n').ok_or("no signature line")?;
        let mut signature = [0u8; 64];
        let digits = head.strip_prefix(MAGIC).ok_or("not an update manifest")?;
        hex::decode_to_slice(digits, &mut signature).map_err(|e| format!("bad signature line: {e}"))?;
        if !keys
            .iter()
            .any(|k| UnparsedPublicKey::new(&ED25519, k).verify(payload.as_bytes(), &signature).is_ok())
        {
            return Err("not signed by a key this app knows".into());
        }

        let raw: Raw = serde_json::from_str(payload).map_err(|e| e.to_string())?;
        if raw.product != PRODUCT {
            return Err(format!("a manifest for {:?}", raw.product));
        }
        let version = Version::parse(&raw.version).map_err(|e| format!("version {:?}: {e}", raw.version))?;
        for a in &raw.assets {
            let name_ok = !a.file.is_empty()
                && !a.file.starts_with('.')
                && a.file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            let hash_ok = a.sha256.len() == 64
                && a.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !name_ok || !hash_ok || a.size == 0 || a.size > MAX_ASSET_BYTES {
                return Err(format!("a bad entry for {:?}", a.file));
            }
        }
        Ok(Manifest { version, assets: raw.assets })
    }

    pub fn asset(&self, platform: &str, packaging: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.platform == platform && a.packaging == packaging)
    }

    /// Strictly newer than `running`; build metadata (`+…`) does not count.
    pub fn is_newer_than(&self, running: &Version) -> bool {
        self.version.cmp_precedence(running).is_gt()
    }
}
