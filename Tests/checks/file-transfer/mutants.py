"""FORK EXTENSION: mutants of file transfer's wire and rules (docs/file-transfer-plan.md): each copies
Sources/StreamProtocol, changes one place, compiles it with the check (main.swift) and expects the check to
fail. usage: mutants.py WORKTREE"""
import os, shutil, subprocess, sys, tempfile
WT = sys.argv[1]
HERE = os.path.dirname(os.path.abspath(__file__))
F = "FileTransfer.swift"
MUTANTS = [
    ("offer as 199", "StreamMessage.swift", "case fileOffer = 200", "case fileOffer = 199"),
    ("pick as 204", "StreamMessage.swift", "case filePick = 203", "case filePick = 204"),
    ("hello files never stored", "Compatibility.swift", "self.files = files", "self.files = nil"),
    ("generation 2", F, "public static let generation = 1", "public static let generation = 2"),
    ("takes nil", F, "(generation ?? 0) >= 1", "(generation ?? 1) >= 1"),
    ("advertised 1 while off", F, "allowed ? generation : 0", "generation"),
    ("4 GiB cap", F, "maxFileSize: UInt64 = 1 << 31", "maxFileSize: UInt64 = 1 << 32"),
    ("512 KiB chunks", F, "maxChunkData = 256 * 1024", "maxChunkData = 512 * 1024"),
    ("4 MiB window", F, "window: UInt64 = 2 << 20", "window: UInt64 = 4 << 20"),
    ("progress every 2 MiB", F, "progressEvery: UInt64 = 1 << 20", "progressEvery: UInt64 = 2 << 20"),
    ("an empty chunk decodes", F, "guard n > 0, n <= FileTransfer.maxChunkData", "guard n >= 0, n <= FileTransfer.maxChunkData"),
    ("an over-cap chunk decodes", F, "guard n > 0, n <= FileTransfer.maxChunkData", "guard n > 0"),
    ("offset little endian", F, "d.appendBigEndian(offset)", "d.append(contentsOf: withUnsafeBytes(of: offset) { Array($0) })"),
    ("unknown state accepted", F, "State(rawValue: state) ?? .error", "State(rawValue: state) ?? .accept"),
    ("backslash kept", F, '$0 == "/" || $0 == "\\\\"', '$0 == "/"'),
    ("no SafeText", F, "var s = SafeText.label(base, limit: 4096)", "var s = base"),
    ("leading dots kept", F, 'while let f = s.first, f == "." || f == " " { s.removeFirst() }', ''),
    ("Windows characters kept", F, '":*?\\"<>|".contains($0)', '"".contains($0)'),
    ("no byte limit", F, "guard name.utf8.count > limit else { return name }", "return name"),
    ("extension dropped", F, "if e.utf8.count <= 16 { stem = String(name[..<dot]); ext = e }", ""),
    ("unique from 3", F, "for n in UInt32(2)...9_999", "for n in UInt32(3)...9_999"),
    ("off accepted", F, "if !allowed { return", "if false { return"),
    ("busy accepted", F, "if busy { return", "if false { return"),
    ("over 2 GiB accepted", F, "if offer.size > FileTransfer.maxFileSize {", "if offer.size > FileTransfer.maxFileSize * 2 {"),
    ("no margin", F, "free < offer.size + FileTransfer.spaceMargin", "free < offer.size"),
    ("a gap taken", F, "guard offset == received else", "guard offset >= received else"),
    ("more than offered", F, "guard !overflow, end <= size else", "guard !overflow else"),
    ("empty chunk taken", F, "guard count > 0 else { return .fail(FileTransfer.Copy.damaged) }", ""),
    ("progress at every chunk", F, "if received - lastProgress >= FileTransfer.progressEvery {", "if true {"),
    ("the window ignored", F, "sent < size, sent - acked < FileTransfer.window", "sent < size"),
    ("a chunk before the accept", F, "guard accepted, sent < size", "guard sent < size"),
    ("progress past sent", F, "let r = status.received, r <= sent", "let r = status.received"),
    ("early done", F, "guard accepted, sent == size else { return .failed(nil) }", "guard accepted else { return .failed(nil) }"),
    ("acked goes back", F, "acked = max(acked, r)", "acked = r"),
    ("second accept fine", F, "guard !accepted else { return .failed(nil) }", ""),
]
caught = 0
for name, file, old, new in MUTANTS:
    with tempfile.TemporaryDirectory() as t:
        src = os.path.join(t, "StreamProtocol"); shutil.copytree(os.path.join(WT, "Sources/StreamProtocol"), src)
        path = os.path.join(src, file); text = open(path).read()
        if text.count(old) != 1:
            print(f"{name}: NOT APPLIED (pattern found {text.count(old)} times)"); continue
        open(path, "w").write(text.replace(old, new, 1))
        files = [os.path.join(src, f) for f in sorted(os.listdir(src)) if f.endswith(".swift")]
        exe = os.path.join(t, "check")
        c = subprocess.run(["swiftc", "-O", *files, os.path.join(HERE, "main.swift"), "-o", exe], capture_output=True, text=True)
        if c.returncode != 0:
            print(f"{name}: did not compile\n{c.stderr[:400]}"); continue
        r = subprocess.run([exe], capture_output=True, text=True, timeout=300)
        failed = [l for l in r.stdout.splitlines() if l.startswith("FAIL")]
        if r.returncode != 0:
            caught += 1
            print(f"{name}: caught ({failed[0][:100] if failed else f'exit status {r.returncode}'})")
        else:
            print(f"{name}: NOT CAUGHT")
print(f"mutants caught: {caught} of {len(MUTANTS)}")
sys.exit(0 if caught == len(MUTANTS) else 1)
