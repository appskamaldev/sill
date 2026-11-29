import Foundation

// FORK EXTENSION (appskamaldev/sill, not upstream): file transfer both ways between a device and a
// host, kinds 200–203 (docs/file-transfer-plan.md, Kamal 2026-11-29). Additive only:
//
// • A device says it takes files with `Hello.files` 1; a host with `WindowList.files` 1 (0 while its
//   "Allow file transfer" is off, so the device hides its Files menu). Kinds 200–203 go only between
//   two peers that both said 1. An older peer never sees them, and would skip them as `.unknown`.
// • 200 fileOffer and 202 fileStatus are JSON (HostSettings.swift's rules: every optional field left
//   out when nil, never renamed or retyped); 201 fileChunk is binary (FileChunk); 203 filePick is `{}`.
// • The receiver never trusts an offer's name (FileName.clean) and never opens what it wrote.
//
// Pure: Foundation only (with SafeText), so it is checked on its own with swiftc
// (Tests/checks/file-transfer) and the Windows host is held to the same shapes by
// docs/file-transfer-vectors.json.
public enum FileTransfer {
    /// The generation both sides say: 1.
    public static let generation = 1
    /// The largest file offered or taken: 2 GiB.
    public static let maxFileSize: UInt64 = 1 << 31
    /// The most data in one kind 201: 256 KiB, so a device's chunk keeps well under the host's 1 MiB
    /// cap on a device's message (`StreamMessage.maxClientPayload`).
    public static let maxChunkData = 256 * 1024
    /// A chunk's own header: id (4) and offset (8), big endian.
    public static let chunkHeaderLength = 12
    /// The most a sender keeps unacknowledged: bytes sent less the receiver's last `progress.received`.
    public static let window: UInt64 = 2 << 20
    /// A receiver says `progress` each time this much more has been written.
    public static let progressEvery: UInt64 = 1 << 20
    /// The longest name kept, in bytes of UTF-8.
    public static let nameLimitBytes = 255
    /// Where each side numbers its sends from, so a `cancel`'s id names one file: a device from 1, a host
    /// from 0x8000_0001. A receiver that gets `cancel` first looks for an incoming file of that id, then
    /// for an outgoing one.
    public static let deviceFirstID: UInt32 = 1
    public static let hostFirstID: UInt32 = 0x8000_0001
    /// Free space a receiver keeps beyond the file's size before it accepts it.
    public static let spaceMargin: UInt64 = 64 << 20

    /// Whether a peer that said `generation` (its hello's or its list's `files`; nil from an older
    /// peer) takes kinds 200–203.
    public static func takes(_ generation: Int?) -> Bool { (generation ?? 0) >= 1 }

    /// What a host's list says: 1 while its "Allow file transfer" is on, 0 while it is off.
    public static func advertised(allowed: Bool) -> Int { allowed ? generation : 0 }

    /// Whether a kind is one of the four.
    public static func isFileKind(_ kind: StreamMessageKind) -> Bool {
        kind == .fileOffer || kind == .fileChunk || kind == .fileStatus || kind == .filePick
    }
}

/// Kind 200, either way: a file the sender is about to send. `id` is unique per sender per
/// connection; `name` is a basename the receiver cleans (FileName.clean); `size` at most
/// `FileTransfer.maxFileSize`; `type` a UTType identifier or MIME type, a hint only.
public struct FileOffer: Codable, Hashable, Sendable {
    public var id: UInt32
    public var name: String
    public var size: UInt64
    public var type: String?

    public init(id: UInt32, name: String, size: UInt64, type: String? = nil) {
        self.id = id; self.name = name; self.size = size; self.type = type
    }
}

/// Kind 202, either way: what happened to one file. The receiver answers an offer with `accept` or
/// `error`, says `progress` every `FileTransfer.progressEvery` bytes and `done` after the last byte
/// is on disk; either side may say `cancel`. A `filePick` the person closed without a choice is
/// answered with `cancel` and id 0.
public struct FileStatus: Codable, Hashable, Sendable {
    public enum State: String, Sendable, CaseIterable { case accept, progress, done, cancel, error }

    public var id: UInt32
    /// One of State's raw values on the wire; a string, so a later state decodes.
    public var state: String
    public var received: UInt64?
    /// Plain words for the person, from the side that refused or failed.
    public var message: String?

    public init(id: UInt32, state: State, received: UInt64? = nil, message: String? = nil) {
        self.id = id; self.state = state.rawValue; self.received = received; self.message = message
    }

    /// The state as this build reads it: one it does not know counts as `error`.
    public var kind: State { State(rawValue: state) ?? .error }
}

/// Kind 203, device → host: show the host's open dialog. `{}`; fields added later are optional.
public struct FilePick: Codable, Hashable, Sendable {
    public init() {}
}

/// Kind 201, either way, binary: id (u32 BE), offset (u64 BE), then at most
/// `FileTransfer.maxChunkData` bytes of the file.
public struct FileChunk: Equatable, Sendable {
    public var id: UInt32
    public var offset: UInt64
    public var data: Data

    public init(id: UInt32, offset: UInt64, data: Data) {
        self.id = id; self.offset = offset; self.data = data
    }

    public func encoded() -> Data {
        var d = Data(capacity: FileTransfer.chunkHeaderLength + data.count)
        d.appendBigEndian(id)
        d.appendBigEndian(offset)
        d.append(data)
        return d
    }

    /// Nil for a payload shorter than the header, with no data, or with more than the cap.
    public init?(decoding d: Data) {
        let n = d.count - FileTransfer.chunkHeaderLength
        guard n > 0, n <= FileTransfer.maxChunkData else { return nil }
        id = d.readBigEndian(UInt32.self, at: 0)
        offset = d.readBigEndian(UInt64.self, at: 4)
        data = d.subdata(in: (d.startIndex + FileTransfer.chunkHeaderLength)..<d.endIndex)
    }
}

/// The name a receiver writes, from whatever an offer said.
public enum FileName {
    /// What a name with nothing usable becomes.
    public static let fallback = "file"

    /// `raw` as a safe basename: only what follows its last "/" or "\"; SafeText's cleaning (control
    /// and format characters removed, every kind of whitespace one space); `: * ? " < > |` each "_"
    /// (no separator on the Mac, none Windows refuses); leading dots and spaces and trailing dots and
    /// spaces trimmed (no hidden file, no "..", nothing Windows drops); at most
    /// `FileTransfer.nameLimitBytes` of UTF-8, cut by characters before the extension so it stays.
    /// Empty becomes `fallback`.
    public static func clean(_ raw: String) -> String {
        let base = raw.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        var s = SafeText.label(base, limit: 4096)
        s = String(s.map { ":*?\"<>|".contains($0) ? "_" : $0 })
        while let f = s.first, f == "." || f == " " { s.removeFirst() }
        while let l = s.last, l == "." || l == " " { s.removeLast() }
        if s.isEmpty { return fallback }
        return fit(s)
    }

    /// `name` cut to the byte limit, the extension kept when it is short (at most 16 bytes).
    static func fit(_ name: String, limit: Int = FileTransfer.nameLimitBytes) -> String {
        guard name.utf8.count > limit else { return name }
        var stem = name, ext = ""
        if let dot = name.lastIndex(of: "."), dot != name.startIndex {
            let e = String(name[dot...])
            if e.utf8.count <= 16 { stem = String(name[..<dot]); ext = e }
        }
        while !stem.isEmpty, stem.utf8.count + ext.utf8.count > limit { stem.removeLast() }
        while let l = stem.last, l == " " || l == "." { stem.removeLast() }
        return stem.isEmpty ? String(ext.dropFirst()) : stem + ext
    }

    /// `name`, or the first of "stem (2).ext", "stem (3).ext"… that `taken` says is free; never one
    /// over the byte limit. After 9,999 tries, `name` with `id` before its extension.
    public static func unique(_ name: String, id: UInt32 = 0, taken: (String) -> Bool) -> String {
        guard taken(name) else { return name }
        var stem = name, ext = ""
        if let dot = name.lastIndex(of: "."), dot != name.startIndex {
            stem = String(name[..<dot]); ext = String(name[dot...])
        }
        func numbered(_ n: UInt32) -> String {
            let suffix = " (\(n))" + ext
            var s = stem
            while !s.isEmpty, s.utf8.count + suffix.utf8.count > FileTransfer.nameLimitBytes { s.removeLast() }
            return s + suffix
        }
        for n in UInt32(2)...9_999 {
            let candidate = numbered(n)
            if !taken(candidate) { return candidate }
        }
        return numbered(id)
    }
}

/// One file coming in, after its offer was accepted: where the next byte must start, when to say
/// `progress`, and when it is done. Pure.
public struct IncomingFile: Equatable, Sendable {
    public let id: UInt32
    public let size: UInt64
    public private(set) var received: UInt64 = 0
    private var lastProgress: UInt64 = 0

    public init(id: UInt32, size: UInt64) { self.id = id; self.size = size }

    public enum Step: Equatable, Sendable {
        /// Write the chunk; then say `progress` with this many bytes when set, and `done` when `done`.
        case write(progress: UInt64?, done: Bool)
        /// Stop: a gap, an overlap or more than was offered. Delete what was written, say `error`.
        case fail(String)
    }

    public var isDone: Bool { received == size }

    /// A chunk at `offset` of `count` bytes.
    public mutating func take(offset: UInt64, count: Int) -> Step {
        guard count > 0 else { return .fail(FileTransfer.Copy.damaged) }
        guard offset == received else { return .fail(FileTransfer.Copy.damaged) }
        let (end, overflow) = received.addingReportingOverflow(UInt64(count))
        guard !overflow, end <= size else { return .fail(FileTransfer.Copy.damaged) }
        received = end
        if received == size { return .write(progress: nil, done: true) }
        if received - lastProgress >= FileTransfer.progressEvery {
            lastProgress = received
            return .write(progress: received, done: false)
        }
        return .write(progress: nil, done: false)
    }
}

/// The receiver's answer to an offer. Pure.
public enum FileOfferAnswer {
    /// `accept`, or `error` with the reason: the switch off, one already coming in (the sender sends
    /// one at a time), over 2 GiB, or not enough free space (`freeBytes` nil: unknown, taken).
    public static func answer(_ offer: FileOffer, allowed: Bool, busy: Bool, freeBytes: UInt64?, receiver: String) -> FileStatus {
        if !allowed { return FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.turnedOff(receiver)) }
        if busy { return FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.busy) }
        if offer.size > FileTransfer.maxFileSize { return FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.tooBig) }
        if let free = freeBytes, free < offer.size + FileTransfer.spaceMargin {
            return FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.noSpace(receiver))
        }
        return FileStatus(id: offer.id, state: .accept)
    }
}

/// One file going out: how much went, how much the receiver said it has, and whether another chunk
/// may go. Pure.
public struct OutgoingFile: Equatable, Sendable {
    public let id: UInt32
    public let size: UInt64
    public private(set) var accepted = false
    public private(set) var sent: UInt64 = 0
    public private(set) var acked: UInt64 = 0

    public init(id: UInt32, size: UInt64) { self.id = id; self.size = size }

    /// What the next chunk holds: its offset and length; nil until accepted, once all is sent, or
    /// while the window is full.
    public var nextChunk: (offset: UInt64, length: Int)? {
        guard accepted, sent < size, sent - acked < FileTransfer.window else { return nil }
        return (sent, Int(min(UInt64(FileTransfer.maxChunkData), size - sent)))
    }

    /// The chunk `nextChunk` named went.
    public mutating func didSend(_ length: Int) { sent += UInt64(length) }

    public enum Event: Equatable, Sendable {
        case accepted, progress(UInt64), done, cancelled, failed(String?)
    }

    /// The receiver's status about this file. `progress` past what was sent, or `done` before all of
    /// it went, is a failure; a status before the accept other than its refusal too.
    public mutating func take(_ status: FileStatus) -> Event {
        switch status.kind {
        case .accept:
            guard !accepted else { return .failed(nil) }
            accepted = true
            return .accepted
        case .progress:
            guard accepted, let r = status.received, r <= sent else { return .failed(nil) }
            acked = max(acked, r)
            return .progress(acked)
        case .done:
            guard accepted, sent == size else { return .failed(nil) }
            acked = size
            return .done
        case .cancel:
            return .cancelled
        case .error:
            return .failed(status.message)
        }
    }
}

extension FileTransfer {
    /// Every word a person reads, on the device or in a status's `message`. The receiver's word is
    /// "Mac", "PC", "iPhone" or "iPad".
    public enum Copy {
        public static let tooBig = "Files larger than 2 GB can’t be sent."
        public static let busy = "Another file is still on its way. Try again when it’s done."
        public static let damaged = "The file didn’t arrive whole. Try sending it again."
        public static let cancelled = "Cancelled."
        public static let connectionLost = "The connection ended before the file was sent."
        public static let unreadable = "That file couldn’t be read."
        public static let unwritable = "The file couldn’t be saved."
        public static let failed = "The file couldn’t be sent."
        public static func turnedOff(_ receiver: String) -> String { "File transfer is turned off on the \(receiver)." }
        public static func noSpace(_ receiver: String) -> String { "There isn’t enough free space on the \(receiver)." }
        public static func sending(_ name: String) -> String { "Sending \(name)" }
        public static func receiving(_ name: String) -> String { "Receiving \(name)" }
        public static func sent(_ host: String) -> String { "Sent to the \(host)’s Downloads › Bridge." }
        public static func saved(_ app: String) -> String { "Saved to Files › \(app)." }
        public static func sendFile(_ host: String) -> String { "Send File to \(host)…" }
        public static let sendPhotos = "Send Photos…"
        public static func getFile(_ host: String) -> String { "Get File from \(host)…" }
        public static let menuTitle = "Files"

        /// What a peer's `message` reads as shown: one clean line of at most 160 characters, else
        /// `failed`.
        public static func shown(_ message: String?) -> String {
            let line = SafeText.label(message ?? "", limit: 160)
            return line.isEmpty ? failed : line
        }
    }
}
