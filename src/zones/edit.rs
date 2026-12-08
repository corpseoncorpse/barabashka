//! Editing a layout: zones as rectangles in a 10000×10000 square that they cover completely.
//! Split a zone, move a dividing line, merge across one. Pure functions.

use super::layout::Grid;

pub const FULL: u32 = 10_000;
/// No zone side gets shorter than this.
pub const SMALLEST: u32 = 500;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Zone {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// A dividing line: vertical at x = `at` (or horizontal at y = `at`) from `start` to `end`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Line {
    pub vertical: bool,
    pub at: u32,
    pub start: u32,
    pub end: u32,
}

impl Zone {
    /// (from, to) across the line direction, and (from, to) along it.
    fn sides(&self, vertical: bool) -> ((u32, u32), (u32, u32)) {
        if vertical {
            ((self.left, self.right), (self.top, self.bottom))
        } else {
            ((self.top, self.bottom), (self.left, self.right))
        }
    }

    fn touches(&self, line: &Line) -> bool {
        let ((from, to), (a, b)) = self.sides(line.vertical);
        (from == line.at || to == line.at) && a >= line.start && b <= line.end
    }
}

pub fn from_grid(grid: &Grid) -> Vec<Zone> {
    let area = crate::geometry::Rect { left: 0, top: 0, right: FULL as i32, bottom: FULL as i32 };
    Grid { spacing: 0, ..grid.clone() }
        .zones(area)
        .into_iter()
        .map(|r| Zone {
            left: r.left.max(0) as u32,
            top: r.top.max(0) as u32,
            right: r.right.max(0) as u32,
            bottom: r.bottom.max(0) as u32,
        })
        .collect()
}

/// Back to rows, columns and a cell map; zone numbers follow the order of `zones`.
pub fn to_grid(zones: &[Zone], like: &Grid) -> Grid {
    let bounds = |pick: fn(&Zone) -> [u32; 2]| {
        let mut all: Vec<u32> = zones.iter().flat_map(pick).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let xs = bounds(|z| [z.left, z.right]);
    let ys = bounds(|z| [z.top, z.bottom]);
    let sizes = |edges: &[u32]| edges.windows(2).map(|w| w[1] - w[0]).collect();
    let cells = ys[..ys.len().saturating_sub(1)]
        .iter()
        .map(|&y| {
            xs[..xs.len().saturating_sub(1)]
                .iter()
                .map(|&x| {
                    zones.iter().position(|z| x >= z.left && x < z.right && y >= z.top && y < z.bottom).unwrap_or(0)
                })
                .collect()
        })
        .collect();
    Grid { rows: sizes(&ys), columns: sizes(&xs), cells, ..like.clone() }
}

/// Cuts zone `index` in two at `at` (an x for a vertical cut, else a y). False when a part would be
/// too small.
pub fn split(zones: &mut Vec<Zone>, index: usize, vertical: bool, at: u32) -> bool {
    let Some(&zone) = zones.get(index) else { return false };
    let ((from, to), _) = zone.sides(vertical);
    if at < from + SMALLEST || at + SMALLEST > to {
        return false;
    }
    let (mut first, mut second) = (zone, zone);
    if vertical {
        (first.right, second.left) = (at, at);
    } else {
        (first.bottom, second.top) = (at, at);
    }
    zones[index] = first;
    zones.insert(index + 1, second);
    true
}

/// All dividing lines. `joined`: pieces that only touch count as one line (how dragging moves them);
/// otherwise each separately overlapping stretch is its own (what merging works on).
pub fn lines(zones: &[Zone], joined: bool) -> Vec<Line> {
    let mut result = Vec::new();
    for vertical in [true, false] {
        let mut positions: Vec<u32> = zones.iter().map(|z| z.sides(vertical).0.0).filter(|&p| p > 0).collect();
        positions.sort_unstable();
        positions.dedup();
        for at in positions {
            let mut spans: Vec<(u32, u32)> = zones
                .iter()
                .map(|z| z.sides(vertical))
                .filter(|&((from, to), _)| from == at || to == at)
                .map(|(_, along)| along)
                .collect();
            spans.sort_unstable();
            let mut current: Option<(u32, u32)> = None;
            for (start, end) in spans {
                match current {
                    Some((s, e)) if start < e || (joined && start == e) => current = Some((s, e.max(end))),
                    other => {
                        if let Some((s, e)) = other {
                            result.push(Line { vertical, at, start: s, end: e });
                        }
                        current = Some((start, end));
                    }
                }
            }
            if let Some((start, end)) = current {
                result.push(Line { vertical, at, start, end });
            }
        }
    }
    result
}

/// Moves a line as close to `to` as the zones beside it allow, and returns the line where it is now.
pub fn move_line(zones: &mut [Zone], line: Line, to: u32) -> Line {
    let mut low = 0;
    let mut high = FULL;
    for zone in zones.iter().filter(|z| z.touches(&line)) {
        let ((from, end), _) = zone.sides(line.vertical);
        // A zone that is already narrower than that (an imported layout) only mustn't shrink further.
        if end == line.at {
            low = low.max((from + SMALLEST).min(line.at));
        } else {
            high = high.min(end.saturating_sub(SMALLEST).max(line.at));
        }
    }
    if low > high {
        return line;
    }
    let to = to.clamp(low, high);
    for zone in zones.iter_mut().filter(|z| z.touches(&line)) {
        let (edge_before, edge_after) = if line.vertical {
            (&mut zone.right, &mut zone.left)
        } else {
            (&mut zone.bottom, &mut zone.top)
        };
        if *edge_before == line.at {
            *edge_before = to;
        } else if *edge_after == line.at {
            *edge_after = to;
        }
    }
    Line { at: to, ..line }
}

/// Removes a line: the zones on both sides become one, if together they are a rectangle.
pub fn merge(zones: &mut Vec<Zone>, line: Line) -> bool {
    let beside: Vec<usize> = (0..zones.len()).filter(|&i| zones[i].touches(&line)).collect();
    if beside.len() < 2 {
        return false;
    }
    let all = beside.iter().map(|&i| zones[i]).reduce(|a, b| Zone {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    });
    let Some(all) = all else { return false };
    let area = |z: &Zone| u64::from(z.right - z.left) * u64::from(z.bottom - z.top);
    if beside.iter().map(|&i| area(&zones[i])).sum::<u64>() != area(&all) {
        return false;
    }
    zones[beside[0]] = all;
    for &index in beside[1..].iter().rev() {
        zones.remove(index);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google() -> Grid {
        Grid {
            name: "Google".into(),
            rows: vec![6573, 3427],
            columns: vec![3380, 3286, 3334],
            cells: vec![vec![0, 2, 4], vec![1, 3, 5]],
            spacing: 4,
            radius: 10,
        }
    }

    #[test]
    fn a_grid_survives_the_round_trip() {
        assert_eq!(to_grid(&from_grid(&google()), &google()), google());
    }

    #[test]
    fn splitting_and_merging_back() {
        let mut zones = from_grid(&Grid::even("one", 1, false));
        assert!(split(&mut zones, 0, true, 3000));
        assert!(split(&mut zones, 1, false, 5000));
        assert!(!split(&mut zones, 0, true, 200), "too narrow");
        assert_eq!(zones.len(), 3);
        let grid = to_grid(&zones, &google());
        assert_eq!(grid.columns, [3000, 7000]);
        assert_eq!(grid.rows, [5000, 5000]);
        assert_eq!(grid.cells, [[0, 1], [0, 2]]);

        // One zone against two: together they are the whole square.
        let line = lines(&zones, false).into_iter().find(|l| l.vertical).unwrap();
        assert!(merge(&mut zones, line));
        assert_eq!(zones, from_grid(&Grid::even("one", 1, false)));
    }

    #[test]
    fn a_line_moves_with_its_zones_but_not_too_far() {
        let mut zones = from_grid(&google());
        let line = *lines(&zones, true).iter().find(|l| l.vertical && l.at == 3380).unwrap();
        assert_eq!((line.start, line.end), (0, FULL), "both rows move together");
        let moved = move_line(&mut zones, line, 2000);
        assert_eq!(moved.at, 2000);
        assert_eq!((zones[0].right, zones[1].right, zones[2].left), (2000, 2000, 2000));
        let stopped = move_line(&mut zones, moved, 9999);
        assert_eq!(stopped.at, 6666 - SMALLEST);
    }

    #[test]
    fn a_zone_that_is_already_narrow_does_not_shrink() {
        let mut zones = from_grid(&Grid { columns: vec![200, 200, 9600], cells: vec![vec![0, 1, 2]], ..google_row() });
        let line = *lines(&zones, true).iter().find(|l| l.at == 200).unwrap();
        assert_eq!(move_line(&mut zones, line, 9000).at, 200);
        assert_eq!(move_line(&mut zones, line, 0).at, 200);
        assert!(zones.iter().all(|z| z.right > z.left));
    }

    fn google_row() -> Grid {
        Grid { rows: vec![FULL], ..google() }
    }

    #[test]
    fn merging_works_on_one_stretch_and_only_into_rectangles() {
        let mut zones = from_grid(&google());
        let stretches: Vec<Line> = lines(&zones, false).into_iter().filter(|l| l.vertical && l.at == 3380).collect();
        assert_eq!(stretches.len(), 2);
        assert!(merge(&mut zones, stretches[0]));
        assert_eq!(zones.len(), 5);
        assert_eq!(zones[0].right, 6666);
        // The horizontal line now has a wide zone above two narrow ones: its part under it merges.
        let under = *lines(&zones, false).iter().find(|l| !l.vertical && l.start == 0).unwrap();
        assert!(merge(&mut zones, under));
        assert_eq!(zones.len(), 3);
    }
}
