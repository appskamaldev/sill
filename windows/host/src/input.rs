//! The input sink (Windows): each session's events through its own `Injector` to `SendInput`, on
//! what streams: the primary monitor, or the streamed window's visible frame (what WGC captures).
//! A streamed window is brought forward on a click, a key or text when it is not in front
//! (upstream `raiseIfInteracting`, at most every 0.5 s); Windows allows that because this process
//! has just injected the device's input, and nothing here bypasses the foreground rules. Nothing
//! goes while the input desktop is not the user's (lock screen, sign-in, UAC), and a session that
//! left gets every key it held released.
//!
//! A key held down repeats as Windows repeats its own keyboard's (`sill_input::repeat`, upstream
//! KeyRepeat): a thread sends the held key's down again at Windows' delay and rate while its
//! device is heard, and the window list says `keyRepeat: 1`.

use crate::catalog::Catalog;
use sill_input::gestures::{GestureChords, Outcome};
use sill_input::repeat::KeyRepeat;
use sill_input::{win, Action, Injector, Rect};
use sill_net::input::InputSink;
use sill_net::Hub;
use sill_wire::{InputEvent, PointerAction, StreamSource};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, info};

pub struct DesktopInput {
    hub: Arc<Hub>,
    catalog: Arc<Catalog>,
    sessions: Mutex<HashMap<u64, Injector>>,
    /// The primary monitor's rectangle, read again at most once a second.
    rect: Mutex<Option<(Instant, Rect)>>,
    /// When "input refused: not the user's desktop" was last logged.
    refused_line: Mutex<Option<Instant>>,
    /// When the streamed window was last checked for being in front.
    raised: Mutex<Option<Instant>>,
    /// The key held down that repeats, shared with the repeat thread.
    repeat: Arc<Mutex<KeyRepeat>>,
    started: Instant,
    /// The view the last gesture opened (kind 28).
    chords: Mutex<GestureChords>,
}

/// An event that needs the window in front (upstream: a click, a key down, text).
fn wants_focus(ev: &InputEvent) -> bool {
    match ev {
        InputEvent::Pointer { action, .. } => matches!(action, PointerAction::LeftDown | PointerAction::RightDown),
        InputEvent::Key { down, .. } => *down,
        InputEvent::Text(_) => true,
        _ => false,
    }
}

impl DesktopInput {
    pub fn new(hub: Arc<Hub>, catalog: Arc<Catalog>) -> DesktopInput {
        // One clock for what the sink notes and what the repeat thread asks.
        let started = Instant::now();
        DesktopInput {
            hub,
            catalog,
            sessions: Mutex::new(HashMap::new()),
            rect: Mutex::new(None),
            refused_line: Mutex::new(None),
            raised: Mutex::new(None),
            repeat: spawn_repeat(started),
            started,
            chords: Mutex::new(GestureChords::default()),
        }
    }

    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// What the actions just sent mean for the key held: a key down (not a modifier's) is the one
    /// that repeats now, a key up ends its repeat, text ends any.
    fn note_keys(&self, session: u64, ev: &InputEvent, actions: &[Action]) {
        let mut r = self.repeat.lock().unwrap();
        match ev {
            InputEvent::Text(_) => r.stop(),
            InputEvent::Key { down: true, .. } => {
                let now = self.now();
                for a in actions {
                    match *a {
                        Action::Key { scan, down: true } => r.pressed(session, scan, win::repeat_timing(), now),
                        Action::Key { scan, down: false } => r.released(scan),
                        _ => {}
                    }
                }
            }
            InputEvent::Key { down: false, .. } => {
                for a in actions {
                    if let Action::Key { scan, down: false } = *a {
                        r.released(scan);
                    }
                }
            }
            _ => {}
        }
    }

    fn monitor_rect(&self) -> Option<Rect> {
        let mut r = self.rect.lock().unwrap();
        if let Some((t, rect)) = *r {
            if t.elapsed() < Duration::from_secs(1) {
                return Some(rect);
            }
        }
        let m = crate::displays::desktop_monitor(&self.hub)?;
        let rect = Rect { left: m.left, top: m.top, width: m.width, height: m.height, dpi_scale: m.dpi_scale };
        *r = Some((Instant::now(), rect));
        Some(rect)
    }

    /// Where frame fractions land, and the streamed window's HWND if a window streams.
    pub fn target(&self) -> Option<(Rect, Option<isize>)> {
        match self.hub.source() {
            StreamSource::Window(id) => {
                let h = self.catalog.hwnd(id)?;
                let hw = windows::Win32::Foundation::HWND(h as *mut _);
                let f = sill_catalog::windows_list::frame_of(hw)?;
                let rect = Rect {
                    left: f.left,
                    top: f.top,
                    width: (f.right - f.left).max(1) as u32,
                    height: (f.bottom - f.top).max(1) as u32,
                    dpi_scale: sill_catalog::windows_list::dpi_scale_of(hw),
                };
                Some((rect, Some(h)))
            }
            StreamSource::Desktop => Some((self.monitor_rect()?, None)),
            StreamSource::None => None,
        }
    }
}

impl InputSink for DesktopInput {
    fn event(&self, session: u64, literal: bool, ev: &InputEvent) {
        let mut sessions = self.sessions.lock().unwrap();
        let inj =
            sessions.entry(session).or_insert_with(|| if literal { Injector::literal() } else { Injector::new() });
        if inj.literal != literal {
            win::send(&inj.release_all());
            *inj = if literal { Injector::literal() } else { Injector::new() };
        }
        if !win::user_desktop_active() {
            // Locked, signing in, or a UAC prompt: nothing reaches it, and nothing stays held.
            self.repeat.lock().unwrap().stop();
            win::send(&inj.release_all());
            let mut last = self.refused_line.lock().unwrap();
            if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                *last = Some(Instant::now());
                info!("Input refused: the screen is locked or another desktop has the input (lock screen, UAC).");
            }
            return;
        }
        // Nothing streams: input has nowhere to land, but held keys still go up.
        let Some((rect, window)) = self.target() else {
            self.repeat.lock().unwrap().stop();
            if let InputEvent::Key { down: false, .. } = ev {
                win::send(&inj.handle(ev, &Rect { left: 0, top: 0, width: 1, height: 1, dpi_scale: 1.0 }));
            }
            return;
        };
        if let Some(h) = window {
            if wants_focus(ev) && !sill_catalog::window_ops::is_foreground(h) {
                let mut last = self.raised.lock().unwrap();
                if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                    *last = Some(Instant::now());
                    if !sill_catalog::window_ops::bring_forward(h) {
                        debug!("The streamed window could not be brought forward (Windows refused).");
                    }
                }
            }
        }
        // A click, a key or text may close a view a gesture opened, or act in it.
        let closes = matches!(
            ev,
            InputEvent::Pointer { action: PointerAction::LeftDown | PointerAction::RightDown, .. }
                | InputEvent::Key { down: true, .. }
                | InputEvent::Text(_)
        );
        self.chords.lock().unwrap().input(closes);
        let actions = inj.handle(ev, &rect);
        let sent = win::send(&actions);
        self.note_keys(session, ev, &actions);
        if sent < actions.len() {
            debug!("Windows took {sent} of {} input events (an elevated window may have focus).", actions.len());
        }
    }

    fn heard(&self, session: u64) {
        let now = self.now();
        self.repeat.lock().unwrap().heard(session, now);
    }

    fn key_repeat(&self) -> Option<i64> {
        Some(sill_input::repeat::GENERATION)
    }

    fn gestures(&self) -> Option<i64> {
        // Not while locked (LockPolicy): the list leaves it out.
        win::user_desktop_active().then_some(sill_input::gestures::GENERATION)
    }

    fn gesture(&self, session: u64, gesture: &str) -> String {
        if !win::user_desktop_active() {
            return "nothing: the screen is locked".into();
        }
        // The device's own held keys go up first, so a chord is exactly its keys.
        if let Some(inj) = self.sessions.lock().unwrap().get_mut(&session) {
            win::send(&inj.release_all());
        }
        self.repeat.lock().unwrap().stop();
        match self.chords.lock().unwrap().resolve(gesture) {
            Outcome::Chord { action, closes } => {
                let keys = action.chord();
                let sent = win::send(&keys);
                let what = if closes { format!("closes {}", action.title()) } else { action.title().to_string() };
                if sent < keys.len() {
                    format!("{what} (Windows took {sent} of {} keys)", keys.len())
                } else {
                    what
                }
            }
            Outcome::Nothing(why) => format!("nothing: {why}"),
        }
    }

    fn forget_view(&self) {
        self.chords.lock().unwrap().forget();
    }

    fn left(&self, session: u64) {
        self.repeat.lock().unwrap().left(session);
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(mut inj) = sessions.remove(&session) {
            win::send(&inj.release_all());
        }
        if sessions.is_empty() {
            // Whoever comes next did not open it.
            self.chords.lock().unwrap().forget();
        }
    }
}

/// The repeat thread: asks the state when a repeat is due and sends it, on the user's desktop only.
fn spawn_repeat(started: Instant) -> Arc<Mutex<KeyRepeat>> {
    let state = Arc::new(Mutex::new(KeyRepeat::new()));
    let r = state.clone();
    let _ = std::thread::Builder::new().name("sill-key-repeat".into()).spawn(move || loop {
        let now = started.elapsed().as_secs_f64();
        let (scan, wake) = r.lock().unwrap().step(now);
        if let Some(scan) = scan {
            if win::user_desktop_active() {
                win::send(&[Action::Key { scan, down: true }]);
            } else {
                r.lock().unwrap().stop();
            }
        }
        let wait = (wake - started.elapsed().as_secs_f64()).clamp(0.002, 0.05);
        std::thread::sleep(Duration::from_secs_f64(wait));
    });
    state
}
