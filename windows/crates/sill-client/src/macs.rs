//! The hosts this device is paired with (upstream's saved Macs), sealed with DPAPI in the viewer's
//! own store (`%LOCALAPPDATA%\Sill\viewer`: its device key is `identity.bin` there, never the
//! host's).

use serde::{Deserialize, Serialize};
use sill_pairing::base64url;
use sill_store::Store;
use std::io;

const FILE: &str = "macs.json.dpapi";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedMac {
    /// base64url of the host key's SPKI fingerprint: the pin.
    pub fingerprint: String,
    #[serde(rename = "macID")]
    pub mac_id: String,
    pub name: String,
    /// base64url; matches the host's Bonjour tag `r`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognition_key: Option<String>,
    /// Where it answered, newest first (`host:port`).
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Seconds since 1970.
    pub paired_at: f64,
}

impl PairedMac {
    pub fn pin(&self) -> Option<[u8; 32]> {
        base64url::decode(&self.fingerprint)?.try_into().ok()
    }

    /// Remembers `address` first.
    pub fn answered_at(&mut self, address: &str) {
        self.addresses.retain(|a| a != address);
        self.addresses.insert(0, address.to_string());
        self.addresses.truncate(5);
    }
}

pub fn load(store: &Store) -> io::Result<Vec<PairedMac>> {
    match store.read_sealed(FILE)? {
        Some(d) => serde_json::from_slice(&d).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        None => Ok(Vec::new()),
    }
}

pub fn save(store: &Store, macs: &[PairedMac]) -> io::Result<()> {
    store.write_sealed(FILE, &serde_json::to_vec(macs).map_err(io::Error::other)?)
}

/// Adds or replaces (by key) `mac`.
pub fn remember(store: &Store, mac: PairedMac) -> io::Result<()> {
    let mut all = load(store)?;
    all.retain(|m| m.fingerprint != mac.fingerprint);
    all.insert(0, mac);
    save(store, &all)
}

/// The paired host named `which` (its name, Mac ID, or the start of its key), if exactly one.
pub fn find<'a>(macs: &'a [PairedMac], which: &str) -> Result<&'a PairedMac, String> {
    let w = which.trim();
    let hits: Vec<&PairedMac> = macs
        .iter()
        .filter(|m| {
            m.name.eq_ignore_ascii_case(w)
                || m.mac_id.eq_ignore_ascii_case(w)
                || (w.len() >= 6 && m.fingerprint.starts_with(w))
        })
        .collect();
    match hits.as_slice() {
        [m] => Ok(m),
        [] => Err(format!("no paired computer named {w:?}")),
        _ => Err(format!("{} paired computers match {w:?}", hits.len())),
    }
}

/// The viewer's store: `%LOCALAPPDATA%\Sill\viewer`, or `dir`.
pub fn open_store(dir: Option<std::path::PathBuf>) -> io::Result<Store> {
    let dir = match dir {
        Some(d) => d,
        None => Store::default_dir().ok_or_else(|| io::Error::other("no %LOCALAPPDATA%"))?.join("viewer"),
    };
    Store::open(dir)
}
