//! The PC's sound (kind 43, FORK EXTENSION Opus; `sill_audio`, `sill_net::audio`). Captured and
//! encoded only while it is wanted: Send Audio on, a session whose hello lists Opus, a picture
//! streaming, and the user's desktop (nothing while locked, LockPolicy). Each start is a new epoch,
//! its format kept for the sessions, then a packet every 10 ms while anything plays (loopback
//! delivers nothing over silence, and the next sound starts a new segment).
//!
//! The Desktop's sound is everything the default output plays. A streamed window's is the same
//! for now (source "desktop"); its app's own sound (process loopback) comes next.

use sill_audio::pipeline::Pipeline;
use sill_net::audio::AudioPacket;
use sill_net::Host;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

fn wanted(host: &Host) -> bool {
    host.hub.video().send_audio
        && host.audio.listeners() > 0
        && host.hub.streaming()
        && sill_input::win::user_desktop_active()
}

pub fn spawn(host: Arc<Host>) {
    let _ = std::thread::Builder::new().name("sill-audio".into()).spawn(move || {
        let mut epoch: u16 = 0;
        loop {
            if !wanted(&host) {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            epoch = epoch.wrapping_add(1);
            let mut p = match Pipeline::new(epoch, "desktop", None) {
                Ok(p) => p,
                Err(e) => {
                    warn!("Audio: no Opus encoder ({e}); no sound.");
                    host.audio.set_note(Some("The PC's sound encoder did not start.".into()));
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };
            host.audio.set_format(epoch, p.format().to_vec());
            info!(
                "Audio: the PC's sound to the devices, epoch {epoch}: Opus {} kbps, {} frames a packet, {}.",
                sill_audio::BITRATE / 1000,
                sill_audio::FRAMES_PER_PACKET,
                sill_audio::encoder::version()
            );
            let mut failed: Option<String> = None;
            let mut sent = 0u64;
            let r = sill_audio::capture::run(
                || wanted(&host),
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
                    host.audio.set_note(Some(format!("Couldn’t capture the PC’s sound: {e}")));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    });
}
