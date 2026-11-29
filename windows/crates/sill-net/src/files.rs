//! FORK EXTENSION, not upstream: file transfer (kinds 200–203, PROTOCOL.md §13), the host's side.
//!
//! Receiving: a device's file is written to `Downloads\Bridge\<name>` through a `.part` file, renamed
//! when the last byte is in and deleted on cancel, error or disconnect; a name already there gets
//! " (2)", " (3)"… and is never overwritten; the file carries the mark of the web (zone 3,
//! Internet), so Windows treats it as downloaded. It is never opened. Only its name and size are
//! logged.
//!
//! Sending: a device's kind 203 shows the file dialog on the PC (`FilePicker`, the host binary's);
//! each file picked goes out as an offer, then chunks, at most `WINDOW` bytes ahead of what the
//! device confirmed and one chunk at a time in the session's send queue, so frames never wait
//! behind more than one chunk.

use sill_wire::files::{
    encode_chunk, FileOffer, FileState, FileStatus, FILE_CHUNK, FILE_OFFER, FILE_STATUS, MAX_FILE_SIZE, PROGRESS_EVERY,
    WINDOW,
};
use sill_wire::{encode, Kind, Message};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::info;

/// The longest name kept, in UTF-8 bytes (the spec's).
pub const NAME_LIMIT: usize = 255;
/// The chunk size this host sends (the spec allows up to 256 KiB; smaller keeps a frame's wait
/// behind a chunk short on a slow link).
pub const SEND_CHUNK: usize = 64 * 1024;
/// A device that says nothing about a file for this long has it cancelled.
pub const QUIET: Duration = Duration::from_secs(30);

/// The PC's file dialog (the host binary's).
pub trait FilePicker: Send + Sync {
    /// Shows the dialog, multi-select, in front on the monitor that streams (`display`, a device
    /// name such as `\\.\DISPLAY1`, when known), and blocks until it closes: the files picked, none
    /// when cancelled.
    fn pick(&self, display: Option<String>) -> Vec<PathBuf>;
}

/// The spec's name cleaning, the same on every side (PROTOCOL.md §13): the text after the last
/// `/` or `\`; SafeText's label (limit 4096); each of `: * ? " < > |` becomes `_`; leading and
/// trailing dots and spaces trimmed; "file" when empty; at most 255 UTF-8 bytes by whole
/// characters, an extension of at most 16 bytes kept.
pub fn wire_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let label = sill_pairing::safe_text::label(base, 4096);
    let swapped: String = label.chars().map(|c| if ":*?\"<>|".contains(c) { '_' } else { c }).collect();
    let mut name = swapped.trim_matches(|c| c == '.' || c == ' ').to_string();
    if name.is_empty() {
        name = "file".into();
    }
    if name.len() > NAME_LIMIT {
        let (mut stem, ext) = match split_ext(&name) {
            (stem, ext) if ext.len() <= 16 => (stem.to_string(), ext.to_string()),
            _ => (name.clone(), String::new()),
        };
        while stem.len() + ext.len() > NAME_LIMIT {
            stem.pop();
        }
        name = stem + &ext;
    }
    name
}

/// `wire_name`, then this side's own rule: a reserved Windows device name (CON, NUL, COM1…, with
/// or without an extension) gets a leading `_`, so it is a file and not a device.
pub fn clean_name(raw: &str) -> String {
    let mut name = wire_name(raw);
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.chars().nth(3).is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    if reserved {
        name.insert(0, '_');
        while name.len() > NAME_LIMIT {
            name.pop();
        }
    }
    name
}

/// `("report", ".pdf")`; a name without a dot (or only a leading one) has no extension.
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// The `n`th name for `name`: itself, then "report (2).pdf", "report (3).pdf"…
fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    let tag = format!(" ({n})");
    let mut stem = stem.to_string();
    while !stem.is_empty() && stem.len() + tag.len() + ext.len() > NAME_LIMIT {
        stem.pop();
    }
    format!("{stem}{tag}{ext}")
}

/// Windows' mark of the web: zone 3 (Internet), as a browser marks a download.
#[cfg(windows)]
fn mark_of_the_web(path: &Path) {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = fs::write(PathBuf::from(ads), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(windows))]
fn mark_of_the_web(_: &Path) {}

/// What a chunk did.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Written; nothing to say yet.
    Written,
    /// Written; `received` bytes are in (kind 202 progress).
    Progress(u64),
    /// The last byte is in and the file has its name: this one.
    Done(PathBuf),
}

/// A file a device is sending, from its accepted offer until it is done or gone.
pub struct Incoming {
    pub id: u32,
    /// The cleaned name.
    pub name: String,
    pub size: u64,
    pub received: u64,
    dir: PathBuf,
    part: PathBuf,
    file: Option<File>,
    last_progress: u64,
    finished: bool,
}

impl Incoming {
    /// Checks the offer and opens `<dir>\.sill-<random>.part`; the refusal in words otherwise.
    pub fn start(dir: &Path, offer: &FileOffer) -> Result<Incoming, String> {
        if offer.size > MAX_FILE_SIZE {
            return Err("too large: the limit is 2 GB".into());
        }
        let name = clean_name(&offer.name);
        fs::create_dir_all(dir).map_err(|e| format!("the Downloads folder cannot be written ({e})"))?;
        let (file, part) = (0..8)
            .find_map(|_| {
                let mut b = [0u8; 4];
                sill_store::random(&mut b);
                let part = dir.join(format!(".sill-{:08x}.part", u32::from_be_bytes(b)));
                OpenOptions::new().write(true).create_new(true).open(&part).ok().map(|f| (f, part))
            })
            .ok_or("the Downloads folder cannot be written")?;
        mark_of_the_web(&part);
        Ok(Incoming {
            id: offer.id,
            name,
            size: offer.size,
            received: 0,
            dir: dir.to_path_buf(),
            part,
            file: Some(file),
            last_progress: 0,
            finished: false,
        })
    }

    /// One chunk at `offset`. In order only: a gap, an overlap or bytes past the offered size are
    /// an error (the transfer then ends; dropping it deletes the `.part`).
    pub fn chunk(&mut self, offset: u64, data: &[u8]) -> Result<Step, String> {
        if offset != self.received {
            return Err(format!("expected offset {}, got {offset}", self.received));
        }
        if self.received + data.len() as u64 > self.size {
            return Err("more bytes than offered".into());
        }
        let Some(f) = self.file.as_mut() else { return Err("already done".into()) };
        f.write_all(data).map_err(|e| format!("cannot write the file ({e})"))?;
        self.received += data.len() as u64;
        if self.received == self.size {
            return self.finish().map(Step::Done);
        }
        if self.received - self.last_progress >= PROGRESS_EVERY {
            self.last_progress = self.received;
            return Ok(Step::Progress(self.received));
        }
        Ok(Step::Written)
    }

    /// All bytes in: the `.part` becomes the first free name ("x", "x (2)"…), never replacing a
    /// file. A hard link does that atomically where the volume has them; elsewhere, a name that
    /// does not exist is renamed to.
    pub fn finish(&mut self) -> Result<PathBuf, String> {
        // Closed, not flushed to disk: a flush of a large file stalls this session's task (a 400 MB
        // one held a frame 370 ms); Windows writes it out on its own.
        self.file = None;
        for n in 1..=999 {
            let to = self.dir.join(numbered(&self.name, n));
            match fs::hard_link(&self.part, &to) {
                Ok(()) => {
                    let _ = fs::remove_file(&self.part);
                    self.finished = true;
                    return Ok(to);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) if !to.exists() => {
                    fs::rename(&self.part, &to).map_err(|e| format!("cannot name the file ({e})"))?;
                    self.finished = true;
                    return Ok(to);
                }
                Err(_) => continue,
            }
        }
        Err("no free name in the Downloads folder".into())
    }
}

impl Drop for Incoming {
    /// Not done: the `.part` goes.
    fn drop(&mut self) {
        if !self.finished {
            self.file = None;
            let _ = fs::remove_file(&self.part);
        }
    }
}

pub fn offer_message(o: &FileOffer) -> Vec<u8> {
    Message::new(Kind::Unknown(FILE_OFFER), crate::wall_clock(), false, encode(o)).serialized()
}

pub fn status_message(s: &FileStatus) -> Vec<u8> {
    Message::new(Kind::Unknown(FILE_STATUS), crate::wall_clock(), false, encode(s)).serialized()
}

pub fn chunk_message(id: u32, offset: u64, data: &[u8]) -> Vec<u8> {
    Message::new(Kind::Unknown(FILE_CHUNK), crate::wall_clock(), false, encode_chunk(id, offset, data)).serialized()
}

/// Where an outgoing transfer's messages go: control messages at once, chunks one at a time.
pub trait FileOut: Send + Sync {
    fn control(&self, bytes: Vec<u8>);
    /// Queues a chunk once the previous one is written (false: the session is gone).
    fn chunk(&self, bytes: Vec<u8>) -> impl std::future::Future<Output = bool> + Send;
    /// A file was offered (`id`, its cleaned name and size).
    fn started(&self, _id: u32, _name: &str, _size: u64) {}
    /// The receiver confirmed this many bytes of it.
    fn progress(&self, _confirmed: u64) {}
    /// It ended: its size when the receiver said done, else why not, in words.
    fn finished(&self, _name: &str, _result: Result<u64, String>) {}
}

/// The first id this host gives its files: the top half of the range, so a device counting
/// from 1 never uses the same id for a file of its own at the same time.
pub const FIRST_HOST_ID: u32 = 0x8000_0001;

/// Sends `paths` one after another (one transfer each way at a time). `statuses` are the other
/// side's kind 202s; `ids` gives each file its id (a host's start at `FIRST_HOST_ID`, a device's
/// at 1).
pub async fn send_all<O: FileOut>(
    paths: Vec<PathBuf>,
    out: &O,
    statuses: &mut mpsc::UnboundedReceiver<FileStatus>,
    ids: &AtomicU32,
    who: &str,
) {
    for path in paths {
        let id = ids.fetch_add(1, Ordering::Relaxed);
        match send_one(&path, id, out, statuses).await {
            Ok((name, size)) => {
                info!("File to {who}: {name} ({size} bytes) sent.");
                out.finished(&name, Ok(size));
            }
            Err(Ended::Session) => {
                out.finished("", Err("the connection ended".into()));
                return;
            }
            Err(Ended::Refused(name, why)) => {
                info!("File to {who}: {name} not sent ({why}).");
                out.finished(&name, Err(why));
            }
        }
    }
}

enum Ended {
    Session,
    Refused(String, String),
}

async fn send_one<O: FileOut>(
    path: &Path,
    id: u32,
    out: &O,
    statuses: &mut mpsc::UnboundedReceiver<FileStatus>,
) -> Result<(String, u64), Ended> {
    let name = clean_name(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let refuse = |why: &str| Ended::Refused(name.clone(), why.to_string());
    let opened = File::open(path).and_then(|f| f.metadata().map(|m| (f, m)));
    let (mut file, meta) = match opened {
        Ok((f, m)) if m.is_file() => (f, m),
        Ok(_) => return Err(refuse("not a file")),
        Err(e) => return Err(refuse(&format!("cannot be read: {e}"))),
    };
    let size = meta.len();
    if size > MAX_FILE_SIZE {
        out.control(status_message(
            &FileStatus::new(id, FileState::Error).with_message("too large: the limit is 2 GB"),
        ));
        return Err(refuse("over 2 GB"));
    }
    out.control(offer_message(&FileOffer { id, name: name.clone(), size, kind: None }));
    out.started(id, &name, size);
    // The answer: accept, or the reason it is not wanted.
    loop {
        let s = wait(statuses, id).await.map_err(|e| e.or(refuse("no answer"), out, id))?;
        match s.state() {
            FileState::Accept => break,
            FileState::Progress | FileState::Done => continue,
            FileState::Cancel => return Err(refuse("cancelled by the receiver")),
            FileState::Error => return Err(refuse(&safe_message(&s))),
        }
    }
    let mut sent = 0u64;
    let mut acked = 0u64;
    let mut buf = vec![0u8; SEND_CHUNK];
    while sent < size {
        // Whatever the device said since; then wait while too far ahead.
        loop {
            let s = match statuses.try_recv() {
                Ok(s) if s.id == id => s,
                Ok(_) => continue,
                Err(mpsc::error::TryRecvError::Empty) if sent - acked <= WINDOW => break,
                Err(mpsc::error::TryRecvError::Empty) => {
                    wait(statuses, id).await.map_err(|e| e.or(refuse("the device stopped answering"), out, id))?
                }
                Err(mpsc::error::TryRecvError::Disconnected) => return Err(Ended::Session),
            };
            match s.state() {
                FileState::Progress | FileState::Accept => {
                    acked = acked.max(s.received.unwrap_or(0).min(sent));
                    out.progress(acked);
                }
                FileState::Done => {}
                FileState::Cancel => return Err(refuse("cancelled by the receiver")),
                FileState::Error => return Err(refuse(&safe_message(&s))),
            }
        }
        let want = (size - sent).min(SEND_CHUNK as u64) as usize;
        if let Err(e) = file.read_exact(&mut buf[..want]) {
            out.control(status_message(
                &FileStatus::new(id, FileState::Error).with_message("the file could not be read"),
            ));
            return Err(refuse(&format!("read failed: {e}")));
        }
        if !out.chunk(chunk_message(id, sent, &buf[..want])).await {
            return Err(Ended::Session);
        }
        sent += want as u64;
    }
    // The device's done.
    loop {
        let s = wait(statuses, id).await.map_err(|e| e.or(refuse("no done from the device"), out, id))?;
        match s.state() {
            FileState::Done => return Ok((name, size)),
            FileState::Accept | FileState::Progress => continue,
            FileState::Cancel => return Err(refuse("cancelled by the receiver")),
            FileState::Error => return Err(refuse(&safe_message(&s))),
        }
    }
}

enum Waited {
    Quiet,
    Session,
}

impl Waited {
    /// A quiet device gets the transfer cancelled.
    fn or<O: FileOut>(self, quiet: Ended, out: &O, id: u32) -> Ended {
        match self {
            Waited::Session => Ended::Session,
            Waited::Quiet => {
                out.control(status_message(&FileStatus::new(id, FileState::Cancel)));
                quiet
            }
        }
    }
}

/// The device's next kind 202 about `id`, within `QUIET`.
async fn wait(statuses: &mut mpsc::UnboundedReceiver<FileStatus>, id: u32) -> Result<FileStatus, Waited> {
    loop {
        match tokio::time::timeout(QUIET, statuses.recv()).await {
            Err(_) => return Err(Waited::Quiet),
            Ok(None) => return Err(Waited::Session),
            Ok(Some(s)) if s.id == id => return Ok(s),
            Ok(Some(_)) => {}
        }
    }
}

/// A device's message, safe for one log line.
pub fn safe_message(s: &FileStatus) -> String {
    let m = sill_pairing::safe_text::label64(s.message.as_deref().unwrap_or(""));
    if m.is_empty() {
        "an error on the other side".into()
    } else {
        format!("the other side said: {m}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_cleaned() {
        assert_eq!(clean_name("../../Windows/System32/evil.dll"), "evil.dll");
        assert_eq!(clean_name("C:\\Users\\x\\a.txt"), "a.txt");
        assert_eq!(clean_name("a.txt:Zone.Identifier"), "a.txt_Zone.Identifier");
        assert_eq!(clean_name("CON"), "_CON");
        assert_eq!(clean_name("nul.txt"), "_nul.txt");
        assert_eq!(clean_name("com1.log"), "_com1.log");
        assert_eq!(clean_name("COM10"), "COM10");
        assert_eq!(wire_name("CON"), "CON");
        assert_eq!(clean_name(".."), "file");
        assert_eq!(clean_name(""), "file");
        assert_eq!(clean_name("dir/"), "file");
        assert_eq!(clean_name("  report. . "), "report");
        assert_eq!(clean_name("a\u{0}b\nc\u{202e}d.txt"), "ab cd.txt");
        assert_eq!(clean_name("what?*<>|\".txt"), "what______.txt");
        let long = format!("{}.pdf", "é".repeat(300));
        let c = clean_name(&long);
        assert!(c.len() >= NAME_LIMIT - 1 && c.len() <= NAME_LIMIT && c.ends_with(".pdf"), "{c}");
        assert_eq!(clean_name(&format!("a.{}", "x".repeat(300))).len(), NAME_LIMIT);
    }

    #[test]
    fn numbered_names() {
        assert_eq!(numbered("report.pdf", 1), "report.pdf");
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered("Makefile", 3), "Makefile (3)");
        assert_eq!(numbered(".bashrc", 2), ".bashrc (2)");
        assert_eq!(numbered(&"a".repeat(255), 2).len(), NAME_LIMIT);
    }

    fn dir() -> PathBuf {
        let mut b = [0u8; 8];
        sill_store::random(&mut b);
        std::env::temp_dir().join(format!("sill-files-test-{:016x}", u64::from_be_bytes(b)))
    }

    fn offer(name: &str, size: u64) -> FileOffer {
        FileOffer { id: 1, name: name.into(), size, kind: None }
    }

    fn parts(d: &Path) -> usize {
        fs::read_dir(d).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "part")).count()
    }

    #[test]
    fn receives_in_order_and_never_overwrites() {
        let d = dir();
        let data = vec![7u8; (PROGRESS_EVERY + 10) as usize];
        for round in 1..=2 {
            let mut i = Incoming::start(&d, &offer("a.bin", data.len() as u64)).unwrap();
            assert_eq!(i.chunk(0, &data[..PROGRESS_EVERY as usize]).unwrap(), Step::Progress(PROGRESS_EVERY));
            match i.chunk(PROGRESS_EVERY, &data[PROGRESS_EVERY as usize..]).unwrap() {
                Step::Done(p) => {
                    assert_eq!(p.file_name().unwrap(), if round == 1 { "a.bin" } else { "a (2).bin" });
                    assert_eq!(fs::read(&p).unwrap(), data);
                }
                s => panic!("{s:?}"),
            }
        }
        assert_eq!(parts(&d), 0);
        #[cfg(windows)]
        assert!(fs::read_to_string(d.join("a.bin:Zone.Identifier")).unwrap().contains("ZoneId=3"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn gaps_overlaps_oversize_and_drops_leave_no_part() {
        let d = dir();
        let mut i = Incoming::start(&d, &offer("b.bin", 10)).unwrap();
        assert_eq!(parts(&d), 1);
        i.chunk(0, b"abc").unwrap();
        assert!(i.chunk(5, b"x").is_err(), "gap");
        assert!(i.chunk(2, b"x").is_err(), "overlap");
        assert!(i.chunk(3, &[0; 8]).is_err(), "past the size");
        drop(i);
        assert_eq!(parts(&d), 0);
        assert!(Incoming::start(&d, &offer("c", MAX_FILE_SIZE + 1)).is_err());
        let mut z = Incoming::start(&d, &offer("empty.txt", 0)).unwrap();
        assert_eq!(z.finish().unwrap().file_name().unwrap(), "empty.txt");
        drop(z);
        assert!(d.join("empty.txt").exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
