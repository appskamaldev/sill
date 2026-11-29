//! FORK EXTENSION, not upstream: file transfer, kinds 200–203 (PROTOCOL.md §13). Used only when
//! the hello says `files` ≥ 1 and the window list says `files` 1; otherwise these kinds are unknown
//! and skipped, as any other. Upstream's kind list does not have them, so they stay
//! `Kind::Unknown(200..=203)` here and `Kind::KNOWN` still matches upstream's.

use serde::{Deserialize, Serialize};

/// Kind 200, either way: a file is coming.
pub const FILE_OFFER: u8 = 200;
/// Kind 201, either way (binary): id u32 BE, offset u64 BE, then the bytes.
pub const FILE_CHUNK: u8 = 201;
/// Kind 202, either way: accept, progress, done, cancel or error.
pub const FILE_STATUS: u8 = 202;
/// Kind 203, device → host: "show a file dialog on the PC and send what is picked".
pub const FILE_PICK: u8 = 203;

/// The largest file taken.
pub const MAX_FILE_SIZE: u64 = 2 << 30;
/// The most bytes one chunk carries.
pub const MAX_CHUNK: usize = 256 * 1024;
/// A chunk's header: id and offset.
pub const CHUNK_HEADER: usize = 12;
/// The receiver says how far it is at least this often.
pub const PROGRESS_EVERY: u64 = 1 << 20;
/// The sender keeps at most this many bytes the receiver has not confirmed.
pub const WINDOW: u64 = 2 << 20;

/// Kind 200.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileOffer {
    pub id: u32,
    pub name: String,
    pub size: u64,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// Kind 202's state. Anything else a peer sends reads as `Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Accept,
    Progress,
    Done,
    Cancel,
    Error,
}

impl FileState {
    pub fn word(self) -> &'static str {
        match self {
            FileState::Accept => "accept",
            FileState::Progress => "progress",
            FileState::Done => "done",
            FileState::Cancel => "cancel",
            FileState::Error => "error",
        }
    }

    pub fn from_word(w: &str) -> FileState {
        match w {
            "accept" => FileState::Accept,
            "progress" => FileState::Progress,
            "done" => FileState::Done,
            "cancel" => FileState::Cancel,
            _ => FileState::Error,
        }
    }
}

/// Kind 202.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileStatus {
    pub id: u32,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl FileStatus {
    pub fn new(id: u32, state: FileState) -> FileStatus {
        FileStatus { id, state: state.word().into(), received: None, message: None }
    }

    pub fn with_received(mut self, n: u64) -> FileStatus {
        self.received = Some(n);
        self
    }

    pub fn with_message(mut self, m: impl Into<String>) -> FileStatus {
        self.message = Some(m.into());
        self
    }

    pub fn state(&self) -> FileState {
        FileState::from_word(&self.state)
    }
}

/// A kind 201 payload.
pub fn encode_chunk(id: u32, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(CHUNK_HEADER + data.len());
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&offset.to_be_bytes());
    v.extend_from_slice(data);
    v
}

/// A kind 201 payload's id, offset and bytes; `None` when shorter than its header or carrying
/// more than `MAX_CHUNK`.
pub fn decode_chunk(p: &[u8]) -> Option<(u32, u64, &[u8])> {
    if p.len() < CHUNK_HEADER || p.len() - CHUNK_HEADER > MAX_CHUNK {
        return None;
    }
    let id = u32::from_be_bytes(p[0..4].try_into().ok()?);
    let offset = u64::from_be_bytes(p[4..12].try_into().ok()?);
    Some((id, offset, &p[CHUNK_HEADER..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_round_trip_and_caps_hold() {
        let p = encode_chunk(7, 1 << 33, b"abc");
        assert_eq!(&p[..12], &[0, 0, 0, 7, 0, 0, 0, 2, 0, 0, 0, 0]);
        assert_eq!(decode_chunk(&p), Some((7, 1 << 33, &b"abc"[..])));
        assert_eq!(decode_chunk(&p[..11]), None);
        assert!(decode_chunk(&encode_chunk(1, 0, &vec![0; MAX_CHUNK])).is_some());
        assert!(decode_chunk(&encode_chunk(1, 0, &vec![0; MAX_CHUNK + 1])).is_none());
    }

    #[test]
    fn statuses_and_offers_decode() {
        let s: FileStatus = serde_json::from_str(r#"{"id":3,"state":"progress","received":1048576}"#).unwrap();
        assert_eq!((s.state(), s.received), (FileState::Progress, Some(1 << 20)));
        let s: FileStatus = serde_json::from_str(r#"{"id":3,"state":"paused"}"#).unwrap();
        assert_eq!(s.state(), FileState::Error);
        assert_eq!(
            serde_json::to_string(&FileStatus::new(0, FileState::Cancel)).unwrap(),
            r#"{"id":0,"state":"cancel"}"#
        );
        let o: FileOffer =
            serde_json::from_str(r#"{"id":1,"name":"a.txt","size":5,"type":"public.plain-text"}"#).unwrap();
        assert_eq!(o.kind.as_deref(), Some("public.plain-text"));
        assert!(serde_json::from_str::<FileOffer>(r#"{"id":-1,"name":"a","size":5}"#).is_err());
        assert!(serde_json::from_str::<FileOffer>(r#"{"id":1,"name":"a"}"#).is_err());
    }
}
