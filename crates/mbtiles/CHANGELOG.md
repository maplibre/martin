# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.24.4](https://github.com/maplibre/martin/compare/mbtiles-v0.24.3...mbtiles-v0.24.4) - 2026-12-25

### Fixed

- *(tile-utils)* shrink zstd output to its length ([#4219](https://github.com/maplibre/martin/pull/4219))

### Other

- update Cargo.toml dependencies
- *(tile-utils)* compress brotli responses with the C library ([#4214](https://github.com/maplibre/martin/pull/4214))

## [0.24.3](https://github.com/maplibre/martin/compare/mbtiles-v0.24.2...mbtiles-v0.24.3) - 2026-12-07

### Added

- *(logging)* show every crate's warnings by default ([#4176](https://github.com/maplibre/martin/pull/4176))

## [0.24.2](https://github.com/maplibre/martin/compare/mbtiles-v0.24.1...mbtiles-v0.24.2) - 2026-12-02

### Other

- *(lint)* every lint suppression now include an expect-reason ([#4136](https://github.com/maplibre/martin/pull/4136))

## [0.24.1](https://github.com/maplibre/martin/compare/mbtiles-v0.24.0...mbtiles-v0.24.1) - 2026-11-29

### Fixed

- *(cache)* weigh cache entries by the memory they use, not just the payload ([#4075](https://github.com/maplibre/martin/pull/4075))

### Other

- replace panicking calls with errors and slice patterns ([#4131](https://github.com/maplibre/martin/pull/4131))
- *(cache)* key tiles by a packed 8-byte coordinate ([#4076](https://github.com/maplibre/martin/pull/4076))

## [0.24.0](https://github.com/maplibre/martin/compare/mbtiles-v0.23.0...mbtiles-v0.24.0) - 2026-11-25

### Added

- `mbtiles diff --patch-type zstd-raw` and `zstd-gz` store each changed tile as zstd compressed against the old tile, as small as `bin-diff-*` patches for 175 to 570 times less CPU ([#4067](https://github.com/maplibre/martin/pull/4067))

### Fixed

- `mbtiles diff` and `mbtiles copy --apply-patch` are linear instead of quadratic on normalized and flat-with-hash files ([#4066](https://github.com/maplibre/martin/pull/4066))
- An empty file hashed with `fnv1a-decimal` gets the right `agg_tiles_hash` ([#4068](https://github.com/maplibre/martin/pull/4068))

### Performance

- `agg_tiles_hash` is computed by reading tiles in key order instead of sorting every blob in SQLite: `mbtiles validate` on Germany went from 22 to 7 s ([#4068](https://github.com/maplibre/martin/pull/4068))

## [0.23.0](https://github.com/maplibre/martin/compare/mbtiles-v0.22.0...mbtiles-v0.23.0) - 2026-11-11

### Fixed

- *(release)* [**breaking**] attach the mbtiles binaries to the mbtiles releases ([#3917](https://github.com/maplibre/martin/pull/3917))
- *(mbtiles)* check agg_tiles_hash before and after applying a patch ([#3916](https://github.com/maplibre/martin/pull/3916))

## [0.22.0](https://github.com/maplibre/martin/compare/mbtiles-v0.21.2...mbtiles-v0.22.0) - 2026-11-04

### Added

- *(mbtiles)* [**breaking**] warn instead of failing on a missing unique tile index ([#3871](https://github.com/maplibre/martin/pull/3871))

### Other

- *(deps)* replace enum-display and derive-debug, both still on syn 1 ([#3854](https://github.com/maplibre/martin/pull/3854))
- update Cargo.toml dependencies

## [0.21.2](https://github.com/maplibre/martin/compare/mbtiles-v0.21.1...mbtiles-v0.21.2) - 2026-10-29

### Added

- *(cp)* delete metadata with --delete-meta ([#3777](https://github.com/maplibre/martin/pull/3777))
- *(mbtiles)* set and delete metadata in meta-update ([#3755](https://github.com/maplibre/martin/pull/3755))
- *(ogcapi)* serve collections, tilesets and tiles over the OGC API ([#3764](https://github.com/maplibre/martin/pull/3764))
- *(ogcapi)* serve an OGC API landing page, conformance and tile matrix sets ([#3763](https://github.com/maplibre/martin/pull/3763))
- *(martin)* `martin test generate` and `run` over real rows ([#3686](https://github.com/maplibre/martin/pull/3686))

## [0.21.1](https://github.com/maplibre/martin/compare/mbtiles-v0.21.0...mbtiles-v0.21.1) - 2026-10-22

### Added

- *(cli)* accept human-readable sizes like `1GiB` for memory and cache flags ([#3596](https://github.com/maplibre/martin/pull/3596))
- *(tilegen)* tile grouping, MLT/MVT encoding, compression and dedup ([#3553](https://github.com/maplibre/martin/pull/3553))

### Other

- import local items via `crate::` paths ([#3667](https://github.com/maplibre/martin/pull/3667))
- format Rust code at 120 columns ([#3673](https://github.com/maplibre/martin/pull/3673))
- *(generate)* hash `agg_tiles_hash` while writing MBTiles ([#3624](https://github.com/maplibre/martin/pull/3624))
- drop redundant clones and tighten a lock guard found by clippy nursery ([#3625](https://github.com/maplibre/martin/pull/3625))
- structured log fields and DAMP e2e tests ([#3602](https://github.com/maplibre/martin/pull/3602))
- *(tilegen)* bound the pipeline by queue size, bump mlt-core to 0.20.2 and use its prop types ([#3579](https://github.com/maplibre/martin/pull/3579))
- *(mbtiles)* make mbtiles installable with cargo-binstall ([#3570](https://github.com/maplibre/martin/pull/3570))

## [0.21.0](https://github.com/maplibre/martin/compare/mbtiles-v0.20.2...mbtiles-v0.21.0) - 2026-10-09

### Added

- *(mbtiles)* add MbtilesBulkWriter for fast synchronous bulk writes ([#3496](https://github.com/maplibre/martin/pull/3496))

### Fixed

- fmt/lint ([#3491](https://github.com/maplibre/martin/pull/3491))
- *(tile-utils)* stop mistaking MLT tiles for JPEG XL ([#3522](https://github.com/maplibre/martin/pull/3522))
- *(tile-utils)* stop detecting MLT tiles as MVT ([#3486](https://github.com/maplibre/martin/pull/3486))

### Other

- *(cp)* write tiles with the synchronous bulk writer ([#3500](https://github.com/maplibre/martin/pull/3500))
- *(mbtiles)* hash each inserted tile once ([#3474](https://github.com/maplibre/martin/pull/3474))
- *(deps)* update rust crate mlt-core to 0.19.0 ([#3483](https://github.com/maplibre/martin/pull/3483))
- *(tile-utils)* size codec outputs exactly ([#3473](https://github.com/maplibre/martin/pull/3473))
- reduce allocations a bit ([#3467](https://github.com/maplibre/martin/pull/3467))

## [0.20.2](https://github.com/maplibre/martin/compare/mbtiles-v0.20.1...mbtiles-v0.20.2) - 2026-10-01

### Fixed

- clippy issues ([#3442](https://github.com/maplibre/martin/pull/3442))

## [0.20.1](https://github.com/maplibre/martin/compare/mbtiles-v0.20.0...mbtiles-v0.20.1) - 2026-09-30

### Other

- *(mbtiles)* stop pinging a pooled connection before every tile ([#3427](https://github.com/maplibre/martin/pull/3427))
- detect a compressed tile's format from its first bytes ([#3429](https://github.com/maplibre/martin/pull/3429))

## [0.20.0](https://github.com/maplibre/martin/compare/mbtiles-v0.19.3...mbtiles-v0.20.0) - 2026-09-29

### Added

- *(mbtiles)* [**breaking**] drop the hidden --verbose flag ([#3377](https://github.com/maplibre/martin/pull/3377))
- *(mbtiles)* [**breaking**] make dedup-id the default normalized schema ([#3367](https://github.com/maplibre/martin/pull/3367))
- *(mbtiles)* write the dedup-id normalized schema ([#3366](https://github.com/maplibre/martin/pull/3366))
- [**breaking**] merge `martin-cp` into `martin` as the `cp` subcommand ([#3327](https://github.com/maplibre/martin/pull/3327))
- *(tile-grids)* build in the OGC registry's quad grids ([#3365](https://github.com/maplibre/martin/pull/3365))
- serve sources on tile grids other than Web Mercator ([#3261](https://github.com/maplibre/martin/pull/3261))

### Fixed

- *(mbtiles)* copy forwarded tile hashes in upper case ([#3379](https://github.com/maplibre/martin/pull/3379))
- *(mbtiles)* recompute hashes when --hash-algorithm differs from the source ([#3383](https://github.com/maplibre/martin/pull/3383))
- *(mbtiles)* compute tile hashes when copying from a dedup-id file ([#3364](https://github.com/maplibre/martin/pull/3364))

### Other

- publish the changelog as its own page ([#3347](https://github.com/maplibre/martin/pull/3347))
- refactor the caching subsystem with less cloning ([#3294](https://github.com/maplibre/martin/pull/3294))
- reduce public API of `TileCoord` ([#3290](https://github.com/maplibre/martin/pull/3290))
- fix a few clippy lints findings ([#3273](https://github.com/maplibre/martin/pull/3273))
- *(tile-utils)* cover the Format name and content-type round trips ([#3314](https://github.com/maplibre/martin/pull/3314))
- migrate the test suite to integration tests ([#3288](https://github.com/maplibre/martin/pull/3288))

## [0.19.3](https://github.com/maplibre/martin/compare/mbtiles-v0.19.2...mbtiles-v0.19.3) - 2026-09-06

### Added

- *(mbtiles)* record and honour the tile hash algorithm ([#3262](https://github.com/maplibre/martin/pull/3262))
- *(mbtiles)* copy several source files into one destination ([#3239](https://github.com/maplibre/martin/pull/3239))
- *(mbtiles)* show progress for the long commands ([#3235](https://github.com/maplibre/martin/pull/3235))
- *(mbtiles)* warn when a served file has no tile index ([#3234](https://github.com/maplibre/martin/pull/3234))
- *(postgres)* serve gzip-compressed tiles returned by functions ([#3236](https://github.com/maplibre/martin/pull/3236))

### Fixed

- address misc static-analysis findings across docs, justfile, UI and tile-utils ([#3259](https://github.com/maplibre/martin/pull/3259))

### Other

- fix clippy lints ([#3272](https://github.com/maplibre/martin/pull/3272))
- enable serde_json preserve_order ([#3241](https://github.com/maplibre/martin/pull/3241))

## [0.19.2](https://github.com/maplibre/martin/compare/mbtiles-v0.19.1...mbtiles-v0.19.2) - 2026-08-31

### Added

- jxl support ([#3181](https://github.com/maplibre/martin/pull/3181))

### Fixed

- *(mbtiles)* avoid full tiles scan when computing min/max zoom ([#3185](https://github.com/maplibre/martin/pull/3185))

### Other

- minor test cleanup ([#3179](https://github.com/maplibre/martin/pull/3179))
- *(clippy)* warn on wildcard_enum_match_arm ([#3168](https://github.com/maplibre/martin/pull/3168))
- *(tests)* use assert_matches! instead of assert!(matches!(..)) ([#3166](https://github.com/maplibre/martin/pull/3166))
- adopt clippy 1.98 ([#3137](https://github.com/maplibre/martin/pull/3137))
- *(test)* migrate the save-config e2e tests to rust and retire tests/test.sh ([#3105](https://github.com/maplibre/martin/pull/3105))
- implement hillshade-postprocessing ([#3180](https://github.com/maplibre/martin/pull/3180))

## [0.19.1](https://github.com/maplibre/martin/compare/mbtiles-v0.19.0...mbtiles-v0.19.1) - 2026-08-17

### Other

- enable additional clippy restriction lints ([#3095](https://github.com/maplibre/martin/pull/3095))
- migrate the mbtiles pack/unpack e2e tests to rust ([#3064](https://github.com/maplibre/martin/pull/3064))
- Change dynamic brotli encoding level from 11 to 4 ([#3061](https://github.com/maplibre/martin/pull/3061))
- *(deps)* Update hotpath and instrument decoders ([#3059](https://github.com/maplibre/martin/pull/3059))

## [0.19.0](https://github.com/maplibre/martin/compare/mbtiles-v0.18.1...mbtiles-v0.19.0) - 2026-07-25

### Added

- *(mbtiles)* add a new cache schema ([#3009](https://github.com/maplibre/martin/pull/3009))
- *(mbtiles)* read and validate the hash_algorithm metadata key ([#2985](https://github.com/maplibre/martin/pull/2985))

### Fixed

- *(mbtiles)* validate min/max zoom metadata against actual tiles ([#2983](https://github.com/maplibre/martin/pull/2983))

### Other

- more sqlx precompiled stmts ([#3010](https://github.com/maplibre/martin/pull/3010))
- update sqlite queries ([#3003](https://github.com/maplibre/martin/pull/3003))
- cleanup normalized-dedup sql ([#2990](https://github.com/maplibre/martin/pull/2990))
- reuse .sql schema files in code ([#2988](https://github.com/maplibre/martin/pull/2988))
- *(mbtiles)* refactor schemas to individual files ([#2982](https://github.com/maplibre/martin/pull/2982))

## [0.18.1](https://github.com/maplibre/martin/compare/mbtiles-v0.18.0...mbtiles-v0.18.1) - 2026-07-07

### Added

- Add `mbtiles pack` and `mbtiles unpack` subcommands ([#2199](https://github.com/maplibre/martin/pull/2199))
- *(geojson)* serve MVT tiles from a GeoJSON file ([#2538](https://github.com/maplibre/martin/pull/2538))
- *(tile-utils)* make tile_bbox public ([#2924](https://github.com/maplibre/martin/pull/2924))

### Other

- migrate YAML serialization to serde-saphyr, drop serde_yaml (config-5) ([#2877](https://github.com/maplibre/martin/pull/2877))

## [0.18.0](https://github.com/maplibre/martin/compare/mbtiles-v0.17.6...mbtiles-v0.18.0) - 2026-06-16

### Other

- make sure that error types with multiple identical types have names ([#2832](https://github.com/maplibre/martin/pull/2832))
- lockfile maintenance ([#2822](https://github.com/maplibre/martin/pull/2822))
- *(deps)* Update `sqlx` to 0.9.0 and adapt MBTiles dynamic SQL to `SqlSafeStr` ([#2821](https://github.com/maplibre/martin/pull/2821))
- add #![forbid(unsafe_code)] to martin-tile-utils ([#2847](https://github.com/maplibre/martin/pull/2847))

## [0.17.6](https://github.com/maplibre/martin/compare/mbtiles-v0.17.5...mbtiles-v0.17.6) - 2026-05-19

### Fixed

- Do not use heavyweight compression with MLT ([#2813](https://github.com/maplibre/martin/pull/2813))

## [0.17.5](https://github.com/maplibre/martin/compare/mbtiles-v0.17.4...mbtiles-v0.17.5) - 2026-05-16

### Other

- apply more restrictions to our code and make sure that unused variables are handled for MLT ([#2808](https://github.com/maplibre/martin/pull/2808))
- various minor docs improvements ([#2807](https://github.com/maplibre/martin/pull/2807))
- fix all m-dashes to use regular dashes ([#2805](https://github.com/maplibre/martin/pull/2805))

## [0.17.4](https://github.com/maplibre/martin/compare/mbtiles-v0.17.3...mbtiles-v0.17.4) - 2026-05-06

### Structured tracing fields

The `bindiff`, `metadata`, `transcoder`, `update`, and `validation` modules now emit `tracing` events with structured fields (`mbtiles.file`, `tile.coord`, `tile.id`, `metadata.name`, `metadata.compression`, `agg_tiles_hash`, `bindiff.inserted`, …) instead of interpolating values into the message text.
The `mbtiles` CLI output stays readable in the default formatter, but log scrapers that matched the old free-text format need to be updated to consume the new fields. ([#2778](https://github.com/maplibre/martin/pull/2778))

## [0.17.3](https://github.com/maplibre/martin/compare/mbtiles-v0.17.2...mbtiles-v0.17.3) - 2026-04-29

### Other

- *(mbtiles)* migrate from log/env_logger to tracing ([#2755](https://github.com/maplibre/martin/pull/2755))

## [0.17.2](https://github.com/maplibre/martin/compare/mbtiles-v0.17.1...mbtiles-v0.17.2) - 2026-04-29

### Other

- update Cargo.toml dependencies

## [0.17.1](https://github.com/maplibre/martin/compare/mbtiles-v0.17.0...mbtiles-v0.17.1) - 2026-04-28

### Added

- support `content_type` in PostgreSQL function source SQL comments for raster tiles ([#2671](https://github.com/maplibre/martin/pull/2671))

## [0.17.0](https://github.com/maplibre/martin/compare/mbtiles-v0.16.0...mbtiles-v0.17.0) - 2026-04-23

### Added

- *(mbtiles)* add --strict flag to use STRICT SQLite tables ([#2712](https://github.com/maplibre/martin/pull/2712))

## [0.16.0](https://github.com/maplibre/martin/compare/mbtiles-v0.15.4...mbtiles-v0.16.0) - 2026-04-18

### Added

- store compression type in the MBTiles metadata table ([#2618](https://github.com/maplibre/martin/pull/2618))
- *(mbtiles)* Add a transcoder API ([#2682](https://github.com/maplibre/martin/pull/2682))
- *(mbtiles)* Support planetilers' normalized schema ([#2681](https://github.com/maplibre/martin/pull/2681))

### Other

- Enable `clippy::unwrap_used` workspace lint ([#2670](https://github.com/maplibre/martin/pull/2670))
- hotpath based profiling integration ([#2663](https://github.com/maplibre/martin/pull/2663))
- impl the accept header ([#2703](https://github.com/maplibre/martin/pull/2703))

## [0.15.4](https://github.com/maplibre/martin/compare/mbtiles-v0.15.3...mbtiles-v0.15.4) - 2026-04-02

### Fixed

- typos ([#2651](https://github.com/maplibre/martin/pull/2651))

### Other

- Enable `clippy::use_self` at workspace level and resolve all violations ([#2645](https://github.com/maplibre/martin/pull/2645))

## [0.15.3](https://github.com/maplibre/martin/compare/mbtiles-v0.15.2...mbtiles-v0.15.3) - 2026-03-14

### Added

- *(srv)* resolve some compression TODOS which adds zstd support ([#2597](https://github.com/maplibre/martin/pull/2597))

### Fixed

- Accept any INT-containing type in MBTiles validation to be an integer ([#2560](https://github.com/maplibre/martin/pull/2560))

### Other

- rename the `webp.sql` fixture to `webp-no-primary.sql` ([#2564](https://github.com/maplibre/martin/pull/2564))
- More restrictive expects ([#2562](https://github.com/maplibre/martin/pull/2562))

## [0.15.2](https://github.com/maplibre/martin/compare/mbtiles-v0.15.1...mbtiles-v0.15.2) - 2026-02-11

### Other

- restrict `unused_trait_names` for trait imports ([#2542](https://github.com/maplibre/martin/pull/2542))

## [0.15.1](https://github.com/maplibre/martin/compare/mbtiles-v0.15.0...mbtiles-v0.15.1) - 2026-01-27

### Added

- add MLT decoding support ([#2512](https://github.com/maplibre/martin/pull/2512))
- migrate our `log` library to `tracing`. For practical use cases this does not have an effect, since we enable the `log` feature by default ([#2494](https://github.com/maplibre/martin/pull/2494))

### Other

- *(test)* unignore `diff_and_patch_bsdiff` test with unique SQLite database names ([#2480](https://github.com/maplibre/martin/pull/2480))
- *(test)* remove the prefix-ism around how files are named for binary diff copy and simplify their naming ([#2478](https://github.com/maplibre/martin/pull/2478))
- *(test)* add assertion messages what we are checking to the copy tests ([#2477](https://github.com/maplibre/martin/pull/2477))

## [0.15.0](https://github.com/maplibre/martin/compare/mbtiles-v0.14.3...mbtiles-v0.15.0) - 2026-01-03

### Added

Configurable output formats for `mbtiles summary`.
You can now control the output format using the `--format` option:
- `json-pretty` - multi-line, human-readable JSON
- `json` - compact JSON
- `text` - plain text (default)

Implemented in [#2447](https://github.com/maplibre/martin/pull/2447) by @nyurik.

### Fixed handling of empty MBTiles archives in `mbtiles meta-all`

The command now:
- Separates metadata from the detected tile format
- Treats missing metadata as an error when creating a source for compatibility
- Outputs `null` metadata when the archive is empty

Fixed in [#2448](https://github.com/maplibre/martin/pull/2448) by @nyurik.

### Other

- *(mbtiles)* Generate mbtiles dynamically from SQL files to increase debuggability and transparency ([#2380](https://github.com/maplibre/martin/pull/2380))
- update a variety of likely uncritical dependencies ([#2471](https://github.com/maplibre/martin/pull/2471))

## [0.14.3](https://github.com/maplibre/martin/compare/mbtiles-v0.14.2...mbtiles-v0.14.3) - 2025-12-11

### Other

- update Cargo.lock dependencies

## [0.14.2](https://github.com/maplibre/martin/compare/mbtiles-v0.14.1...mbtiles-v0.14.2) - 2025-11-07

### Fixed

- fix assertion ([#2340](https://github.com/maplibre/martin/pull/2340))

## [0.14.1](https://github.com/maplibre/martin/compare/mbtiles-v0.14.0...mbtiles-v0.14.1) - 2025-11-03

### Other

- *(mbtiles)* Improve/Extend a large part of the doc comments ([#2334](https://github.com/maplibre/martin/pull/2334))

## [0.14.0](https://github.com/maplibre/martin/compare/mbtiles-v0.13.1...mbtiles-v0.14.0) - 2025-10-27

### Other

- *(lints)* audit all allows, add reasons and remove unnecessary ones ([#2288](https://github.com/maplibre/martin/pull/2288))
- *(config)* [**breaking**] remove deprecated `MbtilesPool::new` ([#2294](https://github.com/maplibre/martin/pull/2294))
- *(lints)* migrate a few of our expects to unwraps ([#2284](https://github.com/maplibre/martin/pull/2284))
- *(lints)* apply `clippy::panic_in_result_fn` and `clippy::todo` as warnings ([#2283](https://github.com/maplibre/martin/pull/2283))
- *(mbtiles)* Generate mbtiles dynamically from SQL files to increase debuggability and transparency ([#1868](https://github.com/maplibre/martin/pull/1868))

## [0.13.1](https://github.com/maplibre/martin/compare/mbtiles-v0.13.0...mbtiles-v0.13.1) - 2025-09-28

### Other

- The previous `martin-0.19.1` release had another bug which prevented proper releasing which is now fixed ([#2262](https://github.com/maplibre/martin/pull/2262))
- update Cargo.lock dependencies

## [0.13.0](https://github.com/maplibre/martin/compare/mbtiles-v0.12.2...mbtiles-v0.13.0) - 2025-09-26

### Breaking Changes

- *(core)* More consistently use `#[non_exhaustive]` and `#[source]` in our public `thiserror` errors ([#2217](https://github.com/maplibre/martin/pull/2217))

### Added

- *(lib)* export `martin_tile_utils::{Tile, TileCoord}` publicly ([#2025](https://github.com/maplibre/martin/pull/2025))

### Other

- *(release)* improve release-plz config ([#2242](https://github.com/maplibre/martin/pull/2242))
- *(ci)* add cargo-sort to consistently sort our `Cargo.toml` ([#2020](https://github.com/maplibre/martin/pull/2020))
- fix clippy and other code style related issues ([#1904](https://github.com/maplibre/martin/pull/1904), [#1903](https://github.com/maplibre/martin/pull/1903), [#1909](https://github.com/maplibre/martin/pull/1909), [#2052](https://github.com/maplibre/martin/pull/2052), [#2233](https://github.com/maplibre/martin/pull/2233))
