import Foundation

// FORK EXTENSION (appskamaldev/sill): the device's Opus decoder (iOSClient/AudioDecoder.swift), for a
// Windows host's sound. burst.opus (Ogg Opus made with ffmpeg's libopus: 1 s of 48 kHz stereo, 10 ms
// packets, silence but a 10 ms tone burst at frames 24000 to 24479) is read packet by packet, each
// decoded as kind 43's type 2 would carry it, and the burst found where it was made once the
// encoder's lookahead (OpusHead's pre-skip, the format's `primingFrames`) is dropped.

var checks = 0
var failures = 0
func check(_ ok: Bool, _ what: String) {
    checks += 1
    if !ok { failures += 1; print("FAIL: \(what)") }
}

/// The Ogg file's packets, in order (each page's segment table, laced packets joined).
func oggPackets(_ d: Data) -> [Data] {
    let b = [UInt8](d)
    var packets: [Data] = []
    var partial = Data()
    var i = 0
    while i + 27 <= b.count, b[i] == 0x4F, b[i + 1] == 0x67, b[i + 2] == 0x67, b[i + 3] == 0x53 {
        let segments = Int(b[i + 26])
        var at = i + 27 + segments
        for s in 0..<segments {
            let n = Int(b[i + 27 + s])
            partial.append(contentsOf: b[at..<(at + n)])
            at += n
            if n < 255 { packets.append(partial); partial = Data() }
        }
        i = at
    }
    return packets
}

let here = URL(fileURLWithPath: CommandLine.arguments[1])
let file = try! Data(contentsOf: here.appendingPathComponent("burst.opus"))
let all = oggPackets(file)
check(all.count > 100, "the fixture's packets (\(all.count))")
let head = [UInt8](all[0])
check(String(decoding: head.prefix(8), as: UTF8.self) == "OpusHead" && head[9] == 2, "OpusHead, stereo")
let preSkip = Int(head[10]) | Int(head[11]) << 8
check(String(decoding: [UInt8](all[1]).prefix(8), as: UTF8.self) == "OpusTags", "OpusTags")
let packets = Array(all.dropFirst(2))
check(packets.allSatisfy { $0.count <= 65_535 }, "each packet fits type 2's length")

guard let dec = try? AudioDecoder(codec: "opus", framesPerPacket: 480, cookie: Data()) else {
    print("FAIL: the Opus decoder"); print("\(checks + 1) checks, \(failures + 1) failed"); exit(1)
}
var left: [Float] = []
var right: [Float] = []
var short = 0
for p in packets {
    if let (l, r) = dec.decode(p), l.count == 480, r.count == 480 { left += l; right += r } else { short += 1 }
}
check(short == 0, "every packet decodes to 480 frames (\(short) did not)")
// The device drops `primingFrames` (here OpusHead's pre-skip) at a segment's start.
let l = Array(left.dropFirst(preSkip))
let r = Array(right.dropFirst(preSkip))
check(l.count >= 48_000, "a second of sound after the lookahead (\(l.count) frames, pre-skip \(preSkip))")
func onset(_ x: [Float]) -> Int? { x.firstIndex { abs($0) > 0.05 } }
func offset(_ x: [Float]) -> Int? { x.lastIndex { abs($0) > 0.05 } }
let lOn = onset(l), rOn = onset(r), lOff = offset(l)
check(lOn.map { abs($0 - 24_000) <= 8 } == true, "the burst starts at frame 24000 ±8 (left \(lOn.map(String.init) ?? "none"))")
check(rOn.map { abs($0 - 24_000) <= 8 } == true, "and on the right (\(rOn.map(String.init) ?? "none"))")
check(lOff.map { abs($0 - 24_479) <= 16 } == true, "the burst ends at frame 24479 ±16 (\(lOff.map(String.init) ?? "none"))")
let peak = l[24_000..<24_480].map { abs($0) }.max() ?? 0
check((0.35...0.65).contains(peak), "the burst's level, 0.5 (\(peak))")
check(l[0..<23_900].allSatisfy { abs($0) < 0.01 }, "silence before the burst")

// A new segment: a reset decoder decodes from the start exactly as a fresh one (no leading frames of
// its own trimmed after a reset either).
dec.reset()
var again: [Float] = []
for p in packets.prefix(60) { again += dec.decode(p)?.left ?? [] }
check(again == Array(left.prefix(60 * 480)), "after a reset, the same frames as a fresh decoder (\(again.count))")

// A gap: a reset decoder handed a packet from the middle still makes a packet's frames (the device
// drops it and fades the next in, as for AAC-ELD).
dec.reset()
check(dec.decode(packets[60])?.left.count == 480, "after a reset, a packet from the middle decodes to 480 frames")
check(dec.decode(packets[61])?.left.count == 480, "and the next")
check(dec.decode(Data()) == nil, "an empty packet decodes to nothing")

// What the decoder takes and refuses.
check(AudioDecoder.codecs.contains("opus") && AudioDecoder.codecs.contains("aac-eld"), "the decoder plays opus and aac-eld")
for n in [240, 480, 960] { check((try? AudioDecoder(codec: "opus", framesPerPacket: n, cookie: Data())) != nil, "Opus at \(n) frames a packet") }
for n in [0, 512, 1920] { check((try? AudioDecoder(codec: "opus", framesPerPacket: n, cookie: Data())) == nil, "Opus at \(n) frames refused") }
check((try? AudioDecoder(codec: "vorbis", framesPerPacket: 480, cookie: Data())) == nil, "an unknown codec refused")

print("\(checks) checks, \(failures) failed")
exit(failures == 0 ? 0 : 1)
