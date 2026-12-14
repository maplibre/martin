//! Differential and invariant fuzzer for `Slicer` (clipped and unclipped) and `Mosaic`.

#![no_main]

use std::collections::{BTreeMap, HashMap, HashSet};

use arbitrary::Arbitrary;
use geo_types::Coord;
use libfuzzer_sys::fuzz_target;
use map_tile_toolkit::{ClipMode, Measured, Mosaic, Slicer, TileId, Vertex};

/// Max bounding-box tiles before skipping the exhaustive per-tile oracle.
const SCAN_CAP: i64 = 4_096;

type VertexM = Measured<u16>;
type Runs = Vec<Vec<VertexM>>;

#[derive(Arbitrary, Debug)]
struct Input {
    extent: u16,
    buffer: u16,
    scale: u8,
    origin: (i32, i32),
    lines: Vec<Vec<(i8, i8, u16)>>,
    probe: (i32, i32),
}

/// Scales small `i8` geometry and shifts it to `origin` so test cases stay
/// compact while still exercising large coordinates and `i32` boundaries.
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

fn dedup_by_pos(verts: &[VertexM]) -> Vec<VertexM> {
    let mut out = verts.to_vec();
    out.dedup_by_key(|v| v.position());
    out
}

fn to_local(v: VertexM, origin: Coord<i32>) -> VertexM {
    let p = v.position();
    v.with_position(Coord {
        x: p.x.checked_sub(origin.x).expect("vertex fits in local frame"),
        y: p.y.checked_sub(origin.y).expect("vertex fits in local frame"),
    })
}

/// Slices `parts` across all tiles and checks local-frame/dedup invariants on each run.
/// Returns `None` if `Slicer::line` errors (expected near `i32` limits).
fn slice_all_map<L: AsRef<[VertexM]>>(
    slicer: &Slicer<VertexM>,
    parts: &[L],
) -> Option<BTreeMap<TileId, Runs>> {
    let extent = slicer.extent();
    let mut map: BTreeMap<TileId, Runs> = BTreeMap::new();
    for part in parts {
        for slice in slicer.line(part.as_ref()).ok()? {
            let run = slice.run();
            let origin = slice.tile().origin(extent).expect("yielded tile origin fits");
            assert_eq!(run.origin(), origin, "slice origin disagrees with tile");

            let local = run.to_vec();
            assert!(local.len() >= 2, "run has fewer than 2 vertices");
            for w in local.windows(2) {
                assert_ne!(w[0].position(), w[1].position(), "consecutive duplicate positions");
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

fn slice_one_runs(slicer: &Slicer<VertexM>, tile: TileId, poly: &[VertexM]) -> Runs {
    slicer
        .tile_line(tile, poly)
        .expect("in-range tile")
        .map(|s| s.run().to_vec())
        .collect()
}

/// Bounding tile span of `poly` padded by `buffer` + 1 tile of slack.
/// Returns empty if `poly` is empty or the area exceeds `SCAN_CAP`.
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

/// Verifies that vertices with a unique payload at their position retain it after reassembly.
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

fn check_unclipped(
    whole: &Slicer<VertexM>,
    poly: &[VertexM],
    all: &BTreeMap<TileId, Runs>,
    scanned_tiles: &[TileId],
) {
    let extent = whole.extent();
    let line = dedup_by_pos(poly);
    let local = |tile: TileId| -> Vec<VertexM> {
        let origin = tile.origin(extent).expect("reached tile origin fits");
        line.iter().map(|&v| to_local(v, origin)).collect()
    };

    let mut tiles = Vec::new();
    for s in whole.line(poly).expect("clipped accepted it") {
        assert_eq!(s.run().to_vec(), local(s.tile()), "not the whole line");
        assert_eq!(s.run().global(), poly, "not borrowed from input");
        tiles.push(s.tile());
    }
    let yielded = tiles.len();
    tiles.sort_unstable();
    tiles.dedup();
    assert_eq!(yielded, tiles.len(), "unclipped yielded duplicate tiles");
    assert!(
        tiles.iter().eq(all.keys()),
        "unclipped tile set differs from clipped"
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

fn check_mosaic(
    extent: u32,
    probe: TileId,
    polylines: &[Vec<VertexM>],
    map: &BTreeMap<TileId, Runs>,
) {
    let build = |reversed: bool| -> Mosaic<VertexM> {
        let mut entries: Vec<(&TileId, &Runs)> = map.iter().collect();
        if reversed {
            entries.reverse();
        }
        let mut mosaic = Mosaic::new(extent).expect("valid extent");
        for (tile, runs) in entries {
            mosaic.add(*tile, runs.as_slice()).expect("self-consistent tiles");
        }
        mosaic
    };
    let forward = build(false);
    let reversed = build(true);
    assert_eq!(forward.len(), map.len());

    let fwd: Runs = forward.iter_features().collect();
    let rev: Runs = reversed.iter_features().collect();
    assert_eq!(edge_set(&fwd), edge_set(polylines), "lost or invented global edges");
    assert_eq!(edge_set(&fwd), edge_set(&rev), "insertion order changed connectivity");
    check_unambiguous_payloads(polylines, &fwd);
    check_unambiguous_payloads(polylines, &rev);

    let mut mosaic = forward;
    for tile in map.keys() {
        assert!(mosaic.purge(*tile));
    }
    assert!(mosaic.is_empty());

    if let Some(first) = polylines.first() {
        let _ = mosaic.add(probe, &[first.as_slice()]);
    }
}

fuzz_target!(|input: Input| {
    // Scale coordinates and extent together so tile topology holds up to i32 extremes.
    let scale = 1_i64 << (input.scale % 25);
    let Ok(extent) = u32::try_from(i64::from(input.extent) * scale) else {
        return;
    };
    let buffer = input.buffer;
    let Ok(slicer) = Slicer::<VertexM>::new(extent, buffer) else {
        return;
    };
    let whole = slicer.clone().with_clip_mode(ClipMode::Unclipped);

    let polylines = place(&input.lines, scale, input.origin);
    let probe = TileId::new(input.probe.0, input.probe.1);

    for poly in &polylines {
        let clipped_probe = slicer.tile_line(probe, poly);
        let unclipped_probe = whole.tile_line(probe, poly);
        assert_eq!(
            clipped_probe.is_ok(),
            unclipped_probe.is_ok(),
            "clipped/unclipped validity mismatch at {probe:?}"
        );
        if let (Ok(c), Ok(u)) = (clipped_probe, unclipped_probe) {
            assert_eq!(
                c.count() == 0,
                u.count() == 0,
                "clipped/unclipped reachability mismatch at {probe:?}"
            );
        }

        let Some(all) = slice_all_map(&slicer, &[poly]) else {
            assert!(
                whole.line(poly).is_err(),
                "unclipped accepted a polyline clipped rejected"
            );
            continue;
        };

        for (&tile, runs) in &all {
            assert_eq!(
                &slice_one_runs(&slicer, tile, poly),
                runs,
                "single-tile disagrees with all-tiles at {tile:?}"
            );
        }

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
                    // Padding tiles near i32::MIN/MAX can overflow tile bounds; all-tiles must not emit them.
                    Err(_) => assert!(!all.contains_key(&tile), "{tile:?} is out of range"),
                }
            }
            assert_eq!(all, scanned, "all-tiles and exhaustive tile scan disagree");
        }

        let duped: Vec<VertexM> = poly.iter().flat_map(|&v| [v, v]).collect();
        let all_duped = slice_all_map(&slicer, &[&duped]).expect("duplicating valid input failed");
        assert_eq!(all, all_duped, "duplicate vertices altered output");

        check_unclipped(&whole, poly, &all, &scanned_tiles);
    }

    if let Some(map) = slice_all_map(&slicer, &polylines) {
        check_mosaic(extent, probe, &polylines, &map);
    }
});
