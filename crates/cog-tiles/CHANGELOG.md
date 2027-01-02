# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.4](https://github.com/maplibre/martin/compare/cog-tiles-v0.3.3...cog-tiles-v0.3.4) - 2027-01-02

### Added

- *(cog)* serve JPEG files with a mask as WebP ([#4230](https://github.com/maplibre/martin/pull/4230))
- *(cog)* serve nodata pixels as transparent ([#4228](https://github.com/maplibre/martin/pull/4228))

## [0.3.3](https://github.com/maplibre/martin/compare/cog-tiles-v0.3.2...cog-tiles-v0.3.3) - 2026-12-02

### Other

- *(lint)* turn on needless_raw_strings and map_with_unused_argument_over_ranges ([#4135](https://github.com/maplibre/martin/pull/4135))
- *(lint)* every lint suppression now include an expect-reason ([#4136](https://github.com/maplibre/martin/pull/4136))

## [0.3.2](https://github.com/maplibre/martin/compare/cog-tiles-v0.3.1...cog-tiles-v0.3.2) - 2026-11-29

### Added

- *(cli)* add `martin health` ([#4087](https://github.com/maplibre/martin/pull/4087))

### Fixed

- *(cache)* weigh cache entries by the memory they use, not just the payload ([#4075](https://github.com/maplibre/martin/pull/4075))

### Other

- replace panicking calls with errors and slice patterns ([#4131](https://github.com/maplibre/martin/pull/4131))
- move all crates under crates/ ([#4059](https://github.com/maplibre/martin/pull/4059))

## [0.3.1](https://github.com/maplibre/martin/compare/cog-tiles-v0.3.0...cog-tiles-v0.3.1) - 2026-11-11

### Fixed

- fmt ([#3892](https://github.com/maplibre/martin/pull/3892))

## [0.3.0](https://github.com/maplibre/martin/compare/cog-tiles-v0.2.0...cog-tiles-v0.3.0) - 2026-10-29

### Added

- *(cog)* open STAC API searches in the Python bindings ([#3828](https://github.com/maplibre/martin/pull/3828))
- *(cog)* re-encode COG tiles as a configured format, quality and background ([#3822](https://github.com/maplibre/martin/pull/3822))
- *(cog-tiles)* reproject UTM COGs into an indexed mosaic ([#3814](https://github.com/maplibre/martin/pull/3814))

### Other

- *(cog)* move the tile index and STAC index into cog-tiles ([#3826](https://github.com/maplibre/martin/pull/3826))

## [0.2.0](https://github.com/maplibre/martin/compare/cog-tiles-v0.1.2...cog-tiles-v0.2.0) - 2026-10-22

### Added

- *(cog)* read striped, paged and untagged mosaic TIFFs ([#3728](https://github.com/maplibre/martin/pull/3728))

## [0.1.2](https://github.com/maplibre/martin/compare/cog-tiles-v0.1.1...cog-tiles-v0.1.2) - 2026-10-22

### Added

- `mosaic` feature: read mosaics of many COGs, each named after the tile it covers ([#3718](https://github.com/maplibre/martin/pull/3718)).
- Decode tiles to pixels and stitch them into windows; `webp` feature decodes WebP tiles ([#3719](https://github.com/maplibre/martin/pull/3719)).

## [0.1.1](https://github.com/maplibre/martin/compare/cog-tiles-v0.1.0...cog-tiles-v0.1.1) - 2026-10-22

### Other

- update Cargo.toml dependencies

### Added

- `AsyncCogReader`: read `WebMercatorQuad` tiles from one tile-aligned COG, passing JPEG/WebP tiles
  through and re-encoding lossless 8-bit tiles as PNG.
- Backends: `MemoryBackend`, `FileBackend` (`fs`), `ObjectStoreBackend` (`object-store`).
- `get_tile_pixels` on readers and mosaics: decoded 8-bit tiles as `TilePixels`; WebP needs the `webp` feature.
- `PixelWindow`: the tiles an area touches at one zoom, stitched into one raster with its geotransform.
- `lnglat_to_mercator` and `MAX_LATITUDE`.
- `AsyncCogMosaic` (`mosaic`): read many COGs as one, each named after its tile by a `KeyTemplate`
  (e.g. `{quadkey}.tif`), moved from `martin-core`.
