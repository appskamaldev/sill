#!/bin/bash
# FORK EXTENSION: writes docs/file-transfer-vectors.json from Sources/StreamProtocol (the Windows host's golden
# vectors for file transfer). Run from anywhere; deterministic.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/.build/file-transfer-vectors"; mkdir -p "$out"
swiftc -O "$root"/Sources/StreamProtocol/*.swift "$root/Scripts/file-transfer-vectors/main.swift" -o "$out/make"
cd "$root" && "$out/make" docs/file-transfer-vectors.json
