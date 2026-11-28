//! Where a session's kind 8 events go. `sill-net` is portable and knows no `SendInput`: the host
//! hands it a sink (Windows: `SendInput`), and without one input is only logged.

use sill_wire::InputEvent;

pub trait InputSink: Send + Sync {
    /// One event from session `session`; `literal`: its hello said `pcKeys` ≥ 1.
    fn event(&self, session: u64, literal: bool, ev: &InputEvent);
    /// The session ended (or stopped viewing): release everything it holds.
    fn left(&self, session: u64);
    /// Something arrived from session `session` (any message: a held key repeats only while its
    /// device is heard).
    fn heard(&self, _session: u64) {}
    /// What the window list says of key repeat (`keyRepeat`): `Some(1)` when a held key repeats
    /// on this host, so the device sends a hardware keyboard's characters as keys.
    fn key_repeat(&self) -> Option<i64> {
        None
    }
    /// What the window list says of trackpad gestures (`gestures`): `Some(1)` when kind 28 is taken.
    fn gestures(&self) -> Option<i64> {
        None
    }
    /// A trackpad gesture (kind 28) from `session`, already past the rate; the log line.
    fn gesture(&self, _session: u64, _gesture: &str) -> String {
        "nothing: this host takes no gestures".into()
    }
    /// A window picked, an app launched or a window's command: a view a gesture opened is left.
    fn forget_view(&self) {}
}
