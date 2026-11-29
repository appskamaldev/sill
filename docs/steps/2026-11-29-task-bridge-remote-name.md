**Bridge Remote on the Home Screen, build 24 (2026-11-29, branch `task/bridge-remote-name` from `task/duo-own-build` at 53fa55dd). FORK EXTENSION.**

- App Store Connect refused 1.0 (23): "90129: The bundle uses a bundle name or display name that is already
  taken." Its CFBundleName was "Sill" (PRODUCT_NAME = $(TARGET_NAME)), the original app's App Store name, with
  CFBundleDisplayName "Bridge". Kamal (2026-11-29) chose "Bridge Remote" for the store build and the dev build.
- Xcode's generated Info.plist sets CFBundleName from PRODUCT_NAME over `INFOPLIST_KEY_CFBundleName` and over a
  CFBundleName written in the Info.plist file (both tried: the archive still said "Sill"). So PRODUCT_NAME is
  "Bridge Remote" in Debug, Release and Store, for iOS and Mac Catalyst alike (the old
  `PRODUCT_NAME[sdk=macosx*]` Bridge is gone), and PRODUCT_MODULE_NAME stays Sill, so the Swift module and the
  target are unchanged. The product is "Bridge Remote.app", its executable "Bridge Remote".
  CFBundleDisplayName "Bridge Remote" (pbxproj Debug/Release, Store.xcconfig).
- Copy: prose keeps "Bridge". Formal names only: the About title and the More menu's item "About Bridge Remote",
  Settings' link "About Bridge Remote and Licences". The version line stays "Bridge 1.0 (24)".
- Build 24 (pbxproj and Store.xcconfig). Store archive
  ~/Library/Developer/Xcode/Archives/2026-11-29/Bridge-1.0-24.xcarchive, Bridge-1.0-24.ipa beside it
  (ExportOptions-bridge-export.plist; not uploaded): CFBundleName and CFBundleDisplayName "Bridge Remote",
  com.appskamaldev.bridge 1.0 (24), no extensions, no plist value "Sill" or "Bridge" in the ipa. Release installed
  on the Duo (Bridge Remote 0.6.3 (24)); the iPad was not attached. Catalyst Debug at /Applications/Bridge.app
  (the folder keeps its name; CFBundleName Bridge Remote, so the Mac's menus say "Bridge Remote").
