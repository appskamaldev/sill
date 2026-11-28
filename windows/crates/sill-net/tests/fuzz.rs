//! Fuzzes what the host decides from a peer's bytes past the wire's parsers (SECURITY.md, Phase 5):
//! the pairing link and addresses, codes, base64url, signed host info, recognition tags, the
//! pairing method choice, the device gate's lines from a hello, a viewport's refusal, the
//! clipboard's and settings' rules, and the text cleaner. The engine is sill-wire's
//! (`tests/fuzz_core.rs`); `SILL_FUZZ_SECS` sets each target's budget.

#[path = "../../sill-wire/tests/common/fuzz_core.rs"]
mod fuzz_core;

use fuzz_core::*;
use sill_pairing::{address, base64url, code, link::PairLink, safe_text, signed_info, tag};
use sill_policy::{device_gate, door, viewport};
use sill_wire::{decode, Hello, HostSettingsChange, PairRequest, SignedMacInfo, SillVersion, Viewport};

fn text(d: &[u8]) -> String {
    String::from_utf8_lossy(d).into_owned()
}

fn strings() -> Vec<Vec<u8>> {
    let (mut bin, mut json) = (Vec::new(), Vec::new());
    for f in ["pairing.json", "text.json", "json.json", "fork.json"] {
        collect(&vectors(f), None, &mut bin, &mut json);
    }
    // Every string in the vectors, not only the JSON ones.
    fn all(v: &serde_json::Value, out: &mut Vec<Vec<u8>>) {
        match v {
            serde_json::Value::String(s) => out.push(s.as_bytes().to_vec()),
            serde_json::Value::Array(a) => a.iter().for_each(|x| all(x, out)),
            serde_json::Value::Object(m) => m.values().for_each(|x| all(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for f in ["pairing.json", "text.json"] {
        all(&vectors(f), &mut out);
    }
    out.extend(json.into_iter().map(|(_, j)| j));
    out.push(b"sill://pair?v=1&m=X&k=AAAA&s=BBBB&p=7455&n=PC&a=192.168.1.2".to_vec());
    out
}

#[test]
fn the_pairing_texts() {
    let seeds = strings();
    fuzz("PairLink::parse", &seeds, |d| {
        if let Ok(l) = PairLink::parse(&text(d)) {
            // Our own link from it parses again.
            assert!(PairLink::parse(&l.url()).is_ok());
        }
    });
    fuzz("address::parse", &seeds, |d| {
        let _ = address::parse(&text(d));
    });
    fuzz("code::check", &seeds, |d| {
        if let Ok(c) = code::check(&text(d)) {
            assert!(code::check(&c).is_ok());
            let _ = code::grouped(&c);
        }
    });
    fuzz("base64url::decode", &seeds, |d| {
        if let Some(b) = base64url::decode(&text(d)) {
            assert_eq!(base64url::decode(&base64url::encode(&b)), Some(b));
        }
    });
    fuzz("tag::tag_matches", &seeds, |d| {
        let _ = tag::tag_matches(&text(d), &[7u8; 32]);
    });
    fuzz("safe_text::label", &seeds, |d| {
        let l = safe_text::label(&text(d), 64);
        assert!(l.chars().count() <= 64 * 4, "a label far past its limit");
        assert!(!l.contains('\n') && !l.contains('\r'), "a label with a line break");
    });
    fuzz("SillVersion::parse", &seeds, |d| {
        let _ = SillVersion::parse(&text(d));
    });
}

#[test]
fn what_the_host_decides_from_json() {
    let seeds = strings();
    fuzz("signed_info::verify", &seeds, |d| {
        if let Some(s) = decode::<SignedMacInfo>(d) {
            let _ = signed_info::verify(&s);
        }
    });
    fuzz("door::pairing", &seeds, |d| {
        if let Some(r) = decode::<PairRequest>(d) {
            for dr in [door::Door::Home, door::Door::Remote] {
                let _ = door::pairing(dr, &r.method, r.v);
            }
        }
    });
    fuzz("device_gate", &seeds, |d| {
        if let Some(h) = decode::<Hello>(d) {
            let floor = device_gate::floor();
            let _ = device_gate::admits(Some(&h), &floor);
            let line = device_gate::hello_line(&h, "192.0.2.1:7455");
            assert!(!line.contains('\n'), "a hello forged a log line: {line:?}");
            let _ = device_gate::refused_line(Some(&h), "192.0.2.1:7455", &floor);
            let _ = device_gate::app_label(&h);
        }
    });
    fuzz("viewport", &seeds, |d| {
        if let Some(v) = decode::<Viewport>(d) {
            if viewport::refusal(&v).is_none() {
                let _ = viewport::held(&v);
                let _ = viewport::whole(v.width);
            }
        }
    });
    fuzz("clipboard::host_receives", &seeds, |d| {
        let mut arrivals = Vec::new();
        let _ = sill_net::clipboard::host_receives(d, &mut arrivals, 1.0);
    });
    fuzz("settings::accept", &seeds, |d| {
        if let Some(c) = decode::<HostSettingsChange>(d) {
            let (after, _) = sill_net::settings::accept(&Default::default(), &c);
            assert!(after.bitrate > 0 && after.max_fps > 0, "a change took a nonsense value");
            let _ = sill_net::settings::changes(&Default::default(), &after);
        }
    });
}
