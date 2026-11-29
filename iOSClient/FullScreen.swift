import SwiftUI
import UIKit
import StreamProtocol

// Full screen's glue (docs/full-screen-plan.md): the swipe in's recognizer on the window (RevealEdgePan.swift)
// and the pointer's dwell at the left edge, whether Sill's window covers the screen, the shake, the hint, and
// the hidden picture as one element for VoiceOver, Switch Control and Voice Control. The rules are
// FullScreenPolicy.swift's; StreamScreen owns the state (`chrome`) and PortraitStreamScreen draws its part.

// MARK: - The window's edges

/// A view with no size and no touch that puts full screen's recognizers on its window, as TouchWatcher puts
/// the tour's: the swipe in from the left edge and a hover that sees the iPad's pointer held at the left edge,
/// both only while the interface is hidden (`hidden`): while it shows, neither listens and no touch waits for
/// either. It also says whether the window covers the screen, as it joins a window and at every layout (a
/// Stage Manager window resized, Split View): FullScreenPolicy.offered.
struct FullScreenEdges: UIViewRepresentable {
    var hidden: Bool
    /// The swipe in: `.began`, `.changed` with the finger's travel, `.ended` or `.cancelled` with its travel
    /// and speed (points, points a second, rightward).
    var onReveal: (UIGestureRecognizer.State, CGFloat, CGFloat, CGFloat) -> Void
    /// The pointer stayed at the left edge (EdgeDwell).
    var onDwell: () -> Void
    /// The device was shaken while this window was key (UIKit hands a shake to the key window's responders).
    var onShake: () -> Void
    /// Whether the window covers the screen.
    var onCoverage: (Bool) -> Void
    /// The window's safe area, as it changes (the swipe in's preview lands where the shown layout will be,
    /// the status bar's room included).
    var onInsets: (UIEdgeInsets) -> Void = { _ in }

    func makeUIView(context: Context) -> Anchor { Anchor() }

    func updateUIView(_ anchor: Anchor, context: Context) {
        anchor.reveal.isEnabled = hidden
        anchor.hover.isEnabled = hidden
        anchor.dwellArmed = hidden
        anchor.onReveal = onReveal
        anchor.onDwell = onDwell
        anchor.onShake = onShake
        anchor.onCoverage = onCoverage
        anchor.onInsets = onInsets
        anchor.reportCoverage()
    }

    static func dismantleUIView(_ anchor: Anchor, coordinator: ()) { anchor.detach() }

    final class Anchor: UIView, UIGestureRecognizerDelegate {
        let reveal = RevealEdgePan(target: nil, action: nil)
        let hover = UIHoverGestureRecognizer(target: nil, action: nil)
        var dwellArmed = false {
            didSet {
                guard dwellArmed != oldValue, !dwellArmed else { return }
                dwell.ended()
                dwellCheck?.invalidate()
                dwellCheck = nil
            }
        }
        var onReveal: (UIGestureRecognizer.State, CGFloat, CGFloat, CGFloat) -> Void = { _, _, _, _ in }
        var onDwell: () -> Void = {}
        var onShake: () -> Void = {}
        var onCoverage: (Bool) -> Void = { _ in }
        var onInsets: (UIEdgeInsets) -> Void = { _ in }
        private var insets: UIEdgeInsets?
        private var shakes: NSObjectProtocol?
        private var dwell = EdgeDwell()
        private var dwellCheck: Timer?
        private var covers: Bool?
        private weak var host: UIWindow?

        init() {
            super.init(frame: .zero)
            isUserInteractionEnabled = false
            isAccessibilityElement = false
            reveal.addTarget(self, action: #selector(revealChanged))
            reveal.isEnabled = false
            hover.addTarget(self, action: #selector(hovered))
            hover.isEnabled = false
            hover.delegate = self
            // A shake reaches the window it was given to (UIWindow.motionEnded, below): this one's only.
            shakes = NotificationCenter.default.addObserver(forName: .sillDeviceShaken, object: nil, queue: .main) { [weak self] note in
                guard let self, let window = self.window, note.object as? UIWindow === window else { return }
                self.onShake()
            }
        }
        required init?(coder: NSCoder) { fatalError("not used") }
        deinit { if let shakes { NotificationCenter.default.removeObserver(shakes) } }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard let window else { detach(); return }
            reportCoverage()
            guard host !== window else { return }
            detach()
            window.addGestureRecognizer(reveal)
            window.addGestureRecognizer(hover)
            host = window
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            reportCoverage()
        }

        override func safeAreaInsetsDidChange() {
            super.safeAreaInsetsDidChange()
            reportCoverage()
        }

        func detach() {
            for recognizer in [reveal, hover] as [UIGestureRecognizer] { host?.removeGestureRecognizer(recognizer) }
            host = nil
            dwellCheck?.invalidate()
            dwellCheck = nil
        }

        /// Whether the window covers its screen, and its safe area, each said when it changes.
        func reportCoverage() {
            guard let window, let screen = window.windowScene?.screen else { return }
            if window.safeAreaInsets != insets {
                insets = window.safeAreaInsets
                let report = onInsets, now = window.safeAreaInsets
                DispatchQueue.main.async { report(now) }
            }
            let frame = window.convert(window.bounds, to: screen.coordinateSpace)
            // FORK EXTENSION: on a Mac, the window's own full screen (green button, Window › Enter Full Screen).
            var macFullScreen: Bool?
            if ProcessInfo.processInfo.isMacCatalystApp, let scene = window.windowScene,
               scene.responds(to: NSSelectorFromString("isFullScreen")) {
                macFullScreen = scene.value(forKey: "fullScreen") as? Bool
            }
            let now = FullScreenPolicy.covers(frameCovers: FullScreenPolicy.offered(window: frame, screen: screen.bounds),
                                              macFullScreen: macFullScreen)
            guard now != covers else { return }
            covers = now
            #if DEBUG
            // Each change, with the frames that made it: on the first build Noah's iPad brought the controls back
            // by itself three times, a narrower window each time (docs/full-screen-plan.md, "The window").
            print(String(format: "full screen: Sill's window %@ the screen: the window %.0f×%.0f at %.0f,%.0f on a screen %.0f×%.0f",
                         now ? "fills" : "does not fill", frame.width, frame.height, frame.minX, frame.minY,
                         screen.bounds.width, screen.bounds.height))
            #endif
            let report = onCoverage
            DispatchQueue.main.async { report(now) }
        }

        @objc private func revealChanged() {
            let travel = reveal.translation(in: window).x
            let speed = reveal.velocity(in: window).x
            onReveal(reveal.state, travel, speed, window?.bounds.width ?? 0)
        }

        // The pointer at the left edge (EdgeDwell): hovering only, a Pencil never.
        @objc private func hovered() {
            guard dwellArmed, let window else { return }
            switch hover.state {
            case .began, .changed:
                let pencil = hover.zOffset > 0 || hover.altitudeAngle > 0
                let x = Double(hover.location(in: window).x)
                if dwell.hover(x: x, t: ProcessInfo.processInfo.systemUptime, pencil: pencil) {
                    onDwell()
                } else if dwell.since != nil, !dwell.fired, dwellCheck == nil {
                    // A pointer held still sends nothing more: look again when the dwell has run.
                    dwellCheck = Timer.scheduledTimer(withTimeInterval: EdgeDwell.dwell + 0.01, repeats: false) { [weak self] _ in
                        guard let self else { return }
                        self.dwellCheck = nil
                        if self.dwellArmed, self.dwell.check(t: ProcessInfo.processInfo.systemUptime) { self.onDwell() }
                    }
                }
            default:
                dwell.ended()
                dwellCheck?.invalidate()
                dwellCheck = nil
            }
        }

        // The hover only watches: beside the picture's own hover, never in its way.
        func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
        func gestureRecognizer(_ g: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool { false }
    }
}

/// The safe area the harness's fake screen stands for (ContentView's LayoutHarness, DEBUG): full screen measures
/// its room by it there (StreamScreen's `deviceInsets`), as on a device by the window's. Nil on a device.
struct HarnessSafeAreaKey: EnvironmentKey {
    static let defaultValue: EdgeInsets? = nil
}

extension EnvironmentValues {
    var harnessSafeArea: EdgeInsets? {
        get { self[HarnessSafeAreaKey.self] }
        set { self[HarnessSafeAreaKey.self] = newValue }
    }
}

// MARK: - The system's own overlays

/// While hidden: no status bar, the home indicator fades (`persistentSystemOverlays`, UIKit's
/// prefersHomeIndicatorAutoHidden), and iPadOS's own left-edge gesture (Stage Manager's recent apps) waits for
/// a second swipe (`defersSystemGestures`, UIKit's preferredScreenEdgesDeferringSystemGestures), so the first is
/// Sill's swipe in; asked for only then. The status bar's preference in a background, as `duoStatusBar` puts
/// its own, so that hiding and showing it never rebuilds the screen's views.
struct FullScreenSystem: ViewModifier {
    let hidden: Bool

    func body(content: Content) -> some View {
        content
            .background { if hidden { Color.clear.statusBarHidden(true) } }
            .persistentSystemOverlays(hidden ? .hidden : .automatic)
            .defersSystemGestures(on: hidden ? .leading : [])
    }
}

// MARK: - The shake

extension Notification.Name {
    /// The device was shaken (UIKit's motion event, from the window: `UIWindow.motionEnded`).
    static let sillDeviceShaken = Notification.Name("SillDeviceShaken")
}

/// UIKit hands a shake to the first responder (the stream's input view, while a keyboard holds it), which
/// passes it up its responder chain to the window, or straight to the key window when nothing is first
/// responder: here, then, it is seen either way, and passed on as UIKit would (its next responder). While the
/// interface is hidden the stream screen turns iOS's Shake to Undo off for the app
/// (`applicationSupportsShakeToEdit`), so the shake brings Sill's controls back and never an Undo alert.
extension UIWindow {
    open override func motionEnded(_ motion: UIEvent.EventSubtype, with event: UIEvent?) {
        if motion == .motionShake { NotificationCenter.default.post(name: .sillDeviceShaken, object: self) }
        super.motionEnded(motion, with: event)
    }
}

// MARK: - The hint

/// As the interface hides, the first few times (FullScreenPolicy.showsHint): how to bring it back, by the left
/// edge where the swipe starts, for `hintSeconds`, then it fades. It takes no touch; VoiceOver hears it as an
/// announcement every time instead (StreamScreen), so it is hidden from it here.
struct FullScreenHint: View {
    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 2) {
                Capsule().fill(Palette.accent).frame(width: 3, height: 22)
                Image(systemName: "chevron.right")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Palette.accent)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(FullScreenPolicy.Copy.hintTitle)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(Palette.text)
                Text(FullScreenPolicy.Copy.hintLine(mac: ProcessInfo.processInfo.isMacCatalystApp))
                    .font(.footnote)
                    .foregroundStyle(Palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(Palette.bar.opacity(0.94)))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.white.opacity(0.1), lineWidth: 1))
        .frame(maxWidth: 340, alignment: .leading)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

// MARK: - The hidden picture for assistive technologies

/// While hidden, the picture is the only thing on the screen, and the stream's input view is not an element
/// (it would read as an unlabeled text field): one element over it, named for the Mac, whose activation, its
/// Show Controls action and VoiceOver's escape gesture bring the controls back, and which Voice Control knows
/// as "Show Controls". It takes no touch. While the controls show it is hidden from every assistive
/// technology, and the screen reads as before.
struct HiddenPictureElement: View {
    let hidden: Bool
    let mac: String
    let show: () -> Void

    var body: some View {
        Color.clear
            .allowsHitTesting(false)
            .accessibilityElement()
            .accessibilityLabel(FullScreenPolicy.Copy.pictureLabel(mac: mac))
            .accessibilityAddTraits(.isButton)
            .accessibilityInputLabels(FullScreenPolicy.Copy.inputLabels)
            .accessibilityAction { show() }
            .accessibilityAction(named: FullScreenPolicy.Copy.action) { show() }
            .accessibilityAction(.escape) { show() }
            .accessibilityHidden(!hidden)
    }
}

// MARK: - The keys button (fork extension)

/// FORK EXTENSION (Kamal, 2026-11-28): the key row and the Shortcuts while the interface is hidden. One small glass
/// button in a corner of the picture's room (FullScreenKeys: where it shows and sits, the corner it is dragged to,
/// kept per device, its fade), which opens FullScreenKeysPanel beside it. A sibling after the layouts, so the
/// button and the panel take their touches over the stream's input view and the pad (Use Picture as Trackpad),
/// and nothing of them reaches the picture; the space around them takes none. Equatable, as the Shortcuts menu
/// is (build 12): the stream screen re-renders about every second while streaming, and this redraws only when
/// what it shows changes. `latched` is the latch's value, for that comparison; `latch` is the same state, live,
/// which the key row's Start reads when its wait ends.
struct FullScreenKeysButton: View, Equatable {
    let platform: HostPlatform
    let latched: KeyModifiers
    let latch: Binding<KeyModifiers>
    let room: CGRect
    let insets: FullScreenPolicy.Insets
    let screen: CGSize
    let send: (InputEvent) -> Void
    /// The panel's Show Controls (FORK EXTENSION).
    var showControls: () -> Void = {}
    /// FORK EXTENSION: the panel's Files row (DeviceFiles), shown while the host takes files.
    var files: DeviceFiles? = nil

    static func == (a: Self, b: Self) -> Bool {
        a.platform == b.platform && a.latched == b.latched && a.room == b.room && a.insets == b.insets && a.screen == b.screen
    }

    @AppStorage(FullScreenKeys.cornerKey) private var storedCorner = FullScreenKeys.defaultCorner.rawValue
    @State private var open = Self.startsOpen
    @State private var drag: CGSize = .zero
    @State private var faded = false
    /// Each touch on the button: its fade starts again from it.
    @State private var touches = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let corner = FullScreenKeys.corner(stored: storedCorner)
        let center = FullScreenKeys.center(corner, room: room, insets: insets, screen: screen)
        ZStack {
            if open { panel(corner, center) }
            button
                .position(x: center.x + drag.width, y: center.y + drag.height)
        }
        .frame(width: screen.width, height: screen.height)
        .environment(\.colorScheme, .dark)
        .task(id: touches) {
            faded = false
            try? await Task.sleep(nanoseconds: UInt64(FullScreenKeys.fadeAfter * 1_000_000_000))
            guard !Task.isCancelled else { return }
            withAnimation(.easeInOut(duration: 0.4)) { faded = true }
        }
    }

    private var button: some View {
        Image(systemName: "keyboard")
            .font(.system(size: 17, weight: .medium))
            .foregroundStyle(open ? Palette.accent : Palette.text)
            .frame(width: FullScreenKeys.size, height: FullScreenKeys.size)
            // A solid fill, not a material: a blur over the live video is redrawn for every frame (FORK EXTENSION).
            .background(FullScreenKeys.fill, in: Circle())
            .overlay(Circle().strokeBorder(Color.white.opacity(0.15), lineWidth: 1))
            .contentShape(Circle())
            .contentShape(.hoverEffect, Circle())
            .hoverEffect(.lift)
            .opacity(FullScreenKeys.opacity(idle: faded ? FullScreenKeys.fadeAfter : 0, panelOpen: open))
            .onTapGesture { tapped(.button) }
            .gesture(DragGesture(minimumDistance: 8)
                .onChanged { value in
                    if drag == .zero { touches += 1 }
                    drag = value.translation
                }
                .onEnded(dropped))
            .accessibilityElement()
            .accessibilityLabel(FullScreenKeys.Copy.label)
            .accessibilityHint(FullScreenKeys.Copy.hint)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { tapped(.button) }
            .accessibilityAction(named: open ? FullScreenKeys.Copy.closeAction : FullScreenKeys.Copy.openAction) { tapped(.button) }
    }

    /// The panel beside the button, toward the room's middle: above it in a bottom corner, below it in a top one,
    /// lined up with its outer side; as tall as the room leaves, its shortcuts scrolling when that is less.
    private func panel(_ corner: FullScreenKeys.Corner, _ center: CGPoint) -> some View {
        let half = FullScreenKeys.size / 2, gap: CGFloat = 8
        let room = corner.top ? self.room.maxY - FullScreenKeys.margin - (center.y + half + gap)
                              : center.y - half - gap - self.room.minY - FullScreenKeys.margin
        let content = FullScreenKeysPanel(platform: platform, latched: latch, send: send,
                                          shortcutSent: { tapped(.shortcut) },
                                          showControls: { open = false; showControls() }, files: files)
        // The glass on each of the two, not on the frame: the frame is as tall as the room leaves, the panel only
        // as tall as its contents, against the button's side of it.
        return ViewThatFits(in: .vertical) {
            glass(content)
            glass(ScrollView { content })
        }
        .frame(maxHeight: max(0, room), alignment: corner.top ? .top : .bottom)
        .fixedSize(horizontal: true, vertical: false)
        .padding(.leading, corner.leading ? center.x - half : 0)
        .padding(.trailing, corner.leading ? 0 : screen.width - center.x - half)
        .padding(.top, corner.top ? center.y + half + gap : 0)
        .padding(.bottom, corner.top ? 0 : screen.height - center.y + half + gap)
        .frame(width: screen.width, height: screen.height,
               alignment: corner.top ? (corner.leading ? .topLeading : .topTrailing)
                                     : (corner.leading ? .bottomLeading : .bottomTrailing))
        .transition(.opacity)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(FullScreenKeys.Copy.label)
    }

    private func glass(_ panel: some View) -> some View {
        let shape = RoundedRectangle(cornerRadius: 20, style: .continuous)
        return panel
            .background(FullScreenKeys.fill, in: shape)
            .overlay(shape.strokeBorder(Color.white.opacity(0.12), lineWidth: 1))
    }

    private func tapped(_ tap: FullScreenKeys.Tap) {
        touches += 1
        let now = FullScreenKeys.open(after: tap, wasOpen: open)
        guard now != open else { return }
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { open = now }
        if now { UIAccessibility.post(notification: .layoutChanged, argument: nil) }
    }

    /// DEBUG `-SillFullScreenKeys open`: the panel open as the button shows, for a photo.
    private static var startsOpen: Bool {
        #if DEBUG
        return UserDefaults.standard.string(forKey: "SillFullScreenKeys") == "open"
        #else
        return false
        #endif
    }

    /// A drag let go: the button snaps to the corner of the room's quarter it was thrown into, kept for next time.
    private func dropped(_ value: DragGesture.Value) {
        let corner = FullScreenKeys.corner(stored: storedCorner)
        let center = FullScreenKeys.center(corner, room: room, insets: insets, screen: screen)
        let landing = CGPoint(x: center.x + value.predictedEndTranslation.width, y: center.y + value.predictedEndTranslation.height)
        let next = FullScreenKeys.nearest(landing, in: room)
        withAnimation(reduceMotion ? nil : .spring(response: 0.35, dampingFraction: 0.8)) {
            storedCorner = next.rawValue
            drag = .zero
        }
        touches += 1
    }
}

// MARK: - DEBUG

#if DEBUG
/// The harness's full screen (ContentView's contract): `-SillFullScreen 1` hidden from the start (in the mock
/// and live), `-SillFullScreenReveal P` with it, the swipe in caught at P of the way (0…1) for a photo,
/// `-SillFullScreenHint 1` the hint every time it hides (`hold`: and kept up, for a photo),
/// `-SillFullScreenRoom screen|housing|safe` where the hidden picture goes (FullScreenPolicy.Room),
/// `-SillFullScreenToggle <s>[,<s>…]` hidden or shown at those seconds after the stream screen shows (as
/// Settings › Full Screen and the swipe in do), `-SillFullScreenSwipe <s>[,<s>…]` a swipe in from the left edge
/// played at those seconds (its progress in steps, then its lift), `-SillFullScreenTakeBack <s>[,<s>…]` one taken
/// back (in 60 % of the width, then lifted moving back: it springs back), `-SillRevealSlow F` the swipe in's own
/// animations F times slower (photos mid-way), and `-SillShakeAt <s>[,<s>…]` a shake (the
/// window's notification) at those seconds. `-SillFullScreenKeys open`: the keys button's panel open as it shows
/// (FullScreenKeysButton).
struct FullScreenDebug {
    enum Hint { case off, every, hold }
    var startHidden = false
    var reveal: CGFloat? = nil
    var hint: Hint = .off
    var room: FullScreenPolicy.Room? = nil
    var toggles: [Double] = []
    var swipes: [Double] = []
    var takeBacks: [Double] = []
    var shakes: [Double] = []
    /// The swipe in's own animations (its landing, its spring back) this many times slower, for photos of them
    /// mid-way (`-SillRevealSlow`; 1 to 50).
    var slow: Double = 1

    static let current: FullScreenDebug = {
        let d = UserDefaults.standard
        func seconds(_ key: String) -> [Double] {
            (d.string(forKey: key) ?? "").split(whereSeparator: { $0 == "," || $0 == " " }).compactMap { Double($0) }.filter { $0 >= 0 }
        }
        var debug = FullScreenDebug()
        debug.startHidden = d.bool(forKey: "SillFullScreen")
        if let raw = d.string(forKey: "SillFullScreenReveal"), let p = Double(raw) { debug.reveal = CGFloat(min(max(p, 0), 1)) }
        switch d.string(forKey: "SillFullScreenHint") {
        case "hold"?: debug.hint = .hold
        case let v? where v != "0": debug.hint = .every
        default: break
        }
        debug.room = d.string(forKey: "SillFullScreenRoom").flatMap(FullScreenPolicy.Room.init(rawValue:))
        debug.toggles = seconds("SillFullScreenToggle")
        debug.swipes = seconds("SillFullScreenSwipe")
        debug.takeBacks = seconds("SillFullScreenTakeBack")
        debug.shakes = seconds("SillShakeAt")
        if let raw = d.string(forKey: "SillRevealSlow"), let f = Double(raw) { debug.slow = min(max(f, 1), 50) }
        return debug
    }()
}
#endif

extension FullScreenKeys {
    /// The keys button's and panel's background over the video: dark glass drawn once, no live blur.
    static let fill = Color(white: 0.1).opacity(0.82)
}

