//! What file transfer needs from Windows (the rules: `sill_net::files`): the user's Downloads
//! folder, and the file dialog a device's kind 203 opens, in front on the monitor that streams.

use std::path::PathBuf;
use tracing::warn;
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FileOpenDialog, IFileOpenDialog, SHGetKnownFolderPath, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowThreadProcessId,
    SetForegroundWindow, ShowWindow, SW_SHOWNA, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

fn take(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

/// The Downloads known folder (moved or redirected ones included).
pub fn downloads() -> Option<PathBuf> {
    let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
    take(p).map(PathBuf::from)
}

pub struct WinPicker;

impl sill_net::files::FilePicker for WinPicker {
    fn pick(&self, display: Option<String>) -> Vec<PathBuf> {
        // Its own thread: the dialog needs a single-threaded COM apartment.
        std::thread::Builder::new()
            .name("sill-file-dialog".into())
            .spawn(move || unsafe { pick(display) })
            .ok()
            .and_then(|t| t.join().ok())
            .unwrap_or_default()
    }
}

unsafe fn pick(display: Option<String>) -> Vec<PathBuf> {
    if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() {
        return Vec::new();
    }
    let picked = dialog(display).unwrap_or_else(|e| {
        warn!("File dialog: {e}");
        Vec::new()
    });
    CoUninitialize();
    picked
}

unsafe fn dialog(display: Option<String>) -> windows::core::Result<Vec<PathBuf>> {
    // A tiny owner window in the middle of the streamed monitor: the dialog opens over it, in
    // front (taken from the foreground window's thread, the one Windows lets bring a window up).
    let monitors = sill_capture::monitors();
    let m = display
        .and_then(|d| monitors.iter().find(|m| m.device == d).cloned())
        .or_else(|| monitors.iter().find(|m| m.primary).cloned());
    let (x, y) = m.map_or((0, 0), |m| (m.left + m.width as i32 / 2, m.top + m.height as i32 / 2));
    let owner = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        w!("STATIC"),
        w!("Bridge"),
        WS_POPUP,
        x,
        y,
        1,
        1,
        None,
        None,
        None,
        None,
    )?;
    let _ = ShowWindow(owner, SW_SHOWNA);
    to_front(owner);
    let result = (|| {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
        d.SetTitle(w!("Send files to your device"))?;
        d.SetOkButtonLabel(w!("Send"))?;
        if d.Show(Some(owner)).is_err() {
            return Ok(Vec::new()); // cancelled
        }
        let items = d.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            if let Some(p) = take(items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?) {
                paths.push(PathBuf::from(p));
            }
        }
        Ok(paths)
    })();
    let _ = DestroyWindow(owner);
    result
}

/// Brings `w` to the front: Windows lets the foreground window's thread do it, so this thread
/// joins that one's input for the moment.
unsafe fn to_front(w: HWND) {
    let fg = GetForegroundWindow();
    let theirs = GetWindowThreadProcessId(fg, None);
    let ours = GetCurrentThreadId();
    let joined = theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, true).as_bool();
    let _ = BringWindowToTop(w);
    let _ = SetForegroundWindow(w);
    if joined {
        let _ = AttachThreadInput(ours, theirs, false);
    }
}
