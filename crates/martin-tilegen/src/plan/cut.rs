//! A layer's `cut`: the areas of the objects of an inside set, cut out of a polygon feature, or the part of it they
//! cover.
//!
//! Each member becomes an area as wide as its `width`: a disc around a node, a band along a line with round ends, and
//! a polygon grown by half the width. The feature and the areas are cut in meters, in a plane through the feature's
//! center, then go back to Web Mercator unit coordinates.
//!
//! The part of the feature the areas leave uncovered and the part they cover come from one difference and one
//! intersection of the same shapes, so a layer keeping the uncovered part and one keeping the covered part split the
//! feature between them. With a `min_width`, the uncovered parts narrower than it that touch the areas then move to
//! the covered part, as far as `min_width` from the areas. Then a piece of the covered part below [`SLIVER_AREA`] next
//! to the uncovered part moves to it, then such a piece of the uncovered part moves to the covered part. Last, pieces
//! below [`DUST`] are dropped.
//!
//! The boolean operations of `geo` panic on some invalid polygons, such as a building whose outline crosses itself. A
//! cut with a `min_width` that panics is made again without it. A panic while growing the areas, or in a cut without
//! `min_width`, leaves the feature uncut, so that the two parts still split it. Each such feature counts once as a
//! failed evaluation of the `width`.

use std::f64::consts::PI;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::Ordering;

use geo::algorithm::buffer::{BufferStyle, LineJoin};
use geo::{Area as _, BooleanOps as _, BoundingRect as _, Buffer as _, Intersects as _, MapCoords as _, unary_union};
use geo_types::{Coord, Geometry, LineString, MultiLineString, MultiPolygon, Polygon, Rect};
use martin_tile_utils::EARTH_CIRCUMFERENCE;
use tracing::warn;

use super::{CutKeep, Plan, PlannedCut};
use crate::expr::PropSlots;
use crate::props::{KeyId, Prop, SourceStr};
use crate::source::InsideMember;

/// Square meters: a piece of one part next to the other that is smaller than this goes to the other.
const SLIVER_AREA: f64 = 0.01;

/// Meters: a piece this close to the other part is next to it.
const NEXT_TO: f64 = 0.01;

/// Square meters: a piece smaller than this, such as the needles a union leaves along shared edges, is dropped.
const DUST: f64 = 1e-6;

/// What a `cut` leaves of a polygon feature.
#[derive(Debug, PartialEq)]
pub(super) enum Cut {
    /// The feature as it is, for a cut that keeps the uncovered part: no object of the set gives an area, or the cut
    /// failed.
    Unchanged,
    /// Nothing: the feature is left out.
    Dropped,
    /// These polygons.
    Polygons(Vec<Polygon<f64>>),
}

impl Plan {
    /// `polygons`, a feature's polygons in Web Mercator unit coordinates, cut by the areas of its `members` of the
    /// cut's set; `slots` is scratch for evaluating the width, and `errors` counts failed widths and failed cuts.
    pub(super) fn cut(
        &self,
        cut: &PlannedCut,
        polygons: &[Polygon<f64>],
        members: &[InsideMember],
        slots: &mut PropSlots,
        errors: &mut [u64],
    ) -> Cut {
        let mut shapes = members
            .iter()
            .filter(|member| usize::from(member.set) == cut.set)
            .filter_map(|member| Some((member, member.shape.as_deref()?)))
            .peekable();
        let without_areas = match cut.keep {
            CutKeep::Uncovered => Cut::Unchanged,
            CutKeep::Covered => Cut::Dropped,
        };
        if shapes.peek().is_none() {
            return without_areas;
        }
        let Some(frame) = Frame::around(polygons) else {
            return Cut::Dropped;
        };
        let widths: Vec<(&Geometry<f64>, f64)> = shapes
            .filter_map(|(member, shape)| {
                let props = member_props(member);
                Some((shape, self.eval(&cut.width, &slots.bind(&cut.keys, &props), errors)?))
            })
            .collect();
        if widths.is_empty() {
            return without_areas;
        }
        // The cut reads the areas no farther than `min_width + NEXT_TO` from the feature.
        let areas = unless_panic(|| {
            widths
                .iter()
                .flat_map(|&(shape, width)| frame.area(shape, width / 2.0, cut.min_width + NEXT_TO))
                .collect::<Vec<_>>()
        });
        if areas.as_ref().is_some_and(Vec::is_empty) {
            return without_areas;
        }
        let feature = MultiPolygon::new(polygons.iter().map(|polygon| frame.to_meters(polygon)).collect());
        let (parts, failed) = match areas {
            Some(areas) => split_unless_panic(|min_width| split(&feature, &areas, min_width), cut.min_width),
            None => (None, true),
        };
        if failed {
            errors[cut.width.index] += 1;
            if !cut.warned.swap(true, Ordering::Relaxed) {
                let layer = &self.layers[self.exprs[cut.width.index].layer].name;
                warn!("layer `{layer}`: `cut` failed on a polygon, so it was cut without `min_width`, or not at all");
            }
        }
        let Some((uncovered, covered)) = parts else {
            return without_areas;
        };
        let kept = match cut.keep {
            CutKeep::Uncovered => uncovered,
            CutKeep::Covered => covered,
        };
        if kept.0.is_empty() {
            return Cut::Dropped;
        }
        Cut::Polygons(kept.0.iter().map(|polygon| frame.to_units(polygon)).collect())
    }
}

/// `run`'s result, or `None` if it panics.
fn unless_panic<T>(run: impl FnOnce() -> T) -> Option<T> {
    panic::catch_unwind(AssertUnwindSafe(run)).ok()
}

/// The parts `split` gives with `min_width`, or without it if that panics, or `None` if that panics too; and whether a
/// split panicked. Each panic still reaches the panic hook.
fn split_unless_panic(split: impl Fn(f64) -> Parts, min_width: f64) -> (Option<Parts>, bool) {
    let attempt = |min_width| unless_panic(|| split(min_width));
    match attempt(min_width) {
        Some(parts) => (Some(parts), false),
        None if min_width > 0.0 => (attempt(0.0), true),
        None => (None, true),
    }
}

/// The part of a feature that the areas leave uncovered, and the part they cover.
type Parts = (MultiPolygon<f64>, MultiPolygon<f64>);

/// The parts of `feature` that `areas` leave uncovered and that they cover, in meters, which split it between them.
fn split(feature: &MultiPolygon<f64>, areas: &[Polygon<f64>], min_width: f64) -> Parts {
    let areas = unary_union(areas);
    let uncovered = feature.difference(&areas);
    let covered = feature.intersection(&areas);
    let (uncovered, covered) = if min_width > 0.0 {
        let (uncovered, narrow) = narrow_parts(uncovered, &areas, min_width);
        (uncovered, join(covered, &narrow))
    } else {
        (uncovered, covered)
    };
    let (covered, to_uncover) = slivers(covered, &uncovered);
    let uncovered = join(uncovered, &to_uncover);
    let (uncovered, to_cover) = slivers(uncovered, &covered);
    let covered = join(covered, &to_cover);
    let without_dust = |shape: MultiPolygon<f64>| -> MultiPolygon<f64> {
        shape
            .into_iter()
            .filter(|piece| piece.unsigned_area() >= DUST)
            .collect()
    };
    (without_dust(uncovered), without_dust(covered))
}

/// `shape` with `pieces` added.
fn join(shape: MultiPolygon<f64>, pieces: &MultiPolygon<f64>) -> MultiPolygon<f64> {
    if pieces.0.is_empty() {
        return shape;
    }
    // A difference can give a polygon a hole wound like its exterior, which `unary_union` would read as filled.
    shape.union(pieces)
}

/// `uncovered` without its parts narrower than `min_width` that touch `areas`, as far as `min_width` from them, and
/// those parts.
fn narrow_parts(
    uncovered: MultiPolygon<f64>,
    areas: &MultiPolygon<f64>,
    min_width: f64,
) -> (MultiPolygon<f64>, MultiPolygon<f64>) {
    // The opening grows a little past the uncovered part's edges, so that the narrow parts are whole pieces, not
    // hairlines along every edge. Neither it nor the reach shares edges with the uncovered part: in i_overlay 4.5,
    // the difference of a shape and a part of it with the same edges can exhaust the memory.
    let wide = opening(&uncovered, min_width).buffer(NEXT_TO);
    let reach = areas.buffer(min_width).difference(&wide);
    let near = areas.buffer(NEXT_TO);
    let (narrow, apart): (Vec<_>, Vec<_>) = uncovered
        .intersection(&reach)
        .into_iter()
        .partition(|piece| overlaps(piece, &near));
    if narrow.is_empty() {
        return (uncovered, MultiPolygon::new(narrow));
    }
    let rest = join(uncovered.difference(&reach), &MultiPolygon::new(apart));
    (rest, MultiPolygon::new(narrow))
}

/// The pieces of `shape` other than its slivers next to `other`, and those slivers: pieces below [`SLIVER_AREA`].
fn slivers(shape: MultiPolygon<f64>, other: &MultiPolygon<f64>) -> (MultiPolygon<f64>, MultiPolygon<f64>) {
    if shape.iter().all(|piece| piece.unsigned_area() >= SLIVER_AREA) {
        return (shape, MultiPolygon::new(vec![]));
    }
    let near = other.buffer(NEXT_TO);
    let (slivers, kept) = shape
        .into_iter()
        .partition(|piece| piece.unsigned_area() < SLIVER_AREA && overlaps(piece, &near));
    (MultiPolygon::new(kept), MultiPolygon::new(slivers))
}

/// Whether `piece` and `near` share some area.
fn overlaps(piece: &Polygon<f64>, near: &MultiPolygon<f64>) -> bool {
    // Not `Intersects`: one more caller of its test of two `Line`s makes the compiler stop inlining that test into the
    // validation of polygons, which costs a basemap without any cut 0.3 % more instructions.
    !piece.intersection(near).0.is_empty()
}

/// `shape` without its parts narrower than `width`: shrunk by half of it, then grown back, with mitered corners so
/// that the corners of the parts that stay keep their shape.
fn opening(shape: &MultiPolygon<f64>, width: f64) -> MultiPolygon<f64> {
    // A corner sharper than 10 degrees is beveled, so a spike grows back no farther than about 6 widths.
    let style = |distance: f64| BufferStyle::new(distance).line_join(LineJoin::Miter(PI / 18.0));
    shape
        .buffer_with_style(style(-width / 2.0))
        .buffer_with_style(style(width / 2.0))
}

/// A member's tags, then its id and type, by the keys [`member_keys`](super::member_keys) gives them.
fn member_props(member: &InsideMember) -> Vec<(KeyId, Prop<SourceStr>)> {
    let tags = member.tags.iter().map(|tag| tag.clone().map(Prop::Str));
    let id = Some(Prop::I64(member.id));
    let osm_type = Some(Prop::Str(SourceStr::from_static(member.osm_type)));
    (0u32..)
        .zip(tags.chain([id, osm_type]))
        .filter_map(|(pos, prop)| Some((KeyId::new(pos), prop?)))
        .collect()
}

/// A plane in meters through a point of Web Mercator unit coordinates, where Web Mercator keeps its scale.
struct Frame {
    origin: Coord<f64>,
    /// Meters on the ground per Web Mercator unit, at the origin.
    meters: f64,
    /// The bounding box of the polygons, in meters.
    bounds: Rect<f64>,
}

impl Frame {
    /// The plane through the center of the bounding box of `polygons`, `None` if they have no coordinates.
    fn around(polygons: &[Polygon<f64>]) -> Option<Self> {
        let rect = polygons.iter().filter_map(Polygon::bounding_rect).reduce(|a, b| {
            let min = Coord {
                x: a.min().x.min(b.min().x),
                y: a.min().y.min(b.min().y),
            };
            let max = Coord {
                x: a.max().x.max(b.max().x),
                y: a.max().y.max(b.max().y),
            };
            Rect::new(min, max)
        })?;
        let origin = rect.center();
        // Web Mercator's scale grows with 1 / cos(latitude), which is cosh of the unit y's distance from the
        // equator in radians of the projected plane.
        let meters = EARTH_CIRCUMFERENCE / (PI * (1.0 - 2.0 * origin.y)).cosh();
        let bounds = Rect::new((rect.min() - origin) * meters, (rect.max() - origin) * meters);
        Some(Self { origin, meters, bounds })
    }

    /// The area of `shape`, in Web Mercator unit coordinates, grown by `radius` meters, in meters. It is exact within
    /// `look` meters of the polygons' bounding box.
    fn area(&self, shape: &Geometry<f64>, radius: f64, look: f64) -> Vec<Polygon<f64>> {
        // Only the part of `shape` within `radius + look` is grown: in i_overlay 4.5, growing a line many kilometers
        // long by a millimeter can exhaust the memory.
        clip(
            shape.map_coords(|c| self.meters_of(c)),
            grown(self.bounds, radius + look),
        )
        .map_or_else(Vec::new, |shape| shape.buffer(radius).0)
    }

    fn meters_of(&self, c: Coord<f64>) -> Coord<f64> {
        (c - self.origin) * self.meters
    }

    fn units_of(&self, c: Coord<f64>) -> Coord<f64> {
        c / self.meters + self.origin
    }

    fn to_meters(&self, polygon: &Polygon<f64>) -> Polygon<f64> {
        polygon.map_coords(|c| self.meters_of(c))
    }

    fn to_units(&self, polygon: &Polygon<f64>) -> Polygon<f64> {
        polygon.map_coords(|c| self.units_of(c))
    }
}

/// `rect` grown by `by` on every side.
fn grown(rect: Rect<f64>, by: f64) -> Rect<f64> {
    let by = Coord { x: by, y: by };
    Rect::new(rect.min() - by, rect.max() + by)
}

/// The part of `shape` inside `rect`, `None` if none is. A line leaving `rect` is cut where it leaves.
fn clip(shape: Geometry<f64>, rect: Rect<f64>) -> Option<Geometry<f64>> {
    let bounds = shape.bounding_rect()?;
    if !bounds.intersects(&rect) {
        return None;
    }
    let inside =
        |c: Coord<f64>| rect.min().x <= c.x && c.x <= rect.max().x && rect.min().y <= c.y && c.y <= rect.max().y;
    if inside(bounds.min()) && inside(bounds.max()) {
        return Some(shape);
    }
    let clipped = match shape {
        Geometry::LineString(line) => {
            let pieces = clip_line(&line, rect);
            if pieces.is_empty() {
                return None;
            }
            Geometry::MultiLineString(MultiLineString::new(pieces))
        }
        Geometry::Polygon(polygon) => Geometry::MultiPolygon(polygon.intersection(&rect.to_polygon())),
        Geometry::MultiPolygon(polygons) => Geometry::MultiPolygon(polygons.intersection(&rect.to_polygon())),
        // Members are points, lines, and polygons, and a point is inside `rect` or left out above.
        shape @ (Geometry::Point(_)
        | Geometry::Line(_)
        | Geometry::MultiPoint(_)
        | Geometry::MultiLineString(_)
        | Geometry::GeometryCollection(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_)) => shape,
    };
    Some(clipped)
}

/// The pieces of `line` inside `rect`, with the same vertices inside it.
fn clip_line(line: &LineString<f64>, rect: Rect<f64>) -> Vec<LineString<f64>> {
    let mut pieces: Vec<Vec<Coord<f64>>> = Vec::new();
    for segment in line.lines() {
        let Some((start, end)) = clip_segment(segment.start, segment.end, rect) else {
            continue;
        };
        match pieces.last_mut() {
            Some(piece) if piece.last() == Some(&start) => piece.push(end),
            _ => pieces.push(vec![start, end]),
        }
    }
    pieces.into_iter().map(LineString::new).collect()
}

/// The part of the segment from `a` to `b` inside `rect`, by Liang and Barsky, with `a` and `b` as they are if inside.
fn clip_segment(a: Coord<f64>, b: Coord<f64>, rect: Rect<f64>) -> Option<(Coord<f64>, Coord<f64>)> {
    let d = b - a;
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for (towards, room) in [
        (-d.x, a.x - rect.min().x),
        (d.x, rect.max().x - a.x),
        (-d.y, a.y - rect.min().y),
        (d.y, rect.max().y - a.y),
    ] {
        if towards == 0.0 {
            if room < 0.0 {
                return None;
            }
        } else if towards < 0.0 {
            enter = enter.max(room / towards);
        } else {
            leave = leave.min(room / towards);
        }
    }
    let at = |t: f64| {
        if t <= 0.0 {
            a
        } else if t >= 1.0 {
            b
        } else {
            a + d * t
        }
    };
    (enter <= leave).then(|| (at(enter), at(leave)))
}

#[cfg(test)]
mod tests {
    use geo::Rotate as _;
    use geo_types::{LineString, Point, coord};
    use wkt::TryFromWkt as _;

    use super::*;

    /// A xorshift generator, so the cases are the same on every run.
    struct Rng(u64);

    impl Rng {
        /// A number in `range`.
        fn next(&mut self, range: std::ops::Range<f64>) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            #[expect(clippy::cast_precision_loss, reason = "53 random bits")]
            let unit = (self.0 >> 11) as f64 / (1u64 << 53) as f64;
            range.start + unit * (range.end - range.start)
        }

        /// One of `0..n`.
        fn below(&mut self, n: u32) -> u32 {
            let n = f64::from(n);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "in 0..n, which fits in u32"
            )]
            let index = self.next(0.0..n).floor().min(n - 1.0) as u32;
            index
        }
    }

    /// A ring through `coords`, closed.
    fn ring(coords: &[(f64, f64)]) -> LineString<f64> {
        let mut ring: LineString<f64> = coords.iter().map(|&(x, y)| coord! { x: x, y: y }).collect();
        ring.close();
        ring
    }

    /// A building of up to 40 by 30 meters, turned by any angle: a rectangle, an L, a U, or a rectangle around a
    /// courtyard.
    fn building(rng: &mut Rng) -> Polygon<f64> {
        let (w, d) = (rng.next(10.0..40.0), rng.next(10.0..30.0));
        let wing = rng.next(2.0..w.min(d) / 2.5);
        let polygon = match rng.below(4) {
            0 => Polygon::new(ring(&[(0.0, 0.0), (w, 0.0), (w, d), (0.0, d)]), vec![]),
            1 => Polygon::new(
                ring(&[(0.0, 0.0), (w, 0.0), (w, wing), (wing, wing), (wing, d), (0.0, d)]),
                vec![],
            ),
            2 => Polygon::new(
                ring(&[
                    (0.0, 0.0),
                    (w, 0.0),
                    (w, d),
                    (w - wing, d),
                    (w - wing, wing),
                    (wing, wing),
                    (wing, d),
                    (0.0, d),
                ]),
                vec![],
            ),
            _ => Polygon::new(
                ring(&[(0.0, 0.0), (w, 0.0), (w, d), (0.0, d)]),
                vec![ring(&[
                    (wing, wing),
                    (wing, d - wing),
                    (w - wing, d - wing),
                    (w - wing, wing),
                ])],
            ),
        };
        polygon.rotate_around_point(rng.next(0.0..360.0), Point::new(0.0, 0.0))
    }

    /// The areas of one to four passages of 2.5 to 6 meters: lines of one or two segments through, into or past the
    /// building, or along one of its walls, a little inside or outside it.
    fn passages(rng: &mut Rng, building: &Polygon<f64>) -> Vec<Polygon<f64>> {
        let walls: Vec<_> = building.exterior().lines().collect();
        (0..=rng.below(4))
            .flat_map(|_| {
                let width = rng.next(2.5..6.0);
                let line = if rng.below(3) == 0 {
                    let wall = walls[usize::try_from(rng.below(u32::try_from(walls.len()).unwrap())).unwrap()];
                    let along = wall.delta() / wall.delta().x.hypot(wall.delta().y);
                    let offset = coord! { x: -along.y, y: along.x } * (width / 2.0 + rng.next(-1.0..1.0));
                    LineString::new(vec![wall.start - along * 5.0 + offset, wall.end + along * 5.0 + offset])
                } else {
                    let points = 2 + rng.below(2);
                    std::iter::repeat_with(|| coord! { x: rng.next(-40.0..40.0), y: rng.next(-40.0..40.0) })
                        .take(points as usize)
                        .collect()
                };
                line.buffer(width / 2.0).0
            })
            .collect()
    }

    /// Asserts that `uncovered` and `covered` split `feature`, and that the uncovered part has no sliver next to the
    /// covered part. The covered part can keep one that came from the uncovered part, next to it only within
    /// [`NEXT_TO`].
    fn assert_split(feature: &MultiPolygon<f64>, (uncovered, covered): &Parts) {
        let area = feature.unsigned_area();
        let total = uncovered.unsigned_area() + covered.unsigned_area();
        assert!((total - area).abs() < 1e-6 * area, "{total} m² != {area} m²");
        let overlap = uncovered.intersection(covered).unsigned_area();
        assert!(overlap < 1e-6 * area, "the parts overlap by {overlap} m²");
        let near = covered.buffer(NEXT_TO);
        let sliver = uncovered
            .iter()
            .find(|piece| piece.unsigned_area() < SLIVER_AREA && piece.intersects(&near));
        assert!(sliver.is_none(), "a sliver next to the covered part: {sliver:?}");
    }

    #[test]
    fn the_uncovered_and_the_covered_part_split_the_feature() {
        let mut rng = Rng(0x5eed);
        for min_width in [0.0, 1.0, 3.0] {
            for _ in 0..150 {
                let building = building(&mut rng);
                let areas = passages(&mut rng, &building);
                let feature = MultiPolygon::new(vec![building]);
                assert_split(&feature, &split(&feature, &areas, min_width));
            }
        }
    }

    /// A feature and its areas, as WKT on two lines of `data`.
    fn read(data: &str) -> (MultiPolygon<f64>, Vec<Polygon<f64>>) {
        let mut lines = data.lines().map(|line| MultiPolygon::try_from_wkt_str(line).unwrap());
        (lines.next().unwrap(), lines.next().unwrap().0)
    }

    #[test]
    fn a_hole_wound_like_its_exterior_stays_a_hole_when_pieces_join() {
        let square = |min: f64, max: f64| ring(&[(min, min), (max, min), (max, max), (min, max)]);
        let shape = MultiPolygon::new(vec![Polygon::new(square(0.0, 10.0), vec![square(4.0, 6.0)])]);
        let piece = MultiPolygon::new(vec![Polygon::new(square(20.0, 21.0), vec![])]);
        assert!((join(shape, &piece).unsigned_area() - 97.0).abs() < 1e-9);
    }

    /// Two buildings and the passages between them, where a difference once gave the uncovered part a hole wound like
    /// its exterior.
    #[test]
    fn two_buildings_between_passages_split_without_overlap() {
        let (feature, areas) = read(include_str!("../../tests/data/cut/overlap.wkt"));
        for min_width in [0.0, 0.3, 3.0, 10.0, 100.0] {
            assert_split(&feature, &split(&feature, &areas, min_width));
        }
    }

    /// Buildings whose outlines cross themselves, on which the boolean operations once panicked with a `min_width`,
    /// split with it, and the parts cover what the areas leave uncovered and what they cover.
    #[test]
    fn buildings_whose_outlines_cross_themselves_split_with_min_width() {
        for (data, min_width) in [
            (include_str!("../../tests/data/cut/bow_tie.wkt"), 3.0),
            (include_str!("../../tests/data/cut/bow_ties.wkt"), 0.3),
        ] {
            let (feature, areas) = read(data);
            let (uncovered, covered) = split(&feature, &areas, min_width);
            let areas = unary_union(&areas);
            let area = feature.difference(&areas).unsigned_area() + feature.intersection(&areas).unsigned_area();
            let total = uncovered.unsigned_area() + covered.unsigned_area();
            assert!((total - area).abs() < 1e-6 * area, "{total} m² != {area} m²");
        }
    }

    #[test]
    fn a_split_that_panics_is_made_again_without_min_width_and_then_not_at_all() {
        let parts = || (MultiPolygon::new(vec![]), MultiPolygon::new(vec![]));
        let (cut, failed) = split_unless_panic(
            |min_width| {
                assert!(min_width <= 0.0, "a split that panics");
                parts()
            },
            3.0,
        );
        assert_eq!((cut, failed), (Some(parts()), true));
        let (cut, failed) = split_unless_panic(
            |_| -> Parts { panic::resume_unwind(Box::new("a split that always panics")) },
            3.0,
        );
        assert_eq!((cut, failed), (None, true));
        let (cut, failed) = split_unless_panic(|_| parts(), 3.0);
        assert_eq!((cut, failed), (Some(parts()), false));
    }

    /// A 2 by 50 meter wing, which a passage crosses 1 meter from the main building.
    #[test]
    fn a_narrow_part_moves_only_as_far_as_min_width_from_the_areas() {
        let feature = unary_union(&[
            Rect::new(coord! { x: 0.0, y: 0.0 }, coord! { x: 20.0, y: 20.0 }).to_polygon(),
            Rect::new(coord! { x: 20.0, y: 9.0 }, coord! { x: 70.0, y: 11.0 }).to_polygon(),
        ]);
        let areas = [Rect::new(coord! { x: 21.0, y: -5.0 }, coord! { x: 25.0, y: 30.0 }).to_polygon()];
        let parts = split(&feature, &areas, 3.0);
        assert_split(&feature, &parts);
        // The passage, 4 by 2, the 1 meter of wing before it but the centimeter next to the building, and the 3 meters
        // after it.
        assert!(
            (parts.1.unsigned_area() - 15.98).abs() < 1e-6,
            "{}",
            parts.1.unsigned_area()
        );
    }

    #[test]
    fn a_line_clipped_to_a_rect_keeps_its_vertices_inside_and_breaks_where_it_leaves() {
        let rect = Rect::new(coord! { x: 0.0, y: 0.0 }, coord! { x: 10.0, y: 10.0 });
        let line = LineString::from(vec![
            (-5.0, 1.0),
            (3.3, 1.0),
            (3.3, 20.0),
            (7.7, 20.0),
            (7.7, 2.0),
            (7.7, -3.0),
        ]);
        let pieces = clip_line(&line, rect);
        assert_eq!(
            pieces,
            vec![
                LineString::from(vec![(0.0, 1.0), (3.3, 1.0), (3.3, 10.0)]),
                LineString::from(vec![(7.7, 10.0), (7.7, 2.0), (7.7, 0.0)]),
            ]
        );
        let outside = LineString::from(vec![(-5.0, -5.0), (-5.0, 20.0)]);
        assert_eq!(clip_line(&outside, rect), vec![]);
    }

    /// A line and a polygon that leave the rect, grown by 1 meter, as far as 2 meters around a 20 by 20 meter box. The
    /// line runs along the box 2.9 meters from it.
    #[test]
    fn a_member_clipped_to_a_rect_has_the_same_area_near_the_box() {
        let bounds = Rect::new(coord! { x: 0.0, y: 0.0 }, coord! { x: 20.0, y: 20.0 });
        let line = LineString::from(vec![
            (-300.0, 5.0),
            (10.0, 12.0),
            (12.0, -40.0),
            (-50.0, -2.9),
            (300.0, -2.9),
        ]);
        let polygon = Polygon::new(
            LineString::from(vec![
                (-300.0, 8.0),
                (300.0, 14.0),
                (300.0, 19.0),
                (-300.0, 9.0),
                (-300.0, 8.0),
            ]),
            vec![],
        );
        let look = grown(bounds, 2.0).to_polygon();
        for shape in [Geometry::LineString(line), Geometry::Polygon(polygon)] {
            let clipped = clip(shape.clone(), grown(bounds, 3.0)).expect("the shape crosses the box");
            assert_ne!(clipped, shape);
            let area = |shape: &Geometry<f64>| MultiPolygon::new(shape.buffer(1.0).0).intersection(&look);
            let (area, clipped_area) = (area(&shape), area(&clipped));
            let apart = area.xor(&clipped_area).unsigned_area();
            assert!(
                apart < 1e-6 * area.unsigned_area(),
                "{apart} of {}",
                area.unsigned_area()
            );
        }
    }

    #[test]
    fn a_line_whose_bounding_box_meets_the_rect_but_whose_segments_do_not_clips_to_nothing() {
        let rect = Rect::new(coord! { x: 0.0, y: 0.0 }, coord! { x: 10.0, y: 10.0 });
        let line = LineString::from(vec![(-5.0, 5.0), (-5.0, 20.0), (5.0, 20.0)]);
        assert_eq!(clip(Geometry::LineString(line), rect), None);
    }
}
