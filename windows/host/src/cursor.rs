//! The pointer's shape for the devices (kind 14), as the Mac's CursorShapeWatcher: the video never
//! carries the cursor, the device draws its own pointer, and this tells it which picture to use
//! (the arrow, an I-beam over text, a hand over a link, a resize arrow at an edge).
//!
//! Polled 20 times a second while a device is connected: `GetCursorInfo` is a handle compare, and
//! the picture is read and encoded only when the handle changes (and sent only when the picture
//! did). Nothing while the computer is locked or another desktop has the input (LockPolicy).

use sill_net::Host;
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;

const POLL: Duration = Duration::from_millis(50);
const IDLE: Duration = Duration::from_millis(250);

pub fn spawn(host: Arc<Host>) {
    let _ = std::thread::Builder::new().name("sill-cursor".into()).spawn(move || {
        let mut last: Option<isize> = None;
        loop {
            let (home, remote) = host.sessions();
            if home + remote == 0 {
                last = None;
                std::thread::sleep(IDLE);
                continue;
            }
            if !sill_input::win::user_desktop_active() {
                last = None;
                host.cursor.send_if_modified(|c| c.take().is_some());
                std::thread::sleep(IDLE);
                continue;
            }
            if let Some(handle) = sill_catalog::cursor::current() {
                if last != Some(handle) {
                    last = Some(handle);
                    if let Some(blob) = blob(&host, handle) {
                        host.cursor.send_if_modified(|c| {
                            if c.as_deref() == Some(&blob) {
                                return false;
                            }
                            *c = Some(Arc::new(blob));
                            true
                        });
                    }
                }
            }
            std::thread::sleep(POLL);
        }
    });
}

/// Kind 14's payload for cursor `handle`: hotspot and size in points (the Desktop's monitor's
/// pixels over its scale, as the desktop's frame is measured), then the PNG.
fn blob(host: &Host, handle: isize) -> Option<Vec<u8>> {
    let p = sill_catalog::cursor::picture(handle)?;
    let png = sill_catalog::png_from_bgra(p.width, p.height, &p.bgra).ok()?;
    let scale = crate::displays::desktop_monitor(&host.hub)
        .map(|m| m.dpi_scale)
        .filter(|s| s.is_finite() && *s >= 1.0)
        .unwrap_or(1.0);
    let pt = |v: f64| (v / scale) as f32;
    debug!("Cursor shape: {}x{} px, hotspot {},{}, {} bytes.", p.width, p.height, p.hot_x, p.hot_y, png.len());
    Some(
        sill_wire::CursorShape {
            hot_x: pt(f64::from(p.hot_x)),
            hot_y: pt(f64::from(p.hot_y)),
            width: pt(f64::from(p.width)),
            height: pt(f64::from(p.height)),
            png,
        }
        .encoded(),
    )
}
