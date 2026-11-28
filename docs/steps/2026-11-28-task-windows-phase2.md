**A native Windows host for the unmodified iOS/iPadOS client: sill-host, its app and its installer, Phases 0–5 (2026-11-27 to 2026-11-28, branch `task/windows-phase2` from main at 22ab5a3).**
Kamal's goal: the Sill client on the iPhone (Duo) and iPad streams and controls a Windows PC as it does a Mac, with
no change to the App Store client. Everything lives in `windows/` (and `.github/workflows/windows.yml`); no
upstream file was edited. The Windows test session on Kamal's laptop wrote the code (ADR-8); the Mac session
coordinated and owns the iOS client. Detail is in `windows/`: WINDOWS_PORT.md (the assessment), PROTOCOL.md (the
wire as the Windows host speaks it, and the fork extensions in §12), ARCHITECTURE.md (crates, licences, ADR-1 to
ADR-10), COMPATIBILITY.md (the parity matrix), SECURITY.md (rules and the Phase 5 review), TESTING.md (every
result), ROADMAP.md (where it stands), BUILD.md.

- **What it is.** A Rust workspace (`windows/`): `sill-wire` (the wire, checked byte for byte against golden
  vectors that `windows/tools/make-vectors.sh` writes from upstream's Swift), `sill-pairing`, `sill-policy`
  (DoorPolicy, PairingWindow, DeviceGate ported), `sill-net` (rustls TLS 1.3 doors with pin-only trust, pairing,
  sessions), `sill-store` (DPAPI), `sill-platform` (Bonjour through `DnsServiceRegister`, adapters), `sill-capture`
  (WGC, D3D11), `sill-encode` (Intel oneVPL directly, Media Foundation's MFT as the fallback), `sill-input`
  (SendInput, key repeat, gestures), `sill-catalog` (windows, apps, cursor), `sill-audio` (WASAPI loopback, Opus),
  and `host/` (sill-host.exe: tray, control pipe, capture helper). A WinUI 3 app (`windows/app/Sill`) for status,
  pairing (QR and code), devices, streaming, network and logs, started from the tray and gone when its window
  closes (ADR-7). A per-user Inno Setup installer (`windows/installer`).
- **The decisions.** Wire compatibility with the unmodified client is the hard constraint (ADR-3): no new message
  the App Store client needs. Fork extensions only where Sill Dev opts in: `hostPlatform`, `pcKeys` (literal PC keys)
  and Opus audio (`Hello.audio` lists `opus` first; a Mac host still picks AAC-ELD; the App Store app gets no sound
  from Windows). The refusal alert is `certificate_unknown` (46), as the Mac's, so the device says "Not paired" (R1).
  oneVPL directly for HEVC (ADR-9): the Intel MFT asks for its next frame only as long after an output as the encode
  took, about 30 fps; oneVPL streams 57–60 fps at 1920×1200. Capture and encoding in a helper process (ADR-10): the
  host goes back to 12 MB idle, 65 MB after a session. Clipboard: copies an app marks
  `ExcludeClipboardContentFromMonitorProcessing` stay on the PC (Kamal, a deliberate deviation from upstream's
  2026-10-29 rule). Gestures map to Windows' nearest shortcuts (no App Exposé). Multiple monitors follow upstream's
  rotation (primary first, then to its right). The installer is per user, unsigned, with one elevated step for a
  Private-only firewall rule (Kamal). Never listening or announcing on Public networks (security review).
- **Verified on hardware** (TESTING.md): Checkpoint 1 on the Duo (pairing by typed code over Tailscale, the test
  clip, reconnects, unpair, quit, Bonjour on the LAN); desktop streaming, input, settings (Duo, Wi-Fi and
  Tailscale 5G); smooth scrolling and taps ("works like a charm"); cursor shape ("The cursor changed"); key repeat
  on the iPad Pro with the Magic Keyboard; the tray and the app on the laptop; the oneVPL picture's colours on the
  Mac's simulator rig (full range exact, primaries within 2).
- **Verified on loopback only** (the Python client, `sillclient-win.py`): the remote pointer, keeping a fitted
  window on screen, clipboard both ways, Opus audio (Desktop, a window's app, a Store app), oneVPL at 60 fps, the
  capture helper's memory, the installer's silent install, uninstall and reinstall, and the security review (45
  fuzz targets, about 722 million inputs, no panic; every refusal path; TLS 1.3 only, no tickets or resumption).
- **Tested on the Duo and the iPad Pro on 2026-11-28** (Sill Dev build 15; Kamal: "all from 1 to 6 are done,
  flawlessly!"): 60 fps through oneVPL with the colours right, Opus audio (the Desktop's and a window's own),
  clipboard both ways, all six gestures, the remote pointer with both devices connected, a fit near the screen's
  edge moved on screen and put back.
- **Untested, for Kamal** (the Mac session relays): multiple displays (needs a second monitor), Setup's UAC step
  (the firewall rule) and its uninstall question, the R1 "Not paired" re-run, and the Public-network path (staging
  it needs administrator rights). Kamal also decides
  whether to remove two older hand-made firewall rules ("sill-host.exe", "sill-host", Private only).
- **Left out** (product decisions, ROADMAP.md): the opt-in SYSTEM helper for the lock screen and password typing,
  the list's `locked`/`offConsole`, privacy mode, signed host info (kind 18), kind 21, home/away quality, adaptive
  bitrate, app menus, a virtual display, a software encoder, a signed installer.
- **Build and run.** `cd windows && cargo test --workspace` (147 tests; the fuzzers run 0.2 s each, longer with
  `SILL_FUZZ_SECS`); the installer with `windows\installer\build.ps1` (needs CMake for libopus and Inno Setup 6,
  both per user). The laptop runs the installed build with `--log-level debug` for Kamal's tests.
