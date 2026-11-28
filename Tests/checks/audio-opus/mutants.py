"""Each mutant changes iOSClient/AudioDecoder.swift in one place and must fail the check (main.swift).
usage: mutants.py"""
import os, subprocess, sys
SP = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(SP, "..", "..", ".."))
OUT = os.path.join(ROOT, ".build", "checks", "audio-opus")
os.makedirs(OUT, exist_ok=True)
SRC = os.path.join(ROOT, "iOSClient/AudioDecoder.swift")
orig = open(SRC).read()
MUTANTS = {
    "O1 Opus not played": ('static let codecs = ["aac-eld", "opus"]', 'static let codecs = ["aac-eld"]'),
    "O2 any Opus packet size": ('if opus, !Self.opusFramesPerPacket.contains(framesPerPacket) { throw', 'if false { throw'),
    "O3 Apple's own priming kept": ("var prime = AudioConverterPrimeInfo(leadingFrames: 0, trailingFrames: 0)",
                                    "var prime = AudioConverterPrimeInfo(leadingFrames: 120, trailingFrames: 0)"),
    "O4 SILK's lengths for CELT": ("default: tenths = [25, 50, 100, 200][config % 4]", "default: tenths = [100, 200, 400, 600][config % 4]"),
    "O5 code 2 one frame": ("case 1, 2: count = 2", "case 1: count = 2\n        case 2: count = 1"),
    "O6 code 3's count ignored": ("count = Int(packet[packet.startIndex + 1] & 0x3F)", "count = 1"),
    "O7 no reset": ("        AudioConverterReset(converter)\n", ""),
}
caught = 0
for name, (old, new) in MUTANTS.items():
    if orig.count(old) != 1:
        print(f"{name}: NOT APPLIED (pattern found {orig.count(old)} times)"); continue
    path = os.path.join(OUT, "AudioDecoder.swift")
    open(path, "w").write(orig.replace(old, new))
    b = subprocess.run(["swiftc", "-O", path, os.path.join(SP, "main.swift"), "-o", os.path.join(OUT, "mutant")],
                       capture_output=True, text=True)
    if b.returncode != 0:
        print(f"{name}: DOES NOT COMPILE\n{b.stderr[:600]}"); continue
    r = subprocess.run([os.path.join(OUT, "mutant"), SP], capture_output=True, text=True, timeout=300)
    failed = [l[6:] for l in r.stdout.splitlines() if l.startswith("FAIL")]
    ok = r.returncode != 0
    caught += ok
    print(f"{'caught' if ok else 'MISSED'} {name}: {len(failed)} failing, e.g. {[f[:100] for f in failed[:2]]}")
print(f"{caught} of {len(MUTANTS)} mutants caught")
sys.exit(0 if caught == len(MUTANTS) else 1)
