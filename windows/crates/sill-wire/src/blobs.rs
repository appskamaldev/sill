//! Binary payloads: parameter sets (kind 0), thumbnails (3), app icons (4), cursor shapes (14).

/// HEVC VPS/SPS/PPS plus the NAL length-prefix size (normally 4).
/// Layout: nalLen(1) count(1), then per set length(2, BE) bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterSets {
    pub nal_unit_header_length: u8,
    pub sets: Vec<Vec<u8>>,
}

impl ParameterSets {
    /// Panics on more than 255 sets or a set over 65535 bytes, which no encoder produces.
    pub fn encoded(&self) -> Vec<u8> {
        let mut d = vec![self.nal_unit_header_length, u8::try_from(self.sets.len()).expect("over 255 sets")];
        for s in &self.sets {
            d.extend_from_slice(&u16::try_from(s.len()).expect("set over 65535 bytes").to_be_bytes());
            d.extend_from_slice(s);
        }
        d
    }

    /// `None` when shorter than announced; bytes after the last set are ignored, as upstream does.
    pub fn decode(d: &[u8]) -> Option<ParameterSets> {
        if d.len() < 2 {
            return None;
        }
        let count = d[1] as usize;
        let mut offset = 2;
        let mut sets = Vec::with_capacity(count);
        for _ in 0..count {
            let len = u16::from_be_bytes(d.get(offset..offset + 2)?.try_into().ok()?) as usize;
            offset += 2;
            sets.push(d.get(offset..offset + len)?.to_vec());
            offset += len;
        }
        Some(ParameterSets { nal_unit_header_length: d[0], sets })
    }
}

/// Kind 3: windowID(4, BE) + JPEG.
pub fn encode_thumbnail(window_id: u32, jpeg: &[u8]) -> Vec<u8> {
    let mut d = window_id.to_be_bytes().to_vec();
    d.extend_from_slice(jpeg);
    d
}

/// `None` unless at least one image byte follows the id.
pub fn decode_thumbnail(d: &[u8]) -> Option<(u32, &[u8])> {
    if d.len() <= 4 {
        return None;
    }
    Some((u32::from_be_bytes(d[..4].try_into().ok()?), &d[4..]))
}

/// Kind 4: bundleIDLength(2, BE) + bundle ID (UTF-8) + PNG. Panics on an id over 65535 bytes.
pub fn encode_icon(bundle_id: &str, png: &[u8]) -> Vec<u8> {
    let id = bundle_id.as_bytes();
    let mut d = u16::try_from(id.len()).expect("bundle id over 65535 bytes").to_be_bytes().to_vec();
    d.extend_from_slice(id);
    d.extend_from_slice(png);
    d
}

/// `None` unless at least one image byte follows a valid UTF-8 id.
pub fn decode_icon(d: &[u8]) -> Option<(&str, &[u8])> {
    if d.len() <= 2 {
        return None;
    }
    let len = u16::from_be_bytes([d[0], d[1]]) as usize;
    if d.len() <= 2 + len {
        return None;
    }
    let id = std::str::from_utf8(&d[2..2 + len]).ok()?;
    Some((id, &d[2 + len..]))
}

/// Kind 14: hotX, hotY, width, height as f32 BE (points), then PNG.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorShape {
    pub hot_x: f32,
    pub hot_y: f32,
    pub width: f32,
    pub height: f32,
    pub png: Vec<u8>,
}

impl CursorShape {
    pub fn encoded(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(16 + self.png.len());
        for v in [self.hot_x, self.hot_y, self.width, self.height] {
            d.extend_from_slice(&v.to_bits().to_be_bytes());
        }
        d.extend_from_slice(&self.png);
        d
    }

    /// `None` unless at least one PNG byte follows the 16.
    pub fn decode(d: &[u8]) -> Option<CursorShape> {
        if d.len() <= 16 {
            return None;
        }
        let f = |i: usize| f32::from_bits(u32::from_be_bytes([d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]]));
        Some(CursorShape { hot_x: f(0), hot_y: f(1), width: f(2), height: f(3), png: d[16..].to_vec() })
    }
}

/// Kind 43 (upstream Audio.swift): the codecs by name, a host's pick, and the two payloads.
pub mod audio {
    use crate::payloads::{decode, encode, AudioFormat};

    pub const AAC_ELD: &str = "aac-eld";
    /// Fork extension: Opus from a Windows host.
    pub const OPUS: &str = "opus";
    /// What this host makes.
    pub const HOST_MAKES: &[&str] = &[OPUS];
    pub const TYPE_FORMAT: u8 = 1;
    pub const TYPE_PACKETS: u8 = 2;
    pub const MAX_FORMAT_PAYLOAD: usize = 4096;
    pub const MAX_PACKETS_PAYLOAD: usize = 16384;
    pub const HEADER_BYTES: usize = 9;

    /// The first of the device's list (best first) this host makes; `None` for no list or none.
    pub fn choose(offered: Option<&[String]>) -> Option<&'static str> {
        offered?.iter().find_map(|o| HOST_MAKES.iter().copied().find(|m| *m == o))
    }

    /// Type 1's payload.
    pub fn format_payload(f: &AudioFormat) -> Vec<u8> {
        let mut d = vec![TYPE_FORMAT];
        d.extend_from_slice(&encode(f));
        d
    }

    /// Type 2's payload: type · epoch u16 · seq u32 · flags u8 · count u8 · count × (len u16 ·
    /// bytes), big endian. At most 255 packets of at most 65,535 bytes are written.
    pub fn packets_payload(epoch: u16, seq: u32, segment_start: bool, packets: &[&[u8]]) -> Vec<u8> {
        let kept = &packets[..packets.len().min(255)];
        let mut d = Vec::with_capacity(HEADER_BYTES + kept.iter().map(|p| 2 + p.len()).sum::<usize>());
        d.push(TYPE_PACKETS);
        d.extend_from_slice(&epoch.to_be_bytes());
        d.extend_from_slice(&seq.to_be_bytes());
        d.push(u8::from(segment_start));
        d.push(kept.len() as u8);
        for p in kept {
            let n = p.len().min(65_535);
            d.extend_from_slice(&(n as u16).to_be_bytes());
            d.extend_from_slice(&p[..n]);
        }
        d
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum Message {
        Format(AudioFormat),
        Packets { epoch: u16, seq: u32, segment_start: bool, packets: Vec<Vec<u8>> },
    }

    /// As upstream's `AudioMessage.parse`: `None` for anything it refuses. Never panics.
    pub fn parse(d: &[u8]) -> Option<Message> {
        match *d.first()? {
            TYPE_FORMAT if d.len() <= MAX_FORMAT_PAYLOAD => decode(&d[1..]).map(Message::Format),
            TYPE_PACKETS if d.len() <= MAX_PACKETS_PAYLOAD && d.len() >= HEADER_BYTES => {
                let epoch = u16::from_be_bytes([d[1], d[2]]);
                let seq = u32::from_be_bytes([d[3], d[4], d[5], d[6]]);
                let count = d[8] as usize;
                if count == 0 {
                    return None;
                }
                let mut at = HEADER_BYTES;
                let mut packets = Vec::with_capacity(count);
                for _ in 0..count {
                    let len = u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]) as usize;
                    at += 2;
                    packets.push(d.get(at..at + len)?.to_vec());
                    at += len;
                }
                (at == d.len()).then_some(Message::Packets { epoch, seq, segment_start: d[7] & 1 == 1, packets })
            }
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_pick() {
            let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            assert_eq!(choose(Some(&l(&["opus", "aac-eld"]))), Some("opus"));
            assert_eq!(choose(Some(&l(&["aac-eld"]))), None, "the App Store app gets no sound from Windows");
            assert_eq!(choose(None), None);
        }

        #[test]
        fn layout_and_parse() {
            let p = packets_payload(0x1234, 7, true, &[&[0xAA, 0xBB], &[0xCC]]);
            assert_eq!(p, vec![2, 0x12, 0x34, 0, 0, 0, 7, 1, 2, 0, 2, 0xAA, 0xBB, 0, 1, 0xCC]);
            assert_eq!(
                parse(&p),
                Some(Message::Packets {
                    epoch: 0x1234,
                    seq: 7,
                    segment_start: true,
                    packets: vec![vec![0xAA, 0xBB], vec![0xCC]]
                })
            );
            assert_eq!(parse(&p[..p.len() - 1]), None, "cut short");
            let mut extra = p.clone();
            extra.push(0);
            assert_eq!(parse(&extra), None, "bytes left over");
            assert_eq!(parse(&[2, 0, 0, 0, 0, 0, 0, 0, 0]), None, "count 0");
            assert_eq!(parse(&[9]), None);
            assert_eq!(parse(&[]), None);
            let f = AudioFormat {
                codec: Some(OPUS.into()),
                sample_rate: Some(48000),
                channels: Some(2),
                frames_per_packet: Some(480),
                priming_frames: Some(312),
                bitrate: Some(128000),
                epoch: Some(1),
                source: Some("desktop".into()),
                ..Default::default()
            };
            let fp = format_payload(&f);
            assert_eq!(fp[0], 1);
            assert_eq!(
                std::str::from_utf8(&fp[1..]).unwrap(),
                r#"{"codec":"opus","sampleRate":48000,"channels":2,"framesPerPacket":480,"primingFrames":312,"bitrate":128000,"epoch":1,"source":"desktop"}"#
            );
            assert_eq!(parse(&fp), Some(Message::Format(f)));
        }
    }
}
