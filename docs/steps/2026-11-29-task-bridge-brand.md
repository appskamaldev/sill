**Bridge's own icon and links, build 23 (2026-11-29, branch `task/bridge-brand` from `task/duo-own-build` at 29c20689). FORK EXTENSION.**

- Kamal (2026-11-29) chose icon option A, "Suspension". `iOSClient/Assets.xcassets/AppIcon.appiconset`: one 1024
  image with the iOS 18 dark and tinted appearances, for Debug, Release and Store, and the Mac Catalyst
  AppIcon.icns built from it. Sources in `design/bridge-icon/` (light, dark, tinted SVG). Upstream's AppIcon.png
  was the catalog's only Sill artwork; `design/AppIcon.svg` stays (the Mac host's and the README's).
- `SillLinks`: support https://bridge.appskamaldev.com/support, privacy …/privacy; the host download link (the
  footer's "Get Bridge Host", More's "Get Bridge Host for Mac or Windows") goes to support for now. "Get it at
  getsill.app" is gone. `appStoreText` is APP_STORE_URL_PLACEHOLDER (TODO: Bridge's App Store page once its
  record exists), so the update banner ("Update Bridge on this …") shows no link. About Bridge keeps Sill's
  attribution and the Apache-2.0 text. The Mac host's own getsill.app words (SillMenuBar) are untouched.
- Build 23: Debug/Release CURRENT_PROJECT_VERSION 23 (pbxproj), Store 23 (Store.xcconfig). Release installed on
  the Duo; the iPad was not attached. Catalyst Debug at /Applications/Bridge.app. Store archive
  ~/Library/Developer/Xcode/Archives/2026-11-29/Bridge-1.0-23.xcarchive and Bridge-1.0-23.ipa beside it
  (ExportOptions-bridge-export.plist). Not uploaded.
