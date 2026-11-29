**Bridge on a Mac as a Mac app (Mac Catalyst, Optimize for Mac), and the host shown as Bridge Host (2026-11-29, branch `task/mac-catalyst` from `task/duo-own-build` at e7076c8a). FORK EXTENSION.**

- Kamal (2026-11-29): "the app on the mac still looks like an ipad app". The iOS target now builds for Mac Catalyst
  with the Mac idiom (`SUPPORTS_MACCATALYST`, `TARGETED_DEVICE_FAMILY` 1,2,6, Designed for iPad off), the same
  bundle ID (`DERIVE_MACCATALYST_PRODUCT_BUNDLE_IDENTIFIER` NO), `PRODUCT_NAME[sdk=macosx*]` Bridge (Bridge.app, its
  menus say Bridge, and its process is not named "Sill" like the host's). Build 21.
- Entitlements, Mac only (`Sill-Catalyst.entitlements`): App Sandbox, network client, user-selected files,
  Downloads, and keychain-access-groups `$(AppIdentifierPrefix)com.appskamaldev.sill`. The sandbox is what carries the
  pairings over: a sandboxed Catalyst app with the Designed-for-iPad app's bundle ID gets its container (the UUID
  one), so `Sill.savedMacs` and the rig log are where they were; the access group gives it the same Keychain items.
  Verified: build 21 reconnected to the Windows host (KAMALELTAYEB over Tailscale) and streamed with no new pairing.
  The device key is "when unlocked": while the Mac's screen is locked, a dial says "This Mac has no key…" (seen
  2026-11-29 10:29 UTC); unlocking fixes it.
- Gated on `isMacCatalystApp` (true for an iPad app on a Mac too; `isiOSAppOnMac` is false under Catalyst) and
  `#if targetEnvironment(macCatalyst)`: no hinge API and no DataScannerViewController (the code is typed); the bar
  at `BarMetrics.mac`; Settings' switches as checkboxes (`MacCheckboxToggleStyle`, SwiftUI's `.checkbox` is not in
  Catalyst); menus (`BridgeMacMenus` in SillAppDelegate.swift): Bridge › Settings… ⌘,, File › Send File…/Get File…,
  View › Show Controls (and the system's Enter Full Screen ⌃⌘F), Connection › Disconnect; Format, Open Recent and
  the document items removed. Received files go to ~/Downloads/Bridge with Show in Finder.
- All devices: the phone's portrait row 1 has Files after Aa while the host takes files
  (`PhonePortraitLayout.row1Split`).
- The Mac host's visible name is "Bridge Host" (menus, status item, windows, Info.plist); the client calls the
  computer's app Bridge Host. Bundle ID, /Applications/Sill.app and Downloads › Bridge stay.
- Untested: keys, pointer, hover and scrolling to the host on Catalyst (no input was sent to the PC; whether the
  Mac's menu key equivalents such as ⌘C reach the host or the Edit menu needs a run against a test host); the open
  panel and Show in Finder by hand; the phone portrait Files button on a device.
