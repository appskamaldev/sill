# `file-transfer`

FORK EXTENSION (appskamaldev/sill, not upstream).

**Checks:** file transfer (docs/file-transfer-plan.md): kinds 200–203 and their numbers, headers that parse; FileOffer, FileStatus and FilePick JSON round-trips, nil fields left out, an unknown state read as error; FileChunk's binary layout, an empty, short or over-cap chunk refused; FileName.clean on hostile names (paths both ways, "..", hidden files, control and bidirectional characters, Windows' reserved characters, 255 bytes with the extension kept) and FileName.unique; the offer's answer (off, busy, over 2 GiB, no space); IncomingFile (gaps, overlaps, more than offered, progress every 1 MiB, done); OutgoingFile (the 2 MiB window, chunks of 256 KiB, statuses out of order); the negotiation (`takes`, `advertised`); a random model of a sender and a receiver over 2,000 files.

**Compiles:** `Sources/StreamProtocol/*.swift`
