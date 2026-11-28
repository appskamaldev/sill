**Keys and Shortcuts in full screen: a small glass button opens the key row and the Shortcuts (2026-11-28, branch
`task/fullscreen-keys` from `task/windows-keys`; Kamal approved it that day). Our fork only (Sill Dev), not for
upstream.** Client only; nothing on the wire.

- **Why.** Kamal: "add a button to the fullscreen ipad app to allow for the shortcut buttons". With the bars hidden
  there was no way to reach the key row or the Shortcuts.
- **The button** (`FullScreen.swift`, `FullScreenKeysButton`): a 44 pt circle of `.ultraThinMaterial` with the
  `keyboard` symbol, bottom trailing in the picture's room, 16 pt in, over the home indicator's inset, and on the
  leading side clear of the swipe in's band (`EdgeSwipe.reach`). Drag it to any corner: it snaps to the quarter it
  was thrown into, kept per device (`Sill.fullScreenKeysCorner`). Idle 3 s it fades to 30 %; a touch brings it
  back; never faded while its panel is open. VoiceOver: "Keys and shortcuts", a hint about dragging, and a named
  action to open or close the panel. A sibling after the layouts, as the clipboard chip, so it and its panel take
  their touches over the input view and the pad (Use Picture as Trackpad); the space around them takes none.
- **The panel** (`PortraitStreamScreen.swift`, `FullScreenKeysPanel`): the bars' own `KeyRow` with a new `.panel`
  set (modifiers, then the keys that type, then the arrows, one row each; on a PC ⊞ Start, Ctrl, Alt, Shift / Tab,
  Esc, Del / arrows; on a Mac ctrl, opt, cmd, shift / esc, tab / arrows), sharing the stream screen's one `latched`
  (so a latch shows lit in both, and the hardware keyboard and the trackpad spend it as before) and Start's wait.
  Under it the host's Shortcuts as buttons (`HostKeys.panelChords`): a PC's menu as it is; on a Mac Spotlight ⌘Space,
  Switch apps ⌘Tab, Mission Control ⌃↑, Force Quit ⌥⌘Esc, Close ⌘W, Quit app ⌘Q (the Mac list is new: Kamal to
  confirm it; not tried against a Mac host). A shortcut sends exactly its keys, spends the latch and closes the
  panel; a modifier or a key leaves it open (`FullScreenKeys.open`), so Ctrl can be latched and then used from the
  hardware keyboard or the trackpad; only the button, a shortcut or the controls coming back close it. Taller than
  the room leaves, its contents scroll (`ViewThatFits`).
- **Where it shows** (`FullScreenKeys.shows`): only while hidden, with a Mac or a PC alike, wherever the picture's
  room is at least 300 pt both ways: an iPad, an iPhone (upright and on its side), the Duo's cover (466×678) and the
  Duo open flat. Never in the Duo's laptop pose (the fold across the screen), whose deck has the key row. Not while
  the swipe in drags, nor under Settings, the pairing overlay or the tour.
- **No flicker.** `FullScreenKeysButton` is Equatable and drawn `.equatable()` (as ShortcutsMenu since build 12): it
  compares the platform, the latch's value, the room, the insets and the screen; the latch's live Binding goes in
  beside the value, because the Start cap's wait reads it after the render it was made in. The panel's shortcuts are
  plain Buttons, no Menu.
- **Pure** (`FullScreenPolicy.swift`'s `FullScreenKeys`, checked in Tests/checks/full-screen with eight new mutants;
  `HostKeys.panelChords` and `keysText(_:on:)` in Tests/checks/host-keys). DEBUG `-SillFullScreenKeys open` opens
  the panel as the button shows, for a photo (docs/DEVELOPMENT.md).
