//! The PC's pointer for the devices that are not moving it (kind 26, upstream PointerWatch): who
//! moves it is `sill_net::pointer`; this thread reads where it is (`GetCursorPos`, no permission,
//! about a microsecond) against what streams, and publishes the reading the sessions send.
//!
//! Sampled at the link tick's pace (30 ms) while a device is connected, and every 16 ms while the
//! pointer moves over the source, so a device watching sees it as smoothly as the picture.
//! Nothing while the computer is locked or another desktop has the input (LockPolicy), nor while
//! nothing streams or a streamed window is off screen (minimized, another virtual desktop): then
//! it is "not inside".

use crate::input::DesktopInput;
use sill_net::pointer::{fraction, Reading};
use sill_net::Host;
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

const TICK: Duration = Duration::from_millis(30);
const MOVING: Duration = Duration::from_millis(16);
const IDLE: Duration = Duration::from_millis(250);

pub fn spawn(host: Arc<Host>, input: Arc<DesktopInput>) {
    let _ = std::thread::Builder::new().name("sill-pointer".into()).spawn(move || loop {
        let (home, remote) = host.sessions();
        if home + remote == 0 || !sill_input::win::user_desktop_active() {
            host.pointer_reading.send_if_modified(|r| r.take().is_some());
            std::thread::sleep(IDLE);
            continue;
        }
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_err() {
            host.pointer_reading.send_if_modified(|r| r.take().is_some());
            std::thread::sleep(TICK);
            continue;
        }
        let now = host.now_s();
        let at = (f64::from(p.x), f64::from(p.y));
        let (controller, moving) = {
            let mut c = host.pointer.lock().unwrap();
            c.read(at, now);
            (c.controller(), c.is_moving(now))
        };
        let reading = input.target().map(|(r, window)| {
            let rect = (f64::from(r.left), f64::from(r.top), f64::from(r.width), f64::from(r.height));
            let (x, y, inside) = fraction(at, rect);
            let shown = window.is_none_or(|h| sill_catalog::windows_list::on_screen(HWND(h as *mut _)));
            Reading { x, y, inside: inside && shown, controller }
        });
        host.pointer_reading.send_if_modified(|r| {
            if *r == reading {
                return false;
            }
            *r = reading;
            true
        });
        let inside = reading.is_some_and(|r| r.inside);
        std::thread::sleep(if moving && inside { MOVING } else { TICK });
    });
}
