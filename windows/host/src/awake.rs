//! Keeps the PC from sleeping while a device has a session, as the Mac host keeps the Mac awake
//! for a connected device (upstream `DisplayWake.swift` intent): a PC that sleeps mid-session drops
//! the session and cannot be reached afterwards.
//!
//! - While at least one session is open: `ES_CONTINUOUS | ES_SYSTEM_REQUIRED` on this thread (the
//!   state belongs to the thread that set it, so the thread stays alive for the host's lifetime).
//! - A new session also resets the display's idle timer once (`ES_DISPLAY_REQUIRED` without
//!   `ES_CONTINUOUS`), as upstream declares user activity on each connection; the display then
//!   sleeps again by Windows' own setting. Nothing is held for the display.
//! - The last session gone: `ES_CONTINUOUS` alone, and Windows' own sleep timers apply again.

use sill_net::Host;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};

pub fn spawn(host: Arc<Host>) {
    let _ = std::thread::Builder::new().name("keep-awake".into()).spawn(move || {
        let (mut held, mut last) = (false, 0usize);
        loop {
            let (home, remote) = host.sessions();
            let now = home + remote;
            if now > last {
                unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
            }
            if now > 0 && !held {
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                info!("Keeping this PC awake while a device is connected.");
                held = true;
            } else if now == 0 && held {
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
                info!("No device connected: Windows' sleep settings apply again.");
                held = false;
            }
            last = now;
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}
