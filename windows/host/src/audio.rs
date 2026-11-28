//! The PC's sound (kind 43, FORK EXTENSION Opus; `sill_audio`, `sill_net::audio`). Captured and
//! encoded only while it is wanted: Send Audio on, a session whose hello lists Opus, a picture
//! streaming, and the user's desktop (nothing while locked, LockPolicy). Each start is a new epoch,
//! its format kept for the sessions, then a packet every 10 ms while anything plays.
//!
//! What it is of follows the source, as upstream's: the Desktop's sound is everything the default
//! output plays (source "desktop"); a streamed window's is its app's own, the window's process and
//! its children (process loopback; source "app", `app` its name). Another source is a new epoch.
//! A Store app's window belongs to ApplicationFrameHost; the app's own process owns the
//! `Windows.UI.Core.CoreWindow` inside it (`app_pid`), and that process's tree is captured.

use crate::catalog::Catalog;
use sill_audio::capture::Target;
use sill_audio::pipeline::Pipeline;
use sill_net::audio::AudioPacket;
use sill_net::Host;
use sill_wire::StreamSource;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};

fn wanted(host: &Host) -> bool {
    host.hub.video().send_audio
        && host.audio.listeners() > 0
        && host.hub.streaming()
        && sill_input::win::user_desktop_active()
}

/// Whose sound the source's is, and its app's name for the format.
fn target(host: &Host, catalog: &Catalog) -> Option<(Target, Option<String>)> {
    match host.hub.source() {
        StreamSource::Desktop => Some((Target::Desktop, None)),
        StreamSource::Window(id) => {
            let h = catalog.hwnd(id)?;
            let pid = app_pid(HWND(h as *mut _));
            // A Store app's frame is listed as ApplicationFrameHost's: its title names the app.
            let name = host
                .windows
                .get()
                .and_then(|w| {
                    w.list().iter().find(|x| x.id == id).map(|x| {
                        if x.app_name.eq_ignore_ascii_case("ApplicationFrameHost") && !x.title.is_empty() {
                            x.title.clone()
                        } else {
                            x.app_name.clone()
                        }
                    })
                })
                .map(|n| sill_pairing::safe_text::label64(&n));
            (pid != 0).then_some((Target::App(pid), name))
        }
        StreamSource::None => None,
    }
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// The process whose sound a window's is: its own, or for a Store app's frame (owned by
/// ApplicationFrameHost) the process of the child window of another process inside it (the
/// app's CoreWindow).
fn app_pid(h: HWND) -> u32 {
    let pid = pid_of(h);
    let frame_host = sill_catalog::windows_list::exe_of(pid)
        .is_some_and(|e| e.to_ascii_lowercase().ends_with(r"\applicationframehost.exe"));
    if !frame_host {
        return pid;
    }
    unsafe extern "system" fn each(c: HWND, l: LPARAM) -> BOOL {
        let (frame, found) = &mut *(l.0 as *mut (u32, u32));
        let p = pid_of(c);
        if p != 0 && p != *frame {
            *found = p;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state = (pid, 0u32);
    unsafe {
        let _ = EnumChildWindows(Some(h), Some(each), LPARAM(&mut state as *mut _ as isize));
    }
    if state.1 != 0 {
        tracing::debug!(
            "Audio: a Store app's frame (ApplicationFrameHost {pid}); its app's process is {} ({}).",
            state.1,
            sill_catalog::windows_list::exe_of(state.1)
                .map(|e| e.rsplit(['\\', '/']).next().unwrap_or("").to_string())
                .unwrap_or_default()
        );
        state.1
    } else {
        pid
    }
}

pub fn spawn(host: Arc<Host>, catalog: Arc<Catalog>) {
    let _ = std::thread::Builder::new().name("sill-audio".into()).spawn(move || {
        let mut epoch: u16 = 0;
        loop {
            let source_at_start = host.hub.source();
            let aim = if wanted(&host) { target(&host, &catalog) } else { None };
            let Some((aim, app)) = aim else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            epoch = epoch.wrapping_add(1);
            let source = if app.is_some() || matches!(aim, Target::App(_)) { "app" } else { "desktop" };
            let mut p = match Pipeline::new(epoch, source, app.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    warn!("Audio: no Opus encoder ({e}); no sound.");
                    host.audio.set_note(Some("The PC's sound encoder did not start.".into()));
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };
            host.audio.set_format(epoch, p.format().to_vec());
            let of = match (&aim, &app) {
                (Target::Desktop, _) => "the desktop".to_string(),
                (Target::App(_), Some(n)) => n.clone(),
                (Target::App(pid), None) => format!("process {pid}"),
            };
            info!(
                "Audio: the sound of {of} to the devices, epoch {epoch}: Opus {} kbps, {} frames a packet, {}.",
                sill_audio::BITRATE / 1000,
                sill_audio::FRAMES_PER_PACKET,
                sill_audio::encoder::version()
            );
            let mut failed: Option<String> = None;
            let mut sent = 0u64;
            let r = sill_audio::capture::run(
                aim,
                // Stops when no longer wanted or another source streams (a new epoch).
                || wanted(&host) && host.hub.source() == source_at_start,
                |chunk| match p.push(&chunk) {
                    Ok(packets) => {
                        for k in packets {
                            sent += 1;
                            host.audio.send(AudioPacket { epoch, payload: Arc::new(k.payload), time: k.time });
                        }
                        true
                    }
                    Err(e) => {
                        failed = Some(e);
                        false
                    }
                },
            );
            match (r, failed) {
                (Ok(()), None) => {
                    host.audio.set_note(None);
                    info!("Audio: stopped after {sent} packets ({} gaps).", p.gaps());
                }
                (Err(e), _) | (Ok(()), Some(e)) => {
                    warn!("Audio: {e}; starting again in 1 s.");
                    host.audio.set_note(Some(format!("Couldn’t capture the sound of {of}: {e}")));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    });
}
