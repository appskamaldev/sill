//! The clipboard both ways with the host (kind 32, upstream `Clipboard.swift` /
//! `ClipboardPolicy.swift`, the device's side): subscribed with `{}` once the host's window list
//! says `clipboard` 1; the host's copies become this PC's clipboard (`CF_UNICODETEXT`, with the
//! marker `me.saffer.sill.viewer` so the change is not sent back); this PC's copies go to the host
//! as `{"text":…}` (at most 256 KiB, the JSON at most 1 MiB). Copies an app marks
//! `ExcludeClipboardContentFromMonitorProcessing` (password managers) stay on the PC, as the
//! host's rule here does. Never logs what was copied.
//!
//! - This PC's copies go only while the viewer's window is in front; one made while it was not
//!   goes when it comes back to the front (the newest only).
//! - A later window list without `clipboard` 1 stops the sharing (`stop_sharing`).
//! - The host's copies are written at most `PER_SECOND` times a second (the network thread
//!   coalesces), marked to stay out of Windows' clipboard history and cloud clipboard.
//!
//! The window is the clipboard's owner and listener (`AddClipboardFormatListener`); the window
//! thread calls `changed` on `WM_CLIPBOARDUPDATE` and on activation, a writer `set` with the host's
//! text. `STATE` is never held while the clipboard is being opened, and the window thread's opens
//! give up within a few milliseconds: that thread also runs the keyboard hook.

use std::sync::Mutex;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;

const MAX_TEXT: usize = 256 * 1024;
/// The host's copies written on this PC, at most a second.
pub const PER_SECOND: u32 = 4;

struct State {
    hwnd: isize,
    marker: u32,
    excluded: u32,
    /// `CanIncludeInClipboardHistory` and `CanUploadToCloudClipboard`: DWORD 0 on our writes.
    history: u32,
    cloud: u32,
    /// The sequence number after this viewer's own last write.
    own: Option<u32>,
    /// The sequence number `changed` last looked at (sent or not).
    seen: Option<u32>,
    /// The host takes the clipboard (its list said `clipboard` ≥ 1) and this viewer subscribed.
    shared: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn install(hwnd: HWND) {
    unsafe {
        let marker = RegisterClipboardFormatW(w!("me.saffer.sill.viewer"));
        let excluded = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        let cloud = RegisterClipboardFormatW(w!("CanUploadToCloudClipboard"));
        let _ = AddClipboardFormatListener(hwnd);
        *STATE.lock().unwrap() = Some(State {
            hwnd: hwnd.0 as isize,
            marker,
            excluded,
            history,
            cloud,
            own: None,
            seen: None,
            shared: false,
        });
    }
}

/// The host's list says it takes the clipboard: from now on copies go both ways.
pub fn start_sharing() -> bool {
    let mut s = STATE.lock().unwrap();
    match s.as_mut() {
        Some(st) if !st.shared => {
            st.shared = true;
            // What is on the clipboard already stays here; the next copy goes.
            st.seen = Some(unsafe { GetClipboardSequenceNumber() });
            true
        }
        _ => false,
    }
}

/// The host's list no longer says it takes the clipboard (or the session ended). True when it was
/// shared.
pub fn stop_sharing() -> bool {
    let mut s = STATE.lock().unwrap();
    s.as_mut().is_some_and(|st| std::mem::replace(&mut st.shared, false))
}

/// Opens the clipboard, trying `tries` times `pause` apart.
fn open(hwnd: isize, tries: u32, pause: Duration) -> bool {
    for n in 0..tries {
        if unsafe { OpenClipboard(Some(HWND(hwnd as *mut _))) }.is_ok() {
            return true;
        }
        if n + 1 < tries {
            std::thread::sleep(pause);
        }
    }
    false
}

fn global(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(g);
        Some(g)
    }
}

/// The host's text becomes this PC's clipboard. True when written.
/// Not on the window thread: it may wait up to 100 ms for the clipboard.
pub fn set(text: &str) -> bool {
    let Some((hwnd, marker, history, cloud)) =
        STATE.lock().unwrap().as_ref().map(|st| (st.hwnd, st.marker, st.history, st.cloud))
    else {
        return false;
    };
    if text.is_empty() || text.len() > MAX_TEXT || !open(hwnd, 10, Duration::from_millis(10)) {
        return false;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let ok = unsafe {
        let mut ok = EmptyClipboard().is_ok();
        let zero = 0u32.to_le_bytes();
        for (format, data) in
            [(u32::from(CF_UNICODETEXT.0), &bytes[..]), (marker, &[1u8][..]), (history, &zero[..]), (cloud, &zero[..])]
        {
            match global(data) {
                Some(g) => {
                    if SetClipboardData(format, Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                        ok = false;
                    }
                }
                None => ok = false,
            }
        }
        let _ = CloseClipboard();
        ok
    };
    if ok {
        if let Some(st) = STATE.lock().unwrap().as_mut() {
            st.own = Some(unsafe { GetClipboardSequenceNumber() });
        }
    }
    ok
}

/// `WM_CLIPBOARDUPDATE` with the window in front, or the window back in front: this PC's copy, as
/// kind 32's JSON for the host, unless it was looked at already, is this viewer's own write,
/// excluded by its app, not text, empty or too long, or sharing is off. The window thread: gives up
/// on a clipboard another program holds within a few milliseconds.
pub fn changed() -> Option<Vec<u8>> {
    let (hwnd, marker, excluded) = {
        let mut s = STATE.lock().unwrap();
        let st = s.as_mut()?;
        if !st.shared {
            return None;
        }
        let seq = unsafe { GetClipboardSequenceNumber() };
        if st.seen == Some(seq) || st.own == Some(seq) {
            return None;
        }
        st.seen = Some(seq);
        (st.hwnd, st.marker, st.excluded)
    };
    unsafe {
        if IsClipboardFormatAvailable(marker).is_ok() || IsClipboardFormatAvailable(excluded).is_ok() {
            return None;
        }
        if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT.0)).is_err() {
            return None;
        }
        if !open(hwnd, 3, Duration::from_millis(2)) {
            // Another program holds it: tried again on the next change or activation.
            if let Some(st) = STATE.lock().unwrap().as_mut() {
                st.seen = None;
            }
            return None;
        }
        let text = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let n = GlobalSize(g) / 2;
            let units = std::slice::from_raw_parts(p, n);
            let end = units.iter().position(|&c| c == 0).unwrap_or(n);
            let t = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(g);
            Some(t)
        });
        let _ = CloseClipboard();
        let text = text?;
        if text.is_empty() || text.len() > MAX_TEXT {
            return None;
        }
        let json = sill_wire::encode(&sill_wire::Clipboard { text: Some(text), ..Default::default() });
        (json.len() <= sill_wire::MAX_CLIENT_PAYLOAD).then_some(json)
    }
}
