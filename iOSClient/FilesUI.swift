import SwiftUI
import UIKit
import PhotosUI
import UniformTypeIdentifiers
import StreamProtocol

// FORK EXTENSION (appskamaldev/sill, not upstream): file transfer's views (DeviceFiles; docs/file-transfer-plan.md):
// the Files menu (the bars' button and the full-screen keys panel's row), the progress chip, and the pickers.

/// The Files menu's three items. Each only sets what DeviceFiles shows next (a picker sheet, or the pick
/// sent), so the menu works from a panel that closes as it is chosen.
struct FilesMenuItems: View {
    @ObservedObject var files: DeviceFiles

    var body: some View {
        Button { files.picker = .document } label: {
            Label(FileTransfer.Copy.sendFile(files.hostWord), systemImage: "doc")
        }
        Button { files.picker = .photos } label: {
            Label(FileTransfer.Copy.sendPhotos, systemImage: "photo.on.rectangle")
        }
        Button { files.getFile() } label: {
            Label(FileTransfer.Copy.getFile(files.hostWord), systemImage: "square.and.arrow.down")
        }
    }
}

/// The bars' Files button: a menu with the bar button's look.
struct FilesBarButton: View {
    @ObservedObject var files: DeviceFiles
    let width: CGFloat
    let height: CGFloat
    var radius: CGFloat = 16
    var spacing: CGFloat = 4

    var body: some View {
        Menu {
            FilesMenuItems(files: files)
        } label: {
            VStack(spacing: spacing) {
                Image(systemName: "folder")
                    .font(.system(size: 22))
                    .foregroundStyle(Palette.text)
                Text(FileTransfer.Copy.menuTitle)
                    .font(.caption2.weight(.medium))
                    .dynamicTypeSize(...DynamicTypeSize.xLarge)
                    .minimumScaleFactor(0.8)
                    .foregroundStyle(Palette.barLabel)
            }
            .frame(width: width, height: height)
            .background(RoundedRectangle(cornerRadius: radius, style: .continuous).fill(Palette.control))
            .contentShape(.hoverEffect, RoundedRectangle(cornerRadius: radius, style: .continuous))
            .hoverEffect(.highlight)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Files")
        .accessibilityHint("Send a file or photos to the \(files.hostWord), or get a file from it.")
    }
}

/// The Files button where its host takes files, nothing otherwise: it observes DeviceFiles itself, so a bar
/// that does not redraws when the host's list changes.
struct FilesBarSlot: View {
    @ObservedObject var files: DeviceFiles
    let width: CGFloat
    let height: CGFloat
    var radius: CGFloat = 16
    var spacing: CGFloat = 4

    var body: some View {
        if files.available {
            FilesBarButton(files: files, width: width, height: height, radius: radius, spacing: spacing)
                .transition(.opacity)
        }
    }
}

/// `content` with whether the host takes files, redrawn when that changes (the phone's portrait row 1, whose
/// widths depend on it).
struct FilesAvailability<Content: View>: View {
    @ObservedObject var files: DeviceFiles
    @ViewBuilder let content: (Bool) -> Content
    var body: some View { content(files.available) }
}

/// The full-screen keys panel's Files row, where its host takes files.
struct FilesPanelSlot: View {
    @ObservedObject var files: DeviceFiles
    var body: some View {
        if files.available { FilesPanelRow(files: files) }
    }
}

/// The full-screen keys panel's Files row.
struct FilesPanelRow: View {
    @ObservedObject var files: DeviceFiles

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        Menu {
            FilesMenuItems(files: files)
        } label: {
            Label(FileTransfer.Copy.menuTitle, systemImage: "folder")
                .labelStyle(.titleAndIcon)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(Palette.text)
                .frame(maxWidth: .infinity, minHeight: 44)
                .background(shape.fill(Palette.control))
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .accessibilityLabel("Files")
        .accessibilityHint("Send a file or photos to the \(files.hostWord), or get a file from it.")
    }
}

/// The transfer's chip: what goes or comes, its progress and Cancel; then Sent, or Saved with Share, or the
/// error in plain words. VoiceOver reads it as one element with its actions.
struct FilesChip: View {
    @ObservedObject var files: DeviceFiles

    var body: some View {
        if let chip = files.chip {
            HStack(spacing: 10) {
                icon(chip)
                VStack(alignment: .leading, spacing: 3) {
                    Text(chip.title)
                        .font(.subheadline.weight(.semibold))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(chip.detail)
                        .font(.caption)
                        .foregroundStyle(Palette.muted)
                        .lineLimit(2)
                    if chip.state == .active {
                        ProgressView(value: chip.fraction)
                            .progressViewStyle(.linear)
                            .tint(Palette.accent)
                    }
                }
                .frame(maxWidth: 260, alignment: .leading)
                if chip.state == .active {
                    Button { files.cancel() } label: {
                        Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(Palette.muted)
                    }
                    .buttonStyle(.plain)
                    .frame(minWidth: 44, minHeight: 44)
                    .accessibilityLabel("Cancel")
                } else {
                    if let saved = chip.saved {
                        #if targetEnvironment(macCatalyst)
                        // FORK EXTENSION: on a Mac the file is in Downloads; Finder shows it.
                        Button("Show in Finder") { DeviceFiles.showInFinder(saved) }
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(Palette.accent)
                            .buttonStyle(.plain)
                            .padding(.horizontal, 6)
                            .frame(minHeight: 32)
                        #else
                        ShareLink(item: saved) { Image(systemName: "square.and.arrow.up").font(.title3) }
                            .frame(minWidth: 44, minHeight: 44)
                            .accessibilityLabel("Share")
                        #endif
                    }
                    Button { files.dismissChip() } label: {
                        Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(Palette.muted)
                    }
                    .buttonStyle(.plain)
                    .frame(minWidth: 44, minHeight: 44)
                    .accessibilityLabel("Dismiss")
                }
            }
            .foregroundStyle(Palette.text)
            .padding(.leading, 12)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(Palette.control))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.white.opacity(0.12)))
            .environment(\.colorScheme, .dark)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(spoken(chip))
            .onAppear { announce(chip) }
            .onChangeCompat(of: chip.state) { _, _ in announce(chip) }
        }
    }

    private func icon(_ chip: DeviceFiles.Chip) -> some View {
        let name: String
        switch chip.state {
        case .active: name = chip.outgoing ? "arrow.up.doc" : "arrow.down.doc"
        case .done: name = "checkmark.circle.fill"
        case .failed: name = "exclamationmark.triangle.fill"
        }
        return Image(systemName: name)
            .font(.title3)
            .foregroundStyle(chip.state == .failed ? Color.orange : Palette.accent)
            .accessibilityHidden(true)
    }

    private func spoken(_ chip: DeviceFiles.Chip) -> String {
        chip.state == .active ? "\(chip.title), \(Int(chip.fraction * 100)) percent" : "\(chip.title). \(chip.detail)"
    }

    private func announce(_ chip: DeviceFiles.Chip) {
        guard chip.state != .active else { return }
        UIAccessibility.post(notification: .announcement, argument: "\(chip.title). \(chip.detail)")
    }
}

extension View {
    /// The Files pickers, presented over the stream screen.
    func filesPickers(_ files: DeviceFiles) -> some View {
        modifier(FilesPickers(files: files))
    }
}

private struct FilesPickers: ViewModifier {
    @ObservedObject var files: DeviceFiles

    func body(content: Content) -> some View {
        content.sheet(item: $files.picker) { picker in
            switch picker {
            case .document:
                DocumentPicker { urls in files.sendFiles(urls, temporary: true) }
                    .ignoresSafeArea()
            case .photos:
                PhotoPicker { urls in files.sendFiles(urls, temporary: true) }
                    .ignoresSafeArea()
            }
        }
    }
}

/// The document picker, as copies (into the app's temporary inbox; DeviceFiles deletes each once sent).
private struct DocumentPicker: UIViewControllerRepresentable {
    let picked: ([URL]) -> Void

    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let vc = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: true)
        vc.allowsMultipleSelection = true
        vc.delegate = context.coordinator
        return vc
    }
    func updateUIViewController(_ vc: UIDocumentPickerViewController, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator(picked) }

    final class Coordinator: NSObject, UIDocumentPickerDelegate {
        let picked: ([URL]) -> Void
        init(_ picked: @escaping ([URL]) -> Void) { self.picked = picked }
        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { picked(urls) }
    }
}

/// Photos (PHPicker: no library permission), each as its original file (`.current`: no conversion), copied
/// into the temporary folder before the picker's own copy goes.
private struct PhotoPicker: UIViewControllerRepresentable {
    let picked: ([URL]) -> Void

    func makeUIViewController(context: Context) -> PHPickerViewController {
        var config = PHPickerConfiguration()
        config.selectionLimit = 0
        config.preferredAssetRepresentationMode = .current
        let vc = PHPickerViewController(configuration: config)
        vc.delegate = context.coordinator
        return vc
    }
    func updateUIViewController(_ vc: PHPickerViewController, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator(picked) }

    final class Coordinator: NSObject, PHPickerViewControllerDelegate {
        let picked: ([URL]) -> Void
        init(_ picked: @escaping ([URL]) -> Void) { self.picked = picked }

        func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
            picker.dismiss(animated: true)
            let group = DispatchGroup()
            let lock = NSLock()
            var urls: [(Int, URL)] = []
            for (i, result) in results.enumerated() {
                let provider = result.itemProvider
                guard let type = provider.registeredTypeIdentifiers.first(where: { UTType($0)?.conforms(to: .data) == true })
                        ?? provider.registeredTypeIdentifiers.first else { continue }
                group.enter()
                provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in
                    defer { group.leave() }
                    guard let url else { return }
                    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("SillSend-\(UUID().uuidString)", isDirectory: true)
                    let copy = dir.appendingPathComponent(url.lastPathComponent)
                    do {
                        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                        try FileManager.default.copyItem(at: url, to: copy)
                        lock.lock(); urls.append((i, copy)); lock.unlock()
                    } catch {}
                }
            }
            group.notify(queue: .main) { [picked] in
                let ordered = urls.sorted { $0.0 < $1.0 }.map(\.1)
                if !ordered.isEmpty { picked(ordered) }
            }
        }
    }
}
