# File transfer: FORK EXTENSION (Kamal, 2026-11-29)

Goal: copy files both ways between a device (iPhone, iPad, or Bridge, the fork's device app, on the Mac) and a host
(the Windows host, and our own fork build of the Mac host). Additive only; nothing new goes to a
peer that didn't say it takes it.

## Negotiation
- Device → host: `Hello.files: 1` (optional Int; the generation).
- Host → device: `WindowList.files: 1` (optional Int, like `hostPlatform`).
- Kinds 200–203 are sent only when both sides said 1. An older peer never sees them. Use kinds
  ≥200 so they can't collide with upstream's future numbers; an old peer's parseHeader skips them
  as `unknown`.

## Kinds (14-byte header as usual)
- **200 fileOffer** (JSON, either way): `{"id":UInt32,"name":String,"size":UInt64,"type":String?}`
  - `id` is unique per sender per connection.
  - `name` is the basename only. The receiver strips any path, cleans it with SafeText (≤255
    bytes UTF-8, no control or separator characters) and never trusts it.
  - `size` must be ≤ 2 GiB (2147483648), or the receiver refuses it with an error.
- **201 fileChunk** (binary): `id` u32 BE, `offset` u64 BE, then the data.
  - At most 256 KiB of data per chunk, which keeps the device→host payload under the 1 MiB cap.
  - Chunks go in order; any gap or overlap is an error.
- **202 fileStatus** (JSON, either way): `{"id":UInt32,"state":String,"received":UInt64?,"message":String?}`
  - `state` is one of `accept`, `progress`, `done`, `cancel` or `error`. An unknown state counts
    as `error`.
  - The receiver answers each offer with `accept` or `error` (too big, disk full, turned off).
  - The receiver sends `progress` with `received` every 1 MiB.
  - The receiver sends `done` after writing the last byte and fsync.
  - Either side may send `cancel` at any time.
  - `filePick` with no choice gets `cancel` with id 0.
- **203 filePick** (device → host, JSON `{}`): the host shows its OS open dialog on the computer
  screen, in front so the device sees it in the stream (NSOpenPanel / IFileOpenDialog). Multiple
  selection is allowed. Each chosen file is sent with 200/201. At most one pick dialog at a time.

## Flow control (video first)
- The sender keeps ≤ 2 MiB unacknowledged: bytes sent minus the last `progress.received`.
- Chunks have the lowest priority: a host never delays a video frame for a chunk.
  - Host: queue chunks behind frames, ≤1 chunk in flight in the send loop.
  - Device: send from a background queue on the same connection.
- One transfer at a time per direction; others queue.

## Receiving side
- **Host:** writes `Downloads/Bridge/<name>` (the fork's name since 2026-11-29; it was `Downloads/Sill`). If the name exists, it adds " (2)", " (3)" and so on;
  it never overwrites. It writes to a `.part` file and renames it at `done`, and deletes the
  `.part` on cancel, error or disconnect.
  - Windows sets mark-of-the-web (Zone.Identifier ZoneId=3).
  - The Mac sets `com.apple.quarantine`.
  - It never opens or runs the file.
  - It logs the name and size only, never the contents.
- **Device:** writes into the app's `Documents/Received/`, visible in the Files app (Info.plist
  `UIFileSharingEnabled` + `LSSupportsOpeningDocumentsInPlace`). When the file is done, it shows
  "Saved to Files › Bridge" and a Share button. There's a free-space check before `accept`.
- Host setting: "Allow file transfer", default on. It is reported to the device in WindowList by
  sending `files:0` when it's off, so the device hides the UI.

## Device UI
- A **Files** button in the stream bar and in the full-screen keys panel opens a menu:
  - "Send File to <PC/Mac>…" (document picker);
  - "Send Photos…" (PHPicker, the original file);
  - "Get File from <PC/Mac>…" (sends 203; the open dialog appears on the streamed screen).
- A small progress chip that can be cancelled. Errors are in plain words. VoiceOver labels.
- On the Mac (Designed for iPad), the same menu.

## Checks
- Pure codec checks for 200–203, with round-trips and hostile cases: path names, oversize, a
  chunk gap, an unknown state, an over-cap chunk.
- Compatibility: an old hello or list with no `files` gets no file kinds; the old shapes decode.
- Golden vectors so the Windows Rust side matches the Swift shapes exactly.

## As built on the Apple side (2026-11-29)
- Wire and rules: `Sources/StreamProtocol/FileTransfer.swift` (FileOffer, FileStatus, FilePick, FileChunk,
  FileName, IncomingFile, OutgoingFile, FileOfferAnswer, the words). Checked by `Tests/checks/file-transfer`
  (with mutants) and `Tests/checks/compatibility`.
- Golden vectors for the Windows host: `docs/file-transfer-vectors.json`, written by
  `Scripts/file-transfer-vectors/run.sh`.
- Two clarifications (sent to the main session): ids are per sender, so a device numbers its sends from 1
  and a host from 0x8000_0001; a receiver that gets `cancel` first looks for an incoming file of that id,
  then an outgoing one. An empty file is accepted and then `done` at once, with no chunks.
- Names: after the last "/" or "\", SafeText.label, each of `: * ? " < > |` becomes "_", leading and
  trailing dots and spaces trimmed, "file" when empty, at most 255 bytes cut by characters with an
  extension of up to 16 bytes kept; a taken name becomes "stem (2).ext", "stem (3).ext"… Windows may
  also deal with its reserved device names (CON, NUL…) itself.
- Mac host: `Sources/SillHost/HostFileTransfer.swift` (its own queue; chunks out through
  `StreamServer.sendFileChunk`, one in flight, only while no frame of that device is in flight, never
  counted against a remote link's pacing); Sill.app's open dialog: `Sources/SillMenuBar/FilePicker.swift`;
  Settings › General › "Allow file transfer" (`HostConfig.allowFileTransfer`, defaults key
  `allowFileTransfer`). Refused while the Mac is locked; the locked list drops `files`.
- Test hooks (synthetic hosts only): `SILL_TEST_FILES_DIR` (where files land; a temporary folder
  otherwise, never Downloads), `SILL_TEST_FILE_PICK` (colon-separated paths a pick sends, no dialog).
  Test device: `Scripts/sillfiles.py PORT send FILE | get DIR | offer NAME SIZE | gap`.
- Loopback result: 5 MiB each way, SHA-256 equal; a second send became "up (2).bin"; a hostile name
  "../../evil/.hidden:x" was written as "hidden_x"; over 2 GiB refused; a gap refused and its .part deleted;
  com.apple.quarantine set.
