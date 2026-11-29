//! The viewer's window (Windows): a plain Win32 window whose client area is the host's picture
//! (ADR-11: a D3D swap chain on an HWND, no WinUI in the video path). Three threads:
//!
//! - this one runs the window's messages (and later sends its input to the session);
//! - the video thread owns the GPU, the decoder and the presenter: it decodes every frame waiting
//!   (from the newest keyframe among them) and shows only the last picture; a decoder error asks
//!   for a keyframe (kind 44);
//! - a tokio thread runs the session: what arrives goes to the video thread (frames, parameter
//!   sets) or is handled there (the window list: the Desktop is picked once; goodbye). A session
//!   that was up and drops, or a goodbye with `reconnect`, is opened again a few times, with
//!   backoff, before the window gives up.
//!
//! The host's pointer shape (kind 14) is the cursor over the picture (`cursor`); F11, the hook's
//! own key even while the keyboard is captured, toggles borderless full screen on the window's
//! monitor (`SILL_VIEW_FULLSCREEN=1` starts so, for tests).
//!
//! Per-monitor DPI aware (v2): the swap chain is the window's real pixels; the viewport goes to the
//! host in points (pixels at 96 DPI), as before. When the host streams at Retina scale a picture
//! much wider than the window, the viewer asks it once for Standard (kind 17 `captureScale` 1).

use crate::video::{Decoder, Gpu, Picture, Presenter};
use sill_client::{annexb, macs::PairedMac, session};
use sill_wire::{decode, encode, CursorShape, Goodbye, Kind, ParameterSets, StreamSource, Viewport, WindowList};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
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
    /// The window's DPI (96 = 100 %).
    dpi: AtomicU32,
    /// The width of the last picture shown, in pixels (0: none yet).
    picture_w: AtomicU32,
    /// "Connecting to X…" or "Reconnecting to X…" until a picture is shown; the title says it.
    banner: Mutex<Option<String>>,
    bannered: AtomicBool,
    /// The host's newest pointer shape, for the window thread to take.
    cursor_shape: Mutex<Option<CursorShape>>,
    /// The host's capture scale (kind 16) in hundredths: picture pixels per host point.
    capture_scale: AtomicU32,
}

impl Shared {
    fn set_banner(&self, hwnd: isize, banner: Option<String>) {
        self.bannered.store(banner.is_some(), Ordering::Relaxed);
        *self.banner.lock().unwrap() = banner;
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_TITLE, WPARAM(0), LPARAM(0));
        }
    }

    fn window_title(&self) -> String {
        let suffix = crate::input::title_suffix(crate::input::captured());
        match self.banner.lock().unwrap().as_ref() {
            Some(b) => format!("{b} — Bridge{suffix}"),
            None => format!("{}{suffix}", self.title),
        }
    }
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// The window's placement before full screen; `None` while windowed. Window thread.
static WINDOWED: Mutex<Option<WINDOWPLACEMENT>> = Mutex::new(None);

/// The keyboard hook says the capture changed (wParam 1: captured): the title follows.
pub const WM_CAPTURE_CHANGED: u32 = WM_APP + 1;
/// The video thread drew a picture somewhere new (the mouse's frame follows).
const WM_DRAWN: u32 = WM_APP + 2;
/// The title follows the banner.
const WM_TITLE: u32 = WM_APP + 3;
/// A new pointer shape, or the capture scale changed.
const WM_CURSOR: u32 = WM_APP + 4;
/// F11 (from the keyboard hook): full screen on or off.
pub const WM_FULLSCREEN: u32 = WM_APP + 5;

/// Reconnects after a session that was up drops: the pause before each try, in seconds.
const BACKOFF_S: [u64; 5] = [1, 2, 4, 8, 15];

fn send(kind: Kind, payload: Vec<u8>) {
    if let Some(s) = SHARED.get() {
        if let Some(o) = s.out.lock().unwrap().as_ref() {
            let _ = o.send(session::message(kind, payload));
        }
    }
}

/// The window's client area in points (pixels at 96 DPI), as kind 13.
fn viewport(s: &Shared) -> Vec<u8> {
    let (w, h) = (s.client.0.load(Ordering::Relaxed), s.client.1.load(Ordering::Relaxed));
    let k = 96.0 / f64::from(s.dpi.load(Ordering::Relaxed).max(1));
    encode(&Viewport {
        width: (f64::from(w.max(1)) * k).round().max(1.0),
        height: (f64::from(h.max(1)) * k).round().max(1.0),
        scale: None,
        // This PC draws the pointer itself (kind 14's shape), as the iPad says it does.
        local_cursor: Some(true),
        fps: Some(60),
    })
}

/// Client pixels per host point: the picture as drawn over its pixels, times the capture scale.
fn cursor_scale(s: &Shared) -> f64 {
    let pw = s.picture_w.load(Ordering::Relaxed);
    match *s.drawn.lock().unwrap() {
        Some(r) if pw > 0 && r.right > r.left => {
            f64::from(r.right - r.left) / f64::from(pw) * f64::from(s.capture_scale.load(Ordering::Relaxed)) / 100.0
        }
        _ => f64::from(s.dpi.load(Ordering::Relaxed).max(96)) / 96.0,
    }
}

/// Borderless full screen on the window's monitor, or back to where the window was. The viewport
/// goes again, as after a resize.
unsafe fn toggle_fullscreen(hwnd: HWND) {
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let mut windowed = WINDOWED.lock().unwrap();
    if let Some(placement) = windowed.take() {
        SetWindowLongW(hwnd, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW.0) as i32);
        let _ = SetWindowPlacement(hwnd, &placement);
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
        tracing::info!("Full screen off.");
    } else {
        let mut placement =
            WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowPlacement(hwnd, &mut placement).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool()
        {
            return;
        }
        *windowed = Some(placement);
        SetWindowLongW(hwnd, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW.0) as i32);
        let r = mi.rcMonitor;
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
        tracing::info!("Full screen: {}x{} pixels.", r.right - r.left, r.bottom - r.top);
        show_hint(hwnd, &r);
    }
    let on = windowed.is_some();
    drop(windowed);
    let menu = GetSystemMenu(hwnd, false);
    let _ = CheckMenuItem(menu, IDM_FULLSCREEN, (if on { MF_CHECKED } else { MF_UNCHECKED }).0);
    if let Some(s) = SHARED.get() {
        send(Kind::Viewport, viewport(s));
    }
}

/// The window menu's "Full screen" (title bar right-click, or Alt+Space while the keyboard is
/// released). System-command ids are below 0xF000 and multiples of 16.
const IDM_FULLSCREEN: u32 = 0x0010;
/// The timer that ends the full-screen hint.
const HINT_TIMER: usize = 7;
/// What the hint says. F11 is the viewer's own key, captured or not (`input`), so it alone exits.
const HINT: &str = "Full screen. Press F11 to exit.";
/// The hint's window while it shows (0: none). Window thread.
static HINT_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

unsafe fn add_menu_item(hwnd: HWND) {
    let menu = GetSystemMenu(hwnd, false);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, IDM_FULLSCREEN as usize, w!("Full screen\tF11"));
}

/// A small dark label at the top of the monitor for 2 s, which never takes focus or clicks.
unsafe fn show_hint(owner: HWND, monitor: &RECT) {
    hide_hint();
    let instance = GetModuleHandleW(None).unwrap_or_default();
    let class = w!("SillViewHint");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(hint_proc),
        hInstance: instance.into(),
        lpszClassName: class,
        hbrBackground: windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(
            0x0020_2020,
        )),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let k = GetDpiForWindow(owner).max(96) as i32;
    let (w, h) = (360 * k / 96, 44 * k / 96);
    let x = monitor.left + (monitor.right - monitor.left - w) / 2;
    let y = monitor.top + 32 * k / 96;
    let Ok(hint) = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
        class,
        &HSTRING::from(HINT),
        WS_POPUP,
        x,
        y,
        w,
        h,
        Some(owner),
        None,
        Some(instance.into()),
        None,
    ) else {
        return;
    };
    let _ = SetLayeredWindowAttributes(hint, windows::Win32::Foundation::COLORREF(0), 230, LWA_ALPHA);
    let _ = ShowWindow(hint, SW_SHOWNOACTIVATE);
    HINT_HWND.store(hint.0 as isize, Ordering::Relaxed);
    SetTimer(Some(owner), HINT_TIMER, 2000, None);
}

unsafe fn hide_hint() {
    let h = HINT_HWND.swap(0, Ordering::Relaxed);
    if h != 0 {
        let _ = DestroyWindow(HWND(h as *mut _));
    }
}

unsafe extern "system" fn hint_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        paint_text(hwnd, HINT);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// The file label: what is being sent or received, or how it ended; a click while a file goes
/// cancels it (`files`).
static LABEL_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// The timer that hides a finished file's label.
const LABEL_TIMER: usize = 8;
/// The window menu's file items, shown while the host takes files.
const IDM_SEND: u32 = 0x0020;
const IDM_GET: u32 = 0x0030;
static FILE_ITEMS: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn label_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let text = crate::files::LABEL.lock().unwrap().as_ref().map(|l| l.0.clone()).unwrap_or_default();
            paint_text(hwnd, &text);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if crate::files::LABEL.lock().unwrap().as_ref().is_some_and(|l| l.1) {
                if let Some(c) = crate::files::CMDS.get() {
                    let _ = c.send(crate::files::Cmd::Cancel);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The label over the bottom of `owner`'s client area, made, moved or hidden as `files::LABEL`
/// says; the menu's file items as `files::AVAILABLE` says.
unsafe fn files_changed(owner: HWND) {
    let on = crate::files::AVAILABLE.load(Ordering::Relaxed);
    if on != FILE_ITEMS.swap(on, Ordering::Relaxed) {
        let menu = GetSystemMenu(owner, false);
        if on {
            let _ = AppendMenuW(menu, MF_STRING, IDM_SEND as usize, w!("Send File to Mac…"));
            let _ = AppendMenuW(menu, MF_STRING, IDM_GET as usize, w!("Get File from Mac…"));
        } else {
            let _ = DeleteMenu(menu, IDM_SEND, MF_BYCOMMAND);
            let _ = DeleteMenu(menu, IDM_GET, MF_BYCOMMAND);
        }
    }
    let label = crate::files::LABEL.lock().unwrap().clone();
    let mut h = HWND(LABEL_HWND.load(Ordering::Relaxed) as *mut _);
    let Some((_, active)) = label else {
        if !h.is_invalid() {
            let _ = ShowWindow(h, SW_HIDE);
        }
        return;
    };
    if h.is_invalid() {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("SillViewLabel");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(label_proc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(
                0x0020_2020,
            )),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(made) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class,
            w!("Bridge files"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };
        let _ = SetLayeredWindowAttributes(made, windows::Win32::Foundation::COLORREF(0), 235, LWA_ALPHA);
        LABEL_HWND.store(made.0 as isize, Ordering::Relaxed);
        h = made;
    }
    place_label(owner);
    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(h), None, true);
    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    let _ = KillTimer(Some(owner), LABEL_TIMER);
    if !active {
        SetTimer(Some(owner), LABEL_TIMER, 5000, None);
    }
}

/// The label at the bottom centre of `owner`'s client area.
unsafe fn place_label(owner: HWND) {
    let h = HWND(LABEL_HWND.load(Ordering::Relaxed) as *mut _);
    if h.is_invalid() {
        return;
    }
    let k = GetDpiForWindow(owner).max(96) as i32;
    let mut c = RECT::default();
    let _ = GetClientRect(owner, &mut c);
    let mut origin = windows::Win32::Foundation::POINT::default();
    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(owner, &mut origin);
    let (w, hgt) = ((560 * k / 96).min(c.right - 16), 36 * k / 96);
    let x = origin.x + (c.right - w) / 2;
    let y = origin.y + c.bottom - hgt - 16 * k / 96;
    let _ = SetWindowPos(h, None, x, y, w, hgt, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
}

/// White Segoe UI text centred in `hwnd`, cut with an ellipsis.
unsafe fn paint_text(hwnd: HWND, text: &str) {
    use windows::Win32::Graphics::Gdi::*;
    {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let k = GetDpiForWindow(hwnd).max(96) as i32;
        let font = CreateFontW(
            -15 * k / 96,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        r.left += 12;
        r.right -= 12;
        let mut text: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(hwnd, &ps);
    }
}

/// The viewer's window, for posting to it from the session.
fn hwnd_of() -> isize {
    crate::input::INPUT.get().map(|m| m.lock().unwrap().hwnd).unwrap_or(0)
}

/// The window thread makes the cursor (WIC and the HCURSOR live there).
fn post_cursor() {
    if let Some(h) = crate::input::INPUT.get().map(|m| m.lock().unwrap().hwnd) {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CURSOR, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let shared = SHARED.get();
    if crate::input::mouse(hwnd, msg, wp, lp) {
        return LRESULT(0);
    }
    match msg {
        WM_CAPTURE_CHANGED | WM_TITLE => {
            if let Some(s) = shared {
                let _ = SetWindowTextW(hwnd, &HSTRING::from(s.window_title()));
            }
            LRESULT(0)
        }
        WM_DRAWN | WM_CURSOR => {
            if let Some(s) = shared {
                let drawn = *s.drawn.lock().unwrap();
                if let Some(m) = crate::input::INPUT.get() {
                    m.lock().unwrap().drawn = drawn;
                }
                let (k, dpi) = (cursor_scale(s), s.dpi.load(Ordering::Relaxed));
                let shape = s.cursor_shape.lock().unwrap().take();
                match shape {
                    Some(shape) => crate::cursor::set_shape(hwnd, shape, k, dpi, drawn),
                    None => crate::cursor::refresh(hwnd, k, dpi, drawn),
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let drawn = shared.and_then(|s| *s.drawn.lock().unwrap());
            match crate::cursor::current() {
                Some(c) if crate::cursor::over_picture(hwnd, drawn) => {
                    SetCursor(Some(c));
                    LRESULT(1)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
        WM_FULLSCREEN => {
            toggle_fullscreen(hwnd);
            LRESULT(0)
        }
        WM_SYSCOMMAND if (wp.0 as u32 & 0xFFF0) == IDM_FULLSCREEN => {
            toggle_fullscreen(hwnd);
            LRESULT(0)
        }
        WM_SYSCOMMAND if (wp.0 as u32 & 0xFFF0) == IDM_SEND => {
            // This PC's file dialog on its own thread; what is picked goes to the session.
            let owner = hwnd.0 as isize;
            let _ = std::thread::Builder::new().name("sill-view-pick".into()).spawn(move || {
                let paths = crate::files::pick(owner);
                if let (false, Some(c)) = (paths.is_empty(), crate::files::CMDS.get()) {
                    let _ = c.send(crate::files::Cmd::Send(paths));
                }
            });
            LRESULT(0)
        }
        WM_SYSCOMMAND if (wp.0 as u32 & 0xFFF0) == IDM_GET => {
            if let Some(c) = crate::files::CMDS.get() {
                let _ = c.send(crate::files::Cmd::Get);
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
            let drop = HDROP(wp.0 as *mut _);
            let mut paths = Vec::new();
            for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                let p = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]));
                if p.is_file() {
                    paths.push(p);
                }
            }
            DragFinish(drop);
            if let Some(c) = crate::files::CMDS.get() {
                let _ = c.send(crate::files::Cmd::Send(paths));
            }
            LRESULT(0)
        }
        crate::files::WM_FILES => {
            files_changed(hwnd);
            LRESULT(0)
        }
        WM_MOVE => {
            place_label(hwnd);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER if wp.0 == LABEL_TIMER => {
            let _ = KillTimer(Some(hwnd), LABEL_TIMER);
            let mut label = crate::files::LABEL.lock().unwrap();
            if label.as_ref().is_some_and(|l| !l.1) {
                *label = None;
                drop(label);
                files_changed(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == HINT_TIMER => {
            let _ = KillTimer(Some(hwnd), HINT_TIMER);
            hide_hint();
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if wp.0 & 0xFFFF == 0 {
                crate::input::release_all();
            } else {
                // Back in front: a copy made meanwhile goes now.
                send_clipboard();
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLIPBOARDUPDATE => {
            // Only while in front: copies made in other programs stay on this PC until then.
            if GetForegroundWindow() == hwnd {
                send_clipboard();
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            if let Some(s) = shared {
                send(Kind::Viewport, viewport(s));
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(s) = shared {
                s.dpi.store(((wp.0 >> 16) & 0xFFFF) as u32, Ordering::Relaxed);
            }
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if let Some(s) = shared {
                send(Kind::Viewport, viewport(s));
            }
            LRESULT(0)
        }
        WM_SIZE => {
            place_label(hwnd);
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

/// This PC's copy to the host, if there is a new one to send.
fn send_clipboard() {
    if let Some(json) = crate::clipboard::changed() {
        tracing::debug!("Clipboard: this PC's copy to the host ({} bytes of JSON).", json.len());
        send(Kind::Clipboard, json);
    }
}

/// How a session ended.
enum End {
    /// For good: the window closes with this.
    Fatal(String),
    /// Dropped, or the host asked for a reconnect: why.
    Retry(String),
}

/// Opens the window, connects to `mac` at `host:port`, and runs until the window closes or the
/// session ends for good.
pub fn run(
    store: sill_store::Store,
    mac: PairedMac,
    host: String,
    port: u16,
    device: String,
    fullscreen: bool,
) -> Result<(), String> {
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        tracing::warn!("Per-monitor DPI awareness: {e}");
    }
    let shared = Arc::new(Shared {
        out: Mutex::new(None),
        video: Mutex::new(None),
        client: (AtomicU32::new(1280), AtomicU32::new(800)),
        status: Mutex::new(String::new()),
        frames: AtomicU64::new(0),
        title: format!("{} — Bridge", mac.name),
        drawn: Mutex::new(None),
        dpi: AtomicU32::new(96),
        picture_w: AtomicU32::new(0),
        banner: Mutex::new(Some(format!("Connecting to {}…", mac.name))),
        bannered: AtomicBool::new(true),
        cursor_shape: Mutex::new(None),
        capture_scale: AtomicU32::new(100),
    });
    let _ = SHARED.set(shared.clone());
    let hwnd = unsafe { create_window(&shared.window_title())? };
    shared.dpi.store(unsafe { GetDpiForWindow(hwnd) }.max(96), Ordering::Relaxed);
    tracing::info!(
        "Window: {}x{} pixels at {} DPI.",
        shared.client.0.load(Ordering::Relaxed),
        shared.client.1.load(Ordering::Relaxed),
        shared.dpi.load(Ordering::Relaxed)
    );
    crate::input::install(hwnd, send);
    // Files dropped from Explorer go to the host (while it takes files).
    unsafe { windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true) };
    let (cmd_tx, mut cmds) = tokio::sync::mpsc::unbounded_channel::<crate::files::Cmd>();
    let _ = crate::files::CMDS.set(cmd_tx);
    // This device numbers its files from 1, across reconnects.
    let file_ids = Arc::new(AtomicU32::new(1));
    crate::clipboard::install(hwnd);
    let hwnd_raw = hwnd.0 as isize;
    unsafe { add_menu_item(hwnd) };
    if fullscreen || std::env::var_os("SILL_VIEW_FULLSCREEN").is_some_and(|v| v == "1") {
        unsafe { toggle_fullscreen(hwnd) };
    }
    // The title as the keyboard's capture starts.
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_TITLE, WPARAM(0), LPARAM(0));
    }

    // The video thread.
    let (vtx, vrx) = mpsc::channel::<ToVideo>();
    *shared.video.lock().unwrap() = Some(vtx.clone());
    let s2 = shared.clone();
    let video = std::thread::Builder::new()
        .name("sill-view-video".into())
        .spawn(move || video_thread(HWND(hwnd_raw as *mut _), vrx, s2))
        .map_err(|e| e.to_string())?;

    // The session, opened again when it drops after it was up.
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
                // The host's copies onto this PC's clipboard: the newest only, at most PER_SECOND a
                // second, off the window thread.
                let (clip, mut clip_rx) = tokio::sync::watch::channel(None::<String>);
                tokio::spawn(async move {
                    let pause = Duration::from_millis(1000 / u64::from(crate::clipboard::PER_SECOND));
                    while clip_rx.changed().await.is_ok() {
                        let Some(text) = clip_rx.borrow_and_update().clone() else { continue };
                        let n = text.len();
                        let ok = tokio::task::spawn_blocking(move || crate::clipboard::set(&text)).await;
                        if matches!(ok, Ok(true)) {
                            tracing::debug!("Clipboard: the host's copy on this PC ({n} bytes).");
                        }
                        tokio::time::sleep(pause).await;
                    }
                });
                let mut was_up = false;
                let mut tries = 0usize;
                loop {
                    // The hello says files 1 (fork extension, PROTOCOL.md §13).
                    let hello = sill_wire::Hello { files: Some(1), ..session::hello(&device) };
                    let why = match session::open_with(&store, &mac, &host, port, hello).await {
                        Err(e) if !was_up => return say(&s3, hwnd_raw, &format!("Could not connect to {name}: {e}")),
                        Err(e) => format!("Could not connect to {name}: {e}"),
                        Ok(sess) => {
                            was_up = true;
                            tracing::info!("Connected to {name} at {}.", sess.address);
                            let began = Instant::now();
                            let mut files = crate::files::Transfers::new(hwnd_raw, &name, file_ids.clone());
                            let end = run_session(sess, &s3, &vtx, &clip, &name, &mut cmds, &mut files).await;
                            // Nothing more goes to that session; what this viewer held is let go.
                            files.end();
                            crate::files::set_available(hwnd_raw, false);
                            *s3.out.lock().unwrap() = None;
                            crate::clipboard::stop_sharing();
                            crate::input::release_all();
                            if began.elapsed() >= Duration::from_secs(10) {
                                tries = 0;
                            }
                            match end {
                                End::Fatal(why) => return say(&s3, hwnd_raw, &why),
                                End::Retry(why) => why,
                            }
                        }
                    };
                    let Some(&pause) = BACKOFF_S.get(tries) else {
                        return say(&s3, hwnd_raw, &format!("{why} (gave up after {tries} reconnects)"));
                    };
                    tries += 1;
                    tracing::warn!("{why}; reconnecting in {pause} s ({tries} of {}).", BACKOFF_S.len());
                    s3.set_banner(hwnd_raw, Some(format!("Reconnecting to {name}…")));
                    tokio::time::sleep(Duration::from_secs(pause)).await;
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

/// One session, until it ends.
async fn run_session(
    mut sess: session::Session,
    s3: &Shared,
    vtx: &mpsc::Sender<ToVideo>,
    clip: &tokio::sync::watch::Sender<Option<String>>,
    name: &str,
    cmds: &mut tokio::sync::mpsc::UnboundedReceiver<crate::files::Cmd>,
    files: &mut crate::files::Transfers,
) -> End {
    *s3.out.lock().unwrap() = Some(sess.out.clone());
    let mut picked = false;
    loop {
        let ev = tokio::select! {
            ev = sess.events.recv() => ev,
            Some(cmd) = cmds.recv() => {
                files.command(cmd, &sess);
                continue;
            }
        };
        let Some(ev) = ev else { break };
        let m = match ev {
            session::Event::Message(m) => m,
            session::Event::Closed(why) => return End::Retry(format!("Disconnected from {name}: {why}")),
        };
        match m.kind {
            Kind::ParameterSets => {
                if let Some(ps) = ParameterSets::decode(&m.payload) {
                    let _ = vtx.send(ToVideo::ParameterSets(ps));
                }
            }
            Kind::Frame => {
                let _ = vtx.send(ToVideo::Frame { au: m.payload, keyframe: m.is_keyframe });
            }
            Kind::CursorShape => match CursorShape::decode(&m.payload) {
                Some(shape) if crate::cursor::acceptable(&shape) => {
                    tracing::debug!(
                        "Cursor shape received: {}x{} pt, hotspot {},{}.",
                        shape.width,
                        shape.height,
                        shape.hot_x,
                        shape.hot_y
                    );
                    *s3.cursor_shape.lock().unwrap() = Some(shape);
                    post_cursor();
                }
                _ => tracing::debug!("Cursor shape refused ({} bytes).", m.payload.len()),
            },
            Kind::HostSettings => {
                if let Some(h) = decode::<sill_wire::HostSettingsState>(&m.payload) {
                    let k = (h.settings.capture_scale * 100.0).round().clamp(25.0, 400.0) as u32;
                    if s3.capture_scale.swap(k, Ordering::Relaxed) != k {
                        post_cursor();
                    }
                }
            }
            Kind::Clipboard => {
                if let Some(text) = decode::<sill_wire::Clipboard>(&m.payload).and_then(|c| c.text) {
                    clip.send_replace(Some(text));
                }
            }
            Kind::WindowList => {
                let list = decode::<WindowList>(&m.payload);
                let takes = list.as_ref().and_then(|l| l.clipboard).unwrap_or(0) >= 1;
                if takes && std::env::var_os("SILL_VIEW_NO_CLIPBOARD").is_none() {
                    if crate::clipboard::start_sharing() {
                        // Subscribed: the host's copies come from now on.
                        let _ = sess.out.send(session::message(Kind::Clipboard, b"{}".to_vec()));
                        tracing::info!("Clipboard shared with {name}.");
                    }
                } else if list.is_some() && crate::clipboard::stop_sharing() {
                    let stop = sill_wire::Clipboard { stop: Some(true), ..Default::default() };
                    let _ = sess.out.send(session::message(Kind::Clipboard, encode(&stop)));
                    tracing::info!("Clipboard no longer shared with {name}.");
                }
                if let Some(l) = &list {
                    crate::files::set_available(hwnd_of(), l.files == Some(1));
                }
                if !picked && list.is_some() {
                    picked = true;
                    let _ = sess.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                    let _ = sess.out.send(session::message(Kind::Viewport, viewport(s3)));
                }
            }
            Kind::Goodbye => {
                let (why, again) = match decode::<Goodbye>(&m.payload) {
                    Some(g) => (g.message.filter(|t| !t.is_empty()).unwrap_or(g.reason), g.reconnect == Some(true)),
                    None => (String::from_utf8_lossy(&m.payload).into_owned(), false),
                };
                let what = format!("{name} ended the session: {why}");
                return if again { End::Retry(what) } else { End::Fatal(what) };
            }
            Kind::Unknown(k @ sill_wire::files::FILE_OFFER..=sill_wire::files::FILE_STATUS) => {
                files.message(k, &m.payload, &sess);
            }
            _ => {}
        }
    }
    End::Retry(format!("Disconnected from {name}"))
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
    // 1280x800 points at the system's DPI, within the work area.
    let dpi = GetDpiForSystem().max(96);
    let mut work = RECT::default();
    let _ = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        Some(&mut work as *mut RECT as *mut core::ffi::c_void),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    );
    let fit = |points: i32, room: i32| {
        let px = points * dpi as i32 / 96;
        if room > 0 {
            px.min(room * 9 / 10)
        } else {
            px
        }
    };
    let mut r =
        RECT { left: 0, top: 0, right: fit(1280, work.right - work.left), bottom: fit(800, work.bottom - work.top) };
    let _ = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi);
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
        // Everything already waiting, oldest first: every frame is decoded (from the newest
        // keyframe among them: the deltas before it are not needed) and only the last picture
        // is shown; of the resizes, only the last is made.
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        if let Some(k) = batch.iter().rposition(|m| matches!(m, ToVideo::Frame { keyframe: true, .. })) {
            let mut i = 0;
            batch.retain(|m| {
                let keep = !matches!(m, ToVideo::Frame { .. }) || i >= k;
                i += 1;
                keep
            });
        }
        let last_resize = batch.iter().rposition(|m| matches!(m, ToVideo::Resize(..)));
        let mut latest: Option<Picture> = None;
        for (n, m) in batch.into_iter().enumerate() {
            match m {
                ToVideo::Quit => return,
                ToVideo::Resize(_, _) if Some(n) != last_resize => {}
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
                            if let Some(p) = pictures.into_iter().last() {
                                latest = Some(p);
                            }
                        }
                        Err(e) => {
                            tracing::warn!("{e}");
                            need_key = true;
                            latest = None;
                            ask_key("a decoder error", &mut last_ask);
                        }
                    }
                }
            }
        }
        let Some(p) = latest else { continue };
        if let Err(e) = presenter.show(&p) {
            tracing::warn!("{e}");
        }
        drop(p);
        shared.frames.fetch_add(1, Ordering::Relaxed);
        shared.picture_w.store(presenter.picture.0, Ordering::Relaxed);
        if shared.bannered.load(Ordering::Relaxed) {
            shared.set_banner(hwnd.0 as isize, None);
        }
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
