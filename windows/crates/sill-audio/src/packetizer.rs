//! Chunks of PCM become blocks of exactly one packet's frames (upstream AudioPacketizer).
//!
//! Continuity: a chunk is expected where the one before it ended (its time + its frames ÷ the
//! rate). Within a quarter of a chunk of that, it is appended as it is (time stamp jitter). Any
//! other chunk, later or earlier, ends the segment: what was short of a block is dropped (never
//! padded), and a new segment starts at this chunk, whose first block carries the segment flag
//! (the encoder is reset before it and the device drops the format's priming). Each block is
//! stamped with the time of segment frame `index × F − priming`, from the anchor of the chunk it
//! falls in: the input frame the packet's first decoded sample is.

/// Interleaved float PCM and the time (seconds, any clock) of its first frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub samples: Vec<f32>,
    pub channels: usize,
    pub sample_rate: u32,
    pub time: f64,
}

impl Chunk {
    pub fn frames(&self) -> usize {
        self.samples.len().checked_div(self.channels).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub samples: Vec<f32>,
    /// Its number in its segment, from 0.
    pub index: usize,
    pub segment_start: bool,
    pub time: f64,
}

#[derive(Debug)]
pub struct Packetizer {
    pub frames_per_packet: usize,
    pub priming: usize,
    pub channels: usize,
    pub sample_rate: u32,
    /// Segments begun after a gap.
    pub gaps: usize,
    fifo: Vec<f32>,
    anchors: Vec<(i64, f64)>,
    segment_frames: i64,
    blocks_made: usize,
    expected: Option<f64>,
}

impl Packetizer {
    pub fn new(frames_per_packet: usize, priming: usize, channels: usize, sample_rate: u32) -> Packetizer {
        Packetizer {
            frames_per_packet,
            priming,
            channels,
            sample_rate,
            gaps: 0,
            fifo: Vec::new(),
            anchors: Vec::new(),
            segment_frames: 0,
            blocks_made: 0,
            expected: None,
        }
    }

    /// The chunk is of this epoch's format.
    pub fn takes(&self, c: &Chunk) -> bool {
        c.channels == self.channels && c.sample_rate == self.sample_rate
    }

    /// The blocks this chunk completes, in order.
    pub fn push(&mut self, c: &Chunk) -> Vec<Block> {
        let frames = c.frames();
        if frames == 0 || !self.takes(c) {
            return Vec::new();
        }
        let rate = f64::from(self.sample_rate);
        let tolerance = 0.25 * frames as f64 / rate;
        let contiguous = self.expected.is_some_and(|e| (c.time - e).abs() <= tolerance);
        if !contiguous {
            if self.expected.is_some() {
                self.gaps += 1;
            }
            self.fifo.clear();
            self.anchors.clear();
            self.segment_frames = 0;
            self.blocks_made = 0;
        }
        self.anchors.push((self.segment_frames, c.time));
        self.fifo.extend_from_slice(&c.samples[..frames * self.channels]);
        self.segment_frames += frames as i64;
        self.expected = Some(c.time + frames as f64 / rate);
        let mut out = Vec::new();
        let n = self.frames_per_packet * self.channels;
        while self.fifo.len() >= n {
            let index = self.blocks_made;
            let frame = (index * self.frames_per_packet) as i64 - self.priming as i64;
            out.push(Block {
                samples: self.fifo.drain(..n).collect(),
                index,
                segment_start: index == 0,
                time: self.time_of(frame),
            });
            self.blocks_made += 1;
        }
        let next = (self.blocks_made * self.frames_per_packet) as i64 - self.priming as i64;
        while self.anchors.len() >= 2 && self.anchors[1].0 <= next {
            self.anchors.remove(0);
        }
        out
    }

    fn time_of(&self, frame: i64) -> f64 {
        let mut a = self.anchors[0];
        for &x in &self.anchors[1..] {
            if x.0 <= frame {
                a = x;
            }
        }
        a.1 + (frame - a.0) as f64 / f64::from(self.sample_rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(frames: usize, time: f64, v: f32) -> Chunk {
        Chunk { samples: vec![v; frames * 2], channels: 2, sample_rate: 48_000, time }
    }

    #[test]
    fn blocks_of_one_packet_stamped_before_the_priming() {
        let mut p = Packetizer::new(480, 312, 2, 48_000);
        // WASAPI hands 10 ms; here 441 frames at a time, as a 44.1 kHz-shaped period would.
        let mut blocks = Vec::new();
        let mut t = 10.0;
        for _ in 0..4 {
            blocks.extend(p.push(&chunk(441, t, 0.1)));
            t += 441.0 / 48_000.0;
        }
        assert_eq!(blocks.len(), 3, "1764 frames: three blocks of 480");
        assert!(blocks[0].segment_start && !blocks[1].segment_start);
        assert!((blocks[0].time - (10.0 - 312.0 / 48_000.0)).abs() < 1e-9);
        assert!((blocks[1].time - (10.0 + 168.0 / 48_000.0)).abs() < 1e-9);
        assert_eq!(blocks[2].index, 2);
        assert_eq!(p.gaps, 0);
    }

    #[test]
    fn a_gap_starts_a_segment_and_drops_the_rest() {
        let mut p = Packetizer::new(480, 312, 2, 48_000);
        assert_eq!(p.push(&chunk(600, 0.0, 0.1)).len(), 1);
        // Jitter within a quarter chunk: contiguous.
        assert_eq!(p.push(&chunk(480, 600.0 / 48_000.0 + 0.001, 0.1)).len(), 1);
        // A buffer lost: a whole chunk late.
        let b = p.push(&chunk(480, 1.0, 0.2));
        assert_eq!(b.len(), 1);
        assert!(b[0].segment_start, "a new segment");
        assert!(b[0].samples.iter().all(|&s| s == 0.2), "what was short of a block was dropped");
        assert_eq!(p.gaps, 1);
    }

    #[test]
    fn other_formats_are_not_taken() {
        let mut p = Packetizer::new(480, 0, 2, 48_000);
        let c = Chunk { samples: vec![0.0; 960], channels: 2, sample_rate: 44_100, time: 0.0 };
        assert!(!p.takes(&c));
        assert!(p.push(&c).is_empty());
    }
}
