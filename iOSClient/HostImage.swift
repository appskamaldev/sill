import CoreGraphics
import Foundation
import ImageIO

/// FORK EXTENSION: the host's small pictures (window thumbnails, app icons, cursor shapes), decoded with a
/// pixel cap. The 4 MB message cap limits bytes, not pixels: a tiny PNG can declare 20000×20000, which is
/// about 1.6 GB once drawn. Each picture's size is read from its header first, and one past its kind's
/// limit is dropped before anything is decoded. What passes is decoded here, on the network queue, so
/// SwiftUI never decodes a host's picture on the main thread. ImageIO only (Tests/checks/host-images).
enum HostImage {
    enum Kind {
        case thumbnail, icon, cursor

        /// The longest side allowed, in pixels. A Mac sends 208×132 thumbnails, 64 px icons and cursors at
        /// twice their point size; each limit leaves room for a host that sends more.
        var maxSide: Int {
            switch self {
            case .thumbnail: return 1024
            case .icon: return 512
            case .cursor: return 256
            }
        }
    }

    /// The picture, decoded, or nil when it is not a picture or is larger than `kind` allows.
    static func decode(_ data: Data, kind: Kind) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetCount(source) > 0,
              let size = pixelSize(source), fits(size, kind: kind) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
    }

    /// Whether a picture of `size` pixels may be decoded as `kind`.
    static func fits(_ size: (width: Int, height: Int), kind: Kind) -> Bool {
        size.width > 0 && size.height > 0 && size.width <= kind.maxSide && size.height <= kind.maxSide
    }

    /// The width and height the picture's header declares, before any decoding.
    static func pixelSize(_ source: CGImageSource) -> (width: Int, height: Int)? {
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int else { return nil }
        return (width, height)
    }
}
