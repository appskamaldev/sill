//! The viewer's mouse and keyboard to the host (kind 8, upstream `InputEvent`'s shapes).
//!
//! - Mouse: positions as fractions of the picture where it is drawn (outside it, clamped to its
//!   edge while a button is held, else not sent); left and right buttons, with the mouse captured
//!   while one is held (a drag leaves the window and comes back); the wheel and the tilt wheel as
//!   `scroll` deltas, fractions of the frame with the natural sign the host expects (a notch up
//!   moves the content down by 5 %).
//! - Keyboard: a low-level hook while the viewer's window is in front and the keyboard is
//!   captured, so the Windows key and Alt+Tab reach the Mac too; PC keys mapped to a Mac's by
//!   `sill_client::keys` (Ctrl is ⌘ by default). Ctrl+Alt+Home gives the keyboard back to Windows
//!   and takes it again (Ctrl and Alt are tracked from the hook's own events: a key the hook
//!   swallows never reaches `GetAsyncKeyState`). With a screen reader running the keyboard starts
//!   released, and Win+Ctrl+Enter (Narrator on or off) always reaches Windows. F11 is the viewer's
//!   own (full screen) and never goes to the host. A key Windows saw go
//!   down also goes up there. Losing the front lets every key and button up.

use sill_client::keys::Keyboard;
use sill_wire::{encode, InputEvent, Kind, PointerAction};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_CONTROL, VK_F11, VK_HOME, VK_LCONTROL, VK_LMENU, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RETURN, VK_RMENU, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Input {
    pub hwnd: isize,
    pub keyboard: Keyboard,
    pub captured: bool,
    /// Buttons held (left, right).
    pub buttons: (bool, bool),
    /// Where the picture is drawn in the client area, and whether any is.
    pub drawn: Option<RECT>,
    reverse: HashMap<(u16, bool), u16>,
    /// Ctrl, Alt and Win held, from the hook's events (bits: `modifier_bit`).
    held: u8,
    /// The keys Windows saw go down and not yet up (virtual keys): their ups go to Windows too.
    windows_down: HashSet<u32>,
}

/// A modifier's bit in `Input::held`, or 0.
fn modifier_bit(vk: u32) -> u8 {
    match vk {
        v if v == u32::from(VK_LCONTROL.0) || v == u32::from(VK_CONTROL.0) => 1,
        v if v == u32::from(VK_RCONTROL.0) => 2,
        v if v == u32::from(VK_LMENU.0) || v == u32::from(VK_MENU.0) => 4,
        v if v == u32::from(VK_RMENU.0) => 8,
        v if v == u32::from(VK_LWIN.0) => 16,
        v if v == u32::from(VK_RWIN.0) => 32,
        _ => 0,
    }
}

const CTRL: u8 = 1 | 2;
const ALT: u8 = 4 | 8;
const WIN: u8 = 16 | 32;

/// A screen reader is running (Narrator, NVDA, JAWS…): the keyboard starts released.
fn screen_reader() -> bool {
    let mut on = windows::core::BOOL(0);
    unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some(&mut on as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && on.as_bool()
    }
}

pub static INPUT: OnceLock<Mutex<Input>> = OnceLock::new();
static F11_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sends one kind 8 (the window's `send`).
pub type Send = fn(Kind, Vec<u8>);
static SEND: OnceLock<Send> = OnceLock::new();

fn post(ev: &InputEvent) {
    if let Some(s) = SEND.get() {
        s(Kind::Input, encode(ev));
    }
}

/// Windows' (scan code, extended) to a HID usage: sill-input's table read backwards.
fn reverse_keymap() -> HashMap<(u16, bool), u16> {
    let mut m = HashMap::new();
    for usage in 0u16..=0xFF {
        if let Some(s) = sill_input::keymap::scan(usage) {
            m.entry((s.code, s.extended)).or_insert(usage);
        }
    }
    m
}

/// Installs the keyboard hook on this (the window's) thread. Whether the keyboard starts captured.
pub fn install(hwnd: HWND, send: Send) -> bool {
    let _ = SEND.set(send);
    let captured = !screen_reader();
    if !captured {
        tracing::info!("A screen reader is running: the keyboard starts released (Ctrl+Alt+Home takes it).");
    }
    let _ = INPUT.set(Mutex::new(Input {
        hwnd: hwnd.0 as isize,
        keyboard: Keyboard::default(),
        captured,
        buttons: (false, false),
        drawn: None,
        reverse: reverse_keymap(),
        held: 0,
        windows_down: HashSet::new(),
    }));
    unsafe {
        let _ = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0);
    }
    captured
}

/// Whether the keyboard is captured now.
pub fn captured() -> bool {
    INPUT.get().is_some_and(|m| m.lock().unwrap().captured)
}

pub fn title_suffix(captured: bool) -> &'static str {
    if captured {
        " — Ctrl+Alt+Home releases the keyboard, F11 full screen"
    } else {
        " — keyboard released (Ctrl+Alt+Home takes it), F11 full screen"
    }
}

/// The client point `(x, y)` as fractions of the picture; `None` outside it unless `clamp`.
fn fraction(i: &Input, x: i32, y: i32, clamp: bool) -> Option<(f64, f64)> {
    let r = i.drawn?;
    let (w, h) = (f64::from(r.right - r.left), f64::from(r.bottom - r.top));
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let fx = (f64::from(x - r.left) + 0.5) / w;
    let fy = (f64::from(y - r.top) + 0.5) / h;
    if (0.0..1.0).contains(&fx) && (0.0..1.0).contains(&fy) {
        Some((fx, fy))
    } else if clamp {
        Some((fx.clamp(0.0, 0.9999), fy.clamp(0.0, 0.9999)))
    } else {
        None
    }
}

fn point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// The window's mouse messages. True when handled.
pub fn mouse(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    let Some(m) = INPUT.get() else { return false };
    if !matches!(
        msg,
        WM_MOUSEMOVE
            | WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONUP
            | WM_CAPTURECHANGED
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
    ) {
        return false;
    }
    let mut i = m.lock().unwrap();
    let held = i.buttons.0 || i.buttons.1;
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            if let Some((fx, fy)) = fraction(&i, x, y, held) {
                post(&InputEvent::Pointer { action: PointerAction::Move, x: fx, y: fy });
            }
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => {
            let (x, y) = point(lp);
            let down = msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN;
            let left = msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP;
            let Some((fx, fy)) = fraction(&i, x, y, !down) else { return true };
            let action = match (left, down) {
                (true, true) => PointerAction::LeftDown,
                (true, false) => PointerAction::LeftUp,
                (false, true) => PointerAction::RightDown,
                (false, false) => PointerAction::RightUp,
            };
            let was = if left { i.buttons.0 } else { i.buttons.1 };
            if !down && !was {
                return true;
            }
            if left {
                i.buttons.0 = down;
            } else {
                i.buttons.1 = down;
            }
            post(&InputEvent::Pointer { action, x: fx, y: fy });
            let any = i.buttons.0 || i.buttons.1;
            // Not locked: capture changes send WM_CAPTURECHANGED here at once.
            drop(i);
            unsafe {
                if down {
                    SetCapture(hwnd);
                } else if !any {
                    let _ = ReleaseCapture();
                }
            }
        }
        WM_CAPTURECHANGED => {
            // Windows took the mouse away while a button was held: the host's buttons go up too.
            if held && lp.0 != hwnd.0 as isize {
                let (l, r) = i.buttons;
                i.buttons = (false, false);
                if l {
                    post(&InputEvent::Pointer { action: PointerAction::LeftUp, x: 0.5, y: 0.5 });
                }
                if r {
                    post(&InputEvent::Pointer { action: PointerAction::RightUp, x: 0.5, y: 0.5 });
                }
            }
            return false;
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            // Wheel messages carry screen coordinates.
            let (sx, sy) = point(lp);
            let mut p = windows::Win32::Foundation::POINT { x: sx, y: sy };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            }
            let Some((fx, fy)) = fraction(&i, p.x, p.y, false) else { return true };
            let notches = f64::from((wp.0 >> 16) as u16 as i16) / 120.0;
            let (dx, dy) = if msg == WM_MOUSEWHEEL { (0.0, notches * 0.05) } else { (-notches * 0.05, 0.0) };
            post(&InputEvent::Scroll { x: fx, y: fy, dx, dy });
        }
        _ => return false,
    }
    true
}

/// The window lost the front: every key and button goes up.
pub fn release_all() {
    let Some(m) = INPUT.get() else { return };
    let mut i = m.lock().unwrap();
    for (usage, down, modifiers) in i.keyboard.release_all() {
        post(&InputEvent::Key { hid_usage: usage, down, modifiers });
    }
    if i.buttons.0 || i.buttons.1 {
        let (l, r) = i.buttons;
        i.buttons = (false, false);
        // Where it last was is unknown here; the picture's centre is harmless for an up.
        if l {
            post(&InputEvent::Pointer { action: PointerAction::LeftUp, x: 0.5, y: 0.5 });
        }
        if r {
            post(&InputEvent::Pointer { action: PointerAction::RightUp, x: 0.5, y: 0.5 });
        }
        // Not locked: ReleaseCapture sends WM_CAPTURECHANGED to the window at once.
        drop(i);
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        if let Some(m) = INPUT.get() {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let down = wp.0 as u32 == WM_KEYDOWN || wp.0 as u32 == WM_SYSKEYDOWN;
            let mut i = m.lock().unwrap();
            // The modifiers from the events themselves, wherever the keyboard is.
            let bit = modifier_bit(k.vkCode);
            if down {
                i.held |= bit;
            } else {
                i.held &= !bit;
            }
            let ours = GetForegroundWindow().0 as isize == i.hwnd;
            // Ctrl+Alt+Home: the keyboard back to Windows, or to the Mac again.
            if ours && k.vkCode == u32::from(VK_HOME.0) && down && i.held & CTRL != 0 && i.held & ALT != 0 {
                i.captured = !i.captured;
                let captured = i.captured;
                let hwnd = HWND(i.hwnd as *mut _);
                drop(i);
                if !captured {
                    release_all();
                }
                let _ = PostMessageW(
                    Some(hwnd),
                    crate::window::WM_CAPTURE_CHANGED,
                    WPARAM(usize::from(captured)),
                    LPARAM(0),
                );
                return LRESULT(1);
            }
            // F11 is the viewer's own (full screen), captured or not: never the host's.
            if ours && k.vkCode == u32::from(VK_F11.0) {
                let hwnd = HWND(i.hwnd as *mut _);
                drop(i);
                // Once per press, not on the key's repeats.
                if !F11_DOWN.swap(down, std::sync::atomic::Ordering::Relaxed) && down {
                    let _ = PostMessageW(Some(hwnd), crate::window::WM_FULLSCREEN, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
            // Win+Ctrl+Enter (Narrator on or off) always reaches Windows.
            let narrator = k.vkCode == u32::from(VK_RETURN.0) && i.held & CTRL != 0 && i.held & WIN != 0;
            // A key Windows saw go down goes up there too, captured or not (no stuck Alt).
            let windows_saw = !down && i.windows_down.remove(&k.vkCode);
            if ours && i.captured && !narrator && !windows_saw {
                let extended = k.flags.0 & LLKHF_EXTENDED.0 != 0;
                // Some programs inject a key with no scan code: Windows' own for its virtual key.
                let scan = if k.scanCode != 0 {
                    k.scanCode
                } else {
                    windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW(
                        k.vkCode,
                        windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC,
                    )
                };
                let usage = i.reverse.get(&(scan as u16, extended)).copied();
                if let Some(u) = usage {
                    if let Some((usage, down, modifiers)) = i.keyboard.key(u, down) {
                        drop(i);
                        post(&InputEvent::Key { hid_usage: usage, down, modifiers });
                    }
                }
                // Swallowed: Windows never sees it (the Start menu stays shut).
                return LRESULT(1);
            }
            if down {
                i.windows_down.insert(k.vkCode);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}
