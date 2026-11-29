import Foundation

/// Where Bridge sends people outside the app, written once. FORK EXTENSION (Kamal, 2026-11-29): Bridge's
/// own site, bridge.appskamaldev.com, in place of upstream Sill's getsill.app and its App Store page.
enum SillLinks {
    /// The site.
    static let site = URL(string: "https://bridge.appskamaldev.com")!
    /// Help, and how to reach the developer, which guideline 1.5 wants inside the app as well as
    /// behind App Store Connect's Support URL (the connect screen's footer).
    static let support = site.appending(path: "support")
    /// Where Bridge Host for Mac or Windows is got: the support page, for now (Kamal, 2026-11-29).
    static let download = support
    /// The privacy policy, which guideline 5.1.1(i) wants linked inside the app as well as in
    /// App Store Connect (the connect screen's footer).
    static let privacy = site.appending(path: "privacy")

    /// Bridge's App Store page, https://apps.apple.com/app/id‹Apple ID›: the link under an update
    /// notice (a goodbye "update"). While the placeholder stays, no link shows and the notice's own
    /// words say what to do.
    /// TODO: Bridge's App Store page once its record exists (Kamal, 2026-11-29).
    static let appStoreText = "APP_STORE_URL_PLACEHOLDER"

    /// An https URL from `appStoreText`, else nil. DEBUG: `-SillAppStoreURL <url>` replaces it.
    static var appStore: URL? {
        #if DEBUG
        if let override = UserDefaults.standard.string(forKey: "SillAppStoreURL"), let url = https(override) { return url }
        #endif
        return https(appStoreText)
    }

    private static func https(_ text: String) -> URL? {
        guard let url = URL(string: text), url.scheme == "https", let host = url.host, !host.isEmpty else { return nil }
        return url
    }
}
