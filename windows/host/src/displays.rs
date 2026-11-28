//! The PC's monitors as the Desktop's stops (kind 47; the rules: `sill_net::displays`, upstream
//! DesktopDisplays). The Desktop's capture, input, pointer and cursor scale all follow
//! `desktop_monitor`: the stop a device stepped to while it stands, else the primary, and always
//! the primary while the computer is locked.

use sill_capture::Monitor;
use sill_net::displays::{candidates, DisplaySource, Stop};
use sill_net::Hub;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

fn stop_of(m: &Monitor) -> Stop {
    Stop {
        device: m.device.clone(),
        left: m.left,
        top: m.top,
        width: m.width,
        height: m.height,
        primary: m.primary,
        name: m.name.clone(),
    }
}

/// The stops now, in the cycle's order.
pub fn stops() -> Vec<Stop> {
    candidates(sill_capture::monitors().iter().map(stop_of).collect())
}

/// The monitor the Desktop streams now.
pub fn desktop_monitor(hub: &Hub) -> Option<Monitor> {
    let monitors = sill_capture::monitors();
    let stops = candidates(monitors.iter().map(stop_of).collect());
    let locked = !sill_input::win::user_desktop_active();
    let shown = hub.desktop_display(&stops, locked)?;
    monitors.into_iter().find(|m| m.device == shown.device).or_else(sill_capture::primary_monitor)
}

pub struct WinDisplays;

impl DisplaySource for WinDisplays {
    fn stops(&self) -> Vec<Stop> {
        stops()
    }

    fn locked(&self) -> bool {
        !sill_input::win::user_desktop_active()
    }

    fn move_pointer(&self, (x, y): (i32, i32)) {
        unsafe {
            let _ = SetCursorPos(x, y);
        }
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p).ok()? };
        Some((p.x, p.y))
    }
}
