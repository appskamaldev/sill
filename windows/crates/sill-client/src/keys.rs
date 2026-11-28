//! A PC keyboard on a Mac (the viewer's keys, kind 8 `key`): USB HID usages as the iOS client
//! sends a hardware keyboard's, with UIKit's modifier flags, and the modifier keys mapped so a
//! PC's habits work on the Mac by default: Ctrl is ⌘ (Ctrl+C copies), Alt is ⌥, the Windows key
//! is ⌃. `literal` sends them as they are (Ctrl is ⌃, the Windows key ⌘), for a person who
//! thinks in Mac keys. Pure; the viewer turns Windows' scan codes into usages.

use std::collections::BTreeSet;

pub const LEFT_CTRL: u16 = 0xE0;
pub const LEFT_SHIFT: u16 = 0xE1;
pub const LEFT_ALT: u16 = 0xE2;
pub const LEFT_GUI: u16 = 0xE3;
pub const RIGHT_CTRL: u16 = 0xE4;
pub const RIGHT_SHIFT: u16 = 0xE5;
pub const RIGHT_ALT: u16 = 0xE6;
pub const RIGHT_GUI: u16 = 0xE7;
pub const CAPS_LOCK: u16 = 0x39;

/// UIKeyModifierFlags, as the host reads them (PROTOCOL.md §9).
pub const CAPS: u64 = 1 << 16;
pub const SHIFT: u64 = 1 << 17;
pub const CONTROL: u64 = 1 << 18;
pub const OPTION: u64 = 1 << 19;
pub const COMMAND: u64 = 1 << 20;

/// The usage the Mac gets for the PC's `usage`.
pub fn mapped(usage: u16, literal: bool) -> u16 {
    if literal {
        return usage;
    }
    match usage {
        LEFT_CTRL => LEFT_GUI,
        RIGHT_CTRL => RIGHT_GUI,
        LEFT_GUI => LEFT_CTRL,
        RIGHT_GUI => RIGHT_CTRL,
        other => other,
    }
}

fn flag(usage: u16) -> u64 {
    match usage {
        LEFT_CTRL | RIGHT_CTRL => CONTROL,
        LEFT_SHIFT | RIGHT_SHIFT => SHIFT,
        LEFT_ALT | RIGHT_ALT => OPTION,
        LEFT_GUI | RIGHT_GUI => COMMAND,
        _ => 0,
    }
}

/// The keys held, as the Mac sees them; what each PC key event becomes.
#[derive(Debug, Default)]
pub struct Keyboard {
    pub literal: bool,
    /// The Mac's usages held down.
    held: BTreeSet<u16>,
    caps: bool,
}

/// One key event for the Mac: (usage, down, modifier flags after it).
pub type KeyOut = (u16, bool, u64);

impl Keyboard {
    pub fn flags(&self) -> u64 {
        self.held.iter().map(|&u| flag(u)).fold(if self.caps { CAPS } else { 0 }, |a, f| a | f)
    }

    /// The PC's key `usage` went down or up. `None`: nothing to send (Windows' own auto-repeat
    /// of a key already down: the Mac repeats a held key itself).
    pub fn key(&mut self, usage: u16, down: bool) -> Option<KeyOut> {
        let u = mapped(usage, self.literal);
        if down {
            if !self.held.insert(u) {
                return None;
            }
            if u == CAPS_LOCK {
                self.caps = !self.caps;
            }
        } else if !self.held.remove(&u) {
            return None;
        }
        Some((u, down, self.flags()))
    }

    /// Every key held goes up (the window lost the keyboard): what to send.
    pub fn release_all(&mut self) -> Vec<KeyOut> {
        let held: Vec<u16> = self.held.iter().copied().collect();
        held.into_iter().filter_map(|u| self.key_up_mac(u)).collect()
    }

    fn key_up_mac(&mut self, u: u16) -> Option<KeyOut> {
        self.held.remove(&u).then(|| (u, false, self.flags()))
    }
}

/// The HID usage for a printable ASCII character on a US layout, and whether Shift goes with it
/// (for scripted typing; a person's keys come as keys).
pub fn ascii(c: char) -> Option<(u16, bool)> {
    let u = |v: u16| Some((v, false));
    let s = |v: u16| Some((v, true));
    match c {
        'a'..='z' => u(0x04 + (c as u16 - 'a' as u16)),
        'A'..='Z' => s(0x04 + (c as u16 - 'A' as u16)),
        '1'..='9' => u(0x1E + (c as u16 - '1' as u16)),
        '0' => u(0x27),
        ' ' => u(0x2C),
        '\n' => u(0x28),
        '.' => u(0x37),
        ',' => u(0x36),
        '-' => u(0x2D),
        '!' => s(0x1E),
        '?' => s(0x38),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const C: u16 = 0x06;

    #[test]
    fn ctrl_c_is_command_c_and_repeats_are_dropped() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(LEFT_CTRL, true), Some((LEFT_GUI, true, COMMAND)));
        assert_eq!(k.key(LEFT_CTRL, true), None, "Windows' auto-repeat");
        assert_eq!(k.key(C, true), Some((C, true, COMMAND)));
        assert_eq!(k.key(C, false), Some((C, false, COMMAND)));
        assert_eq!(k.key(LEFT_CTRL, false), Some((LEFT_GUI, false, 0)));
        assert_eq!(k.key(C, false), None, "an up for a key not down");
    }

    #[test]
    fn the_windows_key_is_control_alt_is_option_and_literal_keeps_them() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(LEFT_GUI, true), Some((LEFT_CTRL, true, CONTROL)));
        assert_eq!(k.key(RIGHT_ALT, true), Some((RIGHT_ALT, true, CONTROL | OPTION)));
        let mut l = Keyboard { literal: true, ..Default::default() };
        assert_eq!(l.key(LEFT_CTRL, true), Some((LEFT_CTRL, true, CONTROL)));
        assert_eq!(l.key(LEFT_SHIFT, true), Some((LEFT_SHIFT, true, CONTROL | SHIFT)));
    }

    #[test]
    fn losing_the_keyboard_lets_everything_up() {
        let mut k = Keyboard::default();
        k.key(LEFT_SHIFT, true);
        k.key(C, true);
        let ups = k.release_all();
        assert_eq!(ups.len(), 2);
        assert!(ups.iter().all(|(_, down, _)| !down));
        assert_eq!(k.flags(), 0);
        assert!(k.release_all().is_empty());
    }

    #[test]
    fn ascii_letters_digits_and_shift() {
        assert_eq!(ascii('a'), Some((0x04, false)));
        assert_eq!(ascii('H'), Some((0x0B, true)));
        assert_eq!(ascii('0'), Some((0x27, false)));
        assert_eq!(ascii(' '), Some((0x2C, false)));
        assert_eq!(ascii('é'), None);
    }

    #[test]
    fn caps_lock_toggles_its_flag() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(CAPS_LOCK, true), Some((CAPS_LOCK, true, CAPS)));
        assert_eq!(k.key(CAPS_LOCK, false), Some((CAPS_LOCK, false, CAPS)));
        k.key(CAPS_LOCK, true);
        assert_eq!(k.flags(), 0);
    }
}
