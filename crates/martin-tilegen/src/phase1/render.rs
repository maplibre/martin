//! Renders one feature into tile pieces for every zoom it has in its layer, pushed straight into a sort buffer.

use std::iter::once;
use std::ops::{Range, RangeInclusive};

use geo::{BoundingRect, Intersects as _};
use geo_types::{Coord, LineString, Polygon, Rect};
use map_tile_toolkit::{ClipMode, PolygonSlice, Quantizer, Slicer, signed_area_2x};
use martin_tile_utils::{TileCoord, TileRect, bbox_to_xyz};
use tilejson::Bounds;

use crate::phase1::simplify::Simplifier;
use crate::phase1::thinning_grid;
use crate::phase1::touch::TileBox;
use crate::plan::ThinningGrid;
use crate::sort::record::{EncodedProps, Geom, Vertex, encode};
use crate::sort::{LayerId, Seq, SortBuffer, SortKey};
use crate::{LayerGrid, TileGenError, TileGenResult, TileId, TileOrder};

/// Simplification and size thresholds are in pixels of a 256-pixel tile, as in Planetiler.
pub(crate) const TILE_PIXELS: f64 = 256.0;

#[derive(thiserror::Error, Debug)]
#[non_exhaustive]
pub enum RenderLayerError {
    #[error("the zoom range is empty")]
    EmptyZooms,

    #[error("extent {extent} at max zoom {max_zoom} overflows the i32 grid")]
    ZoomGridOverflow { extent: u32, max_zoom: u8 },

    #[error("buffer {buffer} is not below half the extent {extent} or above 65535")]
    InvalidBuffer { buffer: u32, extent: u32 },

    #[error("extent {extent} is not a power of two from 64 to 2097152")]
    InvalidExtent { extent: u32 },
}

#[derive(thiserror::Error, Debug)]
#[non_exhaustive]
pub enum GeometryError {
    #[error("a coordinate is outside the i32 zoom grid")]
    CoordOverflow,

    #[error("a line with {0} vertices does not fit a record")]
    TooManyVertices(usize),

    #[error(transparent)]
    Slice(#[from] map_tile_toolkit::TileError),
}

/// A feature in Web Mercator unit coordinates (see [`project`](crate::project)), as one layer renders it.
pub struct Feature<'a> {
    pub id: Option<u64>,
    pub geom: FeatureGeom<'a>,
    pub props: &'a EncodedProps,
    /// From each zoom on, ascending, these replace `props`.
    pub bands: &'a [(u8, EncodedProps)],
    /// The `sort_by` key of the feature in its layer, if the layer has one.
    pub sort: Option<&'a [u8]>,
    /// Rendered only where these meet the layer's zooms.
    pub zooms: RangeInclusive<u8>,
    /// RDP tolerance.
    pub simplify: PixelThreshold,
    /// Lines and polygons whose bounding box is smaller than this are dropped. Size only shrinks with
    /// zoom, so a dropped feature stays dropped.
    pub min_size: PixelThreshold,
    /// The grid thinning at each zoom it covers, one per zoom at most; points rendered there carry their square.
    pub thinning_grid: &'a [ThinningGrid],
}

#[derive(Clone, Copy, Debug)]
pub enum FeatureGeom<'a> {
    Points(&'a [Coord<f64>]),
    Lines(&'a [LineString<f64>]),
    Polygons(&'a [Polygon<f64>]),
}

impl<'a> FeatureGeom<'a> {
    /// The lines, or every polygon ring; points have none.
    fn paths(self) -> impl Iterator<Item = &'a LineString<f64>> {
        let (lines, polygons): (&[LineString<f64>], &[Polygon<f64>]) = match self {
            FeatureGeom::Points(_) => (&[], &[]),
            FeatureGeom::Lines(lines) => (lines, &[]),
            FeatureGeom::Polygons(polygons) => (&[], polygons),
        };
        let rings = polygons.iter().flat_map(|p| once(p.exterior()).chain(p.interiors()));
        lines.iter().chain(rings)
    }

    /// Whether a polygon holds `c`; lines and points hold nothing.
    fn holds(self, c: Coord<f64>) -> bool {
        match self {
            FeatureGeom::Polygons(polygons) => polygons.iter().any(|p| p.intersects(&c)),
            FeatureGeom::Points(_) | FeatureGeom::Lines(_) => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderLayer {
    /// The layer byte of the sort key.
    pub index: u8,
    pub zooms: RangeInclusive<u8>,
    pub grid: LayerGrid,
    pub clip_mode: ClipMode,
    /// Per zoom from `zooms.start()`, the only tiles kept.
    tiles: Option<Vec<TileRect>>,
    /// The only zoom rendered, and the only tiles kept there.
    window: Option<TileRect>,
}

/// Pixels of a 256-pixel tile, with a separate value for the layer's max zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelThreshold {
    pub below_max_zoom: f64,
    pub at_max_zoom: f64,
}

impl PixelThreshold {
    pub const ZERO: Self = Self {
        below_max_zoom: 0.0,
        at_max_zoom: 0.0,
    };

    /// 0.1 px, and 1/16 px at the max zoom, matching Planetiler.
    pub const DEFAULT_SIMPLIFY: Self = Self {
        below_max_zoom: 0.1,
        at_max_zoom: 0.0625,
    };

    /// 1 px, and 1/16 px at the max zoom, matching Planetiler.
    pub const DEFAULT_MIN_SIZE: Self = Self {
        below_max_zoom: 1.0,
        at_max_zoom: 0.0625,
    };
}

impl RenderLayer {
    /// A clipped layer keeping every tile in `zooms`.
    pub fn new(index: u8, zooms: RangeInclusive<u8>, grid: LayerGrid) -> Result<Self, RenderLayerError> {
        let max_zoom = *zooms.end();
        if zooms.is_empty() {
            return Err(RenderLayerError::EmptyZooms);
        }
        // Even, so halves round to the same neighbor in every tile's frame as in tile mode.
        if !grid.extent.is_power_of_two() || !(1 << 6..=1 << 21).contains(&grid.extent) {
            return Err(RenderLayerError::InvalidExtent { extent: grid.extent });
        }
        let fits = u64::from(grid.extent)
            .checked_shl(u32::from(max_zoom))
            .is_some_and(|s| s <= 1 << 30);
        if !fits {
            return Err(RenderLayerError::ZoomGridOverflow {
                extent: grid.extent,
                max_zoom,
            });
        }
        if grid.buffer >= grid.extent / 2 || u16::try_from(grid.buffer).is_err() {
            return Err(invalid_buffer(grid));
        }
        Ok(Self {
            index,
            zooms,
            grid,
            clip_mode: ClipMode::Clipped,
            tiles: None,
            window: None,
        })
    }

    /// [`ClipMode::Unclipped`] gives every tile that any point, line or polygon of a feature reaches the
    /// whole feature, so polygons get no fill ranges.
    #[must_use]
    pub fn with_clip_mode(mut self, clip_mode: ClipMode) -> Self {
        self.clip_mode = clip_mode;
        self
    }

    /// Keeps only the tiles intersecting the WGS84 `bounds`.
    #[must_use]
    pub fn with_bounds(mut self, bounds: Bounds) -> Self {
        let tiles = self.zooms.clone().map(|zoom| {
            let (min_x, min_y, max_x, max_y) = bbox_to_xyz(bounds.left, bounds.bottom, bounds.right, bounds.top, zoom);
            TileRect::new(zoom, min_x, min_y, max_x, max_y)
        });
        self.tiles = Some(tiles.collect());
        self
    }

    /// Renders only the tiles of `window`, at its zoom. Thresholds still follow the layer's zooms, so
    /// those tiles come out as when every zoom is rendered.
    #[must_use]
    pub fn with_window(mut self, window: TileRect) -> Self {
        self.window = Some(window);
        self
    }

    /// The zooms the layer, the feature and the window all cover.
    fn zooms_for(&self, feature: &Feature<'_>) -> RangeInclusive<u8> {
        let mut start = (*self.zooms.start()).max(*feature.zooms.start());
        let mut end = (*self.zooms.end()).min(*feature.zooms.end());
        if let Some(window) = self.window {
            start = start.max(window.zoom);
            end = end.min(window.zoom);
        }
        start..=end
    }

    fn contains(&self, zoom: u8, x: u32, y: u32) -> bool {
        let (xs, ys) = self.tile_bounds(zoom);
        xs.contains(&x) && ys.contains(&y)
    }

    /// The tile columns and rows of `zoom` that [`with_bounds`](Self::with_bounds) and
    /// [`with_window`](Self::with_window) allow.
    fn tile_bounds(&self, zoom: u8) -> (Range<u32>, Range<u32>) {
        let (xs, ys) = match &self.tiles {
            Some(tiles) => span(tiles[usize::from(zoom - self.zooms.start())]),
            None => (0..1 << zoom, 0..1 << zoom),
        };
        match self.window {
            Some(window) => {
                let (wx, wy) = span(window);
                (overlap(&xs, &wx), overlap(&ys, &wy))
            }
            None => (xs, ys),
        }
    }

    /// The tiles of `zoom` this layer keeps that a feature quantized to `vertices` can reach, buffer
    /// included, as the slicer's inclusive window in the feature's frame: its columns past the
    /// antimeridian stay unwrapped, as [`Ctx::push`] wraps them. `None` when it reaches none of them.
    fn reachable(
        &self,
        zoom: u8,
        vertices: &[Coord<i32>],
    ) -> TileGenResult<Option<(map_tile_toolkit::TileId, map_tile_toolkit::TileId)>> {
        let (Some(lo), Some(hi)) = (vertices.iter().map(|c| c.x).min(), vertices.iter().map(|c| c.x).max()) else {
            return Ok(None);
        };
        let columns = tiles_meeting(f64::from(lo), f64::from(hi), self.grid)?;
        self.window(zoom, columns, (i32::MIN, i32::MAX))
    }

    /// The tiles this layer keeps within the tile `columns` and `rows` of `zoom`, as [`Self::reachable`].
    fn window(
        &self,
        zoom: u8,
        (first, last): (i32, i32),
        (top, bottom): (i32, i32),
    ) -> TileGenResult<Option<(map_tile_toolkit::TileId, map_tile_toolkit::TileId)>> {
        let (xs, ys) = self.tile_bounds(zoom);
        let (top, bottom) = (
            i64::from(ys.start).max(i64::from(top)),
            (i64::from(ys.end) - 1).min(i64::from(bottom)),
        );
        if xs.is_empty() || top > bottom {
            return Ok(None);
        }
        let (first, last) = (i64::from(first), i64::from(last));
        let side = 1i64 << zoom;
        let (mut min, mut max) = (i64::MAX, i64::MIN);
        for world in first.div_euclid(side)..=last.div_euclid(side) {
            let start = (i64::from(xs.start) + world * side).max(first);
            let end = (i64::from(xs.end - 1) + world * side).min(last);
            if start <= end {
                (min, max) = (min.min(start), max.max(end));
            }
        }
        if min > max {
            return Ok(None);
        }
        let tile = |x: i64, y: i64| -> TileGenResult<map_tile_toolkit::TileId> {
            let x = i32::try_from(x).map_err(|_overflow| GeometryError::CoordOverflow)?;
            let y = i32::try_from(y).map_err(|_overflow| GeometryError::CoordOverflow)?;
            Ok(map_tile_toolkit::TileId::new(x, y))
        };
        Ok(Some((tile(min, top)?, tile(max, bottom)?)))
    }

    /// The RDP tolerance at `zoom` in Web Mercator units.
    fn epsilon(&self, zoom: u8, simplify: PixelThreshold) -> f64 {
        self.pixels(zoom, simplify) / (TILE_PIXELS * scale(zoom))
    }

    /// The smallest tolerance over `zooms` that simplifies at all, or infinity.
    fn min_epsilon(&self, zooms: RangeInclusive<u8>, simplify: PixelThreshold) -> f64 {
        zooms
            .map(|zoom| self.epsilon(zoom, simplify))
            .filter(|&epsilon| epsilon > 0.0)
            .reduce(f64::min)
            .unwrap_or(f64::INFINITY)
    }

    /// Picks the threshold value that applies at `zoom`.
    fn pixels(&self, zoom: u8, threshold: PixelThreshold) -> f64 {
        if zoom == *self.zooms.end() {
            threshold.at_max_zoom
        } else {
            threshold.below_max_zoom
        }
    }

    /// Every tile's buffered box, in its own frame.
    fn tile_box(&self) -> Result<TileBox, GeometryError> {
        Ok(TileBox::new(to_i32(self.grid.extent)?, to_i32(self.grid.buffer)?))
    }
}

/// The columns and rows of `rect`, end exclusive.
fn span(rect: TileRect) -> (Range<u32>, Range<u32>) {
    (rect.min_x..rect.max_x + 1, rect.min_y..rect.max_y + 1)
}

fn overlap(a: &Range<u32>, b: &Range<u32>) -> Range<u32> {
    a.start.max(b.start)..a.end.min(b.end)
}

#[derive(Default)]
pub struct Renderer {
    /// One slicer per layer grid and clip mode, for lines and polygons, reused across features.
    slicers: Vec<((LayerGrid, ClipMode), Slicer)>,
    /// The quantized feature in the zoom's global grid: ring counts per polygon, line or ring lengths,
    /// and vertices.
    polys: Vec<u32>,
    parts: Vec<u32>,
    vertices: Vec<Coord<i32>>,
    simplifier: Simplifier,
    /// Rounds each simplified polygon onto the tile grid.
    quantizer: Quantizer,
    /// One tile's piece, shaped the same with tile-local vertices.
    piece: PieceBuf,
    /// The slicer's output for the feature at one zoom, which comes in no particular order: every
    /// line run or polygon ring with its tile, its vertices tile-local in `sliced_vertices`.
    sliced: Vec<SlicedPart>,
    sliced_vertices: Vec<Vertex>,
    /// The tiles whose buffered box one point, or an unclipped feature's source, intersects at one zoom.
    reached: Vec<map_tile_toolkit::TileId>,
    /// Each tile a point reaches, with the index of its rounded vertex in `vertices`.
    points: Vec<(i32, i32, usize)>,
    /// The label grid group of each of `vertices`, when the feature's points are gridded at this zoom.
    groups: Vec<u64>,
    /// Fill runs as `(x_start, x_end, y)`, and the tile-id ranges they become.
    runs: Vec<(i32, i32, i32)>,
    ranges: Vec<Range<u64>>,
    /// Features skipped at a zoom because they could not be quantized or sliced, by layer index.
    pub slice_errors: Vec<SliceErrors>,
    /// Whether polygon rings start where `ST_AsMVTGeom`'s wagyu starts them, see [`Renderer::with_wagyu_ring_starts`].
    wagyu_ring_starts: bool,
    /// The feature's rings before quantizing, for the direction each quantized ring was drawn in.
    source: SourceRings,
}

/// A feature's rings before quantizing, as quantized rings, which wind one way per kind, are matched with them.
#[derive(Debug, Default)]
struct SourceRings {
    /// Each ring's rounded bounding box and winding, sorted by bounding box.
    rings: Vec<SourceRing>,
    /// How the exteriors wind.
    exteriors: Winds,
    /// How the holes wind.
    holes: Winds,
}

impl SourceRings {
    /// Whether the quantized `ring`, an exterior or a hole, runs against its source: as every source ring of its kind
    /// does, else as the one with its bounding box, else not.
    fn reversed(&self, ring: &[Coord<i32>], exterior: bool) -> bool {
        let source = match if exterior { self.exteriors } else { self.holes } {
            Winds::Alike { positive } => Some(positive),
            Winds::Absent | Winds::Mixed => self
                .rings
                .binary_search_by_key(&ring_bbox(ring), |source| source.bbox)
                .ok()
                .map(|i| self.rings[i].positive),
        };
        source.is_some_and(|positive| positive != (signed_area_2x(ring) > 0))
    }
}

/// A ring before quantizing, as a quantized ring is matched with it.
#[derive(Clone, Copy, Debug)]
struct SourceRing {
    /// `[min_x, min_y, max_x, max_y]` of its vertices rounded to the zoom grid, as the quantized ring's are.
    bbox: [i32; 4],
    /// Whether it winds positive in the zoom grid.
    positive: bool,
}

/// How a feature's exteriors, or its holes, wind before quantizing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Winds {
    /// The feature has none.
    #[default]
    Absent,
    /// Every one winds positive, or every one negative.
    Alike { positive: bool },
    /// Some wind each way.
    Mixed,
}

impl Winds {
    /// These and one more ring winding `positive` or not.
    fn and(self, positive: bool) -> Self {
        match self {
            Self::Absent => Self::Alike { positive },
            Self::Alike { positive: alike } if alike == positive => self,
            Self::Alike { .. } | Self::Mixed => Self::Mixed,
        }
    }
}

#[derive(Debug, Default)]
pub struct SliceErrors {
    pub count: u64,
    /// The failure with the lowest [`Seq`], so the reported feature does not depend on threading.
    pub first: Option<SliceError>,
}

#[derive(Debug)]
pub struct SliceError {
    pub seq: Seq,
    pub id: Option<u64>,
    pub zoom: u8,
    pub error: GeometryError,
}

impl SliceErrors {
    pub fn merge(&mut self, other: Self) {
        self.count += other.count;
        if let Some(error) = other.first {
            self.record_first(error);
        }
    }

    fn record_first(&mut self, error: SliceError) {
        if self.first.as_ref().is_none_or(|first| error.seq < first.seq) {
            self.first = Some(error);
        }
    }
}

impl Renderer {
    /// Starts each polygon ring where wagyu, which `ST_AsMVTGeom` runs polygons through, starts it, in tiles that get the whole polygon.
    #[must_use]
    pub fn with_wagyu_ring_starts(mut self, wagyu_ring_starts: bool) -> Self {
        self.wagyu_ring_starts = wagyu_ring_starts;
        self
    }

    /// Pushes the feature's pieces for every zoom in [`RenderLayer::zooms_for`], highest zoom first.
    pub fn render(
        &mut self,
        order: TileOrder,
        layer: &RenderLayer,
        seq: Seq,
        feature: &Feature<'_>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        let ctx = Ctx {
            order,
            layer,
            seq,
            feature,
        };
        let zooms = layer.zooms_for(feature);
        match feature.geom {
            FeatureGeom::Points(points) => {
                let Some(bbox) = points.iter().map(BoundingRect::bounding_rect).reduce(union) else {
                    return Ok(());
                };
                for zoom in zooms.rev() {
                    let result = self.render_points(&ctx, zoom, points, bbox, out);
                    self.skip_unrenderable(&ctx, zoom, result)?;
                }
            }
            FeatureGeom::Lines(lines) => {
                let bbox = lines.iter().filter_map(BoundingRect::bounding_rect).reduce(union);
                let min_epsilon = layer.min_epsilon(zooms.clone(), feature.simplify);
                self.simplifier.set_lines(lines, min_epsilon);
                self.render_zooms(&ctx, zooms, bbox, out, |r, zoom, bbox, out| {
                    r.render_lines(&ctx, zoom, bbox, out)
                })?;
            }
            FeatureGeom::Polygons(polygons) => {
                let bbox = polygons.iter().filter_map(BoundingRect::bounding_rect).reduce(union);
                let min_epsilon = layer.min_epsilon(zooms.clone(), feature.simplify);
                self.simplifier.set_polygons(polygons, min_epsilon);
                self.render_zooms(&ctx, zooms, bbox, out, |r, zoom, bbox, out| {
                    r.render_polygons(&ctx, zoom, bbox, out)
                })?;
            }
        }
        Ok(())
    }

    /// Max zoom first, stopping once the feature is below the minimum size (size only shrinks with zoom).
    /// A zoom the slicer cannot handle is counted and skipped; lower zooms span fewer tiles and may work.
    fn render_zooms(
        &mut self,
        ctx: &Ctx<'_>,
        zooms: RangeInclusive<u8>,
        bbox: Option<Rect<f64>>,
        out: &mut SortBuffer<'_>,
        mut render: impl FnMut(&mut Self, u8, Rect<f64>, &mut SortBuffer<'_>) -> TileGenResult<()>,
    ) -> TileGenResult<()> {
        let Some(bbox) = bbox else {
            return Ok(());
        };
        for zoom in zooms.rev() {
            let size = bbox.width().max(bbox.height()) * TILE_PIXELS * scale(zoom);
            if size < ctx.layer.pixels(zoom, ctx.feature.min_size) {
                break;
            }
            if Self::misses_kept_tiles(ctx, zoom, bbox) {
                continue;
            }
            let result = render(self, zoom, bbox, out);
            self.skip_unrenderable(ctx, zoom, result)?;
        }
        Ok(())
    }

    /// Whether `bbox`, widened by one grid unit, surely misses every kept tile of `zoom`.
    fn misses_kept_tiles(ctx: &Ctx<'_>, zoom: u8, bbox: Rect<f64>) -> bool {
        let grid = ctx.layer.grid;
        let shift = world_shift(bbox);
        let world = scale(zoom) * f64::from(grid.extent);
        if quantize(bbox.min(), shift, world).is_err() || quantize(bbox.max(), shift, world).is_err() {
            return false;
        }
        let lo = to_grid(bbox.min(), shift, world);
        let hi = to_grid(bbox.max(), shift, world);
        let Ok(columns) = tiles_meeting(lo.x - 1.0, hi.x + 1.0, grid) else {
            return false;
        };
        let Ok(rows) = tiles_meeting(lo.y - 1.0, hi.y + 1.0, grid) else {
            return false;
        };
        matches!(ctx.layer.window(zoom, columns, rows), Ok(None))
    }

    /// Records a feature that could not be quantized or sliced at `zoom` and lets rendering go on;
    /// any other error is returned.
    fn skip_unrenderable(&mut self, ctx: &Ctx<'_>, zoom: u8, result: TileGenResult<()>) -> TileGenResult<()> {
        match result {
            Err(TileGenError::Geometry(error @ (GeometryError::Slice(_) | GeometryError::CoordOverflow))) => {
                let index = usize::from(ctx.layer.index);
                if self.slice_errors.len() <= index {
                    self.slice_errors.resize_with(index + 1, SliceErrors::default);
                }
                let errors = &mut self.slice_errors[index];
                errors.count += 1;
                errors.record_first(SliceError {
                    seq: ctx.seq,
                    id: ctx.feature.id,
                    zoom,
                    error,
                });
                Ok(())
            }
            other => other,
        }
    }

    /// Quantizes the points at `zoom`, keeping one of those rounding onto the same vertex, and pushes one
    /// piece per tile whose buffered box a point intersects before rounding (unclipped, all the points).
    fn render_points(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        points: &[Coord<f64>],
        bbox: Rect<f64>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        let grid = ctx.layer.grid;
        let (shift, world) = (world_shift(bbox), scale(zoom) * f64::from(grid.extent));
        let (lo, hi) = (to_grid(bbox.min(), shift, world), to_grid(bbox.max(), shift, world));
        let (columns, rows) = (tiles_meeting(lo.x, hi.x, grid)?, tiles_meeting(lo.y, hi.y, grid)?);
        let Some(window) = ctx.layer.window(zoom, columns, rows)? else {
            return Ok(());
        };
        let thinning_grid = ctx.feature.thinning_grid.iter().find(|g| g.zooms.contains(&zoom));
        self.vertices.clear();
        self.points.clear();
        self.groups.clear();
        for &c in points {
            let [x, y] = quantize(c, shift, world)?;
            let group = thinning_grid.and_then(|g| thinning_grid::group(g, zoom, grid.extent, c));
            // Quadratic, as multipoints are usually small. Points rounded together stay apart in
            // different label grid squares.
            let index = (0..self.vertices.len())
                .position(|i| self.vertices[i] == Coord { x, y } && self.groups.get(i).copied() == group)
                .unwrap_or_else(|| {
                    self.vertices.push(Coord { x, y });
                    self.groups.extend(group);
                    self.vertices.len() - 1
                });
            let at = to_grid(c, shift, world);
            self.reached.clear();
            push_segment_tiles(at, at, grid, window, &mut self.reached)?;
            self.points.extend(self.reached.iter().map(|t| (t.x, t.y, index)));
        }
        let gridded = thinning_grid.filter(|_| self.groups.len() == self.vertices.len());
        self.points.sort_unstable();
        self.points.dedup();
        for tile in self.points.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (tx, ty, _) = tile[0];
            let origin = tile_origin((tx, ty), grid)?;
            self.piece.clear();
            let local = |c: Coord<i32>| [c.x - origin.0, c.y - origin.1];
            if ctx.layer.clip_mode == ClipMode::Unclipped {
                self.piece.vertices.extend(self.vertices.iter().map(|&c| local(c)));
                self.piece.groups.extend_from_slice(&self.groups);
            } else {
                self.piece
                    .vertices
                    .extend(tile.iter().map(|&(_, _, i)| local(self.vertices[i])));
                if gridded.is_some() {
                    self.piece.groups.extend(tile.iter().map(|&(_, _, i)| self.groups[i]));
                }
            }
            let geom = match gridded {
                Some(g) => Geom::GriddedPoints {
                    groups: &self.piece.groups,
                    vertices: &self.piece.vertices,
                    limit: g.limit.get(),
                },
                None => Geom::Points(&self.piece.vertices),
            };
            ctx.push(zoom, tx, ty, geom, out)?;
        }
        Ok(())
    }

    /// Simplifies and quantizes the lines at `zoom`, slices them into tiles and pushes one piece per
    /// tile. Called once per feature and zoom.
    fn render_lines(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        bbox: Rect<f64>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        self.parts.clear();
        self.vertices.clear();
        let shift = world_shift(bbox);
        let epsilon = ctx.layer.epsilon(zoom, ctx.feature.simplify);
        let world = scale(zoom) * f64::from(ctx.layer.grid.extent);
        for line in self.simplifier.lines(epsilon) {
            let start = self.vertices.len();
            match push_quantized(&mut self.vertices, line, shift, world)? {
                0 | 1 => self.vertices.truncate(start),
                n => self.parts.push(vertex_count(n)?),
            }
        }

        let (parts, vertices) = (std::mem::take(&mut self.parts), std::mem::take(&mut self.vertices));
        let result = if ctx.layer.clip_mode == ClipMode::Unclipped {
            self.push_unclipped(ctx, zoom, bbox, (&[], &parts, &vertices), out)
        } else {
            match sole_tile(&vertices, ctx.layer.grid)? {
                Some(tile) => self.push_whole(ctx, zoom, tile, (&[], &parts, &vertices), out),
                None => self.slice_lines(ctx, zoom, &parts, &vertices, out),
            }
        };
        (self.parts, self.vertices) = (parts, vertices);
        result
    }

    /// Slices each line into the kept tiles it reaches and pushes one piece per tile, holding every run
    /// of the feature's lines there. A slicer error drops the whole feature at this zoom: nothing is
    /// pushed until every line is sliced.
    fn slice_lines(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        parts: &[u32],
        vertices: &[Coord<i32>],
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        let Some((min, max)) = ctx.layer.reachable(zoom, vertices)? else {
            return Ok(());
        };
        let tile_box = ctx.layer.tile_box()?;
        let pos = self.slicer_index(ctx.layer)?;
        let slicer = &self.slicers[pos].1;
        self.sliced.clear();
        self.sliced_vertices.clear();
        let mut rest = vertices;
        for &len in parts {
            let (line, tail) = rest.split_at(len as usize);
            rest = tail;
            for slice in slicer.line(line).map_err(GeometryError::from)? {
                let tile = slice.tile();
                if !(min.x..=max.x).contains(&tile.x) || !(min.y..=max.y).contains(&tile.y) {
                    continue;
                }
                let start = self.sliced_vertices.len();
                self.sliced_vertices.extend(slice.run().iter().map(|c| [c.x, c.y]));
                if !tile_box.holds_length(&self.sliced_vertices[start..]) {
                    self.sliced_vertices.truncate(start);
                    continue;
                }
                self.sliced.push(SlicedPart {
                    tile: slice.tile(),
                    polygon: 0,
                    start,
                    len: vertex_count(self.sliced_vertices.len() - start)?,
                });
            }
        }
        self.push_sliced(ctx, zoom, PieceKind::Lines, out)
    }

    /// Unclipped: pushes the whole quantized `feature` to each tile whose buffered box its source intersects,
    /// the test tile mode makes with `ST_Intersects` before it simplifies and rounds.
    fn push_unclipped(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        bbox: Rect<f64>,
        feature: Rings<'_>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        if feature.1.is_empty() {
            return Ok(());
        }
        let grid = ctx.layer.grid;
        let (shift, world) = (world_shift(bbox), scale(zoom) * f64::from(grid.extent));
        let (lo, hi) = (to_grid(bbox.min(), shift, world), to_grid(bbox.max(), shift, world));
        let (columns, rows) = (tiles_meeting(lo.x, hi.x, grid)?, tiles_meeting(lo.y, hi.y, grid)?);
        // The bounding box intersects one tile's buffered box alone, so the feature does too.
        if columns.0 == columns.1 && rows.0 == rows.1 {
            return self.push_whole(ctx, zoom, (columns.0, rows.0), feature, out);
        }
        let Some(window) = ctx.layer.window(zoom, columns, rows)? else {
            return Ok(());
        };
        self.reached.clear();
        for path in ctx.feature.geom.paths() {
            let path = path.0.iter().map(|&c| to_grid(c, shift, world));
            push_path_tiles(path, grid, window, &mut self.reached)?;
        }
        if let FeatureGeom::Polygons(_) = ctx.feature.geom {
            self.add_covered(ctx.feature.geom, grid, (shift, world), window);
        }
        self.push_reached(ctx, zoom, feature, out)
    }

    /// Adds to [`Self::reached`], which holds the tiles the polygons' edges intersect, the other tiles of `window`
    /// they cover: a run of tiles in a row with no edge in it lies all inside or all outside, so its first center
    /// decides.
    fn add_covered(
        &mut self,
        geom: FeatureGeom<'_>,
        grid: LayerGrid,
        (shift, world): (f64, f64),
        (min, max): (map_tile_toolkit::TileId, map_tile_toolkit::TileId),
    ) {
        self.reached.sort_unstable();
        self.reached.dedup();
        let edges = self.reached.len();
        let extent = f64::from(grid.extent);
        for row in min.y..=max.y {
            let mut inside = None;
            for column in min.x..=max.x {
                let tile = map_tile_toolkit::TileId::new(column, row);
                if self.reached[..edges].binary_search(&tile).is_ok() {
                    inside = None;
                    continue;
                }
                let center = Coord {
                    x: (f64::from(column) + 0.5) * extent / world - shift,
                    y: (f64::from(row) + 0.5) * extent / world,
                };
                if *inside.get_or_insert_with(|| geom.holds(center)) {
                    self.reached.push(tile);
                }
            }
        }
    }

    /// Pushes the whole feature to each tile in [`Self::reached`].
    fn push_reached(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        feature: Rings<'_>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        self.reached.sort_unstable_by_key(|t| (t.x, t.y));
        self.reached.dedup();
        let reached = std::mem::take(&mut self.reached);
        let result = reached
            .iter()
            .try_for_each(|t| self.push_whole(ctx, zoom, (t.x, t.y), feature, out));
        self.reached = reached;
        result
    }

    /// Pushes one piece per tile from [`Self::sliced`]: the tile's parts in the order they were
    /// sliced (a stable sort by tile keeps each line's runs, and each polygon's rings, together and
    /// in order).
    fn push_sliced(&mut self, ctx: &Ctx<'_>, zoom: u8, kind: PieceKind, out: &mut SortBuffer<'_>) -> TileGenResult<()> {
        self.sliced.sort_by_key(|p| (p.tile.x, p.tile.y));
        for tile in self.sliced.chunk_by(|a, b| a.tile == b.tile) {
            self.piece.clear();
            for polygon in tile.chunk_by(|a, b| a.polygon == b.polygon) {
                for part in polygon {
                    self.piece.parts.push(part.len);
                    self.piece
                        .vertices
                        .extend_from_slice(&self.sliced_vertices[part.start..part.start + part.len as usize]);
                }
                if kind == PieceKind::Polygons {
                    self.piece.polys.push(len32(polygon.len())?);
                }
            }
            let geom = match kind {
                PieceKind::Lines => self.piece.lines(),
                PieceKind::Polygons => self.piece.polygons(),
            };
            ctx.push(zoom, tile[0].tile.x, tile[0].tile.y, geom, out)?;
        }
        Ok(())
    }

    fn render_polygons(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        bbox: Rect<f64>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        self.polys.clear();
        self.parts.clear();
        self.vertices.clear();
        let shift = world_shift(bbox);
        let epsilon = ctx.layer.epsilon(zoom, ctx.feature.simplify);
        let world = scale(zoom) * f64::from(ctx.layer.grid.extent);
        let polygons = self
            .simplifier
            .polygons(epsilon)
            .map(|rings| rings.map(move |ring| ring.map(move |c| to_grid(c, shift, world))));
        let quantized = self
            .quantizer
            .multi_polygon(polygons)
            .map_err(|_overflow| GeometryError::CoordOverflow)?;
        for polygon in quantized.polygons() {
            let first_ring = self.parts.len();
            for ring in polygon {
                let start = self.vertices.len();
                for &vertex in ring.iter().chain(ring.first()) {
                    push_vertex(&mut self.vertices, start, vertex);
                }
                self.vertices.pop();
                trim_ring_seam(&mut self.vertices, start);
                self.parts.push(vertex_count(self.vertices.len() - start)?);
            }
            self.polys.push(len32(self.parts.len() - first_ring)?);
        }
        let unclipped = ctx.layer.clip_mode == ClipMode::Unclipped;
        let sole = if unclipped {
            None
        } else {
            sole_tile(&self.vertices, ctx.layer.grid)?
        };
        if self.wagyu_ring_starts && (unclipped || sole.is_some()) {
            self.start_rings_like_wagyu(None, epsilon, shift, world)?;
        } else if self.wagyu_ring_starts && self.polys.len() > 1 {
            self.start_rings_like_wagyu(Some(ctx.layer.grid), epsilon, shift, world)?;
        }
        let (polys, parts, vertices) = (
            std::mem::take(&mut self.polys),
            std::mem::take(&mut self.parts),
            std::mem::take(&mut self.vertices),
        );
        let result = if unclipped {
            self.push_unclipped(ctx, zoom, bbox, (&polys, &parts, &vertices), out)
        } else {
            match sole {
                Some(tile) => self.push_whole(ctx, zoom, tile, (&polys, &parts, &vertices), out),
                None => self.slice_polygons(ctx, zoom, &polys, &parts, &vertices, out),
            }
        };
        (self.polys, self.parts, self.vertices) = (polys, parts, vertices);
        result
    }

    /// Rotates each quantized ring to where wagyu starts it, read in its source direction: the rings of every polygon,
    /// or with a `grid`, of each polygon that [`sole_tile`] puts whole in one tile, as the slicer leaves those unchanged.
    fn start_rings_like_wagyu(
        &mut self,
        grid: Option<LayerGrid>,
        epsilon: f64,
        shift: f64,
        world: f64,
    ) -> TileGenResult<()> {
        let mut indexed = false;
        let (mut first_ring, mut start) = (0, 0);
        for p in 0..self.polys.len() {
            let rings = first_ring..first_ring + self.polys[p] as usize;
            let len: usize = self.parts[rings.clone()].iter().map(|&n| n as usize).sum();
            let whole = match grid {
                None => true,
                Some(grid) => sole_tile(&self.vertices[start..start + len], grid)?.is_some(),
            };
            if whole && !indexed {
                self.index_source_rings(epsilon, shift, world);
                indexed = true;
            }
            for (i, r) in rings.enumerate() {
                let end = start + self.parts[r] as usize;
                if whole {
                    let ring = &mut self.vertices[start..end];
                    let first = wagyu_start(ring, self.source.reversed(ring, i == 0));
                    ring.rotate_left(first);
                }
                start = end;
            }
            first_ring += self.polys[p] as usize;
        }
        Ok(())
    }

    /// Fills [`Self::source`] with the feature's rings at `epsilon`, in the zoom grid of `shift` and `world`.
    fn index_source_rings(&mut self, epsilon: f64, shift: f64, world: f64) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the quantizer rounded these into `i32` already"
        )]
        let unit = |v: f64| v.round_ties_even() as i32;
        self.source.rings.clear();
        (self.source.exteriors, self.source.holes) = (Winds::Absent, Winds::Absent);
        for rings in self.simplifier.polygons(epsilon) {
            for (i, ring) in rings.enumerate() {
                let (mut lo, mut hi) = (
                    Coord::from((f64::INFINITY, f64::INFINITY)),
                    Coord::from((f64::NEG_INFINITY, f64::NEG_INFINITY)),
                );
                let area = signed_area_2x_f64(ring.map(|c| to_grid(c, shift, world)).inspect(|c| {
                    (lo.x, lo.y) = (lo.x.min(c.x), lo.y.min(c.y));
                    (hi.x, hi.y) = (hi.x.max(c.x), hi.y.max(c.y));
                }));
                if area != 0.0 {
                    let winds = if i == 0 {
                        &mut self.source.exteriors
                    } else {
                        &mut self.source.holes
                    };
                    *winds = winds.and(area > 0.0);
                }
                self.source.rings.push(SourceRing {
                    bbox: [unit(lo.x), unit(lo.y), unit(hi.x), unit(hi.y)],
                    positive: area > 0.0,
                });
            }
        }
        self.source.rings.sort_unstable_by_key(|source| source.bbox);
    }

    /// A feature in one tile is that tile's piece, unchanged but for the tile-local frame.
    fn push_whole(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        (tx, ty): (i32, i32),
        feature: Rings<'_>,
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        self.piece.set_whole(feature, tile_origin((tx, ty), ctx.layer.grid)?);
        let geom = if feature.0.is_empty() {
            self.piece.lines()
        } else {
            self.piece.polygons()
        };
        ctx.push(zoom, tx, ty, geom, out)
    }

    fn slice_polygons(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        polys: &[u32],
        parts: &[u32],
        vertices: &[Coord<i32>],
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        if polys.is_empty() {
            return Ok(());
        }
        let Some((min, max)) = ctx.layer.reachable(zoom, vertices)? else {
            return Ok(());
        };
        let mut rings = Vec::with_capacity(parts.len());
        let mut rest = vertices;
        for &len in parts {
            let (ring, tail) = rest.split_at(len as usize);
            rings.push(ring);
            rest = tail;
        }
        let tile_box = ctx.layer.tile_box()?;
        let pos = self.slicer_index(ctx.layer)?;
        let slicer = &mut self.slicers[pos].1;
        self.sliced.clear();
        self.sliced_vertices.clear();
        self.runs.clear();
        // Each polygon is sliced on its own; its pieces and those of the feature's other polygons in
        // a tile make one piece there, and nothing is pushed until every polygon is sliced.
        let mut rest = rings.as_slice();
        for (polygon, &count) in (0_u32..).zip(polys) {
            let (polygon_rings, tail) = rest.split_at(count as usize);
            rest = tail;
            let mut pieces = slicer
                .polygon(polygon_rings)
                .map_err(GeometryError::from)?
                .within(min, max);
            while let Some(slice) = pieces.next() {
                match slice.map_err(GeometryError::from)? {
                    PolygonSlice::Piece(piece) => {
                        let (first_part, first_vertex) = (self.sliced.len(), self.sliced_vertices.len());
                        for ring in piece.rings() {
                            let start = self.sliced_vertices.len();
                            self.sliced_vertices.extend(ring.iter().map(|c| [c.x, c.y]));
                            // The slicer closes rings; records store them open.
                            self.sliced_vertices.pop();
                            self.sliced.push(SlicedPart {
                                tile: piece.tile(),
                                polygon,
                                start,
                                len: vertex_count(self.sliced_vertices.len() - start)?,
                            });
                        }
                        let vertices = &self.sliced_vertices;
                        let rings = self.sliced[first_part..]
                            .iter()
                            .map(|p| &vertices[p.start..p.start + p.len as usize]);
                        if !tile_box.holds_area(rings) {
                            self.sliced.truncate(first_part);
                            self.sliced_vertices.truncate(first_vertex);
                        }
                    }
                    PolygonSlice::Run(run) => self.runs.push((run.x.start, run.x.end, run.y)),
                }
            }
        }
        self.push_sliced(ctx, zoom, PieceKind::Polygons, out)?;
        self.push_fills(ctx, zoom, out)
    }

    /// Rows with the same column span merge into rectangles, which become contiguous id ranges.
    fn push_fills(&mut self, ctx: &Ctx<'_>, zoom: u8, out: &mut SortBuffer<'_>) -> TileGenResult<()> {
        self.runs.sort_unstable();
        let side = 1i32 << zoom;
        let (allowed_x, allowed_y) = ctx.layer.tile_bounds(zoom);
        let runs = std::mem::take(&mut self.runs);
        let mut result = Ok(());
        for group in runs.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1) && a.2.checked_add(1) == Some(b.2)) {
            if result.is_err() {
                break;
            }
            let (x0, x1, y0) = group[0];
            let rows = group.len();
            let ys = clip(
                y0..y0.saturating_add(i32::try_from(rows).unwrap_or(i32::MAX)),
                0..side,
                &allowed_y,
            );
            // A feature past the antimeridian covers wrapped columns.
            let mut x = x0;
            while x < x1 && result.is_ok() {
                let world = x.div_euclid(side) * side;
                let end = x1.min(world + side);
                let xs = clip(x - world..end - world, 0..side, &allowed_x);
                x = end;
                if !xs.is_empty() && !ys.is_empty() {
                    result = self.push_rect(ctx, zoom, (xs, ys.clone()), out);
                }
            }
        }
        self.runs = runs;
        result
    }

    fn push_rect(
        &mut self,
        ctx: &Ctx<'_>,
        zoom: u8,
        (xs, ys): (Range<u32>, Range<u32>),
        out: &mut SortBuffer<'_>,
    ) -> TileGenResult<()> {
        self.ranges.clear();
        ctx.order.fill_ranges(zoom, xs, ys, &mut self.ranges)?;
        for range in &self.ranges {
            ctx.push_id(zoom, TileId::new(range.start)?, Geom::FillRange { end: range.end }, out)?;
        }
        Ok(())
    }

    /// The slicer for the layer's grid and clip mode, created on first use and reused across features.
    fn slicer_index(&mut self, layer: &RenderLayer) -> TileGenResult<usize> {
        let key = (layer.grid, layer.clip_mode);
        if let Some(pos) = self.slicers.iter().position(|(k, _)| *k == key) {
            return Ok(pos);
        }
        let grid = layer.grid;
        let buffer = u16::try_from(grid.buffer).map_err(|_too_large| invalid_buffer(grid))?;
        let slicer = Slicer::new(grid.extent, buffer)
            .map_err(GeometryError::from)?
            .with_clip_mode(layer.clip_mode);
        self.slicers.push((key, slicer));
        Ok(self.slicers.len() - 1)
    }
}

/// What every piece of one [`Renderer::render`] call shares: the sort order, the layer, and the
/// feature with its [`Seq`].
struct Ctx<'a> {
    order: TileOrder,
    layer: &'a RenderLayer,
    seq: Seq,
    feature: &'a Feature<'a>,
}

impl Ctx<'_> {
    /// Tiles past the antimeridian wrap around; tiles past the poles (only ever buffer) are dropped.
    fn push(&self, zoom: u8, tx: i32, ty: i32, geom: Geom<'_>, out: &mut SortBuffer<'_>) -> TileGenResult<()> {
        let side = 1i32 << zoom;
        let (Ok(x), Ok(y)) = (u32::try_from(tx.rem_euclid(side)), u32::try_from(ty)) else {
            return Ok(());
        };
        if y >= side.cast_unsigned() || !self.layer.contains(zoom, x, y) {
            return Ok(());
        }
        self.push_id(
            zoom,
            self.order.tile_id(TileCoord::new_unchecked(zoom, x, y))?,
            geom,
            out,
        )
    }

    fn push_id(&self, zoom: u8, tile_id: TileId, geom: Geom<'_>, out: &mut SortBuffer<'_>) -> TileGenResult<()> {
        let props = self.props_at(zoom);
        out.push_with(SortKey::new(tile_id, LayerId::new(self.layer.index), self.seq), |buf| {
            encode(buf, self.feature.id, self.feature.sort, props, geom);
        })
    }

    fn props_at(&self, zoom: u8) -> &EncodedProps {
        self.feature
            .bands
            .iter()
            .rev()
            .find(|(from, _)| *from <= zoom)
            .map_or(self.feature.props, |(_, props)| props)
    }
}

/// A quantized feature in its zoom's global grid: ring counts per polygon, line or ring lengths, vertices.
type Rings<'a> = (&'a [u32], &'a [u32], &'a [Coord<i32>]);

/// One line run or polygon ring the slicer put in `tile`, its vertices at `start..start + len` of
/// [`Renderer::sliced_vertices`]. `polygon` numbers the feature's polygons, so a polygon's rings stay
/// together in a tile.
#[derive(Clone, Copy)]
struct SlicedPart {
    tile: map_tile_toolkit::TileId,
    polygon: u32,
    start: usize,
    len: u32,
}

/// The shape of the pieces [`Renderer::push_sliced`] builds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PieceKind {
    Lines,
    Polygons,
}

/// One tile's piece of a feature, shaped like [`Rings`] with tile-local vertices.
#[derive(Default)]
struct PieceBuf {
    /// The label grid group of each of `vertices`, for gridded points.
    groups: Vec<u64>,
    polys: Vec<u32>,
    parts: Vec<u32>,
    vertices: Vec<Vertex>,
}

impl PieceBuf {
    fn clear(&mut self) {
        self.groups.clear();
        self.polys.clear();
        self.parts.clear();
        self.vertices.clear();
    }

    /// The whole feature in the frame of the tile at `origin`.
    fn set_whole(&mut self, (polys, parts, vertices): Rings<'_>, (ox, oy): (i32, i32)) {
        self.clear();
        self.polys.extend_from_slice(polys);
        self.parts.extend_from_slice(parts);
        self.vertices.extend(vertices.iter().map(|c| [c.x - ox, c.y - oy]));
    }

    fn lines(&self) -> Geom<'_> {
        Geom::Lines {
            parts: &self.parts,
            vertices: &self.vertices,
        }
    }

    fn polygons(&self) -> Geom<'_> {
        Geom::Polygons {
            polygons: &self.polys,
            rings: &self.parts,
            vertices: &self.vertices,
        }
    }
}

/// `range` within the grid `0..side` and the allowed tiles, as tile indexes.
fn clip(range: Range<i32>, grid: Range<i32>, allowed: &Range<u32>) -> Range<u32> {
    let lo = u32::try_from(range.start.max(grid.start))
        .unwrap_or(0)
        .max(allowed.start);
    let hi = u32::try_from(range.end.min(grid.end)).unwrap_or(0).min(allowed.end);
    lo..hi.max(lo)
}

/// The tile a quantized feature lies in when it keeps clear of every neighbor's buffer, as most
/// features do at most zooms: no slicer is needed to know it reaches that tile alone, whole.
fn sole_tile(vertices: &[Coord<i32>], grid: LayerGrid) -> TileGenResult<Option<(i32, i32)>> {
    let (extent, buffer) = (to_i32(grid.extent)?, i64::from(grid.buffer));
    let Some(first) = vertices.first() else {
        return Ok(None);
    };
    let tile = (first.x.div_euclid(extent), first.y.div_euclid(extent));
    // Strictly inside, as a vertex on a buffer's edge belongs to the neighbor too.
    let inside = |v: i32, t: i32| {
        let local = i64::from(v) - i64::from(t) * i64::from(extent);
        local > buffer && local < i64::from(extent) - buffer
    };
    let sole = vertices.iter().all(|c| inside(c.x, tile.0) && inside(c.y, tile.1));
    Ok(sole.then_some(tile))
}

/// The first and last tile along one axis whose buffered span, ends included, intersects `lo..=hi` in the zoom
/// grid. The span ends are whole units, so `lo` rounds up and `hi` down to whole units first, exactly.
fn tiles_meeting(lo: f64, hi: f64, grid: LayerGrid) -> Result<(i32, i32), GeometryError> {
    let (extent, buffer) = (f64::from(grid.extent), f64::from(grid.buffer));
    let first = ((lo.ceil() - buffer - 1.0) / extent).floor();
    let last = ((hi.floor() + buffer) / extent).floor();
    Ok((whole(first)?, whole(last)?))
}

/// The zoom-grid corner of tile `(tx, ty)` that its tile-local frame starts from.
fn tile_origin((tx, ty): (i32, i32), grid: LayerGrid) -> Result<(i32, i32), GeometryError> {
    let extent = to_i32(grid.extent)?;
    let origin = |t: i32| t.checked_mul(extent).ok_or(GeometryError::CoordOverflow);
    Ok((origin(tx)?, origin(ty)?))
}

/// Pushes each tile within `window` whose buffered box intersects the path through `coords` in the zoom grid,
/// or its one vertex.
fn push_path_tiles(
    mut coords: impl Iterator<Item = Coord<f64>>,
    grid: LayerGrid,
    window: (map_tile_toolkit::TileId, map_tile_toolkit::TileId),
    tiles: &mut Vec<map_tile_toolkit::TileId>,
) -> Result<(), GeometryError> {
    let Some(mut a) = coords.next() else {
        return Ok(());
    };
    let mut b = coords.next().unwrap_or(a);
    loop {
        push_segment_tiles(a, b, grid, window, tiles)?;
        let Some(next) = coords.next() else {
            return Ok(());
        };
        (a, b) = (b, next);
    }
}

/// Pushes each tile within `min..=max` whose buffered box intersects the segment from `a` to `b` in the zoom
/// grid: per column, the rows that the part of the segment between the column's buffered sides spans.
fn push_segment_tiles(
    a: Coord<f64>,
    b: Coord<f64>,
    grid: LayerGrid,
    (min, max): (map_tile_toolkit::TileId, map_tile_toolkit::TileId),
    tiles: &mut Vec<map_tile_toolkit::TileId>,
) -> Result<(), GeometryError> {
    let (extent, buffer) = (f64::from(grid.extent), f64::from(grid.buffer));
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (first, last) = tiles_meeting(x0, x1, grid)?;
    for column in first.max(min.x)..=last.min(max.x) {
        let left = f64::from(column) * extent - buffer;
        let right = left + extent + 2.0 * buffer;
        let ends = [a, b]
            .into_iter()
            .filter(|p| (left..=right).contains(&p.x))
            .map(|p| p.y);
        let crossings = [left, right]
            .into_iter()
            .filter(|&x| x0 < x && x < x1)
            .map(|x| a.y + (x - a.x) / (b.x - a.x) * (b.y - a.y));
        let (y0, y1) = ends
            .chain(crossings)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
        let (top, bottom) = tiles_meeting(y0, y1, grid)?;
        tiles.extend((top.max(min.y)..=bottom.min(max.y)).map(|row| map_tile_toolkit::TileId::new(column, row)));
    }
    Ok(())
}

/// `v`, a whole number, as `i32`.
#[expect(clippy::cast_possible_truncation, reason = "range-checked before the cast")]
fn whole(v: f64) -> Result<i32, GeometryError> {
    if (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v) {
        Ok(v as i32)
    } else {
        Err(GeometryError::CoordOverflow)
    }
}

fn len32(n: usize) -> TileGenResult<u32> {
    u32::try_from(n).map_err(|_overflow| TileGenError::RecordTooLarge(n))
}

fn vertex_count(n: usize) -> Result<u32, GeometryError> {
    u32::try_from(n).map_err(|_overflow| GeometryError::TooManyVertices(n))
}

/// Tiles per world side at `zoom`.
fn scale(zoom: u8) -> f64 {
    f64::from(1u32 << zoom)
}

fn to_i32(v: u32) -> Result<i32, GeometryError> {
    i32::try_from(v).map_err(|_overflow| GeometryError::CoordOverflow)
}

fn invalid_buffer(grid: LayerGrid) -> RenderLayerError {
    RenderLayerError::InvalidBuffer {
        buffer: grid.buffer,
        extent: grid.extent,
    }
}

/// Quantizes and appends `line` without consecutive duplicates or vertices rounded onto a straight run;
/// returns how many vertices it kept.
fn push_quantized(
    vertices: &mut Vec<Coord<i32>>,
    line: impl Iterator<Item = Coord<f64>>,
    shift: f64,
    world: f64,
) -> TileGenResult<usize> {
    let start = vertices.len();
    for c in line {
        let [x, y] = quantize(c, shift, world)?;
        push_vertex(vertices, start, Coord { x, y });
    }
    Ok(vertices.len() - start)
}

/// Appends `vertex` to the run from `start`, skipping a repeat and replacing a last vertex that lies between.
fn push_vertex(vertices: &mut Vec<Coord<i32>>, start: usize, vertex: Coord<i32>) {
    match vertices[start..] {
        [.., last] if last == vertex => {}
        [.., prev, last] if between(prev, last, vertex) => *vertices.last_mut().expect("two vertices") = vertex,
        _ => vertices.push(vertex),
    }
}

/// Drops the first vertex of the open ring from `start` when it lies between its neighbours across the seam.
fn trim_ring_seam(vertices: &mut Vec<Coord<i32>>, start: usize) {
    if let [first, second, .., last] = vertices[start..]
        && between(last, first, second)
    {
        vertices.swap_remove(start);
    }
}

/// Whether `b` lies on the segment from `a` to `c`, strictly between them.
fn between(a: Coord<i32>, b: Coord<i32>, c: Coord<i32>) -> bool {
    let step = |p: Coord<i32>, q: Coord<i32>| (i64::from(q.x) - i64::from(p.x), i64::from(q.y) - i64::from(p.y));
    let (abx, aby) = step(a, b);
    let (bcx, bcy) = step(b, c);
    // A zero cross product is zero modulo 2^64 too, so the wrapping one rejects nearly every vertex cheaply.
    abx.wrapping_mul(bcy) == aby.wrapping_mul(bcx)
        && i128::from(abx) * i128::from(bcy) == i128::from(aby) * i128::from(bcx)
        && i128::from(abx) * i128::from(bcx) + i128::from(aby) * i128::from(bcy) > 0
}

/// Scales to the zoom grid, with `shift` moving features lying wholly outside the world back into it.
fn to_grid(c: Coord<f64>, shift: f64, world: f64) -> Coord<f64> {
    Coord {
        x: (c.x + shift) * world,
        y: c.y * world,
    }
}

/// `[min_x, min_y, max_x, max_y]` of `ring`.
fn ring_bbox(ring: &[Coord<i32>]) -> [i32; 4] {
    ring.iter()
        .fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |[x0, y0, x1, y1], c| {
            [x0.min(c.x), y0.min(c.y), x1.max(c.x), y1.max(c.y)]
        })
}

/// Twice the signed area of `ring`, measured about its first vertex like [`signed_area_2x`].
fn signed_area_2x_f64(mut ring: impl Iterator<Item = Coord<f64>>) -> f64 {
    let Some(first) = ring.next() else {
        return 0.0;
    };
    let mut prev = Coord { x: 0.0, y: 0.0 };
    let mut area = 0.0;
    for c in ring {
        let q = c - first;
        area += prev.x * q.y - prev.y * q.x;
        prev = q;
    }
    area
}

/// Where wagyu starts `ring`, read backwards when `reversed`: on the rightmost flat top, else at the rightmost top vertex.
fn wagyu_start(ring: &[Coord<i32>], reversed: bool) -> usize {
    let n = ring.len();
    let Some(top) = ring.iter().map(|c| c.y).min() else {
        return 0;
    };
    let at_top = |i: usize| ring[i % n].y == top;
    let mut flat: Option<(usize, usize)> = None;
    let mut peak: Option<usize> = None;
    let right = |(first, last): (usize, usize)| ring[first].x.max(ring[last].x);
    for first in (0..n).filter(|&i| at_top(i) && !at_top(i + n - 1)) {
        let mut last = first;
        while at_top(last + 1) && (last + 1) % n != first {
            last += 1;
        }
        let run = (first, last % n);
        if run.0 == run.1 {
            if peak.is_none_or(|p| ring[first].x > ring[p].x) {
                peak = Some(first);
            }
        } else if flat.is_none_or(|f| right(run) > right(f)) {
            flat = Some(run);
        }
    }
    match (flat, peak) {
        // A flat top read left to right starts at its end, read right to left at the vertex after its end.
        (Some((first, last)), _) => {
            let (from, to, step) = if reversed {
                (last, first, n - 1)
            } else {
                (first, last, 1)
            };
            if ring[from].x < ring[to].x { to } else { (to + step) % n }
        }
        (None, Some(peak)) => peak,
        (None, None) => 0,
    }
}

/// Rounds to the zoom grid, as [`to_grid`] scales it, halves to even as `ST_AsMVTGeom` does.
#[expect(clippy::cast_possible_truncation, reason = "range-checked before the cast")]
fn quantize(c: Coord<f64>, shift: f64, world: f64) -> Result<Vertex, GeometryError> {
    let c = to_grid(c, shift, world);
    let (x, y) = (c.x.round_ties_even(), c.y.round_ties_even());
    let range = f64::from(i32::MIN)..=f64::from(i32::MAX);
    if range.contains(&x) && range.contains(&y) {
        Ok([x as i32, y as i32])
    } else {
        Err(GeometryError::CoordOverflow)
    }
}

/// Whole world widths that bring a feature lying entirely outside `[0, 1)` back into it, e.g. data drawn
/// at longitudes 181..190 to avoid splitting Fiji. A feature straddling the edge stays and is wrapped
/// per tile instead.
fn world_shift(bbox: Rect<f64>) -> f64 {
    let (lo, hi) = (bbox.min().x, bbox.max().x);
    if lo >= 1.0 || hi < 0.0 { -lo.floor() } else { 0.0 }
}

fn union(a: Rect<f64>, b: Rect<f64>) -> Rect<f64> {
    Rect::new(
        Coord {
            x: a.min().x.min(b.min().x),
            y: a.min().y.min(b.min().y),
        },
        Coord {
            x: a.max().x.max(b.max().x),
            y: a.max().y.max(b.max().y),
        },
    )
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::num::NonZeroU32;

    use geo::SimplifyIdx as _;
    use geo_types::coord;
    use map_tile_toolkit::signed_area_2x;

    use super::*;
    use crate::Progress;
    use crate::project::from_lonlat;
    use crate::sort::record::{GeomBuf, GeomKind, Record};
    use crate::sort::{SortConfig, Sorter};

    const GRID: LayerGrid = LayerGrid { extent: 256, buffer: 8 };

    fn render(layer: &RenderLayer, geom: FeatureGeom<'_>) -> Vec<(String, GeomKind, GeomBuf)> {
        render_feature(
            layer,
            &Feature {
                id: Some(1),
                geom,
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: layer.zooms.clone(),
                simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                min_size: PixelThreshold::DEFAULT_MIN_SIZE,
                thinning_grid: &[],
            },
        )
    }

    fn render_feature(layer: &RenderLayer, feature: &Feature<'_>) -> Vec<(String, GeomKind, GeomBuf)> {
        let mut out: Vec<_> = render_in(TileOrder::Tms, layer, feature)
            .into_iter()
            .map(|(id, kind, geom)| {
                (
                    format!("{:#}", TileOrder::Tms.tile_coord(TileId::new(id).unwrap()).unwrap()),
                    kind,
                    geom,
                )
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Renders and returns `(tile id, kind, decoded geometry)` per record.
    fn render_in(order: TileOrder, layer: &RenderLayer, feature: &Feature<'_>) -> Vec<(u64, GeomKind, GeomBuf)> {
        render_with(Renderer::default(), order, layer, feature)
    }

    /// Renders with `renderer` and returns `(tile id, kind, decoded geometry)` per record.
    fn render_with(
        mut renderer: Renderer,
        order: TileOrder,
        layer: &RenderLayer,
        feature: &Feature<'_>,
    ) -> Vec<(u64, GeomKind, GeomBuf)> {
        let dir = tempfile::tempdir().unwrap();
        let sorter = Sorter::new(SortConfig {
            temp_dirs: vec![dir.path().to_path_buf()],
            buffer_bytes: 1 << 20,
            max_fan_in: 8,
        })
        .unwrap();
        let mut buffer = sorter.buffer();
        renderer
            .render(order, layer, Seq::default(), feature, &mut buffer)
            .unwrap();
        buffer.finish().unwrap();
        let mut merger = sorter.merge(&Progress::default()).unwrap();
        let mut out = Vec::new();
        while let Some((key, bytes)) = merger.peek() {
            let record = Record::decode(bytes).unwrap();
            let mut geom = GeomBuf::default();
            record.append_geometry(&mut geom).unwrap();
            out.push((key.tile_id().value(), record.kind, geom));
            merger.advance().unwrap();
        }
        out
    }

    /// Every tile a polygon reaches: edge pieces, plus the tiles of each fill range.
    fn polygon_tiles(order: TileOrder, layer: &RenderLayer, polygons: &[Polygon<f64>]) -> (Vec<(u8, u32, u32)>, usize) {
        let feature = Feature {
            id: Some(1),
            geom: FeatureGeom::Polygons(polygons),
            props: &EncodedProps::default(),
            bands: &[],
            sort: None,
            zooms: layer.zooms.clone(),
            simplify: PixelThreshold::DEFAULT_SIMPLIFY,
            min_size: PixelThreshold::DEFAULT_MIN_SIZE,
            thinning_grid: &[],
        };
        let records = render_in(order, layer, &feature);
        let mut tiles = Vec::new();
        for (id, kind, _) in &records {
            let ids = match kind {
                GeomKind::FillRange { end } => *id..*end,
                GeomKind::Polygon => *id..*id + 1,
                other @ (GeomKind::Point | GeomKind::GriddedPoint { .. } | GeomKind::Line | GeomKind::Fill) => {
                    panic!("unexpected {other:?}")
                }
            };
            for id in ids {
                let c = order.tile_coord(TileId::new(id).unwrap()).unwrap();
                tiles.push((c.z(), c.x(), c.y()));
            }
        }
        tiles.sort_unstable();
        (tiles, records.len())
    }

    #[test]
    fn gridded_points_carry_the_group_planetiler_gives_them() {
        let cases = [
            (0, 64.0, 0.5, 0.5, 8_589_934_594),
            (14, 64.0, 0.123_456_789, 0.987_654_321, 34_746_285_489_366),
            (14, 64.0, 0.999_999_999, 0.000_000_001, 281_470_681_743_360),
            (3, 256.0, -0.25, 0.75, 25_769_803_782),
            (5, 32.0, 1.25, 0.3, 274_877_907_020),
            (10, 1.0, 0.500_000_1, 0.499_999_9, 562_949_953_552_383),
            (20, 128.0, 0.3, 0.6, 2_702_157_200_700_211),
        ];
        for (zoom, size, x, y, expected) in cases {
            let layer = RenderLayer::new(0, zoom..=zoom, GRID).unwrap();
            let grid = [ThinningGrid {
                zooms: zoom..=zoom,
                size,
                limit: NonZeroU32::new(3).unwrap(),
            }];
            let tiles = render_feature(
                &layer,
                &Feature {
                    id: Some(1),
                    geom: FeatureGeom::Points(&[coord! { x: x, y: y }]),
                    props: &EncodedProps::default(),
                    bands: &[],
                    sort: None,
                    zooms: layer.zooms.clone(),
                    simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                    min_size: PixelThreshold::DEFAULT_MIN_SIZE,
                    thinning_grid: &grid,
                },
            );
            assert!(!tiles.is_empty(), "z{zoom} ({x}, {y}) is rendered");
            for (tile, kind, geom) in tiles {
                assert_eq!(kind, GeomKind::GriddedPoint { limit: 3 }, "z{zoom} {tile}");
                assert_eq!(geom.groups, [expected], "z{zoom} {tile}");
            }
        }
    }

    #[test]
    fn points_are_not_gridded_outside_the_grid_zooms_or_in_squares_below_one_tile_unit() {
        let grid = [
            ThinningGrid {
                zooms: 7..=7,
                size: 0.05,
                limit: NonZeroU32::new(1).unwrap(),
            },
            ThinningGrid {
                zooms: 8..=8,
                size: 64.0,
                limit: NonZeroU32::new(1).unwrap(),
            },
        ];
        let tiles = render_feature(
            &RenderLayer::new(0, 6..=8, GRID).unwrap(),
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Points(&[coord! { x: 0.3, y: 0.3 }]),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 6..=8,
                simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                min_size: PixelThreshold::DEFAULT_MIN_SIZE,
                thinning_grid: &grid,
            },
        );
        let kinds: Vec<_> = tiles.iter().map(|(tile, kind, _)| (tile.as_str(), *kind)).collect();
        assert_eq!(
            kinds,
            [
                ("6/19/19", GeomKind::Point),
                ("7/38/38", GeomKind::Point),
                ("8/76/76", GeomKind::GriddedPoint { limit: 1 }),
            ]
        );
    }

    #[test]
    fn point_near_an_edge_reaches_the_neighbor_buffer() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let tiles = render(&layer, FeatureGeom::Points(&[coord! { x: 0.5 + 1.0 / 512.0, y: 0.5 }]));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["1/0/0", "1/0/1", "1/1/0", "1/1/1"]);
        let local: Vec<_> = tiles.iter().map(|t| t.2.vertices[0]).collect();
        assert_eq!(local, [[257, 256], [257, 0], [1, 256], [1, 0]]);
    }

    #[test]
    fn point_on_the_far_buffer_edge_reaches_the_neighbor() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let tiles = render(
            &layer,
            FeatureGeom::Points(&[coord! { x: 264.0 / 512.0, y: 100.0 / 512.0 }]),
        );
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(found, [("1/0/0", vec![[264, 100]]), ("1/1/0", vec![[8, 100]])]);
    }

    #[test]
    fn clipped_lines_touching_a_buffer_edge_from_outside_are_dropped() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let lines = [
            LineString::from(vec![(264.0 / 512.0, 100.0 / 512.0), (300.0 / 512.0, 100.0 / 512.0)]),
            LineString::from(vec![(200.0 / 512.0, 100.0 / 512.0), (248.0 / 512.0, 100.0 / 512.0)]),
        ];
        let tiles = render(&layer, FeatureGeom::Lines(&lines));
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(
            found,
            [
                ("1/0/0", vec![[200, 100], [248, 100]]),
                ("1/1/0", vec![[8, 100], [44, 100]])
            ]
        );
    }

    #[test]
    fn unclipped_lines_touching_a_buffer_edge_from_outside_reach_the_tile() {
        let layer = RenderLayer::new(0, 1..=1, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let lines = [
            LineString::from(vec![(264.0 / 512.0, 100.0 / 512.0), (300.0 / 512.0, 100.0 / 512.0)]),
            LineString::from(vec![(200.0 / 512.0, 100.0 / 512.0), (248.0 / 512.0, 100.0 / 512.0)]),
        ];
        let tiles = render(&layer, FeatureGeom::Lines(&lines));
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(
            found,
            [
                ("1/0/0", vec![[264, 100], [300, 100], [200, 100], [248, 100]]),
                ("1/1/0", vec![[8, 100], [44, 100], [-56, 100], [-8, 100]])
            ]
        );
    }

    #[test]
    fn clipped_line_along_a_buffer_edge_is_kept() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let line = LineString::from(vec![(264.0 / 512.0, 50.0 / 512.0), (264.0 / 512.0, 150.0 / 512.0)]);
        let tiles = render(&layer, FeatureGeom::Lines(std::slice::from_ref(&line)));
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(
            found,
            [
                ("1/0/0", vec![[264, 50], [264, 150]]),
                ("1/1/0", vec![[8, 50], [8, 150]])
            ]
        );
    }

    #[test]
    fn clipped_polygon_touching_a_buffer_edge_from_outside_is_dropped() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let square = Polygon::new(
            LineString::from(vec![
                (264.0 / 512.0, 50.0 / 512.0),
                (300.0 / 512.0, 50.0 / 512.0),
                (300.0 / 512.0, 150.0 / 512.0),
                (264.0 / 512.0, 150.0 / 512.0),
            ]),
            vec![],
        );
        let tiles = render(&layer, FeatureGeom::Polygons(std::slice::from_ref(&square)));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["1/1/0"]);
    }

    #[test]
    fn clipped_polygon_lying_on_a_tiles_buffer_box_is_kept_there() {
        let layer = RenderLayer::new(0, 2..=2, GRID).unwrap();
        let square = Polygon::new(
            LineString::from(vec![
                (248.0 / 1024.0, 248.0 / 1024.0),
                (520.0 / 1024.0, 248.0 / 1024.0),
                (520.0 / 1024.0, 520.0 / 1024.0),
                (248.0 / 1024.0, 520.0 / 1024.0),
            ]),
            vec![],
        );
        let tiles = render(&layer, FeatureGeom::Polygons(std::slice::from_ref(&square)));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "2/0/0", "2/0/1", "2/0/2", "2/1/0", "2/1/1", "2/1/2", "2/2/0", "2/2/1", "2/2/2"
            ]
        );
    }

    #[test]
    fn point_just_outside_a_buffer_edge_does_not_reach_it_though_it_rounds_onto_it() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let tiles = render(
            &layer,
            FeatureGeom::Points(&[coord! { x: 247.7 / 512.0, y: 100.0 / 512.0 }]),
        );
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(found, [("1/0/0", vec![[248, 100]])]);
    }

    #[test]
    fn unclipped_line_just_outside_a_buffer_edge_does_not_reach_it_though_it_rounds_onto_it() {
        let layer = RenderLayer::new(0, 1..=1, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let line = LineString::from(vec![(200.0 / 512.0, 100.0 / 512.0), (247.7 / 512.0, 100.0 / 512.0)]);
        let tiles = render(&layer, FeatureGeom::Lines(std::slice::from_ref(&line)));
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(found, [("1/0/0", vec![[200, 100], [248, 100]])]);
    }

    #[test]
    fn unclipped_line_reaches_a_tile_only_a_simplified_away_vertex_meets() {
        let layer = RenderLayer::new(0, 1..=1, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let line = LineString::from(vec![
            (240.0 / 512.0, 50.0 / 512.0),
            (248.0 / 512.0, 100.0 / 512.0),
            (240.0 / 512.0, 150.0 / 512.0),
        ]);
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(std::slice::from_ref(&line)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 1..=1,
                simplify: PixelThreshold {
                    below_max_zoom: 10.0,
                    at_max_zoom: 10.0,
                },
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        let found: Vec<_> = tiles.iter().map(|t| (t.0.as_str(), t.2.vertices.clone())).collect();
        assert_eq!(
            found,
            [
                ("1/0/0", vec![[240, 50], [240, 150]]),
                ("1/1/0", vec![[-16, 50], [-16, 150]])
            ]
        );
    }

    #[test]
    fn unclipped_polygon_just_outside_a_buffer_edge_does_not_reach_it_though_it_rounds_onto_it() {
        let layer = RenderLayer::new(0, 1..=1, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let square = Polygon::new(
            LineString::from(vec![
                (200.0 / 512.0, 50.0 / 512.0),
                (247.7 / 512.0, 50.0 / 512.0),
                (247.7 / 512.0, 150.0 / 512.0),
                (200.0 / 512.0, 150.0 / 512.0),
            ]),
            vec![],
        );
        let tiles = render(&layer, FeatureGeom::Polygons(std::slice::from_ref(&square)));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["1/0/0"]);
    }

    #[test]
    fn unclipped_polygon_covering_a_tile_reaches_it_though_its_edges_round_onto_the_box() {
        let layer = RenderLayer::new(0, 2..=2, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let square = Polygon::new(
            LineString::from(vec![
                (100.0 / 1024.0, 100.0 / 1024.0),
                (520.3 / 1024.0, 100.0 / 1024.0),
                (520.3 / 1024.0, 520.3 / 1024.0),
                (100.0 / 1024.0, 520.3 / 1024.0),
            ]),
            vec![],
        );
        let tiles = render(&layer, FeatureGeom::Polygons(std::slice::from_ref(&square)));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "2/0/0", "2/0/1", "2/0/2", "2/1/0", "2/1/1", "2/1/2", "2/2/0", "2/2/1", "2/2/2"
            ]
        );
    }

    #[test]
    fn unclipped_polygon_reaches_a_tile_only_a_simplified_away_bulge_covers() {
        let layer = RenderLayer::new(0, 4..=4, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let bulging = Polygon::new(
            LineString::from(vec![
                (100.0 / 4096.0, 1000.0 / 4096.0),
                (100.0 / 4096.0, 100.0 / 4096.0),
                (3500.0 / 4096.0, 100.0 / 4096.0),
                (3500.0 / 4096.0, 1000.0 / 4096.0),
                (1800.0 / 4096.0, 1400.0 / 4096.0),
            ]),
            vec![],
        );
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(std::slice::from_ref(&bulging)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 4..=4,
                simplify: PixelThreshold {
                    below_max_zoom: 450.0,
                    at_max_zoom: 450.0,
                },
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles[0].2.vertices.len(), 4);
        let column_6: Vec<_> = tiles
            .iter()
            .map(|t| t.0.as_str())
            .filter(|name| name.starts_with("4/6/"))
            .collect();
        assert_eq!(column_6, ["4/6/0", "4/6/1", "4/6/2", "4/6/3", "4/6/4", "4/6/5"]);
    }

    #[test]
    fn points_rounding_onto_one_are_kept_once() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let points = [
            coord! { x: 0.5, y: 0.5 },
            coord! { x: 0.25, y: 0.5 },
            coord! { x: 0.5 + 0.1 / 256.0, y: 0.5 },
            coord! { x: 0.25, y: 0.5 },
        ];
        let tiles = render(&layer, FeatureGeom::Points(&points));
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[128, 128], [64, 128]]);
    }

    #[test]
    fn unclipped_points_rounding_onto_one_are_kept_once() {
        let layer = RenderLayer::new(0, 0..=0, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let points = [coord! { x: 0.5, y: 0.5 }, coord! { x: 0.5 + 0.1 / 256.0, y: 0.5 }];
        let tiles = render(&layer, FeatureGeom::Points(&points));
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[128, 128]]);
    }

    #[test]
    fn points_halfway_between_units_round_to_the_even_unit() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let points = [0.5, 1.5, 2.5, 3.5].map(|u| coord! { x: (128.0 + u) / 256.0, y: (128.0 - u) / 256.0 });
        let tiles = render(&layer, FeatureGeom::Points(&points));
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[128, 128], [130, 126], [132, 124]]);
    }

    #[test]
    fn line_vertices_halfway_between_units_round_to_the_even_unit() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let line = LineString::from(vec![
            coord! { x: 100.5 / 256.0, y: 100.5 / 256.0 },
            coord! { x: 140.5 / 256.0, y: 121.5 / 256.0 },
        ]);
        let tiles = render(&layer, FeatureGeom::Lines(std::slice::from_ref(&line)));
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[100, 100], [140, 122]]);
    }

    #[test]
    fn line_is_sliced_per_zoom_and_stops_when_too_small() {
        let layer = RenderLayer::new(0, 0..=3, GRID).unwrap();
        let line: LineString = [coord! { x: -0.5, y: 10.0 }, coord! { x: 0.5, y: 10.0 }]
            .into_iter()
            .map(from_lonlat)
            .collect();
        let tiles = render(&layer, FeatureGeom::Lines(std::slice::from_ref(&line)));
        let zooms: Vec<_> = tiles.iter().map(|t| t.0.split('/').next().unwrap()).collect();
        assert_eq!(zooms, ["1", "1", "2", "2", "3", "3"]);
        assert!(tiles.iter().all(|t| t.1 == GeomKind::Line));
    }

    #[test]
    fn simplification_drops_vertices_at_low_zoom() {
        let layer = RenderLayer::new(0, 0..=8, GRID).unwrap();
        let zigzag: Vec<_> = (0..=100)
            .map(|i| coord! { x: f64::from(i) * 0.01, y: f64::from(i % 2) * 0.01 })
            .map(from_lonlat)
            .collect();
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(&[LineString::from(zigzag)]),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=8,
                simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        let z0 = tiles.iter().find(|t| t.0.starts_with("0/")).unwrap();
        assert_eq!(z0.2.vertices.len(), 2, "the zigzag is far below a pixel at z0");
        let z8: usize = tiles
            .iter()
            .filter(|t| t.0.starts_with("8/"))
            .map(|t| t.2.vertices.len())
            .sum();
        assert!(z8 > 50, "at z8 the zigzag is visible: {z8}");
    }

    #[test]
    fn every_zoom_simplifies_as_douglas_peucker_on_the_full_geometry() {
        let layer = RenderLayer::new(
            0,
            0..=14,
            LayerGrid {
                extent: 4096,
                buffer: 64,
            },
        )
        .unwrap();
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            #[expect(clippy::cast_precision_loss, reason = "53 random bits")]
            let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
            unit * 2.0 - 1.0
        };
        let mut lines: Vec<LineString> = Vec::new();
        for step in [1e-2, 1e-3, 1e-4, 1e-5].repeat(5) {
            let mut at = coord! { x: 13.4 + next() * 0.1, y: 52.5 + next() * 0.1 };
            lines.push(
                std::iter::repeat_with(|| {
                    at = coord! { x: at.x + next() * step, y: at.y + next() * step };
                    from_lonlat(at)
                })
                .take(400)
                .collect(),
            );
        }
        for radius in [1e-1, 1e-2, 1e-3, 1e-4] {
            let center = coord! { x: 13.4 + next() * 0.1, y: 52.5 + next() * 0.1 };
            let mut ring: LineString = (0..300)
                .map(|i| {
                    let angle = TAU * f64::from(i) / 300.0;
                    let r = radius * (1.0 + 0.2 * next());
                    from_lonlat(coord! { x: center.x + r * angle.cos(), y: center.y + r * angle.sin() })
                })
                .collect();
            ring.close();
            lines.push(ring);
        }
        let props = EncodedProps::default();

        for simplify in [
            PixelThreshold::DEFAULT_SIMPLIFY,
            PixelThreshold {
                below_max_zoom: 0.5,
                at_max_zoom: 4.0,
            },
        ] {
            let all_zooms = Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(&lines),
                props: &props,
                bands: &[],
                sort: None,
                zooms: 0..=14,
                simplify,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            };
            let mut per_zoom = Vec::new();
            for zoom in 0..=14 {
                let pixels = if zoom == 14 {
                    simplify.at_max_zoom
                } else {
                    simplify.below_max_zoom
                };
                let epsilon = pixels / (256.0 * f64::from(1u32 << zoom));
                let simplified: Vec<LineString> = lines
                    .iter()
                    .map(|line| line.simplify_idx(epsilon).into_iter().map(|i| line.0[i]).collect())
                    .collect();
                per_zoom.extend(render_feature(
                    &layer,
                    &Feature {
                        geom: FeatureGeom::Lines(&simplified),
                        zooms: zoom..=zoom,
                        simplify: PixelThreshold::ZERO,
                        ..all_zooms
                    },
                ));
            }
            per_zoom.sort_by(|a, b| a.0.cmp(&b.0));

            assert_eq!(render_feature(&layer, &all_zooms), per_zoom, "{simplify:?}");
        }
    }

    #[test]
    fn simplification_keeps_the_first_of_two_equally_far_vertices() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let line = LineString::from(vec![
            (100.0 / 256.0, 100.0 / 256.0),
            (110.0 / 256.0, 103.0 / 256.0),
            (120.0 / 256.0, 103.0 / 256.0),
            (130.0 / 256.0, 100.0 / 256.0),
        ]);
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(std::slice::from_ref(&line)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold {
                    below_max_zoom: 2.0,
                    at_max_zoom: 2.0,
                },
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[100, 100], [110, 103], [130, 100]]);
    }

    #[test]
    fn features_past_the_antimeridian_move_into_the_world() {
        let layer = RenderLayer::new(0, 2..=2, GRID).unwrap();
        let tiles = render(
            &layer,
            FeatureGeom::Points(&[coord! { x: 200.0, y: 10.0 }].map(from_lonlat)),
        );
        assert_eq!(tiles.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["2/0/1"]);
    }

    #[test]
    fn wrapped_buffer_piece_lands_on_the_other_side() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let tiles = render(&layer, FeatureGeom::Points(&[coord! { x: 1.0 / 1024.0, y: 0.25 }]));
        assert_eq!(
            tiles.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
            ["1/0/0", "1/1/0"]
        );
        let wrapped = tiles.iter().find(|t| t.0 == "1/1/0").unwrap();
        assert_eq!(wrapped.2.vertices, [[256, 128]]);
    }

    fn square(lo: f64, hi: f64) -> LineString<f64> {
        LineString::from(vec![(lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, lo)])
    }

    #[test]
    fn polygon_covers_its_tiles_with_fill_ranges() {
        for order in [TileOrder::Tms, TileOrder::Hilbert] {
            let layer = RenderLayer::new(0, 5..=5, GRID).unwrap();
            let polygon = Polygon::new(square(0.1, 0.9), vec![]);
            let (tiles, records) = polygon_tiles(order, &layer, std::slice::from_ref(&polygon));
            // A tile is reached if its buffered box overlaps the square.
            let margin = f64::from(GRID.buffer) / f64::from(GRID.extent);
            let reached = |t: u32| (f64::from(t) - margin) / 32.0 < 0.9 && (f64::from(t + 1) + margin) / 32.0 > 0.1;
            let expected: Vec<_> = (0..32)
                .flat_map(|x| (0..32).map(move |y| (5, x, y)))
                .filter(|&(_, x, y)| reached(x) && reached(y))
                .collect();
            assert_eq!(tiles, expected, "{order:?}");
            assert!(
                records < tiles.len() / 4,
                "{order:?}: {records} records for {} tiles",
                tiles.len()
            );
        }
    }

    /// Per record, its tile and its geometry moved back to the zoom's global grid.
    fn global_pieces(layer: &RenderLayer, geom: FeatureGeom<'_>) -> Vec<((u32, u32), GeomKind, Vec<Vertex>)> {
        let extent = i32::try_from(layer.grid.extent).unwrap();
        render_in(
            TileOrder::Tms,
            layer,
            &Feature {
                id: Some(1),
                geom,
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: layer.zooms.clone(),
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        )
        .into_iter()
        .map(|(id, kind, geom)| {
            let c = TileOrder::Tms.tile_coord(TileId::new(id).unwrap()).unwrap();
            let (ox, oy) = (
                i32::try_from(c.x()).unwrap() * extent,
                i32::try_from(c.y()).unwrap() * extent,
            );
            let global = geom.vertices.iter().map(|&[x, y]| [x + ox, y + oy]);
            ((c.x(), c.y()), kind, global.collect())
        })
        .collect()
    }

    #[test]
    fn unclipped_features_are_whole_in_the_tiles_clipped_ones_reach() {
        let clipped = RenderLayer::new(0, 3..=3, GRID).unwrap();
        let unclipped = clipped.clone().with_clip_mode(ClipMode::Unclipped);
        let line = LineString::from(vec![(0.1, 0.12), (0.5, 0.6), (0.9, 0.52)]);
        let polygon = Polygon::new(square(0.1, 0.9), vec![square(0.3, 0.4)]);
        let polygons = std::slice::from_ref(&polygon);
        let lines = FeatureGeom::Lines(std::slice::from_ref(&line));
        for geom in [lines, FeatureGeom::Polygons(polygons)] {
            let pieces = global_pieces(&unclipped, geom);
            let clipped_pieces = global_pieces(&clipped, geom);
            assert!(pieces.len() > 4, "{} pieces", pieces.len());
            assert!(pieces.iter().all(|p| p.2 == pieces[0].2), "always whole");
            assert!(clipped_pieces.iter().any(|p| p.2 != clipped_pieces[0].2));
        }
        let tiles = |layer| {
            let mut tiles: Vec<_> = global_pieces(layer, lines).iter().map(|p| p.0).collect();
            let len = tiles.len();
            tiles.dedup();
            (tiles, len)
        };
        let (line_tiles, records) = tiles(&unclipped);
        assert_eq!(records, line_tiles.len(), "one piece per tile");
        assert_eq!(line_tiles, tiles(&clipped).0);

        let (tiles, records) = polygon_tiles(TileOrder::Tms, &unclipped, polygons);
        assert_eq!(
            tiles,
            polygon_tiles(TileOrder::Tms, &clipped, polygons).0,
            "covered tiles get the whole polygon"
        );
        assert_eq!(records, tiles.len(), "no fill ranges");
    }

    #[test]
    fn unclipped_features_are_whole_in_every_tile_any_part_reaches() {
        let layer = RenderLayer::new(0, 3..=3, GRID)
            .unwrap()
            .with_clip_mode(ClipMode::Unclipped);
        let polygons = [
            Polygon::new(square(0.1, 0.3), vec![]),
            Polygon::new(square(0.27, 0.3), vec![]),
        ];
        let lines = [
            LineString::from(vec![(0.1, 0.28), (0.3, 0.28)]),
            LineString::from(vec![(0.27, 0.27), (0.3, 0.3)]),
        ];
        let points = [Coord { x: 0.06, y: 0.3 }, Coord { x: 0.3, y: 0.3 }];
        let square_tiles: Vec<_> = (0..3).flat_map(|x| (0..3).map(move |y| (x, y))).collect();
        let row_tiles = vec![(0, 2), (1, 2), (2, 2)];
        for (geom, reached) in [
            (FeatureGeom::Polygons(&polygons), square_tiles),
            (FeatureGeom::Lines(&lines), row_tiles),
            (FeatureGeom::Points(&points), vec![(0, 2), (2, 2)]),
        ] {
            let pieces = global_pieces(&layer, geom);
            let mut tiles: Vec<_> = pieces.iter().map(|p| p.0).collect();
            tiles.sort_unstable();
            assert_eq!(tiles, reached);
            assert!(pieces.iter().all(|p| p.2 == pieces[0].2), "always whole");
        }
    }

    #[test]
    fn polygons_get_mvt_winding_and_keep_holes_empty() {
        let layer = RenderLayer::new(0, 4..=4, GRID).unwrap();
        // Clockwise exterior in unit coordinates (negative area, y down), with a large hole.
        let mut exterior = square(0.05, 0.95);
        exterior.0.reverse();
        let polygon = Polygon::new(exterior, vec![square(0.3, 0.7)]);
        let records = render_in(
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(std::slice::from_ref(&polygon)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 4..=4,
                simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                min_size: PixelThreshold::DEFAULT_MIN_SIZE,
                thinning_grid: &[],
            },
        );
        for (_, kind, geom) in records.iter().filter(|r| r.1 == GeomKind::Polygon) {
            let mut rest = geom.vertices.as_slice();
            let mut rings = geom.parts.iter();
            for &count in &geom.polygons {
                for i in 0..count {
                    let (ring, tail) = rest.split_at(*rings.next().unwrap() as usize);
                    rest = tail;
                    let coords: Vec<_> = ring.iter().map(|&[x, y]| Coord { x, y }).collect();
                    let area = signed_area_2x(&coords);
                    assert!(
                        if i == 0 { area > 0 } else { area < 0 },
                        "{kind:?} ring {i} area {area}"
                    );
                }
            }
        }
        let (tiles, _) = polygon_tiles(TileOrder::Tms, &layer, std::slice::from_ref(&polygon));
        // Tiles 6..10 lie wholly inside the hole (0.3..0.7 of 16 tiles is 4.8..11.2).
        assert!(!tiles.contains(&(4, 7, 7)) && !tiles.contains(&(4, 8, 9)));
        assert!(tiles.contains(&(4, 2, 2)), "covered by the exterior");
    }

    #[test]
    fn wagyu_ring_starts_put_a_pointed_top_first() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [(50.0, 90.0), (10.0, 50.0), (50.0, 10.0), (90.0, 50.0), (50.0, 90.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2.vertices, [[50, 10], [90, 50], [50, 90], [10, 50]]);
    }

    #[test]
    fn wagyu_ring_starts_put_the_far_end_of_a_flat_top_drawn_left_to_right_first() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [(10.0, 90.0), (10.0, 10.0), (90.0, 10.0), (90.0, 90.0), (10.0, 90.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2.vertices, [[90, 10], [90, 90], [10, 90], [10, 10]]);
    }

    #[test]
    fn wagyu_ring_starts_put_the_vertex_after_a_flat_top_drawn_right_to_left_first() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [(10.0, 90.0), (90.0, 90.0), (90.0, 10.0), (10.0, 10.0), (10.0, 90.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2.vertices, [[10, 90], [10, 10], [90, 10], [90, 90]]);
    }

    #[test]
    fn wagyu_ring_starts_keep_the_source_direction_when_a_hole_rounds_away() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [(10.0, 90.0), (90.0, 90.0), (90.0, 10.0), (10.0, 10.0), (10.0, 90.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let hole: LineString = [(50.0, 50.0), (50.0, 50.3), (50.3, 50.3), (50.3, 50.0), (50.0, 50.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let polygons = [Polygon::new(ring, vec![hole])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2.parts, [4]);
        assert_eq!(records[0].2.vertices, [[10, 90], [10, 10], [90, 10], [90, 90]]);
    }

    #[test]
    fn wagyu_ring_starts_keep_the_source_direction_when_a_spike_rounds_away() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [
            (10.0, 90.0),
            (90.0, 90.0),
            (90.0, 50.2),
            (95.0, 50.2),
            (95.0, 50.1),
            (90.0, 50.1),
            (90.0, 10.0),
            (10.0, 10.0),
            (10.0, 90.0),
        ]
        .into_iter()
        .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
        .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2.vertices, [[10, 90], [10, 10], [90, 10], [90, 90]]);
    }

    #[test]
    fn wagyu_ring_starts_apply_to_each_polygon_a_tile_gets_whole_when_the_feature_spans_tiles() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let polygons: Vec<_> = [0.0, 256.0]
            .into_iter()
            .map(|offset| {
                let ring: LineString = [(10.0, 90.0), (90.0, 90.0), (90.0, 10.0), (10.0, 10.0), (10.0, 90.0)]
                    .into_iter()
                    .map(|(x, y)| coord! { x: (x + offset) / 512.0, y: (y + offset) / 512.0 })
                    .collect();
                Polygon::new(ring, vec![])
            })
            .collect();
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 1..=1,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].2.vertices, [[10, 90], [10, 10], [90, 10], [90, 90]]);
        assert_eq!(records[1].2.vertices, [[10, 90], [10, 10], [90, 10], [90, 90]]);
    }

    #[test]
    fn wagyu_ring_starts_read_each_part_in_its_own_direction_when_parts_are_drawn_both_ways() {
        let layer = RenderLayer::new(0, 1..=1, GRID).unwrap();
        let right_to_left = [(10.0, 90.0), (90.0, 90.0), (90.0, 10.0), (10.0, 10.0), (10.0, 90.0)];
        let left_to_right = [
            (266.0, 346.0),
            (266.0, 266.0),
            (346.0, 266.0),
            (346.0, 346.0),
            (266.0, 346.0),
        ];
        let polygons: Vec<_> = [&right_to_left, &left_to_right]
            .into_iter()
            .map(|ring| {
                let ring: LineString = ring
                    .iter()
                    .map(|&(x, y)| coord! { x: x / 512.0, y: y / 512.0 })
                    .collect();
                Polygon::new(ring, vec![])
            })
            .collect();
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 1..=1,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        let mut starts: Vec<_> = records.iter().map(|record| record.2.vertices.clone()).collect();
        starts.sort();
        assert_eq!(
            starts,
            [
                vec![[10, 90], [10, 10], [90, 10], [90, 90]],
                vec![[90, 10], [90, 90], [10, 90], [10, 10]],
            ]
        );
    }

    #[test]
    fn wagyu_ring_starts_pick_the_rightmost_of_two_peaks() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [
            (10.0, 90.0),
            (30.0, 10.0),
            (50.0, 40.0),
            (70.0, 10.0),
            (90.0, 90.0),
            (10.0, 90.0),
        ]
        .into_iter()
        .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
        .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].2.vertices,
            [[70, 10], [90, 90], [10, 90], [30, 10], [50, 40]]
        );
    }

    #[test]
    fn wagyu_ring_starts_prefer_a_flat_top_to_a_peak_further_right() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [
            (10.0, 90.0),
            (10.0, 10.0),
            (30.0, 10.0),
            (50.0, 40.0),
            (70.0, 10.0),
            (90.0, 90.0),
            (10.0, 90.0),
        ]
        .into_iter()
        .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
        .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].2.vertices,
            [[30, 10], [50, 40], [70, 10], [90, 90], [10, 90], [10, 10]]
        );
    }

    #[test]
    fn wagyu_ring_starts_prefer_a_flat_top_drawn_right_to_left_to_a_peak() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [
            (10.0, 90.0),
            (90.0, 90.0),
            (70.0, 10.0),
            (50.0, 40.0),
            (30.0, 10.0),
            (10.0, 10.0),
            (10.0, 90.0),
        ]
        .into_iter()
        .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
        .collect();
        let polygons = [Polygon::new(ring, vec![])];
        let records = render_with(
            Renderer::default().with_wagyu_ring_starts(true),
            TileOrder::Tms,
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].2.vertices,
            [[10, 90], [10, 10], [30, 10], [50, 40], [70, 10], [90, 90]]
        );
    }

    #[test]
    fn multipolygon_parts_that_round_onto_one_edge_merge_into_one_polygon() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let part = |x0: f64, x1: f64| {
            let ring: LineString = [(x0, 10.0), (x1, 10.0), (x1, 90.0), (x0, 90.0), (x0, 10.0)]
                .into_iter()
                .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
                .collect();
            Polygon::new(ring, vec![])
        };
        let polygons = [part(10.0, 50.0), part(50.02, 90.0)];
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&polygons),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.polygons, [1]);
        assert_eq!(tiles[0].2.vertices, [[10, 10], [90, 10], [90, 90], [10, 90]]);
    }

    #[test]
    fn vertices_rounded_onto_a_straight_run_are_dropped() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let line: LineString = [(10.0, 10.0), (50.0, 10.4), (90.0, 10.0), (90.0, 49.6), (90.0, 90.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(std::slice::from_ref(&line)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[10, 10], [90, 10], [90, 90]]);
    }

    #[test]
    fn a_line_that_doubles_back_keeps_its_turning_point() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let line: LineString = [(10.0, 10.0), (90.0, 10.0), (50.0, 10.0)]
            .into_iter()
            .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
            .collect();
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(std::slice::from_ref(&line)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[10, 10], [90, 10], [50, 10]]);
    }

    #[test]
    fn ring_vertices_rounded_onto_a_straight_edge_are_dropped() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let ring: LineString = [
            (50.0, 10.3),
            (90.0, 10.0),
            (90.0, 50.2),
            (90.0, 90.0),
            (10.0, 90.0),
            (10.0, 10.0),
            (50.0, 10.3),
        ]
        .into_iter()
        .map(|(x, y)| coord! { x: x / 256.0, y: y / 256.0 })
        .collect();
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Polygons(&[Polygon::new(ring, vec![])]),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 0..=0,
                simplify: PixelThreshold::ZERO,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].2.vertices, [[10, 10], [90, 10], [90, 90], [10, 90]]);
    }

    #[test]
    fn bounds_drop_tiles_outside() {
        let layer = RenderLayer::new(0, 1..=1, GRID)
            .unwrap()
            .with_bounds(Bounds::new(-180.0, 10.0, -40.0, 80.0));
        let line = LineString::from(vec![coord! { x: 0.1, y: 0.1 }, coord! { x: 0.9, y: 0.1 }]);
        let tiles = render_feature(
            &layer,
            &Feature {
                id: Some(1),
                geom: FeatureGeom::Lines(std::slice::from_ref(&line)),
                props: &EncodedProps::default(),
                bands: &[],
                sort: None,
                zooms: 1..=1,
                simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                min_size: PixelThreshold::ZERO,
                thinning_grid: &[],
            },
        );
        assert_eq!(tiles.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["1/0/0"]);
    }

    #[test]
    fn unquantizable_points_are_skipped() {
        let layer = RenderLayer::new(0, 0..=1, GRID).unwrap();
        let tiles = render(&layer, FeatureGeom::Points(&[coord! { x: f64::NAN, y: 0.5 }]));
        let names: Vec<_> = tiles.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, Vec::<&str>::new());
    }

    #[test]
    fn rejects_zooms_beyond_the_grid() {
        RenderLayer::new(
            0,
            0..=18,
            LayerGrid {
                extent: 4096,
                buffer: 64,
            },
        )
        .unwrap();
        RenderLayer::new(
            0,
            0..=19,
            LayerGrid {
                extent: 4096,
                buffer: 64,
            },
        )
        .unwrap_err();
        RenderLayer::new(
            0,
            0..=5,
            LayerGrid {
                extent: 256,
                buffer: 128,
            },
        )
        .unwrap_err();
    }

    #[test]
    fn accepts_extent_64() {
        RenderLayer::new(0, 0..=0, LayerGrid { extent: 64, buffer: 0 }).unwrap();
    }

    #[test]
    fn accepts_extent_2097152() {
        RenderLayer::new(
            0,
            0..=0,
            LayerGrid {
                extent: 2_097_152,
                buffer: 0,
            },
        )
        .unwrap();
    }

    #[test]
    fn rejects_an_odd_extent() {
        let error = RenderLayer::new(
            0,
            0..=0,
            LayerGrid {
                extent: 4095,
                buffer: 0,
            },
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "extent 4095 is not a power of two from 64 to 2097152"
        );
    }

    #[test]
    fn rejects_an_even_extent_that_is_not_a_power_of_two() {
        let error = RenderLayer::new(
            0,
            0..=0,
            LayerGrid {
                extent: 4000,
                buffer: 0,
            },
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "extent 4000 is not a power of two from 64 to 2097152"
        );
    }

    #[test]
    fn rejects_extent_32() {
        let error = RenderLayer::new(0, 0..=0, LayerGrid { extent: 32, buffer: 0 }).unwrap_err();
        assert_eq!(error.to_string(), "extent 32 is not a power of two from 64 to 2097152");
    }

    #[test]
    fn rejects_extent_4194304() {
        let error = RenderLayer::new(
            0,
            0..=0,
            LayerGrid {
                extent: 4_194_304,
                buffer: 0,
            },
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "extent 4194304 is not a power of two from 64 to 2097152"
        );
    }

    #[test]
    fn unrenderable_zooms_are_counted_per_layer_with_the_feature() {
        let layer = RenderLayer::new(3, 0..=2, GRID).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sorter = Sorter::new(SortConfig {
            temp_dirs: vec![dir.path().to_path_buf()],
            buffer_bytes: 1 << 20,
            max_fan_in: 8,
        })
        .unwrap();
        let mut buffer = sorter.buffer();
        let mut renderer = Renderer::default();
        renderer
            .render(
                TileOrder::Tms,
                &layer,
                Seq::new(4, 7).unwrap(),
                &Feature {
                    id: Some(42),
                    geom: FeatureGeom::Points(&[coord! { x: 0.5, y: f64::NAN }]),
                    props: &EncodedProps::default(),
                    bands: &[],
                    sort: None,
                    zooms: 0..=2,
                    simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                    min_size: PixelThreshold::DEFAULT_MIN_SIZE,
                    thinning_grid: &[],
                },
                &mut buffer,
            )
            .unwrap();
        buffer.finish().unwrap();

        assert_eq!(renderer.slice_errors.len(), 4);
        assert!(renderer.slice_errors[..3].iter().all(|e| e.count == 0));
        let errors = &renderer.slice_errors[3];
        assert_eq!(errors.count, 3);
        let first = errors.first.as_ref().unwrap();
        assert_eq!(
            (first.seq, first.id, first.zoom),
            (Seq::new(4, 7).unwrap(), Some(42), 2)
        );
        assert!(matches!(first.error, GeometryError::CoordOverflow));
    }

    #[test]
    fn lines_beyond_the_grid_are_counted_as_unrenderable() {
        let layer = RenderLayer::new(0, 0..=0, GRID).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sorter = Sorter::new(SortConfig {
            temp_dirs: vec![dir.path().to_path_buf()],
            buffer_bytes: 1 << 20,
            max_fan_in: 8,
        })
        .unwrap();
        let mut buffer = sorter.buffer();
        let mut renderer = Renderer::default();
        renderer
            .render(
                TileOrder::Tms,
                &layer,
                Seq::new(0, 0).unwrap(),
                &Feature {
                    id: Some(42),
                    geom: FeatureGeom::Lines(&[LineString::from(vec![(0.5, 1e7), (0.6, 1e7 + 1.0)])]),
                    props: &EncodedProps::default(),
                    bands: &[],
                    sort: None,
                    zooms: 0..=0,
                    simplify: PixelThreshold::DEFAULT_SIMPLIFY,
                    min_size: PixelThreshold::ZERO,
                    thinning_grid: &[],
                },
                &mut buffer,
            )
            .unwrap();
        buffer.finish().unwrap();

        insta::assert_debug_snapshot!(renderer.slice_errors, @"
        [
            SliceErrors {
                count: 1,
                first: Some(
                    SliceError {
                        seq: Seq(
                            0,
                        ),
                        id: Some(
                            42,
                        ),
                        zoom: 0,
                        error: CoordOverflow,
                    },
                ),
            },
        ]
        ");
    }

    #[test]
    fn merged_slice_errors_keep_the_lowest_seq() {
        let error = |partition, zoom| SliceError {
            seq: Seq::new(partition, 0).unwrap(),
            id: None,
            zoom,
            error: GeometryError::CoordOverflow,
        };
        let mut total = SliceErrors {
            count: 2,
            first: Some(error(5, 10)),
        };
        total.merge(SliceErrors {
            count: 1,
            first: Some(error(2, 12)),
        });
        total.merge(SliceErrors {
            count: 4,
            first: Some(error(3, 14)),
        });
        total.merge(SliceErrors::default());

        assert_eq!(total.count, 7);
        assert_eq!(total.first.unwrap().zoom, 12);
    }

    /// Records a renderer call leaves, as `(tile id, bytes)`.
    fn records(fill: impl FnOnce(&mut Renderer, &mut SortBuffer<'_>)) -> Vec<(u64, Vec<u8>)> {
        let dir = tempfile::tempdir().unwrap();
        let sorter = Sorter::new(SortConfig {
            temp_dirs: vec![dir.path().to_path_buf()],
            buffer_bytes: 1 << 20,
            max_fan_in: 8,
        })
        .unwrap();
        let mut buffer = sorter.buffer();
        fill(&mut Renderer::default(), &mut buffer);
        buffer.finish().unwrap();
        let mut merger = sorter.merge(&Progress::default()).unwrap();
        let mut out = Vec::new();
        while let Some((key, bytes)) = merger.peek() {
            out.push((key.tile_id().value(), bytes.to_vec()));
            merger.advance().unwrap();
        }
        out
    }

    #[test]
    #[expect(clippy::cast_possible_truncation, reason = "the hull of i32 vertices")]
    fn sole_tile_features_match_the_slicer() {
        let layer = RenderLayer::new(0, 4..=4, GRID).unwrap();
        let feature = Feature {
            id: Some(7),
            geom: FeatureGeom::Points(&[]),
            props: &EncodedProps::default(),
            bands: &[],
            sort: None,
            zooms: 0..=u8::MAX,
            simplify: PixelThreshold::DEFAULT_SIMPLIFY,
            min_size: PixelThreshold::DEFAULT_MIN_SIZE,
            thinning_grid: &[],
        };
        let ctx = Ctx {
            order: TileOrder::Tms,
            layer: &layer,
            seq: Seq::default(),
            feature: &feature,
        };
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: i32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            i32::try_from(state % u64::from(n.unsigned_abs())).unwrap()
        };
        let (mut sole, mut sliced) = (0, 0);
        for case in 0..3000 {
            let (cx, cy, r) = (next(16 * 256), next(16 * 256), 1 + next(40));
            let n = usize::try_from(3 + next(6)).unwrap();
            let mut ring: Vec<_> = std::iter::repeat_with(|| Coord {
                x: cx + next(2 * r) - r,
                y: cy + next(2 * r) - r,
            })
            .take(n)
            .collect();
            ring.dedup();
            if case % 2 == 0 {
                let parts = [len32(ring.len()).unwrap()];
                if ring.len() < 2 || sole_tile(&ring, GRID).unwrap().is_none() {
                    continue;
                }
                let fast = records(|r, out| {
                    let tile = sole_tile(&ring, GRID).unwrap().unwrap();
                    r.push_whole(&ctx, 4, tile, (&[], &parts, &ring), out).unwrap();
                });
                let slow = records(|r, out| r.slice_lines(&ctx, 4, &parts, &ring, out).unwrap());
                assert_eq!(fast, slow, "line {ring:?}");
            } else {
                // A convex hull, wound as the renderer winds exteriors.
                let mut hull = geo::ConvexHull::convex_hull(&geo_types::MultiPoint::from(
                    ring.iter()
                        .map(|c| (f64::from(c.x), f64::from(c.y)))
                        .collect::<Vec<_>>(),
                ))
                .exterior()
                .0
                .iter()
                .map(|c| Coord {
                    x: c.x as i32,
                    y: c.y as i32,
                })
                .collect::<Vec<_>>();
                hull.pop();
                if hull.len() < 3 || signed_area_2x(&hull) == 0 {
                    continue;
                }
                if signed_area_2x(&hull) < 0 {
                    hull.reverse();
                }
                let (polys, parts) = ([1], [len32(hull.len()).unwrap()]);
                let Some(tile) = sole_tile(&hull, GRID).unwrap() else {
                    sliced += 1;
                    continue;
                };
                let fast = records(|r, out| {
                    r.push_whole(&ctx, 4, tile, (&polys, &parts, &hull), out).unwrap();
                });
                let slow = records(|r, out| {
                    r.slice_polygons(&ctx, 4, &polys, &parts, &hull, out).unwrap();
                });
                assert_eq!(fast, slow, "polygon {hull:?}");
            }
            sole += 1;
        }
        assert!(sole > 1000 && sliced > 50, "{sole} sole, {sliced} sliced");
    }
}
