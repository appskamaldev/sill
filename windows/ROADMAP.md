# Roadmap

Each phase ends with a **hardware checkpoint** by Kamal (exact steps in TESTING.md). A build that
compiles is not a pass; interoperability is proven only on the Duo.

## Where it stands (2026-11-28, branch `task/windows-phase2`)

Phases 0–5 are built. What is proven on Kamal's hardware, what waits for a device, and what was
left out is below; COMPATIBILITY.md's matrix has it feature by feature, TESTING.md the evidence.

| Phase | Status |
|---|---|
| 0 Feasibility | done (2026-11-27) |
| 1 Protocol interoperability | done; Checkpoint 1 passed on the Duo (4d6f4ab1) but for R1's "Not paired", fixed after (alert 46) and proven on loopback; the Duo re-run is not recorded |
| 2 MVP streaming | done; desktop, input, settings tested on the Duo (2026-11-27); tray and WinUI app tested on the laptop |
| 3 Application streaming | done; cursor shape (Duo), key repeat (iPad Pro), smooth scrolling and Tailscale taps (Duo) tested; window streaming on the Mac's rig; the remote pointer (two devices) and keeping a fitted window on screen tested on the Duo and iPad Pro (2026-11-28) |
| 4 Advanced | clipboard both ways, gestures, Opus audio (Sill Dev): tested on the Duo and iPad Pro (2026-11-28); multiple displays (kind 47) built, waiting for a second monitor |
| 5 Optimisation and distribution | oneVPL encoder, 60 fps at 1920×1200 (ADR-9; colour checked on the rig); capture helper process (ADR-10); per-user installer (unsigned); security review (SECURITY.md, one fix). oneVPL tested on the Duo at 60 fps; the installer's UAC path and uninstall tested (the uninstaller's firewall removal fixed after); waiting: the Public-network path (needs administrator rights to stage) |

**Shown as "Bridge" (Kamal, 2026-11-29):** display only (app, tray, Setup, Downloads\Bridge); exe, folder, data, Run-value, firewall-rule, protocol and crate names keep "Sill", Setup's AppId is unchanged (upgrades in place), and About credits Sill.

### Waiting for Kamal's hardware
Multiple displays (kind 47), the R1 "Not paired" re-run, and a reinstall that checks the
uninstaller's firewall fix and that devices reconnect without pairing again. Tested on the Duo and the iPad Pro on 2026-11-28 ("flawlessly"):
60 fps through oneVPL, Opus audio, clipboard both ways, gestures, the remote pointer with two
devices, a fit near the screen's edge.

### Left out (product decisions, not scheduled)
- **Secure desktop / lock screen streaming and password typing:** needs an opt-in SYSTEM helper
  (R6). Not built; Kamal's decision. While the screen is locked the host streams nothing new and
  takes no input, clipboard, sound, pointer or gestures.
- The list's `offConsole` field, privacy mode, signed host info (kind 18), showing the
  code on a device's request (kind 21), home/away quality, adaptive bitrate, app menus (kinds
  24/25/27), a virtual display (IddCx), a software encoder, a signed installer (MSIX/winget), the
  catalog's icons and thumbnails in a helper (about 50 MB after a first session).

## The plan as written (2026-11-27)

## Phase 0 — Feasibility ✅ (this assessment, 2026-11-27)
Audit, protocol doc, feasibility, stack, risks, structure, MVP definition. **Awaiting approval.**

## Phase 1 — Protocol interoperability (no video yet)
Priority order:
1. Fork + `windows/` workspace; CI on GitHub Windows runner (`cargo test`, clippy) and macOS (portable crates).
2. **Golden vectors**: a Swift tool compiles upstream `StreamProtocol` and writes JSON/binary
   vectors (every kind's payload, enum shapes, ParameterSets, ImageBlob, pairing code/proof/tag,
   SPKI fingerprint, MacID, PairLink). Rust tests must match byte for byte.
3. `sill-wire`, `sill-pairing`, `sill-policy` (DoorPolicy, PairingWindow, DeviceGate) with tests.
4. `sill-net`: rustls server (ALPN Acceptor, per-ALPN verifier, refusal alert per R1), remote
   door 7455, home door + `DnsServiceRegister`, session: hello → window list (empty) → host
   settings → ping/pong → tick → goodbye. A **synthetic** encoder (a fixed pre-encoded HEVC test
   clip) so the device shows a picture without capture.
5. `sill-store` (DPAPI) and console pairing code.
6. **Checkpoint 1**: upstream `Scripts/sillclient.py` passes against the Windows host; then the Duo
   pairs by typed Tailscale address, connects, shows the test clip, survives reconnect, and shows
   "Not paired" after removal.

## Phase 2 — Minimum viable streaming (the MVP)
1. WGC primary-monitor capture → D3D11 NV12 → MF HEVC hardware MFT; encoder probe + self-test.
2. Fan-out with drop-to-keyframe; keyframe on join / kind 44 / source change.
3. Input: pointer, scroll, text, keys, modifier policy.
4. Stats line + kind 12 logging.
5. Tray icon (status, addresses, pairing code/QR, connected devices, disconnect, quit), start at
   logon, firewall rule, host settings (kind 16/17), signed host info (kind 18), lock state.
6. **Checkpoint 2 (MVP)**: acceptance list in WINDOWS_PORT.md §8, LAN and Tailscale.

## Phase 3 — Application streaming
Window enumeration + filters, window list/thumbnails/icons/app list/launch, WGC per-window capture,
source switching, viewport fit with restore, DPI handling, window lifecycle (close, minimize,
resize → pipeline restart), window commands, cursor shape + remote pointer, key repeat.
**Checkpoint 3**: stream Notepad, Edge and a UWP app; switch between them from the bar; fold/unfold.

## Phase 4 — Advanced
Multiple monitors (kind 47), clipboard, gestures, audio (after R5 decision), home/away + adaptive
bitrate, automatic reconnection hardening, lock/off-console states, privacy mode, unattended
(SYSTEM helper on secure desktop, opt-in), virtual display investigation (IddCx).
Done in Phase 5: the oneVPL encoder (ADR-9), the capture helper process (ADR-10), the per-user
installer (`installer/`, unsigned for now). Possible next for
idle memory: the session catalog's icons and thumbnails (about 50 MB after a first session) in a
helper too.

## Phase 5 — Optimisation and distribution
Profiling per vendor (Intel/AMD/NVIDIA), direct NVENC/AMF/QSV if MF falls short, 24 h soak,
security review (fuzz the parsers, TLS refusal paths), MSIX or MSI installer with signed binaries,
documentation, regression against the Mac host (the same device build talks to both), optional
client changes C1/C2 if approved.

## Ideas (not scheduled)
- **Windows ↔ Mac control** (Kamal, 2026-11-28): built. The PC views a Mac with sill-view and the
  app's Computers page (ADR-11; COMPATIBILITY.md §3b); a Mac views the PC with Sill Dev (the iPad
  app on Apple silicon), paired and streaming on 2026-11-28. Next for the viewer: reconnect,
  cursor shapes, windows and apps, other displays, audio.

## Windows 10 / Server (evaluated separately)
- Windows 10 21H2+: WGC works but shows a capture border; `DnsServiceRegister` ok; process loopback
  audio needs 2004+. Expected to work with the border caveat.
- Windows Server 2022: TLS 1.3 fine; often no GPU → no HEVC hardware → unsupported until a software
  encoder decision. Remote Desktop sessions are not the console; capture of an RDP session is a
  separate investigation.
