//! Where a fitted window goes so it stays on its monitor (upstream WindowRestore.keep). Portable
//! and tested; `window_ops` (Windows) reads the work area and moves the window.

/// A rectangle in physical pixels: left, top, right, bottom (Windows' `RECT`).
pub type Rect = (i32, i32, i32, i32);

/// The top-left that keeps a `width`×`height` frame now at `(left, top)` inside `area`, moving it
/// as little as possible. A frame bigger than the area keeps its top-left corner in it, so the
/// title bar stays reachable.
pub fn keep(left: i32, top: i32, width: i32, height: i32, area: Rect) -> (i32, i32) {
    let (al, at, ar, ab) = area;
    let (mut x, mut y) = (left, top);
    if x + width > ar {
        x = ar - width;
    }
    if y + height > ab {
        y = ab - height;
    }
    (x.max(al), y.max(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = (0, 0, 1920, 1152);

    #[test]
    fn a_frame_inside_stays() {
        assert_eq!(keep(100, 50, 800, 600, WORK), (100, 50));
    }

    #[test]
    fn a_frame_past_the_right_or_bottom_moves_back_just_enough() {
        assert_eq!(keep(1500, 50, 800, 600, WORK), (1120, 50));
        assert_eq!(keep(100, 900, 800, 600, WORK), (100, 552));
    }

    #[test]
    fn a_frame_past_the_left_or_top_moves_in() {
        assert_eq!(keep(-300, -20, 800, 600, WORK), (0, 0));
    }

    #[test]
    fn a_frame_bigger_than_the_area_keeps_its_top_left_in_it() {
        assert_eq!(keep(400, 300, 2400, 1400, WORK), (0, 0));
        // A second monitor to the left (negative coordinates).
        assert_eq!(keep(-100, 10, 900, 700, (-1280, 0, 0, 1024)), (-900, 10));
    }
}
