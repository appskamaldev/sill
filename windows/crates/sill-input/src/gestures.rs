//! A trackpad gesture from a device (kind 28) as Windows' own shortcut for the nearest action
//! (upstream GestureChords.swift, `WindowList.gestures` 1). The device names the gesture; the host
//! remembers the view its last gesture opened, so the opposite gesture closes it, as upstream does,
//! until a click, a key or text from a device, a window picked or an app launched, or the last
//! device leaving.
//!
//! | gesture | upstream (Mac) | here (Windows) |
//! |---|---|---|
//! | swipeUp | Mission Control | Task view (Win+Tab) |
//! | swipeDown | App Exposé | nothing (Windows has no app's-windows view); closes Task view |
//! | swipeLeft | the Space on the right | the next desktop (Ctrl+Win+→) |
//! | swipeRight | the Space on the left | the previous desktop (Ctrl+Win+←) |
//! | pinch | Apps | Start (Win); closes Show desktop |
//! | spread | Show Desktop | Show desktop (Win+D); closes Start |
//!
//! Natural direction, as upstream: fingers moving left bring the desktop on the right. Task view,
//! Start and Show desktop are views their own shortcut opens and, pressed again, closes; the
//! desktops are not. Pure: the host sends the chord's keys.

use crate::keymap::{Scan, LEFT_CTRL, LEFT_WIN, TAB};
use crate::Action;

const D: Scan = Scan { code: 0x20, extended: false };
const RIGHT: Scan = Scan { code: 0x4D, extended: true };
const LEFT: Scan = Scan { code: 0x4B, extended: true };

/// `WindowList.gestures`.
pub const GENERATION: i64 = 1;
/// A session's gestures a second; the rest are dropped.
pub const PER_SECOND: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureAction {
    TaskView,
    NextDesktop,
    PreviousDesktop,
    Start,
    ShowDesktop,
}

impl GestureAction {
    pub fn title(self) -> &'static str {
        match self {
            GestureAction::TaskView => "Task view",
            GestureAction::NextDesktop => "the desktop on the right",
            GestureAction::PreviousDesktop => "the desktop on the left",
            GestureAction::Start => "Start",
            GestureAction::ShowDesktop => "Show desktop",
        }
    }

    fn is_view(self) -> bool {
        !matches!(self, GestureAction::NextDesktop | GestureAction::PreviousDesktop)
    }

    /// The gesture that closes this view.
    fn closed_by(self) -> Option<&'static str> {
        match self {
            GestureAction::TaskView => Some("swipeDown"),
            GestureAction::Start => Some("spread"),
            GestureAction::ShowDesktop => Some("pinch"),
            _ => None,
        }
    }

    /// The chord's keys: modifiers down, the key down and up, modifiers up.
    pub fn chord(self) -> Vec<Action> {
        let (mods, key): (&[Scan], Option<Scan>) = match self {
            GestureAction::TaskView => (&[LEFT_WIN], Some(TAB)),
            GestureAction::NextDesktop => (&[LEFT_CTRL, LEFT_WIN], Some(RIGHT)),
            GestureAction::PreviousDesktop => (&[LEFT_CTRL, LEFT_WIN], Some(LEFT)),
            GestureAction::Start => (&[], Some(LEFT_WIN)),
            GestureAction::ShowDesktop => (&[LEFT_WIN], Some(D)),
        };
        let mut a: Vec<Action> = mods.iter().map(|&scan| Action::Key { scan, down: true }).collect();
        if let Some(scan) = key {
            a.push(Action::Key { scan, down: true });
            a.push(Action::Key { scan, down: false });
        }
        a.extend(mods.iter().rev().map(|&scan| Action::Key { scan, down: false }));
        a
    }
}

/// The action a gesture asks for before any view is open; `None` for swipeDown (no App Exposé on
/// Windows) and for a name this host does not know.
pub fn action_for(gesture: &str) -> Option<GestureAction> {
    match gesture {
        "swipeUp" => Some(GestureAction::TaskView),
        "swipeLeft" => Some(GestureAction::NextDesktop),
        "swipeRight" => Some(GestureAction::PreviousDesktop),
        "pinch" => Some(GestureAction::Start),
        "spread" => Some(GestureAction::ShowDesktop),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Send this action's chord; `closes`: it closes the view the last gesture opened.
    Chord { action: GestureAction, closes: bool },
    /// Nothing, and why (for the log line).
    Nothing(&'static str),
}

#[derive(Debug, Default)]
pub struct GestureChords {
    open: Option<GestureAction>,
    repeated: bool,
}

impl GestureChords {
    pub fn open(&self) -> Option<GestureAction> {
        self.open
    }

    /// One gesture (upstream `resolve`). With a view open, its opposite sends the view's shortcut
    /// again and forgets it; the gesture that opened it sends nothing, and made again right after,
    /// sends it (the view was closed where the host cannot see); a desktop switch leaves the view
    /// open; any other gesture opens its own view instead.
    pub fn resolve(&mut self, gesture: &str) -> Outcome {
        let again = self.repeated;
        self.repeated = false;
        if let Some(open) = self.open {
            if open.closed_by() == Some(gesture) {
                self.open = None;
                return Outcome::Chord { action: open, closes: true };
            }
        }
        let Some(base) = action_for(gesture) else {
            return Outcome::Nothing(if gesture == "swipeDown" {
                "Windows has no view of one app's windows"
            } else {
                "not a gesture this host knows"
            });
        };
        if self.open == Some(base) && !again {
            self.repeated = true;
            return Outcome::Nothing("it is already open");
        }
        if base.is_view() {
            self.open = Some(base);
        }
        Outcome::Chord { action: base, closes: false }
    }

    /// A button or key going down, or text, may close the view or act in it: nothing counts as
    /// open after. Moves, scrolls and ups leave it.
    pub fn input(&mut self, closes: bool) {
        if closes {
            self.forget();
        }
    }

    /// A window picked, an app launched, a window's command, the last device gone.
    pub fn forget(&mut self) {
        self.open = None;
        self.repeated = false;
    }
}

/// A session's gestures at `now` with its `arrivals` (updated): at most `PER_SECOND` a second.
pub fn admits(arrivals: &mut Vec<f64>, now: f64) -> bool {
    arrivals.retain(|t| now - t < 1.0);
    if arrivals.len() >= PER_SECOND {
        return false;
    }
    arrivals.push(now);
    true
}

/// The gesture's name for the log: letters and digits only, at most 32.
pub fn spoken(gesture: &str) -> String {
    gesture.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use GestureAction::*;

    fn chord(a: GestureAction, closes: bool) -> Outcome {
        Outcome::Chord { action: a, closes }
    }

    #[test]
    fn each_gesture_and_its_opposite() {
        let mut g = GestureChords::default();
        assert_eq!(g.resolve("swipeUp"), chord(TaskView, false));
        assert_eq!(g.resolve("swipeDown"), chord(TaskView, true), "swipe down closes Task view");
        assert_eq!(g.open(), None);
        assert_eq!(g.resolve("swipeDown"), Outcome::Nothing("Windows has no view of one app's windows"));
        assert_eq!(g.resolve("pinch"), chord(Start, false));
        assert_eq!(g.resolve("spread"), chord(Start, true), "spread closes Start");
        assert_eq!(g.resolve("spread"), chord(ShowDesktop, false));
        assert_eq!(g.resolve("pinch"), chord(ShowDesktop, true), "pinch brings the windows back");
        assert_eq!(g.resolve("zoom"), Outcome::Nothing("not a gesture this host knows"));
    }

    #[test]
    fn desktops_leave_a_view_open_and_another_view_replaces_it() {
        let mut g = GestureChords::default();
        g.resolve("swipeUp");
        assert_eq!(g.resolve("swipeLeft"), chord(NextDesktop, false));
        assert_eq!(g.resolve("swipeRight"), chord(PreviousDesktop, false));
        assert_eq!(g.open(), Some(TaskView));
        assert_eq!(g.resolve("spread"), chord(ShowDesktop, false));
        assert_eq!(g.open(), Some(ShowDesktop));
    }

    #[test]
    fn the_same_gesture_twice_then_a_third_time() {
        let mut g = GestureChords::default();
        g.resolve("swipeUp");
        assert_eq!(g.resolve("swipeUp"), Outcome::Nothing("it is already open"));
        assert_eq!(g.resolve("swipeUp"), chord(TaskView, false), "closed where the host cannot see: open it again");
    }

    #[test]
    fn a_click_forgets_the_view() {
        let mut g = GestureChords::default();
        g.resolve("swipeUp");
        g.input(false);
        assert_eq!(g.open(), Some(TaskView), "a move leaves it");
        g.input(true);
        assert_eq!(g.resolve("swipeDown"), Outcome::Nothing("Windows has no view of one app's windows"));
    }

    #[test]
    fn chords_and_rate() {
        let k = |a: &Action| match *a {
            Action::Key { scan, down } => (scan.code, scan.extended, down),
            _ => panic!(),
        };
        let c: Vec<_> = NextDesktop.chord().iter().map(k).collect();
        assert_eq!(
            c,
            vec![
                (0x1D, false, true),
                (0x5B, true, true),
                (0x4D, true, true),
                (0x4D, true, false),
                (0x5B, true, false),
                (0x1D, false, false)
            ]
        );
        assert_eq!(Start.chord().iter().map(k).collect::<Vec<_>>(), vec![(0x5B, true, true), (0x5B, true, false)]);
        let mut a = Vec::new();
        assert!((0..4).all(|i| admits(&mut a, 0.1 * f64::from(i))));
        assert!(!admits(&mut a, 0.5));
        assert!(admits(&mut a, 1.01));
        assert_eq!(spoken("swipe\nUp!"), "swipeUp");
    }
}
