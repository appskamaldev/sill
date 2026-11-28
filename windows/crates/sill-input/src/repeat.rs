//! A device's key held down, repeated on the PC as Windows repeats a key of its own keyboard
//! (upstream KeyRepeat.swift, #162). Keys sent with `SendInput` never repeat, so a held arrow,
//! Delete or Ctrl+Z went to the PC once however long the device held it. The rules, as upstream's:
//!
//! - After Windows' Repeat delay, then at its Repeat rate (`SPI_GETKEYBOARDDELAY` / `SPEED`), both
//!   read at the key's down. Each repeat is the key's down again, as a keyboard's repeats are; its
//!   up is the one the device sends.
//! - Every key repeats but the modifiers (Ctrl, Shift, Alt, Windows), Caps Lock, Num Lock and
//!   Scroll Lock.
//! - One key at a time, the last pressed: another key's down, any device's, stops the one before
//!   (and repeats itself if it may); a modifier's own key does not stop it, and the repeats carry
//!   the modifiers as they are held now (holding ← then pressing Shift selects).
//! - It stops at that key's up, at typed text, when its device leaves, and when input has nowhere
//!   to land.
//! - It waits while its device is quiet (`SILENCE`; a device pings four times a second) and starts
//!   over, after the delay, once it is heard again: a network can hold a key's up back for seconds.
//! - Its first repeat (after the press, or after a quiet spell) waits for a word from the device
//!   heard no earlier than `FIRST_WORD` before it is due, so a key only tapped, whose up a stalled
//!   link holds back, is not repeated.
//!
//! Pure: the caller tells it what was sent and heard and asks, at the times it names, whether a
//! repeat goes out (`step`). Times are seconds on any monotonic clock.

use crate::keymap::Scan;

/// What the window list says (`WindowList.keyRepeat`): a held key is repeated as above.
pub const GENERATION: i64 = 1;
/// The shortest wait before a first repeat.
pub const SHORTEST_DELAY: f64 = 0.1;
/// The shortest time between two repeats.
pub const SHORTEST_INTERVAL: f64 = 0.015;
/// Two pings missed: the device is quiet.
pub const SILENCE: f64 = 0.5;
/// A ping's interval and a margin.
pub const FIRST_WORD: f64 = 0.3;
/// How soon a waiting key is looked at again, at most.
pub const LOOK_AGAIN: f64 = 0.05;

/// The wait before the first repeat and the time between repeats, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub delay: f64,
    pub interval: f64,
}

impl Timing {
    /// From Windows' settings: `SPI_GETKEYBOARDDELAY` 0…3 (250 ms to 1 s) and
    /// `SPI_GETKEYBOARDSPEED` 0…31 (about 2.5 to 30 repeats a second).
    pub fn windows(delay: u32, speed: u32) -> Timing {
        let delay = f64::from(delay.min(3) + 1) * 0.25;
        let rate = 2.5 + f64::from(speed.min(31)) * (30.0 - 2.5) / 31.0;
        Timing { delay: delay.max(SHORTEST_DELAY), interval: (1.0 / rate).max(SHORTEST_INTERVAL) }
    }
}

/// Keys that never repeat, by scan code: Ctrl, Shift (left and right), Alt, the Windows keys, Caps
/// Lock, Num Lock, Scroll Lock.
pub fn repeats(scan: Scan) -> bool {
    !matches!(
        (scan.code, scan.extended),
        (0x1D, _)
            | (0x2A, false)
            | (0x36, _)
            | (0x38, _)
            | (0x5B, true)
            | (0x5C, true)
            | (0x3A, false)
            | (0x45, _)
            | (0x46, false)
    )
}

#[derive(Clone, Debug, PartialEq)]
struct Held {
    scan: Scan,
    device: u64,
    timing: Timing,
    due: f64,
    /// Waiting for a word from the device at or after this time before the next repeat.
    word_after: Option<f64>,
    /// The device went quiet; it was last heard at this time.
    quiet_since: Option<f64>,
}

#[derive(Debug, Default)]
pub struct KeyRepeat {
    held: Option<Held>,
    heard: std::collections::HashMap<u64, f64>,
}

impl KeyRepeat {
    pub fn new() -> KeyRepeat {
        KeyRepeat::default()
    }

    /// Something arrived from `device` (any message: input, a ping).
    pub fn heard(&mut self, device: u64, now: f64) {
        self.heard.insert(device, now);
    }

    /// A key went down for `device`. A modifier changes nothing; any other key replaces the one
    /// held, and repeats if it may.
    pub fn pressed(&mut self, device: u64, scan: Scan, timing: Timing, now: f64) {
        self.heard(device, now);
        if is_modifier(scan) {
            return;
        }
        self.held = repeats(scan).then(|| {
            let due = now + timing.delay;
            Held { scan, device, timing, due, word_after: Some(due - FIRST_WORD), quiet_since: None }
        });
    }

    /// A key went up (whoever let go of it).
    pub fn released(&mut self, scan: Scan) {
        if self.held.as_ref().is_some_and(|h| h.scan == scan) {
            self.held = None;
        }
    }

    /// Typed text, nowhere to land, the host ending: no repeat.
    pub fn stop(&mut self) {
        self.held = None;
    }

    /// `device` left.
    pub fn left(&mut self, device: u64) {
        self.heard.remove(&device);
        if self.held.as_ref().is_some_and(|h| h.device == device) {
            self.held = None;
        }
    }

    /// The key held, if any.
    pub fn holding(&self) -> Option<Scan> {
        self.held.as_ref().map(|h| h.scan)
    }

    /// The repeat due by `now`, if one goes out, and when to look again.
    pub fn step(&mut self, now: f64) -> (Option<Scan>, f64) {
        let Some(h) = self.held.as_mut() else { return (None, now + 1.0) };
        let last = self.heard.get(&h.device).copied().unwrap_or(f64::NEG_INFINITY);
        if let Some(q) = h.quiet_since {
            if last > q {
                // Heard again: start over after the delay.
                h.quiet_since = None;
                h.due = now + h.timing.delay;
                h.word_after = Some(h.due - FIRST_WORD);
            } else {
                return (None, now + LOOK_AGAIN);
            }
        }
        if now - last > SILENCE {
            h.quiet_since = Some(last);
            return (None, now + LOOK_AGAIN);
        }
        if now < h.due {
            return (None, h.due.min(now + LOOK_AGAIN.max(h.due - now)));
        }
        if let Some(after) = h.word_after {
            if last < after {
                return (None, now + LOOK_AGAIN);
            }
            h.word_after = None;
        }
        let scan = h.scan;
        h.due += h.timing.interval;
        if h.due < now {
            // Late (the thread was held up): no burst to catch up.
            h.due = now + h.timing.interval;
        }
        (Some(scan), h.due)
    }
}

fn is_modifier(scan: Scan) -> bool {
    matches!(
        (scan.code, scan.extended),
        (0x1D, _) | (0x2A, false) | (0x36, _) | (0x38, _) | (0x5B, true) | (0x5C, true)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap;

    const T: Timing = Timing { delay: 0.5, interval: 0.1 };
    const LEFT: Scan = Scan { code: 0x4B, extended: true };
    const A: Scan = Scan { code: 0x1E, extended: false };

    /// Runs the clock from `from` to `to` in 10 ms steps, the device pinging every 0.25 s if
    /// `pings`, and returns the times repeats went out.
    fn run(r: &mut KeyRepeat, from: f64, to: f64, pings: bool) -> Vec<f64> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to + 1e-9 {
            if pings && ((t - from) / 0.25).fract() < 0.04 {
                r.heard(1, t);
            }
            if let (Some(_), _) = r.step(t) {
                out.push((t * 100.0).round() / 100.0);
            }
            t += 0.01;
        }
        out
    }

    #[test]
    fn windows_settings() {
        let t = Timing::windows(1, 31);
        assert_eq!(t.delay, 0.5);
        assert!((t.interval - 1.0 / 30.0).abs() < 1e-9);
        let t = Timing::windows(0, 0);
        assert_eq!(t.delay, 0.25);
        assert!((t.interval - 0.4).abs() < 1e-9);
    }

    #[test]
    fn a_held_key_repeats_after_the_delay_at_the_rate() {
        let mut r = KeyRepeat::new();
        r.pressed(1, LEFT, T, 0.0);
        let reps = run(&mut r, 0.0, 1.0, true);
        assert_eq!(reps, vec![0.5, 0.6, 0.7, 0.8, 0.9, 1.0]);
        r.released(LEFT);
        assert!(run(&mut r, 1.0, 2.0, true).is_empty());
    }

    #[test]
    fn modifiers_and_locks_never_repeat_and_a_modifier_keeps_the_key() {
        for s in [
            keymap::LEFT_CTRL,
            keymap::LEFT_SHIFT,
            keymap::LEFT_ALT,
            keymap::LEFT_WIN,
            Scan { code: 0x3A, extended: false },
        ] {
            assert!(!repeats(s), "{s:?}");
        }
        let mut r = KeyRepeat::new();
        r.pressed(1, LEFT, T, 0.0);
        r.pressed(1, keymap::LEFT_SHIFT, T, 0.2);
        assert_eq!(r.holding(), Some(LEFT), "Shift does not stop ←");
        // Caps Lock does stop it (another key), and does not repeat itself.
        r.pressed(1, Scan { code: 0x3A, extended: false }, T, 0.3);
        assert_eq!(r.holding(), None);
    }

    #[test]
    fn the_last_key_pressed_repeats_and_the_one_before_does_not_come_back() {
        let mut r = KeyRepeat::new();
        r.pressed(1, LEFT, T, 0.0);
        r.pressed(1, A, T, 0.2);
        r.released(A);
        assert_eq!(r.holding(), None, "← does not take over again");
        r.pressed(1, LEFT, T, 1.0);
        r.released(A);
        assert_eq!(r.holding(), Some(LEFT), "another key's up does not stop it");
    }

    #[test]
    fn a_quiet_device_stops_it_and_it_starts_over_after_the_delay() {
        let mut r = KeyRepeat::new();
        r.pressed(1, LEFT, T, 0.0);
        let reps = run(&mut r, 0.0, 0.6, true);
        assert_eq!(reps, vec![0.5, 0.6]);
        // The device says nothing from 0.6 (last ping 0.5): nothing after 1.0.
        let reps = run(&mut r, 0.61, 2.0, false);
        assert!(reps.iter().all(|&t| t <= 1.0), "{reps:?}");
        // Heard again at 2.0: the delay first, then the rate.
        r.heard(1, 2.0);
        let reps = run(&mut r, 2.0, 2.75, true);
        assert!(reps.first().is_some_and(|&t| (t - 2.5).abs() <= 0.011), "{reps:?}");
    }

    #[test]
    fn a_tap_whose_up_is_held_back_does_not_repeat() {
        let mut r = KeyRepeat::new();
        // Pressed at 0, then nothing (its up is stuck in a stalled link, so are the pings).
        r.pressed(1, A, T, 0.0);
        assert!(run(&mut r, 0.0, 1.5, false).is_empty());
    }

    #[test]
    fn text_and_leaving_stop_it() {
        let mut r = KeyRepeat::new();
        r.pressed(1, LEFT, T, 0.0);
        r.stop();
        assert_eq!(r.holding(), None);
        r.pressed(2, LEFT, T, 0.0);
        r.left(1);
        assert_eq!(r.holding(), Some(LEFT), "another device's key stays");
        r.left(2);
        assert_eq!(r.holding(), None);
    }
}
