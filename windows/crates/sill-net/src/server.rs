//! The doors: listeners on each allowed address (remote door on its fixed port, home door on one
//! dynamic port), Bonjour for the home door, the synthetic stream and the once-a-second chores.

use crate::bind::{self, AddrClass};
use crate::conn;
use crate::host::Host;
use sill_pairing::tag;
use sill_policy::door::Door;
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket};
use tracing::{info, warn};

pub struct Running {
    pub home_port: u16,
    pub remote_port: u16,
    pub host: Arc<Host>,
    bound: Arc<Mutex<Vec<IpAddr>>>,
    /// One registration per interface advertised on (`bind::bonjour_interfaces`).
    bonjour: Bonjour,
}

impl Running {
    pub fn addresses(&self) -> Vec<IpAddr> {
        self.bound.lock().unwrap().clone()
    }

    /// Goodbye `quit` to every session, waits (≤ 2 s) for them to drain, then withdraws the
    /// Bonjour registration before the process ends, so a device's browser sees the row go and
    /// takes the next registration as the host coming back (`DiscoveryPolicy.reconnectRow`).
    pub async fn quit(&self) {
        self.host.quit();
        for _ in 0..40 {
            if self.host.sessions() == (0, 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The condition's temporaries (the registration, the guard) are dropped before the block.
        let withdrawn = std::mem::take(&mut *self.bonjour.lock().unwrap());
        if !withdrawn.is_empty() {
            drop(withdrawn);
            // Windows sends the withdrawal off this thread: a moment for it before the process ends.
            tokio::time::sleep(Duration::from_millis(250)).await;
            info!("Bonjour: withdrawn.");
        }
    }
}

fn listen(ip: IpAddr, port: u16) -> io::Result<TcpListener> {
    let sock = if ip.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    // Windows' SO_REUSEADDR lets another process take the port: only elsewhere.
    #[cfg(unix)]
    sock.set_reuseaddr(true)?;
    if ip.is_ipv6() {
        socket2::SockRef::from(&sock).set_only_v6(true)?;
    }
    sock.bind(SocketAddr::new(ip, port))?;
    sock.listen(128)
}

fn spawn_accept(host: Arc<Host>, door: Door, l: TcpListener) {
    let mut stop = host.shutdown.subscribe();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                a = l.accept() => match a {
                    Ok((tcp, peer)) => { tokio::spawn(conn::handle(host.clone(), door, tcp, peer)); }
                    Err(e) => { warn!("accept: {e}"); tokio::time::sleep(Duration::from_millis(100)).await; }
                },
                _ = stop.changed() => return,
            }
        }
    });
}

/// Binds both doors on `ip`; whether either bound.
fn bind_both(host: &Arc<Host>, ip: IpAddr, home_port: u16, remote_port: u16) -> bool {
    let mut any = false;
    for (door, port) in [(Door::Remote, remote_port), (Door::Home, home_port)] {
        match listen(ip, port) {
            Ok(l) => {
                spawn_accept(host.clone(), door, l);
                any = true;
            }
            Err(e) => warn!(
                "Could not listen on {} for the {} door: {e}",
                SocketAddr::new(ip, port),
                crate::tls::door_word(door)
            ),
        }
    }
    any
}

/// The remote door's port (upstream's 7455) and the home door's on Windows (upstream takes a free
/// one; a fixed one lets the installer's firewall rule name both ports).
pub const DEFAULT_REMOTE_PORT: u16 = 7455;
pub const DEFAULT_HOME_PORT: u16 = 7456;

/// Starts every listener and background task. `remote_port` or `home_port` 0: a free port.
pub async fn start(host: Arc<Host>) -> io::Result<Running> {
    let c = &host.config;
    let explicit = !c.bind.is_empty();
    let wanted = if explicit { c.bind.clone() } else { bind::default_addresses(c.allow_internet) };
    for ip in &wanted {
        if !bind::allowed(*ip, c.allow_internet) {
            let why = if bind::classify(*ip) == AddrClass::Public {
                "a public address (needs --allow-internet)"
            } else {
                "not a usable address"
            };
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("--bind {ip}: {why}")));
        }
    }
    // The first address fixes both ports (a free one when 0); the rest reuse them.
    let first = wanted[0];
    let remote = listen(first, c.remote_port)?;
    let remote_port = remote.local_addr()?.port();
    // The default home port, when taken, gives way to a free one (Bonjour tells devices the port;
    // the installer's firewall rule then does not cover it, so say so).
    let home = match listen(first, c.home_port) {
        Err(e) if c.home_port == DEFAULT_HOME_PORT => {
            warn!("Home door port {DEFAULT_HOME_PORT} is taken ({e}); a free port instead (the Setup firewall rule does not cover it).");
            listen(first, 0)?
        }
        r => r?,
    };
    let home_port = home.local_addr()?.port();
    spawn_accept(host.clone(), Door::Remote, remote);
    spawn_accept(host.clone(), Door::Home, home);
    let mut bound = vec![first];
    for ip in wanted.iter().skip(1) {
        if bind_both(&host, *ip, home_port, remote_port) {
            bound.push(*ip);
        }
    }
    for ip in &bound {
        info!(
            "Listening on {} ({:?}): remote door {}, home door {}",
            ip,
            bind::classify(*ip),
            SocketAddr::new(*ip, remote_port),
            SocketAddr::new(*ip, home_port)
        );
    }
    host.set_bound(bound.clone(), remote_port);
    let bound = Arc::new(Mutex::new(bound));
    let bonjour_slot: Bonjour = Arc::new(Mutex::new(HashMap::new()));

    // New addresses (Tailscale coming up after launch, a new Wi-Fi) are picked up every 10 s, and
    // Bonjour follows the LAN interfaces (a network that became Public is no longer announced on).
    if !explicit {
        let (h, b, bj) = (host.clone(), bound.clone(), bonjour_slot.clone());
        let mut stop = host.shutdown.subscribe();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(10));
            loop {
                tokio::select! { _ = every.tick() => {}, _ = stop.changed() => return }
                let have: HashSet<IpAddr> = b.lock().unwrap().iter().copied().collect();
                for ip in bind::default_addresses(h.config.allow_internet) {
                    if !have.contains(&ip) && bind_both(&h, ip, home_port, remote_port) {
                        info!("Listening on {ip} too ({:?}).", bind::classify(ip));
                        b.lock().unwrap().push(ip);
                        h.set_bound(b.lock().unwrap().clone(), remote_port);
                    }
                }
                let now: Vec<IpAddr> = b.lock().unwrap().clone();
                advertise(&h, home_port, &bj, &now);
            }
        });
    }

    let bonjour = bonjour_slot;
    advertise(&host, home_port, &bonjour, &bound.lock().unwrap().clone());

    // Every stream settings change (a device's kind 17, the app's) is saved for the next start.
    {
        let h = host.clone();
        let mut changed = host.hub.settings.subscribe();
        let mut stop = host.shutdown.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! { r = changed.changed() => if r.is_err() { return }, _ = stop.changed() => return }
                let v = *changed.borrow_and_update();
                if let Err(e) = h.save_stream_settings(&v) {
                    warn!("Could not save the stream settings: {e}");
                }
            }
        });
    }

    if let Some(clip) = host.clip.clone() {
        let hub = host.hub.clone();
        let h = host.clone();
        tokio::spawn(hub.run_clip(clip, host.shutdown.subscribe(), move || h.now_us()));
    }
    tokio::spawn(chores(host.clone()));
    Ok(Running { home_port, remote_port, host, bound, bonjour })
}

/// Registers the home door; the registration lives until `Running::quit` drops it (Windows
/// deregisters on drop). `r` is a fresh tag from the stored recognition key, so a device that
/// paired before a restart still recognizes this host.
///
/// One registration per LAN interface the doors listen on (`bind::bonjour_interfaces`), never all
/// interfaces at once: a network Windows classes as Public is never told this PC is here. Called
/// again every 10 s: interfaces that went are withdrawn, new ones registered.
fn advertise(host: &Arc<Host>, home_port: u16, slot: &Bonjour, bound: &[IpAddr]) {
    if !host.config.bonjour {
        return;
    }
    if !sill_platform::bonjour::SUPPORTED {
        if slot.lock().unwrap().is_empty() && !BONJOUR_SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            info!("Bonjour: not advertised (this is not a Windows build); type the address on the device.");
        }
        return;
    }
    let wanted = bind::bonjour_interfaces(host.config.allow_internet, bound);
    {
        let mut regs = slot.lock().unwrap();
        let gone: Vec<u32> = regs.keys().copied().filter(|i| !wanted.contains(i)).collect();
        for i in gone {
            regs.remove(&i);
            info!("Bonjour: withdrawn from interface {i}.");
        }
    }
    for interface in wanted {
        if slot.lock().unwrap().contains_key(&interface) {
            continue;
        }
        advertise_on(host, home_port, slot, interface);
    }
}

static BONJOUR_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type Bonjour = Arc<Mutex<HashMap<u32, sill_platform::bonjour::Registration>>>;

fn advertise_on(host: &Arc<Host>, home_port: u16, slot: &Bonjour, interface: u32) {
    let p = tag::door_value(host.require_pairing());
    let Some(r) = tag::make_tag(&host.identity.recognition_key, sill_store::random) else {
        warn!("Bonjour: no tag (random generator failed); not advertised.");
        return;
    };
    match sill_platform::bonjour::register(
        &host.config.name,
        home_port,
        &[(tag::DOOR_TXT_KEY, p), (tag::TAG_TXT_KEY, &r)],
        interface,
    ) {
        Ok(reg) => {
            info!(
                "Bonjour: advertising \"{}\" as {} on port {home_port} (p={p}), interface {interface}.",
                host.config.name,
                sill_platform::bonjour::SERVICE_TYPE
            );
            slot.lock().unwrap().insert(interface, reg);
            let slot = slot.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let Some(status) = slot.lock().unwrap().get(&interface).map(|r| r.status()) else { return };
                match status {
                    sill_platform::bonjour::Status::Registered => info!("Bonjour: registered."),
                    sill_platform::bonjour::Status::Pending => {
                        warn!("Bonjour: no answer from DnsServiceRegister after 3 s.")
                    }
                    sill_platform::bonjour::Status::Failed(e) => warn!("Bonjour: registration failed (error {e})."),
                }
            });
        }
        Err(e) => warn!("Bonjour: {e}"),
    }
}

/// Once a second: the paired list read again if another process changed it, the pairing window's
/// end, and the stats line while any device is connected.
async fn chores(host: Arc<Host>) {
    let mut stop = host.shutdown.subscribe();
    let mut every = tokio::time::interval(Duration::from_secs(1));
    let mut window_was_open = host.pairing_open();
    let mut meter = sill_platform::meter::Meter::new();
    loop {
        tokio::select! { _ = every.tick() => {}, _ = stop.changed() => return }
        host.reload_paired_if_changed();
        let open = host.pairing_open();
        if window_was_open && !open {
            info!("Pairing window closed.");
        }
        window_was_open = open;
        let s = host.stats.take();
        let reading = meter.read();
        let cost = reading.as_ref().map(|r| r.words()).unwrap_or_default();
        *host.last_second.lock().unwrap() = crate::host::LastSecond {
            fps: s.sent,
            kbps: s.bytes * 8 / 1000,
            latency_ms: crate::stats::percentiles(&s.latency_sent).map(|(m, _)| m),
            cpu_percent: reading.as_ref().map(|r| r.cpu_percent),
            memory_mb: reading.as_ref().map(|r| r.working_set_mb),
        };
        let (home, remote) = host.sessions();
        if home + remote > 0 {
            info!(
                "stats: sessions {} (home {home}, remote {remote}) | frames sent {} dropped {} waitKey {} keyframes {} | {} kbit/s | pongs {} ticks {} refused {}{}{}{}",
                home + remote,
                s.sent,
                s.dropped,
                s.wait_key,
                s.keyframes,
                s.bytes * 8 / 1000,
                s.pongs,
                s.ticks,
                s.refused,
                s.media_words(),
                s.latency_words(),
                cost
            );
        }
    }
}
