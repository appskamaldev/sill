import AppKit
import SillHostCore

/// FORK EXTENSION (docs/file-transfer-plan.md): the open dialog a device's Get File from Mac… asks for
/// (kind 203, HostFileTransfer.pickFiles). The modal-loop rule (AppDelegate's doc comment): it starts
/// from a run-loop Timer, never from the Task that asked, and it is NSOpenPanel's own window (`begin`,
/// not `runModal`), in front of every app, so a device streaming the Desktop sees it. Multiple choice;
/// files only. Main thread.
@MainActor
enum FilePicker {
    static func present(_ done: @escaping @Sendable ([URL]) -> Void) {
        let timer = Timer(timeInterval: 0, repeats: false) { _ in
            MainActor.assumeIsolated { show(done) }
        }
        RunLoop.main.add(timer, forMode: .common)
    }

    private static func show(_ done: @escaping @Sendable ([URL]) -> Void) {
        let panel = NSOpenPanel()
        panel.title = "Send to Device"
        panel.message = "Choose files to send to your device."
        panel.prompt = "Send"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.resolvesAliases = true
        panel.level = .floating
        NSApp.activate(ignoringOtherApps: true)
        panel.begin { response in
            done(response == .OK ? panel.urls : [])
        }
        panel.orderFrontRegardless()
    }
}
