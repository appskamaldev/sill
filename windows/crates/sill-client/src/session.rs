//! A session with a paired host (ALPN `sill/1`, the host's key pinned): the hello first (a host
//! with a device floor judges the device by its first message, upstream `StreamClient.sendHello`),
//! then messages both ways. A ping goes out every second as the iOS client's does: it keeps a
//! remote door's 8 s silence rule satisfied and measures the round trip. A host silent for
//! `SILENCE` (no pong, no frame) is taken as gone: the session closes.

use crate::macs::PairedMac;
use sill_pairing::SESSION_ALPN;
use sill_store::Store;
use sill_wire::{encode, FrameReader, Hello, Kind, Limits, Message, PROTOCOL_CURRENT};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

/// A host that sends nothing for this long (its pongs come every second) is gone.
pub const SILENCE: Duration = Duration::from_secs(10);

/// One message as the device writes it: the wall clock as its time stamp.
pub fn message(kind: Kind, payload: Vec<u8>) -> Vec<u8> {
    Message::new(kind, sill_net::wall_clock(), false, payload).serialized()
}

/// This device's hello: honest values, and nothing a Mac would take as a fork extension (no
/// audio codecs, no `pcKeys`): upstream `Hello` as the iOS client fills it.
pub fn hello(device: &str) -> Hello {
    Hello {
        app_version: Some(env!("CARGO_PKG_VERSION").into()),
        build: Some("1".into()),
        protocol: Some(PROTOCOL_CURRENT),
        device: Some(device.into()),
        ..Default::default()
    }
}

pub enum Event {
    Message(Message),
    /// The connection ended, and why.
    Closed(String),
}

pub struct Session {
    /// Serialized messages to send (`message`).
    pub out: mpsc::UnboundedSender<Vec<u8>>,
    /// File chunks (kind 201): one waits at most, and it goes only when nothing in `out` waits, so
    /// input never queues behind more than one chunk.
    pub chunks: mpsc::Sender<Vec<u8>>,
    pub events: mpsc::UnboundedReceiver<Event>,
    /// Where it connected.
    pub address: String,
}

/// Connects to `mac` at `host:port` and starts the reader, the writer and the pings.
pub async fn open(store: &Store, mac: &PairedMac, host: &str, port: u16, device: &str) -> Result<Session, String> {
    open_with(store, mac, host, port, hello(device)).await
}

/// `open` with its own hello (a test that asks for a fork extension, such as `files`).
pub async fn open_with(store: &Store, mac: &PairedMac, host: &str, port: u16, hello: Hello) -> Result<Session, String> {
    let identity = store.identity().map_err(|e| format!("this device's key: {e}"))?;
    let pin = mac.pin().ok_or("the saved pairing has no key")?;
    let (tls, _) = crate::tls::connect(&identity, host, port, SESSION_ALPN, Some(pin)).await?;
    let (mut rd, mut wr) = tokio::io::split(tls);
    let (out, mut outgoing) = mpsc::unbounded_channel::<Vec<u8>>();
    let (tx, events) = mpsc::unbounded_channel::<Event>();
    // The hello before anything else.
    out.send(message(Kind::Hello, encode(&hello))).map_err(|e| e.to_string())?;
    let (chunks, mut chunk_rx) = mpsc::channel::<Vec<u8>>(1);
    let writer_events = tx.clone();
    tokio::spawn(async move {
        loop {
            let m = tokio::select! {
                biased;
                m = outgoing.recv() => match m { Some(m) => m, None => break },
                Some(m) = chunk_rx.recv() => m,
            };
            if let Err(e) = wr.write_all(&m).await {
                let _ = writer_events.send(Event::Closed(crate::tls::describe(&e)));
                return;
            }
            if outgoing.is_empty() && chunk_rx.is_empty() && wr.flush().await.is_err() {
                return;
            }
        }
        let _ = wr.shutdown().await;
    });
    tokio::spawn(async move {
        let mut reader = FrameReader::new(Limits::Device);
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let read = match tokio::time::timeout(SILENCE, rd.read(&mut buf)).await {
                Ok(r) => r,
                Err(_) => {
                    let _ = tx.send(Event::Closed(format!("the host sent nothing for {} s", SILENCE.as_secs())));
                    return;
                }
            };
            match read {
                Ok(0) => {
                    let _ = tx.send(Event::Closed("the host closed the connection".into()));
                    return;
                }
                Ok(n) => {
                    if let Err(e) = reader.push(&buf[..n]) {
                        let _ = tx.send(Event::Closed(format!("the host sent too much: {e}")));
                        return;
                    }
                    loop {
                        match reader.next_message() {
                            Ok(Some(m)) => {
                                if tx.send(Event::Message(m)).is_err() {
                                    return;
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                let _ = tx.send(Event::Closed(e.to_string()));
                                return;
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Event::Closed(crate::tls::describe(&e)));
                    return;
                }
            }
        }
    });
    let pinger = out.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(1));
        loop {
            every.tick().await;
            // A ping's payload is its send time (8 bytes, as the iOS client's), echoed in the pong.
            let t = sill_net::wall_clock().to_bits().to_be_bytes().to_vec();
            if pinger.send(message(Kind::Ping, t)).is_err() {
                return;
            }
        }
    });
    Ok(Session { out, chunks, events, address: crate::pair::format_address(host, port) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hello_offers_no_fork_extension() {
        let h = hello("Windows PC (Test)");
        let json: serde_json::Value = serde_json::from_slice(&encode(&h)).unwrap();
        let mut keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["appVersion", "build", "device", "protocol"]);
        assert!(sill_wire::decode::<Hello>(&encode(&h)).is_some());
    }
}
