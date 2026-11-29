import Foundation

// FORK EXTENSION: file transfer's wire and rules (docs/file-transfer-plan.md), against
// Sources/StreamProtocol compiled into this binary:
//   swiftc -O Sources/StreamProtocol/*.swift Tests/checks/file-transfer/main.swift -o check
var failures = 0
var checks = 0
func check(_ ok: Bool, _ what: @autoclosure () -> String, line: Int = #line) {
    checks += 1
    if !ok { failures += 1; print("FAIL (line \(line)): \(what())") }
}
let sorted = JSONEncoder(); sorted.outputFormatting = .sortedKeys
func json<T: Encodable>(_ x: T) -> String { String(decoding: try! sorted.encode(x), as: UTF8.self) }
func data(_ s: String) -> Data { Data(s.utf8) }

// MARK: - Kinds and negotiation
let kinds: [(StreamMessageKind, UInt8)] = [(.fileOffer, 200), (.fileChunk, 201), (.fileStatus, 202), (.filePick, 203)]
for (k, n) in kinds {
    check(k.rawValue == n && StreamMessageKind(rawValue: n) == k, "kind \(n)")
    check(FileTransfer.isFileKind(k), "\(n) is a file kind")
    let h = StreamMessage.parseHeader(StreamMessage(kind: k, timestamp: 1, isKeyframe: false, payload: Data([1, 2])).serialized())
    check(h?.kind == k && h?.payloadLength == 2, "a kind \(n) header parses")
}
check(StreamMessageKind(rawValue: 204) == nil && StreamMessageKind(rawValue: 199) == nil, "204 and 199 are not this build's")
check(!FileTransfer.isFileKind(.clipboard) && !FileTransfer.isFileKind(.unknown), "other kinds are not file kinds")
check(FileTransfer.generation == 1, "generation 1")
check(!FileTransfer.takes(nil) && !FileTransfer.takes(0) && FileTransfer.takes(1) && FileTransfer.takes(2), "takes")
check(FileTransfer.advertised(allowed: true) == 1 && FileTransfer.advertised(allowed: false) == 0, "advertised")
check(json(Hello(files: 1)) == #"{"files":1}"#, "hello files: \(json(Hello(files: 1)))")
var list = WindowList(macName: "Mac", windows: [], active: .none)
check(!json(list).contains("files"), "a list without files")
list.files = 1
check(json(list).contains(#""files":1"#), "a list with files 1")
check(Wire.decode(WindowList.self, from: data(#"{"macName":"M","windows":[],"active":{"none":{}},"files":1}"#))?.files == 1, "a list with files decodes")

// MARK: - Caps
check(FileTransfer.maxFileSize == 2_147_483_648, "2 GiB")
check(FileTransfer.maxChunkData == 262_144, "256 KiB")
check(FileTransfer.chunkHeaderLength == 12, "12-byte chunk header")
check(FileTransfer.window == 2_097_152, "2 MiB window")
check(FileTransfer.progressEvery == 1_048_576, "progress every 1 MiB")
check(FileTransfer.nameLimitBytes == 255, "255 bytes of name")
check(FileTransfer.chunkHeaderLength + FileTransfer.maxChunkData < StreamMessage.maxClientPayload, "a full chunk fits a device's message")
check(FileTransfer.chunkHeaderLength + FileTransfer.maxChunkData < StreamMessage.maxOtherHostPayload, "a full chunk fits a host's message")

// MARK: - JSON
let offer = FileOffer(id: 7, name: "a.txt", size: 12, type: "public.plain-text")
check(json(offer) == #"{"id":7,"name":"a.txt","size":12,"type":"public.plain-text"}"#, "offer: \(json(offer))")
check(json(FileOffer(id: 1, name: "x", size: 0)) == #"{"id":1,"name":"x","size":0}"#, "offer without type")
check(Wire.decode(FileOffer.self, from: Wire.encode(offer)) == offer, "offer round trip")
check(Wire.decode(FileOffer.self, from: data(#"{"id":1,"name":"x"}"#)) == nil, "an offer without size")
check(Wire.decode(FileOffer.self, from: data(#"{"id":-1,"name":"x","size":1}"#)) == nil, "a negative id")
check(Wire.decode(FileOffer.self, from: data(#"{"id":1,"name":"x","size":-5}"#)) == nil, "a negative size")
check(Wire.decode(FileOffer.self, from: data(#"{"id":4294967296,"name":"x","size":1}"#)) == nil, "an id over u32")
check(Wire.decode(FileOffer.self, from: data(#"{"id":1,"name":"x","size":1,"later":true}"#)) != nil, "a later field skipped")
let st = FileStatus(id: 3, state: .progress, received: 1_048_576)
check(json(st) == #"{"id":3,"received":1048576,"state":"progress"}"#, "status: \(json(st))")
check(json(FileStatus(id: 3, state: .accept)) == #"{"id":3,"state":"accept"}"#, "accept left bare")
for s in FileStatus.State.allCases {
    check(Wire.decode(FileStatus.self, from: Wire.encode(FileStatus(id: 1, state: s)))?.kind == s, "state \(s.rawValue) round trip")
}
check(FileStatus.State.allCases.map(\.rawValue) == ["accept", "progress", "done", "cancel", "error"], "the five states")
let weird = Wire.decode(FileStatus.self, from: data(#"{"id":1,"state":"paused"}"#))
check(weird != nil && weird?.kind == .error && weird?.state == "paused", "an unknown state decodes, counts as error")
check(Wire.decode(FileStatus.self, from: data(#"{"id":1,"state":"ACCEPT"}"#))?.kind == .error, "case matters")
check(Wire.decode(FileStatus.self, from: data(#"{"id":1}"#)) == nil, "a status without state")
check(json(FilePick()) == "{}", "pick is {}")
check(Wire.decode(FilePick.self, from: data(#"{"later":1}"#)) != nil, "a pick with a later field")

// MARK: - Chunks
let chunk = FileChunk(id: 0x01020304, offset: 0x1122334455667788, data: Data([0xAA, 0xBB]))
check(chunk.encoded() == Data([1, 2, 3, 4, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0xAA, 0xBB]), "chunk layout")
check(FileChunk(decoding: chunk.encoded()) == chunk, "chunk round trip")
check(FileChunk(decoding: Data(count: 12)) == nil, "a chunk without data")
check(FileChunk(decoding: Data(count: 5)) == nil, "a short chunk")
check(FileChunk(decoding: Data()) == nil, "an empty payload")
check(FileChunk(decoding: Data(count: 12 + FileTransfer.maxChunkData)) != nil, "a full chunk")
check(FileChunk(decoding: Data(count: 13 + FileTransfer.maxChunkData)) == nil, "an over-cap chunk")
let sliced = (Data([9, 9]) + chunk.encoded()).dropFirst(2)
check(FileChunk(decoding: Data(sliced)) == chunk && FileChunk(decoding: sliced) == chunk, "a chunk from a slice")

// MARK: - Names
func clean(_ s: String, _ want: String, line: Int = #line) {
    let got = FileName.clean(s)
    check(got == want, "clean(\(s.debugDescription)) = \(got.debugDescription), want \(want.debugDescription)", line: line)
}
clean("report.pdf", "report.pdf")
clean("../../etc/passwd", "passwd")
clean("..\\..\\Windows\\System32\\cmd.exe", "cmd.exe")
clean("/abs/path/", "file")
clean("..", "file")
clean(".", "file")
clean("", "file")
clean("   ", "file")
clean(".bashrc", "bashrc")
clean("...hidden.txt", "hidden.txt")
clean("name. . .", "name")
clean("a:b*c?d\"e<f>g|h.txt", "a_b_c_d_e_f_g_h.txt")
clean("line\nbreak.txt", "line break.txt")
clean("evil\u{202E}txt.exe", "eviltxt.exe")
clean("\u{0}\u{7}nul.txt", "nul.txt")
clean("zero\u{200B}width.txt", "zerowidth.txt")
clean("tab\tname.txt", "tab name.txt")
clean("photo é 🇸🇩.heic", "photo é 🇸🇩.heic")
clean("C:\\Users\\me\\a.txt", "a.txt")
clean("C:a.txt", "C_a.txt")
let long = String(repeating: "a", count: 300) + ".txt"
let cut = FileName.clean(long)
check(cut.utf8.count == 255 && cut.hasSuffix(".txt"), "a long name keeps .txt within 255 bytes: \(cut.utf8.count)")
let wide = String(repeating: "é", count: 200) + ".jpeg"
let cutWide = FileName.clean(wide)
check(cutWide.utf8.count <= 255 && cutWide.hasSuffix(".jpeg") && cutWide.utf8.count >= 250, "a long two-byte name: \(cutWide.utf8.count)")
let longExt = "a." + String(repeating: "x", count: 300)
check(FileName.clean(longExt).utf8.count <= 255, "a long extension is cut too")
let emoji = String(repeating: "👨‍👩‍👧", count: 40)
check(FileName.clean(emoji).utf8.count <= 255 && !FileName.clean(emoji).isEmpty, "emoji cut within the limit (SafeText drops the joiners)")
for hostile in ["/", "\\", "a/../b", "\u{2028}", "x/\u{202E}", String(repeating: "/", count: 1000)] {
    let c = FileName.clean(hostile)
    check(!c.contains("/") && !c.contains("\\") && !c.isEmpty && c != "." && c != ".." && !c.hasPrefix("."), "hostile \(hostile.debugDescription) -> \(c.debugDescription)")
}
var taken: Set<String> = ["a.txt", "a (2).txt", "b", "x.tar.gz"]
check(FileName.unique("c.txt") { taken.contains($0) } == "c.txt", "a free name kept")
check(FileName.unique("a.txt") { taken.contains($0) } == "a (3).txt", "a (3).txt")
check(FileName.unique("b") { taken.contains($0) } == "b (2)", "no extension")
check(FileName.unique("x.tar.gz") { taken.contains($0) } == "x.tar (2).gz", "the last extension")
let full = String(repeating: "z", count: 251) + ".txt"
taken = [full]
let u = FileName.unique(full) { taken.contains($0) }
check(u.utf8.count <= 255 && u.hasSuffix(" (2).txt"), "unique stays in 255 bytes: \(u)")
check(FileName.unique("q") { _ in true } == "q (9)" || FileName.unique("q", id: 9) { _ in true }.hasPrefix("q"), "all taken falls back")
check(FileName.unique("q", id: 42) { _ in true } == "q (42)", "all taken: the id")

// MARK: - The offer's answer
func ans(_ size: UInt64, allowed: Bool = true, busy: Bool = false, free: UInt64? = nil) -> FileStatus {
    FileOfferAnswer.answer(FileOffer(id: 5, name: "n", size: size), allowed: allowed, busy: busy, freeBytes: free, receiver: "Mac")
}
check(ans(10).kind == .accept && ans(10).id == 5 && ans(10).message == nil, "accepted")
check(ans(FileTransfer.maxFileSize).kind == .accept, "2 GiB exactly")
check(ans(FileTransfer.maxFileSize + 1).kind == .error && ans(FileTransfer.maxFileSize + 1).message == FileTransfer.Copy.tooBig, "over 2 GiB")
check(ans(10, allowed: false).message == "File transfer is turned off on the Mac.", "off")
check(ans(10, busy: true).message == FileTransfer.Copy.busy, "busy")
check(ans(10, free: 10).message == "There isn’t enough free space on the Mac.", "no space")
check(ans(10, free: 10 + FileTransfer.spaceMargin).kind == .accept, "just enough space")
check(ans(10, free: 9 + FileTransfer.spaceMargin).kind == .error, "a byte short")
check(ans(UInt64.max, free: 1 << 40).kind == .error, "huge size never overflows")
check(ans(0).kind == .accept, "an empty file")

// MARK: - Receiving
var inc = IncomingFile(id: 1, size: 3 * 1_048_576 + 5)
let mib = 1_048_576
var steps: [IncomingFile.Step] = []
for i in 0..<12 { steps.append(inc.take(offset: UInt64(i * 262_144), count: 262_144)) }
check(steps[3] == .write(progress: 1_048_576, done: false), "progress at 1 MiB: \(steps[3])")
check(steps[2] == .write(progress: nil, done: false), "none before")
check(steps[7] == .write(progress: 2_097_152, done: false) && steps[11] == .write(progress: 3_145_728, done: false), "every MiB")
check(inc.take(offset: UInt64(3 * mib), count: 5) == .write(progress: nil, done: true) && inc.isDone, "done at the last byte")
var gap = IncomingFile(id: 1, size: 100)
check(gap.take(offset: 10, count: 10) == .fail(FileTransfer.Copy.damaged), "a gap")
var over = IncomingFile(id: 1, size: 100)
_ = over.take(offset: 0, count: 50)
check(over.take(offset: 40, count: 10) == .fail(FileTransfer.Copy.damaged), "an overlap")
var more = IncomingFile(id: 1, size: 100)
check(more.take(offset: 0, count: 101) == .fail(FileTransfer.Copy.damaged), "more than offered")
var zero = IncomingFile(id: 1, size: 100)
check(zero.take(offset: 0, count: 0) == .fail(FileTransfer.Copy.damaged), "an empty chunk")
check(IncomingFile(id: 1, size: 0).isDone, "an empty file is done at once")
var edge = IncomingFile(id: 1, size: UInt64.max)
_ = edge.take(offset: 0, count: 10)
check(edge.take(offset: 10, count: 1) == .write(progress: nil, done: false), "no overflow")

// MARK: - Sending
var out = OutgoingFile(id: 2, size: 5 * UInt64(mib))
check(out.nextChunk == nil, "nothing before the accept")
check(out.take(FileStatus(id: 2, state: .progress, received: 0)) == .failed(nil), "progress before the accept")
check(out.take(FileStatus(id: 2, state: .accept)) == .accepted, "accept")
check(out.take(FileStatus(id: 2, state: .accept)) == .failed(nil), "a second accept")
var n = 0
while let c = out.nextChunk { check(c.offset == out.sent && c.length == FileTransfer.maxChunkData, "chunk \(n)"); out.didSend(c.length); n += 1 }
check(n == 8 && out.sent == 2 * UInt64(mib), "the window stops at 2 MiB: \(n)")
check(out.take(FileStatus(id: 2, state: .progress, received: 3 * UInt64(mib))) == .failed(nil), "progress past what was sent")
check(out.take(FileStatus(id: 2, state: .progress, received: UInt64(mib))) == .progress(UInt64(mib)), "progress")
check(out.nextChunk?.offset == 2 * UInt64(mib), "the window opens")
check(out.take(FileStatus(id: 2, state: .progress, received: 10)) == .progress(UInt64(mib)), "an older progress never goes back")
check(out.take(FileStatus(id: 2, state: .done)) == .failed(nil), "done before everything went")
check(out.take(FileStatus(id: 2, state: .cancel)) == .cancelled, "cancel")
var tail = OutgoingFile(id: 3, size: 300_000)
_ = tail.take(FileStatus(id: 3, state: .accept))
tail.didSend(tail.nextChunk!.length)
check(tail.nextChunk?.length == 300_000 - 262_144, "the last chunk is the rest")
tail.didSend(tail.nextChunk!.length)
check(tail.nextChunk == nil && tail.take(FileStatus(id: 3, state: .done)) == .done, "done")
var refused = OutgoingFile(id: 4, size: 1)
check(refused.take(FileStatus(id: 4, state: .error, message: "no")) == .failed("no"), "a refusal with words")
var empty = OutgoingFile(id: 5, size: 0)
_ = empty.take(FileStatus(id: 5, state: .accept))
check(empty.nextChunk == nil && empty.take(FileStatus(id: 5, state: .done)) == .done, "an empty file")
check(FileTransfer.Copy.shown(nil) == FileTransfer.Copy.failed && FileTransfer.Copy.shown("a\nb") == "a b", "shown")
check(FileTransfer.Copy.shown(String(repeating: "x", count: 500)).count == 160, "shown is cut")
check(FileTransfer.Copy.sendFile("PC") == "Send File to PC…" && FileTransfer.Copy.getFile("Mac") == "Get File from Mac…", "menu words")

// MARK: - A model: a sender and a receiver
struct RNG { var s: UInt64; mutating func next() -> UInt64 { s = s &* 6364136223846793005 &+ 1442695040888963407; return s >> 33 } }
var rng = RNG(s: 7)
for run in 0..<2_000 {
    let size = rng.next() % 4 == 0 ? rng.next() % 10 : rng.next() % (6 * UInt64(mib))
    var s = OutgoingFile(id: UInt32(run), size: size)
    var r = IncomingFile(id: UInt32(run), size: size)
    var wire: [(UInt64, Int)] = []
    var statuses: [FileStatus] = [FileStatus(id: s.id, state: .accept)]
    if r.isDone { statuses.append(FileStatus(id: s.id, state: .done)) }
    var finished = false, steps = 0
    while !finished && steps < 100_000 {
        steps += 1
        if !statuses.isEmpty && (wire.isEmpty || rng.next() % 2 == 0) {
            let ev = s.take(statuses.removeFirst())
            if ev == .done { finished = true }
            if case .failed = ev { check(false, "run \(run): \(ev)"); break }
        } else if let c = wire.first, rng.next() % 3 != 0 {
            wire.removeFirst()
            switch r.take(offset: c.0, count: c.1) {
            case .write(let p, let done):
                if let p { statuses.append(FileStatus(id: s.id, state: .progress, received: p)) }
                if done { statuses.append(FileStatus(id: s.id, state: .done)) }
            case .fail(let m): check(false, "run \(run): \(m)")
            }
        } else if let c = s.nextChunk {
            check(c.offset + UInt64(c.length) - s.acked <= FileTransfer.window, "run \(run): the window")
            wire.append((c.offset, c.length)); s.didSend(c.length)
        } else if wire.isEmpty && statuses.isEmpty { check(false, "run \(run): stuck at \(s.sent) of \(size)"); break }
    }
    check(finished && r.received == size, "run \(run) finished")
}

print("\(checks) checks, \(failures) failed")
exit(failures == 0 ? 0 : 1)
