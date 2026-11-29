#!/bin/bash
# FORK EXTENSION: file transfer (kinds 200–203; docs/file-transfer-plan.md): Sources/StreamProtocol compiled
# as one module with the check.
#   Tests/checks/file-transfer/run.sh             compile and run the check
#   Tests/checks/file-transfer/run.sh --mutants   one-line mutants of StreamProtocol; each must fail it
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../common.sh"
if [ "${1:-}" = "--mutants" ]; then run_mutants python3 "$here/mutants.py" "$root"; exit; fi
swiftc -O Sources/StreamProtocol/*.swift "$here/main.swift" -o "$out/check"
"$out/check"
