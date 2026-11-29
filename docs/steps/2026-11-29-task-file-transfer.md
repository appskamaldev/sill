**File transfer both ways, FORK EXTENSION (2026-11-29, branch `task/file-transfer` from `task/duo-own-build` at 54f8ff08).**

- What: kinds 200–203 between a device and a host that both say `files` 1 (Kamal, 2026-11-29: "Both ways",
  "PC and Mac now"). The plan and its as-built notes: docs/file-transfer-plan.md. The Windows host builds the
  same from docs/file-transfer-vectors.json (Scripts/file-transfer-vectors/run.sh).
- Device (Sill Dev build 18): DeviceFiles (its own queue, the session's one door), the Files menu in the
  landscape bar, the iPad/Duo portrait bar and the full-screen keys panel (not the phone's portrait rows,
  whose widths are fixed), the chip at the top (Cancel, Share, plain errors, VoiceOver), the document picker and
  PHPicker (original files), Documents/Received (UIFileSharingEnabled, LSSupportsOpeningDocumentsInPlace).
  DEBUG hooks: `-SillSendFile <path>`, `-SillGetFile 1`.
- Mac host: HostFileTransfer, StreamServer.sendFileChunk (behind frames), Sill.app's FilePicker (a run-loop
  Timer, NSOpenPanel.begin) and Settings › General › Allow file transfer.
- Verified: Tests/checks/file-transfer (with mutants) and compatibility; loopback with Scripts/sillfiles.py,
  5 MiB each way, SHA-256 equal; the Designed-for-iPad build against a synthetic loopback host with the DEBUG
  hooks, 5 MiB each way, SHA-256 equal.
- Untested: the pickers, the chip and Share by hand; the NSOpenPanel on a real Mac host; a transfer during a
  move between connections; the Windows host.
