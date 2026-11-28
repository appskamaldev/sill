//! The capture helper: `sill-host.exe --capture-helper`, a child process the host starts for a
//! stream and ends a few seconds after the last viewer (`desktop`). It runs one `pipeline`
//! (capture, conversion, encoder) and hands the host what it made. The host itself never loads
//! D3D11, the video processor, Media Foundation or oneVPL: its memory goes back to idle (12 MB
//! private) once the helper exits, where the pipeline in the host kept about 70 MB after a session.
//!
//! The pipes are the helper's own stdin, stdout and stderr, inherited from the host only: nothing
//! else can reach them. The host puts the helper in a job object that kills it when the host's
//! handle closes, so it never outlives the host.
//!
//! - stdin, host → helper: the config line (`pipeline::Config`), then one byte a request:
//!   `K` the next picture is a keyframe. End of input: the helper stops and exits.
//! - stdout, helper → host: records `tag u8 · length u32 LE · payload`:
//!   `B` built (a line of text: the pipeline's sizes and encoder), `C` a frame captured (1 byte:
//!   superseded), `V` a conversion's µs (u64), `A` an access unit (encode µs u64, age µs u64,
//!   Annex-B), `R` the source resized, `E` a failure (text; the helper exits after it).
//! - stderr: the helper's log lines, which the host logs as its own.

use crate::pipeline::{Built, Config, Ev, Pipeline};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tracing::{info, warn};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

/// The flag that makes `sill-host.exe` the helper.
pub const FLAG: &str = "--capture-helper";
/// The biggest record the host takes (an access unit is far smaller).
const MAX_RECORD: usize = 32 << 20;

fn record(out: &mut impl Write, tag: u8, payload: &[u8]) -> std::io::Result<()> {
    out.write_all(&[tag])?;
    out.write_all(&(payload.len() as u32).to_le_bytes())?;
    out.write_all(payload)
}

fn built_line(b: &Built) -> String {
    format!(
        "{}x{} {}x{} {} {} {:.2} {} {}|{}|{}",
        b.source_size.0,
        b.source_size.1,
        b.size.0,
        b.size.1,
        b.bitrate,
        b.refresh_hz,
        b.dpi_scale,
        u8::from(b.bgra),
        b.monitor,
        b.encoder,
        b.adapter
    )
}

fn parse_built(s: &str) -> Option<Built> {
    let mut bar = s.splitn(3, '|');
    let head = bar.next()?;
    let encoder = bar.next()?.to_string();
    let adapter = bar.next()?.to_string();
    let f: Vec<&str> = head.split(' ').collect();
    let pair = |v: &str| -> Option<(u32, u32)> {
        let (a, b) = v.split_once('x')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    Some(Built {
        source_size: pair(f.first()?)?,
        size: pair(f.get(1)?)?,
        bitrate: f.get(2)?.parse().ok()?,
        refresh_hz: f.get(3)?.parse().ok()?,
        dpi_scale: f.get(4)?.parse().ok()?,
        bgra: *f.get(5)? == "1",
        monitor: f.get(6..)?.join(" "),
        encoder,
        adapter,
    })
}

/// The helper's whole life (`sill-host.exe --capture-helper`). Returns the exit code.
pub fn run() -> i32 {
    sill_capture::set_dpi_awareness();
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_level(false)
        .try_init();
    let stdin = std::io::stdin();
    let mut line = String::new();
    if stdin.lock().read_line(&mut line).is_err() {
        return 2;
    }
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let Some(config) = Config::parse(line.trim()) else {
        let _ = record(&mut out, b'E', b"a config the helper does not take");
        let _ = out.flush();
        return 2;
    };
    let mut p = match Pipeline::new(&config) {
        Ok(p) => p,
        Err(e) => {
            let _ = record(&mut out, b'E', e.as_bytes());
            let _ = out.flush();
            return 3;
        }
    };
    if record(&mut out, b'B', built_line(&p.built()).as_bytes()).and_then(|_| out.flush()).is_err() {
        return 4;
    }
    // Requests from the host; end of input (the host closed the pipe, or is gone) stops it.
    let stop = Arc::new(AtomicBool::new(false));
    let keyframe = Arc::new(AtomicBool::new(false));
    {
        let (stop, keyframe) = (stop.clone(), keyframe.clone());
        let _ = std::thread::Builder::new().name("sill-helper-in".into()).spawn(move || {
            let mut b = [0u8; 1];
            let mut input = std::io::stdin();
            loop {
                match input.read(&mut b) {
                    Ok(1) if b[0] == b'K' => keyframe.store(true, Ordering::Relaxed),
                    Ok(1) => {}
                    _ => break,
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
    let mut failed: Option<std::io::Error> = None;
    while !stop.load(Ordering::Relaxed) {
        if keyframe.swap(false, Ordering::Relaxed) {
            p.want_keyframe();
        }
        let r = p.step(&mut |ev| {
            if failed.is_some() {
                return;
            }
            let w = match ev {
                Ev::Captured { superseded } => record(&mut out, b'C', &[u8::from(superseded)]),
                Ev::Converted { us } => record(&mut out, b'V', &us.to_le_bytes()),
                Ev::Resized => record(&mut out, b'R', &[]),
                Ev::Au { annexb, encode_us, age_us } => {
                    let mut head = [0u8; 16];
                    head[..8].copy_from_slice(&encode_us.to_le_bytes());
                    head[8..].copy_from_slice(&age_us.to_le_bytes());
                    out.write_all(b"A")
                        .and_then(|_| out.write_all(&((16 + annexb.len()) as u32).to_le_bytes()))
                        .and_then(|_| out.write_all(&head))
                        .and_then(|_| out.write_all(&annexb))
                        .and_then(|_| out.flush())
                }
            };
            if let Err(e) = w {
                failed = Some(e);
            }
        });
        if failed.is_some() {
            return 0; // the host is gone
        }
        if let Err(e) = r {
            let _ = record(&mut out, b'E', e.as_bytes());
            let _ = out.flush();
            return 5;
        }
        if out.flush().is_err() {
            return 0;
        }
    }
    0
}

/// What the helper said, as the host reads it.
pub enum Msg {
    Captured {
        superseded: bool,
    },
    Converted {
        us: u64,
    },
    Au {
        annexb: Vec<u8>,
        encode_us: u64,
        age_us: u64,
    },
    Resized,
    Failed(String),
    /// Its stdout closed: it exited.
    Gone,
}

/// The host's side of one helper: started with a config, read on a thread of its own.
pub struct Remote {
    child: Child,
    stdin: Option<ChildStdin>,
    job: HANDLE,
    pub events: mpsc::Receiver<Msg>,
    pub built: Built,
}

impl Remote {
    /// Starts the helper and waits (up to 10 s) for its pipeline to run.
    pub fn start(config: &Config) -> Result<Remote, String> {
        let exe = std::env::current_exe().map_err(|e| format!("no host executable path ({e})"))?;
        let mut child = Command::new(exe)
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("the capture helper did not start ({e})"))?;
        let job = unsafe { contain(child.id()) };
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no helper stdout")?;
        let stderr = child.stderr.take().ok_or("no helper stderr")?;
        // Its log lines become the host's.
        let _ = std::thread::Builder::new().name("sill-helper-log".into()).spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let line = line.trim();
                if !line.is_empty() {
                    info!("Capture helper: {line}");
                }
            }
        });
        if let Some(i) = stdin.as_mut() {
            let mut l = config.line();
            l.push('\n');
            i.write_all(l.as_bytes()).and_then(|_| i.flush()).map_err(|e| format!("the capture helper: {e}"))?;
        }
        let (tx, events) = mpsc::channel();
        let (btx, brx) = mpsc::channel::<Result<Built, String>>();
        let _ = std::thread::Builder::new().name("sill-helper-out".into()).spawn(move || {
            let mut r = BufReader::with_capacity(1 << 20, stdout);
            let mut first = Some(btx);
            loop {
                let mut head = [0u8; 5];
                if r.read_exact(&mut head).is_err() {
                    break;
                }
                let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
                if len > MAX_RECORD {
                    let _ = tx.send(Msg::Failed(format!("a record of {len} bytes")));
                    break;
                }
                let mut body = vec![0u8; len];
                if r.read_exact(&mut body).is_err() {
                    break;
                }
                let text = || String::from_utf8_lossy(&body).into_owned();
                let msg = match head[0] {
                    b'B' => {
                        if let Some(b) = first.take() {
                            let _ = b.send(parse_built(&text()).ok_or_else(|| "an unreadable build line".to_string()));
                        }
                        continue;
                    }
                    b'E' => {
                        if let Some(b) = first.take() {
                            let _ = b.send(Err(text()));
                            continue;
                        }
                        Msg::Failed(text())
                    }
                    b'C' => Msg::Captured { superseded: body.first() == Some(&1) },
                    b'V' if len == 8 => {
                        Msg::Converted { us: u64::from_le_bytes(body[..8].try_into().unwrap_or([0; 8])) }
                    }
                    b'R' => Msg::Resized,
                    b'A' if len >= 16 => {
                        let encode_us = u64::from_le_bytes(body[..8].try_into().unwrap_or([0; 8]));
                        let age_us = u64::from_le_bytes(body[8..16].try_into().unwrap_or([0; 8]));
                        body.drain(..16);
                        Msg::Au { annexb: body, encode_us, age_us }
                    }
                    _ => continue,
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
            if let Some(b) = first.take() {
                let _ = b.send(Err("the capture helper exited before its pipeline ran".into()));
            }
            let _ = tx.send(Msg::Gone);
        });
        let mut remote = Remote { child, stdin, job, events, built: Built::empty() };
        match brx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(b)) => {
                remote.built = b;
                Ok(remote)
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the capture helper did not answer within 10 s".into()),
        }
    }

    /// The next picture is a keyframe.
    pub fn request_keyframe(&mut self) {
        if let Some(i) = self.stdin.as_mut() {
            let _ = i.write_all(b"K").and_then(|_| i.flush());
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        // End of input: the helper stops and exits; killed if it has not within a second.
        self.stdin.take();
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            warn!("The capture helper did not stop; ended.");
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if !self.job.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.job);
            }
        }
    }
}

impl Built {
    fn empty() -> Built {
        Built {
            source_size: (0, 0),
            size: (0, 0),
            encoder: String::new(),
            adapter: String::new(),
            bitrate: 0,
            bgra: false,
            monitor: String::new(),
            refresh_hz: 0,
            dpi_scale: 1.0,
        }
    }
}

/// A job object that kills the process `pid` when its last handle closes (this host's, at exit
/// or crash). An invalid handle when Windows refuses (the helper then ends only by its pipe).
unsafe fn contain(pid: u32) -> HANDLE {
    let Ok(job) = CreateJobObjectW(None, None) else { return HANDLE::default() };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        &info as *const _ as *const _,
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
    )
    .is_ok();
    let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid);
    let assigned = match proc {
        Ok(p) => {
            let a = AssignProcessToJobObject(job, p).is_ok();
            let _ = CloseHandle(p);
            a
        }
        Err(_) => false,
    };
    if !(ok && assigned) {
        warn!("The capture helper is not in a job object; it ends with its pipe only.");
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_line_round_trips() {
        let b = Built {
            source_size: (1920, 1200),
            size: (1920, 1200),
            encoder: "Intel oneVPL HEVC (oneVPL 2.16, impl 0x302, 1 in flight)".into(),
            adapter: "Intel(R) Arc(TM) Graphics".into(),
            bitrate: 15_000_000,
            bgra: false,
            monitor: r"\\.\DISPLAY1".into(),
            refresh_hz: 60,
            dpi_scale: 1.5,
        };
        let p = parse_built(&built_line(&b)).unwrap();
        assert_eq!((p.source_size, p.size, p.bitrate, p.refresh_hz), (b.source_size, b.size, b.bitrate, b.refresh_hz));
        assert_eq!((p.encoder, p.adapter, p.monitor, p.dpi_scale), (b.encoder, b.adapter, b.monitor, b.dpi_scale));
        assert!(parse_built("nonsense").is_none());
    }
}
