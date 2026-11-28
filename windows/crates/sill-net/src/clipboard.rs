//! The clipboard, kind 32 both ways (upstream Clipboard.swift and ClipboardPolicy.swift, text only,
//! `WindowList.clipboard` 1). The rules are here and pure; the host binary gives `Host::clipboard`
//! a board (Windows: the clipboard through a window of its own) and tells it about the PC's copies.
//!
//! - A device's kind 32 subscribes its session to the PC's copies (`{}` at connect, while its Share
//!   Clipboard is on); `text` also becomes the PC's clipboard and goes to every other subscriber;
//!   `{"stop":true}` ends the subscription and wins over anything with it.
//! - At most `PER_SECOND` subscriptions and texts a second per session; a stop is never limited.
//! - Text at most 256 KiB of UTF-8, and its JSON at most 1 MiB; `image` is never sent.
//! - What is on the PC's clipboard when the first device subscribes is never sent (the board takes
//!   its sequence number as seen), only what is copied while a device shares it; the board's own
//!   write never goes back out.
//! - Nothing read or written while the computer is locked (LockPolicy); the list leaves
//!   `clipboard` out then.
//! - A copy its app marked `ExcludeClipboardContentFromMonitorProcessing` (a password manager)
//!   stays on the PC: a deliberate deviation from upstream's rule of 2026-10-29 (`Skip::Excluded`).
//! - Never logs what was copied, only sizes.

use sill_wire::{Clipboard, MAX_CLIENT_PAYLOAD};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::broadcast;
use tracing::info;

/// `WindowList.clipboard`.
pub const GENERATION: i64 = 1;
pub const MAX_TEXT_BYTES: usize = Clipboard::MAX_TEXT_BYTES;
pub const MAX_PAYLOAD: usize = MAX_CLIENT_PAYLOAD;
pub const PER_SECOND: usize = 4;
/// How long the board waits for a clipboard emptied by a copy to get its contents.
pub const SETTLE: f64 = 1.0;

/// A kind 32 that sets the other side's clipboard to `text`; `None` when the text is empty, longer
/// than `MAX_TEXT_BYTES`, or its JSON longer than `MAX_PAYLOAD`.
pub fn payload(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() > MAX_TEXT_BYTES {
        return None;
    }
    let data = sill_wire::encode(&Clipboard { text: Some(text.to_string()), ..Default::default() });
    (data.len() <= MAX_PAYLOAD).then_some(data)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Undecodable,
    TooLong,
    Rate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromDevice {
    Subscribe,
    Set(String),
    Stop,
    Refuse(Refusal),
}

/// What a device's kind 32 asks: `stop` wins; text that is not empty sets; anything else (`{}`,
/// empty text, an image alone) subscribes.
pub fn from_device(payload: &[u8]) -> FromDevice {
    let Some(c) = sill_wire::decode::<Clipboard>(payload) else { return FromDevice::Refuse(Refusal::Undecodable) };
    if c.stop == Some(true) {
        return FromDevice::Stop;
    }
    match c.text {
        Some(t) if !t.is_empty() => {
            if t.len() > MAX_TEXT_BYTES {
                FromDevice::Refuse(Refusal::TooLong)
            } else {
                FromDevice::Set(t)
            }
        }
        _ => FromDevice::Subscribe,
    }
}

/// A device's kind 32 at `now` with the session's `arrivals` (times of its subscriptions and texts
/// taken in the last second, updated): a subscription or text past `PER_SECOND` is refused; a stop
/// and a refusal never count.
pub fn host_receives(payload: &[u8], arrivals: &mut Vec<f64>, now: f64) -> FromDevice {
    let ask = from_device(payload);
    if !matches!(ask, FromDevice::Subscribe | FromDevice::Set(_)) {
        return ask;
    }
    arrivals.retain(|t| now - t < 1.0);
    if arrivals.len() >= PER_SECOND {
        return FromDevice::Refuse(Refusal::Rate);
    }
    arrivals.push(now);
    ask
}

/// Why a change of the PC's clipboard is not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// This host wrote it from a device's text.
    Own,
    /// Its app marked it `ExcludeClipboardContentFromMonitorProcessing` (a password manager):
    /// it stays on the PC. A deliberate deviation from upstream, which sends such copies since
    /// 2026-10-29; Windows documents the format as a request to clipboard monitors to leave it.
    /// `CanIncludeInClipboardHistory` 0 alone does not skip.
    Excluded,
    NoText,
    Empty,
    TooLong,
}

/// A change of the PC's clipboard (`seq`), as the board found it: this host's own write first (the
/// sequence number after it, or its marker naming this launch), then a copy its app excluded
/// (`excluded`: the format is there, whatever its value), then the text.
pub fn host_decides(
    seq: u32,
    own_seq: Option<u32>,
    marker: Option<&str>,
    launch_id: &str,
    excluded: bool,
    text: Option<&str>,
) -> Result<Vec<u8>, Skip> {
    if own_seq == Some(seq) || marker == Some(launch_id) {
        return Err(Skip::Own);
    }
    if excluded {
        return Err(Skip::Excluded);
    }
    let t = text.ok_or(Skip::NoText)?;
    if t.is_empty() {
        return Err(Skip::Empty);
    }
    payload(t).ok_or(Skip::TooLong)
}

/// The PC's clipboard (Windows: `host/src/clipboard.rs`).
pub trait Board: Send + Sync {
    /// Puts a device's text on the clipboard, marked as this host's own; true when written.
    fn write(&self, text: &str) -> bool;
    /// The computer is locked (or another desktop has the input).
    fn locked(&self) -> bool;
    /// What is on the clipboard now is never sent.
    fn take_as_seen(&self);
}

/// A kind 32 for the subscribers: from a session (not sent back to it) or the PC (`None`).
pub type Copy = (Option<u64>, Arc<Vec<u8>>);

pub struct ClipboardHub {
    pub board: OnceLock<Arc<dyn Board>>,
    /// Subscribed sessions, in order, with their names for the lines.
    subscribers: Mutex<Vec<(u64, String)>>,
    pub copies: broadcast::Sender<Copy>,
}

impl Default for ClipboardHub {
    fn default() -> Self {
        ClipboardHub { board: OnceLock::new(), subscribers: Mutex::new(Vec::new()), copies: broadcast::channel(16).0 }
    }
}

impl ClipboardHub {
    /// `WindowList.clipboard`: with a board, while the computer is not locked.
    pub fn advertised(&self) -> Option<i64> {
        self.board.get().filter(|b| !b.locked()).map(|_| GENERATION)
    }

    pub fn has_subscribers(&self) -> bool {
        !self.subscribers.lock().unwrap().is_empty()
    }

    pub fn subscribed(&self, session: u64) -> bool {
        self.subscribers.lock().unwrap().iter().any(|(s, _)| *s == session)
    }

    fn subscribe(&self, session: u64, who: &str) {
        let mut s = self.subscribers.lock().unwrap();
        if s.iter().any(|(x, _)| *x == session) {
            return;
        }
        if s.is_empty() {
            if let Some(b) = self.board.get() {
                b.take_as_seen();
            }
        }
        s.push((session, who.to_string()));
        info!("Clipboard: {who} shares the clipboard.");
    }

    /// A device's kind 32, already past the rate (`host_receives`). Returns the text's size when it
    /// was written (for the caller's line); nothing is said of the text itself.
    pub fn received(&self, session: u64, who: &str, ask: FromDevice) -> Option<usize> {
        let board = self.board.get()?;
        match ask {
            FromDevice::Subscribe => self.subscribe(session, who),
            FromDevice::Set(text) => {
                self.subscribe(session, who);
                if board.locked() || !board.write(&text) {
                    return None;
                }
                if let Some(p) = payload(&text) {
                    let _ = self.copies.send((Some(session), Arc::new(p)));
                }
                return Some(text.len());
            }
            FromDevice::Stop => {
                let mut s = self.subscribers.lock().unwrap();
                if let Some(i) = s.iter().position(|(x, _)| *x == session) {
                    let (_, gone) = s.remove(i);
                    info!("Clipboard: {gone} stopped sharing the clipboard.");
                }
            }
            FromDevice::Refuse(_) => {}
        }
        None
    }

    /// The session left: forgotten without a line.
    pub fn left(&self, session: u64) {
        self.subscribers.lock().unwrap().retain(|(x, _)| *x != session);
    }

    /// A copy made on the PC, decided by `host_decides`.
    pub fn copied(&self, payload: Vec<u8>) {
        let _ = self.copies.send((None, Arc::new(payload)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_device_asks() {
        assert_eq!(from_device(b"{}"), FromDevice::Subscribe);
        assert_eq!(from_device(br#"{"text":""}"#), FromDevice::Subscribe);
        assert_eq!(from_device(br#"{"image":"AAAA"}"#), FromDevice::Subscribe, "an image alone subscribes");
        assert_eq!(from_device(br#"{"text":"hi"}"#), FromDevice::Set("hi".into()));
        assert_eq!(from_device(br#"{"text":"hi","stop":true}"#), FromDevice::Stop, "stop wins");
        assert_eq!(from_device(b"[1]"), FromDevice::Refuse(Refusal::Undecodable));
        let long = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_TEXT_BYTES + 1));
        assert_eq!(from_device(long.as_bytes()), FromDevice::Refuse(Refusal::TooLong));
    }

    #[test]
    fn four_a_second_and_a_stop_always() {
        let mut a = Vec::new();
        for i in 0..4 {
            assert_eq!(host_receives(b"{}", &mut a, 0.1 * f64::from(i)), FromDevice::Subscribe);
        }
        assert_eq!(host_receives(br#"{"text":"x"}"#, &mut a, 0.5), FromDevice::Refuse(Refusal::Rate));
        assert_eq!(host_receives(br#"{"stop":true}"#, &mut a, 0.55), FromDevice::Stop);
        assert_eq!(a.len(), 4, "neither a refusal nor a stop counts");
        assert_eq!(host_receives(b"{}", &mut a, 1.05), FromDevice::Subscribe, "the first has left the second");
    }

    #[test]
    fn the_hosts_copies() {
        let id = "LAUNCH";
        assert_eq!(host_decides(5, Some(5), None, id, false, Some("a")), Err(Skip::Own));
        assert_eq!(host_decides(6, Some(5), Some(id), id, false, Some("a")), Err(Skip::Own));
        assert_eq!(host_decides(6, Some(5), Some("OTHER"), id, false, Some("a")).unwrap(), br#"{"text":"a"}"#.to_vec());
        assert_eq!(host_decides(6, None, None, id, false, None), Err(Skip::NoText));
        assert_eq!(host_decides(6, None, None, id, false, Some("")), Err(Skip::Empty));
        assert_eq!(host_decides(6, None, None, id, false, Some(&"x".repeat(MAX_TEXT_BYTES + 1))), Err(Skip::TooLong));
        assert_eq!(
            host_decides(7, Some(5), None, id, true, Some("secret")),
            Err(Skip::Excluded),
            "a password manager's copy stays"
        );
        assert_eq!(host_decides(7, Some(7), None, id, true, Some("a")), Err(Skip::Own), "its own first");
        // 256 KiB of control characters is more than 1 MiB of JSON.
        assert_eq!(payload(&"\u{1}".repeat(MAX_TEXT_BYTES)), None);
        assert!(payload(&"é".repeat(MAX_TEXT_BYTES / 2)).is_some());
    }

    struct Fake {
        locked: bool,
        writes: Mutex<Vec<String>>,
        seen: Mutex<u32>,
    }
    impl Board for Fake {
        fn write(&self, t: &str) -> bool {
            self.writes.lock().unwrap().push(t.into());
            true
        }
        fn locked(&self) -> bool {
            self.locked
        }
        fn take_as_seen(&self) {
            *self.seen.lock().unwrap() += 1;
        }
    }

    #[test]
    fn subscribers_texts_and_the_lock() {
        let hub = ClipboardHub::default();
        assert_eq!(hub.advertised(), None, "no board, no clipboard");
        let b = Arc::new(Fake { locked: false, writes: Mutex::new(vec![]), seen: Mutex::new(0) });
        let _ = hub.board.set(b.clone());
        assert_eq!(hub.advertised(), Some(1));
        let mut rx = hub.copies.subscribe();
        hub.received(1, "iPhone", FromDevice::Subscribe);
        hub.received(2, "iPad", FromDevice::Subscribe);
        assert_eq!(*b.seen.lock().unwrap(), 1, "taken as seen at the first subscription only");
        assert_eq!(hub.received(1, "iPhone", FromDevice::Set("hello".into())), Some(5));
        assert_eq!(*b.writes.lock().unwrap(), vec!["hello".to_string()]);
        let (from, p) = rx.try_recv().unwrap();
        assert_eq!((from, p.as_slice()), (Some(1), &br#"{"text":"hello"}"#[..]));
        hub.received(2, "iPad", FromDevice::Stop);
        assert!(!hub.subscribed(2) && hub.subscribed(1));
        hub.left(1);
        assert!(!hub.has_subscribers());

        let locked = ClipboardHub::default();
        let lb = Arc::new(Fake { locked: true, writes: Mutex::new(vec![]), seen: Mutex::new(0) });
        let _ = locked.board.set(lb.clone());
        assert_eq!(locked.advertised(), None);
        assert_eq!(locked.received(1, "iPhone", FromDevice::Set("x".into())), None);
        assert!(lb.writes.lock().unwrap().is_empty(), "nothing written while locked");
        assert!(locked.subscribed(1), "the subscription stays");
    }
}
