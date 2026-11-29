import Foundation
import Network
import StreamProtocol

/// FORK EXTENSION (appskamaldev/sill, not upstream): file transfer on the host, kinds 200–203
/// (FileTransfer.swift has the wire and the rules; docs/file-transfer-plan.md).
///
/// - In: a device's offer is answered (FileOfferAnswer: "Allow file transfer" off or the Mac locked,
///   one already coming in, over 2 GiB, no space), then its chunks are written to
///   `~/Downloads/Bridge/<name>.part`, which carries `com.apple.quarantine`, and renamed to a name no file
///   has (FileName.unique) at its last byte, after an fsync. Its `.part` goes on a cancel, an error or
///   the device leaving. Never opened, never run; the log says its name and size only.
/// - Out: a device's pick (kind 203) shows the open dialog (`pickFiles`, Sill.app's NSOpenPanel; the
///   CLI has none and answers `cancel`), and each chosen file goes to that device in turn, its chunks
///   behind the frames (StreamServer.sendFileChunk) and at most `FileTransfer.window` unacknowledged.
///
/// Every piece of state lives on `io`, a utility queue of its own; the server's network queue only
/// hands messages over. TEST ONLY: on a synthetic host, files go to `SILL_TEST_FILES_DIR` (else a
/// folder in the temporary directory, never Downloads), and a pick takes the paths in
/// `SILL_TEST_FILE_PICK` (colon-separated) without a dialog.
package final class HostFileTransfer: @unchecked Sendable {
    private let server: StreamServer
    private let io = DispatchQueue(label: "sill.files", qos: .utility)
    private let synthetic: Bool
    private let lock = NSLock()
    private var allowedValue: Bool
    /// The open dialog: called on the main thread with what to do with the chosen files (none: closed).
    /// Sill.app sets it; nil answers every pick with `cancel`.
    package var pickFiles: (@MainActor (@escaping @Sendable ([URL]) -> Void) -> Void)?

    private struct Incoming {
        var file: IncomingFile
        let name: String
        let part: URL
        let handle: FileHandle
    }
    private struct Outgoing {
        var file: OutgoingFile
        let name: String
        let handle: FileHandle
        var inFlight = false
    }
    private struct Peer {
        let connection: NWConnection
        var incoming: Incoming?
        var outgoing: Outgoing?
        var queue: [URL] = []
        var nextID = FileTransfer.hostFirstID
    }
    private var peers: [ObjectIdentifier: Peer] = [:]
    private var picking = false

    init(server: StreamServer, allowed: Bool, synthetic: Bool) {
        self.server = server
        self.allowedValue = allowed
        self.synthetic = synthetic
        server.onFileMessage = { [weak self] message, connection in self?.received(message, from: connection) }
        server.onFileClientGone = { [weak self] connection in self?.gone(connection) }
    }

    /// "Allow file transfer". Returns whether it changed (the lists then say `files` again). Off ends
    /// what is under way.
    @discardableResult
    package func setAllowed(_ on: Bool) -> Bool {
        let changed: Bool = lock.withLock { let c = allowedValue != on; allowedValue = on; return c }
        if changed && !on { io.async { for id in self.peers.keys { self.endAll(id, saying: FileTransfer.Copy.turnedOff("Mac")) } } }
        return changed
    }

    package var allowed: Bool { lock.withLock { allowedValue } }
    /// What the window list says (`WindowList.files`).
    package var advertised: Int { FileTransfer.advertised(allowed: allowed) }

    /// Where files land: ~/Downloads/Bridge.
    private lazy var folder: URL = {
        if synthetic {
            if let dir = ProcessInfo.processInfo.environment["SILL_TEST_FILES_DIR"], !dir.isEmpty { return URL(fileURLWithPath: dir) }
            return FileManager.default.temporaryDirectory.appendingPathComponent("sill-files-test")
        }
        let downloads = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads")
        return downloads.appendingPathComponent("Bridge")   // FORK EXTENSION: the fork's name (Kamal, 2026-11-29)
    }()

    // MARK: Messages (any thread → io)

    private func received(_ message: StreamMessage, from connection: NWConnection) {
        io.async { [self] in
            let id = ObjectIdentifier(connection)
            if peers[id] == nil { peers[id] = Peer(connection: connection) }
            switch message.kind {
            case .fileOffer:
                guard let offer = Wire.decode(FileOffer.self, from: message.payload) else { return }
                offered(offer, peer: id)
            case .fileChunk:
                guard let chunk = FileChunk(decoding: message.payload) else {
                    if let inc = peers[id]?.incoming { failIncoming(id, saying: FileTransfer.Copy.damaged, fileID: inc.file.id) }
                    return
                }
                took(chunk, peer: id)
            case .fileStatus:
                guard let status = Wire.decode(FileStatus.self, from: message.payload) else { return }
                statusCame(status, peer: id)
            case .filePick:
                pick(for: id)
            default:
                break
            }
        }
    }

    private func gone(_ connection: NWConnection) {
        io.async { [self] in
            let id = ObjectIdentifier(connection)
            guard peers[id] != nil else { return }
            endAll(id, saying: nil)
            peers[id] = nil
        }
    }

    private func status(_ s: FileStatus, to id: ObjectIdentifier) {
        guard let c = peers[id]?.connection else { return }
        server.send(StreamMessage(kind: .fileStatus, timestamp: Date().timeIntervalSince1970, isKeyframe: false, payload: Wire.encode(s)), to: c)
    }

    /// Ends both directions for a peer: the `.part` deleted, the queue dropped. `saying` nil: no
    /// message (the device left).
    private func endAll(_ id: ObjectIdentifier, saying: String?) {
        if let inc = peers[id]?.incoming { failIncoming(id, saying: saying, fileID: inc.file.id) }
        if let out = peers[id]?.outgoing {
            try? out.handle.close()
            peers[id]?.outgoing = nil
            if let saying { status(FileStatus(id: out.file.id, state: .cancel, message: saying), to: id) }
        }
        peers[id]?.queue = []
    }

    // MARK: In

    private func offered(_ offer: FileOffer, peer id: ObjectIdentifier) {
        let free = (try? folder.deletingLastPathComponent().resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?
            .volumeAvailableCapacityForImportantUsage.map { UInt64(max(0, $0)) }
        var answer = FileOfferAnswer.answer(offer, allowed: allowed && !server.lockGate.locked, busy: peers[id]?.incoming != nil,
                                            freeBytes: free, receiver: "Mac")
        var incoming: Incoming?
        if answer.kind == .accept {
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                let name = FileName.unique(FileName.clean(offer.name), id: offer.id) { self.exists($0) }
                let part = folder.appendingPathComponent(name + ".part")
                guard FileManager.default.createFile(atPath: part.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
                quarantine(part)
                incoming = Incoming(file: IncomingFile(id: offer.id, size: offer.size), name: name, part: part,
                                    handle: try FileHandle(forWritingTo: part))
            } catch {
                answer = FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.unwritable)
            }
        }
        status(answer, to: id)
        guard let incoming else {
            print("Files: refused a file of \(offer.size) bytes: \(answer.message ?? "")")
            return
        }
        peers[id]?.incoming = incoming
        print("Files: receiving \(incoming.name), \(offer.size) bytes")
        if incoming.file.isDone { finishIncoming(id) }
    }

    private func exists(_ name: String) -> Bool {
        let fm = FileManager.default
        return fm.fileExists(atPath: folder.appendingPathComponent(name).path)
            || fm.fileExists(atPath: folder.appendingPathComponent(name + ".part").path)
    }

    private func took(_ chunk: FileChunk, peer id: ObjectIdentifier) {
        guard var inc = peers[id]?.incoming, inc.file.id == chunk.id else { return }   // after a cancel: dropped
        switch inc.file.take(offset: chunk.offset, count: chunk.data.count) {
        case .fail(let words):
            failIncoming(id, saying: words, fileID: chunk.id)
        case .write(let progress, let done):
            do { try inc.handle.write(contentsOf: chunk.data) } catch {
                failIncoming(id, saying: FileTransfer.Copy.unwritable, fileID: chunk.id); return
            }
            peers[id]?.incoming = inc
            if let progress { status(FileStatus(id: chunk.id, state: .progress, received: progress), to: id) }
            if done { finishIncoming(id) }
        }
    }

    private func finishIncoming(_ id: ObjectIdentifier) {
        guard let inc = peers[id]?.incoming else { return }
        peers[id]?.incoming = nil
        do {
            try inc.handle.synchronize()
            try inc.handle.close()
            // Another file may have taken the name meanwhile (made on the Mac): a free one then.
            var name = inc.name
            if FileManager.default.fileExists(atPath: folder.appendingPathComponent(name).path) {
                name = FileName.unique(name, id: inc.file.id) { self.exists($0) && $0 != inc.name }
            }
            try FileManager.default.moveItem(at: inc.part, to: folder.appendingPathComponent(name))
            status(FileStatus(id: inc.file.id, state: .done, received: inc.file.size), to: id)
            print("Files: received \(name), \(inc.file.size) bytes")
        } catch {
            try? FileManager.default.removeItem(at: inc.part)
            status(FileStatus(id: inc.file.id, state: .error, message: FileTransfer.Copy.unwritable), to: id)
            print("Files: could not save \(inc.name): \(error.localizedDescription)")
        }
    }

    /// `saying` nil: no status (the device cancelled it, or left).
    private func failIncoming(_ id: ObjectIdentifier, saying: String?, fileID: UInt32) {
        guard let inc = peers[id]?.incoming else { return }
        peers[id]?.incoming = nil
        try? inc.handle.close()
        try? FileManager.default.removeItem(at: inc.part)
        if let saying { status(FileStatus(id: fileID, state: .error, message: saying), to: id) }
        print("Files: \(inc.name) not received (\(saying ?? "cancelled or the device left"))")
    }

    /// Gatekeeper's mark, as a browser's download carries it: never opened without macOS asking.
    private func quarantine(_ url: URL) {
        let value = String(format: "0081;%08x;Sill;", Int(Date().timeIntervalSince1970))
        _ = value.withCString { v in setxattr(url.path, "com.apple.quarantine", v, strlen(v), 0, 0) }
    }

    // MARK: Statuses

    private func statusCame(_ s: FileStatus, peer id: ObjectIdentifier) {
        // A cancel names an incoming file first (FileTransfer.hostFirstID keeps the two apart).
        if s.kind == .cancel, let inc = peers[id]?.incoming, inc.file.id == s.id {
            failIncoming(id, saying: nil, fileID: s.id); return
        }
        guard var out = peers[id]?.outgoing, out.file.id == s.id else { return }
        let event = out.file.take(s)
        peers[id]?.outgoing = out
        switch event {
        case .accepted, .progress:
            pumpOutgoing(id)
        case .done:
            try? out.handle.close()
            peers[id]?.outgoing = nil
            print("Files: sent \(out.name), \(out.file.size) bytes")
            startNext(id)
        case .cancelled, .failed:
            try? out.handle.close()
            peers[id]?.outgoing = nil
            print("Files: \(out.name) not sent (\(s.state))")
            if case .failed = event, s.kind != .error { status(FileStatus(id: s.id, state: .cancel), to: id) }
            startNext(id)
        }
    }

    // MARK: Out

    private func pick(for id: ObjectIdentifier) {
        guard allowed, !server.lockGate.locked else { status(FileStatus(id: 0, state: .error, message: FileTransfer.Copy.turnedOff("Mac")), to: id); return }
        guard !picking else { return }   // one dialog at a time: the open one serves this device too
        if synthetic {
            let paths = (ProcessInfo.processInfo.environment["SILL_TEST_FILE_PICK"] ?? "").split(separator: ":").map { URL(fileURLWithPath: String($0)) }
            chosen(paths, for: id)
            return
        }
        guard let pickFiles else { status(FileStatus(id: 0, state: .cancel), to: id); return }
        picking = true
        Task { @MainActor in
            pickFiles { urls in self.io.async { self.picking = false; self.chosen(urls, for: id) } }
        }
    }

    private func chosen(_ urls: [URL], for id: ObjectIdentifier) {
        guard peers[id] != nil else { return }
        guard !urls.isEmpty else { status(FileStatus(id: 0, state: .cancel), to: id); return }
        peers[id]?.queue.append(contentsOf: urls)
        if peers[id]?.outgoing == nil { startNext(id) }
    }

    private func startNext(_ id: ObjectIdentifier) {
        while peers[id]?.outgoing == nil, let url = peers[id]?.queue.first {
            peers[id]?.queue.removeFirst()
            let size = (try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]))
            guard size?.isRegularFile == true, let bytes = size?.fileSize, let handle = try? FileHandle(forReadingFrom: url) else {
                print("Files: could not read a chosen file"); continue
            }
            guard UInt64(bytes) <= FileTransfer.maxFileSize else { print("Files: a chosen file is over 2 GiB"); try? handle.close(); continue }
            guard let fileID = peers[id]?.nextID else { return }
            peers[id]?.nextID = fileID == UInt32.max ? FileTransfer.hostFirstID : fileID + 1
            let name = FileName.clean(url.lastPathComponent)
            peers[id]?.outgoing = Outgoing(file: OutgoingFile(id: fileID, size: UInt64(bytes)), name: name, handle: handle)
            let offer = FileOffer(id: fileID, name: name, size: UInt64(bytes), type: nil)
            if let c = peers[id]?.connection {
                server.send(StreamMessage(kind: .fileOffer, timestamp: Date().timeIntervalSince1970, isKeyframe: false, payload: Wire.encode(offer)), to: c)
            }
            print("Files: offering \(name), \(bytes) bytes")
        }
    }

    /// Sends the next chunk when the window has room and none is on its way.
    private func pumpOutgoing(_ id: ObjectIdentifier) {
        guard var out = peers[id]?.outgoing, !out.inFlight, let next = out.file.nextChunk, let c = peers[id]?.connection else { return }
        let data: Data
        do {
            try out.handle.seek(toOffset: next.offset)
            data = try out.handle.read(upToCount: next.length) ?? Data()
        } catch { data = Data() }
        guard data.count == next.length else {
            try? out.handle.close()
            peers[id]?.outgoing = nil
            status(FileStatus(id: out.file.id, state: .cancel, message: FileTransfer.Copy.unreadable), to: id)
            startNext(id)
            return
        }
        out.file.didSend(next.length)
        out.inFlight = true
        peers[id]?.outgoing = out
        let fileID = out.file.id
        let message = StreamMessage(kind: .fileChunk, timestamp: Date().timeIntervalSince1970, isKeyframe: false,
                                    payload: FileChunk(id: fileID, offset: next.offset, data: data).encoded())
        server.sendFileChunk(message.serialized(), to: c) { [weak self] in
            guard let self else { return }
            self.io.async {
                guard self.peers[id]?.outgoing?.file.id == fileID else { return }
                self.peers[id]?.outgoing?.inFlight = false
                self.pumpOutgoing(id)
            }
        }
    }
}
