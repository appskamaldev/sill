//! libopus (BSD-3-Clause; the `opus` crate, MIT/Apache, builds it from source) at 48 kHz stereo:
//! 10 ms packets, 128 kbps VBR, the restricted low-delay mode (CELT only: no SILK lookahead, so
//! the smallest delay; it is for sound of every kind, not speech), complexity 5 (about half the
//! CPU of 10, and still transparent at 128 kbps).

use crate::{BITRATE, FRAMES_PER_PACKET, SAMPLE_RATE};

pub const COMPLEXITY: i32 = 5;

pub struct OpusEncoder {
    enc: opus::Encoder,
    /// The decoded frames a segment starts with that are the codec's own (`OPUS_GET_LOOKAHEAD`).
    pub priming: usize,
    out: Vec<u8>,
}

impl OpusEncoder {
    pub fn new() -> Result<OpusEncoder, String> {
        let mut enc = opus::Encoder::new(SAMPLE_RATE, opus::Channels::Stereo, opus::Application::LowDelay)
            .map_err(|e| e.to_string())?;
        enc.set_bitrate(opus::Bitrate::Bits(BITRATE)).map_err(|e| e.to_string())?;
        enc.set_complexity(COMPLEXITY).map_err(|e| e.to_string())?;
        let priming = enc.get_lookahead().map_err(|e| e.to_string())?.max(0) as usize;
        Ok(OpusEncoder { enc, priming, out: vec![0; 4000] })
    }

    /// One packet of `FRAMES_PER_PACKET` interleaved stereo frames.
    pub fn encode(&mut self, samples: &[f32]) -> Result<Vec<u8>, String> {
        if samples.len() != FRAMES_PER_PACKET * 2 {
            return Err(format!("{} samples, not {}", samples.len(), FRAMES_PER_PACKET * 2));
        }
        let n = self.enc.encode_float(samples, &mut self.out).map_err(|e| e.to_string())?;
        Ok(self.out[..n].to_vec())
    }

    /// Before a segment's first block: start clean, as upstream resets its converter.
    pub fn reset(&mut self) {
        let _ = self.enc.reset_state();
    }
}

/// libopus's version string, for the log.
pub fn version() -> &'static str {
    opus::version()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_comes_back_after_the_priming() {
        let mut e = OpusEncoder::new().unwrap();
        assert!(e.priming > 0 && e.priming < 1000, "lookahead {}", e.priming);
        let mut d = opus::Decoder::new(SAMPLE_RATE, opus::Channels::Stereo).unwrap();
        let tone = |i: usize| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.5;
        let mut decoded = Vec::new();
        let mut biggest = 0;
        for k in 0..50 {
            let block: Vec<f32> = (0..FRAMES_PER_PACKET).flat_map(|i| [tone(k * 480 + i); 2]).collect();
            let p = e.encode(&block).unwrap();
            biggest = biggest.max(p.len());
            let mut out = vec![0f32; FRAMES_PER_PACKET * 2];
            let n = d.decode_float(&p, &mut out, false).unwrap();
            assert_eq!(n, FRAMES_PER_PACKET);
            decoded.extend_from_slice(&out);
        }
        assert!(biggest < 400, "about 160 bytes a packet at 128 kbps, got {biggest}");
        // Past the priming, the decoded tone follows the input, delayed by the lookahead.
        let mut err = 0f32;
        let mut energy = 0f32;
        for i in 10_000..20_000 {
            let want = tone(i - e.priming);
            err += (decoded[i * 2] - want).powi(2);
            energy += want.powi(2);
        }
        assert!(err / energy < 0.01, "SNR too low: {}", err / energy);
        assert!(!version().is_empty());
    }
}
