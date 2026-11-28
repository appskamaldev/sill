//! The clipboard both ways with the host (kind 32, upstream `Clipboard.swift` /
//! `ClipboardPolicy.swift`, the device's side): subscribed with `{}` once the host's window list
//! says `clipboard` 1; the host's copies become this PC's clipboard (`CF_UNICODETEXT`, with the
//! marker `me.saffer.sill.viewer` so the change is not sent back); this PC's copies go to the host
//! as `{"text":…}` (at most 256 KiB, the JSON at most 1 MiB). Copies an app marks
//! `ExcludeClipboardContentFromMonitorProcessing` (password managers) stay on the PC, as the
//! host's rule here does. Never logs what was copied.
//!
//! The window is the clipboard's owner and listener (`AddClipboardFormatListener`); the window
//! thread calls `changed` on `WM_CLIPBOARDUPDATE`, the network thread `set` with the host's text.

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

struct State {
    hwnd: isize,
    marker: u32,
    excluded: u32,
    /// The sequence number after this viewer's own last write.
    own: Option<u32>,
    /// The host takes the clipboard (its list said `clipboard` ≥ 1) and this viewer subscribed.
    shared: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn install(hwnd: HWND) {
    unsafe {
        let marker = RegisterClipboardFormatW(w!("me.saffer.sill.viewer"));
        let excluded = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        let _ = AddClipboardFormatListener(hwnd);
        *STATE.lock().unwrap() = Some(State { hwnd: hwnd.0 as isize, marker, excluded, own: None, shared: false });
    }
}

/// The host's list says it takes the clipboard: from now on copies go both ways.
pub fn start_sharing() -> bool {
    let mut s = STATE.lock().unwrap();
    match s.as_mut() {
        Some(st) if !st.shared => {
            st.shared = true;
            true
        }
        _ => false,
    }
}

fn open(hwnd: isize) -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(HWND(hwnd as *mut _))) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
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
pub fn set(text: &str) -> bool {
    let mut s = STATE.lock().unwrap();
    let Some(st) = s.as_mut() else { return false };
    if text.is_empty() || text.len() > MAX_TEXT || !open(st.hwnd) {
        return false;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let ok = unsafe {
        let mut ok = EmptyClipboard().is_ok();
        for (format, data) in [(u32::from(CF_UNICODETEXT.0), &bytes[..]), (st.marker, &[1u8][..])] {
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
        st.own = Some(unsafe { GetClipboardSequenceNumber() });
    }
    ok
}

/// `WM_CLIPBOARDUPDATE`: this PC's copy, as kind 32's JSON for the host, unless it is this
/// viewer's own write, excluded by its app, not text, empty or too long, or sharing is off.
pub fn changed() -> Option<Vec<u8>> {
    let s = STATE.lock().unwrap();
    let st = s.as_ref()?;
    if !st.shared {
        return None;
    }
    unsafe {
        let seq = GetClipboardSequenceNumber();
        if st.own == Some(seq)
            || IsClipboardFormatAvailable(st.marker).is_ok()
            || IsClipboardFormatAvailable(st.excluded).is_ok()
        {
            return None;
        }
        if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT.0)).is_err() || !open(st.hwnd) {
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
