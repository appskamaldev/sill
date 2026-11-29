# Compatibility and feature parity

Legend for **Windows status**: `planned` (not written), `implemented` (code exists, untested on
hardware), `tested` (passed on real hardware, with the evidence in TESTING.md). A row moves only
when the feature works end to end. As of 2026-11-28 the everyday features are `tested` on the Duo
and the iPad Pro (device tests 1–6 in TESTING.md); the rows below say which are not yet.

## 1. Can the unmodified iOS client use a Windows host?

**Yes, for everything except the word "Mac" and audio (needs a third-party encoder).** Evidence
(upstream paths):

- The client links only `Sources/StreamProtocol` for the wire; nothing in it is Apple-only in
  *behaviour* (TLS 1.3, P-256, SHA-256, PBKDF2, HMAC, JSON, HEVC).
- No OS or platform field exists in `Hello`, `WindowList` or `MacInfo`; the client cannot tell, and
  does not care, what OS the host runs.
- Keys are USB HID usages (`Input.swift:32-34`), pointers are frame fractions (`Input.swift:3-5`):
  host geometry and keyboard layout stay host-side.
- Every optional feature is gated by a field the host sends (`gestures`, `clipboard`, `keyRepeat`,
  `desktopDisplays`) or by a kind the host sends (16, 18, 24, 14, 26, 43). Absent → hidden or
  default (`HostSettingsPanel.swift:496,732`, `MacMenuState.swift:150`, `HEVCDisplayView.swift:214-235`).
- Manual add by address accepts Tailscale IPv4/IPv6 and MagicDNS names (`AddressParser.swift`,
  `AddMacCard.swift:116-173`), so no Bonjour is needed over Tailscale.

What the client cannot do without a change:

| # | Limitation | Why it can't be fixed host-side | Smallest client change (backward compatible) |
|---|---|---|---|
| C1 | UI says "Mac" ("Add a Mac", "Update Sill on your Mac", "This Mac is locked") | ≈98 literal strings; no OS field | Optional `hostPlatform` in WindowList/MacInfo; client picks "PC" copy when it says `"windows"`. Mac hosts never send it → unchanged. |
| C2 | Audio only as AAC-ELD | `Hello.audio` is `["aac-eld"]` today | Client adds `"opus"` to its list (decode via AudioToolbox). Mac hosts still pick `aac-eld`. Only if FDK-AAC is rejected. |
| C3 | "Mission Control", "App Exposé", "Spotlight" in tour/help copy | Copy only | Same `hostPlatform` switch. |
| C4 | Menus button labelled for Mac menus | Feature is optional; hidden if host never sends kind 24 | None needed. |

None of C1–C4 is needed for the MVP. Any client change waits for Kamal's OK and must keep working
with the original Mac host (verified by connecting to Sill.app on the Mac).

## 2. Feature parity matrix

Status words (2026-11-28): **tested** = on Kamal's hardware (Duo, iPad Pro, the laptop) and
recorded in TESTING.md; **loopback** / **on the rig** = on the laptop with the Python client, or
the Mac session's simulator rig, not yet on a device; **implemented** = built and unit-tested,
waiting for a device test; **not built** = left out (the reason given).

Waiting for Kamal's devices: multiple displays (one monitor here), the installer's UAC path (the
firewall rule) and its uninstall question, the R1 "Not paired" re-run, and the Public-network path
(changing a network's category needs administrator rights). Tested on 2026-11-28: oneVPL at 60 fps,
Opus audio, clipboard, gestures, the remote pointer with two devices, a fit near the screen's edge.

| Feature | Mac host (upstream) | Windows approach | Phase | Windows status |
|---|---|---|---|---|
| TLS 1.3 home door + Bonjour `_sill._tcp` (`p`, `r`) | ✅ | rustls + `DnsServiceRegister` | 1 | tested (Checkpoint 1 step 7, LAN; the iPhone on the home door 2026-11-28). Bonjour registers per LAN interface, never on a Public network (security review 2026-11-28) |
| Remote door :7455 (Tailscale, LAN, VPN) | ✅ | rustls, bind-address config | 1 | tested (Duo over Tailscale, Wi-Fi and 5G) |
| Pairing: typed code | ✅ | port of `Pairing.swift` | 1 | tested (Checkpoint 1) |
| Pairing: QR / `sill://pair` link | ✅ | QR in settings window | 2 | tested (the app's Pair a device shows the QR; the link path by sillclient `--pair-url`) |
| Pairing: ask from device / "Pair This iPad…" (kind 21) | ✅ | toast + window | 2 | partly: a home-door ask answers `shown` (a window open) or `openOnMac`; kind 21 (show the code on request) not built |
| Pairing: USB cable auto-pair | ✅ (IOKit cable check) | not planned (no Apple cable link to a PC) | — | n/a |
| Require pairing on/off | ✅ | same | 2 | implemented (`--require-pairing`, the app's Network page) |
| Device gate / goodbye / update refusal | ✅ | port `DeviceGate`, `Goodbye` | 1 | implemented |
| Signed host info (kind 18) | ✅ | ECDSA P-256 over info bytes | 2 | not built (the device works without it) |
| Unpaired key refused with TLS alert → device shows "Not paired" (R1) | ✅ | rustls verifier → `certificate_unknown` (46) | 1 | tested (alert 46 `certificate_unknown`; Python, openssl and `tlsprobe`, security review 2026-11-28); the Duo's "Not paired" re-run not recorded |
| Session basics: window list, host settings, ping/pong, tick, stats log, keyframe request, goodbye quit/removed/busy, 8 remote sessions, 8 s silence | ✅ | tokio session task | 1 | implemented |
| Synthetic test picture (pre-encoded HEVC clip, 30 fps) | ✅ (`--synthetic`) | `testdata/clip.bin` from `tools/testclip` | 1 | implemented |
| Full desktop streaming | ✅ | WGC monitor capture | 2 | tested (Duo, App Store 0.6.2, Wi-Fi, 2026-11-27; 1920×1200 at 30–35 fps; TESTING.md Phase 2) |
| Multiple displays (kind 47 cycle) | ✅ | primary first, then each monitor to its right, wrapping (upstream `candidates`); friendly names from DisplayConfig; choice kept 30 s after the last device; pointer to the new monitor's centre; primary while locked | 4 | implemented, not tested (one monitor here; 5 unit tests) |
| Individual window streaming | ✅ (primary feature) | WGC window capture | 3 | tested on the rig (the Mac's simulator over Tailscale streamed a Photos window, colour check 2026-11-28); used on the Duo, no recorded checkpoint |
| Window list, thumbnails, icons, app list, launch app | ✅ | EnumWindows, WGC snapshot/JPEG, shell icons, Start-menu apps; `bundleID` = AppUserModelID or exe path | 3 | implemented (3372c83b, 168423cb); device checkpoint not recorded |
| Fit window to device (viewport scale) | ✅ (AX resize) | `SetWindowPos`, kept inside its monitor's work area (upstream `keep`), restore on stop | 3 | tested (iPad Pro, 2026-11-28: moved to stay on screen, put back after) |
| Window commands close/minimize/full screen | ✅ | `WM_SYSCOMMAND` | 3 | implemented (3372c83b); device checkpoint not recorded |
| Covered window keeps streaming | ❌ on Mac (SCK freezes covered windows) | ✅ WGC captures occluded windows | 3 | implemented (WGC); not separately recorded |
| Minimized window streaming | ❌ | ❌ (WGC gives no frames) — same | — | — |
| Virtual display | ✅ optional, private API | IddCx driver (signing needed) | 4+ | not built |
| Hardware HEVC encode | ✅ VideoToolbox | Intel oneVPL directly (default when present), else the MF hardware MFT (NVENC/AMF/QSV) | 2, 5 | tested (Duo and iPad Pro, Sill Dev 15, 2026-11-28: up to 61 fps, colours right; on loopback 57–60 fps at 1920×1200 with motion, capture → sent 16 ms; the Intel MFT 30 fps, ADR-9) |
| Software encoder fallback | ✅ VT software, 60 fps max | open (x265 GPL); MVP: hardware required | 5 | not built (hardware HEVC required) |
| Device stream settings (kind 17: frame rate limit, quality preset, Retina/Standard) | ✅ | same choices, answered with `answering` | 2 | tested (Duo, 2026-11-27) |
| Adaptive bitrate | ❌ (report only) | optional improvement, host-side | 4 | not built |
| Home/away quality pair | ✅ | same, plus "treat Tailscale as home" | 2 | not built (one quality for both doors) |
| Frame rate follows device (24–120) | ✅ | same | 2 | implemented (kind 17 frame rate limit and the viewport's fps; on the device, 60 Hz monitor only) |
| Pointer, click, drag, right click | ✅ | SendInput | 2 | tested (Duo, Sill Dev 11, 2026-11-27; over Tailscale 5G, taps and window moving, 2026-11-28) |
| Scroll with phases / momentum | ✅ (trackpad-like) | high-resolution wheel deltas, 1.2 units per point (measured in Edge); `ended`/`momentumEnded` flush the remainder; precision touchpad later | 2 | tested (Duo, LAN and Tailscale 5G, 2026-11-28: "works like a charm") |
| Text and keys, modifiers | ✅ | SendInput Unicode + scan codes, Cmd→Ctrl; literal PC keys with `pcKeys` (fork extension) | 2 | tested (Notepad, copy/paste, Windows key row, Duo Sill Dev 11, 2026-11-27) |
| Key repeat (`keyRepeat:1`) | ✅ | system delay/rate (`SPI_GETKEYBOARDDELAY/SPEED`), upstream KeyRepeat rules | 3 | tested (iPad Pro, Magic Keyboard): "the keys are repeating when long pressing them" |
| Trackpad gestures (kind 28) | ✅ Mission Control etc. | swipeUp Win+Tab; swipeDown closes Task view only (no App Exposé); swipeLeft/Right Ctrl+Win+→/←; pinch Win; spread Win+D; opposite closes (GestureChords) | 4 | tested (Duo, 2026-11-28: all six) |
| Cursor shape (kind 14) | ✅ | `GetCursorInfo` + `GetIconInfo` → cropped BGRA → PNG (inverting monochrome pixels: black with a white edge) | 3 | tested (Duo, 2026-11-28: "The cursor changed") |
| Remote pointer position (kind 26) | ✅ | `GetCursorPos` every 30 ms (16 ms while it moves over the source), upstream PointerControl rules (settle 0.25 s, the driver is sent nothing) | 3 | tested (Duo and iPad Pro together, 2026-11-28) |
| Clipboard text (kind 32) | ✅ | Win32 clipboard listener + 250 ms sequence look; own-write marker + sequence number; `CanUploadToCloudClipboard` 0; **deviation:** copies marked `ExcludeClipboardContentFromMonitorProcessing` stay on the PC (upstream sends them) | 4 | tested (Duo and iPad Pro, both ways, 2026-11-28) |
| Audio (kind 43) | ✅ beta, AAC-ELD | **Fork extension:** Opus (libopus 1.6.1) from WASAPI loopback, 10 ms packets, 128 kbps; only to clients whose hello lists `opus` (Sill Dev); App Store app: none | 4 | Desktop, a window's own app (process loopback) and a Store app's (the CoreWindow's process inside ApplicationFrameHost's frame) tested (Duo and iPad Pro, Sill Dev build 15, 2026-11-28: the Desktop's sound and a window's own; 1028 packets, 0 gaps) |
| App menus (kinds 24/25/27) | ✅ AX | UI Automation | 5 | not built (optional) |
| File transfer both ways (fork kinds 200–203) | fork only | `Downloads\Bridge` via `.part`, mark of the web; `IFileOpenDialog` for a device's pick; "Allow file transfer" on the Network page (PROTOCOL.md §13) | — | loopback (2026-11-29: 5 MB each way with matching SHA-256, hostile names, oversize, a gap, empty, cancel and disconnect leaving no `.part`; 20 and 400 MB through the real host); the dialog and a device not yet tested |
| Lock screen streaming + password typing | ✅ | secure desktop needs SYSTEM helper (R6) | 4 | not built: needs the SYSTEM helper (R6), opt-in, Kamal's product decision. While the screen is locked, input, clipboard, sound, pointer and gestures stop |
| Locked / off-console list (`locked`, `offConsole`) | ✅ | input desktop check | 2 | `locked`: implemented (2026-11-28 audit; the list says `locked` and lists nothing while locked), not tested on a device; `offConsole`: not built |
| Privacy mode (lock after last device leaves) | ✅ | `LockWorkStation`, monitor off | 4 | not built |
| Direct Wireless (AWDL) | ✅ | not possible on Windows; field omitted | — | n/a |
| Menu bar / tray app, Settings, Log window | ✅ | tray icon in the host + the WinUI 3 app (ADR-7) | 2–3 | tested on the laptop (tray, quick panel, the WinUI app: Status, Pair a device, Devices, Streaming, Network, Logs) |
| Start at login | ✅ login item | HKCU Run key | 2, 5 | implemented (HKCU Run `Sill`: the app's Network page, or Setup's task) |
| Firewall rule | ✅ socketfilterfw | Setup's rule: inbound TCP to `sill-host.exe`, Private profile only (home Wi-Fi, Tailscale), never Public | 5 | implemented in Setup (one elevated `netsh` step, Private only); the UAC path waits for Kamal's run |
| One-click updates | ✅ GitHub manifest | later; no external service by default | 5 | planned |

## 3. iPhone Duo features

All Duo behaviour is client-side (`DuoPosture.swift`, `DuoPostureReader.swift`, layouts,
trackpad). The host's only part: honour viewport changes (kind 9) on fold/rotation — for Desktop
the size is ignored (as on the Mac), for windows the host refits — and keep fps from `fps`.
`DuoPostureReader.swift:203-208` reads `hostSettings.stream.onVirtualDisplay`; the Windows host
sends `false`. Nothing Duo-specific is lost.

## 3b. This PC as a viewer of a Mac (sill-view, ADR-11)

The other direction: the PC views and controls an unmodified Sill host as a device does.

| Feature | Status | Notes |
|---|---|---|
| Pairing by code | tested | Kamal's MacBook Pro, Sill.app 0.6.2 (1612) |
| Pairing by `sill://pair` link | implemented | loopback host only |
| Desktop video (HEVC) | tested | 3600×2338 at ~20 fps into the window |
| Mouse and keyboard (kind 8) | tested by protocol | `sill-view testinput` on the Mac; the window's own mouse and keyboard paths are not yet tested on the Mac |
| Clipboard both ways (kind 32) | tested by protocol | `sill-view testclipboard` on the Mac; the window's path is not yet tested on the Mac |
| App's Computers page | implemented | checked with `--demo` |
| Cursor shapes (kind 14) | tested | the Mac's shapes applied over the picture; kind 26 (someone else moving the Mac's pointer) not drawn |
| Full screen (F11, the window menu's "Full screen  F11", the Computers page's "Start in full screen") | implemented | loopback (2026-11-29: started full screen, the 2 s hint "Full screen. Press F11 to exit." shown and gone, the menu item back to windowed). F11 is reserved for the viewer: its keyboard hook takes it while the viewer is in front, captured or not, and never sends it to the host, so F11 alone always exits; the key itself was not pressed (no injection) |
| File transfer both ways (fork kinds 200–203, with the fork's Mac host) | tested by protocol | the window menu's "Send File to Mac…" and "Get File from Mac…" (shown only while the host says `files: 1`), files dropped on the window, a label at the bottom (a click cancels); received files in Downloads\Bridge as the PC host keeps them. 2026-11-29 on Kamal's MacBook Pro (Bridge 0.6.3): `sill-view files … send` / `get` (the window's own transfer code, no window), 5 MB each way; the window's menu, drop and label not yet used by hand |
| Windows and apps, other displays, settings, audio, discovery | planned | Desktop only in v1 |

## 4. Compatibility rules the Windows host keeps (from upstream `docs/COMPATIBILITY.md`)

- Offer `sill/1` and `sill-pair/1` for good.
- Additive only; never reuse kind numbers; never send a kind/field/case a peer did not say it takes.
- Refuse a device with kind 22 `update` (`reconnect:false`) and nothing before it — never serve it wrong.
- `SillProtocol.current` stays 1. A Windows-only extension, if ever needed, is an optional field
  that Mac-era clients skip, and is proposed upstream first.
- The Windows host claims the **same compatibility floor** as Sill.app 1.0: it serves every device
  build from the first public one on.
