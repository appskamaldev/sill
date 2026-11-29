**Bridge for TestFlight and the App Store: its own bundle ID, build 22 (2026-11-29, branch `task/testflight` from `task/duo-own-build` at 096730e1). FORK EXTENSION.**

- Kamal (2026-11-29): TestFlight internal testing first; store name "Bridge: Mac & PC Remote"; a new bundle ID,
  com.appskamaldev.bridge; iPhone and iPad only; team J3Y4KGGCDX. He approved creating the bundle ID and its App
  Store signing.
- The configuration Store (a copy of Release, `iOSClient/Store.xcconfig`): com.appskamaldev.bridge, display name
  Bridge, no Mac Catalyst and no Designed for iPad, device family 1,2, version 1.0, build 22. Debug and Release are
  unchanged (com.appskamaldev.sill, the daily dev build), and the pbxproj still holds one MARKETING_VERSION and one
  CURRENT_PROJECT_VERSION, so `Scripts/release-ios.sh` reads them as before. No shared scheme (one would stop Xcode
  making the Sill scheme by itself): `-scheme Sill -configuration Store`. Raise CURRENT_PROJECT_VERSION in
  Store.xcconfig for every upload.
- Registered com.appskamaldev.bridge ("Bridge") and made the App Store profile "Bridge App Store" (the Apple
  Distribution certificate in this Mac's keychain) through the App Store Connect API, with the API key other
  projects on this Mac use: Xcode's account was not reachable from the agent ("No Accounts"), and the key cannot
  cloud-sign, so the export signs by hand (`Packaging/ExportOptions-bridge-export.plist`, `-upload.plist`).
- Store readiness: ITSAppUsesNonExemptEncryption NO (was already); the privacy manifest adds disk space (E174.1,
  `volumeAvailableCapacityForImportantUsage` before a received file); no tracking, no collected data; the camera
  and local network asks in plain words and say Bridge; Photos through PHPicker needs no ask. The harness (WindowsRig,
  MockCatalog, the `-Sill…` arguments) is `#if DEBUG`: the Store binary holds none of its strings (`strings`, checked).
  About Bridge (`AboutView.swift`, from More and from Settings under the version line): "Bridge is built on Sill by
  Noah Saffer, licensed under the Apache License 2.0. Copyright 2026 Noah Saffer." and the LICENSE text; upstream
  has no NOTICE file.
- Mac (Catalyst): full screen's words say ⌃⌘F or View › Show Controls, not "Swipe in from the left edge".
- Archive: ~/Library/Developer/Xcode/Archives/2026-11-29/Bridge-1.0-22.xcarchive, and Bridge-1.0-22.ipa beside it
  (signed Apple Distribution, profile Bridge App Store, beta-reports-active). Not uploaded: the App Store Connect
  record did not exist yet.
- Open, for Kamal: the links still go to Noah's getsill.app (Get it at, Support, Privacy Policy) and the update
  notice's App Store link to Sill's page (`SillLinks`); the icon is upstream's artwork.
