//! Marching squares over all thresholds in one pass, with the rings d3-contour traces.

use std::collections::{BTreeMap, HashMap, VecDeque};

use geo_types::{Coord, LineString};

use crate::tiles::contour::elevation::HeightGrid;

/// A side of a cell.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Segments through a cell, indexed by `tl << 3 | tr << 2 | br << 1 | bl` of the corners at or above the threshold.
const CASES: [&[(Side, Side)]; 16] = {
    use Side::{Bottom, Left, Right, Top};
    [
        &[],
        &[(Bottom, Left)],
        &[(Right, Bottom)],
        &[(Right, Left)],
        &[(Top, Right)],
        &[(Bottom, Left), (Top, Right)],
        &[(Top, Bottom)],
        &[(Top, Left)],
        &[(Left, Top)],
        &[(Bottom, Top)],
        &[(Left, Top), (Right, Bottom)],
        &[(Right, Top)],
        &[(Left, Right)],
        &[(Bottom, Right)],
        &[(Left, Bottom)],
        &[],
    ]
};

/// A partly stitched ring ending at edge `end`.
struct Fragment {
    end: usize,
    points: VecDeque<Coord>,
}

/// A cell by its top-left sample in the grid padded by one, with `None` for corners outside the grid.
struct Cell {
    x: usize,
    y: usize,
    tl: Option<f32>,
    tr: Option<f32>,
    br: Option<f32>,
    bl: Option<f32>,
}

impl Cell {
    /// Case index for `threshold`, with corners outside the grid below it.
    fn case(&self, threshold: f32) -> usize {
        let above = |corner: Option<f32>| usize::from(corner.is_some_and(|v| v >= threshold));
        (above(self.tl) << 3) | (above(self.tr) << 2) | (above(self.br) << 1) | above(self.bl)
    }

    /// Key of `side`, shared with the neighbouring cell.
    const fn edge(&self, side: Side, cols: usize) -> usize {
        let (a, b) = match side {
            Side::Left => (2 * self.x, 2 * self.y + 1),
            Side::Right => (2 * self.x + 2, 2 * self.y + 1),
            Side::Top => (2 * self.x + 1, 2 * self.y),
            Side::Bottom => (2 * self.x + 1, 2 * self.y + 2),
        };
        a + b * (2 * cols + 3)
    }

    /// Point where `threshold` crosses `side`, at the midpoint when the side leaves the grid.
    #[expect(clippy::cast_precision_loss, reason = "a grid side is a few hundred samples")]
    fn crossing(&self, side: Side, threshold: f32, step: f32) -> Coord {
        let at = |edge: usize, from: Option<f32>, to: Option<f32>| match (from, to) {
            (Some(from), Some(to)) => (edge as f32 + (threshold - from) / (to - from)) - 0.5,
            _ => edge as f32,
        };
        let (x, y) = (self.x as f32, self.y as f32);
        let (x, y) = match side {
            Side::Left => (x - 0.5, at(self.y, self.tl, self.bl)),
            Side::Right => (x + 0.5, at(self.y, self.tr, self.br)),
            Side::Top => (at(self.x, self.tl, self.tr), y - 0.5),
            Side::Bottom => (at(self.x, self.bl, self.br), y + 0.5),
        };
        Coord {
            x: f64::from(x * step),
            y: f64::from(y * step),
        }
    }
}

/// Rings at each multiple of `interval` in the grid's elevation range except `skip`, closed along the grid edge and scaled by `step`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "levels and grid sides are small"
)]
pub fn trace_levels(grid: &HeightGrid, interval: f32, skip: Option<f32>, step: f32) -> Vec<(f32, Vec<LineString>)> {
    let thresholds = grid.get_thresholds(interval);
    let (Some(&lowest), Some(&highest)) = (thresholds.first(), thresholds.last()) else {
        return Vec::new();
    };
    let (lowest, highest) = ((lowest / interval).round() as i64, (highest / interval).round() as i64);
    let threshold = |level: i64| level as f32 * interval;
    let skipped = |level: i64| skip.is_some_and(|skip| (threshold(level) - skip).abs() <= 1e-5);

    let (cols, rows) = grid.dimensions();
    let values = grid.values();
    let sample = |x: usize, y: usize| {
        let inside = (1..=cols).contains(&x) && (1..=rows).contains(&y);
        inside.then(|| values[(y - 1) * cols + x - 1])
    };
    let mut fragments: Vec<Fragment> = Vec::new();
    let mut by_start: HashMap<(i64, usize), usize> = HashMap::new();
    let mut by_end: HashMap<(i64, usize), usize> = HashMap::new();
    let mut rings: BTreeMap<i64, Vec<LineString>> = BTreeMap::new();

    for y in 0..=rows {
        for x in 0..=cols {
            let cell = Cell {
                x,
                y,
                tl: sample(x, y),
                tr: sample(x + 1, y),
                br: sample(x + 1, y + 1),
                bl: sample(x, y + 1),
            };
            let corners = [cell.tl, cell.tr, cell.br, cell.bl];
            let max = corners.iter().flatten().copied().fold(f32::MIN, f32::max);
            let min = corners
                .iter()
                .try_fold(f32::MAX, |min, corner| corner.map(|v| min.min(v)));
            let first = min.map_or(lowest, |min| ((min / interval).floor() as i64).max(lowest));
            let last = ((max / interval).floor() as i64 + 1).min(highest);
            for level in (first..=last).filter(|&level| !skipped(level)) {
                let threshold = threshold(level);
                for &(from, to) in CASES[cell.case(threshold)] {
                    let start = (level, cell.edge(from, cols));
                    let end = (level, cell.edge(to, cols));
                    if let Some(f) = by_end.remove(&start) {
                        if let Some(g) = by_start.remove(&end) {
                            if f == g {
                                let mut ring = std::mem::take(&mut fragments[f].points);
                                ring.push_back(cell.crossing(to, threshold, step));
                                rings.entry(level).or_default().push(LineString::new(ring.into()));
                            } else {
                                let tail = std::mem::take(&mut fragments[g].points);
                                fragments[f].points.extend(tail);
                                fragments[f].end = fragments[g].end;
                                by_end.insert((level, fragments[f].end), f);
                            }
                        } else {
                            fragments[f].points.push_back(cell.crossing(to, threshold, step));
                            fragments[f].end = end.1;
                            by_end.insert(end, f);
                        }
                    } else if let Some(f) = by_start.remove(&end) {
                        fragments[f].points.push_front(cell.crossing(from, threshold, step));
                        by_start.insert(start, f);
                    } else {
                        by_start.insert(start, fragments.len());
                        by_end.insert(end, fragments.len());
                        fragments.push(Fragment {
                            end: end.1,
                            points: VecDeque::from([
                                cell.crossing(from, threshold, step),
                                cell.crossing(to, threshold, step),
                            ]),
                        });
                    }
                }
            }
        }
    }

    rings
        .into_iter()
        .map(|(level, rings)| (threshold(level), rings))
        .collect()
}
