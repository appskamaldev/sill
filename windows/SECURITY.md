# Security

The Windows host keeps upstream's security model exactly (upstream `SECURITY.md`,
`docs/remote-access-plan.md`, `docs/home-pairing-plan.md`). Tailscale is an extra layer, never a
reason to drop one.

## Model
- **Mutual TLS 1.3, pinned keys.** Host and device each hold a P-256 key; trust is SHA-256(SPKI).
  No CAs, no passwords, no accounts, no cloud.
- **Pairing** binds both fingerprints from the live TLS session into HMAC proofs; a relay in the
  middle cannot pair. Typed codes are 12 digits with PBKDF2 (600,000 rounds), a 5-minute window,
  5 tries, exponential back-off.
- **Admission inside the handshake**: unpaired keys are refused with a TLS alert on `sill/1`.
- **Hostile-input caps** at read time (payload sizes per direction, viewport bounds, text limits,
  SafeText for names, clipboard ≤256 KiB, rate limits), ported 1:1 from upstream.
- **Pre-admission limits**: 8 shared handshake slots + 2 for known addresses, 2 per source, 4 s
  handshake deadline, address back-off after 5 failures/60 s.

## Windows-specific rules
- Keys and paired devices encrypted with **DPAPI (current user)**. The files live in the user's
  `%LOCALAPPDATA%\Sill`, whose ACL (inherited, not set by Sill) admits the user, SYSTEM and
  Administrators only; DPAPI is what keeps them from other accounts, administrators included.
  `logs\host.log` is capped at 5 MB with one `host.log.1` and holds no codes, secrets or clipboard.
- Default listening: LAN private interfaces + Tailscale only. Internet-facing binding is off by
  default and needs an explicit switch. Firewall rule limited to the Private profile and the
  Tailscale adapter.
- Virtual adapters are never listened on by default nor offered in a pairing link: Hyper-V
  vEthernet (WSL's included), VirtualBox and VMware host-only, Docker, recognized by the adapter's
  description and friendly name (`sill_platform::adapters`), never by address range alone (a real
  LAN may use 172.16/12). One caveat: a Hyper-V *external* switch moves the PC's real LAN address
  onto a vEthernet adapter; there, pass `--bind <LAN address>`.
- No UAC bypass, no disabling UAC, no driver tricks. Elevated windows stay unreachable unless the
  user runs the host elevated. Secure-desktop features (Phase 4) only via an opt-in SYSTEM helper,
  documented, off by default.
- No telemetry, no update pings, no external services. Logs stay local and never contain keys,
  codes or clipboard text.
- Clipboard (kind 32): text only, nothing read or written while the input desktop is not the
  user's, contents never logged. A copy marked `ExcludeClipboardContentFromMonitorProcessing`
  (password managers) is never read nor sent, a deliberate deviation from upstream, which sends
  them (2026-10-29). The host's own writes carry `CanUploadToCloudClipboard` 0, so Windows' cloud
  clipboard does not take a device's text to the person's other PCs.
- File transfer (fork extension, kinds 200–203, PROTOCOL.md §13): only for paired, pinned
  sessions whose hello asks, and only while "Allow file transfer" is on (the Network page; off
  stops a transfer under way). A device's file lands in `Downloads\Bridge` under a cleaned name
  (no path, no stream, no device name, ≤ 255 bytes), never replacing a file, through a `.part` file
  deleted on cancel, error or disconnect, with the mark of the web (zone 3) so SmartScreen and
  Office treat it as downloaded; it is never opened, and only its name and size are logged. At
  most 2 GB, one at a time, refused while the PC is locked. The PC sends only files the person at
  the PC picks in its own file dialog (a device asks with kind 203; the dialog opens in front);
  nothing is sent unpicked.
- No hardcoded credentials; pairing codes and QR secrets are generated per window from the OS CSPRNG
  (`BCryptGenRandom`).

## Review (Phase 5, 2026-11-28)

What was checked, and how; findings by severity at the end. Loopback-only test hosts throughout
(temporary data folder, `--bind 127.0.0.1`, no Bonjour), except the last Bonjour check.

**Fuzzing.** cargo-fuzz needs a nightly toolchain (none installed), so the fuzzers are std-only
mutation tests seeded from the golden vectors (`crates/sill-wire/tests/fuzz.rs`,
`crates/sill-net/tests/fuzz.rs`, engine `crates/sill-wire/tests/common/fuzz_core.rs`): bit flips,
byte changes, inserts, deletions, truncation, splices, interesting lengths and JSON values, deep
nesting; each input checked for a panic, an unbounded buffer, and our own output decoding again.
Targets: the frame header and `FrameReader` (session and pairing limits, fed in random pieces), all
23 JSON payload types, kind 43 (`audio::parse`, packets re-encoding exactly), app icons,
thumbnails, cursor shapes, parameter sets, versions; the pairing link, addresses, codes, base64url,
recognition tags, signed host info, the pairing method choice, the device gate's log lines from a
hello (no line breaks), viewports, the clipboard's and the settings' rules, the text cleaner. A
`cargo test` runs each for 0.2 s; the review ran 20 s each in release: 45 targets, about 722
million inputs, **no panic, no failed property**. `SILL_FUZZ_SECS` and `SILL_FUZZ_SEED` rerun them.

**Refusal paths** (upstream `Scripts/sillclient.py` through `tools/sillclient-win.py`, Python
`ssl`, Git's `openssl s_client`), all as designed:

| Path | Result |
|---|---|
| Wrong codes | `code` with triesLeft 4, 3, 2, 1, then "Pairing stopped after 5 wrong codes"; the right code after that is refused |
| Window used once | after one pairing, the same code is refused |
| No window open (pairing ALPN) | refused in the handshake, alert `certificate_unknown` |
| Unpaired key on `sill/1` | alert 46 `certificate_unknown` (Python and openssl), log "Refused … not trusted for sill/1" |
| Session header over 1 MiB | closed at once, "kind 200 announces 2000000 bytes, over the cap of 1048576" |
| Pairing header over 4 KiB | closed at once, "kind 19 announces 1048576 bytes, over the cap of 4096" |
| Pairing connection silent after the handshake | closed after 4.0 s, "no request in time" |
| TCP open, no ClientHello | closed after 10 s (127.0.0.1 had just proved a paired key: the known-address deadline; 4 s otherwise) |
| 40 connections opened and reset, then a session | the session is served |
| Nine sessions at the remote door | eight served, one goodbye `busy` |

**TLS** (`crates/sill-net/src/tls.rs`, checked live): TLS 1.3 only (`-tls1_2`: alert protocol
version); ring provider; no tickets (`send_tls13_tickets = 0`, no New Session Ticket seen, nothing
saved by `-sess_out`), no session store, no early data; client certificate mandatory, P-256 /
ECDSA-SHA256 only, trust by the key's pin inside the handshake; ALPN `sill/1` and `sill-pair/1`
only: another (`h2`) gets alert `no_application_protocol`, none is refused at the certificate.

**Binding and firewall against the installer.** Default listening: loopback, RFC 1918 / ULA, and
Tailscale; never public addresses (without `--allow-internet`), link-local or virtual adapters. The
installer's one rule: inbound TCP to `sill-host.exe`, Private profile only. The capture helper
(ADR-10) has no network: only the pipes the host hands it, in a kill-on-close job. There is no
SYSTEM helper (secure desktop is not built), so that review item has nothing to review yet.

Findings:

- **Medium, fixed:** Bonjour registered on every interface (`InterfaceIndex` 0), and the doors
  listened on a private-range address of a network Windows classes as Public (a café's or an
  airport's Wi-Fi hands out 192.168/16 too). Inbound connections there were already blocked (the
  Private-only rule, then pin-only TLS), but the PC announced its name and `_sill._tcp` to everyone
  on that network (Windows' own mDNS rules are on for Public too). Now LAN addresses on Public
  networks are not listened on by default (`bind::default_interfaces`, Network List Manager;
  Tailscale's addresses are kept, its peers are the person's own), and Bonjour registers once per
  bound LAN interface only, withdrawn within 10 s of an interface going (`server::advertise`).
  Checked: on this laptop Bonjour now advertises on the Wi-Fi alone (interface 10), not the Hyper-V
  switch or Tailscale. Turning a network Public needs administrator rights, so that path is
  covered by reading, not by a live test.
- **Low, accepted:** an address already listened on stays bound if its network later becomes Public
  (listeners are only ever added). The Private-only rule blocks it and Bonjour is withdrawn; a
  restart of the host drops it.
- **Info:** two older firewall rules, "sill-host.exe" and "sill-host" (Private, from Windows' first
  run prompt and an earlier manual command), are not Setup's and stay until Kamal decides.
- **Info:** the pairing ALPN outside a window is refused in the handshake like an unpaired key, as
  upstream's `DoorPolicy.trusts` does; the device reads it as "Not paired".
