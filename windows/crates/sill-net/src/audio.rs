//! The PC's sound as sessions see it (kind 43; the codec and wire: `sill_wire::audio`, FORK
//! EXTENSION Opus). The host binary captures and encodes while `wanted`; each epoch's format is
//! kept here for the sessions that join it, and every packet is broadcast. A session sends the
//! format before its first packet of an epoch, and packets only while its hello listed a codec
//! this host makes, Send Audio is on and it views the picture; upstream's per-session cap on
//! unwritten sound messages (100 at home, 1500 away) skips packets on a stalled link.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Clone, Debug)]
pub struct AudioPacket {
    pub epoch: u16,
    /// Kind 43 type 2's payload.
    pub payload: Arc<Vec<u8>>,
    /// The wall clock of its first decoded sample: the message header's time stamp.
    pub time: f64,
}

pub struct AudioHub {
    listeners: Mutex<HashSet<u64>>,
    format: Mutex<Option<(u16, Arc<Vec<u8>>)>>,
    note: Mutex<Option<String>>,
    pub packets: broadcast::Sender<AudioPacket>,
}

impl Default for AudioHub {
    fn default() -> Self {
        AudioHub {
            listeners: Mutex::new(HashSet::new()),
            format: Mutex::new(None),
            note: Mutex::new(None),
            packets: broadcast::channel(256).0,
        }
    }
}

impl AudioHub {
    /// Session `id` plays a codec this host makes.
    pub fn join(&self, id: u64) {
        self.listeners.lock().unwrap().insert(id);
    }

    pub fn leave(&self, id: u64) {
        self.listeners.lock().unwrap().remove(&id);
    }

    pub fn listeners(&self) -> usize {
        self.listeners.lock().unwrap().len()
    }

    /// A new epoch's type 1 payload.
    pub fn set_format(&self, epoch: u16, payload: Vec<u8>) {
        *self.format.lock().unwrap() = Some((epoch, Arc::new(payload)));
    }

    /// The format of `epoch`, if it is the current one.
    pub fn format_for(&self, epoch: u16) -> Option<Arc<Vec<u8>>> {
        self.format.lock().unwrap().as_ref().filter(|(e, _)| *e == epoch).map(|(_, f)| f.clone())
    }

    pub fn send(&self, p: AudioPacket) {
        let _ = self.packets.send(p);
    }

    /// Why no sound comes although Send Audio is on (`HostSettingsState.audioNote`).
    pub fn note(&self) -> Option<String> {
        self.note.lock().unwrap().clone()
    }

    pub fn set_note(&self, n: Option<String>) {
        *self.note.lock().unwrap() = n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listeners_and_the_format_of_the_current_epoch() {
        let h = AudioHub::default();
        h.join(1);
        h.join(1);
        h.join(2);
        assert_eq!(h.listeners(), 2);
        h.leave(1);
        assert_eq!(h.listeners(), 1);
        assert!(h.format_for(3).is_none());
        h.set_format(3, vec![1, b'{', b'}']);
        assert_eq!(h.format_for(3).unwrap().as_slice(), &[1, b'{', b'}']);
        h.set_format(4, vec![1]);
        assert!(h.format_for(3).is_none(), "an old epoch's packets get no format");
    }
}
