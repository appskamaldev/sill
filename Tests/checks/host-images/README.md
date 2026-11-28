# `host-images`

**Checks:** a fork extension (appskamaldev/sill, not upstream): the pixel cap on the host's pictures (`HostImage`). A PNG whose header declares 20000×20000 (a real 4×4 PNG with its IHDR rewritten and its CRC recomputed, a few dozen bytes) and a real one-colour 2048×2048 PNG (a few kilobytes) are dropped as a thumbnail, an icon and a cursor; each kind's limit (thumbnail 1024, icon 512, cursor 256 pixels a side) is taken at the limit and refused one pixel past it, for the width and the height alone; real 256×256 and 64×64 PNGs and a 208×132 JPEG decode to their size; bytes that are not a picture, and empty bytes, give nothing.

**Compiles:** `iOSClient/HostImage.swift` (`swiftc`, ImageIO only)
