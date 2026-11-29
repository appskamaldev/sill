import Foundation
import UIKit
import UniformTypeIdentifiers
import StreamProtocol

/// FORK EXTENSION (appskamaldev/sill, not upstream): file transfer, this device's side (kinds 200–203;
/// FileTransfer.swift has the wire and the rules, docs/file-transfer-plan.md).
///
/// - Out: a file from the document picker or Photos is offered (200), sent in chunks (201) from `io`, a
///   utility queue, at most `FileTransfer.window` ahead of the host's last `progress`, one file at a time,
///   the rest waiting. The session's one door (SessionLink) carries them, behind whatever input went first.
/// - In: Get File from ‹host›… sends 203; the host's open dialog shows on the streamed screen, and each
///   file it offers is answered (free space checked first), written to `Documents/Received/‹name›.part`,
///   then renamed to a name no file has. The Files app shows the folder (UIFileSharingEnabled).
/// - A new connection (a move, a reconnect) or the session's end fails what is under way: the host drops
///   its side of it with its connection.
///
/// State lives on `io`; what the views show (`available`, `chip`, `picker`) is published on the main thread.
final class DeviceFiles: ObservableObject {
    /// What a person sees of the transfer under way, or the last one's outcome.
    struct Chip: Equatable {
        enum State: Equatable { case active, done, failed }
        var title: String
        var detail: String
        /// 0…1 while active.
        var fraction: Double
        var state: State
        /// A received file: Share offers it.
        var saved: URL?
        var outgoing: Bool
    }
    enum Picker: String, Identifiable { case document, photos; var id: String { rawValue } }

    /// The host's list says `files` 1 (this session's connection).
    @Published private(set) var available = false
    @Published private(set) var chip: Chip?
    /// The picker to show (the stream screen's sheet).
    @Published var picker: Picker?

    #if DEBUG
    private var testHookRan = false
    #endif
    /// Sends one message on the session's connection. Set by StreamClient.
    var send: ((StreamMessageKind, Data) -> Void)?
    /// The host's word: "Mac" or "PC". Main thread.
    var hostWord = "Mac"

    private let io = DispatchQueue(label: "sill.files", qos: .utility)
    private var connection: ObjectIdentifier?

    private struct Outgoing {
        var file: OutgoingFile
        let name: String
        let url: URL
        let handle: FileHandle
        /// A copy in the temporary folder, deleted once sent.
        let temporary: Bool
    }
    private struct Incoming {
        var file: IncomingFile
        let name: String
        let part: URL
        let final: URL
        let handle: FileHandle
    }
    private var outgoing: Outgoing?
    private var waiting: [(url: URL, temporary: Bool)] = []
    private var incoming: Incoming?
    private var nextID = FileTransfer.deviceFirstID
    private var word = "Mac"
    private var dismissal: DispatchWorkItem?
    /// "iPhone", "iPad" or "Mac" (Designed for iPad): the words the host shows of this device.
    private let deviceWord: String

    /// Main thread.
    init() {
        deviceWord = ProcessInfo.processInfo.isMacCatalystApp ? "Mac" : (UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone")
    }

    /// Documents/Received; on a Mac, ~/Downloads/‹app name› (the sandbox's Downloads entitlement).
    static var folder: URL {
        #if targetEnvironment(macCatalyst)
        // The real home, not the sandbox container's.
        let home = getpwuid(getuid()).flatMap { String(validatingUTF8: $0.pointee.pw_dir) } ?? NSHomeDirectory()
        return URL(fileURLWithPath: home, isDirectory: true).appendingPathComponent("Downloads", isDirectory: true)
            .appendingPathComponent(appName, isDirectory: true)
        #else
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("Received", isDirectory: true)
        #endif
    }

    /// Where a received file was saved, in the chip's words.
    static var savedWords: String {
        #if targetEnvironment(macCatalyst)
        "Saved to Downloads › \(appName)."
        #else
        FileTransfer.Copy.saved(appName)
        #endif
    }

    #if targetEnvironment(macCatalyst)
    /// Finder, with `file` selected (NSWorkspace, which Catalyst has but does not show to Swift); its folder if
    /// that fails.
    static func showInFinder(_ file: URL) {
        if let workspace = (NSClassFromString("NSWorkspace") as? NSObject.Type)?.value(forKey: "sharedWorkspace") as? NSObject {
            let select = NSSelectorFromString("activateFileViewerSelectingURLs:")
            if workspace.responds(to: select) {
                workspace.perform(select, with: [file] as NSArray)
                return
            }
        }
        UIApplication.shared.open(file.deletingLastPathComponent())
    }
    #endif

    /// The app's name as the Files app shows its folder.
    static var appName: String {
        (Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String) ?? "Sill"
    }

    // MARK: The session (main thread)

    /// A window list from `connection`: whether its host takes files. Another connection than the last
    /// one's ends what was under way.
    func listCame(from connection: ObjectIdentifier, files: Int?, hostWord: String) {
        self.hostWord = hostWord
        let on = FileTransfer.takes(files)
        if available != on { available = on }
        #if DEBUG
        // TEST ONLY: `-SillSendFile <path>` sends that file, `-SillGetFile 1` asks for one, once, at the first list
        // that takes files (against a synthetic loopback host: docs/BUILD-AND-RUN.md).
        if on, !testHookRan {
            testHookRan = true
            if let path = UserDefaults.standard.string(forKey: "SillSendFile"), !path.isEmpty { sendFiles([URL(fileURLWithPath: path)], temporary: false) }
            if UserDefaults.standard.bool(forKey: "SillGetFile") { getFile() }
        }
        #endif
        io.async {
            self.word = hostWord
            if self.connection != connection {
                if self.connection != nil { self.endAll(FileTransfer.Copy.connectionLost, tell: false) }
                self.connection = connection
            }
        }
    }

    /// The session ended.
    func sessionEnded() {
        if available { available = false }
        picker = nil
        io.async {
            self.endAll(FileTransfer.Copy.connectionLost, tell: false)
            self.connection = nil
        }
    }

    // MARK: Actions (main thread)

    func sendFiles(_ urls: [URL], temporary: Bool) {
        io.async {
            self.waiting.append(contentsOf: urls.map { ($0, temporary) })
            if self.outgoing == nil { self.startNext() }
        }
    }

    func getFile() {
        send?(.filePick, Wire.encode(FilePick()))
        show(Chip(title: "Choose on the \(hostWord)", detail: "The \(hostWord)’s open dialog is on its screen.", fraction: 0,
                  state: .active, saved: nil, outgoing: false), dismissAfter: 8)
    }

    func cancel() {
        io.async { self.endAll(FileTransfer.Copy.cancelled, tell: true) }
    }

    func dismissChip() {
        dismissal?.cancel()
        chip = nil
    }

    // MARK: Messages (network queue → io)

    func received(_ kind: StreamMessageKind, _ payload: Data) {
        io.async {
            switch kind {
            case .fileOffer:
                if let offer = Wire.decode(FileOffer.self, from: payload) { self.offered(offer) }
            case .fileChunk:
                if let chunk = FileChunk(decoding: payload) { self.took(chunk) }
                else if let inc = self.incoming { self.failIncoming(FileTransfer.Copy.damaged, id: inc.file.id, tell: true) }
            case .fileStatus:
                if let status = Wire.decode(FileStatus.self, from: payload) { self.statusCame(status) }
            default:
                break
            }
        }
    }

    // MARK: On io

    private func status(_ s: FileStatus) { send?(.fileStatus, Wire.encode(s)) }

    private func show(_ chip: Chip?, dismissAfter: TimeInterval? = nil) {
        DispatchQueue.main.async {
            self.dismissal?.cancel()
            self.chip = chip
            if let after = dismissAfter {
                let work = DispatchWorkItem { [weak self] in self?.chip = nil }
                self.dismissal = work
                DispatchQueue.main.asyncAfter(deadline: .now() + after, execute: work)
            }
        }
    }

    private func endAll(_ words: String, tell: Bool) {
        if let inc = incoming { failIncoming(words, id: inc.file.id, tell: tell) }
        if let out = outgoing {
            if tell { status(FileStatus(id: out.file.id, state: .cancel)) }
            finishOutgoing(failed: words)
        }
        for w in waiting where w.temporary { try? FileManager.default.removeItem(at: w.url) }
        waiting = []
    }

    private func startNext() {
        while outgoing == nil, !waiting.isEmpty {
            let next = waiting.removeFirst()
            let values = try? next.url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey, .contentTypeKey])
            guard values?.isRegularFile == true, let size = values?.fileSize, let handle = try? FileHandle(forReadingFrom: next.url) else {
                if next.temporary { try? FileManager.default.removeItem(at: next.url) }
                show(failedChip(FileTransfer.Copy.unreadable, outgoing: true), dismissAfter: 6)
                continue
            }
            let name = FileName.clean(next.url.lastPathComponent)
            guard UInt64(size) <= FileTransfer.maxFileSize else {
                try? handle.close()
                if next.temporary { try? FileManager.default.removeItem(at: next.url) }
                show(failedChip(FileTransfer.Copy.tooBig, outgoing: true), dismissAfter: 6)
                continue
            }
            let id = nextID
            nextID = nextID >= FileTransfer.hostFirstID - 1 ? FileTransfer.deviceFirstID : nextID + 1
            outgoing = Outgoing(file: OutgoingFile(id: id, size: UInt64(size)), name: name, url: next.url, handle: handle, temporary: next.temporary)
            send?(.fileOffer, Wire.encode(FileOffer(id: id, name: name, size: UInt64(size), type: values?.contentType?.identifier)))
            showProgress()
        }
    }

    private func showProgress() {
        if let out = outgoing {
            let f = out.file.size == 0 ? 1 : Double(out.file.acked) / Double(out.file.size)
            show(Chip(title: FileTransfer.Copy.sending(out.name), detail: "to the \(word)", fraction: f, state: .active, saved: nil, outgoing: true))
        } else if let inc = incoming {
            let f = inc.file.size == 0 ? 1 : Double(inc.file.received) / Double(inc.file.size)
            show(Chip(title: FileTransfer.Copy.receiving(inc.name), detail: "from the \(word)", fraction: f, state: .active, saved: nil, outgoing: false))
        }
    }

    private func failedChip(_ words: String, outgoing: Bool) -> Chip {
        Chip(title: outgoing ? FileTransfer.Copy.failed : "The file wasn’t received.", detail: words, fraction: 0, state: .failed, saved: nil, outgoing: outgoing)
    }

    private func pump() {
        guard var out = outgoing else { return }
        while let next = out.file.nextChunk {
            let data: Data
            do {
                try out.handle.seek(toOffset: next.offset)
                data = try out.handle.read(upToCount: next.length) ?? Data()
            } catch { data = Data() }
            guard data.count == next.length else {
                status(FileStatus(id: out.file.id, state: .cancel, message: FileTransfer.Copy.unreadable))
                outgoing = out
                finishOutgoing(failed: FileTransfer.Copy.unreadable)
                return
            }
            send?(.fileChunk, FileChunk(id: out.file.id, offset: next.offset, data: data).encoded())
            out.file.didSend(next.length)
        }
        outgoing = out
    }

    private func finishOutgoing(failed: String?) {
        guard let out = outgoing else { return }
        outgoing = nil
        try? out.handle.close()
        if out.temporary { try? FileManager.default.removeItem(at: out.url) }
        if let failed {
            show(failedChip(failed, outgoing: true), dismissAfter: 6)
        } else {
            show(Chip(title: "Sent \(out.name)", detail: FileTransfer.Copy.sent(word), fraction: 1, state: .done, saved: nil, outgoing: true),
                 dismissAfter: 4)
        }
        startNext()
    }

    private func statusCame(_ s: FileStatus) {
        if s.kind == .cancel, let inc = incoming, inc.file.id == s.id { failIncoming(FileTransfer.Copy.cancelled, id: s.id, tell: false); return }
        guard var out = outgoing, out.file.id == s.id else {
            // A pick closed without a choice, or refused.
            if s.id == 0, s.kind == .cancel || s.kind == .error {
                if s.kind == .error { show(failedChip(FileTransfer.Copy.shown(s.message), outgoing: false), dismissAfter: 6) }
                else { DispatchQueue.main.async { self.dismissChip() } }
            }
            return
        }
        let event = out.file.take(s)
        outgoing = out
        switch event {
        case .accepted: pump(); showProgress()
        case .progress: pump(); showProgress()
        case .done: finishOutgoing(failed: nil)
        case .cancelled: finishOutgoing(failed: FileTransfer.Copy.cancelled)
        case .failed(let m):
            if s.kind != .error { status(FileStatus(id: s.id, state: .cancel)) }
            finishOutgoing(failed: FileTransfer.Copy.shown(m))
        }
    }

    private func offered(_ offer: FileOffer) {
        let folder = Self.folder
        let free = (try? folder.deletingLastPathComponent()
            .resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?.volumeAvailableCapacityForImportantUsage
            .map { UInt64(max(0, $0)) }
        var answer = FileOfferAnswer.answer(offer, allowed: true, busy: incoming != nil, freeBytes: free, receiver: deviceWord)
        var made: Incoming?
        if answer.kind == .accept {
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                let fm = FileManager.default
                let name = FileName.unique(FileName.clean(offer.name), id: offer.id) {
                    fm.fileExists(atPath: folder.appendingPathComponent($0).path) || fm.fileExists(atPath: folder.appendingPathComponent($0 + ".part").path)
                }
                let part = folder.appendingPathComponent(name + ".part")
                guard fm.createFile(atPath: part.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
                made = Incoming(file: IncomingFile(id: offer.id, size: offer.size), name: name, part: part,
                                final: folder.appendingPathComponent(name), handle: try FileHandle(forWritingTo: part))
            } catch {
                answer = FileStatus(id: offer.id, state: .error, message: FileTransfer.Copy.unwritable)
            }
        }
        status(answer)
        guard let made else {
            show(failedChip(FileTransfer.Copy.shown(answer.message), outgoing: false), dismissAfter: 6)
            return
        }
        incoming = made
        showProgress()
        if made.file.isDone { finishIncoming() }
    }

    private func took(_ chunk: FileChunk) {
        guard var inc = incoming, inc.file.id == chunk.id else { return }
        switch inc.file.take(offset: chunk.offset, count: chunk.data.count) {
        case .fail(let words):
            failIncoming(words, id: chunk.id, tell: true)
        case .write(let progress, let done):
            do { try inc.handle.write(contentsOf: chunk.data) } catch {
                failIncoming(FileTransfer.Copy.unwritable, id: chunk.id, tell: true); return
            }
            incoming = inc
            if let progress {
                status(FileStatus(id: chunk.id, state: .progress, received: progress))
                showProgress()
            }
            if done { finishIncoming() }
        }
    }

    private func finishIncoming() {
        guard let inc = incoming else { return }
        incoming = nil
        do {
            try inc.handle.synchronize()
            try inc.handle.close()
            var final = inc.final
            if FileManager.default.fileExists(atPath: final.path) {
                let folder = Self.folder
                final = folder.appendingPathComponent(FileName.unique(inc.name, id: inc.file.id) {
                    FileManager.default.fileExists(atPath: folder.appendingPathComponent($0).path)
                })
            }
            try FileManager.default.moveItem(at: inc.part, to: final)
            status(FileStatus(id: inc.file.id, state: .done, received: inc.file.size))
            show(Chip(title: "Received \(final.lastPathComponent)", detail: Self.savedWords, fraction: 1,
                      state: .done, saved: final, outgoing: false), dismissAfter: 12)
        } catch {
            try? FileManager.default.removeItem(at: inc.part)
            status(FileStatus(id: inc.file.id, state: .error, message: FileTransfer.Copy.unwritable))
            show(failedChip(FileTransfer.Copy.unwritable, outgoing: false), dismissAfter: 6)
        }
    }

    private func failIncoming(_ words: String, id: UInt32, tell: Bool) {
        guard let inc = incoming else { return }
        incoming = nil
        try? inc.handle.close()
        try? FileManager.default.removeItem(at: inc.part)
        if tell { status(FileStatus(id: id, state: words == FileTransfer.Copy.cancelled ? .cancel : .error, message: words)) }
        show(failedChip(words, outgoing: false), dismissAfter: 6)
    }
}
