#!/bin/bash
# FORK EXTENSION: the device's Opus decoder (iOSClient/AudioDecoder.swift) on burst.opus, a fixture
# made on a Mac with ffmpeg's libopus:
#   ffmpeg -f lavfi -i "aevalsrc='if(between(n,24000,24479),0.5*sin(2*PI*1000*t),0)|if(between(n,24000,24479),0.5*sin(2*PI*1500*t),0)':s=48000:d=1" \
#       -c:a libopus -b:a 128k -frame_duration 10 -application lowdelay -map_metadata -1 -fflags +bitexact -flags:a +bitexact burst.opus
# Hermetic: AudioToolbox only, no network, no host.
#   Tests/checks/audio-opus/run.sh
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../common.sh"
if [ "${1:-}" = "--mutants" ]; then run_mutants python3 "$here/mutants.py"; exit; fi
swiftc -O iOSClient/AudioDecoder.swift "$here/main.swift" -o "$out/check"
"$out/check" "$here"
