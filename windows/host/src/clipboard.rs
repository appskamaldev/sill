//! The PC's clipboard for kind 32 (the rules: `sill_net::clipboard`, upstream HostClipboard).
//!
//! A message-only window of its own owns what the host writes and hears every copy
//! (`AddClipboardFormatListener`, and a 250 ms look at `GetClipboardSequenceNumber` besides, as
//! upstream looks four times a second). Only while a device subscribes and the computer is not
//! locked is the clipboard read; what is on it when the first device subscribes is never sent.
//!
//! A device's text is written as `CF_UNICODETEXT` with two more formats: the host's marker
//! (`me.saffer.sill.clipboard`, its value this launch's ID), so its own write never goes back
//! out, and `CanUploadToCloudClipboard` 0, so Windows' cloud clipboard does not carry it to the
//! person's other PCs (upstream writes `.currentHostOnly`). The sequence number after the write is
//! kept too. Written on the session's thread before its next input, so a Ctrl+V the device sends
//! right after finds it.
//!
//! A copy whose app marked it `ExcludeClipboardContentFromMonitorProcessing` (password managers
//! do) is never read nor sent: "skipped (excluded by its app)". Upstream sends such copies since
//! 2026-10-29; this follows Windows' documented rule for clipboard monitors instead.
//!
//! Never logs what was copied, only sizes.

use sill_net::clipboard::{host_decides, Board, SETTLE};
use sill_net::Host;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, SetTimer, HWND_MESSAGE, MSG,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLIPBOARDUPDATE, WM_TIMER, WNDCLASSW,
};

const LOOK: u32 = 250;

struct Seen {
    /// The sequence number the looks have dealt with.
    seq: u32,
    /// The one after this host's own last write.
    own: Option<u32>,
    /// The first look at a change whose clipboard was still empty.
    first_empty: Option<(u32, Instant)>,
    /// The last copy sent and when: an app that sets the clipboard and then flushes it (.NET,
    /// OLE) changes it twice with the same text, which goes once.
    last_sent: Option<(Vec<u8>, Instant)>,
}

pub struct WinBoard {
    hwnd: isize,
    launch_id: String,
    marker: u32,
    no_cloud: u32,
    excluded: u32,
    seen: Mutex<Seen>,
}

static WATCH: OnceLock<(Arc<WinBoard>, Arc<Host>)> = OnceLock::new();

/// Opens the clipboard for `hwnd`, a few tries: another app may hold it for a moment.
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

/// The bytes of a clipboard handle (the clipboard is open).
unsafe fn bytes_of(h: HANDLE) -> Option<Vec<u8>> {
    let g = HGLOBAL(h.0);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
    let _ = GlobalUnlock(g);
    Some(v)
}

impl WinBoard {
    /// What is on the clipboard: the marker's value and the text (a quarter more than the cap is
    /// read at most, so a huge copy still comes out "too long").
    fn read(&self) -> (Option<String>, Option<String>) {
        if !open(self.hwnd) {
            return (None, None);
        }
        let r = unsafe {
            let marker = GetClipboardData(self.marker).ok().and_then(|h| bytes_of(h)).map(|b| {
                let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                String::from_utf8_lossy(&b[..end]).into_owned()
            });
            let text = if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT.0)).is_ok() {
                GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|h| bytes_of(h)).map(|b| {
                    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
                    String::from_utf16_lossy(&units[..end])
                })
            } else {
                None
            };
            (marker, text)
        };
        unsafe {
            let _ = CloseClipboard();
        }
        r
    }

    /// A look: a change of the clipboard goes to the subscribers when the rules take it.
    fn look(&self, host: &Host) {
        if !host.clipboard.has_subscribers() || self.locked() {
            return;
        }
        let seq = unsafe { GetClipboardSequenceNumber() };
        let own = {
            let mut s = self.seen.lock().unwrap();
            if s.seq == seq {
                return;
            }
            // An app that copies empties the clipboard first, then writes: wait up to a second.
            if unsafe { CountClipboardFormats() } == 0 {
                match s.first_empty {
                    Some((q, t)) if q == seq && t.elapsed().as_secs_f64() >= SETTLE => {}
                    Some((q, _)) if q == seq => return,
                    _ => {
                        s.first_empty = Some((seq, Instant::now()));
                        return;
                    }
                }
            }
            s.seq = seq;
            s.first_empty = None;
            s.own
        };
        // Asked without opening the clipboard: an excluded copy is never read.
        let excluded = unsafe { IsClipboardFormatAvailable(self.excluded) }.is_ok();
        let (marker, text) = if own == Some(seq) || excluded { (None, None) } else { self.read() };
        match host_decides(seq, own, marker.as_deref(), &self.launch_id, excluded, text.as_deref()) {
            Ok(p) => {
                let mut s = self.seen.lock().unwrap();
                if s.last_sent.as_ref().is_some_and(|(q, t)| *q == p && t.elapsed() < Duration::from_secs(1)) {
                    debug!("Clipboard: change {seq} not sent (the same text again).");
                    return;
                }
                s.last_sent = Some((p.clone(), Instant::now()));
                drop(s);
                debug!("Clipboard: change {seq} sent to the devices ({} bytes of JSON).", p.len());
                host.clipboard.copied(p);
            }
            Err(sill_net::clipboard::Skip::Excluded) => {
                info!("Clipboard: change {seq} skipped (excluded by its app).");
            }
            Err(why) => debug!("Clipboard: change {seq} not sent ({why:?})."),
        }
    }
}

impl Board for WinBoard {
    fn write(&self, text: &str) -> bool {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        let mut marker = self.launch_id.as_bytes().to_vec();
        marker.push(0);
        if !open(self.hwnd) {
            warn!("Clipboard: a device's text not set; another app holds the clipboard.");
            return false;
        }
        let ok = unsafe {
            let mut ok = EmptyClipboard().is_ok();
            for (format, data) in [
                (u32::from(CF_UNICODETEXT.0), &bytes[..]),
                (self.marker, &marker[..]),
                (self.no_cloud, &0u32.to_le_bytes()[..]),
            ] {
                if let Some(g) = global(data) {
                    if SetClipboardData(format, Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                        ok &= format != u32::from(CF_UNICODETEXT.0);
                    }
                }
            }
            let _ = CloseClipboard();
            ok
        };
        if ok {
            self.seen.lock().unwrap().own = Some(unsafe { GetClipboardSequenceNumber() });
        }
        ok
    }

    fn locked(&self) -> bool {
        !sill_input::win::user_desktop_active()
    }

    fn take_as_seen(&self) {
        let mut s = self.seen.lock().unwrap();
        s.seq = unsafe { GetClipboardSequenceNumber() };
        s.first_empty = None;
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE || msg == WM_TIMER {
        if let Some((board, host)) = WATCH.get() {
            board.look(host);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Starts the clipboard's window and gives `host.clipboard` its board.
pub fn spawn(host: Arc<Host>) {
    let _ = std::thread::Builder::new().name("sill-clipboard".into()).spawn(move || unsafe {
        let class = w!("SillHostClipboard");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Sill clipboard"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) else {
            warn!("Clipboard: no window; the clipboard is not shared.");
            return;
        };
        let marker = RegisterClipboardFormatW(w!("me.saffer.sill.clipboard"));
        let no_cloud = RegisterClipboardFormatW(w!("CanUploadToCloudClipboard"));
        let excluded = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        if marker == 0 || no_cloud == 0 || excluded == 0 {
            warn!("Clipboard: its formats could not be registered; the clipboard is not shared.");
            return;
        }
        let board = Arc::new(WinBoard {
            hwnd: hwnd.0 as isize,
            launch_id: host.launch_id.clone(),
            marker,
            no_cloud,
            excluded,
            seen: Mutex::new(Seen { seq: GetClipboardSequenceNumber(), own: None, first_empty: None, last_sent: None }),
        });
        let _ = WATCH.set((board.clone(), host.clone()));
        if AddClipboardFormatListener(hwnd).is_err() {
            debug!("Clipboard: no change listener; looking every {LOOK} ms only.");
        }
        SetTimer(Some(hwnd), 1, LOOK, None);
        let _ = host.clipboard.board.set(board);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}
