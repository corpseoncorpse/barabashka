//! Pure geometry shared by Alt-dragging and zones; no Win32 calls, so it is covered by tests.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    /// The common part; empty (width or height not positive) when they don't meet.
    pub fn intersection(&self, other: &Rect) -> Rect {
        Rect {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect { left: self.left + dx, top: self.top + dy, right: self.right + dx, bottom: self.bottom + dy }
    }

    /// True when this rectangle hides all of `other`.
    pub fn covers(&self, other: &Rect) -> bool {
        self.left <= other.left && self.top <= other.top && self.right >= other.right && self.bottom >= other.bottom
    }
}

/// Which sides of the window follow the cursor while resizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

/// The window is split into 3×3 cells: a side cell moves that side, a corner cell moves two,
/// and the middle cell moves the nearest corner.
pub fn resize_edges(window: Rect, at: Point) -> Edges {
    let third = |pos: i32, start: i32, size: i32| (i64::from(pos - start) * 3 / i64::from(size.max(1))).clamp(0, 2);
    let column = third(at.x, window.left, window.width());
    let row = third(at.y, window.top, window.height());
    if column == 1 && row == 1 {
        let left = at.x < window.left + window.width() / 2;
        let top = at.y < window.top + window.height() / 2;
        return Edges { left, top, right: !left, bottom: !top };
    }
    Edges { left: column == 0, top: row == 0, right: column == 2, bottom: row == 2 }
}

/// The new rectangle after the cursor moved by (dx, dy). Sides that don't move stay put,
/// and the window never gets smaller than `min`.
pub fn resize(start: Rect, edges: Edges, dx: i32, dy: i32, min: (i32, i32)) -> Rect {
    let mut r = start;
    let (min_w, min_h) = (min.0.min(start.width()), min.1.min(start.height()));
    if edges.left {
        r.left = (start.left + dx).min(start.right - min_w);
    }
    if edges.right {
        r.right = (start.right + dx).max(start.left + min_w);
    }
    if edges.top {
        r.top = (start.top + dy).min(start.bottom - min_h);
    }
    if edges.bottom {
        r.bottom = (start.bottom + dy).max(start.top + min_h);
    }
    r
}

/// Where a maximized window goes when it is grabbed and restored: its normal size, with the cursor
/// at the same relative place across and the same distance from the top.
pub fn restore_under_cursor(maximized: Rect, normal: (i32, i32), at: Point) -> Rect {
    let (width, height) = normal;
    let across = i64::from(at.x - maximized.left) * i64::from(width) / i64::from(maximized.width().max(1));
    let left = at.x - across as i32;
    let top = at.y - (at.y - maximized.top).clamp(0, (height - 1).max(0));
    Rect { left, top, right: left + width, bottom: top + height }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect { left: 100, top: 100, right: 400, bottom: 400 };

    fn edges(x: i32, y: i32) -> (bool, bool, bool, bool) {
        let e = resize_edges(WINDOW, Point { x, y });
        (e.left, e.top, e.right, e.bottom)
    }

    #[test]
    fn corners_and_sides_pick_their_own_edges() {
        assert_eq!(edges(110, 110), (true, true, false, false));
        assert_eq!(edges(390, 390), (false, false, true, true));
        assert_eq!(edges(250, 110), (false, true, false, false));
        assert_eq!(edges(390, 250), (false, false, true, false));
    }

    #[test]
    fn middle_picks_the_nearest_corner() {
        assert_eq!(edges(240, 240), (true, true, false, false));
        assert_eq!(edges(260, 260), (false, false, true, true));
    }

    #[test]
    fn resize_keeps_the_opposite_side() {
        let left = Edges { left: true, top: false, right: false, bottom: false };
        assert_eq!(resize(WINDOW, left, -50, 70, (120, 80)), Rect { left: 50, ..WINDOW });
    }

    #[test]
    fn resize_stops_at_the_minimum_size() {
        let corner = Edges { left: true, top: true, right: false, bottom: false };
        let r = resize(WINDOW, corner, 1000, 1000, (120, 80));
        assert_eq!((r.width(), r.height(), r.right, r.bottom), (120, 80, 400, 400));
    }

    #[test]
    fn a_window_already_below_the_minimum_does_not_jump() {
        let tiny = Rect { left: 0, top: 0, right: 60, bottom: 40 };
        let corner = Edges { left: false, top: false, right: true, bottom: true };
        assert_eq!(resize(tiny, corner, 0, 0, (120, 80)), tiny);
    }

    #[test]
    fn restore_keeps_the_cursor_over_the_window() {
        // Maximized on a monitor left of the primary one (negative coordinates).
        let maximized = Rect { left: -1080, top: -267, right: 0, bottom: 1605 };
        let at = Point { x: -270, y: -250 };
        let r = restore_under_cursor(maximized, (800, 600), at);
        assert_eq!((r.width(), r.height()), (800, 600));
        assert_eq!(at.x - r.left, 600); // 3/4 across before and after
        assert_eq!(r.top, -267);
    }
}
