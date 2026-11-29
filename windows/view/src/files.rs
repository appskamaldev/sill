//! File transfer in the viewer: this PC as the device side of PROTOCOL.md §13 (fork kinds
//! 200–203), offered only while the host's list says `files: 1`.
//!
//! - Send: the window menu's "Send File to Mac…" (this PC's file dialog, multi-select) or files
//!   dropped from Explorer onto the window. Each goes as an offer, then chunks at most 2 MiB past
//!   the host's last progress, through the session's one-slot chunk queue (input never waits
//!   behind more than one chunk). Ids from 1.
//! - Get: "Get File from Mac…" sends kind 203; the Mac's open panel appears in the picture and is
//!   used with this window's mouse. What it sends lands in `Downloads\Bridge` as the host's
//!   receiving does (`sill_net::files::Incoming`: a `.part` file, never overwriting, the mark of
//!   the web, never opened).
//! - A small label at the bottom of the window says what is going on; a click on it while a file
//!   goes cancels it. Errors are said in plain words.

use sill_client::session;
use sill_net::files::{status_message, FileOut, Incoming, Step};
use sill_wire::files::{FileOffer, FileState, FileStatus, FILE_CHUNK, FILE_OFFER, FILE_PICK, FILE_STATUS};
use sill_wire::{decode, Kind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::mpsc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FileOpenDialog, IFileOpenDialog, SHGetKnownFolderPath, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// What the window asks of the session.
pub enum Cmd {
    Send(Vec<PathBuf>),
    Get,
    Cancel,
}

/// Where the window's asks go (the session thread holds the other end, across reconnects).
pub static CMDS: OnceLock<mpsc::UnboundedSender<Cmd>> = OnceLock::new();
/// The host takes and sends files (its list's `files` is 1).
pub static AVAILABLE: AtomicBool = AtomicBool::new(false);
/// The label: its text, and whether a click on it cancels (a file is going). `None`: hidden.
pub static LABEL: Mutex<Option<(String, bool)>> = Mutex::new(None);
/// The window: the menu or the label changed.
pub const WM_FILES: u32 = WM_APP + 6;

fn post(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_FILES, WPARAM(0), LPARAM(0));
    }
}

/// Shows `text` (`active`: a click cancels), or hides the label.
pub fn say(hwnd: isize, label: Option<(String, bool)>) {
    if let Some((text, _)) = &label {
        tracing::info!("Files: {text}");
    }
    *LABEL.lock().unwrap() = label;
    post(hwnd);
}

pub fn set_available(hwnd: isize, on: bool) {
    if AVAILABLE.swap(on, Ordering::Relaxed) != on {
        post(hwnd);
    }
}

fn percent(done: u64, size: u64) -> u64 {
    done.saturating_mul(100).checked_div(size).unwrap_or(100)
}

/// `Downloads\Bridge` (the Downloads known folder, moved or redirected ones included).
pub fn received_dir() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(|d| PathBuf::from(d).join("Bridge"))
    }
}

/// This PC's file dialog over the viewer (its own thread: the dialog needs a single-threaded
/// apartment); the files picked, none when cancelled.
pub fn pick(owner: isize) -> Vec<PathBuf> {
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() {
            return Vec::new();
        }
        let r = (|| -> windows::core::Result<Vec<PathBuf>> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            d.SetTitle(w!("Send files to the Mac"))?;
            d.SetOkButtonLabel(w!("Send"))?;
            if d.Show(Some(HWND(owner as *mut _))).is_err() {
                return Ok(Vec::new());
            }
            let items = d.GetResults()?;
            let mut paths = Vec::new();
            for i in 0..items.GetCount()? {
                let p = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                if let Ok(s) = p.to_string() {
                    paths.push(PathBuf::from(s));
                }
                CoTaskMemFree(Some(p.0 as *const _));
            }
            Ok(paths)
        })();
        CoUninitialize();
        r.unwrap_or_default()
    }
}

/// The file being sent, as the label and a cancel need it.
#[derive(Default)]
struct Current {
    id: u32,
    name: String,
    size: u64,
}

/// Where a file this viewer sends goes: control messages at once, chunks through the session's
/// one-slot queue; the label follows.
struct ViewerOut {
    out: mpsc::UnboundedSender<Vec<u8>>,
    chunks: mpsc::Sender<Vec<u8>>,
    hwnd: isize,
    current: Arc<Mutex<Current>>,
    host: String,
}

impl FileOut for ViewerOut {
    fn control(&self, bytes: Vec<u8>) {
        let _ = self.out.send(bytes);
    }

    async fn chunk(&self, bytes: Vec<u8>) -> bool {
        self.chunks.send(bytes).await.is_ok()
    }

    fn started(&self, id: u32, name: &str, size: u64) {
        *self.current.lock().unwrap() = Current { id, name: name.into(), size };
        say(self.hwnd, Some((format!("Sending {name} to {}… (click to cancel)", self.host), true)));
    }

    fn progress(&self, confirmed: u64) {
        let c = self.current.lock().unwrap();
        let text = format!("Sending {} · {} % (click to cancel)", c.name, percent(confirmed, c.size));
        drop(c);
        say(self.hwnd, Some((text, true)));
    }

    fn finished(&self, name: &str, result: Result<u64, String>) {
        let text = match result {
            Ok(_) => format!("Sent {name} to {}.", self.host),
            Err(why) if name.is_empty() => format!("Not sent: {why}."),
            Err(why) => format!("{name} was not sent: {why}."),
        };
        say(self.hwnd, Some((text, false)));
    }
}

/// What one session is sending.
struct Outgoing {
    task: tokio::task::JoinHandle<()>,
    statuses: mpsc::UnboundedSender<FileStatus>,
    current: Arc<Mutex<Current>>,
}

/// One session's transfers.
pub struct Transfers {
    hwnd: isize,
    host: String,
    ids: Arc<AtomicU32>,
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
    /// A Get was asked and nothing came yet.
    asked: bool,
}

impl Transfers {
    /// `ids` lives across reconnects (a device numbers its files from 1).
    pub fn new(hwnd: isize, host: &str, ids: Arc<AtomicU32>) -> Transfers {
        Transfers { hwnd, host: host.into(), ids, incoming: None, outgoing: None, asked: false }
    }

    fn status(sess: &session::Session, st: FileStatus) {
        let _ = sess.out.send(status_message(&st));
    }

    fn sending(&self) -> bool {
        self.outgoing.as_ref().is_some_and(|o| !o.task.is_finished())
    }

    /// Nothing going either way, and no Get waiting.
    pub fn idle(&self) -> bool {
        self.incoming.is_none() && !self.sending() && !self.asked
    }

    /// The window's ask.
    pub fn command(&mut self, cmd: Cmd, sess: &session::Session) {
        let host = self.host.clone();
        if !AVAILABLE.load(Ordering::Relaxed) && !matches!(cmd, Cmd::Cancel) {
            return say(self.hwnd, Some((format!("{host} does not take files."), false)));
        }
        match cmd {
            Cmd::Send(paths) if !paths.is_empty() => {
                if self.sending() {
                    return say(
                        self.hwnd,
                        Some(("A file is still being sent; wait for it or cancel it.".into(), false)),
                    );
                }
                let (tx, mut rx) = mpsc::unbounded_channel();
                let current = Arc::new(Mutex::new(Current::default()));
                let out = ViewerOut {
                    out: sess.out.clone(),
                    chunks: sess.chunks.clone(),
                    hwnd: self.hwnd,
                    current: current.clone(),
                    host: host.clone(),
                };
                let ids = self.ids.clone();
                let task = tokio::spawn(async move {
                    sill_net::files::send_all(paths, &out, &mut rx, &ids, &host).await;
                });
                self.outgoing = Some(Outgoing { task, statuses: tx, current });
            }
            Cmd::Send(_) => {}
            Cmd::Get => {
                if self.incoming.is_some() {
                    return say(self.hwnd, Some(("A file is still coming; wait for it or cancel it.".into(), false)));
                }
                self.asked = true;
                let _ = sess.out.send(session::message(Kind::Unknown(FILE_PICK), b"{}".to_vec()));
                say(self.hwnd, Some((format!("Choose the files in {host}'s window, in the picture."), false)));
            }
            Cmd::Cancel => {
                if let Some(i) = self.incoming.take() {
                    Self::status(sess, FileStatus::new(i.id, FileState::Cancel));
                    say(self.hwnd, Some((format!("Cancelled: {} was not kept.", i.name), false)));
                } else if let Some(o) = self.outgoing.take().filter(|o| !o.task.is_finished()) {
                    o.task.abort();
                    let c = o.current.lock().unwrap();
                    Self::status(sess, FileStatus::new(c.id, FileState::Cancel));
                    say(self.hwnd, Some((format!("Cancelled: {} was not sent.", c.name), false)));
                }
            }
        }
    }

    /// Kinds 200–202 from the host (only while it said `files: 1`).
    pub fn message(&mut self, kind: u8, payload: &[u8], sess: &session::Session) {
        if !AVAILABLE.load(Ordering::Relaxed) {
            return;
        }
        let host = self.host.clone();
        match kind {
            FILE_OFFER => {
                let Some(offer) = decode::<FileOffer>(payload) else { return };
                let refuse = |why: &str| FileStatus::new(offer.id, FileState::Error).with_message(why);
                if self.incoming.is_some() {
                    return Self::status(sess, refuse("one file at a time"));
                }
                let Some(dir) = received_dir() else {
                    say(self.hwnd, Some(("No Downloads folder: the file was refused.".into(), false)));
                    return Self::status(sess, refuse("this PC has no Downloads folder"));
                };
                self.asked = false;
                match Incoming::start(&dir, &offer) {
                    Ok(mut i) => {
                        tracing::info!("File from {host}: {} ({} bytes).", i.name, i.size);
                        Self::status(sess, FileStatus::new(i.id, FileState::Accept));
                        if i.size == 0 {
                            match i.finish() {
                                Ok(p) => self.saved(sess, i.id, &p),
                                Err(e) => self.failed(sess, i.id, &i.name.clone(), &e),
                            }
                        } else {
                            say(self.hwnd, Some((format!("Receiving {}… (click to cancel)", i.name), true)));
                            self.incoming = Some(i);
                        }
                    }
                    Err(e) => {
                        let name = sill_net::files::clean_name(&offer.name);
                        say(self.hwnd, Some((format!("{name} was refused: {e}."), false)));
                        Self::status(sess, refuse(&e));
                    }
                }
            }
            FILE_CHUNK => {
                let Some((id, offset, data)) = sill_wire::files::decode_chunk(payload) else { return };
                let Some(i) = self.incoming.as_mut().filter(|i| i.id == id) else { return };
                match i.chunk(offset, data) {
                    Ok(Step::Written) => {}
                    Ok(Step::Progress(n)) => {
                        let text = format!("Receiving {} · {} % (click to cancel)", i.name, percent(n, i.size));
                        Self::status(sess, FileStatus::new(id, FileState::Progress).with_received(n));
                        say(self.hwnd, Some((text, true)));
                    }
                    Ok(Step::Done(p)) => {
                        self.incoming = None;
                        self.saved(sess, id, &p);
                    }
                    Err(e) => {
                        let name = i.name.clone();
                        self.incoming = None;
                        self.failed(sess, id, &name, &e);
                    }
                }
            }
            FILE_STATUS => {
                let Some(st) = decode::<FileStatus>(payload) else { return };
                let stops = matches!(st.state(), FileState::Cancel | FileState::Error);
                if st.id == 0 && stops {
                    // The answer to a Get.
                    self.asked = false;
                    let text = match st.state() {
                        FileState::Cancel => format!("Nothing was picked on {host}."),
                        _ => format!("{host} could not send files: {}.", sill_net::files::safe_message(&st)),
                    };
                    say(self.hwnd, Some((text, false)));
                } else if stops && self.incoming.as_ref().is_some_and(|i| i.id == st.id) {
                    // A cancel or error about X: this PC's incoming X first, else its outgoing X.
                    if let Some(i) = self.incoming.take() {
                        say(self.hwnd, Some((format!("{host} stopped sending {}; nothing was kept.", i.name), false)));
                    }
                } else if let Some(o) = self.outgoing.as_ref().filter(|o| !o.task.is_finished()) {
                    let _ = o.statuses.send(st);
                }
            }
            _ => {}
        }
    }

    fn saved(&self, sess: &session::Session, id: u32, path: &std::path::Path) {
        let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        tracing::info!("File from {}: saved as {shown}.", self.host);
        Self::status(sess, FileStatus::new(id, FileState::Done));
        say(self.hwnd, Some((format!("Saved {shown} in Downloads\\Bridge."), false)));
    }

    fn failed(&self, sess: &session::Session, id: u32, name: &str, why: &str) {
        tracing::info!("File from {}: {name} stopped ({why}); nothing kept.", self.host);
        Self::status(sess, FileStatus::new(id, FileState::Error).with_message(why));
        say(self.hwnd, Some((format!("{name} could not be received: {why}."), false)));
    }

    /// The session ended: a half-received file's `.part` goes, a send stops.
    pub fn end(&mut self) {
        let mut lost = None;
        if let Some(i) = self.incoming.take() {
            lost = Some(i.name.clone());
        }
        if let Some(o) = self.outgoing.take().filter(|o| !o.task.is_finished()) {
            o.task.abort();
            lost = Some(o.current.lock().unwrap().name.clone());
        }
        if let Some(name) = lost.filter(|n| !n.is_empty()) {
            say(self.hwnd, Some((format!("The connection ended: {name} was not finished."), false)));
        }
    }
}
