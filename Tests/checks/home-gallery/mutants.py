"""Each mutant changes iOSClient/HomeGallery.swift in one place and must fail the check (main.swift).
usage: mutants.py"""
import os, subprocess, sys
SP = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(SP, "..", "..", ".."))
OUT = os.path.join(ROOT, ".build", "checks", "home-gallery")
os.makedirs(OUT, exist_ok=True)
SRC = os.path.join(ROOT, "iOSClient/HomeGallery.swift")
orig = open(SRC).read()
MUTANTS = {
    "G1 an unanswered row stays": ("        if unanswered { return .offline(justFailed: justFailed) }\n", ""),
    "G2 a Remote row is here": ("        if row.route == .remote { return .away }\n", ""),
    "G3 a saved unpaired row asks to pair": ("case .notPaired: return row.saved ? .removed : .notPaired(cable: false)", "case .notPaired: return .notPaired(cable: false)"),
    "G4 away in green": ('case .away: return Look(symbol: "globe", tint: .blue, word: "Away")', 'case .away: return Look(symbol: "globe", tint: .green, word: "Away")'),
    "G5 removed connects": ("        case .here, .away: return true\n        default: return false", "        case .here, .away, .removed: return true\n        default: return false"),
    "G6 offline in colour": ("        if case .offline = state { return true }\n", ""),
    "G7 the hero by the first listed": ("if (card.lastUsed ?? -.infinity) > (b.lastUsed ?? -.infinity) { best = card }", "if false { best = card }"),
    "G8 a tie goes to the later": ("if (card.lastUsed ?? -.infinity) > (b.lastUsed ?? -.infinity) { best = card }", "if (card.lastUsed ?? -.infinity) >= (b.lastUsed ?? -.infinity) { best = card }"),
    "G9 the hero need not connect": ("for card in cards where connects(card.state) {", "for card in cards {"),
    "G10 no Reconnecting line": ('for prefix in ["Connecting to ", "Reconnecting to ", "Pairing with "]', 'for prefix in ["Connecting to ", "Pairing with "]'),
    "G11 connecting not in the label": ('        if connecting { parts.append("Connecting") }\n', ""),
}
caught = 0
for name, (old, new) in MUTANTS.items():
    if orig.count(old) != 1:
        print(f"{name}: NOT APPLIED (pattern found {orig.count(old)} times)"); continue
    path = os.path.join(OUT, "HomeGallery.swift")
    open(path, "w").write(orig.replace(old, new))
    b = subprocess.run(["swiftc", "-O", path, os.path.join(SP, "main.swift"), "-o", os.path.join(OUT, "mutant")],
                       capture_output=True, text=True)
    if b.returncode != 0:
        print(f"{name}: DOES NOT COMPILE\n{b.stderr[:600]}"); continue
    r = subprocess.run([os.path.join(OUT, "mutant")], capture_output=True, text=True, timeout=120)
    failed = [l for l in r.stdout.splitlines() if l.startswith("FAIL")]
    ok = r.returncode != 0
    caught += ok
    print(f"{'caught' if ok else 'MISSED'} {name}: {len(failed)} failing, e.g. {[f[:100] for f in failed[:2]]}")
print(f"{caught} of {len(MUTANTS)} mutants caught")
sys.exit(0 if caught == len(MUTANTS) else 1)
