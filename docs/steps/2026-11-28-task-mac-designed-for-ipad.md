**Sill Dev on a Mac, as an iPad app: the Mac's mouse points and its keyboard types (2026-11-28, branch `task/mac-designed-for-ipad` from `task/duo-own-build` at ef127e8e). FORK EXTENSION.**
Kamal: the Mac controls the Windows PC by running Sill Dev (com.appskamaldev.sill, team J3Y4KGGCDX) on this
Apple-silicon Mac as "Mac (Designed for iPad)". Client only, no wire change.

- **Signing.** `SUPPORTS_MAC_DESIGNED_FOR_IPHONE_IPAD` was already YES. `-allowProvisioningUpdates
  -allowProvisioningDeviceRegistration` registered this Mac (provisioning UDID 00006000-001C19D82292401E) in the
  team's iOS profile (Kamal approved). No bundle ID, entitlement or other signing change.
- **What changed (gated on `ProcessInfo.isiOSAppOnMac`).** `FullScreenPolicy.pointerDeviceCounts(…, onMac:)`: on a
  Mac the Mac's own mouse or trackpad always counts, so the picture points directly (the iPad-with-a-mouse path) and
  Use Picture as Trackpad pauses, never the overlay. `HardwareKeyboardPolicy.keyboardAttached(gameController:onMac:)`:
  on a Mac the keyboard always counts, so keys go to the host as an iPad's Magic Keyboard's do, ⌘ as Ctrl kept.
  Scrolling is the iPad's own scroll-event path (continuous for the trackpad, discrete for a wheel); the viewport
  follows the window (a resize sent a new one); the window opens at macOS's default for an iPad app (1024×800 pt).
- **Running it.** xcodebuild's `Debug-iphoneos/Sill.app` will not `open` on its own ("incorrect executable format");
  wrapped as macOS installs it (`X.app/Wrapper/Sill.app` and a `WrappedBundle` symlink to it) it opens, and
  `open -n X.app --args -SillPairAddress … -SillPairCode …` takes the rig's arguments. The rig's log is in
  `~/Library/Containers/<uuid>/Data/Documents/sill-rig.log`. Views are scaled about 0.77 on the Mac, so the
  viewport is in larger points than the window.
- **Verified.** `Tests/checks/run-all.sh full-screen hardware-keyboard` passed, mutants 90/90 and 39/39. Built for
  `platform=macOS,variant=Designed for iPad`. Paired by code with the Windows host on Kamal's laptop over
  Tailscale, connected (hostPlatform windows), the PC's desktop streamed in the Mac window (screencapture -l).
  Not tested: input to the PC (clicks, keys, scrolling), iPhone and iPad (the gate is false there).
