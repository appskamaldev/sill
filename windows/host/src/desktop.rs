//! The picture (Windows): the Desktop's monitor or one window → WGC → BGRA or NV12 on the GPU →
//! hardware HEVC → `Hub::deliver`. The capture and the encoder run in the capture helper process
//! (`helper`, `pipeline`); this thread decides what it captures and publishes what it makes. It
//! starts a helper when a session starts viewing, a new one when the source (the hub's `active`),
//! the size, the wanted frame rate or the bitrate changes, and ends it a few seconds after the last
//! viewer leaves, so the host's memory goes back to idle.
//!
//! A streamed window is fitted to the device's panel when the device sends a text scale (the
//! upstream viewport fit, which keeps text 1:1 and crisp). It is put back when it stops being the
//! source, the fit ends, or the host quits.

use crate::catalog::Catalog;
use crate::helper::{Msg, Remote};
use crate::pipeline::Config;
pub use crate::pipeline::EncoderChoice;
use sill_encode::annexb;
use sill_net::stats::Stats;
use sill_net::{Encoded, Hub};
use sill_wire::StreamSource;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// The pipeline stays this long after the last viewer leaves (a quick reconnect reuses it).
const IDLE_TEARDOWN: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// A cap on the share of the source's pixels (`--capture-scale`, 1 = none), on top of the
    /// devices' Retina or Standard.
    pub capture_scale: f64,
    /// Give the encoder the captured BGRA (it converts on its own engine) instead of converting to
    /// NV12 on the video processor first. Full size only (a scaled stream still goes through the
    /// video processor). On Intel Arc at 1920×1200 this cut capture → sent from about 37 ms to 22 ms
    /// and freed the video processor (2026-11-27); `--encoder-input nv12` turns it off.
    pub bgra_input: bool,
    /// Which encoder (`--encoder`): oneVPL when this PC has it, else Media Foundation's.
    pub encoder: EncoderChoice,
}

/// What is captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Monitor,
    Window { id: u32, hwnd: isize },
}

/// The window fitted to the device's panel, and how to put it back.
struct Fit {
    hwnd: isize,
    original: windows::Win32::Foundation::RECT,
    /// The visible frame size asked for, in physical pixels.
    asked: (i32, i32),
}

#[derive(Default)]
struct Fitter {
    fit: Option<Fit>,
    last_check: Option<Instant>,
}

impl Fitter {
    /// Fits the streamed window `hwnd` to `viewport` (points and text scale), or puts a fitted window
    /// back when it is no longer the source or the fit ended. At most every 250 ms.
    fn update(&mut self, hwnd: Option<isize>, viewport: Option<(f64, f64, f64)>) {
        if self.last_check.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        self.last_check = Some(Instant::now());
        use sill_catalog::window_ops as ops;
        if let Some(f) = &self.fit {
            if hwnd != Some(f.hwnd) || viewport.is_none() {
                self.restore();
            }
        }
        let (Some(h), Some((vw, vh, scale))) = (hwnd, viewport) else { return };
        if !ops::is_window(h) || ops::is_maximized(h) {
            return;
        }
        let dpi = sill_catalog::windows_list::dpi_scale_of(windows::Win32::Foundation::HWND(h as *mut _));
        // Upstream: round(panel / scale) points; here points are DIPs.
        // Even pixel sides: the stream needs them, and a window of exactly the stream's size keeps
        // the encoder's BGRA input (an odd side was cut by one and went through the video processor).
        let even = |v: f64| ((v.round() as i32) / 2) * 2;
        let want = (even((vw / scale).round() * dpi), even((vh / scale).round() * dpi));
        if want.0 < 100 || want.1 < 100 {
            return;
        }
        let Some(frame) = sill_catalog::windows_list::frame_of(windows::Win32::Foundation::HWND(h as *mut _)) else {
            return;
        };
        let cur = (frame.right - frame.left, frame.bottom - frame.top);
        let tol = (2.0 * dpi).ceil() as i32;
        if (cur.0 - want.0).abs() <= tol && (cur.1 - want.1).abs() <= tol {
            return;
        }
        if self.fit.is_none() {
            let Some(original) = ops::outer_rect(h) else { return };
            self.fit = Some(Fit { hwnd: h, original, asked: want });
        }
        match ops::set_frame_size(h, want.0, want.1) {
            Ok(moved) => {
                if let Some(f) = &mut self.fit {
                    f.asked = want;
                }
                info!(
                    "Window fitted to the device: {}×{} DIPs ({}×{} px) for a {:.0}×{:.0} pt panel at scale {scale}{}.",
                    (vw / scale).round(),
                    (vh / scale).round(),
                    want.0,
                    want.1,
                    vw,
                    vh,
                    if moved { ", moved to stay on screen" } else { "" }
                );
            }
            Err(e) => warn!("Window fit refused: {e}"),
        }
    }

    /// Puts the fitted window back, unless it is gone or someone resized it since (upstream
    /// WindowRestore: "resized on the Mac" is left alone).
    fn restore(&mut self) {
        use sill_catalog::window_ops as ops;
        let Some(f) = self.fit.take() else { return };
        if !ops::is_window(f.hwnd) {
            return;
        }
        let h = windows::Win32::Foundation::HWND(f.hwnd as *mut _);
        let dpi = sill_catalog::windows_list::dpi_scale_of(h);
        let tol = (2.0 * dpi).ceil() as i32;
        let ours = sill_catalog::windows_list::frame_of(h).is_some_and(|r| {
            ((r.right - r.left) - f.asked.0).abs() <= tol && ((r.bottom - r.top) - f.asked.1).abs() <= tol
        });
        if !ours {
            info!("Window not put back: it was resized on this PC since the fit.");
            return;
        }
        match ops::set_outer_rect(f.hwnd, f.original) {
            Ok(()) => info!("Window put back to its own size."),
            Err(e) => warn!("Window could not be put back: {e}"),
        }
    }
}

/// Starts the picture's thread; it runs until `stop` is set.
pub fn spawn(
    hub: Arc<Hub>,
    catalog: Arc<Catalog>,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    now_us: impl Fn() -> u64 + Send + 'static,
    o: Options,
) {
    let _ = std::thread::Builder::new().name("sill-desktop".into()).spawn(move || {
        let mut running: Option<Running> = None;
        let mut idle_since: Option<Instant> = None;
        let mut retry_at: Option<Instant> = None;
        let mut fitter = Fitter::default();
        while !stop.load(Ordering::Relaxed) {
            let target = match hub.source() {
                StreamSource::Desktop => Some(Target::Monitor),
                StreamSource::Window(id) => catalog.hwnd(id).map(|hwnd| Target::Window { id, hwnd }),
                StreamSource::None => None,
            };
            let window = match target {
                Some(Target::Window { hwnd, .. }) => Some(hwnd),
                _ => None,
            };
            fitter.update(if hub.streaming() { window } else { None }, *hub.viewport.borrow());
            let Some(target) = target.filter(|_| hub.streaming()) else {
                if running.is_some() {
                    let since = *idle_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= IDLE_TEARDOWN || hub.source() == StreamSource::None {
                        info!("Capture stopped: nothing to stream.");
                        running = None;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            idle_since = None;
            let monitor = match crate::displays::desktop_monitor(&hub) {
                Some(m) => m,
                None => {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            let video = hub.video();
            let fps = sill_capture::stream_fps(hub.max_fps(), video.max_fps, monitor.refresh_hz);
            let dpi = match target {
                Target::Monitor => monitor.dpi_scale,
                Target::Window { hwnd, .. } => {
                    sill_catalog::windows_list::dpi_scale_of(windows::Win32::Foundation::HWND(hwnd as *mut _))
                }
            };
            let fraction = sill_capture::scale_fraction(video.capture_scale, dpi) * o.capture_scale;
            let bitrate = video.bitrate.clamp(500_000, 200_000_000) as u32;
            let config = Config {
                window: match target {
                    Target::Window { id, hwnd } => Some((id, hwnd)),
                    Target::Monitor => None,
                },
                monitor: monitor.device.clone(),
                fraction,
                fps,
                bitrate,
                bgra: o.bgra_input,
                encoder: o.encoder,
            };
            let stale = running.as_ref().map(|r| {
                if r.config.window != config.window {
                    Some("The source changes: rebuilding the pipeline.")
                } else if r.resized {
                    Some("The source's size changed: rebuilding the pipeline.")
                } else if target == Target::Monitor
                    && (r.config.monitor != config.monitor || r.monitor_size != (monitor.width, monitor.height))
                {
                    Some("The source changes: rebuilding the pipeline.")
                } else if r.config != config {
                    Some("The picture's settings changed: rebuilding the pipeline.")
                } else {
                    None
                }
            });
            if let Some(Some(why)) = stale {
                info!("{why}");
                running = None;
            }
            if running.is_none() {
                if retry_at.is_some_and(|t| Instant::now() < t) {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                match Remote::start(&config) {
                    Ok(remote) => {
                        let b = &remote.built;
                        let what = match target {
                            Target::Monitor => format!(
                                "{} {}×{} at {} Hz (scale {:.2})",
                                b.monitor, b.source_size.0, b.source_size.1, b.refresh_hz, b.dpi_scale
                            ),
                            Target::Window { id, .. } => {
                                format!("window {id} {}×{} px (scale {:.2})", b.source_size.0, b.source_size.1, dpi)
                            }
                        };
                        info!(
                            "Capture: {what} → {}×{} at up to {} fps, {} kbit/s, {} on {}{} (capture helper).",
                            b.size.0,
                            b.size.1,
                            fps,
                            b.bitrate / 1000,
                            b.encoder,
                            b.adapter,
                            if b.bgra { ", BGRA input" } else { "" }
                        );
                        hub.set_picture(match target {
                            Target::Monitor => {
                                format!("the desktop streams at {}×{} up to {} fps", b.size.0, b.size.1, fps)
                            }
                            Target::Window { id, .. } => {
                                format!("window {id} streams at {}×{} up to {} fps", b.size.0, b.size.1, fps)
                            }
                        });
                        hub.request_keyframe();
                        retry_at = None;
                        let publisher = Publisher { bgra: b.bgra, parameter_sets: None, keyframe_wanted: false };
                        running = Some(Running {
                            remote,
                            config,
                            monitor_size: (monitor.width, monitor.height),
                            resized: false,
                            publisher,
                        });
                    }
                    Err(e) => {
                        warn!("Capture could not start: {e}. Retrying in 2 s.");
                        retry_at = Some(Instant::now() + Duration::from_secs(2));
                        continue;
                    }
                }
            }
            let r = running.as_mut().expect("started above");
            if let Err(e) = r.step(&hub, &stats, &now_us) {
                warn!("Capture failed: {e}. Rebuilding.");
                running = None;
                retry_at = Some(Instant::now() + Duration::from_secs(1));
            }
        }
        // Quitting: the helper ends with `running`; a fitted window goes back to its own size.
        drop(running);
        fitter.last_check = None;
        fitter.restore();
    });
}

/// A helper running one pipeline, and what the host keeps of it.
struct Running {
    remote: Remote,
    config: Config,
    /// The monitor's size when it started (a new mode rebuilds).
    monitor_size: (u32, u32),
    /// The helper said its source's size changed.
    resized: bool,
    publisher: Publisher,
}

impl Running {
    /// Takes what the helper made in the next 50 ms (or less) and forwards the hub's keyframe
    /// requests to it.
    fn step(&mut self, hub: &Hub, stats: &Stats, now_us: &impl Fn() -> u64) -> Result<(), String> {
        if hub.take_keyframe_request() || std::mem::take(&mut self.publisher.keyframe_wanted) {
            self.remote.request_keyframe();
        }
        let mut next = self.remote.events.recv_timeout(Duration::from_millis(50)).ok();
        while let Some(m) = next {
            match m {
                Msg::Captured { superseded } => {
                    stats.captured.fetch_add(1, Ordering::Relaxed);
                    if superseded {
                        stats.superseded.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Msg::Converted { us } => {
                    stats.convert_us.fetch_add(us, Ordering::Relaxed);
                }
                Msg::Au { annexb, encode_us, age_us } => {
                    let captured =
                        Instant::now().checked_sub(Duration::from_micros(age_us)).unwrap_or_else(Instant::now);
                    self.publisher.publish(hub, stats, now_us, &annexb, encode_us, captured);
                }
                Msg::Resized => self.resized = true,
                Msg::Failed(e) => return Err(e),
                Msg::Gone => return Err("the capture helper exited".into()),
            }
            next = self.remote.events.try_recv().ok();
        }
        Ok(())
    }
}

/// Access units to the devices: the parameter sets as kind 0, the SPS's range fixed for the
/// MFT's BGRA input.
struct Publisher {
    bgra: bool,
    parameter_sets: Option<Arc<[u8]>>,
    /// A delta came before any parameter sets: ask the helper for a keyframe.
    keyframe_wanted: bool,
}

impl Publisher {
    fn publish(
        &mut self,
        hub: &Hub,
        stats: &Stats,
        now_us: &impl Fn() -> u64,
        annexb_bytes: &[u8],
        us: u64,
        captured: Instant,
    ) {
        let mut r = annexb::repack(annexb_bytes);
        if self.bgra {
            // The MFT's own RGB → YUV conversion writes limited range (Y 16–235) but its SPS says
            // full range, so the device showed black as 16 and white as 235 (colour chart, rig,
            // 2026-11-27). Say limited, and the device expands it back to 0–255.
            for n in r.parameter_sets.iter_mut() {
                if annexb::nal_type(n) == Some(annexb::SPS) {
                    if let Some(fixed) = sill_encode::sps::set_full_range(n, false) {
                        *n = fixed;
                    }
                }
            }
        }
        if !r.parameter_sets.is_empty() {
            match annexb::kind0(&r.parameter_sets) {
                Some(k0) => {
                    if self.parameter_sets.as_deref() != Some(&k0[..]) {
                        let sps = r.parameter_sets.iter().find(|n| annexb::nal_type(n) == Some(annexb::SPS));
                        match sps.and_then(|n| sill_encode::sps::vui(n)) {
                            Some(v) => info!(
                                "Encoder signals {} ({}).",
                                v.words(),
                                if self.bgra { "BGRA input" } else { "NV12 input" }
                            ),
                            None => warn!("The encoder's SPS did not parse; its colour signalling is unknown."),
                        }
                    }
                    self.parameter_sets = Some(Arc::from(k0));
                }
                None => warn!("The encoder's parameter sets are incomplete; waiting for the next keyframe."),
            }
        }
        if r.au.is_empty() {
            return;
        }
        stats.note_encoded(us, r.au.len());
        stats.note_au_latency(captured.elapsed());
        let Some(ps) = self.parameter_sets.clone() else {
            // A delta before the first parameter sets: nobody could decode it.
            self.keyframe_wanted = true;
            return;
        };
        hub.deliver(
            &Encoded { keyframe: r.keyframe, au: Arc::from(r.au), parameter_sets: ps, captured: Some(captured) },
            now_us(),
        );
    }
}
