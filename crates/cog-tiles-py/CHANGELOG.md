# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.9](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.8...python-cog-tiles-v0.1.9) - 2027-01-02

### Added

- *(cog)* serve JPEG files with a mask as WebP ([#4230](https://github.com/maplibre/martin/pull/4230))
- *(cog)* serve nodata pixels as transparent ([#4228](https://github.com/maplibre/martin/pull/4228))

### Other

- update Cargo.lock dependencies

## [0.1.8](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.7...python-cog-tiles-v0.1.8) - 2026-12-07

### Other

- update Cargo.lock dependencies

## [0.1.7](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.6...python-cog-tiles-v0.1.7) - 2026-12-02

### Other

- update Cargo.lock dependencies
- *(lint)* turn on needless_raw_strings and map_with_unused_argument_over_ranges ([#4135](https://github.com/maplibre/martin/pull/4135))
- *(lint)* every lint suppression now include an expect-reason ([#4136](https://github.com/maplibre/martin/pull/4136))

## [0.1.6](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.5...python-cog-tiles-v0.1.6) - 2026-11-29

### Added

- *(cli)* add `martin health` ([#4087](https://github.com/maplibre/martin/pull/4087))

### Fixed

- *(cache)* weigh cache entries by the memory they use, not just the payload ([#4075](https://github.com/maplibre/martin/pull/4075))

### Other

- update Cargo.lock dependencies
- replace panicking calls with errors and slice patterns ([#4131](https://github.com/maplibre/martin/pull/4131))
- move all crates under crates/ ([#4059](https://github.com/maplibre/martin/pull/4059))

## [0.1.5](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.4...python-cog-tiles-v0.1.5) - 2026-11-25

### Other

- update Cargo.lock dependencies

## [0.1.4](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.3...python-cog-tiles-v0.1.4) - 2026-11-11

### Fixed

- fmt ([#3892](https://github.com/maplibre/martin/pull/3892))

### Other

- update Cargo.lock dependencies

## [0.1.3](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.2...python-cog-tiles-v0.1.3) - 2026-11-04

### Other

- update Cargo.toml dependencies

## [0.1.2](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.1...python-cog-tiles-v0.1.2) - 2026-10-29

### Added

- *(cog)* open STAC API searches in the Python bindings ([#3828](https://github.com/maplibre/martin/pull/3828))
- *(cog)* open gdaltindex tile indexes in the Python bindings ([#3827](https://github.com/maplibre/martin/pull/3827))
- *(cog)* re-encode tiles as format, quality and background in the Python bindings ([#3825](https://github.com/maplibre/martin/pull/3825))
- *(cog)* re-encode COG tiles as a configured format, quality and background ([#3822](https://github.com/maplibre/martin/pull/3822))
- *(cog-tiles)* reproject UTM COGs into an indexed mosaic ([#3814](https://github.com/maplibre/martin/pull/3814))

### Other

- *(cog)* move the tile index and STAC index into cog-tiles ([#3826](https://github.com/maplibre/martin/pull/3826))

## [0.1.1](https://github.com/maplibre/martin/compare/python-cog-tiles-v0.1.0...python-cog-tiles-v0.1.1) - 2026-10-22

### Added

- *(cog)* read striped, paged and untagged mosaic TIFFs ([#3728](https://github.com/maplibre/martin/pull/3728))
