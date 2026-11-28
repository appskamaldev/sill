//! The PC's sound for the devices (kind 43; FORK EXTENSION: Opus, PROTOCOL.md §12).
//!
//! - `packetizer`: PCM chunks in, blocks of exactly one packet's frames out, each stamped with the
//!   time of the sample its packet decodes to first; a gap in the capture starts a new segment
//!   (upstream AudioPacketizer, unchanged rules).
//! - `encoder`: libopus (BSD-3-Clause, through the `opus` crate) at 48 kHz stereo, 10 ms packets,
//!   128 kbps, low-delay mode and a low complexity.
//! - `pipeline`: the epochs (a new encoder is a new epoch), the format message before an epoch's
//!   first packet, and each packet's message.
//! - `capture` (Windows): WASAPI loopback of the default output, converted to 48 kHz float stereo
//!   by Windows.

pub mod encoder;
pub mod packetizer;
pub mod pipeline;

#[cfg(windows)]
pub mod capture;

/// The sample rate, channels and packet size every epoch uses.
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
pub const FRAMES_PER_PACKET: usize = 480;
pub const BITRATE: i32 = 128_000;
