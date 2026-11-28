//! One epoch: one encoder, its format message and its packets (upstream AudioPipeline). A new
//! epoch (0 to 65535, wrapping) is a new encoder: the capture starting again, Send Audio coming
//! on, another source. The format goes to each device before its first packet of the epoch.

use crate::encoder::OpusEncoder;
use crate::packetizer::{Chunk, Packetizer};
use crate::{BITRATE, CHANNELS, FRAMES_PER_PACKET, SAMPLE_RATE};
use sill_wire::audio::{format_payload, packets_payload, OPUS};
use sill_wire::AudioFormat;

pub struct Pipeline {
    epoch: u16,
    seq: u32,
    pack: Packetizer,
    enc: OpusEncoder,
    format: Vec<u8>,
}

/// A packet's kind 43 payload and the time (the chunk's clock) of its first decoded sample.
pub struct Packet {
    pub payload: Vec<u8>,
    pub time: f64,
    pub segment_start: bool,
}

impl Pipeline {
    /// `source`: "desktop" or "app" (then `app` names it).
    pub fn new(epoch: u16, source: &str, app: Option<&str>) -> Result<Pipeline, String> {
        let enc = OpusEncoder::new()?;
        let format = format_payload(&AudioFormat {
            codec: Some(OPUS.into()),
            sample_rate: Some(i64::from(SAMPLE_RATE)),
            channels: Some(CHANNELS as i64),
            frames_per_packet: Some(FRAMES_PER_PACKET as i64),
            priming_frames: Some(enc.priming as i64),
            bitrate: Some(i64::from(BITRATE)),
            epoch: Some(i64::from(epoch)),
            source: Some(source.into()),
            app: app.map(Into::into),
            ..Default::default()
        });
        let pack = Packetizer::new(FRAMES_PER_PACKET, enc.priming, CHANNELS, SAMPLE_RATE);
        Ok(Pipeline { epoch, seq: 0, pack, enc, format })
    }

    pub fn epoch(&self) -> u16 {
        self.epoch
    }

    /// Type 1's payload for this epoch.
    pub fn format(&self) -> &[u8] {
        &self.format
    }

    pub fn gaps(&self) -> usize {
        self.pack.gaps
    }

    /// The packets this chunk completes, one message each.
    pub fn push(&mut self, chunk: &Chunk) -> Result<Vec<Packet>, String> {
        let mut out = Vec::new();
        for b in self.pack.push(chunk) {
            if b.segment_start {
                self.enc.reset();
            }
            let p = self.enc.encode(&b.samples)?;
            out.push(Packet {
                payload: packets_payload(self.epoch, self.seq, b.segment_start, &[&p]),
                time: b.time,
                segment_start: b.segment_start,
            });
            self.seq = self.seq.wrapping_add(1);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sill_wire::audio::{parse, Message};

    #[test]
    fn format_then_numbered_packets_with_the_segment_flag() {
        let mut p = Pipeline::new(7, "desktop", None).unwrap();
        let Some(Message::Format(f)) = parse(p.format()) else { panic!() };
        assert_eq!(f.codec.as_deref(), Some("opus"));
        assert_eq!(
            (f.sample_rate, f.channels, f.frames_per_packet, f.epoch),
            (Some(48000), Some(2), Some(480), Some(7))
        );
        assert!(f.priming_frames.unwrap() > 0 && f.cookie.is_none());
        let c = |t: f64| Chunk { samples: vec![0.01; 960 * 2], channels: 2, sample_rate: 48_000, time: t };
        let a = p.push(&c(0.0)).unwrap();
        let b = p.push(&c(0.02)).unwrap();
        let gap = p.push(&c(5.0)).unwrap();
        let seqs: Vec<(u32, bool)> = a
            .iter()
            .chain(&b)
            .chain(&gap)
            .map(|x| match parse(&x.payload) {
                Some(Message::Packets { epoch: 7, seq, segment_start, packets }) => {
                    assert_eq!(packets.len(), 1);
                    assert!(x.payload.len() <= sill_wire::audio::MAX_PACKETS_PAYLOAD);
                    (seq, segment_start)
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(seqs, vec![(0, true), (1, false), (2, false), (3, false), (4, true), (5, false)]);
        assert_eq!(p.gaps(), 1);
    }
}
