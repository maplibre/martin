//! Single-pass marching squares: each grid cell is visited once and traced at every threshold it spans.
//!
//! This is the scheme of maplibre-contour's `isolines.ts`, itself adapted from d3-contour.
//! Tracing every threshold in one sweep keeps the cost close to one pass over the grid, where tracing threshold by threshold costs one pass each.

use std::collections::{BTreeMap, HashMap, VecDeque};

use geo_types::{Coord, LineString};

use crate::tiles::contour::elevation::HeightGrid;

/// Where a segment starts or ends inside a cell.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// The segments through a cell, indexed by which corners sit at or above the threshold as `tl << 3 | tr << 2 | br << 1 | bl`.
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

/// A line still being stitched, ending at the cell edge `end`.
struct Fragment {
    level: i64,
    end: usize,
    points: VecDeque<Coord>,
}

/// One cell of the grid, its corner elevations and where it sits.
struct Cell {
    x: usize,
    y: usize,
    tl: f32,
    tr: f32,
    br: f32,
    bl: f32,
}

impl Cell {
    /// The case index for `threshold`.
    fn case(&self, threshold: f32) -> usize {
        (usize::from(self.tl >= threshold) << 3)
            | (usize::from(self.tr >= threshold) << 2)
            | (usize::from(self.br >= threshold) << 1)
            | usize::from(self.bl >= threshold)
    }

    /// A key for `side` shared with the neighbouring cell across it, in a grid `cols` samples wide.
    const fn edge(&self, side: Side, cols: usize) -> usize {
        let (a, b) = match side {
            Side::Left => (2 * self.x, 2 * self.y + 1),
            Side::Right => (2 * self.x + 2, 2 * self.y + 1),
            Side::Top => (2 * self.x + 1, 2 * self.y),
            Side::Bottom => (2 * self.x + 1, 2 * self.y + 2),
        };
        a + b * (2 * cols + 1)
    }

    /// Where `threshold` crosses `side`, with sample `(i, j)` at `((i + 0.5) * step, (j + 0.5) * step)`.
    #[expect(clippy::cast_precision_loss, reason = "a grid side is a few hundred samples")]
    fn crossing(&self, side: Side, threshold: f32, step: f64) -> Coord {
        let along = |from: f32, to: f32| f64::from((threshold - from) / (to - from));
        let (x, y) = (self.x as f64 + 0.5, self.y as f64 + 0.5);
        let (x, y) = match side {
            Side::Left => (x, y + along(self.tl, self.bl)),
            Side::Right => (x + 1.0, y + along(self.tr, self.br)),
            Side::Top => (x + along(self.tl, self.tr), y),
            Side::Bottom => (x + along(self.bl, self.br), y + 1.0),
        };
        Coord {
            x: x * step,
            y: y * step,
        }
    }
}

/// Traces `grid` at every multiple of `interval` strictly above its lowest and up to its highest valid elevation, except `skip`.
///
/// Returns the lines of each threshold, lowest threshold first, in grid units scaled by `step`.
/// A line that leaves the grid ends at the last sample it crosses, every other line is a closed ring.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "a level is an elevation divided by its interval, a few thousand at most"
)]
pub fn trace_levels(grid: &HeightGrid, interval: f32, skip: Option<f32>, step: f64) -> Vec<(f32, Vec<LineString>)> {
    let thresholds = grid.get_thresholds(interval);
    let (Some(&lowest), Some(&highest)) = (thresholds.first(), thresholds.last()) else {
        return Vec::new();
    };
    let (lowest, highest) = ((lowest / interval).round() as i64, (highest / interval).round() as i64);
    let threshold = |level: i64| level as f32 * interval;
    let skipped = |level: i64| skip.is_some_and(|skip| (threshold(level) - skip).abs() <= 1e-5);

    let (cols, rows) = grid.dimensions();
    let values = grid.values();
    let mut fragments: Vec<Fragment> = Vec::new();
    let mut by_start: HashMap<(i64, usize), usize> = HashMap::new();
    let mut by_end: HashMap<(i64, usize), usize> = HashMap::new();
    let mut lines: BTreeMap<i64, Vec<LineString>> = BTreeMap::new();

    for y in 0..rows.saturating_sub(1) {
        for x in 0..cols - 1 {
            let at = |dx: usize, dy: usize| values[(y + dy) * cols + x + dx];
            let cell = Cell {
                x,
                y,
                tl: at(0, 0),
                tr: at(1, 0),
                br: at(1, 1),
                bl: at(0, 1),
            };
            let min = cell.tl.min(cell.tr).min(cell.br).min(cell.bl);
            let max = cell.tl.max(cell.tr).max(cell.br).max(cell.bl);
            let first = ((min / interval).floor() as i64 + 1).max(lowest);
            let last = ((max / interval).floor() as i64).min(highest);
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
                                lines.entry(level).or_default().push(LineString::new(ring.into()));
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
                            level,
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

    for fragment in fragments.into_iter().filter(|f| !f.points.is_empty()) {
        lines
            .entry(fragment.level)
            .or_default()
            .push(LineString::new(fragment.points.into()));
    }
    lines
        .into_iter()
        .map(|(level, lines)| (threshold(level), lines))
        .collect()
}
