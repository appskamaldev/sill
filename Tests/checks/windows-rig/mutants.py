"""Each mutant changes iOSClient/WindowsRig.swift in one place and must fail the check (main.swift).
usage: mutants.py"""
import glob, os, re, subprocess, sys, tempfile
SP = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(SP, "..", "..", ".."))
OUT = os.path.join(ROOT, ".build", "checks", "windows-rig")
os.makedirs(OUT, exist_ok=True)
RIG = os.path.join(ROOT, "iOSClient/WindowsRig.swift")
MUTANTS = {
    "W1 remote input without the flag": ('flag && hostPlatform == "windows"', 'hostPlatform == "windows"'),
    "W2 remote input to any host": ('flag && hostPlatform == "windows"', 'flag'),
    "W4 the title alone": ("$0.title.localizedCaseInsensitiveContains(q) || $0.appName.localizedCaseInsensitiveContains(q)", "$0.title.localizedCaseInsensitiveContains(q)"),
    "W5 a scale of zero": ("v > 0, v.isFinite else { return nil }", "v >= 0, v.isFinite else { return nil }"),
    "W6 a command's case kept": ("let t = text.trimmingCharacters(in: .whitespaces).lowercased()", "let t = text.trimmingCharacters(in: .whitespaces)"),
    "W7 two names taken": ("        if byName.count > 1 { return nil }\n", ""),
    "W8 the port kept": ("if s.filter({ $0 == \":\" }).count == 1, let colon", "if false, let colon"),
    "W9 IPv6 brackets kept": ('if s.hasPrefix("["), let close', 'if false, let close'),
    "W10 the steps closer": ("static func windowsSequence(start: Double = 4, gap: Double = 1.5)", "static func windowsSequence(start: Double = 4, gap: Double = 1.0)"),
    "W11 the wheel the wrong way": ("let scrollStep: Double = -0.05", "let scrollStep: Double = 0.05"),
}
def build(old, new):
    t = tempfile.mkdtemp(dir=OUT)
    for f in glob.glob(os.path.join(ROOT, "Sources/StreamProtocol/*.swift")):
        open(os.path.join(t, os.path.basename(f)), "w").write(open(f).read())
    for f in ["iOSClient/KeyChords.swift", "iOSClient/TextComposition.swift", "iOSClient/HostKeys.swift", "iOSClient/WindowsRig.swift"]:
        p = os.path.join(ROOT, f)
        s = open(p).read()
        if p == RIG: s = s.replace(old, new)
        s = re.sub(r"(?m)^import StreamProtocol\n", "", s)
        open(os.path.join(t, os.path.basename(f)), "w").write(s)
    open(os.path.join(t, "main.swift"), "w").write(open(os.path.join(SP, "main.swift")).read())
    return t
orig = open(RIG).read()
caught = 0
for name, (old, new) in MUTANTS.items():
    if orig.count(old) != 1:
        print(f"{name}: NOT APPLIED (pattern found {orig.count(old)} times)"); continue
    t = build(old, new)
    exe = os.path.join(OUT, "mutant")
    b = subprocess.run(["swiftc", "-O", "-D", "DEBUG"] + glob.glob(os.path.join(t, "*.swift")) + ["-o", exe], capture_output=True, text=True)
    subprocess.run(["rm", "-rf", t])
    if b.returncode != 0:
        print(f"{name}: DOES NOT COMPILE\n{b.stderr[:600]}"); continue
    r = subprocess.run([exe], capture_output=True, text=True, timeout=120)
    failed = [l for l in r.stdout.splitlines() if l.startswith("FAIL")]
    ok = r.returncode != 0
    caught += ok
    print(f"{'caught' if ok else 'MISSED'} {name}: {len(failed)} failing, e.g. {[f[:100] for f in failed[:2]]}")
print(f"{caught} of {len(MUTANTS)} mutants caught")
sys.exit(0 if caught == len(MUTANTS) else 1)
