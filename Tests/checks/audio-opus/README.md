# `audio-opus`

**Checks:** FORK EXTENSION (appskamaldev/sill): the device's Opus decoder for a Windows host's sound, on `burst.opus` (1 s of 48 kHz stereo from ffmpeg's libopus, 10 ms packets, a 10 ms burst at frame 24000): every packet decodes to 480 frames, the burst lands at its frame once `primingFrames` (OpusHead's pre-skip) is dropped, a reset decodes as a fresh decoder, a packet after a gap still decodes; Opus at 240, 480 and 960 frames is taken, other sizes and unknown codecs refused

**Compiles:** `iOSClient/AudioDecoder.swift` with `main.swift`; reads `burst.opus` (test data, made with the ffmpeg line in `run.sh`)
