import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

var checks = 0, failures = 0
func check(_ ok: Bool, _ what: String) {
    checks += 1
    if !ok { failures += 1; print("FAIL: \(what)") }
}

/// A real picture of `width`×`height` in `type`'s format, made with ImageIO.
func picture(_ width: Int, _ height: Int, _ type: UTType = .png) -> Data {
    let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
    ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
    let out = NSMutableData()
    let dest = CGImageDestinationCreateWithData(out, type.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, ctx.makeImage()!, nil)
    CGImageDestinationFinalize(dest)
    return out as Data
}

func crc32(_ bytes: [UInt8]) -> UInt32 {
    var c: UInt32 = 0xFFFF_FFFF
    for b in bytes {
        c ^= UInt32(b)
        for _ in 0..<8 { c = c & 1 != 0 ? 0xEDB8_8320 ^ (c >> 1) : c >> 1 }
    }
    return c ^ 0xFFFF_FFFF
}

/// A small PNG whose IHDR declares `width`×`height` (its pixels stay a 4×4 picture's): a "bomb" header.
func declaring(_ width: UInt32, _ height: UInt32) -> Data {
    var b = [UInt8](picture(4, 4))
    // Signature (8), length (4), "IHDR" (4), then width and height, big-endian; the CRC covers type and data (17).
    precondition(String(decoding: b[12..<16], as: UTF8.self) == "IHDR")
    for (i, v) in [width, height].enumerated() {
        for k in 0..<4 { b[16 + 4 * i + k] = UInt8(truncatingIfNeeded: v >> (24 - 8 * k)) }
    }
    let crc = crc32(Array(b[12..<29]))
    for k in 0..<4 { b[29 + k] = UInt8(truncatingIfNeeded: crc >> (24 - 8 * k)) }
    return Data(b)
}

// The header is read before anything is decoded.
// (ImageIO reads no size at all from a huge header over a few bytes of pixels; either way nothing is decoded.)
// A real 2048×2048 PNG, one colour: 16 MB drawn, a few kilobytes sent.
let bomb = declaring(20_000, 20_000)
let flat = picture(2048, 2048)
check(flat.count < 200_000, "the 2048×2048 PNG is small (\(flat.count) bytes)")
if let source = CGImageSourceCreateWithData(flat as CFData, nil), let size = HostImage.pixelSize(source) {
    check(size.width == 2048 && size.height == 2048, "its header reads 2048×2048 (\(size))")
} else { check(false, "its header reads at all") }
check(bomb.count < 200, "the 20000×20000 PNG is small (\(bomb.count) bytes)")
for kind in [HostImage.Kind.thumbnail, .icon, .cursor] {
    check(HostImage.decode(flat, kind: kind) == nil, "the 2048×2048 PNG dropped as \(kind)")
    check(HostImage.decode(bomb, kind: kind) == nil, "the 20000×20000 PNG dropped as \(kind)")
}

// Each kind's limit, for the width and the height alone.
for (kind, side) in [(HostImage.Kind.thumbnail, 1024), (.icon, 512), (.cursor, 256)] {
    check(kind.maxSide == side, "\(kind)'s limit is \(side) (\(kind.maxSide))")
    check(HostImage.fits((side, side), kind: kind), "\(kind) at \(side)×\(side) taken")
    check(!HostImage.fits((side + 1, 1), kind: kind), "\(kind) one pixel too wide refused")
    check(!HostImage.fits((1, side + 1), kind: kind), "\(kind) one pixel too tall refused")
    check(!HostImage.fits((0, 10), kind: kind) && !HostImage.fits((10, 0), kind: kind), "\(kind) of no size refused")
    check(HostImage.decode(declaring(UInt32(side + 1), 4), kind: kind) == nil, "\(kind): a header \(side + 1) wide dropped")
    check(HostImage.decode(declaring(4, UInt32(side + 1)), kind: kind) == nil, "\(kind): a header \(side + 1) tall dropped")
}

// Real pictures decode at their size.
let icon = HostImage.decode(picture(64, 64), kind: .icon)
check(icon?.width == 64 && icon?.height == 64, "a 64×64 icon decodes (\(icon.map { "\($0.width)×\($0.height)" } ?? "nil"))")
let big = HostImage.decode(picture(256, 256), kind: .icon)
check(big?.width == 256, "a 256×256 icon decodes")
let cursor = HostImage.decode(picture(256, 256), kind: .cursor)
check(cursor?.width == 256, "a 256×256 cursor decodes")
check(HostImage.decode(picture(300, 20), kind: .cursor) == nil, "a 300-pixel-wide cursor dropped")
let thumb = HostImage.decode(picture(208, 132, .jpeg), kind: .thumbnail)
check(thumb?.width == 208 && thumb?.height == 132, "a 208×132 JPEG thumbnail decodes")
check(HostImage.decode(picture(1100, 600, .jpeg), kind: .thumbnail) == nil, "a 1100-pixel-wide thumbnail dropped")

// Not a picture.
check(HostImage.decode(Data("not a picture".utf8), kind: .icon) == nil, "text gives nothing")
check(HostImage.decode(Data(), kind: .thumbnail) == nil, "no bytes give nothing")

print("host-images: \(checks - failures) of \(checks) checks passed")
exit(failures == 0 ? 0 : 1)
