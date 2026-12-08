//! Recognising "left Ctrl pressed twice". Pure, fed from the input hooks.

use crate::geometry::Point;

/// The cursor may wobble this much between the two presses.
const WOBBLE: i32 = 12;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Tap {
    #[default]
    Idle,
    /// The first press is held.
    Down { at: u32, cursor: Point },
    /// Released quickly: waiting for the second press.
    Released { at: u32, cursor: Point },
}

impl Tap {
    pub fn active(self) -> bool {
        self != Tap::Idle
    }

    /// Anything else the user does breaks the sequence.
    pub fn cancel(&mut self) {
        *self = Tap::Idle;
    }

    pub fn expire(&mut self, now: u32, limit: u32) {
        if let Tap::Down { at, .. } | Tap::Released { at, .. } = *self
            && now.wrapping_sub(at) > limit
        {
            self.cancel();
        }
    }

    /// Left Ctrl went down at `now` (milliseconds). True when this is the second press.
    pub fn down(&mut self, now: u32, cursor: Point, limit: u32) -> bool {
        match *self {
            Tap::Down { .. } => false, // auto-repeat
            Tap::Released { at, cursor: first }
                if now.wrapping_sub(at) <= limit
                    && (cursor.x - first.x).abs() <= WOBBLE
                    && (cursor.y - first.y).abs() <= WOBBLE =>
            {
                self.cancel();
                true
            }
            _ => {
                *self = Tap::Down { at: now, cursor };
                false
            }
        }
    }

    pub fn up(&mut self, now: u32, limit: u32) {
        *self = match *self {
            Tap::Down { at, cursor } if now.wrapping_sub(at) <= limit => Tap::Released { at, cursor },
            _ => Tap::Idle,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Point = Point { x: 100, y: 100 };
    const LIMIT: u32 = 500;

    fn tap(tap: &mut Tap, at: u32) -> bool {
        let fired = tap.down(at, AT, LIMIT);
        tap.up(at + 50, LIMIT);
        fired
    }

    #[test]
    fn two_quick_presses_fire_once() {
        let mut state = Tap::default();
        assert!(!tap(&mut state, 1000));
        assert!(tap(&mut state, 1200));
        assert!(!tap(&mut state, 1300)); // a third press starts over
    }

    #[test]
    fn slow_held_moved_or_interrupted_presses_do_not_fire() {
        let mut state = Tap::default();
        tap(&mut state, 0);
        assert!(!tap(&mut state, 900), "too slow");

        let mut state = Tap::default();
        state.down(0, AT, LIMIT);
        assert!(!state.down(30, AT, LIMIT), "auto-repeat is not a second press");
        state.up(800, LIMIT);
        assert!(!state.active(), "held too long");

        let mut state = Tap::default();
        tap(&mut state, 0);
        assert!(!state.down(100, Point { x: 300, y: 100 }, LIMIT), "the mouse moved");

        let mut state = Tap::default();
        tap(&mut state, 0);
        state.cancel(); // another key or a click
        assert!(!tap(&mut state, 100));

        let mut state = Tap::default();
        tap(&mut state, 0);
        state.expire(2000, LIMIT);
        assert!(!state.active());
    }
}
