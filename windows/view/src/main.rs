//! sill-view: this PC as a Sill device, viewing and controlling a Mac (or another PC) that runs a
//! Sill host, as the iPad app does (ADR-11). The command line pairs, lists and forgets computers,
//! and `probe` runs a session without a window (what arrives, for tests).

#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod files;
#[cfg(windows)]
mod input;
#[cfg(windows)]
mod video;
#[cfg(windows)]
mod window;

use sill_client::{host_port, macs, pair, session};
use sill_wire::{decode, encode, Kind, StreamSource, Viewport, WindowList};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: sill-view <command>
  pair ADDRESS CODE        pair with the computer at ADDRESS (host or host:port, port 7455 when
                           left out) by the 12-digit code its Sill shows
  pairlink URL [ADDRESS]   pair by a sill://pair link (its QR code), at the link's addresses or ADDRESS
  list [--json]            the paired computers
  forget NAME              forget a paired computer (its name, Mac ID or the start of its key)
  connect NAME [ADDRESS] [--fullscreen]
                           open a window on that computer's Desktop (in full screen with
                           --fullscreen; F11, or the window menu's Full screen, toggles it)
  testinput NAME [ADDRESS] a scripted input test sent over the session (no window, no input on this
                           PC): a pointer circle, a click at the centre, typing \"Hello from
                           Windows\", Command+A, Right arrow, three scrolls down and up
  testcursor NAME [ADDRESS] pointer moves only, across the screen, over the session (no clicks, no
                           keys, no input on this PC); prints each pointer shape (kind 14) received
  testclipboard NAME [ADDRESS]
                           a clipboard test over the session only: subscribes, sends \"Sill
                           clipboard test from Windows\", then waits 60 s for the host's copy of
                           \"Sill clipboard test from Mac\" (its size and a match, never its text)
  sendfile NAME FILE [ADDRESS]
                           a file transfer test over the session (kinds 200-202, its hello says
                           files 1): the Desktop streams while FILE goes over; prints the rate,
                           the frames that came meanwhile and the host's answer
  files NAME send FILE [ADDRESS] | files NAME get [ADDRESS]
                           the window's file transfer with no window: send FILE, or ask for files
                           (someone picks at the host; they go to Downloads\\Bridge); prints SHA-256s
  probe NAME [ADDRESS] [SECONDS]
                           a session without a window: the Desktop, at 1280x800, for SECONDS (5);
                           prints what arrives
  --data-dir DIR           where this device's key and the paired computers live
                           (default %LOCALAPPDATA%\\Sill\\viewer)";

/// How the host lists this device: the PC's name and what it is.
fn device_name() -> String {
    let pc = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows".into());
    format!("{pc} (Windows PC)")
}

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .without_time()
        .with_target(false)
        .try_init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--data-dir") {
        if i + 1 >= args.len() {
            fail("--data-dir needs a directory");
        }
        dir = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
    let fullscreen = args.iter().any(|a| a == "--fullscreen");
    args.retain(|a| a != "--fullscreen");
    let store = macs::open_store(dir).unwrap_or_else(|e| fail(&format!("the viewer's store: {e}")));
    let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| fail(&e.to_string()));
    match args.first().map(String::as_str) {
        Some("pair") if args.len() == 3 => {
            let (host, port) = host_port(&args[1]).unwrap_or_else(|| fail("not an address"));
            println!("Pairing with {host}:{port}…");
            match rt.block_on(pair::with_code(&store, &host, port, &args[2], &device_name(), "Windows PC")) {
                Ok(m) => println!("Paired with {} ({}).", m.name, m.mac_id),
                Err(e) => fail(&format!("pairing failed: {e}")),
            }
        }
        Some("pairlink") if (2..=3).contains(&args.len()) => {
            let address = args.get(2).map(|a| host_port(a).unwrap_or_else(|| fail("not an address")));
            match rt.block_on(pair::with_link(&store, &args[1], address, &device_name(), "Windows PC")) {
                Ok(m) => println!("Paired with {} ({}).", m.name, m.mac_id),
                Err(e) => fail(&format!("pairing failed: {e}")),
            }
        }
        Some("list") if args.get(1).map(String::as_str) == Some("--json") => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let rows: Vec<serde_json::Value> = all
                .iter()
                .map(|m| {
                    serde_json::json!({
                        "name": m.name, "macID": m.mac_id, "key": &m.fingerprint[..10],
                        "address": m.addresses.first(), "pairedAt": m.paired_at
                    })
                })
                .collect();
            println!("{}", serde_json::Value::Array(rows));
        }
        Some("list") => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            if all.is_empty() {
                println!("No paired computers.");
            }
            for m in all {
                println!("{}  {}  key {}…  {}", m.name, m.mac_id, &m.fingerprint[..10], m.addresses.join(", "));
            }
        }
        Some("forget") if args.len() == 2 => {
            let mut all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let key = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).fingerprint.clone();
            all.retain(|m| m.fingerprint != key);
            macs::save(&store, &all).unwrap_or_else(|e| fail(&e.to_string()));
            println!("Forgotten.");
        }
        #[cfg(windows)]
        Some("connect") if (2..=3).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(2).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            drop(rt);
            if let Err(e) = window::run(store, mac, host, port, device_name(), fullscreen) {
                fail(&e);
            }
        }
        Some("testinput") if (2..=3).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(2).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(test_input(&store, &mac, &host, port));
        }
        Some("testcursor") if (2..=3).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(2).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(test_cursor(&store, &mac, &host, port));
        }
        Some("testclipboard") if (2..=3).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(2).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(test_clipboard(&store, &mac, &host, port));
        }
        Some("sendfile") if (3..=4).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(3).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(send_file(&store, &mac, &host, port, PathBuf::from(&args[2])));
        }
        #[cfg(windows)]
        Some("files") if (3..=5).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let (send, address) = match args[2].as_str() {
                "send" if args.len() >= 4 => (Some(PathBuf::from(&args[3])), args.get(4).cloned()),
                "get" if args.len() <= 4 => (None, args.get(3).cloned()),
                _ => fail("files NAME send FILE [ADDRESS], or files NAME get [ADDRESS]"),
            };
            let address = address.or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(files_test(&store, &mac, &host, port, send));
        }
        Some("probe") if (2..=4).contains(&args.len()) => {
            let all = macs::load(&store).unwrap_or_else(|e| fail(&e.to_string()));
            let mac = macs::find(&all, &args[1]).unwrap_or_else(|e| fail(&e)).clone();
            let address =
                args.get(2).cloned().or_else(|| mac.addresses.first().cloned()).unwrap_or_else(|| fail("no address"));
            let secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(5);
            let (host, port) = host_port(&address).unwrap_or_else(|| fail("not an address"));
            rt.block_on(probe(&store, &mac, &host, port, secs));
        }
        _ => {
            println!("{USAGE}");
            std::process::exit(2);
        }
    }
}

/// One line on stderr, `sill-view: ` first (the app's Computers page shows it), and exit code 1.
fn fail(why: &str) -> ! {
    let line: String = why.split_whitespace().collect::<Vec<_>>().join(" ");
    eprintln!("sill-view: {line}");
    std::process::exit(1);
}

async fn probe(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16, secs: u64) {
    let mut s = session::open(store, mac, host, port, &device_name()).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    let start = Instant::now();
    let (mut frames, mut keyframes, mut bytes, mut selected) = (0u32, 0u32, 0usize, false);
    let mut kinds = std::collections::BTreeMap::<String, u32>::new();
    let end = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(end);
    loop {
        tokio::select! {
            _ = &mut end => break,
            ev = s.events.recv() => match ev {
                Some(session::Event::Message(m)) => {
                    *kinds.entry(m.kind.name().to_string()).or_default() += 1;
                    match m.kind {
                        Kind::WindowList => {
                            if let Some(l) = decode::<WindowList>(&m.payload) {
                                println!("  window list at {:.2}s: \"{}\", {} windows, active {:?}, files {:?}, hostVersion {:?}", start.elapsed().as_secs_f64(), l.mac_name, l.windows.len(), l.active, l.files, l.host_version);
                            }
                            if !selected {
                                selected = true;
                                let _ = s.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                                let v = Viewport { width: 1280.0, height: 800.0, scale: None, local_cursor: None, fps: Some(60) };
                                let _ = s.out.send(session::message(Kind::Viewport, encode(&v)));
                            }
                        }
                        Kind::Frame => {
                            frames += 1;
                            bytes += m.payload.len();
                            if m.is_keyframe { keyframes += 1; }
                            if frames == 1 { println!("  first frame at {:.2}s, {} bytes, key {}", start.elapsed().as_secs_f64(), m.payload.len(), m.is_keyframe); }
                        }
                        Kind::HostSettings => {
                            if let Some(h) = decode::<sill_wire::HostSettingsState>(&m.payload) {
                                let size = h.stream.map(|r| format!(", streaming {}x{}", r.width, r.height)).unwrap_or_default();
                                println!("  host settings: capture scale {}{size}", h.settings.capture_scale);
                            }
                        }
                        Kind::Goodbye => println!("  goodbye: {}", String::from_utf8_lossy(&m.payload)),
                        _ => {}
                    }
                }
                Some(session::Event::Closed(why)) => { println!("  closed: {why}"); break; }
                None => break,
            }
        }
    }
    let t = start.elapsed().as_secs_f64();
    println!(
        "{frames} frames ({keyframes} key), {} kB in {t:.1} s = {:.1} fps; kinds {kinds:?}",
        bytes / 1000,
        f64::from(frames) / t
    );
}

/// A file to the host over the session (PROTOCOL.md §13) while its Desktop streams: an offer, then
/// 256 KiB chunks at most 2 MiB past the host's last progress; the frames that came meanwhile.
async fn send_file(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16, path: PathBuf) {
    use sill_wire::files::{encode_chunk, FileOffer, FileState, FileStatus, MAX_CHUNK, WINDOW};
    let data = std::fs::read(&path).unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let hello = sill_wire::Hello { files: Some(1), ..session::hello(&device_name()) };
    let mut s = session::open_with(store, mac, host, port, hello).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    let send = |kind: u8, p: Vec<u8>| s.out.send(session::message(Kind::Unknown(kind), p));
    let (mut offered, mut accepted, mut sent, mut acked) = (false, false, 0usize, 0u64);
    let (mut frames, mut frames_after_accept, mut started) = (0u32, 0u32, None::<Instant>);
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if accepted {
            while sent < data.len() && (sent as u64) - acked < WINDOW {
                let n = (data.len() - sent).min(MAX_CHUNK);
                let _ = send(201, encode_chunk(1, sent as u64, &data[sent..sent + n]));
                sent += n;
            }
        }
        if Instant::now() > deadline {
            fail("no done from the host within 120 s");
        }
        let m = match tokio::time::timeout(Duration::from_secs(5), s.events.recv()).await {
            Ok(Some(session::Event::Message(m))) => m,
            Ok(Some(session::Event::Closed(why))) => fail(&format!("closed: {why}")),
            Ok(None) => fail("closed"),
            Err(_) => continue,
        };
        match m.kind {
            Kind::WindowList if !offered => {
                let l = decode::<WindowList>(&m.payload).unwrap_or_else(|| fail("a window list that does not decode"));
                if l.files != Some(1) {
                    fail(&format!("the host does not take files (files {:?})", l.files));
                }
                offered = true;
                let _ = s.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                let v = Viewport { width: 1280.0, height: 800.0, scale: None, local_cursor: None, fps: Some(60) };
                let _ = s.out.send(session::message(Kind::Viewport, encode(&v)));
                let offer = FileOffer { id: 1, name: name.clone(), size: data.len() as u64, kind: None };
                let _ = send(200, encode(&offer));
            }
            Kind::Frame => {
                frames += 1;
                if accepted {
                    frames_after_accept += 1;
                }
            }
            Kind::Unknown(202) => {
                let st = decode::<FileStatus>(&m.payload).unwrap_or_else(|| fail("a status that does not decode"));
                match st.state() {
                    FileState::Accept => {
                        accepted = true;
                        started = Some(Instant::now());
                        println!("  accepted ({frames} frames before)");
                    }
                    FileState::Progress => acked = st.received.unwrap_or(acked),
                    FileState::Done => {
                        let t = started.map_or(0.0, |t| t.elapsed().as_secs_f64());
                        println!(
                            "Done: {} bytes in {t:.2} s ({:.1} MB/s); {frames_after_accept} frames meanwhile ({:.1} fps).",
                            data.len(),
                            data.len() as f64 / 1e6 / t.max(1e-6),
                            f64::from(frames_after_accept) / t.max(1e-6)
                        );
                        return;
                    }
                    other => fail(&format!("{other:?}: {}", st.message.unwrap_or_default())),
                }
            }
            _ => {}
        }
    }
}

/// The window's file transfer (`files::Transfers`, the same code) with no window: `send` a file to
/// the host, or (None) ask it for files (kind 203: someone picks at the host) and keep what comes
/// in Downloads\Bridge. Prints what the window's label would say, and each received file's SHA-256.
#[cfg(windows)]
async fn files_test(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16, send: Option<PathBuf>) {
    use sha2::{Digest, Sha256};
    let hello = sill_wire::Hello { files: Some(1), ..session::hello(&device_name()) };
    let mut s = session::open_with(store, mac, host, port, hello).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    if let Some(p) = &send {
        let data = std::fs::read(p).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
        println!("Sending {} ({} bytes, SHA-256 {:x}).", p.display(), data.len(), Sha256::digest(&data));
    }
    let mut t = files::Transfers::new(0, &mac.name, std::sync::Arc::new(std::sync::atomic::AtomicU32::new(1)));
    let (mut started, mut quiet_since) = (false, None::<Instant>);
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if Instant::now() > deadline {
            fail("not finished within 180 s");
        }
        // Done: idle for 2 s after it started (a pick may send several files).
        if started && t.idle() {
            let q = *quiet_since.get_or_insert_with(Instant::now);
            if q.elapsed() >= Duration::from_secs(2) {
                break;
            }
        } else {
            quiet_since = None;
        }
        let m = match tokio::time::timeout(Duration::from_millis(250), s.events.recv()).await {
            Ok(Some(session::Event::Message(m))) => m,
            Ok(Some(session::Event::Closed(why))) => fail(&format!("closed: {why}")),
            Ok(None) => fail("closed"),
            Err(_) => continue,
        };
        match m.kind {
            Kind::WindowList if !started => {
                let l = decode::<WindowList>(&m.payload).unwrap_or_else(|| fail("a window list that does not decode"));
                files::set_available(0, l.files == Some(1));
                if l.files != Some(1) {
                    fail(&format!("{} does not take files (files {:?})", mac.name, l.files));
                }
                started = true;
                let _ = s.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                let v = Viewport { width: 1280.0, height: 800.0, scale: None, local_cursor: None, fps: Some(30) };
                let _ = s.out.send(session::message(Kind::Viewport, encode(&v)));
                let cmd = match &send {
                    Some(p) => files::Cmd::Send(vec![p.clone()]),
                    None => files::Cmd::Get,
                };
                t.command(cmd, &s);
            }
            Kind::Unknown(k @ 200..=202) => t.message(k, &m.payload, &s),
            _ => {}
        }
    }
    let label = files::LABEL.lock().unwrap().clone().map(|l| l.0).unwrap_or_default();
    println!("Last: {label}");
    if send.is_none() {
        if let Some(name) = label.strip_prefix("Saved ").and_then(|l| l.strip_suffix(" in Downloads\\Bridge.")) {
            let path = files::received_dir().unwrap_or_default().join(name);
            let data = std::fs::read(&path).unwrap_or_default();
            println!("Received {} ({} bytes, SHA-256 {:x}).", name, data.len(), Sha256::digest(&data));
        }
    }
}

/// The agreed harmless input test, as kind 8 messages straight over the session: nothing is
/// injected on this PC. Waits for the first picture, then: a pointer circle around the centre, a
/// click at the centre, "Hello from Windows", Command+A, Right arrow, three scrolls down and three
/// up at the centre.
async fn test_input(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16) {
    use sill_client::keys::{ascii, COMMAND, LEFT_GUI, LEFT_SHIFT, SHIFT};
    use sill_wire::{InputEvent, PointerAction};
    let mut s = session::open(store, mac, host, port, &device_name()).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut selected = false;
    let mut pictured = false;
    while !pictured && Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), s.events.recv()).await {
            Ok(Some(session::Event::Message(m))) => match m.kind {
                Kind::WindowList if !selected => {
                    selected = true;
                    let _ = s.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                    let v = Viewport { width: 1280.0, height: 800.0, scale: None, local_cursor: None, fps: Some(30) };
                    let _ = s.out.send(session::message(Kind::Viewport, encode(&v)));
                }
                Kind::Frame => pictured = true,
                _ => {}
            },
            Ok(Some(session::Event::Closed(why))) => fail(&why),
            _ => {}
        }
    }
    if !pictured {
        fail("no picture within 10 s; nothing sent");
    }
    let out = s.out.clone();
    let send = |ev: InputEvent| {
        let _ = out.send(session::message(Kind::Input, encode(&ev)));
    };
    let pause = |ms: u64| tokio::time::sleep(Duration::from_millis(ms));
    // 1. A slow circle around the centre.
    for a in (0..=360).step_by(10) {
        let r = f64::from(a).to_radians();
        send(InputEvent::Pointer { action: PointerAction::Move, x: 0.5 + 0.15 * r.cos(), y: 0.5 + 0.15 * r.sin() });
        pause(40).await;
    }
    println!("1. pointer circle sent");
    // 2. One click at the centre.
    send(InputEvent::Pointer { action: PointerAction::Move, x: 0.5, y: 0.5 });
    pause(200).await;
    send(InputEvent::Pointer { action: PointerAction::LeftDown, x: 0.5, y: 0.5 });
    pause(80).await;
    send(InputEvent::Pointer { action: PointerAction::LeftUp, x: 0.5, y: 0.5 });
    pause(500).await;
    println!("2. click at the centre sent");
    // 3. Typing.
    for c in "Hello from Windows".chars() {
        let Some((usage, shift)) = ascii(c) else { continue };
        let flags = if shift { SHIFT } else { 0 };
        if shift {
            send(InputEvent::Key { hid_usage: LEFT_SHIFT, down: true, modifiers: SHIFT });
        }
        send(InputEvent::Key { hid_usage: usage, down: true, modifiers: flags });
        pause(30).await;
        send(InputEvent::Key { hid_usage: usage, down: false, modifiers: flags });
        if shift {
            send(InputEvent::Key { hid_usage: LEFT_SHIFT, down: false, modifiers: 0 });
        }
        pause(40).await;
    }
    pause(300).await;
    println!("3. \"Hello from Windows\" sent");
    // 4. Command+A, then Right arrow.
    send(InputEvent::Key { hid_usage: LEFT_GUI, down: true, modifiers: COMMAND });
    send(InputEvent::Key { hid_usage: 0x04, down: true, modifiers: COMMAND });
    pause(60).await;
    send(InputEvent::Key { hid_usage: 0x04, down: false, modifiers: COMMAND });
    send(InputEvent::Key { hid_usage: LEFT_GUI, down: false, modifiers: 0 });
    pause(400).await;
    send(InputEvent::Key { hid_usage: 0x4F, down: true, modifiers: 0 });
    send(InputEvent::Key { hid_usage: 0x4F, down: false, modifiers: 0 });
    pause(300).await;
    println!("4. Command+A, Right arrow sent");
    // 5. Three scrolls down, three up, at the centre.
    for dy in [-0.05, -0.05, -0.05, 0.05, 0.05, 0.05] {
        send(InputEvent::Scroll { x: 0.5, y: 0.5, dx: 0.0, dy });
        pause(150).await;
    }
    println!("5. scrolls sent");
    pause(1000).await;
}

/// The pointer-shape test: kind 8 pointer moves only (no buttons, no keys), sweeping the screen in
/// rows for about 13 s, and each kind 14 received printed (its size and hotspot).
async fn test_cursor(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16) {
    use sill_wire::{CursorShape, InputEvent, Message, PointerAction};
    let mut s = session::open(store, mac, host, port, &device_name()).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    let mut shapes = 0u32;
    let mut say = |m: &Message| {
        if m.kind == Kind::CursorShape {
            shapes += 1;
            match CursorShape::decode(&m.payload) {
                Some(c) => println!(
                    "  cursor shape {shapes}: {}x{} pt, hotspot {},{}, {} PNG bytes",
                    c.width,
                    c.height,
                    c.hot_x,
                    c.hot_y,
                    c.png.len()
                ),
                None => println!("  cursor shape {shapes}: does not decode"),
            }
        }
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let (mut selected, mut pictured) = (false, false);
    while !pictured && Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), s.events.recv()).await {
            Ok(Some(session::Event::Message(m))) => {
                say(&m);
                match m.kind {
                    Kind::WindowList if !selected => {
                        selected = true;
                        let _ = s.out.send(session::message(Kind::SelectSource, encode(&StreamSource::Desktop)));
                        let v = Viewport {
                            width: 1280.0,
                            height: 800.0,
                            scale: None,
                            local_cursor: Some(true),
                            fps: Some(30),
                        };
                        let _ = s.out.send(session::message(Kind::Viewport, encode(&v)));
                    }
                    Kind::Frame => pictured = true,
                    _ => {}
                }
            }
            Ok(Some(session::Event::Closed(why))) => fail(&why),
            _ => {}
        }
    }
    if !pictured {
        fail("no picture within 10 s; nothing sent");
    }
    // Six rows across the screen, there and back, 100 ms a step: moves only.
    let mut points = Vec::new();
    for row in 0..6 {
        let y = 0.1 + 0.15 * f64::from(row);
        for step in 0..=20 {
            let x = 0.02 + 0.048 * f64::from(step);
            points.push((if row % 2 == 0 { x } else { 1.0 - x }, y));
        }
    }
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut next = points.into_iter();
    let end = Instant::now() + Duration::from_secs(14);
    while Instant::now() < end {
        tokio::select! {
            _ = tick.tick() => if let Some((x, y)) = next.next() {
                let ev = InputEvent::Pointer { action: PointerAction::Move, x, y };
                let _ = s.out.send(session::message(Kind::Input, encode(&ev)));
            },
            ev = s.events.recv() => match ev {
                Some(session::Event::Message(m)) => say(&m),
                Some(session::Event::Closed(why)) => fail(&why),
                None => break,
            }
        }
    }
    println!("Pointer moves sent; {shapes} cursor shapes received.");
}

/// The clipboard test over the session only: nothing read from or written to this PC's clipboard.
async fn test_clipboard(store: &sill_store::Store, mac: &macs::PairedMac, host: &str, port: u16) {
    let mut s = session::open(store, mac, host, port, &device_name()).await.unwrap_or_else(|e| fail(&e));
    println!("Connected to {} at {}.", mac.name, s.address);
    let mut subscribed = false;
    let end = Instant::now() + Duration::from_secs(65);
    while Instant::now() < end {
        match tokio::time::timeout(Duration::from_secs(1), s.events.recv()).await {
            Ok(Some(session::Event::Message(m))) => match m.kind {
                Kind::WindowList if !subscribed => {
                    let takes = decode::<WindowList>(&m.payload).and_then(|l| l.clipboard).unwrap_or(0);
                    if takes < 1 {
                        fail("the host's list does not say clipboard 1 (Share Clipboard off on the host?)");
                    }
                    subscribed = true;
                    let _ = s.out.send(session::message(Kind::Clipboard, b"{}".to_vec()));
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let c = sill_wire::Clipboard {
                        text: Some("Sill clipboard test from Windows".into()),
                        ..Default::default()
                    };
                    let _ = s.out.send(session::message(Kind::Clipboard, encode(&c)));
                    println!("Subscribed; sent the Windows text. Waiting up to 60 s for the host's copy…");
                }
                Kind::Clipboard => {
                    let text = decode::<sill_wire::Clipboard>(&m.payload).and_then(|c| c.text).unwrap_or_default();
                    let matches = text == "Sill clipboard test from Mac";
                    println!(
                        "The host's copy: {} bytes; matches the expected text: {}",
                        text.len(),
                        if matches { "yes" } else { "no" }
                    );
                    if matches {
                        return;
                    }
                }
                _ => {}
            },
            Ok(Some(session::Event::Closed(why))) => fail(&why),
            _ => {}
        }
    }
    println!("No matching copy from the host in 60 s.");
}
