**Sill Dev audit fixes: the night's UI, UX, accessibility, performance and security findings (2026-11-28, branch
`task/audit-fixes` from `task/duo-own-build` at 04f0396f). FORK EXTENSION, our fork only.** Client only; nothing
on the wire changes, and a Mac host is served as before except where a finding was about it (its words).

- **Security and performance.** `HostImage` decodes the host's thumbnails, icons and cursor shapes on the network
  queue with a pixel cap read from the header first (1024, 512 and 256 px a side); at most 256 icons a session; the
  window list's `macName` goes through `SafeText.label` (64). Opus: a packet whose TOC length is not the format's
  `framesPerPacket` is refused; `primingFrames` is clamped to 4800. Full screen's keys button and panel draw a solid
  fill (no live material over the video, no shadow). The sill:// URL type's name is `com.appskamaldev.sill.pair`;
  the DEBUG rig log restarts past 1 MB and its os_log lines are private.
- **Words by host.** Before a connection the copy says "your computer" or "that computer" and "open pairing in
  Sill"; after it, the host's word (`StreamClient.hostLabel`: "the PC" when a Windows host sent no name). A Mac
  running the iPad app calls itself "Mac" (`deviceWord`, Settings' "This Mac", "Pair This Mac…").
- **A Windows host's Settings.** It ignores kind 17 until its Phase 2, so Quality, Resolution, Frame Rate and
  Prioritize show its values read-only under "Set on the PC for now."; Virtual Display and Three-Finger Gestures are
  left out; Send Audio reads "Not available from a PC yet."; the persistence line says "‹name› keeps these until
  Sill quits there." (for a Mac's CLI too).
- **Use Picture as Trackpad.** The footnote by device: only an iPad's mentions the pause. A Mac shows no row. While
  on and paused, "Paused now: a mouse or trackpad is connected." under it, and a short notice over the stream when
  it pauses or comes back (VoiceOver hears it as before).
- **Full screen's way out.** The keys panel has Show Controls at its top: the way back with a mouse, a trackpad or on
  a Mac. The footnote says so. No Shake row on a Mac.
- **UI.** Pairing uses text styles (Dynamic Type) and the Welcome screen's pill for Pair; AccentColor has
  SillAccent's values; Settings' switches use the light SillAccent as their track in both appearances. Home: the
  hero's picture is at most a third of the screen (260 pt), a wide iPad or Mac window gets 960 pt and three columns,
  + and ⋯ are pinned above the list, the footer shows on the first run only (its links and the version are in ⋯),
  Add Computer's title matches the gallery's. Mac: 760×560 minimum window, the compact bar. Hover effects on cards,
  toolbar circles and bar buttons. Lows: window-control labels 11 pt in 44 pt targets, Reduce Motion stops the held
  thumbnail's wiggle, the drawer has an escape action, the clipboard chip's Dismiss has a 44 pt target, a PC's
  Windows key has one name ("⊞ Win", "Windows key"), shortcut titles in Title Case.

**Product choices (the simplest sensible option, Kamal away; ux.md's questions).**
1. A QR code on the PC (Q1): not assumed. The card says "On a PC, enter the code instead."
2. Rows a PC cannot use (Q2): hidden; rows it shows but cannot change yet (Quality and the rest), read-only.
3. Use Picture as Trackpad on a Mac (Q3): the row is hidden; its pointer always points directly.
4. Keeping it on with a Magic Keyboard (Q4): no override switch (a feature, left).
5. Whether the Windows host says it takes changes (Q5): it does not; the client keys on `hostPlatform`.
6. Saving the host's kind per saved computer (Q6): left (a feature, F4); before a connection the copy is neutral.
7. Renaming Use Picture as Trackpad (Q7): kept, Kamal's name.
- Pairing errors drop the Mac's menu name ("Pair iPhone or iPad…") for "open pairing in Sill", since the host may be
  a PC; Add Computer's main line keeps it for a Mac and adds the PC's way.

**Left.** A hardware shortcut for Show Controls (the stream's input view forwards every key to the host first, so a
key command there needs its own design); NavigationStack for the home screen; menu commands (⌘N) on a Mac; iOS 26
glass on the keys button; the trackpad's printed instructions fading after a few sessions; per-host kind saved
(F4); the Windows host's own pairing line (Rust, windows/); one copy per video frame and two arrays per audio packet
(P2, P3); a limit on format changes (P4); universal links (S5). The Opus length guard is proven by its TOC cases;
Apple's converter already refuses the relabelled packet the check makes, so no mutant of the guard itself can fail
the check.

**Checks.** New `host-images` (38 checks, 8 mutants). Mutants for `audio-opus` (7), `host-keys` (13),
`home-gallery` (11) and `windows-rig` (10), all caught. `compatibility` decodes a hello with `pcKeys` and a list
with an unknown `hostPlatform`. The words' checks (goodbye, home-device, home-model, policy, remote-rules, tour,
full-screen) follow the new copy. `Tests/windowsrig/run.sh` takes `RIG_ARGS` for harness screenshots.

**Round 2 (branch `task/audit-fixes-2` from `task/duo-own-build` at 5f8ba269; build 17).** The Windows host shows a QR
code too, so Add Computer reads "Show Sill’s pairing code on your computer (on a Mac, choose Pair iPhone or iPad… in
the Sill menu; on a PC, open Pair), then point this ‹device› at it." and the welcome line is "Open Sill on your Mac or
PC and show its pairing code." Forget's status, the pairing fallback and an older home row's status no longer say
"Mac". The stream bar's labels, the Aa ruler's detents and value, the window controls' labels and Menus' label use
text styles capped at xLarge (the bar keeps its size); the locked lines and the drawer search use `.subheadline`.
The clipboard chip's Dismiss is a 44 × 44 pt frame. The seven Release `print`s that named a host go through
`releaseQuietLog` (DEBUG only). Spotlight's "on the Mac" stays: it is offered only for a Mac host.
