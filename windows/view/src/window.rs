//! The viewer's window (Windows): a plain Win32 window whose client area is the host's picture
//! (ADR-11: a D3D swap chain on an HWND, no WinUI in the video path). Three threads:
//!
//! - this one runs the window's messages (and later sends its input to the session);
//! - the video thread owns the GPU, the decoder and the presenter: it decodes each frame as it
//!   comes and shows it at once; behind by more than a few frames, it skips to the next keyframe
//!   and asks for one (kind 44), as the iOS client does;
//! - a tokio thread runs the session: what arrives goes to the video thread (frames, parameter
//!   sets) or is handled there (the window list: the Desktop is picked once; goodbye).

use crate::video::{Decoder, Gpu, Presenter};
use sill_client::{annexb, macs::PairedMac, session};
use sill_wire::{decode, encode, Kind, ParameterSets, StreamSource, Viewport, WindowList};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// What the video thread is given.
enum ToVideo {
    ParameterSets(ParameterSets),
    Frame { au: Vec<u8>, keyframe: bool },
    Resize(u32, u32),
    Quit,
}

/// Shared between the window and the other threads.
struct Shared {
    out: Mutex<Option<UnboundedSender<Vec<u8>>>>,
    video: Mutex<Option<mpsc::Sender<ToVideo>>>,
    client: (AtomicU32, AtomicU32),
    status: Mutex<String>,
    frames: AtomicU64,
    title: String,
    drawn: Mutex<Option<RECT>>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// The keyboard hook says the capture changed (wParam 1: captured): the title follows.
pub const WM_CAPTURE_CHANGED: u32 = WM_APP + 1;
/// The video thread drew a picture somewhere new (the mouse's frame follows).
const WM_DRAWN: u32 = WM_APP + 2;

fn send(kind: Kind, payload: Vec<u8>) {
    if let Some(s) = SHARED.get() {
        if let Some(o) = s.out.lock().unwrap().as_ref() {
            let _ = o.send(session::message(kind, payload));
        }
    }
}

fn viewport(w: u32, h: u32) -> Vec<u8> {
    encode(&Viewport {
        width: f64::from(w.max(1)),
        height: f64::from(h.max(1)),
        scale: None,
        local_cursor: None,
        fps: Some(60),
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let shared = SHARED.get();
    if crate::input::mouse(hwnd, msg, wp, lp) {
        return LRESULT(0);
    }
    match msg {
        WM_CAPTURE_CHANGED => {
            if let Some(s) = shared {
                let t = format!("{}{}", s.title, crate::input::title_suffix(wp.0 != 0));
                let _ = SetWindowTextW(hwnd, &HSTRING::from(t));
            }
            LRESULT(0)
        }
        WM_DRAWN => {
            if let (Some(s), Some(m)) = (shared, crate::input::INPUT.get()) {
                m.lock().unwrap().drawn = *s.drawn.lock().unwrap();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if wp.0 & 0xFFFF == 0 {
                crate::input::release_all();
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLIPBOARDUPDATE => {
            if let Some(json) = crate::clipboard::changed() {
                tracing::debug!("Clipboard: this PC's copy to the host ({} bytes of JSON).", json.len());
                send(Kind::Clipboard, json);
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            if let Some(s) = shared {
                let (w, h) = (s.client.0.load(Ordering::Relaxed), s.client.1.load(Ordering::Relaxed));
                send(Kind::Viewport, viewport(w, h));
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let (w, h) = ((lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
            if let Some(s) = shared {
                s.client.0.store(w, Ordering::Relaxed);
                s.client.1.store(h, Ordering::Relaxed);
                if let Some(v) = s.video.lock().unwrap().as_ref() {
                    let _ = v.send(ToVideo::Resize(w, h));
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Opens the window, connects to `mac` at `host:port`, and runs until the window closes or the
/// session ends.
pub fn run(store: sill_store::Store, mac: PairedMac, host: String, port: u16, device: String) -> Result<(), String> {
    let shared = Arc::new(Shared {
        out: Mutex::new(None),
        video: Mutex::new(None),
        client: (AtomicU32::new(1280), AtomicU32::new(800)),
        status: Mutex::new(String::new()),
        frames: AtomicU64::new(0),
        title: format!("{} — Sill", mac.name),
        drawn: Mutex::new(None),
    });
    let _ = SHARED.set(shared.clone());
    let hwnd = unsafe { create_window(&format!("{}{}", shared.title, crate::input::title_suffix(true)))? };
    crate::input::install(hwnd, send);
    crate::clipboard::install(hwnd);

    // The video thread.
    let (vtx, vrx) = mpsc::channel::<ToVideo>();
    *shared.video.lock().unwrap() = Some(vtx.clone());
    let hwnd_raw = hwnd.0 as isize;
    let s2 = shared.clone();
    let video = std::thread::Builder::new()
        .name("sill-view-video".into())
        .spawn(move || video_thread(HWND(hwnd_raw as *mut _), vrx, s2))
        .map_err(|e| e.to_string())?;

    // The session.
    let s3 = shared.clone();
    let name = mac.name.clone();
    std::thread::Builder::new()
        .name("sill-view-net".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => return say(&s3, hwnd_raw, &e.to_string()),
            };
            rt.block_on(async move {
                let mut sess = match session::open(&store, &mac, &host, port, &device).await {
                    Ok(s) => s,
                    Err(e) => return say(&s3, hwnd_raw, &format!("Could not connect to {name}: {e}")),
                };
                *s3.out.lock().unwrap() = Some(sess.out.clone());
                tracing::info!("Connected to {name} at {}.", sess.address);
                let mut picked = false;
                while let Some(ev) = sess.events.recv().await {
                    match ev {
                        session::Event::Message(m) => match m.kind {
                            Kind::ParameterSets => {
                                if let Some(ps) = ParameterSets::decode(&m.payload) {
                                    let _ = vtx.send(ToVideo::ParameterSets(ps));
                                }
                            }
                            Kind::Frame => {
                                let _ = vtx.send(ToVideo::Frame { au: m.payload, keyframe: m.is_keyframe });
                            }
                            Kind::Clipboard => {
                                if let Some(text) = decode::<sill_wire::Clipboard>(&m.payload).and_then(|c| c.text) {
                                    if crate::clipboard::set(&text) {
                                        tracing::debug!(
                                            "Clipboard: the host's copy on this PC ({} bytes).",
                                            text.len()
                                        );
                                    }
                                }
                            }
                            Kind::WindowList => {
                                let list = decode::<WindowList>(&m.payload);
                                if std::env::var_os("SILL_VIEW_NO_CLIPBOARD").is_none()
                                    && list.as_ref().and_then(|l| l.clipboard).unwrap_or(0) >= 1
                                    && crate::clipboard::start_sharing()
                                {
                                    // Subscribed: the host's copies come from now on.
                                    let _ = sess.out.send(session::message(Kind::Clipboard, b"{}".to_vec()));
                                    tracing::info!("Clipboard shared with {name}.");
                                }
                                if !picked && list.is_some() {
                                    picked = true;
                                    let (w, h) =
                                        (s3.client.0.load(Ordering::Relaxed), s3.client.1.load(Ordering::Relaxed));
                                    let _ = sess
                                        .out
                                        .send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                                    let _ = sess.out.send(session::message(Kind::Viewport, viewport(w, h)));
                                }
                            }
                            Kind::Goodbye => {
                                let why = String::from_utf8_lossy(&m.payload).into_owned();
                                return say(&s3, hwnd_raw, &format!("{name} ended the session: {why}"));
                            }
                            _ => {}
                        },
                        session::Event::Closed(why) => {
                            return say(&s3, hwnd_raw, &format!("Disconnected from {name}: {why}"))
                        }
                    }
                }
            });
        })
        .map_err(|e| e.to_string())?;

    // The window's messages, until it closes.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let _ = shared.video.lock().unwrap().as_ref().map(|v| v.send(ToVideo::Quit));
    let _ = video.join();
    let status = shared.status.lock().unwrap().clone();
    if !status.is_empty() {
        return Err(status);
    }
    Ok(())
}

/// Records why the session ended and closes the window.
fn say(s: &Shared, hwnd: isize, what: &str) {
    tracing::warn!("{what}");
    *s.status.lock().unwrap() = what.to_string();
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

unsafe fn create_window(title: &str) -> Result<HWND, String> {
    let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
    let class = w!("SillViewWindow");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: class,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let mut r = RECT { left: 0, top: 0, right: 1280, bottom: 800 };
    let _ = AdjustWindowRect(&mut r, WS_OVERLAPPEDWINDOW, false);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        &HSTRING::from(title),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        Some(instance.into()),
        None,
    )
    .map_err(|e| format!("no window: {e}"))?;
    let _ = PCWSTR::null();
    Ok(hwnd)
}

fn video_thread(hwnd: HWND, rx: mpsc::Receiver<ToVideo>, shared: Arc<Shared>) {
    let fail = |why: String| {
        say(&shared, hwnd.0 as isize, &why);
    };
    let gpu = match Gpu::new() {
        Ok(g) => g,
        Err(e) => return fail(e),
    };
    let (w, h) = (shared.client.0.load(Ordering::Relaxed), shared.client.1.load(Ordering::Relaxed));
    let mut decoder = match Decoder::new(&gpu) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    tracing::info!("Decoder: {}.", decoder.name);
    let mut presenter = match Presenter::new(gpu, hwnd, w, h) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let mut ps: Option<ParameterSets> = None;
    let mut need_key = true;
    let mut last_ask: Option<Instant> = None;
    let ask_key = |why: &str, last: &mut Option<Instant>| {
        if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            *last = Some(Instant::now());
            tracing::debug!("Keyframe asked for: {why}.");
            send(Kind::KeyframeRequest, Vec::new());
        }
    };
    let mut said = Instant::now();
    let mut shown_then = 0u64;
    loop {
        if said.elapsed() >= Duration::from_secs(5) {
            let n = presenter.shown - shown_then;
            tracing::info!(
                "Shown {n} pictures in {:.0} s ({:.1} fps), {}x{} into {}x{}.",
                said.elapsed().as_secs_f64(),
                n as f64 / said.elapsed().as_secs_f64(),
                presenter.picture.0,
                presenter.picture.1,
                presenter.drawn.right - presenter.drawn.left,
                presenter.drawn.bottom - presenter.drawn.top
            );
            said = Instant::now();
            shown_then = presenter.shown;
        }
        let Ok(first) = rx.recv_timeout(Duration::from_secs(1)) else {
            if SHARED.get().is_some_and(|s| s.video.lock().unwrap().is_none()) {
                return;
            }
            continue;
        };
        // Everything already waiting, oldest first: behind by more than a few frames, the
        // deltas before the newest keyframe go.
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        let frames = batch.iter().filter(|m| matches!(m, ToVideo::Frame { .. })).count();
        if frames > 3 {
            let last_key = batch.iter().rposition(|m| matches!(m, ToVideo::Frame { keyframe: true, .. }));
            match last_key {
                Some(k) => {
                    let mut i = 0;
                    batch.retain(|m| {
                        let keep = !matches!(m, ToVideo::Frame { .. }) || i >= k;
                        i += 1;
                        keep
                    });
                }
                None => {
                    batch.retain(|m| !matches!(m, ToVideo::Frame { .. }));
                    need_key = true;
                    ask_key("behind", &mut last_ask);
                }
            }
        }
        for m in batch {
            match m {
                ToVideo::Quit => return,
                ToVideo::Resize(w, h) => {
                    if let Err(e) = presenter.resize(w, h) {
                        tracing::warn!("{e}");
                    }
                }
                ToVideo::ParameterSets(p) => {
                    let sps = p.sets.iter().find(|s| s.first().map(|b| (b >> 1) & 0x3F) == Some(33));
                    presenter.full_range =
                        sps.and_then(|s| sill_encode::sps::vui(s)).and_then(|v| v.full_range).unwrap_or(true);
                    ps = Some(p);
                }
                ToVideo::Frame { au, keyframe } => {
                    if need_key && !keyframe {
                        continue;
                    }
                    let Some(bytes) = annexb::frame(ps.as_ref(), &au, keyframe) else {
                        need_key = true;
                        ask_key("a frame that does not parse", &mut last_ask);
                        continue;
                    };
                    match decoder.decode(&bytes) {
                        Ok(pictures) => {
                            need_key = false;
                            if let Some(p) = pictures.last() {
                                if let Err(e) = presenter.show(p) {
                                    tracing::warn!("{e}");
                                }
                                shared.frames.fetch_add(1, Ordering::Relaxed);
                                let now = Some(presenter.drawn);
                                let mut d = shared.drawn.lock().unwrap();
                                if *d != now {
                                    *d = now;
                                    unsafe {
                                        let _ = PostMessageW(Some(hwnd), WM_DRAWN, WPARAM(0), LPARAM(0));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!("{e}");
                            need_key = true;
                            ask_key("a decoder error", &mut last_ask);
                        }
                    }
                }
            }
        }
    }
}
