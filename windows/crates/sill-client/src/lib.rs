//! The device side of Sill, for the Windows viewer of a Mac (`sill-view`, ADR-11): what the
//! iOS/iPadOS client does on the wire, against an unmodified Mac host (and, the same protocol,
//! this repository's Windows host).
//!
//! - `tls`: TLS 1.3 to a host's door with this device's own P-256 key as the client certificate,
//!   SNI `sill`, one ALPN, and the host's key pinned (or seen and kept, while pairing by code,
//!   where the proofs bind both keys).
//! - `pair`: pairing by the host's 12-digit code (upstream `Pairing.swift`, the iOS client's "Add
//!   a Mac…", `Scripts/sillclient.py`'s `pair`), and the paired hosts kept with DPAPI.
//! - `session`: a session connection: the hello first, then messages both ways.

pub mod annexb;
pub mod keys;
pub mod macs;
pub mod pair;
pub mod session;
pub mod tls;

/// The remote door's port, as the Mac and this repository's host use it.
pub const REMOTE_PORT: u16 = 7455;

/// `host[:port]`, `[v6]:port` or a bare host, with the remote door's port when none is given.
pub fn host_port(text: &str) -> Option<(String, u16)> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => REMOTE_PORT,
            None => return None,
        };
        return Some((h.to_string(), port));
    }
    match t.rsplit_once(':') {
        // One colon: host:port. More: a bare IPv6 address.
        Some((h, p)) if !h.contains(':') => Some((h.to_string(), p.parse().ok().filter(|p: &u16| *p > 0)?)),
        _ => Some((t.to_string(), REMOTE_PORT)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_ports() {
        assert_eq!(host_port("100.101.102.104"), Some(("100.101.102.104".into(), 7455)));
        assert_eq!(host_port("mac.local:7456"), Some(("mac.local".into(), 7456)));
        assert_eq!(host_port("[fd7a::1]:7455"), Some(("fd7a::1".into(), 7455)));
        assert_eq!(host_port("fd7a::1"), Some(("fd7a::1".into(), 7455)));
        assert_eq!(host_port("host:0"), None);
        assert_eq!(host_port(""), None);
    }
}
