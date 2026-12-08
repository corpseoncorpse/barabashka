//! Where the zones of a grid layout are, and which of them the cursor selects. Pure functions.

use serde::{Deserialize, Serialize};

use crate::geometry::{Point, Rect};

/// A grid as FancyZones stores it: row heights and column widths in 1/10000 of the work area, and for
/// every cell the number of the zone it belongs to (equal numbers next to each other form one zone).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Grid {
    pub name: String,
    pub rows: Vec<u32>,
    pub columns: Vec<u32>,
    pub cells: Vec<Vec<usize>>,
    /// Gap around and between zones, in pixels.
    pub spacing: i32,
    /// How close to a neighbouring zone the cursor selects both, in pixels.
    pub radius: i32,
}

impl Grid {
    /// `count` equal columns (or rows, for a monitor standing on its side).
    pub fn even(name: &str, count: usize, vertical: bool) -> Grid {
        let count = count.clamp(1, 16);
        let share = |i: usize| (10_000 * (i + 1) / count - 10_000 * i / count) as u32;
        let parts: Vec<u32> = (0..count).map(share).collect();
        Grid {
            name: name.to_owned(),
            rows: if vertical { parts.clone() } else { vec![10_000] },
            columns: if vertical { vec![10_000] } else { parts },
            cells: if vertical { (0..count).map(|i| vec![i]).collect() } else { vec![(0..count).collect()] },
            spacing: 0,
            radius: 10,
        }
    }

    /// Zone rectangles inside the work area, ordered by zone number.
    pub fn zones(&self, area: Rect) -> Vec<Rect> {
        // Boundaries are computed from the running total, so rounding never leaves a gap.
        let edges = |parts: &[u32], start: i32, length: i32| {
            let mut total = 0i64;
            let mut edges = vec![start];
            for &part in parts {
                total += i64::from(part);
                edges.push(start + (total * i64::from(length) / 10_000) as i32);
            }
            edges
        };
        let xs = edges(&self.columns, area.left, area.width());
        let ys = edges(&self.rows, area.top, area.height());

        // zone number -> (first row, first column, last row, last column)
        let mut spans: std::collections::BTreeMap<usize, (usize, usize, usize, usize)> = Default::default();
        for (row, cells) in self.cells.iter().take(self.rows.len()).enumerate() {
            for (column, &zone) in cells.iter().take(self.columns.len()).enumerate() {
                let span = spans.entry(zone).or_insert((row, column, row, column));
                *span = (span.0.min(row), span.1.min(column), span.2.max(row), span.3.max(column));
            }
        }

        let gap = |outer: bool| if outer { self.spacing } else { self.spacing / 2 };
        spans
            .values()
            .map(|&(top, left, bottom, right)| Rect {
                left: xs[left] + gap(left == 0),
                top: ys[top] + gap(top == 0),
                right: xs[right + 1] - gap(right + 1 == self.columns.len()),
                bottom: ys[bottom + 1] - gap(bottom + 1 == self.rows.len()),
            })
            .collect()
    }
}

/// Zones under the cursor. Near a boundary (within `radius`) the neighbours are selected as well.
pub fn zones_at(zones: &[Rect], at: Point, radius: i32) -> Vec<usize> {
    zones
        .iter()
        .enumerate()
        .filter(|(_, z)| {
            at.x >= z.left - radius && at.x < z.right + radius && at.y >= z.top - radius && at.y < z.bottom + radius
        })
        .map(|(i, _)| i)
        .collect()
}

/// The smallest rectangle holding all the chosen zones.
pub fn union(zones: &[Rect], chosen: &[usize]) -> Option<Rect> {
    chosen.iter().filter_map(|&i| zones.get(i)).copied().reduce(|a, b| Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

/// Ctrl held: everything between the zones first chosen and the ones under the cursor now.
pub fn spanning(zones: &[Rect], first: &[usize], current: &[usize]) -> Vec<usize> {
    let both: Vec<usize> = first.iter().chain(current).copied().collect();
    let Some(area) = union(zones, &both) else { return Vec::new() };
    zones.iter().enumerate().filter(|(_, z)| area.covers(z)).map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The "Google" layout on a 2560×1392 work area.
    fn google() -> Grid {
        Grid {
            name: "Google".into(),
            rows: vec![6573, 3427],
            columns: vec![3380, 3286, 3334],
            cells: vec![vec![0, 2, 4], vec![1, 3, 5]],
            spacing: 0,
            radius: 10,
        }
    }

    const AREA: Rect = Rect { left: 0, top: 0, right: 2560, bottom: 1392 };

    #[test]
    fn zones_follow_the_cell_numbers_and_fill_the_area() {
        let zones = google().zones(AREA);
        assert_eq!(zones.len(), 6);
        assert_eq!(zones[0], Rect { left: 0, top: 0, right: 865, bottom: 914 });
        assert_eq!(zones[1].top, 914); // under zone 0, as the cell map says
        assert_eq!(zones[5], Rect { left: 1706, top: 914, right: 2560, bottom: 1392 });
    }

    #[test]
    fn merged_cells_make_one_zone_and_spacing_is_applied() {
        let grid = Grid { cells: vec![vec![0, 1, 1], vec![0, 2, 3]], spacing: 16, ..google() };
        let zones = grid.zones(AREA);
        assert_eq!(zones.len(), 4);
        assert_eq!((zones[0].left, zones[0].top, zones[0].bottom), (16, 16, 1376));
        assert_eq!(zones[1].right, 2544);
        assert_eq!(zones[1].left - zones[0].right, 16);
    }

    #[test]
    fn a_boundary_selects_both_neighbours() {
        let zones = google().zones(AREA);
        assert_eq!(zones_at(&zones, Point { x: 400, y: 400 }, 10), [0]);
        assert_eq!(zones_at(&zones, Point { x: 868, y: 400 }, 10), [0, 2]);
        assert!(zones_at(&zones, Point { x: -500, y: 400 }, 10).is_empty());
    }

    #[test]
    fn spanning_takes_everything_in_between() {
        let zones = google().zones(AREA);
        assert_eq!(spanning(&zones, &[0], &[3]), [0, 1, 2, 3]);
        assert_eq!(union(&zones, &[0, 2]), Some(Rect { left: 0, top: 0, right: 1706, bottom: 914 }));
    }

    #[test]
    fn even_layouts_cover_the_area_exactly() {
        for vertical in [false, true] {
            let zones = Grid::even("x", 3, vertical).zones(AREA);
            assert_eq!(zones.len(), 3);
            assert_eq!(union(&zones, &[0, 1, 2]), Some(AREA));
        }
    }
}
