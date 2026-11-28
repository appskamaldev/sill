#!/bin/bash
# HostKeys (iOSClient/HostKeys.swift, a fork extension): the keys this device offers and sends for a Mac
# host and for a Windows PC (`WindowList.hostPlatform`, `Hello.pcKeys`), compiled with StreamProtocol's
# sources, KeyChords.swift and TextComposition.swift as one module, each with `import StreamProtocol` stripped.
#   Tests/checks/host-keys/run.sh             compile and run the check
#   Tests/checks/host-keys/run.sh --mutants   each mutant must fail it
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../common.sh"
if [ "${1:-}" = "--mutants" ]; then run_mutants python3 "$here/mutants.py"; exit; fi
T=$(mktemp -d)
cp Sources/StreamProtocol/*.swift "$T"/
for f in iOSClient/KeyChords.swift iOSClient/TextComposition.swift iOSClient/HostKeys.swift; do
    sed '/^import StreamProtocol$/d' "$f" > "$T/$(basename "$f")"
done
cp "$here/main.swift" "$T/main.swift"
swiftc -O "$T"/*.swift -o "$out/check"
rm -rf "$T"
"$out/check"
