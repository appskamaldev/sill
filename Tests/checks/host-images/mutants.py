"""Each mutant changes iOSClient/HostImage.swift in one place and must fail the check (main.swift).
usage: mutants.py"""
import os, subprocess, sys
SP = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(SP, "..", "..", ".."))
OUT = os.path.join(ROOT, ".build", "checks", "host-images")
os.makedirs(OUT, exist_ok=True)
SRC = os.path.join(ROOT, "iOSClient/HostImage.swift")
orig = open(SRC).read()
MUTANTS = {
    "I1 no size check": ("let size = pixelSize(source), fits(size, kind: kind) else { return nil }", "let size = pixelSize(source) else { return nil }"),
    "I2 the width alone": ("size.width <= kind.maxSide && size.height <= kind.maxSide", "size.width <= kind.maxSide"),
    "I3 the height alone": ("size.width <= kind.maxSide && size.height <= kind.maxSide", "size.height <= kind.maxSide"),
    "I4 the limit left out": ("size.width <= kind.maxSide && size.height <= kind.maxSide", "size.width < kind.maxSide && size.height < kind.maxSide"),
    "I5 a bigger thumbnail": ("case .thumbnail: return 1024", "case .thumbnail: return 4096"),
    "I6 a bigger icon": ("case .icon: return 512", "case .icon: return 1024"),
    "I7 a bigger cursor": ("case .cursor: return 256", "case .cursor: return 512"),
    "I8 no size taken": ("size.width > 0 && size.height > 0 && ", ""),
}
caught = 0
for name, (old, new) in MUTANTS.items():
    if orig.count(old) != 1:
        print(f"{name}: NOT APPLIED (pattern found {orig.count(old)} times)"); continue
    path = os.path.join(OUT, "HostImage.swift")
    open(path, "w").write(orig.replace(old, new))
    b = subprocess.run(["swiftc", "-O", path, os.path.join(SP, "main.swift"), "-o", os.path.join(OUT, "mutant")],
                       capture_output=True, text=True)
    if b.returncode != 0:
        print(f"{name}: DOES NOT COMPILE\n{b.stderr[:600]}"); continue
    r = subprocess.run([os.path.join(OUT, "mutant")], capture_output=True, text=True, timeout=120)
    failed = [l[6:] for l in r.stdout.splitlines() if l.startswith("FAIL")]
    ok = r.returncode != 0
    caught += ok
    print(f"{'caught' if ok else 'MISSED'} {name}: {len(failed)} failing, e.g. {[f[:100] for f in failed[:2]]}")
print(f"{caught} of {len(MUTANTS)} mutants caught")
sys.exit(0 if caught == len(MUTANTS) else 1)
