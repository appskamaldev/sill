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
//!   and takes it again. Losing the front lets every key and button up.

use sill_client::keys::Keyboard;
use sill_wire::{encode, InputEvent, Kind, PointerAction};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_HOME, VK_MENU,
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
}

pub static INPUT: OnceLock<Mutex<Input>> = OnceLock::new();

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

pub fn install(hwnd: HWND, send: Send) {
    let _ = SEND.set(send);
    let _ = INPUT.set(Mutex::new(Input {
        hwnd: hwnd.0 as isize,
        keyboard: Keyboard::default(),
        captured: true,
        buttons: (false, false),
        drawn: None,
        reverse: reverse_keymap(),
    }));
    unsafe {
        let _ = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0);
    }
}

pub fn title_suffix(captured: bool) -> &'static str {
    if captured {
        " — Ctrl+Alt+Home releases the keyboard"
    } else {
        " — keyboard released (Ctrl+Alt+Home takes it)"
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
            unsafe {
                if down {
                    SetCapture(hwnd);
                } else if !(i.buttons.0 || i.buttons.1) {
                    let _ = ReleaseCapture();
                }
            }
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
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        if let Some(m) = INPUT.get() {
            let ours = GetForegroundWindow().0 as isize == m.lock().unwrap().hwnd;
            if ours {
                let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
                let down = wp.0 as u32 == WM_KEYDOWN || wp.0 as u32 == WM_SYSKEYDOWN;
                let held =
                    |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| GetAsyncKeyState(vk.0 as i32) < 0;
                // Ctrl+Alt+Home: the keyboard back to Windows, or to the Mac again.
                if k.vkCode == u32::from(VK_HOME.0) && down && held(VK_CONTROL) && held(VK_MENU) {
                    let captured = {
                        let mut i = m.lock().unwrap();
                        i.captured = !i.captured;
                        i.captured
                    };
                    if !captured {
                        release_all();
                    }
                    let hwnd = HWND(m.lock().unwrap().hwnd as *mut _);
                    let _ = PostMessageW(
                        Some(hwnd),
                        crate::window::WM_CAPTURE_CHANGED,
                        WPARAM(usize::from(captured)),
                        LPARAM(0),
                    );
                    return LRESULT(1);
                }
                let mut i = m.lock().unwrap();
                if i.captured {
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
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}
