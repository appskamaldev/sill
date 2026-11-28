//! Capture → NV12 or BGRA on the GPU → hardware HEVC, for one source (a monitor or a window).
//! It runs in the capture helper process (`helper`), never in the host: everything it loads (D3D11,
//! the video processor, Media Foundation or oneVPL and their driver libraries) goes when the helper
//! exits, a few seconds after the last viewer.
//!
//! Latency over quality: the capture's newest frame wins (older waiting ones are released
//! unseen), frames are paced to the stream's fps, and a keyframe wanted on a still screen
//! re-encodes the last picture.

use sill_capture::{Capture, Converter, Gpu, Monitor};
use sill_encode::mf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tracing::info;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderChoice {
    /// oneVPL (Intel), else Media Foundation.
    Auto,
    Vpl,
    Mf,
}

impl EncoderChoice {
    pub fn word(self) -> &'static str {
        match self {
            EncoderChoice::Auto => "auto",
            EncoderChoice::Vpl => "vpl",
            EncoderChoice::Mf => "mf",
        }
    }
    pub fn from_word(w: &str) -> Option<EncoderChoice> {
        match w {
            "auto" => Some(EncoderChoice::Auto),
            "vpl" => Some(EncoderChoice::Vpl),
            "mf" => Some(EncoderChoice::Mf),
            _ => None,
        }
    }
}

/// What a pipeline captures and how, as the host asks the helper for it (one line of text).
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// `None`: the monitor named `monitor`; `Some`: this window (id, HWND).
    pub window: Option<(u32, isize)>,
    pub monitor: String,
    pub fraction: f64,
    pub fps: u32,
    pub bitrate: u32,
    pub bgra: bool,
    pub encoder: EncoderChoice,
}

impl Config {
    /// `monitor=\\.\DISPLAY1 window=- fraction=1 fps=60 bitrate=15000000 bgra=1 encoder=auto`
    pub fn line(&self) -> String {
        let window = self.window.map_or("-".to_string(), |(id, h)| format!("{id}:{h}"));
        format!(
            "monitor={} window={window} fraction={} fps={} bitrate={} bgra={} encoder={}",
            self.monitor,
            self.fraction,
            self.fps,
            self.bitrate,
            u8::from(self.bgra),
            self.encoder.word()
        )
    }

    pub fn parse(line: &str) -> Option<Config> {
        let mut c = Config {
            window: None,
            monitor: String::new(),
            fraction: 1.0,
            fps: 60,
            bitrate: 15_000_000,
            bgra: false,
            encoder: EncoderChoice::Auto,
        };
        for part in line.split_whitespace() {
            let (k, v) = part.split_once('=')?;
            match k {
                "monitor" => c.monitor = v.to_string(),
                "window" if v == "-" => c.window = None,
                "window" => {
                    let (id, h) = v.split_once(':')?;
                    c.window = Some((id.parse().ok()?, h.parse().ok()?));
                }
                "fraction" => c.fraction = v.parse().ok().filter(|f: &f64| f.is_finite() && *f > 0.0 && *f <= 1.0)?,
                "fps" => c.fps = v.parse().ok().filter(|f| (1..=240).contains(f))?,
                "bitrate" => c.bitrate = v.parse().ok()?,
                "bgra" => c.bgra = v == "1",
                "encoder" => c.encoder = EncoderChoice::from_word(v)?,
                _ => return None,
            }
        }
        Some(c)
    }
}

/// What a step produced, for the host.
pub enum Ev {
    /// A captured frame was taken (`superseded`: the one before it was never encoded).
    Captured { superseded: bool },
    /// BGRA → NV12 (or the BGRA copy) took this long.
    Converted { us: u64 },
    /// An encoded access unit (Annex-B as the encoder wrote it), the encode's time and how long
    /// ago its picture was captured.
    Au { annexb: Vec<u8>, encode_us: u64, age_us: u64 },
    /// The source's size changed: the host rebuilds.
    Resized,
}

/// The encoder a pipeline drives: Intel oneVPL directly, or Media Foundation's hardware MFT
/// (one at a time; the Intel MFT's cycle held the stream near 30 fps, ADR-9).
enum Enc {
    Vpl(sill_encode::vpl::Encoder),
    Mf(mf::Encoder),
}

impl Enc {
    fn name(&self) -> &str {
        match self {
            Enc::Vpl(e) => &e.name,
            Enc::Mf(e) => &e.name,
        }
    }
    fn bitrate(&self) -> u32 {
        match self {
            Enc::Vpl(e) => e.settings.bitrate,
            Enc::Mf(e) => e.settings.bitrate,
        }
    }
    /// The step does not wait for the output after a submit.
    fn pipelined(&self) -> bool {
        matches!(self, Enc::Vpl(_))
    }
    fn ready(&mut self) -> Result<bool, String> {
        match self {
            Enc::Vpl(e) => e.ready(Duration::ZERO),
            Enc::Mf(e) => e.ready(Duration::ZERO).map_err(|e| e.to_string()),
        }
    }
    fn force_keyframe(&mut self) {
        match self {
            Enc::Vpl(e) => e.force_keyframe(),
            Enc::Mf(e) => e.force_keyframe(),
        }
    }
    fn submit(
        &mut self,
        t: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        at: i64,
        d: i64,
    ) -> Result<(), String> {
        match self {
            Enc::Vpl(e) => e.submit(t, at, d),
            Enc::Mf(e) => e.submit(t, at, d).map_err(|e| e.to_string()),
        }
    }
    fn output(&mut self, wait: Duration) -> Result<Option<mf::Output>, String> {
        match self {
            Enc::Vpl(e) => e.output(wait),
            Enc::Mf(e) => e.output(wait).map_err(|e| e.to_string()),
        }
    }
}

/// What the helper says once its pipeline runs (the host's "Capture:" line).
pub struct Built {
    pub source_size: (u32, u32),
    pub size: (u32, u32),
    pub encoder: String,
    pub adapter: String,
    pub bitrate: u32,
    pub bgra: bool,
    pub monitor: String,
    pub refresh_hz: u32,
    pub dpi_scale: f64,
}

pub struct Pipeline {
    /// The 1 ms timer the encoder needs.
    _timer: sill_capture::FineTimer,
    gpu: Gpu,
    monitor: Monitor,
    capture: Capture,
    wake: mpsc::Receiver<()>,
    converter: Converter,
    encoder: Enc,
    size: (u32, u32),
    fps: u32,
    bgra: bool,
    /// The newest NV12 picture, encoded again when a keyframe is wanted on a still screen.
    last: Option<sill_capture::Texture>,
    /// A new picture waits to be encoded.
    fresh: bool,
    keyframe_wanted: bool,
    next_slot: Instant,
    frame_index: i64,
    /// When each frame the encoder holds went in, and when its picture was captured, oldest first.
    in_flight: std::collections::VecDeque<(Instant, Instant)>,
    /// When the picture in `last` was captured.
    last_captured: Option<Instant>,
}

impl Pipeline {
    pub fn new(c: &Config) -> Result<Pipeline, String> {
        let monitor = sill_capture::monitors()
            .into_iter()
            .find(|m| m.device == c.monitor)
            .or_else(sill_capture::primary_monitor)
            .ok_or("no monitor")?;
        let gpu = Gpu::new().map_err(|e| format!("no D3D11 hardware device ({e})"))?;
        let (tx, wake) = mpsc::sync_channel::<()>(1);
        let on_frame = move || {
            let _ = tx.try_send(());
        };
        let capture = match c.window {
            None => Capture::start(&gpu, &monitor, on_frame)
                .map_err(|e| format!("Windows Graphics Capture refused the monitor ({e})"))?,
            Some((id, hwnd)) => Capture::start_window(&gpu, hwnd, on_frame)
                .map_err(|e| format!("Windows Graphics Capture refused window {id} ({e})"))?,
        };
        let fps = c.fps;
        let size = sill_capture::stream_size(capture.width, capture.height, c.fraction);
        let converter = Converter::new(&gpu, capture.width, capture.height, size.0, size.1)
            .map_err(|e| format!("the GPU video processor refused BGRA to NV12 ({e})"))?;
        let per_stream = (u64::from(c.bitrate) * u64::from(fps) / 60).clamp(500_000, u64::from(u32::MAX)) as u32;
        let nv12 = mf::Settings { width: size.0, height: size.1, fps, bitrate: per_stream, bgra_input: false };
        let vpl = if c.encoder == EncoderChoice::Mf {
            None
        } else {
            match sill_encode::vpl::Encoder::new(&gpu.device, nv12) {
                Ok(e) => Some(e),
                Err(e) if c.encoder == EncoderChoice::Vpl => {
                    return Err(format!("oneVPL refused {}×{} at {fps} fps ({e})", size.0, size.1));
                }
                Err(e) => {
                    info!("oneVPL is not available ({e}); Media Foundation's encoder instead.");
                    None
                }
            }
        };
        // oneVPL takes NV12 (converted on the video processor); Media Foundation's may take BGRA.
        let bgra_ok = vpl.is_none() && c.bgra && size == (capture.width, capture.height);
        let encoder =
            match vpl {
                Some(e) => Enc::Vpl(e),
                None => {
                    mf::startup().map_err(|e| format!("Media Foundation did not start ({e})"))?;
                    Enc::Mf(mf::Encoder::new(&gpu.device, mf::Settings { bgra_input: bgra_ok, ..nv12 }).map_err(
                        |e| format!("no hardware HEVC encoder took {}×{} at {fps} fps ({e})", size.0, size.1),
                    )?)
                }
            };
        Ok(Pipeline {
            _timer: sill_capture::FineTimer::new(),
            gpu,
            monitor,
            capture,
            wake,
            converter,
            encoder,
            size,
            fps,
            bgra: bgra_ok,
            last: None,
            fresh: false,
            keyframe_wanted: true,
            next_slot: Instant::now(),
            frame_index: 0,
            in_flight: std::collections::VecDeque::new(),
            last_captured: None,
        })
    }

    pub fn built(&self) -> Built {
        Built {
            source_size: (self.capture.width, self.capture.height),
            size: self.size,
            encoder: self.encoder.name().to_string(),
            adapter: self.gpu.adapter.clone(),
            bitrate: self.encoder.bitrate(),
            bgra: self.bgra,
            monitor: self.monitor.device.clone(),
            refresh_hz: self.monitor.refresh_hz,
            dpi_scale: self.monitor.dpi_scale,
        }
    }

    /// The next picture is a keyframe.
    pub fn want_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    pub fn step(&mut self, emit: &mut dyn FnMut(Ev)) -> Result<(), String> {
        // Sleep until a frame arrives or the next slot comes (when a picture waits for one); poll
        // every 2 ms while the encoder holds a frame, so its output goes out as soon as it is out.
        let mut wait = if self.fresh || (self.keyframe_wanted && self.last.is_some()) {
            self.next_slot.saturating_duration_since(Instant::now())
        } else {
            Duration::from_millis(50)
        };
        if !self.in_flight.is_empty() {
            wait = wait.min(Duration::from_millis(2));
        }
        let _ = self.wake.recv_timeout(wait);
        // Every output first: the MFT asks for no more input while one waits to be taken (a slow
        // keyframe missed a 50 ms wait and stalled the stream for good, Duo test 2026-11-27).
        self.drain(emit, Duration::ZERO)?;
        if let Some((t, _)) = self.in_flight.front() {
            if t.elapsed() > Duration::from_secs(2) {
                return Err("the encoder has held a frame for 2 s".into());
            }
        }
        if let Some(frame) = self.capture.newest().map_err(|e| format!("taking a frame: {e}"))? {
            emit(Ev::Captured { superseded: self.fresh });
            if (frame.width, frame.height) != (self.capture.width, self.capture.height) {
                // A resized window (or a new monitor mode): the host rebuilds at once.
                emit(Ev::Resized);
                return Ok(());
            }
            let t = Instant::now();
            let nv12 = if self.bgra {
                self.converter.copy_bgra(&frame).map_err(|e| format!("BGRA copy: {e}"))?
            } else {
                self.converter.convert(&frame).map_err(|e| format!("BGRA to NV12: {e}"))?
            };
            emit(Ev::Converted { us: t.elapsed().as_micros() as u64 });
            self.last = Some(nv12);
            self.last_captured = Some(frame.captured);
            self.fresh = true;
        }
        let due = Instant::now() >= self.next_slot;
        let Some(nv12) = self.last.clone() else { return Ok(()) };
        if !due || !(self.fresh || self.keyframe_wanted) {
            return Ok(());
        }
        if !self.encoder.ready().map_err(|e| format!("encoder: {e}"))? {
            return Ok(());
        }
        if self.keyframe_wanted {
            self.encoder.force_keyframe();
        }
        let interval = 10_000_000 / i64::from(self.fps);
        self.encoder.submit(&nv12, self.frame_index * interval, interval).map_err(|e| format!("encoder input: {e}"))?;
        let now = Instant::now();
        // A still screen's picture encoded again (a keyframe) is timed from now, not its capture.
        let captured = if self.fresh { self.last_captured.unwrap_or(now) } else { now };
        self.in_flight.push_back((now, captured));
        self.frame_index += 1;
        self.fresh = false;
        self.keyframe_wanted = false;
        let slot = Duration::from_secs_f64(1.0 / f64::from(self.fps));
        self.next_slot = (self.next_slot + slot).max(Instant::now() + slot / 2);
        // Media Foundation's low-latency mode: one AU per input, some milliseconds later; what is
        // not out within 40 ms is taken by a later step. oneVPL: the 2 ms steps take its outputs.
        let wait = if self.encoder.pipelined() { Duration::ZERO } else { Duration::from_millis(40) };
        self.drain(emit, wait)
    }

    /// Takes every output the encoder has, waiting up to `first` for one.
    fn drain(&mut self, emit: &mut dyn FnMut(Ev), first: Duration) -> Result<(), String> {
        let mut wait = first;
        loop {
            match self.encoder.output(wait) {
                Ok(Some(out)) => {
                    let (submitted, captured) = self.in_flight.pop_front().unwrap_or((Instant::now(), Instant::now()));
                    emit(Ev::Au {
                        annexb: out.annexb,
                        encode_us: submitted.elapsed().as_micros() as u64,
                        age_us: captured.elapsed().as_micros() as u64,
                    });
                    wait = Duration::ZERO;
                }
                Ok(None) => return Ok(()),
                Err(e) => return Err(format!("encoder output: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_line_round_trips_and_refuses_nonsense() {
        let c = Config {
            window: Some((42, 0x1234)),
            monitor: r"\\.\DISPLAY2".into(),
            fraction: 0.5,
            fps: 60,
            bitrate: 15_000_000,
            bgra: true,
            encoder: EncoderChoice::Vpl,
        };
        assert_eq!(Config::parse(&c.line()), Some(c.clone()));
        let d = Config { window: None, encoder: EncoderChoice::Auto, ..c };
        assert_eq!(Config::parse(&d.line()), Some(d));
        assert_eq!(Config::parse("fps=0"), None);
        assert_eq!(Config::parse("fraction=2"), None);
        assert_eq!(Config::parse("encoder=x264"), None);
        assert_eq!(Config::parse("what=1"), None);
    }
}
