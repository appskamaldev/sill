//! A `sill/1` session (upstream `StreamServer` + `StreamCoordinator`, Phase 1 subset): the device
//! gate, the catalog (window list then host settings), pings, ticks, stats, source and viewport,
//! keyframe requests, and the synthetic picture. Input is logged at debug level only.

use crate::conn::{drain, message};
use crate::host::{Host, SessionGuard};
use crate::video::{ClientVideo, Out};
use sill_pairing::spki;
use sill_policy::{device_gate, door::Door, viewport};
use sill_wire::files::{FileOffer, FileState, FileStatus, FILE_OFFER, FILE_PICK};
use sill_wire::{
    decode, encode, ClientStats, FrameReader, Goodbye, Hello, HostSettingsChange, HostSettingsState, InputEvent, Kind,
    LaunchApp, Limits, Message, StreamSource, Viewport, WindowList, PROTOCOL_CURRENT,
};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, WriteHalf};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Ticks go out this often while the picture streams, to a client sent nothing in that time.
pub const TICK: Duration = Duration::from_millis(30);
/// Kind 44 honoured at most this often per session.
pub const KEYFRAME_REQUEST_SPACING: Duration = Duration::from_secs(1);

/// The host settings this host reports (kind 16, PROTOCOL.md §10), answering `token` if given.
/// Kind 16 for this session; `audio`: it plays a codec this host makes.
pub fn host_settings(host: &Host, answering: Option<i64>, audio: bool) -> HostSettingsState {
    let mut s = crate::settings::state(&host.hub.video(), answering, audio);
    if audio && host.hub.video().send_audio {
        s.audio_note = host.audio.note();
    }
    s
}

pub fn window_list(host: &Host) -> WindowList {
    let windows = host.windows.get().map(|w| (*w.list()).clone()).unwrap_or_default();
    let mut l = WindowList::new(host.config.name.clone(), windows, host.hub.source());
    l.launch_id = Some(host.launch_id.clone());
    l.host_version = Some(env!("CARGO_PKG_VERSION").to_string());
    l.protocol = Some(PROTOCOL_CURRENT);
    // Fork extension: the client can show Windows keys (PROTOCOL.md §12).
    l.host_platform = Some("windows".into());
    l.key_repeat = host.input.get().and_then(|i| i.key_repeat());
    l.clipboard = host.clipboard.advertised();
    l.gestures = host.input.get().and_then(|i| i.gestures());
    // Fork extension: files (kinds 200–203), 0 while "Allow file transfer" is off.
    l.files = Some(i64::from(*host.files_allowed.borrow()));
    // Locked (upstream LockPolicy): the list has no windows and no clipboard, and says so, so a
    // device explains the still picture ("… is locked. Unlock it to see its windows.").
    if host.apps.get().is_some_and(|a| a.locked()) {
        l.locked = Some(true);
    }
    // The Desktop's stops, with two or more; none while locked (LockPolicy).
    if let Some(d) = host.displays.get().filter(|d| !d.locked()) {
        let stops = d.stops();
        if stops.len() > 1 {
            let shown = host.hub.desktop_display(&stops, false);
            l.desktop_displays = Some(stops.len() as i64);
            l.desktop_display =
                crate::displays::number(shown.as_ref().map(|s| s.device.as_str()), &stops).map(|n| n as i64);
            l.desktop_display_names =
                Some(stops.iter().map(|s| sill_pairing::safe_text::label64(s.name.as_deref().unwrap_or(""))).collect());
        }
    }
    l
}

async fn writer<S: AsyncWrite>(
    mut w: WriteHalf<S>,
    mut rx: mpsc::UnboundedReceiver<Out>,
    in_flight: Arc<AtomicUsize>,
    audio_unsent: Arc<AtomicUsize>,
    stats: Arc<crate::stats::Stats>,
    file_gate: Arc<FileGate>,
) {
    while let Some(o) = rx.recv().await {
        let r = match o {
            Out::Control(b) => w.write_all(&b).await,
            Out::File(b) => {
                let r = w.write_all(&b).await;
                file_gate.pending.store(false, Ordering::SeqCst);
                file_gate.written.notify_one();
                r
            }
            Out::Audio(b) => {
                let r = w.write_all(&b).await;
                audio_unsent.fetch_sub(1, Ordering::SeqCst);
                r
            }
            Out::Frame { header, au, captured } => {
                let r = match w.write_all(&header).await {
                    Ok(()) => w.write_all(&au).await,
                    e => e,
                };
                if let (Ok(()), Some(c)) = (&r, captured) {
                    // The last byte is in the TLS stream (written to the socket, or about to be at the
                    // flush below, which follows at once when nothing else waits).
                    stats.note_sent_latency(c.elapsed());
                }
                in_flight.fetch_sub(1, Ordering::SeqCst);
                r
            }
        };
        if r.is_err() {
            break;
        }
        if rx.is_empty() && w.flush().await.is_err() {
            break;
        }
    }
    // Our end: close_notify, then FIN.
    let _ = w.shutdown().await;
}

struct Sender {
    tx: mpsc::UnboundedSender<Out>,
    last_sent: Arc<AtomicU64>,
    host: Arc<Host>,
    audio_unsent: Arc<AtomicUsize>,
}

impl Sender {
    fn send(&self, bytes: Vec<u8>) {
        self.last_sent.store(self.host.now_us(), Ordering::Relaxed);
        let _ = self.tx.send(Out::Control(bytes));
    }

    /// A kind 43, unless `cap` of them wait unwritten already (a stalled link's safety valve, as
    /// upstream's `audioCap`): false when it was skipped.
    fn send_audio(&self, bytes: Vec<u8>, cap: usize) -> bool {
        if self.audio_unsent.load(Ordering::SeqCst) >= cap {
            return false;
        }
        self.audio_unsent.fetch_add(1, Ordering::SeqCst);
        self.last_sent.store(self.host.now_us(), Ordering::Relaxed);
        if self.tx.send(Out::Audio(bytes)).is_err() {
            self.audio_unsent.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        true
    }
}

/// A file chunk this session sends waits unwritten (at most one does).
#[derive(Default)]
pub struct FileGate {
    pending: AtomicBool,
    written: tokio::sync::Notify,
}

/// Where a file this session sends goes (`crate::files::send_all`).
struct FileSender {
    tx: mpsc::UnboundedSender<Out>,
    gate: Arc<FileGate>,
    last_sent: Arc<AtomicU64>,
    host: Arc<Host>,
}

impl crate::files::FileOut for FileSender {
    fn control(&self, bytes: Vec<u8>) {
        self.last_sent.store(self.host.now_us(), Ordering::Relaxed);
        let _ = self.tx.send(Out::Control(bytes));
    }

    async fn chunk(&self, bytes: Vec<u8>) -> bool {
        while self.gate.pending.swap(true, Ordering::SeqCst) {
            self.gate.written.notified().await;
        }
        self.last_sent.store(self.host.now_us(), Ordering::Relaxed);
        self.tx.send(Out::File(bytes)).is_ok()
    }
}

/// What this session is sending (its task, and where the device's kind 202s go).
struct Outgoing {
    task: tokio::task::JoinHandle<()>,
    statuses: mpsc::UnboundedSender<FileStatus>,
}

/// Why a session ended.
enum End {
    Closed,
    Goodbye(Goodbye),
}

pub async fn run<S: AsyncRead + AsyncWrite + Send + 'static>(
    host: Arc<Host>,
    door: Door,
    stream: S,
    peer: SocketAddr,
    fp: [u8; 32],
    _guard: Option<SessionGuard>,
) {
    let (mut r, w) = tokio::io::split(stream);
    let (tx, rx) = mpsc::unbounded_channel();
    let in_flight = Arc::new(AtomicUsize::new(0));
    let audio_unsent = Arc::new(AtomicUsize::new(0));
    let file_gate = Arc::new(FileGate::default());
    let writer =
        tokio::spawn(writer(w, rx, in_flight.clone(), audio_unsent.clone(), host.stats.clone(), file_gate.clone()));
    let out = Sender { tx: tx.clone(), last_sent: Arc::new(AtomicU64::new(0)), host: host.clone(), audio_unsent };
    let file_sender =
        Arc::new(FileSender { tx: tx.clone(), gate: file_gate, last_sent: out.last_sent.clone(), host: host.clone() });
    let name =
        host.paired_name(&fp).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("key {}", spki::key_label(&fp)));
    let started = Instant::now();
    let mut reader = FrameReader::new(Limits::HostSession);
    let mut buf = vec![0u8; 64 * 1024];

    // The device gate. With the floor at "0" every device is admitted at once and nothing is read
    // ahead (upstream `StreamServer.gate`); above it, the first message must be a hello it admits.
    let mut early: Vec<Message> = Vec::new();
    if host.config.device_floor != sill_wire::SillVersion::ZERO {
        match first_message(&mut r, &mut reader, &mut buf).await {
            Some(m)
                if m.kind == Kind::Hello
                    && device_gate::admits(decode::<Hello>(&m.payload).as_ref(), &host.config.device_floor) =>
            {
                early.push(m);
            }
            m => {
                let hello = m.as_ref().filter(|m| m.kind == Kind::Hello).and_then(|m| decode::<Hello>(&m.payload));
                info!("{}", device_gate::refused_line(hello.as_ref(), &peer.to_string(), &host.config.device_floor));
                let g = device_gate::refusal(hello.as_ref(), &host.config.device_floor, &host.config.name);
                out.send(message(Kind::Goodbye, encode(&g)));
                drop(out);
                drop(tx);
                let _ = writer.await;
                drain(&mut r, host.config.close_wait).await;
                return;
            }
        }
    }

    if host.paused.load(Ordering::Relaxed) {
        info!("{name} at {peer} turned away: hosting is paused.");
        out.send(message(Kind::Goodbye, encode(&Goodbye { reconnect: Some(false), ..Goodbye::reason(Goodbye::QUIT) })));
        drop(out);
        drop(tx);
        let _ = writer.await;
        drain(&mut r, host.config.close_wait).await;
        return;
    }
    info!("Client connected: {name} at {peer} ({} door).", crate::tls::door_word(door));
    // Catalog first (kinds 2 then 16), as upstream's `sendCatalog`.
    out.send(message(Kind::WindowList, encode(&window_list(&host))));
    out.send(message(Kind::HostSettings, encode(&host_settings(&host, None, false))));
    let video = Arc::new(ClientVideo::new(tx.clone(), in_flight, out.last_sent.clone()));
    // The Apps drawer after the catalog, as upstream's `sendCatalog`: icons, then the list.
    let mut window_events = host.windows.get().map(|w| {
        w.resend_thumbnails();
        w.subscribe()
    });
    let mut active_rx = host.hub.active.subscribe();
    active_rx.borrow_and_update();
    let mut app_events = match host.apps.get() {
        Some(src) => {
            // Subscribe before the snapshot: the first scan may finish in between (it starts
            // with the first device), and a list sent twice does no harm.
            let rx = src.subscribe();
            if src.locked() {
                debug!("{name} at {peer}: no apps or icons (the computer is locked).");
            } else {
                let (list, icons) = src.snapshot();
                for (id, png) in &icons {
                    out.send(message(Kind::AppIcon, sill_wire::encode_icon(id, png)));
                }
                out.send(message(Kind::AppList, encode(&*list)));
                debug!("{name} at {peer}: {} apps, {} icons.", list.len(), icons.len());
            }
            Some(rx)
        }
        None => None,
    };
    // The pointer's shape (kind 14): the current one now, then each change.
    let mut cursor = host.cursor.subscribe();
    if let Some(shape) = cursor.borrow_and_update().clone() {
        out.send(message(Kind::CursorShape, shape.to_vec()));
    }
    // Where the PC's pointer is (kind 26), while this device is not the one moving it.
    let mut pointer = host.pointer_reading.subscribe();
    let mut last_pointer: Option<sill_wire::MacPointer> = None;
    // The PC's sound (kind 43), to a session whose hello lists Opus while Send Audio is on.
    let mut sound = host.audio.packets.subscribe();
    let mut audio_epoch_sent: Option<u16> = None;
    let audio_cap = if door == Door::Remote { 1500 } else { 100 };
    // The clipboard's copies (kind 32), sent only while this session subscribes.
    let mut copies = host.clipboard.copies.subscribe();
    let video_id = host.hub.join(video.clone());
    host.live.lock().unwrap().insert(
        video_id,
        crate::host::Live {
            name: name.clone(),
            key: sill_pairing::base64url::encode(&fp),
            peer: peer.to_string(),
            door: crate::tls::door_word(door),
            app: None,
            since: crate::wall_clock(),
        },
    );
    let mut kicked = host.kicked.subscribe();

    let mut shutdown = host.shutdown.subscribe();
    let mut removed = host.removed.subscribe();
    let mut settings = host.hub.settings.subscribe();
    settings.borrow_and_update();
    let mut files_allowed = host.files_allowed.subscribe();
    files_allowed.borrow_and_update();
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sweep = tokio::time::interval(Duration::from_millis(500));
    let mut last_heard = Instant::now();
    let mut last_keyframe_request: Option<Instant> = None;
    let mut fps: Option<i64> = None;
    let mut s = SessionState {
        host: &host,
        out: &out,
        video: &video,
        peer,
        fp,
        name: &name,
        fps: &mut fps,
        last_keyframe_request: &mut last_keyframe_request,
        picked: None,
        session_id: video_id,
        literal_keys: false,
        inputs_read: 0,
        audio_codec: None,
        clip_arrivals: Vec::new(),
        gesture_arrivals: Vec::new(),
        settings_arrivals: Vec::new(),
        settings_rx: &mut settings,
        files: false,
        incoming: None,
        outgoing: None,
        file_ids: Arc::new(AtomicU32::new(crate::files::FIRST_HOST_ID)),
        file_sender,
    };
    for m in early {
        s.handle(m);
    }

    let end = loop {
        tokio::select! {
            n = r.read(&mut buf) => {
                let n = match n { Ok(0) | Err(_) => break End::Closed, Ok(n) => n };
                last_heard = Instant::now();
                if let Err(e) = reader.push(&buf[..n]) {
                    warn!("{name} at {peer}: {e}; closed.");
                    break End::Closed;
                }
                loop {
                    match reader.next_message() {
                        Ok(Some(m)) => s.handle(m),
                        Ok(None) => break,
                        Err(e) => {
                            warn!("{name} at {peer}: {e}; closed.");
                            break;
                        }
                    }
                }
                if reader.next_message().is_err() {
                    break End::Closed;
                }
            }
            _ = ticks.tick() => {
                let since = host.now_us().saturating_sub(out.last_sent.load(Ordering::Relaxed));
                if video.wants.load(Ordering::Relaxed) && since >= TICK.as_micros() as u64 {
                    out.send(message(Kind::Tick, Vec::new()));
                    host.stats.ticks.fetch_add(1, Ordering::Relaxed);
                }
            }
            _ = sweep.tick() => {
                if door == Door::Remote && last_heard.elapsed() >= host.config.remote_silence {
                    info!("{name} at {peer}: silent for {} s; dropped.", host.config.remote_silence.as_secs());
                    break End::Closed;
                }
            }
            ev = async {
                match app_events.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                use crate::apps::AppEvent;
                match ev {
                    Ok(e) if !host.apps.get().is_some_and(|a| a.locked()) => match e {
                        AppEvent::List(list) => out.send(message(Kind::AppList, encode(&*list))),
                        AppEvent::Icon(id, png) => out.send(message(Kind::AppIcon, sill_wire::encode_icon(&id, &png))),
                    },
                    Ok(_) => {}
                    // Fell behind (a burst of icons): the next list still comes.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => app_events = None,
                }
            }
            ev = async {
                match window_events.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                use crate::windows::WindowEvent;
                match ev {
                    Ok(WindowEvent::List(_)) => out.send(message(Kind::WindowList, encode(&window_list(&host)))),
                    Ok(WindowEvent::Thumbnail(id, jpeg)) => {
                        out.send(message(Kind::Thumbnail, sill_wire::encode_thumbnail(id, &jpeg)));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        out.send(message(Kind::WindowList, encode(&window_list(&host))));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => window_events = None,
                }
            }
            changed = cursor.changed() => {
                if changed.is_ok() {
                    if let Some(shape) = cursor.borrow_and_update().clone() {
                        out.send(message(Kind::CursorShape, shape.to_vec()));
                    }
                }
            }
            changed = pointer.changed() => {
                if changed.is_ok() {
                    let reading = *pointer.borrow_and_update();
                    // The controller as it is now: this session's input since the sample hands it
                    // the pointer in this same task, so no report carries the new count with the
                    // old controller.
                    let controller = host.pointer.lock().unwrap().controller();
                    let report = reading.and_then(|r| r.report(video_id, controller, s.inputs_read));
                    if let Some(m) = report.as_ref().filter(|m| last_pointer.as_ref() != Some(*m)) {
                        out.send(message(Kind::MacPointer, encode(m)));
                    }
                    last_pointer = report;
                }
            }
            pkt = sound.recv() => {
                match pkt {
                    Ok(p) => {
                        let wants = s.audio_codec.is_some()
                            && host.hub.video().send_audio
                            && video.wants.load(Ordering::Relaxed);
                        if wants {
                            if audio_epoch_sent != Some(p.epoch) {
                                if let Some(f) = host.audio.format_for(p.epoch) {
                                    out.send(message(Kind::Audio, f.to_vec()));
                                    audio_epoch_sent = Some(p.epoch);
                                }
                            }
                            if audio_epoch_sent == Some(p.epoch) {
                                let m = Message::new(Kind::Audio, p.time, false, p.payload.to_vec()).serialized();
                                if !out.send_audio(m, audio_cap) {
                                    host.stats.audio_skipped.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        debug!("{name}: {n} sound packets skipped (this session fell behind).");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
            copy = copies.recv() => {
                match copy {
                    Ok((from, payload)) => {
                        let board_locked = host.clipboard.board.get().is_none_or(|b| b.locked());
                        if from != Some(video_id) && !board_locked && host.clipboard.subscribed(video_id) {
                            out.send(message(Kind::Clipboard, payload.to_vec()));
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        debug!("{name}: {n} clipboard copies skipped (the newest still comes).");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
            changed = active_rx.changed() => {
                // The source changed (this device's pick or another's): the list says it.
                if changed.is_ok() {
                    active_rx.borrow_and_update();
                    video.needs_keyframe.store(true, Ordering::Relaxed);
                    out.send(message(Kind::WindowList, encode(&window_list(&host))));
                }
            }
            changed = files_allowed.changed() => {
                // "Allow file transfer" turned on or off on the PC: the list says it, and a
                // transfer under way stops.
                if changed.is_ok() {
                    if !*files_allowed.borrow_and_update() {
                        s.stop_files("file transfer was turned off on the PC");
                    }
                    out.send(message(Kind::WindowList, encode(&window_list(&host))));
                }
            }
            changed = s.settings_rx.changed() => {
                // Another session changed the settings: every device hears the new state.
                if changed.is_ok() {
                    s.settings_rx.borrow_and_update();
                    out.send(message(Kind::HostSettings, encode(&host_settings(&host, None, s.audio_codec.is_some()))));
                }
            }
            gone = kicked.recv() => {
                if let Ok(gone) = gone {
                    if gone == fp {
                        info!("{name} at {peer}: disconnected from this PC.");
                        break End::Goodbye(Goodbye { reconnect: Some(false), ..Goodbye::reason(Goodbye::QUIT) });
                    }
                }
            }
            _ = shutdown.changed() => {
                break End::Goodbye(Goodbye { reconnect: Some(true), ..Goodbye::reason(Goodbye::QUIT) });
            }
            gone = removed.recv() => {
                if let Ok(gone) = gone {
                    if gone == fp {
                        info!("{name} at {peer}: no longer paired; goodbye removed.");
                        break End::Goodbye(Goodbye::reason(Goodbye::REMOVED));
                    }
                }
            }
        }
    };
    // A file half received: its .part goes. One being sent stops.
    s.end_files();
    // Its file sender holds a sender of the writer's queue: gone, so the writer can end.
    drop(s);
    host.hub.leave(video_id);
    host.pointer.lock().unwrap().left(video_id);
    host.clipboard.left(video_id);
    host.audio.leave(video_id);
    host.live.lock().unwrap().remove(&video_id);
    if let Some(sink) = host.input.get() {
        sink.left(video_id);
    }
    if let End::Goodbye(g) = &end {
        out.send(message(Kind::Goodbye, encode(g)));
    }
    drop(out);
    drop(video);
    drop(tx);
    let _ = writer.await;
    if matches!(end, End::Goodbye(_)) {
        drain(&mut r, host.config.close_wait).await;
    }
    info!("Client left: {name} at {peer} after {:.0} s.", started.elapsed().as_secs_f64());
}

async fn first_message<R: AsyncRead + Unpin>(r: &mut R, reader: &mut FrameReader, buf: &mut [u8]) -> Option<Message> {
    let read = async {
        loop {
            if let Ok(Some(m)) = reader.next_message() {
                return Some(m);
            }
            let n = r.read(buf).await.ok().filter(|n| *n > 0)?;
            reader.push(&buf[..n]).ok()?;
        }
    };
    tokio::time::timeout(Duration::from_secs_f64(device_gate::FIRST_MESSAGE_DEADLINE), read).await.ok().flatten()
}

struct SessionState<'a> {
    host: &'a Arc<Host>,
    out: &'a Sender,
    video: &'a Arc<ClientVideo>,
    peer: SocketAddr,
    fp: [u8; 32],
    name: &'a str,
    fps: &'a mut Option<i64>,
    last_keyframe_request: &'a mut Option<Instant>,
    /// This session's last pick: a device sends its own pick on the first window list and its
    /// switcher's, often in one read (Checkpoint 1: two lines 6 µs apart); a repeat is not logged.
    picked: Option<StreamSource>,
    /// The hub's id for this session, also its input state's.
    session_id: u64,
    /// Its hello said `pcKeys` ≥ 1: its keys are literal PC keys (fork extension).
    literal_keys: bool,
    /// The input messages (kind 8) read from it; every kind 26 it is sent carries the count.
    inputs_read: i64,
    /// The codec of the PC's sound it gets (its hello's first this host makes), if any.
    audio_codec: Option<&'static str>,
    /// When this session's last clipboard subscriptions and texts came (`clipboard::PER_SECOND`).
    clip_arrivals: Vec<f64>,
    /// When this session's last gestures came (at most 4 a second).
    gesture_arrivals: Vec<f64>,
    /// When this session's last settings changes came (at most `settings::PER_SECOND` a second).
    settings_arrivals: Vec<Instant>,
    settings_rx: &'a mut tokio::sync::watch::Receiver<crate::settings::Video>,
    /// Its hello said `files` ≥ 1 (fork extension, kinds 200–203).
    files: bool,
    /// The file it is sending this PC, from its accepted offer on.
    incoming: Option<crate::files::Incoming>,
    /// What this PC is sending it (a picked file, or the dialog still open).
    outgoing: Option<Outgoing>,
    file_ids: Arc<AtomicU32>,
    file_sender: Arc<FileSender>,
}

impl SessionState<'_> {
    fn handle(&mut self, m: Message) {
        let (name, peer) = (self.name, self.peer);
        if let Some(i) = self.host.input.get() {
            i.heard(self.session_id);
        }
        match m.kind {
            Kind::Ping => {
                // At once, its payload and timestamp unchanged.
                self.out.send(Message::new(Kind::Pong, m.timestamp, false, m.payload).serialized());
                self.host.stats.pongs.fetch_add(1, Ordering::Relaxed);
            }
            Kind::Hello => match decode::<Hello>(&m.payload) {
                Some(h) => {
                    info!("{}", device_gate::hello_line(&h, &peer.to_string()));
                    self.literal_keys = h.pc_keys.is_some_and(|g| g >= 1);
                    self.files = h.files.is_some_and(|g| g >= 1);
                    if self.literal_keys {
                        info!("{name} at {peer} sends literal PC keys (pcKeys {}).", h.pc_keys.unwrap_or(0));
                    }
                    let label = device_gate::app_label(&h);
                    if let Some(l) = self.host.live.lock().unwrap().get_mut(&self.session_id) {
                        l.app = label.clone();
                    }
                    self.host.note_app(&self.fp, label);
                    let codec = sill_wire::audio::choose(h.audio.as_deref());
                    if codec != self.audio_codec {
                        self.audio_codec = codec;
                        if codec.is_some() {
                            info!("{name} at {peer} plays the PC's sound ({}).", codec.unwrap_or_default());
                            self.host.audio.join(self.session_id);
                        } else {
                            self.host.audio.leave(self.session_id);
                        }
                        // Its settings now say Send Audio (or no longer do).
                        self.out.send(message(
                            Kind::HostSettings,
                            encode(&host_settings(self.host, None, codec.is_some())),
                        ));
                    }
                }
                None => info!("{name} at {peer}: a hello that does not decode."),
            },
            Kind::ClientStats => {
                if let Some(s) = decode::<ClientStats>(&m.payload) {
                    info!(
                        "Device stats {}: fps {} frame age {} ms (max {}) rtt {} ms (max {})",
                        sill_pairing::safe_text::label64(&s.device),
                        s.fps,
                        s.frame_age_ms,
                        s.frame_age_max_ms.map_or("-".into(), |v| v.to_string()),
                        s.rtt_ms,
                        s.rtt_max_ms.map_or("-".into(), |v| v.to_string())
                    );
                }
            }
            Kind::SelectSource => match decode::<StreamSource>(&m.payload) {
                // One source for every device; the last pick wins (upstream).
                Some(src) if src == self.host.hub.source() && self.picked == Some(src) => {
                    debug!("{name} at {peer} picked {src:?} again; it streams already.");
                }
                Some(StreamSource::Desktop) => {
                    info!("{name} at {peer} picked the Desktop.");
                    self.picked = Some(StreamSource::Desktop);
                    self.video.needs_keyframe.store(true, Ordering::Relaxed);
                    self.video.wants.store(true, Ordering::Relaxed);
                    self.host.hub.select(StreamSource::Desktop);
                }
                Some(StreamSource::None) => {
                    info!("{name} at {peer} picked nothing.");
                    self.picked = Some(StreamSource::None);
                    self.host.hub.select(StreamSource::None);
                    if let Some(sink) = self.host.input.get() {
                        sink.left(self.session_id);
                    }
                }
                Some(StreamSource::Window(id)) => {
                    let listed = self.host.windows.get().is_some_and(|w| w.list().iter().any(|x| x.id == id));
                    self.picked = Some(StreamSource::Window(id));
                    self.forget_view();
                    if listed {
                        info!("{name} at {peer} picked window {id}.");
                        self.video.needs_keyframe.store(true, Ordering::Relaxed);
                        self.video.wants.store(true, Ordering::Relaxed);
                        self.host.hub.select(StreamSource::Window(id));
                    } else {
                        // Upstream: a window not on the list streams nothing, and the list says so.
                        info!("{name} at {peer} picked window {id}, which is not listed: nothing streams.");
                        self.host.hub.select(StreamSource::None);
                    }
                }
                None => debug!("{name} at {peer}: a selectSource that does not decode."),
            },
            Kind::Viewport => match decode::<Viewport>(&m.payload) {
                Some(v) => match viewport::refusal(&v) {
                    Some(why) => info!("Viewport from {peer} refused: {why}"),
                    None => {
                        *self.fps = v.fps;
                        self.video.fps.store(v.fps.unwrap_or(0).max(0), Ordering::Relaxed);
                        // With a text scale, a streamed window is fitted to the panel; without one
                        // (Aa Off), the fit ends. The last device's viewport wins (upstream).
                        let fit = v.scale.filter(|s| *s > 0.0).map(|s| (v.width, v.height, s));
                        self.host.hub.viewport.send_replace(fit);
                        info!(
                            "Viewport from {name}: {}×{} points, fps {} ({}).",
                            viewport::whole(v.width),
                            viewport::whole(v.height),
                            v.fps.map_or("-".into(), |f| f.to_string()),
                            self.host.hub.picture()
                        );
                    }
                },
                None => info!("Viewport from {peer} refused: it does not decode."),
            },
            Kind::KeyframeRequest => {
                let due = self.last_keyframe_request.is_none_or(|t| t.elapsed() >= KEYFRAME_REQUEST_SPACING);
                if due {
                    *self.last_keyframe_request = Some(Instant::now());
                    self.video.needs_keyframe.store(true, Ordering::Relaxed);
                    self.host.hub.request_keyframe();
                    debug!("{name} at {peer} asked for a keyframe.");
                }
            }
            Kind::ChangeSettings => {
                // Malformed JSON has no token to answer, so it gets nothing (upstream).
                let Some(change) = decode::<HostSettingsChange>(&m.payload) else {
                    debug!("{name} at {peer}: a changeSettings that does not decode.");
                    return;
                };
                self.settings_arrivals.retain(|t| t.elapsed() < Duration::from_secs(1));
                if self.settings_arrivals.len() >= crate::settings::PER_SECOND {
                    info!("Settings from {name} ignored: more than {} changes a second.", crate::settings::PER_SECOND);
                } else {
                    self.settings_arrivals.push(Instant::now());
                    let before = self.host.hub.video();
                    let (after, refused) = crate::settings::accept(&before, &change);
                    if !refused.is_empty() {
                        info!("Settings from {name} refused: {}", refused.join(", "));
                    }
                    if after != before {
                        info!("Settings from {name}: {}", crate::settings::changes(&before, &after));
                        self.host.hub.settings.send_replace(after);
                        // This session answers below; it need not hear its own change again.
                        self.settings_rx.borrow_and_update();
                    }
                }
                // Exactly one answer, to this device: the settings as they now stand.
                self.out.send(message(
                    Kind::HostSettings,
                    encode(&host_settings(self.host, change.token, self.audio_codec.is_some())),
                ));
            }
            Kind::WindowCommand => match (decode::<sill_wire::WindowCommand>(&m.payload), self.host.windows.get()) {
                (Some(c), Some(w)) => {
                    self.forget_view();
                    match w.command(&c) {
                        Ok(()) => info!("{name} at {peer}: window {} {:?}.", c.id, c.action),
                        Err(e) => info!("{name} at {peer}: window {} {:?} refused: {e}", c.id, c.action),
                    }
                }
                _ => debug!("{name} at {peer}: a windowCommand this host cannot take."),
            },
            Kind::LaunchApp => match (decode::<LaunchApp>(&m.payload), self.host.apps.get()) {
                (Some(l), Some(src)) if !src.locked() => {
                    self.forget_view();
                    match src.launch(&l.bundle_id) {
                        Ok(()) => {
                            info!("{name} at {peer} launched {}.", sill_pairing::safe_text::label64(&l.bundle_id))
                        }
                        Err(e) => info!("{name} at {peer}: launch refused: {e}"),
                    }
                }
                (Some(_), Some(_)) => info!("{name} at {peer}: launch refused while the computer is locked."),
                _ => debug!("{name} at {peer}: a launchApp this host cannot take."),
            },
            Kind::NextDisplay => self.next_display(),
            Kind::Gesture => match (decode::<sill_wire::TrackpadGesture>(&m.payload), self.host.input.get()) {
                (Some(g), Some(sink)) if sink.gestures().is_some() => {
                    let now = self.host.now_s();
                    self.gesture_arrivals.retain(|t| now - t < 1.0);
                    if self.gesture_arrivals.len() >= 4 {
                        debug!("{name}: a gesture dropped (more than 4 a second).");
                    } else {
                        self.gesture_arrivals.push(now);
                        let spoken: String = g.gesture.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
                        let fingers = if g.fingers == Some(4) { ", four fingers" } else { "" };
                        info!("Gesture from {name}: {spoken}{fingers} → {}", sink.gesture(self.session_id, &g.gesture));
                    }
                }
                (Some(_), _) => debug!("{name} at {peer}: a gesture this host does not take."),
                (None, _) => debug!("{name} at {peer}: a gesture that does not decode."),
            },
            Kind::Clipboard => {
                let ask = crate::clipboard::host_receives(&m.payload, &mut self.clip_arrivals, self.host.now_s());
                if let crate::clipboard::FromDevice::Refuse(why) = &ask {
                    debug!("{name} at {peer}: a clipboard message ignored ({why:?}).");
                } else if let Some(bytes) = self.host.clipboard.received(self.session_id, name, ask) {
                    // Its size only, never the text.
                    debug!("Clipboard: {bytes} bytes from {name} set on this PC.");
                }
            }
            Kind::Input => {
                let ev = decode::<InputEvent>(&m.payload);
                // This device moves the pointer now, whatever it sent (upstream).
                self.inputs_read += 1;
                let moves = ev.as_ref().is_some_and(crate::pointer::moves_pointer);
                self.host.pointer.lock().unwrap().input_arrived(self.session_id, moves, self.host.now_s());
                self.input(ev);
            }
            Kind::Unknown(k @ FILE_OFFER..=FILE_PICK) if self.files_on() => self.file_message(k, &m.payload),
            k => debug!("{name} at {peer}: kind {} ({}) skipped.", k.as_u8(), k.name()),
        }
    }

    /// Kind 47: the Desktop moves to the next monitor (upstream DesktopDisplays.next), and the
    /// pointer to its centre. Only while the Desktop streams; refused while locked.
    fn next_display(&self) {
        let name = self.name;
        let Some(d) = self.host.displays.get() else { return };
        if self.host.hub.source() != StreamSource::Desktop {
            debug!("{name}: next display ignored; the Desktop does not stream.");
            return;
        }
        if d.locked() {
            info!("{name}: next display refused while the computer is locked.");
            return;
        }
        let stops = d.stops();
        let shown = self.host.hub.desktop_display(&stops, false);
        let Some(to) = crate::displays::next(shown.as_ref().map(|s| s.device.as_str()), &stops).cloned() else {
            debug!("{name}: next display ignored; one monitor.");
            return;
        };
        if let Some(at) = crate::displays::pointer_target(d.pointer(), &to) {
            d.move_pointer(at);
        }
        let n = crate::displays::number(Some(&to.device), &stops).unwrap_or(1);
        info!(
            "Desktop: {name} moved it to display {n} of {} ({}{}).",
            stops.len(),
            to.device,
            to.name.as_deref().map(|x| format!(", {}", sill_pairing::safe_text::label64(x))).unwrap_or_default()
        );
        self.host.hub.choose_display(to.device);
    }

    /// Files go both ways: the hello asked, and "Allow file transfer" is on.
    fn files_on(&self) -> bool {
        self.files && *self.host.files_allowed.borrow()
    }

    fn file_status(&self, st: FileStatus) {
        self.out.send(crate::files::status_message(&st));
    }

    /// Kinds 200–203 (PROTOCOL.md §13). Every field is the device's and checked; a refusal is a
    /// kind 202 error with the reason.
    fn file_message(&mut self, kind: u8, payload: &[u8]) {
        let name = self.name;
        let locked = self.host.apps.get().is_some_and(|a| a.locked());
        match kind {
            FILE_OFFER => {
                let Some(offer) = decode::<FileOffer>(payload) else {
                    debug!("{name}: a file offer that does not decode.");
                    return;
                };
                let refuse = |why: &str| FileStatus::new(offer.id, FileState::Error).with_message(why);
                if self.incoming.is_some() {
                    return self.file_status(refuse("one file at a time"));
                }
                if locked {
                    return self.file_status(refuse("the PC is locked"));
                }
                let Some(dir) = self.host.received_files_dir() else {
                    return self.file_status(refuse("this PC takes no files"));
                };
                match crate::files::Incoming::start(&dir, &offer) {
                    Ok(mut i) => {
                        info!("File from {name}: {} ({} bytes).", i.name, i.size);
                        self.file_status(FileStatus::new(i.id, FileState::Accept));
                        if i.size == 0 {
                            match i.finish() {
                                Ok(p) => self.file_received(i.id, &p),
                                Err(e) => self.file_failed(i.id, &e),
                            }
                        } else {
                            self.incoming = Some(i);
                        }
                    }
                    Err(e) => {
                        info!("File from {name} refused: {e}.");
                        self.file_status(refuse(&e));
                    }
                }
            }
            sill_wire::files::FILE_CHUNK => {
                let Some((id, offset, data)) = sill_wire::files::decode_chunk(payload) else {
                    debug!("{name}: a file chunk that does not decode.");
                    return;
                };
                let Some(i) = self.incoming.as_mut().filter(|i| i.id == id) else {
                    debug!("{name}: a chunk of file {id}, which is not coming.");
                    return;
                };
                match i.chunk(offset, data) {
                    Ok(crate::files::Step::Written) => {}
                    Ok(crate::files::Step::Progress(n)) => {
                        self.file_status(FileStatus::new(id, FileState::Progress).with_received(n));
                    }
                    Ok(crate::files::Step::Done(p)) => {
                        self.incoming = None;
                        self.file_received(id, &p);
                    }
                    Err(e) => {
                        self.incoming = None;
                        self.file_failed(id, &e);
                    }
                }
            }
            sill_wire::files::FILE_STATUS => {
                let Some(st) = decode::<FileStatus>(payload) else {
                    debug!("{name}: a file status that does not decode.");
                    return;
                };
                // Ids are each sender's own (a device's from 1, this PC's from 0x80000001). A
                // cancel or error about X stops this PC's incoming X first, else its outgoing X;
                // accept, progress and done are about what this PC sends.
                let stops = matches!(st.state(), FileState::Cancel | FileState::Error);
                if stops && self.incoming.as_ref().is_some_and(|i| i.id == st.id) {
                    if let Some(i) = self.incoming.take() {
                        info!(
                            "File from {name}: {} stopped on the device ({} of {} bytes).",
                            i.name, i.received, i.size
                        );
                    }
                } else if let Some(o) = self.outgoing.as_ref().filter(|o| !o.task.is_finished()) {
                    let _ = o.statuses.send(st);
                }
            }
            _ => self.file_pick(locked),
        }
    }

    fn file_received(&self, id: u32, path: &std::path::Path) {
        let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        info!("File from {}: saved as {shown}.", self.name);
        self.file_status(FileStatus::new(id, FileState::Done));
    }

    fn file_failed(&self, id: u32, why: &str) {
        info!("File from {}: stopped ({why}); nothing kept.", self.name);
        self.file_status(FileStatus::new(id, FileState::Error).with_message(why));
    }

    /// Kind 203: the PC's file dialog, then each file picked goes to this device.
    fn file_pick(&mut self, locked: bool) {
        let name = self.name.to_string();
        let refuse = |why: &str| FileStatus::new(0, FileState::Error).with_message(why);
        if self.outgoing.as_ref().is_some_and(|o| !o.task.is_finished()) {
            return self.file_status(refuse("a file dialog or a file is under way"));
        }
        if locked {
            return self.file_status(refuse("the PC is locked"));
        }
        let Some(picker) = self.host.file_picker.get().cloned() else {
            return self.file_status(refuse("this PC sends no files"));
        };
        // The monitor that streams, so the dialog is in front where the device looks.
        let display = match (self.host.hub.source(), self.host.displays.get()) {
            (StreamSource::Desktop, Some(d)) => self.host.hub.desktop_display(&d.stops(), false).map(|s| s.device),
            _ => None,
        };
        info!("{name} opened the file dialog on this PC.");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = self.file_sender.clone();
        let ids = self.file_ids.clone();
        let task = tokio::spawn(async move {
            let paths = tokio::task::spawn_blocking(move || picker.pick(display)).await.unwrap_or_default();
            if paths.is_empty() {
                info!("{name}: the file dialog closed with nothing picked.");
                let cancel = crate::files::status_message(&FileStatus::new(0, FileState::Cancel));
                crate::files::FileOut::control(&*out, cancel);
                return;
            }
            crate::files::send_all(paths, &*out, &mut rx, &ids, &name).await;
        });
        self.outgoing = Some(Outgoing { task, statuses: tx });
    }

    /// Both directions stop, with a cancel to the device (file transfer turned off).
    fn stop_files(&mut self, why: &str) {
        if let Some(i) = self.incoming.take() {
            info!("File from {}: {} stopped ({why}).", self.name, i.name);
            self.file_status(FileStatus::new(i.id, FileState::Cancel).with_message(why));
        }
        if let Some(o) = self.outgoing.take() {
            if !o.task.is_finished() {
                o.task.abort();
                // The file it was on (ids go up one per file).
                let id = self.file_ids.load(Ordering::Relaxed).wrapping_sub(1);
                self.file_status(FileStatus::new(id, FileState::Cancel).with_message(why));
                info!("File to {}: stopped ({why}).", self.name);
            }
        }
    }

    /// The session ended: a half-received file's .part is deleted (its drop), a send stops.
    fn end_files(&mut self) {
        self.incoming = None;
        if let Some(o) = self.outgoing.take() {
            o.task.abort();
        }
    }

    /// A window picked, an app launched or a window's command: a view a gesture opened is left.
    fn forget_view(&self) {
        if let Some(sink) = self.host.input.get() {
            sink.forget_view();
        }
    }

    fn input(&mut self, ev: Option<InputEvent>) {
        let name = self.name;
        match ev {
            Some(e) => match self.host.input.get() {
                // Only to the picture this device sees.
                Some(sink) if self.video.wants.load(Ordering::Relaxed) => {
                    debug!("Input from {name}: {e:?}");
                    sink.event(self.session_id, self.literal_keys, &e);
                }
                _ => debug!("Input from {name} (not injected): {e:?}"),
            },
            None => debug!("Input from {name}: does not decode."),
        }
    }
}
