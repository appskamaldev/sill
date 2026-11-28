//! sill-view: this PC as a Sill device, viewing and controlling a Mac (or another PC) that runs a
//! Sill host, as the iPad app does (ADR-11). The command line pairs, lists and forgets computers,
//! and `probe` runs a session without a window (what arrives, for tests).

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
  list                     the paired computers
  forget NAME              forget a paired computer (its name, Mac ID or the start of its key)
  connect NAME [ADDRESS]   open a window on that computer's Desktop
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
    let _ = tracing_subscriber::fmt().with_writer(std::io::stderr).without_time().with_target(false).try_init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--data-dir") {
        if i + 1 >= args.len() {
            fail("--data-dir needs a directory");
        }
        dir = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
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
            if let Err(e) = window::run(store, mac, host, port, device_name()) {
                fail(&e);
            }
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

fn fail(why: &str) -> ! {
    eprintln!("sill-view: {why}");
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
                                println!("  window list at {:.2}s: \"{}\", {} windows, active {:?}", start.elapsed().as_secs_f64(), l.mac_name, l.windows.len(), l.active);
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
