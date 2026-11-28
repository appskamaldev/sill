//! A mutation fuzzer for every parser of untrusted bytes in sill-wire (SECURITY.md, Phase 5 review):
//! the frame reader and header, every JSON payload type, kind 43, and the binary payloads. No
//! libFuzzer (cargo-fuzz needs a nightly toolchain, and none is installed here): seeds from the
//! golden vectors, mutated by a seeded xorshift (bit flips, byte changes, inserts, deletions,
//! truncation, splices, interesting lengths and JSON values), each input checked for a panic, an
//! unbounded buffer, and our own output decoding again.
//!
//! `cargo test -p sill-wire --test fuzz` runs a short pass (0.2 s a target);
//! `SILL_FUZZ_SECS=60 cargo test -p sill-wire --test fuzz --release -- --nocapture` runs longer;
//! `SILL_FUZZ_SEED` picks the PRNG seed (each run prints it).

#[path = "common/fuzz_core.rs"]
mod fuzz_core;

use fuzz_core::*;
use serde::{de::DeserializeOwned, Serialize};
use sill_wire::*;

fn json_roundtrip<T: DeserializeOwned + Serialize>(d: &[u8]) {
    if let Some(v) = decode::<T>(d) {
        let out = encode(&v);
        assert!(decode::<T>(&out).is_some(), "our own output does not decode");
    }
}

fn check_json(ty: &str, d: &[u8]) {
    match ty {
        "StreamSource" => json_roundtrip::<StreamSource>(d),
        "InputEvent" => json_roundtrip::<InputEvent>(d),
        "Viewport" => json_roundtrip::<Viewport>(d),
        "ClientStats" => json_roundtrip::<ClientStats>(d),
        "Hello" => json_roundtrip::<Hello>(d),
        "WindowInfo" => json_roundtrip::<WindowInfo>(d),
        "AppInfo" => json_roundtrip::<AppInfo>(d),
        "WindowList" => json_roundtrip::<WindowList>(d),
        "LaunchApp" => json_roundtrip::<LaunchApp>(d),
        "WindowCommand" => json_roundtrip::<WindowCommand>(d),
        "StreamSettings" => json_roundtrip::<StreamSettings>(d),
        "HostSettingsState" => json_roundtrip::<HostSettingsState>(d),
        "HostSettingsChange" => json_roundtrip::<HostSettingsChange>(d),
        "Goodbye" => json_roundtrip::<Goodbye>(d),
        "PairRequest" => json_roundtrip::<PairRequest>(d),
        "PairResult" => json_roundtrip::<PairResult>(d),
        "MacInfo" => json_roundtrip::<MacInfo>(d),
        "MacAddress" => json_roundtrip::<MacAddress>(d),
        "SignedMacInfo" => json_roundtrip::<SignedMacInfo>(d),
        "TrackpadGesture" => json_roundtrip::<TrackpadGesture>(d),
        "Clipboard" => json_roundtrip::<Clipboard>(d),
        "MacPointer" => json_roundtrip::<MacPointer>(d),
        "AudioFormat" => json_roundtrip::<AudioFormat>(d),
        _ => {}
    }
}

const TYPES: &[&str] = &[
    "StreamSource",
    "InputEvent",
    "Viewport",
    "ClientStats",
    "Hello",
    "WindowInfo",
    "AppInfo",
    "WindowList",
    "LaunchApp",
    "WindowCommand",
    "StreamSettings",
    "HostSettingsState",
    "HostSettingsChange",
    "Goodbye",
    "PairRequest",
    "PairResult",
    "MacInfo",
    "MacAddress",
    "SignedMacInfo",
    "TrackpadGesture",
    "Clipboard",
    "MacPointer",
    "AudioFormat",
];

fn seeds() -> (Vec<Vec<u8>>, JsonSeeds) {
    let (mut bin, mut json) = (Vec::new(), Vec::new());
    for f in ["json.json", "fork.json", "wire.json", "pairing.json"] {
        collect(&vectors(f), None, &mut bin, &mut json);
    }
    (bin, json)
}

#[test]
fn every_json_payload_type() {
    let (_, json) = seeds();
    let all: Vec<Vec<u8>> = json.iter().map(|(_, j)| j.clone()).collect();
    for ty in TYPES {
        // This type's own seeds first, every other JSON besides (a wrong kind's payload).
        let mut own: Vec<Vec<u8>> =
            json.iter().filter(|(t, _)| t.as_deref() == Some(*ty)).map(|(_, j)| j.clone()).collect();
        own.extend(all.iter().cloned());
        fuzz(ty, &own, |d| check_json(ty, d));
    }
}

#[test]
fn the_frame_reader_and_header() {
    let (bin, _) = seeds();
    let mut frames: Vec<Vec<u8>> = bin.iter().filter(|b| b.len() >= HEADER_LENGTH).cloned().collect();
    frames.push(Message::new(Kind::Ping, 1.5, false, vec![1, 2, 3]).serialized());
    let mut r = Rng(seed());
    fuzz("parse_header", &frames, |d| {
        let _ = parse_header(d);
    });
    for limits in [Limits::HostSession, Limits::HostPairing] {
        fuzz(&format!("FrameReader {limits:?}"), &frames, |d| {
            let mut reader = FrameReader::new(limits);
            // Fed in pieces, as TCP delivers it: the same messages whatever the cut.
            let mut at = 0;
            while at < d.len() {
                let n = 1 + r.below(d.len() - at);
                if reader.push(&d[at..at + n]).is_err() {
                    return;
                }
                at += n;
                loop {
                    match reader.next_message() {
                        Ok(Some(m)) => assert!(m.payload.len() <= limits.cap(m.kind)),
                        Ok(None) => break,
                        Err(_) => return,
                    }
                }
                assert!(reader.buffered() <= HEADER_LENGTH + d.len(), "unbounded buffer");
            }
        });
    }
}

#[test]
fn kind_43_and_the_binary_payloads() {
    let (bin, _) = seeds();
    let mut audio = bin.clone();
    audio.push(audio::packets_payload(1, 2, true, &[&[1, 2, 3], &[4]]));
    audio.push(audio::format_payload(&AudioFormat {
        codec: Some("opus".into()),
        epoch: Some(1),
        ..Default::default()
    }));
    fuzz("audio::parse", &audio, |d| {
        if let Some(audio::Message::Packets { epoch, seq, segment_start, packets }) = audio::parse(d) {
            let refs: Vec<&[u8]> = packets.iter().map(Vec::as_slice).collect();
            // Readers ignore flags bits 1-7 (upstream): the same bytes but for those.
            let mut want = d.to_vec();
            want[7] &= 1;
            assert_eq!(audio::packets_payload(epoch, seq, segment_start, &refs), want, "packets re-encode exactly");
        }
    });
    fuzz("decode_icon", &bin, |d| {
        let _ = decode_icon(d);
    });
    fuzz("decode_thumbnail", &bin, |d| {
        let _ = decode_thumbnail(d);
    });
    fuzz("CursorShape::decode", &bin, |d| {
        let _ = CursorShape::decode(d);
    });
    fuzz("ParameterSets::decode", &bin, |d| {
        let _ = ParameterSets::decode(d);
    });
    let texts: Vec<Vec<u8>> = vec![b"1.2.3".to_vec(), b"0".to_vec(), b"10.0.1-beta".to_vec()];
    fuzz("SillVersion::parse", &texts, |d| {
        if let Ok(s) = std::str::from_utf8(d) {
            let _ = SillVersion::parse(s);
        }
    });
}
