//! The PC's sound (kind 43, FORK EXTENSION Opus; `sill_audio`, `sill_net::audio`). Captured and
//! encoded only while it is wanted: Send Audio on, a session whose hello lists Opus, a picture
//! streaming, and the user's desktop (nothing while locked, LockPolicy). Each start is a new epoch,
//! its format kept for the sessions, then a packet every 10 ms while anything plays.
//!
//! What it is of follows the source, as upstream's: the Desktop's sound is everything the default
//! output plays (source "desktop"); a streamed window's is its app's own, the window's process and
//! its children (process loopback; source "app", `app` its name). Another source is a new epoch.
//! A Store app's window belongs to ApplicationFrameHost, whose tree is not the app's: its sound is
//! not caught (accepted for now).

use crate::catalog::Catalog;
use sill_audio::capture::Target;
use sill_audio::pipeline::Pipeline;
use sill_net::audio::AudioPacket;
use sill_net::Host;
use sill_wire::StreamSource;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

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
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(HWND(h as *mut _), Some(&mut pid)) };
            let name = host
                .windows
                .get()
                .and_then(|w| w.list().iter().find(|x| x.id == id).map(|x| x.app_name.clone()))
                .map(|n| sill_pairing::safe_text::label64(&n));
            (pid != 0).then_some((Target::App(pid), name))
        }
        StreamSource::None => None,
    }
}

pub fn spawn(host: Arc<Host>, catalog: Arc<Catalog>) {
    let _ = std::thread::Builder::new().name("sill-audio".into()).spawn(move || {
        let mut epoch: u16 = 0;
        loop {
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
                // Stops when no longer wanted or the source's sound is another's (a new epoch).
                || wanted(&host) && target(&host, &catalog).map(|t| t.0) == Some(aim),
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
