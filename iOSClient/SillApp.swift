import SwiftUI
import UIKit

@main
struct SillApp: App {
    /// Only `buildMenu(with:)`: the Mac's menus in the iPad's menu bar on iPadOS 26 (SillAppDelegate).
    @UIApplicationDelegateAdaptor(SillAppDelegate.self) var appDelegate

    var body: some Scene {
        WindowGroup {
            // iOS 27.1 on the iPhone Duo: the hinge for the layouts (DuoPostureReader); nothing
            // before iOS 27.1 or on a device without a hinge.
            ContentView()
                .readsDuoPosture()
                // FORK EXTENSION: on a Mac the window can be dragged small; never below what the layouts are made
                // for (the audit's M8: under 600 pt they take the phone's and the outer display's arrangements).
                .onAppear {
                    guard ProcessInfo.processInfo.isMacCatalystApp else { return }
                    for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
                        scene.sizeRestrictions?.minimumSize = CGSize(width: 760, height: 560)
                    }
                }
        }
    }
}
