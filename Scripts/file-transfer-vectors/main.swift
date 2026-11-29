// FORK EXTENSION: writes docs/file-transfer-vectors.json, the golden vectors the Windows host's file
// transfer is tested against (docs/file-transfer-plan.md), in the style of windows/tools/vectors: every
// value comes from Sources/StreamProtocol, binary as hex, deterministic.
//   Scripts/file-transfer-vectors/run.sh
import Foundation

let outPath = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "docs/file-transfer-vectors.json"
func hex(_ d: Data) -> String { d.map { String(format: "%02x", $0) }.joined() }
func bits64(_ v: Double) -> String { String(format: "%016llx", v.bitPattern) }
let sorted: JSONEncoder = { let e = JSONEncoder(); e.outputFormatting = [.sortedKeys]; return e }()
func s(_ d: Data) -> String { String(decoding: d, as: UTF8.self) }

// Kinds and headers (JSON payloads with sorted keys, so the file is the same at every run; a peer may send any order).
let kinds: [[String: Any]] = [StreamMessageKind.fileOffer, .fileChunk, .fileStatus, .filePick].map { ["raw": Int($0.rawValue), "name": String(describing: $0)] }
var headers: [[String: Any]] = []
func header(_ name: String, _ kind: StreamMessageKind, _ ts: Double, _ payload: Data) {
    let m = StreamMessage(kind: kind, timestamp: ts, isKeyframe: false, payload: payload)
    headers.append(["name": name, "kind": Int(kind.rawValue), "timestampBits": bits64(ts), "keyframe": false, "payload": hex(payload), "serialized": hex(m.serialized())])
}
header("offer", .fileOffer, 1764230400.5, try! sorted.encode(FileOffer(id: 1, name: "a.txt", size: 3)))
header("chunk", .fileChunk, 1764230400.75, FileChunk(id: 1, offset: 0, data: Data("abc".utf8)).encoded())
header("status done", .fileStatus, 1764230401, try! sorted.encode(FileStatus(id: 1, state: .done, received: 3)))
header("pick", .filePick, 1764230402.25, Wire.encode(FilePick()))

// JSON encodes and decodes.
var encodes: [[String: Any]] = []
func enc<T: Encodable>(_ type: String, _ name: String, _ v: T) {
    // "json" is sorted too, so the file is the same at every run (JSONEncoder's own order varies).
    encodes.append(["type": type, "name": name, "json": s(try! sorted.encode(v)), "sorted": s(try! sorted.encode(v))])
}
enc("FileOffer", "with type", FileOffer(id: 7, name: "report.pdf", size: 1_048_577, type: "com.adobe.pdf"))
enc("FileOffer", "no type", FileOffer(id: 0x8000_0001, name: "photo é.heic", size: 0))
enc("FileOffer", "max", FileOffer(id: UInt32.max, name: "x", size: FileTransfer.maxFileSize))
for st in FileStatus.State.allCases { enc("FileStatus", st.rawValue, FileStatus(id: 3, state: st)) }
enc("FileStatus", "progress", FileStatus(id: 3, state: .progress, received: 2_097_152))
enc("FileStatus", "error with message", FileStatus(id: 3, state: .error, message: FileTransfer.Copy.tooBig))
enc("FileStatus", "pick closed", FileStatus(id: 0, state: .cancel))
enc("FilePick", "empty", FilePick())
var hello = Hello(appVersion: "1.0", protocol: 1, files: 1)
enc("Hello", "files", hello)
var list = WindowList(macName: "PC", windows: [], active: .desktop)
list.hostPlatform = "windows"; list.files = 1
enc("WindowList", "files on", list)
list.files = 0
enc("WindowList", "files off", list)

var decodes: [[String: Any]] = []
func dec<T: Codable>(_ t: T.Type, _ type: String, _ inputs: [String], kind: ((T) -> String)? = nil) {
    for input in inputs {
        var e: [String: Any] = ["type": type, "input": input]
        if let v = try? JSONDecoder().decode(t, from: Data(input.utf8)) {
            e["ok"] = true; e["sorted"] = s(try! sorted.encode(v))
            if let kind { e["state"] = kind(v) }
        } else { e["ok"] = false }
        decodes.append(e)
    }
}
dec(FileOffer.self, "FileOffer", [
    #"{"id":1,"name":"a","size":1}"#, #"{"id":1,"name":"a","size":1,"type":null}"#, #"{"id":1,"name":"a","size":1,"later":[1]}"#,
    #"{"id":1,"name":"a"}"#, #"{"id":-1,"name":"a","size":1}"#, #"{"id":4294967296,"name":"a","size":1}"#, #"{"id":1,"name":"a","size":-1}"#,
    #"{"id":1,"name":"a","size":18446744073709551615}"#, #"{"id":1,"name":"a","size":18446744073709551616}"#, #"{"id":1.0,"name":"a","size":2.0}"#,
    #"{"id":1.5,"name":"a","size":1}"#, #"{"id":"1","name":"a","size":1}"#, #"{"id":1,"name":5,"size":1}"#, #"{"id":1,"name":"a","size":1,"type":7}"#,
    #"[]"#, #"{}"#,
])
dec(FileStatus.self, "FileStatus", [
    #"{"id":1,"state":"accept"}"#, #"{"id":1,"state":"progress","received":1048576}"#, #"{"id":1,"state":"done"}"#,
    #"{"id":1,"state":"cancel","message":"x"}"#, #"{"id":1,"state":"error","message":"no"}"#, #"{"id":1,"state":"paused"}"#,
    #"{"id":1,"state":"ACCEPT"}"#, #"{"id":1,"state":""}"#, #"{"id":1}"#, #"{"state":"done"}"#, #"{"id":1,"state":3}"#,
    #"{"id":1,"state":"progress","received":-1}"#, #"{"id":1,"state":"done","message":null}"#,
], kind: { $0.kind.rawValue })
dec(FilePick.self, "FilePick", [#"{}"#, #"{"later":true}"#, #"[]"#, #"null"#])
dec(Hello.self, "Hello", [#"{"files":1}"#, #"{"files":2}"#, #"{"files":"1"}"#, #"{"files":null}"#, #"{"appVersion":"1.0"}"#])
dec(WindowList.self, "WindowList", [#"{"macName":"PC","windows":[],"active":{"desktop":{}},"files":1}"#,
                                    #"{"macName":"PC","windows":[],"active":{"desktop":{}},"files":true}"#])

// Chunks.
let chunkEncodes: [[String: Any]] = [
    FileChunk(id: 1, offset: 0, data: Data("abc".utf8)),
    FileChunk(id: 0x8000_0001, offset: 0x1_0000_0000, data: Data([0, 255])),
    FileChunk(id: UInt32.max, offset: UInt64.max, data: Data([7])),
].map { ["id": Int($0.id), "offset": String($0.offset), "data": hex($0.data), "encoded": hex($0.encoded())] }
var chunkDecodes: [[String: Any]] = []
for d in [Data(), Data(count: 11), Data(count: 12), Data([0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 9]),
          Data(count: 12 + FileTransfer.maxChunkData), Data(count: 13 + FileTransfer.maxChunkData)] {
    var e: [String: Any] = ["length": d.count]
    if d.count < 64 { e["bytes"] = hex(d) } else { e["zeros"] = true }
    if let c = FileChunk(decoding: d) { e["ok"] = true; e["id"] = Int(c.id); e["offset"] = String(c.offset); e["dataLength"] = c.data.count } else { e["ok"] = false }
    chunkDecodes.append(e)
}

// Names.
let rawNames = ["report.pdf", "../../etc/passwd", "..\\..\\Windows\\System32\\cmd.exe", "/abs/path/", "..", ".", "", "   ", ".bashrc",
                "...hidden.txt", "name. . .", "a:b*c?d\"e<f>g|h.txt", "line\nbreak.txt", "evil\u{202E}txt.exe", "\u{0}\u{7}nul.txt",
                "zero\u{200B}width.txt", "tab\tname.txt", "photo é 🇸🇩.heic", "C:\\Users\\me\\a.txt", "C:a.txt", "a\u{00A0}\u{3000}b.txt",
                "👨‍👩‍👧.png", "CON", "nul.txt", " lead and trail .txt ",
                String(repeating: "a", count: 300) + ".txt", String(repeating: "é", count: 200) + ".jpeg", "a." + String(repeating: "x", count: 300),
                String(repeating: "👨‍👩‍👧", count: 40), String(repeating: "/", count: 50)]
let names: [[String: Any]] = rawNames.map { ["raw": $0, "clean": FileName.clean($0), "cleanBytes": FileName.clean($0).utf8.count] }
func uniq(_ name: String, _ taken: [String], id: UInt32 = 0) -> [String: Any] {
    let set = Set(taken)
    return ["name": name, "taken": taken, "id": Int(id), "unique": FileName.unique(name, id: id) { set.contains($0) }]
}
let full = String(repeating: "z", count: 251) + ".txt"
let uniques = [uniq("c.txt", ["a.txt"]), uniq("a.txt", ["a.txt", "a (2).txt"]), uniq("b", ["b"]), uniq("x.tar.gz", ["x.tar.gz"]),
               uniq(".txt", [".txt"]), uniq(full, [full])]

// The offer's answer.
func answer(_ name: String, _ size: UInt64, allowed: Bool = true, busy: Bool = false, free: UInt64? = nil) -> [String: Any] {
    let a = FileOfferAnswer.answer(FileOffer(id: 5, name: "n", size: size), allowed: allowed, busy: busy, freeBytes: free, receiver: "PC")
    return ["name": name, "size": String(size), "allowed": allowed, "busy": busy, "freeBytes": free.map { String($0) as Any } ?? NSNull(),
            "status": s(try! sorted.encode(a))]
}
let answers = [answer("fine", 10), answer("2 GiB exactly", FileTransfer.maxFileSize), answer("over 2 GiB", FileTransfer.maxFileSize + 1),
               answer("off", 10, allowed: false), answer("busy", 10, busy: true), answer("no space", 10, free: 10),
               answer("just enough", 10, free: 10 + FileTransfer.spaceMargin), answer("a byte short", 10, free: 9 + FileTransfer.spaceMargin),
               answer("empty", 0)]

// A receiver's steps.
func steps(_ name: String, size: UInt64, _ chunks: [(UInt64, Int)]) -> [String: Any] {
    var f = IncomingFile(id: 1, size: size)
    let out: [[String: Any]] = chunks.map { c in
        switch f.take(offset: c.0, count: c.1) {
        case .write(let p, let done): return ["offset": String(c.0), "count": c.1, "step": "write", "progress": p.map { String($0) as Any } ?? NSNull(), "done": done]
        case .fail(let m): return ["offset": String(c.0), "count": c.1, "step": "fail", "message": m]
        }
    }
    return ["name": name, "size": String(size), "chunks": out]
}
let q = FileTransfer.maxChunkData
let receives = [
    steps("3 MiB and 5 bytes", size: 3 * 1_048_576 + 5, (0..<12).map { (UInt64($0 * q), q) } + [(UInt64(3 * 1_048_576), 5)]),
    steps("a gap", size: 100, [(10, 10)]),
    steps("an overlap", size: 100, [(0, 50), (40, 10)]),
    steps("more than offered", size: 100, [(0, 101)]),
    steps("an empty chunk", size: 100, [(0, 0)]),
    steps("odd sizes", size: 1_500_000, [(0, 262_144), (262_144, 1000), (263_144, 800_000), (1_063_144, 436_856)]),
]

// A sender's window.
var out = OutgoingFile(id: 2, size: 5 * 1_048_576)
_ = out.take(FileStatus(id: 2, state: .accept))
var firstWindow: [[String: Any]] = []
while let c = out.nextChunk { firstWindow.append(["offset": String(c.offset), "length": c.length]); out.didSend(c.length) }

let body: [String: Any] = [
    "_source": "FORK EXTENSION, NOT UPSTREAM: file transfer (docs/file-transfer-plan.md), written by Scripts/file-transfer-vectors/run.sh from Sources/StreamProtocol; do not edit",
    "caps": ["generation": FileTransfer.generation, "maxFileSize": String(FileTransfer.maxFileSize), "maxChunkData": FileTransfer.maxChunkData,
             "chunkHeaderLength": FileTransfer.chunkHeaderLength, "window": String(FileTransfer.window), "progressEvery": String(FileTransfer.progressEvery),
             "nameLimitBytes": FileTransfer.nameLimitBytes, "spaceMargin": String(FileTransfer.spaceMargin),
             "deviceFirstID": Int(FileTransfer.deviceFirstID), "hostFirstID": Int(FileTransfer.hostFirstID), "fallbackName": FileName.fallback],
    "kinds": kinds,
    "headers": headers,
    "json": ["encode": encodes, "decode": decodes],
    "chunk": ["encode": chunkEncodes, "decode": chunkDecodes],
    "names": ["clean": names, "unique": uniques],
    "offerAnswer": answers,
    "receive": receives,
    "sendFirstWindow": ["size": String(5 * 1_048_576), "chunks": firstWindow],
    "copy": ["tooBig": FileTransfer.Copy.tooBig, "busy": FileTransfer.Copy.busy, "damaged": FileTransfer.Copy.damaged,
             "turnedOffPC": FileTransfer.Copy.turnedOff("PC"), "noSpacePC": FileTransfer.Copy.noSpace("PC"), "unwritable": FileTransfer.Copy.unwritable,
             "unreadable": FileTransfer.Copy.unreadable],
]
let data = try! JSONSerialization.data(withJSONObject: body, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
try! (data + Data("\n".utf8)).write(to: URL(fileURLWithPath: outPath))
print("file-transfer-vectors: wrote \(outPath)")
