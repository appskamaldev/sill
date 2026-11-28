#!/bin/bash
# HostImage (iOSClient/HostImage.swift, a fork extension): the pixel cap on the host's thumbnails, icons and
# cursor shapes, on PNGs and a JPEG made here with ImageIO. Hermetic: no host, no network.
#   Tests/checks/host-images/run.sh             compile and run the check
#   Tests/checks/host-images/run.sh --mutants   each mutant must fail it
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../common.sh"
if [ "${1:-}" = "--mutants" ]; then run_mutants python3 "$here/mutants.py"; exit; fi
swiftc -O iOSClient/HostImage.swift "$here/main.swift" -o "$out/check"
"$out/check"
