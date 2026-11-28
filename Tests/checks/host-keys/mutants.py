"""Each mutant changes iOSClient/HostKeys.swift (or StreamProtocol's HostPlatform) in one place and must fail
the check (main.swift).
usage: mutants.py"""
import glob, os, re, subprocess, sys, tempfile
SP = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(SP, "..", "..", ".."))
OUT = os.path.join(ROOT, ".build", "checks", "host-keys")
os.makedirs(OUT, exist_ok=True)
KEYS = os.path.join(ROOT, "iOSClient/HostKeys.swift")
MUTANTS = {
    "H1 literal without the hello": (KEYS, "platform == .windows && (declared ?? 0) >= 1", "platform == .windows"),
    "H2 literal to a Mac": (KEYS, "platform == .windows && (declared ?? 0) >= 1", "(declared ?? 0) >= 1"),
    "H3 Win as Ctrl's flag": (KEYS, 'Modifier(title: startTitle, label: "Windows key", flag: .command)', 'Modifier(title: startTitle, label: "Windows key", flag: .control)'),
    "H4 a Mac's cmd and opt swapped": (KEYS, 'Modifier(title: "opt", label: "Option", flag: .option),\n                    Modifier(title: "cmd", label: "Command", flag: .command)',
                                       'Modifier(title: "cmd", label: "Command", flag: .command),\n                    Modifier(title: "opt", label: "Option", flag: .option)'),
    "H5 Start alone without its latch": (KEYS, "guard latched.contains(.command) else { return nil }", "guard !latched.isEmpty else { return nil }"),
    "H6 Start alone keeps ⌘ on": (KEYS, "return KeyChord.press(winKey, with: latched.subtracting(.command))", "return KeyChord.press(winKey, with: latched)"),
    "H7 paste ⌘V on a PC": (KEYS, "with: platform == .windows ? .control : .command)", "with: .command)"),
    "H8 the switch ignored": (KEYS, "literal(platform, declared: declared) && switchOn", "literal(platform, declared: declared)"),
    "H9 Show Desktop as Win+E": (KEYS, 'symbol: "rectangle.dashed", usage: 0x07, modifiers: .command)', 'symbol: "rectangle.dashed", usage: 0x08, modifiers: .command)'),
    "H10 Alt+Tab as Ctrl+Tab": (KEYS, 'label: "Switch apps, Alt Tab", symbol: "rectangle.on.rectangle", usage: 0x2B, modifiers: .option)',
                                 'label: "Switch apps, Alt Tab", symbol: "rectangle.on.rectangle", usage: 0x2B, modifiers: .control)'),
    "H11 ⌘'s own keys kept": (KEYS, "        case 0xE3: key = 0xE0\n", ""),
    "H13 an unknown host a PC": (KEYS, 'self = wire == "windows" ? .windows : .mac', 'self = wire == nil ? .mac : .windows'),
    "H12 the PC's key text with ⌘": (KEYS, 'if chord.modifiers.contains(.command) { parts.append("Win") }', 'if chord.modifiers.contains(.command) { parts.append("Cmd") }'),
}
def build(path_old, old, new):
    t = tempfile.mkdtemp(dir=OUT)
    for f in glob.glob(os.path.join(ROOT, "Sources/StreamProtocol/*.swift")):
        open(os.path.join(t, os.path.basename(f)), "w").write(open(f).read())
    for f in ["iOSClient/KeyChords.swift", "iOSClient/TextComposition.swift", "iOSClient/HostKeys.swift"]:
        p = os.path.join(ROOT, f)
        s = open(p).read()
        if p == path_old: s = s.replace(old, new)
        s = re.sub(r"(?m)^import StreamProtocol\n", "", s)
        open(os.path.join(t, os.path.basename(f)), "w").write(s)
    open(os.path.join(t, "main.swift"), "w").write(open(os.path.join(SP, "main.swift")).read())
    return t
caught = 0
for name, (path, old, new) in MUTANTS.items():
    n = open(path).read().count(old)
    if n != 1:
        print(f"{name}: NOT APPLIED (pattern found {n} times)"); continue
    t = build(path, old, new)
    exe = os.path.join(OUT, "mutant")
    b = subprocess.run(["swiftc", "-O"] + glob.glob(os.path.join(t, "*.swift")) + ["-o", exe], capture_output=True, text=True)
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
