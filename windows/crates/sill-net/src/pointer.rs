//! The PC's pointer on the devices that are not moving it (kind 26, upstream PointerControl and
//! PointerWatch, docs/pointer-visibility-plan.md). One controller: the PC (its own mouse, touchpad
//! or anything that is not Sill) or the session whose input the host read last. Every other
//! session is sent where the pointer is over the streamed source, only when that changed, so a
//! second device watching (or the iPad while a phone drives) sees the arrow move.
//!
//! It goes by the pointer's position alone. A read at least `MIN_MOVE` pixels from the last
//! position that counted is the PC's, unless it falls in the settle: the `SETTLE` seconds after
//! the host read a pointer or scroll input, when the move is Sill's own. Measured from the last
//! position that counted, a slow drag still adds up; a still mouse never creeps. Any input hands
//! the pointer to its session; only one that can move the pointer opens the settle. A session
//! that leaves while driving hands it back to the PC.
//!
//! Pure: the host thread reads the pointer and the source's rectangle and gives them here.

use sill_wire::{InputEvent, MacPointer};

/// Seconds after Sill's own input during which a move is taken for Sill's.
pub const SETTLE: f64 = 0.25;
/// Pixels from the last position that counted (the pointer moves in whole pixels).
pub const MIN_MOVE: f64 = 1.0;
/// Seconds without a change after which the pointer counts as still.
pub const STILL_AFTER: f64 = 0.1;

#[derive(Debug)]
pub struct PointerControl {
    /// `None`: the PC has the pointer (also at launch).
    controller: Option<u64>,
    sill_until: f64,
    last: Option<(f64, f64)>,
    previous: Option<(f64, f64)>,
    previous_at: f64,
    changed_at: f64,
}

impl Default for PointerControl {
    fn default() -> Self {
        PointerControl {
            controller: None,
            sill_until: f64::NEG_INFINITY,
            last: None,
            previous: None,
            previous_at: f64::NEG_INFINITY,
            changed_at: f64::NEG_INFINITY,
        }
    }
}

impl PointerControl {
    /// Who moves the pointer: a session, or `None` for the PC.
    pub fn controller(&self) -> Option<u64> {
        self.controller
    }

    /// A kind 8 read from `session`: it has the pointer now; one that can move it opens the settle.
    pub fn input_arrived(&mut self, session: u64, moves_pointer: bool, now: f64) {
        self.controller = Some(session);
        if moves_pointer {
            self.sill_until = self.sill_until.max(now + SETTLE);
        }
    }

    /// One read of the pointer (screen pixels). True when the pointer passed to the PC with it.
    /// The first read, and one more than `SETTLE` after the one before, only sets the position
    /// that counted: the pointer was not watched in between.
    pub fn read(&mut self, p: (f64, f64), now: f64) -> bool {
        let watched = now - self.previous_at <= SETTLE;
        if watched && self.previous.is_some_and(|b| b != p) {
            self.changed_at = now;
        }
        self.previous = Some(p);
        self.previous_at = now;
        let Some(from) = self.last.filter(|_| watched) else {
            self.last = Some(p);
            return false;
        };
        if now < self.sill_until {
            self.last = Some(p);
            return false;
        }
        if (p.0 - from.0).hypot(p.1 - from.1) < MIN_MOVE {
            return false;
        }
        self.last = Some(p);
        self.controller.take().is_some()
    }

    /// `session` left; if it was driving, the PC has the pointer again.
    pub fn left(&mut self, session: u64) {
        if self.controller == Some(session) {
            self.controller = None;
        }
    }

    /// A read differed from the one before in the last `STILL_AFTER` seconds.
    pub fn is_moving(&self, now: f64) -> bool {
        now - self.changed_at <= STILL_AFTER
    }
}

/// Whether an input can move the pointer (and so opens the settle): pointer, scroll and scroll
/// gesture events. Keys and text cannot.
pub fn moves_pointer(ev: &InputEvent) -> bool {
    matches!(ev, InputEvent::Pointer { .. } | InputEvent::Scroll { .. } | InputEvent::ScrollGesture { .. })
}

/// Where `p` is in the source rectangle `(left, top, width, height)`, all in pixels, as kind 26's
/// fractions rounded to 4 decimal places, and `inside` when both are at least 0 and below 1
/// (judged before rounding). An empty rectangle is never inside.
pub fn fraction(p: (f64, f64), r: (f64, f64, f64, f64)) -> (f64, f64, bool) {
    let (left, top, w, h) = r;
    if !(w > 0.0 && h > 0.0) || ![left, top, w, h, p.0, p.1].iter().all(|v| v.is_finite()) {
        return (0.0, 0.0, false);
    }
    let x = (p.0 - left) / w;
    let y = (p.1 - top) / h;
    let inside = (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y);
    (rounded(x), rounded(y), inside)
}

/// A fraction as the wire carries it.
pub fn rounded(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// One sample, published to every session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub x: f64,
    pub y: f64,
    pub inside: bool,
    /// Who moved it, at the sample (a session judges itself by the controller as it is now).
    pub controller: Option<u64>,
}

impl Reading {
    /// The kind 26 for session `me`, which the host has read `seen` input messages of: `None`
    /// while it drives (`controller` as it is now); x and y only while inside.
    pub fn report(&self, me: u64, controller: Option<u64>, seen: i64) -> Option<MacPointer> {
        if controller == Some(me) {
            return None;
        }
        Some(if self.inside {
            MacPointer { x: Some(self.x), y: Some(self.y), inside: Some(true), seen: Some(seen) }
        } else {
            MacPointer { inside: Some(false), seen: Some(seen), ..MacPointer::default() }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pc_has_it_until_a_device_sends_input_and_takes_it_back_by_moving() {
        let mut c = PointerControl::default();
        assert_eq!(c.controller(), None);
        c.read((100.0, 100.0), 0.0);
        c.input_arrived(7, true, 0.01);
        assert_eq!(c.controller(), Some(7));
        // Sill's own motion inside the settle: still the device's.
        for (i, t) in [0.04, 0.07, 0.1, 0.13, 0.16, 0.19, 0.22, 0.25].iter().enumerate() {
            assert!(!c.read((100.0 + 40.0 * i as f64, 100.0), *t));
        }
        assert_eq!(c.controller(), Some(7));
        // Still after the settle: nothing changes.
        assert!(!c.read((380.0, 100.0), 0.28));
        assert_eq!(c.controller(), Some(7));
        // The PC's mouse moves it.
        assert!(c.read((390.0, 104.0), 0.31));
        assert_eq!(c.controller(), None);
    }

    #[test]
    fn a_slow_drag_adds_up_and_a_still_mouse_does_not_creep() {
        let mut c = PointerControl::default();
        c.input_arrived(1, false, 0.0);
        c.read((10.0, 10.0), 0.0);
        // Half a pixel a read cannot happen (whole pixels), but sub-threshold readings must add up:
        // the same point every time changes nothing.
        for i in 1..20 {
            assert!(!c.read((10.0, 10.0), f64::from(i) * 0.03));
        }
        assert_eq!(c.controller(), Some(1));
        assert!(c.read((11.0, 10.0), 0.63));
    }

    #[test]
    fn keys_hand_it_over_without_a_settle_and_unwatched_gaps_only_rebase() {
        let mut c = PointerControl::default();
        c.read((0.0, 0.0), 0.0);
        c.input_arrived(2, false, 0.01);
        assert!(c.read((5.0, 0.0), 0.03), "a key opens no settle: the PC's next move shows at once");
        c.input_arrived(2, false, 0.04);
        // Not read for a second: the next read only sets the position.
        assert!(!c.read((500.0, 0.0), 1.04));
        assert_eq!(c.controller(), Some(2));
        c.left(2);
        assert_eq!(c.controller(), None);
    }

    #[test]
    fn moving_and_fractions() {
        let mut c = PointerControl::default();
        c.read((0.0, 0.0), 0.0);
        c.read((3.0, 0.0), 0.03);
        assert!(c.is_moving(0.1));
        assert!(!c.is_moving(0.2));
        assert_eq!(fraction((960.0, 540.0), (0.0, 0.0, 1920.0, 1080.0)), (0.5, 0.5, true));
        assert!(!fraction((1920.0, 10.0), (0.0, 0.0, 1920.0, 1080.0)).2, "the far edge is out");
        assert_eq!(fraction((-10.0, 10.0), (-1920.0, 0.0, 1920.0, 1080.0)).0, 0.9948);
        assert!(!fraction((1.0, 1.0), (0.0, 0.0, 0.0, 10.0)).2);
    }

    #[test]
    fn reports() {
        let r = Reading { x: 0.25, y: 0.5, inside: true, controller: None };
        assert_eq!(r.report(3, Some(3), 9), None, "the driver is sent nothing");
        let m = r.report(3, Some(4), 9).unwrap();
        assert_eq!(sill_wire::encode(&m), br#"{"x":0.25,"y":0.5,"inside":true,"seen":9}"#.to_vec());
        let off = Reading { inside: false, ..r }.report(3, None, 2).unwrap();
        assert_eq!(sill_wire::encode(&off), br#"{"inside":false,"seen":2}"#.to_vec());
    }
}
