# Project Overview

Martin is a high-performance tile server serving vector/raster tiles from PostGIS, PMTiles, MBTiles, COGs, and other sources.
Also serves fonts, sprites, and styles.
Includes `martin cp` (bulk tile copier subcommand) and the `mbtiles` (MBTiles CLI) binary.

## Commands

Uses [just](https://github.com/casey/just) as command runner. `just --list` for all targets

```bash
# build
just check
# run server on :3000
just run
# start test DB (docker)
just start
# all tests
just test
# all unit tests
cargo nextest run --workspace
# PG tests (needs `just start`)
just test-pg
# end-to-end tests driving the built binaries
just test-e2e
# end-to-end tests that need the PostgreSQL database (needs docker, needs `just start`)
just test-e2e-pg
# lint the PR (run before committing)
just lint
# update all snapshot/expected output
just bless
```

## Workspace Structure

Workspace crates (all live under `crates/`):

- **`martin`** - HTTP server, CLI (including `martin cp`), configuration, routing. Binary: `martin`
- **`martin-core`** - Core source logic, one directory per source under `src/tiles/` (postgres, mbtiles, pmtiles, cog, duckdb, geojson, ...), and `src/resources/{fonts,sprites,styles}/`
  All code that is likely useful for others is here.
- **`martin-tile-utils`** - Tile format detection, compression/decompression
- **`martin-ui`** - React frontend, published as a crate embedding its `dist/` (`just ui::build`; a placeholder page without it)
- **`mbtiles`** - MBTiles library + CLI
- **`martin-tilegen`** - Bulk vector tile generation: renders features per zoom, external-sorts the pieces, assembles MLT/MVT tilesets
- **`map-tile-toolkit`** - Clips integer geometries into per-tile pieces (used by `martin-tilegen`); `just toolkit::` for its fuzz/hotpath/fixture recipes
- **`cog-tiles`** - Reads tiles from Cloud Optimized GeoTIFFs in local files or object stores; **`cog-tiles-py`** - its Python bindings
- **`martin-config-macros`** - Derive macros for the configuration types
- **`e2e-tests`** (`martin-e2e-tests`) - End-to-end tests, see below

## Key Rules

- **CI warnings = errors**: set env var `CARGO_BUILD_WARNINGS=deny`. ALL warnings must be fixed.
- **Clippy pedantic** enabled workspace-wide. Avoid `unwrap`/`panic` in non-test code; prefer `expect` with a clear message or proper error handling. `unwrap`/`panic` may be acceptable in tests/examples when appropriate.
- **End-to-end tests**: `e2e-tests/` runs the built `martin`/`mbtiles` binaries and snapshots what they answer. `just bless-e2e` to update.
- **AI attribution**: credit AI tools with an `Assisted-by: <tool> <email>` trailer, never as author, committer or `Co-authored-by:`. `just check-commit-authors` checks the branch, CI and the prek commit-msg hook enforce it.
- **No tool advertising**: no "🤖 Generated with ..." lines or similar tool plugs in commits, PR descriptions, comments or docs.
- **Frontend-only changes** `martin-ui/` use `npm run dev` to view changes

## Pull requests

- **Title**: Conventional Commits in plain language, e.g. `fix(web): new threads no longer spike CPU`.
- **Body**: the problem in a sentence or two, then how you fixed it. End with the model and harness that did the work, e.g. `Claude Opus 5.5 in Claude Code`.
- **Evidence**: UI changes need before/after images, motion or timing changes need a short video. Upload them to the PR on GitHub, never commit PR-only screenshots or assets.
