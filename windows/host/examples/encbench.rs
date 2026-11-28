//! Encoder bench (development): converts one desktop frame and feeds it to the hardware HEVC
//! encoder at FPS (default 60) for 3 s, whenever the MFT asks for input, and prints the latency
//! from each submit to its access unit. SIZE=720 or 480 scales the frame first.
//!
//! LIVE=1 encodes each new desktop frame instead (play something that moves); VPL=1 uses the
//! oneVPL encoder instead of Media Foundation's.
//!
//!     cargo run --release -p sill-host --example encbench
#[cfg(windows)]
fn main() {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};
    sill_capture::set_dpi_awareness();
    let _timer = sill_capture::FineTimer::new();
    sill_encode::mf::startup().unwrap();
    let fps: u32 = std::env::var("FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let gpu = sill_capture::Gpu::new().unwrap();
    let m = sill_capture::primary_monitor().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let cap = sill_capture::Capture::start(&gpu, &m, move || {
        let _ = tx.try_send(());
    })
    .unwrap();
    let _ = rx.recv_timeout(Duration::from_millis(500));
    let f = cap.newest().unwrap().expect("a first frame");
    let bgra = std::env::var("BGRA").is_ok();
    let (w, h): (u32, u32) = if bgra {
        (cap.width, cap.height)
    } else {
        match std::env::var("SIZE").ok().as_deref() {
            Some("720") => (1280, 720),
            Some("480") => (854, 480),
            _ => (cap.width, cap.height),
        }
    };
    let mut conv = sill_capture::Converter::new(&gpu, cap.width, cap.height, w, h).unwrap();
    let nv = if bgra { conv.copy_bgra(&f).unwrap() } else { conv.convert(&f).unwrap() };
    let settings = sill_encode::mf::Settings { width: w, height: h, fps, bitrate: 15_000_000, bgra_input: bgra };
    enum Enc {
        Mf(sill_encode::mf::Encoder),
        Vpl(sill_encode::vpl::Encoder),
    }
    impl Enc {
        fn ready(&mut self) -> bool {
            match self {
                Enc::Mf(e) => e.ready(Duration::ZERO).unwrap(),
                Enc::Vpl(e) => e.ready(Duration::ZERO).unwrap(),
            }
        }
        fn force_keyframe(&mut self) {
            match self {
                Enc::Mf(e) => e.force_keyframe(),
                Enc::Vpl(e) => e.force_keyframe(),
            }
        }
        fn submit(&mut self, t: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, pts: i64, d: i64) {
            match self {
                Enc::Mf(e) => e.submit(t, pts, d).unwrap(),
                Enc::Vpl(e) => e.submit(t, pts, d).unwrap(),
            }
        }
        fn output(&mut self, w: Duration) -> Option<sill_encode::mf::Output> {
            match self {
                Enc::Mf(e) => e.output(w).unwrap(),
                Enc::Vpl(e) => e.output(w).unwrap(),
            }
        }
    }
    let mut enc = if std::env::var("VPL").is_ok() {
        let e = sill_encode::vpl::Encoder::new(&gpu.device, settings).unwrap();
        println!("{}", e.name);
        Enc::Vpl(e)
    } else {
        Enc::Mf(sill_encode::mf::Encoder::new(&gpu.device, settings).unwrap())
    };
    let live = std::env::var("LIVE").is_ok();
    let period = Duration::from_secs_f64(1.0 / fps as f64);
    let mut sent: VecDeque<Instant> = VecDeque::new();
    let start = Instant::now();
    let mut next = Instant::now();
    let mut i = 0i64;
    let mut lat = Vec::new();
    while start.elapsed() < Duration::from_secs(3) {
        if Instant::now() >= next && enc.ready() {
            if i % 120 == 0 {
                enc.force_keyframe();
            }
            let frame_nv = if live {
                match cap.newest().unwrap() {
                    Some(f) => conv.convert(&f).unwrap(),
                    None => nv.clone(),
                }
            } else {
                nv.clone()
            };
            enc.submit(&frame_nv, i * 10_000_000 / fps as i64, 10_000_000 / fps as i64);
            sent.push_back(Instant::now());
            i += 1;
            next += period;
        }
        while let Some(o) = enc.output(Duration::from_millis(1)) {
            let t = sent.pop_front().unwrap();
            lat.push(t.elapsed().as_secs_f64() * 1e3);
            if lat.len() <= 5 || o.clean_point {
                println!(
                    "AU {} B clean {} latency {:.1} ms in flight {}",
                    o.annexb.len(),
                    o.clean_point,
                    lat.last().unwrap(),
                    sent.len()
                );
            }
        }
    }
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "fps {fps}: {} AUs, latency p50 {:.1} p95 {:.1} max {:.1} ms",
        lat.len(),
        lat[lat.len() / 2],
        lat[lat.len() * 95 / 100],
        lat[lat.len() - 1]
    );
}
#[cfg(not(windows))]
fn main() {}
