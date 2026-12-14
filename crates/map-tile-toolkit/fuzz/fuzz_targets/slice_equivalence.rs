//! Fuzz the polyline slicer: it must **never panic**, and every `Ok` result must satisfy the
//! library's invariants across the full `i32` coordinate range and payload-carrying vertices.
//!
//! For a structured input (some measured polylines, a scaled slicer config, and an arbitrary probe
//! tile):
//!
//! 1. **No panic, ever.** `Slicer::tile_line` on an arbitrary (possibly extreme) tile, and
//!    `Slicer::line`, must return `Ok`/`Err` - never panic or overflow. The fuzz build enables
//!    overflow checks, so any unchecked arithmetic surfaces here as a crash.
//! 2. Per polyline, when `Slicer::line` returns no error, the results hold up:
//!    - **Local-frame & payload invariants:** every yielded run has at least two distinct vertices,
//!      no consecutive duplicate positions, and matches its `global()` slice shifted by `origin()`
//!      with payloads preserved verbatim.
//!    - **All-tiles round-trips through single-tile:** every tile's runs equal what
//!      `Slicer::tile_line` produces for that tile.
//!    - **All-tiles == exhaustive per-tile scan** over the reachable span (skipped when the span is
//!      too large to scan cheaply), with overflowing padding tiles absent from the all-tiles output.
//!    - **Duplicate-vertex invariance:** repeating every vertex changes nothing.
//!    - **Unclipped** (`ClipMode::Unclipped`): `line` accepts the same polylines, and gives each
//!      tile the clipped pass reached the whole line (consecutive duplicate positions dropped),
//!      once, in that tile's frame; `tile_line` gives exactly that too, there and on every tile of
//!      the scanned span, and nothing elsewhere.
//! 3. Slicing all polylines as one multi-part feature never panics, and a `Mosaic` fed those same
//!    tiles reassembles them: every tile is accepted (a slicer's own tiles are self-consistent),
//!    the reassembled directed-edge set equals the original input's, unambiguous vertex payloads
//!    survive reassembly, insertion order does not matter, extreme probe tiles never panic in
//!    `Mosaic::add`, and purging every tile empties it.
//!
//! Coordinates start as `i8`, so each run stays cheap, then are scaled by a power of two (with the
//! extent, so the tile layout keeps its shape) and moved by an offset, so the crossing, overflow,
//! and box math also runs on large values and near the `i32` limits.

#![no_main]

use std::collections::{BTreeMap, HashMap, HashSet};

use arbitrary::Arbitrary;
use geo_types::Coord;
use libfuzzer_sys::fuzz_target;
use map_tile_toolkit::{ClipMode, Measured, Mosaic, Slicer, TileId, Vertex};

/// Cap on tiles scanned by the exhaustive oracle per run (each scanned tile re-walks the polyline),
/// so a tiny extent can't blow up time.
const SCAN_CAP: i64 = 4_096;

type VertexM = Measured<u16>;
type Runs = Vec<Vec<VertexM>>;

#[derive(Arbitrary, Debug)]
struct Input {
    extent: u16,
    buffer: u16,
    /// Coordinates and the extent are multiplied by `2^(scale % 25)`.
    scale: u8,
    /// Added to every coordinate after scaling.
    origin: (i32, i32),
    /// Polylines of small (`i8`) coordinates paired with an arbitrary `u16` payload.
    lines: Vec<Vec<(i8, i8, u16)>>,
    /// An arbitrary tile to probe with single-tile and mosaic calls - may be extreme, to stress
    /// the tile-box and rebasing math.
    probe: (i32, i32),
}

/// Scale and move every polyline's coordinates, dropping vertices that leave `i32`.
fn place(lines: &[Vec<(i8, i8, u16)>], scale: i64, origin: (i32, i32)) -> Vec<Vec<VertexM>> {
    let at = |v: i8, o: i32| i32::try_from(i64::from(v) * scale + i64::from(o)).ok();
    lines
        .iter()
        .take(8)
        .map(|pts| {
            pts.iter()
                .take(64)
                .filter_map(|&(x, y, m)| Some(Measured::new(at(x, origin.0)?, at(y, origin.1)?, m)))
                .collect()
        })
        .collect()
}

/// Drop consecutive vertices with identical positions, keeping the first vertex's payload.
fn dedup_by_pos(verts: &[VertexM]) -> Vec<VertexM> {
    let mut out = verts.to_vec();
    out.dedup_by_key(|v| v.position());
    out
}

/// Shift `v` into the local frame rooted at `origin`.
fn to_local(v: VertexM, origin: Coord<i32>) -> VertexM {
    let p = v.position();
    v.with_position(Coord {
        x: p.x.checked_sub(origin.x).expect("vertex fits in local frame"),
        y: p.y.checked_sub(origin.y).expect("vertex fits in local frame"),
    })
}

/// Slice a feature (its parts) into all touched tiles, grouped as `tile -> runs` (part by part, in
/// yield order), verifying local-frame and run-length invariants on every yielded slice. `None` if
/// the slicer yields an error (overflowing input - a valid outcome near the `i32` limits).
fn slice_all_map<L: AsRef<[VertexM]>>(slicer: &Slicer<VertexM>, parts: &[L]) -> Option<BTreeMap<TileId, Runs>> {
    let extent = slicer.extent();
    let mut map: BTreeMap<TileId, Runs> = BTreeMap::new();
    for part in parts {
        for slice in slicer.line(part.as_ref()).ok()? {
            let run = slice.run();
            let origin = slice.tile().origin(extent).expect("a yielded tile's origin fits");
            assert_eq!(run.origin(), origin, "slice origin disagrees with tile");

            let local = run.to_vec();
            assert!(
                local.len() >= 2,
                "every yielded run must have at least two distinct vertices"
            );
            for w in local.windows(2) {
                assert_ne!(
                    w[0].position(),
                    w[1].position(),
                    "yielded run contains consecutive duplicate positions"
                );
            }
            let expected: Vec<VertexM> = dedup_by_pos(run.global())
                .into_iter()
                .map(|v| to_local(v, origin))
                .collect();
            assert_eq!(local, expected, "local run disagrees with shifted global slice");

            map.entry(slice.tile()).or_default().push(local);
        }
    }
    Some(map)
}

/// Clip one polyline to a single tile, as its runs. Must succeed for tiles produced by the
/// all-tiles pass.
fn slice_one_runs(slicer: &Slicer<VertexM>, tile: TileId, poly: &[VertexM]) -> Runs {
    slicer
        .tile_line(tile, poly)
        .expect("an in-range tile")
        .map(|s| s.run().to_vec())
        .collect()
}

/// The tiles of `poly`'s reachable span, within `i32` - every vertex's tile grown by the buffer
/// plus one tile of slack - or none if `poly` is empty or the span is too large to scan cheaply.
fn scan_tiles(poly: &[VertexM], extent: u32, buffer: u16) -> Vec<TileId> {
    let (Some(min_x), Some(max_x)) = (
        poly.iter().map(|v| v.position().x).min(),
        poly.iter().map(|v| v.position().x).max(),
    ) else {
        return Vec::new();
    };
    let (min_y, max_y) = (
        poly.iter().map(|v| v.position().y).min().expect("non-empty"),
        poly.iter().map(|v| v.position().y).max().expect("non-empty"),
    );
    let (e, b) = (i64::from(extent), i64::from(buffer));
    let tile = |v: i32, pad: i64| (i64::from(v) + pad).div_euclid(e);
    let (x0, x1) = (tile(min_x, -b) - 1, tile(max_x, b) + 1);
    let (y0, y1) = (tile(min_y, -b) - 1, tile(max_y, b) + 1);
    let dx = x1 - x0 + 1;
    let dy = y1 - y0 + 1;
    if dx.checked_mul(dy).is_none_or(|area| area > SCAN_CAP) {
        return Vec::new();
    }
    (y0..=y1)
        .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
        .filter_map(|(x, y)| Some(TileId::new(i32::try_from(x).ok()?, i32::try_from(y).ok()?)))
        .collect()
}

/// Directed-edge set of a run list by endpoint positions, skipping zero-length edges - the
/// connectivity a `Mosaic` must preserve regardless of tile insertion order.
fn edge_set(runs: &[Vec<VertexM>]) -> HashSet<(Coord<i32>, Coord<i32>)> {
    let mut set = HashSet::new();
    for run in runs {
        for w in run.windows(2) {
            let (a, b) = (w[0].position(), w[1].position());
            if a != b {
                set.insert((a, b));
            }
        }
    }
    set
}

/// Check that every position with a single unambiguous payload in `polylines` keeps that exact
/// payload in `chains`.
fn check_unambiguous_payloads(polylines: &[Vec<VertexM>], chains: &[Vec<VertexM>]) {
    let mut by_pos: HashMap<Coord<i32>, Option<u16>> = HashMap::new();
    for line in polylines {
        for &v in line {
            by_pos
                .entry(v.position())
                .and_modify(|slot| {
                    if *slot != Some(v.m) {
                        *slot = None;
                    }
                })
                .or_insert(Some(v.m));
        }
    }
    for chain in chains {
        for &v in chain {
            if let Some(expected_m) = by_pos.get(&v.position()).copied().flatten() {
                assert_eq!(v.m, expected_m, "mosaic altered payload at {:?}", v.position());
            }
        }
    }
}

/// Unclipped: `line` gives each tile of `all` (the clipped result) the whole line, once, in the
/// tile's frame, and `tile_line` gives exactly that on those tiles and on the scanned span, and
/// nothing (or an error, for a tile out of range) elsewhere.
fn check_unclipped(whole: &Slicer<VertexM>, poly: &[VertexM], all: &BTreeMap<TileId, Runs>, scanned_tiles: &[TileId]) {
    let extent = whole.extent();
    let line = dedup_by_pos(poly);
    let local = |tile: TileId| -> Vec<VertexM> {
        let origin = tile.origin(extent).expect("a reached tile's origin fits");
        line.iter().map(|&v| to_local(v, origin)).collect()
    };

    let mut tiles = Vec::new();
    for s in whole.line(poly).expect("clipped accepted it") {
        assert_eq!(s.run().to_vec(), local(s.tile()), "not the whole line");
        assert_eq!(s.run().global(), poly, "not lent from the input");
        tiles.push(s.tile());
    }
    let yielded = tiles.len();
    tiles.sort_unstable();
    tiles.dedup();
    assert_eq!(yielded, tiles.len(), "unclipped yielded a tile twice");
    assert!(
        tiles.iter().eq(all.keys()),
        "unclipped reaches other tiles than clipped"
    );

    let probe = |tile: TileId| match whole.tile_line(tile, poly) {
        Ok(iter) => {
            let runs: Runs = iter.map(|s| s.run().to_vec()).collect();
            let expected = if all.contains_key(&tile) {
                vec![local(tile)]
            } else {
                Vec::new()
            };
            assert_eq!(runs, expected, "unclipped tile_line disagrees at {tile:?}");
        }
        Err(_) => assert!(!all.contains_key(&tile), "{tile:?} reached, yet rejected"),
    };
    all.keys().copied().for_each(probe);
    scanned_tiles.iter().copied().for_each(probe);
}

/// Check `Mosaic` reassembly invariants on a multi-part feature's sliced tiles.
fn check_mosaic(extent: u32, probe: TileId, polylines: &[Vec<VertexM>], map: &BTreeMap<TileId, Runs>) {
    let build = |reversed: bool| -> Mosaic<VertexM> {
        let mut entries: Vec<(&TileId, &Runs)> = map.iter().collect();
        if reversed {
            entries.reverse();
        }
        let mut mosaic = Mosaic::new(extent).expect("extent validated");
        for (tile, runs) in entries {
            mosaic
                .add(*tile, runs.as_slice())
                .expect("a slicer's own tiles are self-consistent");
        }
        mosaic
    };
    let forward = build(false);
    let reversed = build(true);
    assert_eq!(forward.len(), map.len(), "every touched tile is added");

    let fwd: Runs = forward.iter_features().collect();
    let rev: Runs = reversed.iter_features().collect();
    assert_eq!(
        edge_set(&fwd),
        edge_set(polylines),
        "mosaic must recover the original global edges"
    );
    assert_eq!(
        edge_set(&fwd),
        edge_set(&rev),
        "mosaic connectivity must not depend on insertion order"
    );
    check_unambiguous_payloads(polylines, &fwd);
    check_unambiguous_payloads(polylines, &rev);

    // Purging every tile empties the mosaic.
    let mut mosaic = forward;
    for tile in map.keys() {
        assert!(mosaic.purge(*tile), "every added tile purges");
    }
    assert!(mosaic.is_empty(), "purging every tile empties the mosaic");

    // Adding a run at an arbitrary (possibly extreme) probe tile must never panic.
    if let Some(first) = polylines.first() {
        let _ = mosaic.add(probe, &[first.as_slice()]);
    }
}

fuzz_target!(|input: Input| {
    let scale = 1_i64 << (input.scale % 25);
    let Ok(extent) = u32::try_from(i64::from(input.extent) * scale) else {
        return;
    };
    let buffer = input.buffer;
    let Ok(slicer) = Slicer::<VertexM>::new(extent, buffer) else {
        return; // invalid config - rejected, nothing to test
    };
    let whole = slicer.clone().with_clip_mode(ClipMode::Unclipped);

    let polylines = place(&input.lines, scale, input.origin);
    let probe = TileId::new(input.probe.0, input.probe.1);

    for poly in &polylines {
        // (1) A single-tile clip on an arbitrary tile must never panic, and clipped/unclipped must
        // agree on erroring and emptiness.
        let clipped_probe = slicer.tile_line(probe, poly);
        let unclipped_probe = whole.tile_line(probe, poly);
        assert_eq!(
            clipped_probe.is_ok(),
            unclipped_probe.is_ok(),
            "clipped and unclipped disagree on probe validity at {probe:?}"
        );
        if let (Ok(c), Ok(u)) = (clipped_probe, unclipped_probe) {
            let c_empty = c.count() == 0;
            let u_empty = u.count() == 0;
            assert_eq!(
                c_empty, u_empty,
                "clipped and unclipped disagree on reaching probe {probe:?}"
            );
        }

        // The all-tiles pass must never panic; Err is a valid outcome near the `i32` limits.
        let Some(all) = slice_all_map(&slicer, &[poly]) else {
            assert!(
                whole.line(poly).is_err(),
                "unclipped accepted a polyline clipped rejects"
            );
            continue;
        };

        // (2) Every all-tiles result round-trips through single-tile slicing (which must succeed).
        for (&tile, runs) in &all {
            let one = slice_one_runs(&slicer, tile, poly);
            assert_eq!(&one, runs, "single-tile disagrees with all-tiles at {tile:?}");
        }

        // (3) Exhaustive per-tile scan of the reachable span reproduces the all-tiles result, when
        // small enough.
        let scanned_tiles = scan_tiles(poly, extent, buffer);
        if !scanned_tiles.is_empty() {
            let mut scanned = BTreeMap::new();
            for &tile in &scanned_tiles {
                match slicer.tile_line(tile, poly) {
                    Ok(iter) => {
                        let runs: Runs = iter.map(|s| s.run().to_vec()).collect();
                        if !runs.is_empty() {
                            scanned.insert(tile, runs);
                        }
                    }
                    Err(_) => {
                        // A padding tile past the `i32` limits: all-tiles cannot have used it.
                        assert!(!all.contains_key(&tile), "{tile:?} is out of range");
                    }
                }
            }
            assert_eq!(all, scanned, "all-tiles and full per-tile scan disagree");
        }

        // (4) Duplicating every vertex must not change the result (positions or payloads).
        let duped: Vec<VertexM> = poly.iter().flat_map(|&v| [v, v]).collect();
        let all_duped =
            slice_all_map(&slicer, &[&duped]).expect("duplicating vertices cannot make a valid polyline invalid");
        assert_eq!(all, all_duped, "duplicating every vertex changed the result");

        // (5) Unclipped, every reached tile gets the whole line, once, from both calls.
        check_unclipped(&whole, poly, &all, &scanned_tiles);
    }

    // (6) Multi-part slicing + `Mosaic` reassembly invariants.
    if let Some(map) = slice_all_map(&slicer, &polylines) {
        check_mosaic(extent, probe, &polylines, &map);
    }
});
