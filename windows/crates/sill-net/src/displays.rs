//! The Desktop's stops when the PC has two or more monitors (upstream DesktopDisplays.swift, kind
//! 47 and `WindowList.desktopDisplays` / `desktopDisplay` / `desktopDisplayNames`). Pure; the host
//! binary lists the monitors and gives `Host::displays` a source.
//!
//! - The stops: every monitor on now (Windows lists a duplicated pair as one), left to right then
//!   top to bottom (ties by device name, so the order never flips), turned to start at the primary
//!   monitor: "Desktop 1" is always the primary, each tap moves one monitor to the right, wrapping
//!   to the leftmost after the rightmost, and back to the primary after the last stop (upstream's
//!   rule, as System Settings › Displays draws them; Windows' Display settings draws the same).
//!   Device names (`\\.\DISPLAY2`) identify a stop, never its place in the list.
//! - The stop the Desktop shows: the primary while the computer is locked; else the one a device
//!   stepped to while a device is connected and for `CHOICE_GRACE` after the last one left; else
//!   the primary. One stream, so the choice is the PC's, not a device's.
//! - A step (kind 47): the stop after the one shown; refused while locked, ignored unless the
//!   Desktop streams; the pointer goes to the new stop's centre unless it is already on it.

/// A monitor as a stop: its device name, rectangle in physical pixels, whether it is the primary,
/// and its friendly name.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub device: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    pub name: Option<String>,
}

impl Stop {
    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.left
            && y >= self.top
            && i64::from(x) < i64::from(self.left) + i64::from(self.width)
            && i64::from(y) < i64::from(self.top) + i64::from(self.height)
    }

    pub fn centre(&self) -> (i32, i32) {
        (self.left + (self.width / 2) as i32, self.top + (self.height / 2) as i32)
    }
}

/// The stops in the cycle's order (see the module's notes).
pub fn candidates(mut monitors: Vec<Stop>) -> Vec<Stop> {
    monitors.retain(|m| m.width > 0 && m.height > 0);
    monitors.sort_by(|a, b| (a.left, a.top, &a.device).cmp(&(b.left, b.top, &b.device)));
    match monitors.iter().position(|m| m.primary) {
        Some(i) => {
            monitors.rotate_left(i);
            monitors
        }
        None => monitors,
    }
}

/// How long the stop a device stepped to is kept after the last device left, in seconds.
pub const CHOICE_GRACE: f64 = 30.0;

/// Whether the choice still stands: while a device is connected, and for `CHOICE_GRACE` after
/// the last one left (`left_at`, seconds on any monotonic clock; `None` when none has left).
pub fn keeps_choice(devices: usize, left_at: Option<f64>, now: f64) -> bool {
    if devices > 0 {
        return true;
    }
    left_at.is_none_or(|t| now >= t && now - t < CHOICE_GRACE)
}

/// The stop the Desktop shows: the first (the primary) while `locked`; else the one chosen while
/// it is a stop; else the first.
pub fn resolve<'a>(chosen: Option<&str>, stops: &'a [Stop], locked: bool) -> Option<&'a Stop> {
    if !locked {
        if let Some(c) = chosen.and_then(|c| stops.iter().find(|s| s.device == c)) {
            return Some(c);
        }
    }
    stops.first()
}

/// The stop after `current`, wrapping round; the first when `current` is not a stop; none with
/// fewer than two.
pub fn next<'a>(current: Option<&str>, stops: &'a [Stop]) -> Option<&'a Stop> {
    if stops.len() < 2 {
        return None;
    }
    match stops.iter().position(|s| Some(s.device.as_str()) == current) {
        Some(i) => stops.get((i + 1) % stops.len()),
        None => stops.first(),
    }
}

/// `current`'s place among the stops, counting from 1.
pub fn number(current: Option<&str>, stops: &[Stop]) -> Option<usize> {
    stops.iter().position(|s| Some(s.device.as_str()) == current).map(|i| i + 1)
}

/// Where the pointer goes after the Desktop moves to `stop`: its centre, unless it is on it.
pub fn pointer_target(pointer: Option<(i32, i32)>, stop: &Stop) -> Option<(i32, i32)> {
    if pointer.is_some_and(|p| stop.contains(p)) {
        None
    } else {
        Some(stop.centre())
    }
}

/// The choice and when the last device left; kept by the hub.
#[derive(Debug, Default)]
pub struct Choice {
    chosen: Option<String>,
    left_at: Option<f64>,
}

impl Choice {
    /// The stop chosen, if it still stands with `devices` connected at `now`; one that lapsed is
    /// forgotten, so a later session starts on the primary.
    pub fn chosen(&mut self, devices: usize, now: f64) -> Option<String> {
        if !keeps_choice(devices, self.left_at, now) {
            self.chosen = None;
            self.left_at = None;
        }
        if devices > 0 {
            self.left_at = None;
        }
        self.chosen.clone()
    }

    pub fn choose(&mut self, device: String) {
        self.chosen = Some(device);
    }

    /// The last device left at `now`.
    pub fn all_left(&mut self, now: f64) {
        self.left_at = Some(now);
    }
}

/// The host binary's monitors and the step (Windows: `host/src/displays.rs`).
pub trait DisplaySource: Send + Sync {
    /// The stops now, in the cycle's order.
    fn stops(&self) -> Vec<Stop>;
    /// The computer is locked (or another desktop has the input).
    fn locked(&self) -> bool;
    /// Moves the pointer to `(x, y)`, physical pixels of the virtual desktop.
    fn move_pointer(&self, at: (i32, i32));
    /// Where the pointer is now.
    fn pointer(&self) -> Option<(i32, i32)>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(device: &str, left: i32, top: i32, primary: bool) -> Stop {
        Stop { device: device.into(), left, top, width: 1920, height: 1080, primary, name: None }
    }

    #[test]
    fn the_primary_first_then_to_its_right_wrapping() {
        let s = candidates(vec![
            stop("\\\\.\\DISPLAY3", 1920, 0, false),
            stop("\\\\.\\DISPLAY1", 0, 0, true),
            stop("\\\\.\\DISPLAY2", -1920, 0, false),
        ]);
        let order: Vec<_> = s.iter().map(|d| d.device.as_str()).collect();
        assert_eq!(order, ["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY3", "\\\\.\\DISPLAY2"]);
        assert_eq!(next(Some("\\\\.\\DISPLAY1"), &s).unwrap().device, "\\\\.\\DISPLAY3");
        assert_eq!(next(Some("\\\\.\\DISPLAY2"), &s).unwrap().device, "\\\\.\\DISPLAY1", "back to the primary");
        assert_eq!(next(Some("gone"), &s).unwrap().device, "\\\\.\\DISPLAY1");
        assert_eq!(number(Some("\\\\.\\DISPLAY2"), &s), Some(3));
        assert_eq!(next(None, &s[..1]), None, "one monitor: no step");
    }

    #[test]
    fn ties_by_top_then_name_and_no_primary() {
        let s = candidates(vec![stop("B", 0, 1080, false), stop("A", 0, 0, false), stop("C", 0, 0, false)]);
        let order: Vec<_> = s.iter().map(|d| d.device.as_str()).collect();
        assert_eq!(order, ["A", "C", "B"]);
    }

    #[test]
    fn what_shows() {
        let s = candidates(vec![stop("P", 0, 0, true), stop("R", 1920, 0, false)]);
        assert_eq!(resolve(Some("R"), &s, false).unwrap().device, "R");
        assert_eq!(resolve(Some("R"), &s, true).unwrap().device, "P", "locked: the primary");
        assert_eq!(resolve(Some("unplugged"), &s, false).unwrap().device, "P");
        assert_eq!(resolve(None, &s, false).unwrap().device, "P");
    }

    #[test]
    fn the_choice_lasts_30_s_after_the_last_device() {
        let mut c = Choice::default();
        c.choose("R".into());
        assert_eq!(c.chosen(1, 0.0).as_deref(), Some("R"));
        c.all_left(10.0);
        assert_eq!(c.chosen(0, 39.0).as_deref(), Some("R"));
        assert_eq!(c.chosen(1, 39.5).as_deref(), Some("R"), "a reconnect within the grace comes back to it");
        c.all_left(50.0);
        assert_eq!(c.chosen(0, 80.0), None, "lapsed");
        assert_eq!(c.chosen(1, 81.0), None, "a later session starts on the primary");
        assert!(!keeps_choice(0, Some(10.0), 5.0), "a clock that went back counts as passed");
    }

    #[test]
    fn the_pointer_goes_to_the_centre_unless_it_is_there() {
        let r = stop("R", 1920, 0, false);
        assert_eq!(pointer_target(Some((100, 100)), &r), Some((2880, 540)));
        assert_eq!(pointer_target(Some((2000, 10)), &r), None);
        assert_eq!(pointer_target(None, &r), Some((2880, 540)));
    }
}
