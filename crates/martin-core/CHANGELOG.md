# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.20.2](https://github.com/maplibre/martin/compare/martin-core-v0.20.1...martin-core-v0.20.2) - 2027-01-02

### Added

- *(fonts)* serve font list at /font.json ([#4241](https://github.com/maplibre/martin/pull/4241))
- *(cog)* serve JPEG files with a mask as WebP ([#4230](https://github.com/maplibre/martin/pull/4230))
- *(postgres)* reload rotating client certificates for passwordless mTLS ([#4204](https://github.com/maplibre/martin/pull/4204))

### Fixed

- *(martin-core)* build Postgres TLS configs with an explicit rustls provider ([#4222](https://github.com/maplibre/martin/pull/4222))
- *(rendering)* nightly full builds compile again, on mln-rs 0.0.26 ([#4200](https://github.com/maplibre/martin/pull/4200))

### Other

- *(martin-core)* remove actix-web from runtime dependencies ([#4217](https://github.com/maplibre/martin/pull/4217))

## [0.20.1](https://github.com/maplibre/martin/compare/martin-core-v0.20.0...martin-core-v0.20.1) - 2026-12-07

### Other

- update Cargo.toml dependencies

## [0.20.0](https://github.com/maplibre/martin/compare/martin-core-v0.19.0...martin-core-v0.20.0) - 2026-12-02

### Added

- *(contour)* smooth traced lines with an elevation blur and Chaikin passes ([#4151](https://github.com/maplibre/martin/pull/4151))
- *(contour)* narrow the default interval past z12 to 20 m and 10 m ([#4150](https://github.com/maplibre/martin/pull/4150))
- *(catalog)* report rendering limits and optional endpoints in settings ([#4147](https://github.com/maplibre/martin/pull/4147))

### Fixed

- *(deps)* update rust crate mlt-core to 0.25.0 ([#4161](https://github.com/maplibre/martin/pull/4161))

### Other

- *(contour)* trace all thresholds in one pass ([#4155](https://github.com/maplibre/martin/pull/4155))
- *(postgres)* skip the 30 s of retries against an unreachable database ([#4157](https://github.com/maplibre/martin/pull/4157))
- *(windows)* render the whole suite through OpenGL in pull requests ([#4158](https://github.com/maplibre/martin/pull/4158))
- *(lint)* turn on needless_raw_strings and map_with_unused_argument_over_ranges ([#4135](https://github.com/maplibre/martin/pull/4135))
- *(lint)* every lint suppression now include an expect-reason ([#4136](https://github.com/maplibre/martin/pull/4136))

## [0.19.0](https://github.com/maplibre/martin/compare/martin-core-v0.18.0...martin-core-v0.19.0) - 2026-11-29

### Added

- *(rendering)* render styles on macOS and Windows ([#4096](https://github.com/maplibre/martin/pull/4096))
- *(cli)* add `martin health` ([#4087](https://github.com/maplibre/martin/pull/4087))
- *(rendering)* [**breaking**] render through mln-rs instead of maplibre-native-ffi ([#3951](https://github.com/maplibre/martin/pull/3951))
- *(core)* intern source names and alias sets as 4-byte ids ([#4077](https://github.com/maplibre/martin/pull/4077))

### Fixed

- *(cache)* weigh cache entries by the memory they use, not just the payload ([#4075](https://github.com/maplibre/martin/pull/4075))

### Other

- replace panicking calls with errors and slice patterns ([#4131](https://github.com/maplibre/martin/pull/4131))
- *(deps)* update mln-rs to 0.0.18 ([#4094](https://github.com/maplibre/martin/pull/4094))
- *(cache)* key fonts and sprites by interned ids, resolved before keying ([#4079](https://github.com/maplibre/martin/pull/4079))
- *(cache)* key tiles by interned source ids instead of names ([#4078](https://github.com/maplibre/martin/pull/4078))
- *(cache)* key tiles by a packed 8-byte coordinate ([#4076](https://github.com/maplibre/martin/pull/4076))
- *(nightly)* ship `--format mlt2` in the nightlies and update mlt-core to 0.24.0 ([#4073](https://github.com/maplibre/martin/pull/4073))

## [0.18.0](https://github.com/maplibre/martin/compare/martin-core-v0.17.0...martin-core-v0.18.0) - 2026-11-25

### Breaking changes

- `last_modified_at` of `CatalogSourceEntry`, `CatalogFontEntry`, `CatalogSpriteEntry` and `CatalogStyleEntry` is a `jiff::Timestamp` (jiff 1) instead of `chrono::DateTime<Utc>`, and martin-core no longer depends on chrono ([#4055](https://github.com/maplibre/martin/pull/4055), [#4062](https://github.com/maplibre/martin/pull/4062))
- Rendering goes through `maplibre-native-ffi`: `StaticImage` is an `image::RgbaImage`, and the `StyleError` variants changed ([#3849](https://github.com/maplibre/martin/pull/3849))
- `RenderPools::new` and `StyleSources::enable_rendering` take the number of renderers each static worker keeps ([#4006](https://github.com/maplibre/martin/pull/4006))

### Added

- Render workers prefer requests for a renderer they already hold ([#4006](https://github.com/maplibre/martin/pull/4006))
- Contour tiles beyond a variable-depth source's depth are traced from their nearest ancestor ([#3989](https://github.com/maplibre/martin/pull/3989))
- A `render-tileserver` example serving rendered tiles ([#4043](https://github.com/maplibre/martin/pull/4043))

### Fixed

- GeoJSON sources keep polygons that clipping and snapping turned inside out ([#4011](https://github.com/maplibre/martin/pull/4011))

## [0.17.0](https://github.com/maplibre/martin/compare/martin-core-v0.16.0...martin-core-v0.17.0) - 2026-11-11

### Added

- *(generate)* add the `merge_polygons` per-tile operation ([#3907](https://github.com/maplibre/martin/pull/3907))
- *(generate)* add the `thinning` per-tile operation with `method: grid` ([#3903](https://github.com/maplibre/martin/pull/3903))
- *(cp)* show stages and busy threads while `--mode bulk` runs ([#3911](https://github.com/maplibre/martin/pull/3911))
- [**breaking**] Duckdb secret enhancement ([#3872](https://github.com/maplibre/martin/pull/3872))

### Fixed

- *(pmtiles)* catch an archive renamed over a source as it opens ([#3897](https://github.com/maplibre/martin/pull/3897))
- *(pmtiles)* serve archives bigger than memory without the 2.0 slowdown ([#3858](https://github.com/maplibre/martin/pull/3858))
- fmt ([#3892](https://github.com/maplibre/martin/pull/3892))

### Other

- *(pmtiles)* let pmtiles 0.28 check local archives for changes ([#3900](https://github.com/maplibre/martin/pull/3900))

## [0.16.0](https://github.com/maplibre/martin/compare/martin-core-v0.15.0...martin-core-v0.16.0) - 2026-11-04

### Added

- *(mbtiles)* [**breaking**] warn instead of failing on a missing unique tile index ([#3871](https://github.com/maplibre/martin/pull/3871))

### Other

- *(deps)* update rust crate pmtiles to 0.26.0 ([#3879](https://github.com/maplibre/martin/pull/3879))
- *(deps)* replace enum-display and derive-debug, both still on syn 1 ([#3854](https://github.com/maplibre/martin/pull/3854))

## [0.15.0](https://github.com/maplibre/martin/compare/martin-core-v0.14.0...martin-core-v0.15.0) - 2026-10-29

### Added

- *(cog)* open STAC API searches in the Python bindings ([#3828](https://github.com/maplibre/martin/pull/3828))
- *(cog)* re-encode COG tiles as a configured format, quality and background ([#3822](https://github.com/maplibre/martin/pull/3822))
- *(ogcapi)* serve the dataset and style maps as map tilesets ([#3806](https://github.com/maplibre/martin/pull/3806))
- *(ogcapi)* serve raster collections as maps ([#3803](https://github.com/maplibre/martin/pull/3803))
- *(cog)* serve the COGs a gdaltindex tile index lists ([#3820](https://github.com/maplibre/martin/pull/3820))
- *(cog)* serve the imagery a STAC API finds for each tile ([#3815](https://github.com/maplibre/martin/pull/3815))
- *(rendering)* [**breaking**] lossy WebP and a configurable WebP/JPEG quality for rendered images ([#3813](https://github.com/maplibre/martin/pull/3813))
- *(martin)* review `martin test generate` cases in the terminal ([#3688](https://github.com/maplibre/martin/pull/3688))

### Fixed

- *(rendering)* do not reuse a static renderer for a nearby pixel ratio ([#3753](https://github.com/maplibre/martin/pull/3753))
- *(core)* sources no longer advertise zooms above 30 in their TileJSON ([#3772](https://github.com/maplibre/martin/pull/3772))

### Other

- *(cog)* move the tile index and STAC index into cog-tiles ([#3826](https://github.com/maplibre/martin/pull/3826))
- *(deps)* bump oxipng to 10.2.1 so the release PR's sprite test passes ([#3797](https://github.com/maplibre/martin/pull/3797))
- *(deps)* bump spreet to 0.14, dropping the unmaintained ttf-parser and rustybuzz ([#3781](https://github.com/maplibre/martin/pull/3781))

## [0.14.0](https://github.com/maplibre/martin/compare/martin-core-v0.13.0...martin-core-v0.14.0) - 2026-10-22

### Added

- *(pg)* apply layer `where` in the table query ([#3661](https://github.com/maplibre/martin/pull/3661))
- *(pg)* apply layer `geometry` in the table query ([#3660](https://github.com/maplibre/martin/pull/3660))
- *(pg)* prefetch blocks of engine-served tiles into the tile cache ([#3633](https://github.com/maplibre/martin/pull/3633))
- *(pg)* serve table sources with `layers` through Martin's engine ([#3632](https://github.com/maplibre/martin/pull/3632))
- *(cog)* stabilize COG sources as the default `cog` feature ([#3626](https://github.com/maplibre/martin/pull/3626))
- *(cog)* add mosaic COG sources ([#3621](https://github.com/maplibre/martin/pull/3621))
- *(cog)* add the cog-tiles crate and serve COGs with it ([#3620](https://github.com/maplibre/martin/pull/3620))
- *(rendering)* configurable size of MapLibre Native's ambient cache ([#3609](https://github.com/maplibre/martin/pull/3609))
- *(tilegen)* compiled CEL expressions over feature props ([#3556](https://github.com/maplibre/martin/pull/3556))
- *(tilegen)* render polygons with edge pieces and fill ranges ([#3515](https://github.com/maplibre/martin/pull/3515))
- *(generate)* Postgres FeatureSource with partitioned whole-table scans ([#3513](https://github.com/maplibre/martin/pull/3513))
- *(tilegen)* plan tables into layers, FeatureSource and end-to-end generate() ([#3554](https://github.com/maplibre/martin/pull/3554))
- *(tilegen)* render points and lines into per-zoom tile pieces ([#3512](https://github.com/maplibre/martin/pull/3512))
- *(tilegen)* add martin-tilegen crate with tile order, sort key and external sort ([#3510](https://github.com/maplibre/martin/pull/3510))
- *(postgres)* [**breaking**] require PostgreSQL 15 ([#3563](https://github.com/maplibre/martin/pull/3563))

### Fixed

- *(ci)* check out geojson snapshots with LF and break the tilegen/core dev-dep cycle ([#3670](https://github.com/maplibre/martin/pull/3670))
- *(pg)* read half a grid unit past the buffer when serving layers ([#3658](https://github.com/maplibre/martin/pull/3658))
- *(pg)* cap engine prefetch at 16 tiles per side and require layers ([#3651](https://github.com/maplibre/martin/pull/3651))
- *(generate)* signals, encodings, discovery warnings and scan timeouts ([#3606](https://github.com/maplibre/martin/pull/3606))

### Other

- *(deps)* update mlt-core to 0.22.0 ([#3712](https://github.com/maplibre/martin/pull/3712))
- *(tilegen)* keep scanned text properties in the batch's byte arena ([#3682](https://github.com/maplibre/martin/pull/3682))
- import local items via `crate::` paths ([#3667](https://github.com/maplibre/martin/pull/3667))
- format Rust code at 120 columns ([#3673](https://github.com/maplibre/martin/pull/3673))
- *(generate)* read PostgreSQL tables over ctid ranges on several connections ([#3643](https://github.com/maplibre/martin/pull/3643))
- *(tilegen)* move the reader contract back into martin-tilegen ([#3630](https://github.com/maplibre/martin/pull/3630))
- drop redundant clones and tighten a lock guard found by clippy nursery ([#3625](https://github.com/maplibre/martin/pull/3625))
- *(tilegen)* move the layer interpreter into the plan ([#3613](https://github.com/maplibre/martin/pull/3613))
- structured log fields and DAMP e2e tests ([#3602](https://github.com/maplibre/martin/pull/3602))
- *(tilegen)* bound the pipeline by queue size, bump mlt-core to 0.20.2 and use its prop types ([#3579](https://github.com/maplibre/martin/pull/3579))

## [0.13.0](https://github.com/maplibre/martin/compare/martin-core-v0.12.2...martin-core-v0.13.0) - 2026-10-09

### Added

- *(pmtiles)* tag object store log lines with the source id ([#3502](https://github.com/maplibre/martin/pull/3502))
- [**breaking**] require x86-64-v3 CPU ([#3464](https://github.com/maplibre/martin/pull/3464))
- [**breaking**] merge cargo features and make mlt always-on ([#3466](https://github.com/maplibre/martin/pull/3466))
- *(rendering)* configurable tile size (256 or 512 px) ([#3457](https://github.com/maplibre/martin/pull/3457))
- *(rendering)* keep several renderers per worker ([#3454](https://github.com/maplibre/martin/pull/3454))
- *(rendering)* serve @{n}x pixel ratios on rendered tiles ([#3453](https://github.com/maplibre/martin/pull/3453))
- *(rendering)* [**breaking**] serve rendered PNGs as indexed (palette) images ([#3456](https://github.com/maplibre/martin/pull/3456))

### Fixed

- *(fonts)* draw a font stack's shared characters from its first font ([#3524](https://github.com/maplibre/martin/pull/3524))
- fmt/lint ([#3491](https://github.com/maplibre/martin/pull/3491))
- *(pmtiles)* don't crash when a served archive is rewritten in place ([#3487](https://github.com/maplibre/martin/pull/3487))
- *(pmtiles)* reload a remote source whose leaf directories moved ([#3450](https://github.com/maplibre/martin/pull/3450))

### Other

- *(cache)* stop recompressing composite tiles on every request ([#3523](https://github.com/maplibre/martin/pull/3523))
- *(deps)* update rust crate mlt-core to 0.19.0 ([#3483](https://github.com/maplibre/martin/pull/3483))
- *(cog)* read local tiles without reopening the file ([#3477](https://github.com/maplibre/martin/pull/3477))
- *(fonts)* serve cached glyph ranges without compressing them again ([#3472](https://github.com/maplibre/martin/pull/3472))

## [0.12.2](https://github.com/maplibre/martin/compare/martin-core-v0.12.1...martin-core-v0.12.2) - 2026-10-01

> [!IMPORTANT]
> This release contains the fix for https://github.com/maplibre/martin/security/advisories/GHSA-5xxm-54w8-h85j
> Which is an fairly trivial DOS attack IF your operating system has out of date dependencies.

### Fixed

- clippy issues ([#3442](https://github.com/maplibre/martin/pull/3442))

## [0.12.1](https://github.com/maplibre/martin/compare/martin-core-v0.12.0...martin-core-v0.12.1) - 2026-09-30

### Other

- *(pmtiles)* stop formatting the file's version on every read ([#3428](https://github.com/maplibre/martin/pull/3428))
- *(deps)* update rust crate mlt-core to 0.16.0 ([#3418](https://github.com/maplibre/martin/pull/3418))

## [0.12.0](https://github.com/maplibre/martin/compare/martin-core-v0.11.2...martin-core-v0.12.0) - 2026-09-29

### Added

- *(cp)* encode MLT from PostgreSQL rows ([#3358](https://github.com/maplibre/martin/pull/3358))
- serve sources on tile grids other than Web Mercator ([#3261](https://github.com/maplibre/martin/pull/3261))
- *(rendering)* mark server-side style rendering as stable ([#3354](https://github.com/maplibre/martin/pull/3354))
- [**breaking**] merge `martin-cp` into `martin` as the `cp` subcommand ([#3327](https://github.com/maplibre/martin/pull/3327))

### Fixed

- *(rendering)* rebuild a render worker after a panic instead of losing it ([#3375](https://github.com/maplibre/martin/pull/3375))
- *(postgres)* skip a table PostGIS cannot convert to its tile grid ([#3360](https://github.com/maplibre/martin/pull/3360))
- oversized tiles in contour ([#3292](https://github.com/maplibre/martin/pull/3292))

### Other

- *(pmtiles)* share cached directories instead of copying them ([#3402](https://github.com/maplibre/martin/pull/3402))
- *(postgres)* [**breaking**] discover tables while PostGIS loads ([#3400](https://github.com/maplibre/martin/pull/3400))
- split AnySource into a two-layer enum ([#3387](https://github.com/maplibre/martin/pull/3387))
- *(duckdb)* lint the feature and clarify CLI usage ([#3381](https://github.com/maplibre/martin/pull/3381))
- *(martin-core)* [**breaking**] mark CatalogSourceEntry as non-exhaustive ([#3378](https://github.com/maplibre/martin/pull/3378))
- dispatch tile sources through a closed AnySource enum ([#3362](https://github.com/maplibre/martin/pull/3362))
- stop deep-cloning the source on every tile request ([#3359](https://github.com/maplibre/martin/pull/3359))
- publish the changelog as its own page ([#3347](https://github.com/maplibre/martin/pull/3347))
- *(postgres)* cover the TLS verifiers with an in-process handshake ([#3318](https://github.com/maplibre/martin/pull/3318))
- *(unstable-cog)* cover the requirements a COG has to meet ([#3300](https://github.com/maplibre/martin/pull/3300))
- refactor the caching subsystem with less cloning ([#3294](https://github.com/maplibre/martin/pull/3294))
- *(pmtiles)* read local files in place instead of through object_store ([#3293](https://github.com/maplibre/martin/pull/3293))
- reduce public API of `TileCoord` ([#3290](https://github.com/maplibre/martin/pull/3290))
- Change to Box<str> where no resizing is necessary ([#3289](https://github.com/maplibre/martin/pull/3289))
- migrate the test suite to integration tests ([#3288](https://github.com/maplibre/martin/pull/3288))
- fix a few clippy lints findings ([#3273](https://github.com/maplibre/martin/pull/3273))

## [0.11.2](https://github.com/maplibre/martin/compare/martin-core-v0.11.1...martin-core-v0.11.2) - 2026-09-06

### Added

- *(cog)* stream configured remote objects ([#3266](https://github.com/maplibre/martin/pull/3266))
- *(postgres)* add a CQL2 filter to table sources ([#3238](https://github.com/maplibre/martin/pull/3238))
- *(postgres)* publish every overload of a function ([#3243](https://github.com/maplibre/martin/pull/3243))
- *(postgres)* serve gzip-compressed tiles returned by functions ([#3236](https://github.com/maplibre/martin/pull/3236))
- *(mbtiles)* warn when a served file has no tile index ([#3234](https://github.com/maplibre/martin/pull/3234))
- *(postgres)* retry the first database connection at startup ([#3231](https://github.com/maplibre/martin/pull/3231))
- *(postgres)* serve a function's key column as the tile ETag ([#3219](https://github.com/maplibre/martin/pull/3219))
- *(sprites)* add sprite aliases ([#3220](https://github.com/maplibre/martin/pull/3220))
- *(fonts)* add font aliases (named font stacks) ([#3210](https://github.com/maplibre/martin/pull/3210))
- *(cache)* cache tiles in the encoding the client receives ([#3211](https://github.com/maplibre/martin/pull/3211))
- *(martin-cp)* skip the tiles below an empty tile ([#3208](https://github.com/maplibre/martin/pull/3208))

### Other

- fix clippy lints ([#3272](https://github.com/maplibre/martin/pull/3272))
- make the Windows-only unit test job pass again ([#3269](https://github.com/maplibre/martin/pull/3269))
- *(duckdb)* prune GeoParquet row groups with the file's covering bbox ([#3215](https://github.com/maplibre/martin/pull/3215))
- *(cache)* the zoom default is overridable per source, not per source type ([#3198](https://github.com/maplibre/martin/pull/3198))

## [0.11.1](https://github.com/maplibre/martin/compare/martin-core-v0.11.0...martin-core-v0.11.1) - 2026-08-31

### Added

- add contour processing ([#3183](https://github.com/maplibre/martin/pull/3183))
- jxl support ([#3181](https://github.com/maplibre/martin/pull/3181))

### Fixed

- *(catalog)* serialize the catalog in a stable key order ([#3189](https://github.com/maplibre/martin/pull/3189))

### Other

- implement hillshade-postprocessing ([#3180](https://github.com/maplibre/martin/pull/3180))
- minor test cleanup ([#3179](https://github.com/maplibre/martin/pull/3179))
- *(clippy)* warn on wildcard_enum_match_arm ([#3168](https://github.com/maplibre/martin/pull/3168))
- *(tests)* use assert_matches! instead of assert!(matches!(..)) ([#3166](https://github.com/maplibre/martin/pull/3166))
- *(errors)* split MartinError into different error types ([#3162](https://github.com/maplibre/martin/pull/3162))
- *(cache)* fix some CI flakes by widening font + sprite cache expiry margins ([#3146](https://github.com/maplibre/martin/pull/3146))
- adopt clippy 1.98 ([#3137](https://github.com/maplibre/martin/pull/3137))
- fix fmt ([#3135](https://github.com/maplibre/martin/pull/3135))
- *(test)* migrate the save-config e2e tests to rust and retire tests/test.sh ([#3105](https://github.com/maplibre/martin/pull/3105))

## [0.11.0](https://github.com/maplibre/martin/compare/martin-core-v0.10.0...martin-core-v0.11.0) - 2026-08-17

### Security

- **Repeated sprite ids let a single request amplify into unbounded rasterization work** ([GHSA-5x5g-6p4c-jqfh](https://github.com/maplibre/martin/security/advisories/GHSA-5x5g-6p4c-jqfh), medium severity). The sprite cache rasterized and cached one SVG per id in a request's id list, with no cap on id count and no deduplication, so repeating a single valid id let an unauthenticated client multiply rasterization work at a ratio of its own choosing. Fixed by capping ids per request, deduplicating before doing the work, normalizing the cache key, and bounding rasterization concurrency. Done in [#3123](https://github.com/maplibre/martin/pull/3123).

### Added

- e2e local geoparquet wiring via duckdb ([#3054](https://github.com/maplibre/martin/pull/3054))

### Fixed

- *(geojson)* advertise vector_layers in TileJSON ([#3082](https://github.com/maplibre/martin/pull/3082))

### Other

- move the remaining rendering tests to e2e and drop mitmproxy ([#3104](https://github.com/maplibre/martin/pull/3104))
- enable additional clippy restriction lints ([#3095](https://github.com/maplibre/martin/pull/3095))

## [0.10.0](https://github.com/maplibre/martin/compare/martin-core-v0.9.0...martin-core-v0.10.0) - 2026-07-25

### Added

- propagate cancellation to postgres #2646 ([#2901](https://github.com/maplibre/martin/pull/2901))

### Fixed

- Allow connecting to prerelease PostgreSQL versions ([#3024](https://github.com/maplibre/martin/pull/3024))
- *(postgres)* honor sslmode=verify-ca by skipping only the hostname check ([#2987](https://github.com/maplibre/martin/pull/2987))

### Other

- use re-exported mvt from mlt ([#3037](https://github.com/maplibre/martin/pull/3037))
- update fast-mvt and other deps ([#3028](https://github.com/maplibre/martin/pull/3028))
- update sqlite queries ([#3003](https://github.com/maplibre/martin/pull/3003))
- address feedback from fast-mvt migration ([#2993](https://github.com/maplibre/martin/pull/2993))
- migrate geozero to fast-mvt, make duckdb non-dflt ([#2991](https://github.com/maplibre/martin/pull/2991))
- fix clippy lints for 1.97 release ([#2989](https://github.com/maplibre/martin/pull/2989))
- run `just fmt` ([#2981](https://github.com/maplibre/martin/pull/2981))

## [0.9.0](https://github.com/maplibre/martin/compare/martin-core-v0.8.0...martin-core-v0.9.0) - 2026-07-07

### Added

- *(geojson)* serve MVT tiles from a GeoJSON file ([#2538](https://github.com/maplibre/martin/pull/2538))
- *(geojson)* add GeoJSON tile source to martin-core ([#2925](https://github.com/maplibre/martin/pull/2925))
- *(martin-core)* add static map overlay rendering engine ([#2922](https://github.com/maplibre/martin/pull/2922))
- *(martin-core)* add Transport::from_string_headers ([#2913](https://github.com/maplibre/martin/pull/2913))
- *(martin-core)* passthrough tile source ([#2908](https://github.com/maplibre/martin/pull/2908))

### Fixed

- *(postgres)* redact password in BadConnectionString error ([#2944](https://github.com/maplibre/martin/pull/2944))

### Other

- disable uv CI cache and drop unused image/utoipa-actix-web deps ([#2963](https://github.com/maplibre/martin/pull/2963))
- *(martin-core)* derive font extensions from FontFormat via strum ([#2921](https://github.com/maplibre/martin/pull/2921))
- duckdb bounds refactor and sql utils ([#2902](https://github.com/maplibre/martin/pull/2902))
- fmt imports ([#2903](https://github.com/maplibre/martin/pull/2903))

## [0.8.0](https://github.com/maplibre/martin/compare/martin-core-v0.7.0...martin-core-v0.8.0) - 2026-06-16

### Added

- duckdb-source implementation at martin-core ([#2831](https://github.com/maplibre/martin/pull/2831))
- static rendering core ([#2804](https://github.com/maplibre/martin/pull/2804))
- make the MLN renderer multi threaded ([#2826](https://github.com/maplibre/martin/pull/2826))

### Fixed

- *(unstable-cog)* Allow for 0.1% (up to 3m of error at z0) in COGs from a matching zoom level in WebMercatorQuad ([#2878](https://github.com/maplibre/martin/pull/2878))
- *(martin)* reject invalid scale and inverted bbox in static rendering ([#2830](https://github.com/maplibre/martin/pull/2830))
- ignore ignored directory for sprite resolution ([#2815](https://github.com/maplibre/martin/pull/2815))

### Other

- update to maplibre_native@8.1 ([#2859](https://github.com/maplibre/martin/pull/2859))
- make sure that error types with multiple identical types have names ([#2832](https://github.com/maplibre/martin/pull/2832))
- cache render fixtures ([#2828](https://github.com/maplibre/martin/pull/2828))

## [0.7.0](https://github.com/maplibre/martin/compare/martin-core-v0.6.0...martin-core-v0.7.0) - 2026-05-19

### Other

- share code across the resource caches ([#2810](https://github.com/maplibre/martin/pull/2810))

## [0.6.0](https://github.com/maplibre/martin/compare/martin-core-v0.5.4...martin-core-v0.6.0) - 2026-05-16

### Added

- add if rendering is active to the catalog ([#2795](https://github.com/maplibre/martin/pull/2795))
- *(ui)* generate `types.gen.ts` from OpenAPI and adopt openapi-fetch ([#2797](https://github.com/maplibre/martin/pull/2797))

### Fixed

- *(sprites)* warn early and explain `.svg`-only requirement ([#2793](https://github.com/maplibre/martin/pull/2793))

### Other

- apply more restrictions to our code and make sure that unused variables are handled for MLT ([#2808](https://github.com/maplibre/martin/pull/2808))
- various minor docs improvements ([#2807](https://github.com/maplibre/martin/pull/2807))
- fix all m-dashes to use regular dashes ([#2805](https://github.com/maplibre/martin/pull/2805))

## [0.5.4](https://github.com/maplibre/martin/compare/martin-core-v0.5.3...martin-core-v0.5.4) - 2026-05-06

### Structured tracing fields

The `fonts`, `sprites`, and `styles` resource modules now emit `tracing` events with structured fields (e.g. `font.name`, `font.glyph_count`, `sprite.path.kept`, `style.path.dropped`) instead of interpolated strings.
Crates configuring a `tracing-subscriber` will pick the new fields up automatically - particularly useful with JSON formatters.
The human-readable message text was shortened in the process, so any downstream log-scraper regex that matched the previous free-text messages needs to be updated. ([#2777](https://github.com/maplibre/martin/pull/2777))

### Other

- *(deps)* Replace the dev-only `pixelmatch` dependency with `image-compare` for style-rendering tests; the public API is unchanged ([#2780](https://github.com/maplibre/martin/pull/2780)).

## [0.5.3](https://github.com/maplibre/martin/compare/martin-core-v0.5.2...martin-core-v0.5.3) - 2026-04-29

### Added

- add #[tracing::instrument] to hot-path entry points ([#2759](https://github.com/maplibre/martin/pull/2759))

## [0.5.2](https://github.com/maplibre/martin/compare/martin-core-v0.5.1...martin-core-v0.5.2) - 2026-04-29

### Other

- update Cargo.toml dependencies

## [0.5.1](https://github.com/maplibre/martin/compare/martin-core-v0.5.0...martin-core-v0.5.1) - 2026-04-28

### Other

- update Cargo.toml dependencies

## [0.5.0](https://github.com/maplibre/martin/compare/martin-core-v0.4.0...martin-core-v0.5.0) - 2026-04-23

### Other

- Stabilize PMTiles directory cache TTL/TTI tests under scheduler jitter ([#2725](https://github.com/maplibre/martin/pull/2725))
- add retries when starting PostGIS testcontainers ([#2724](https://github.com/maplibre/martin/pull/2724))
- Stabilize flaky ttl_evicts_even_with_frequent_access test in tiles_test ([#2715](https://github.com/maplibre/martin/pull/2715))

## [0.4.0](https://github.com/maplibre/martin/compare/martin-core-v0.3.2...martin-core-v0.4.0) - 2026-04-18

### Added

- store compression type in the MBTiles metadata table ([#2618](https://github.com/maplibre/martin/pull/2618))
- *(mbtiles)* Add a transcoder API ([#2682](https://github.com/maplibre/martin/pull/2682))
- make internal cache expiry configurable ([#2691](https://github.com/maplibre/martin/pull/2691))
- support per-source cache zoom level ([#2673](https://github.com/maplibre/martin/pull/2673))

### Other

- impl the accept header ([#2703](https://github.com/maplibre/martin/pull/2703))
- Use moka entry API for deduplicating cache inserts + retrievals ([#2688](https://github.com/maplibre/martin/pull/2688))
- add a formatting restriction when something should be an import vs path ([#2685](https://github.com/maplibre/martin/pull/2685))
- introduce `TileSourceManager` and `ReloadAdvisory` ([#2661](https://github.com/maplibre/martin/pull/2661))
- Enable `clippy::unwrap_used` workspace lint ([#2670](https://github.com/maplibre/martin/pull/2670))
- make sure our unit tests run under macos too ([#2648](https://github.com/maplibre/martin/pull/2648))
- hotpath based profiling integration ([#2663](https://github.com/maplibre/martin/pull/2663))

## [0.3.2](https://github.com/maplibre/martin/compare/martin-core-v0.3.1...martin-core-v0.3.2) - 2026-04-02

### Fixed

- typos ([#2651](https://github.com/maplibre/martin/pull/2651))

### Other

- Enable `clippy::use_self` at workspace level and resolve all violations ([#2645](https://github.com/maplibre/martin/pull/2645))

## [0.3.1](https://github.com/maplibre/martin/compare/martin-core-v0.3.0...martin-core-v0.3.1) - 2026-03-14

### Added

- Add retry mechanism on locked/busy mbtiles files ([#2572](https://github.com/maplibre/martin/pull/2572))

### Other

- More restrictive expects ([#2562](https://github.com/maplibre/martin/pull/2562))
- feature-gate PostgreSQL tests to remove external dependencies from `cargo test` ([#2558](https://github.com/maplibre/martin/pull/2558))

## [0.3.0](https://github.com/maplibre/martin/compare/martin-core-v0.2.6...martin-core-v0.3.0) - 2026-02-11

### Added

- *(unstable-cog)* Change tile path semantics for COG sources to match other sources, expose COG bounds, center and tileSize in TileJSON ([#2510](https://github.com/maplibre/martin/pull/2510))

### Other

- *(martin-core)* [**breaking**] remove the configuration from the martin-core crate ([#2521](https://github.com/maplibre/martin/pull/2521))
- restrict `unused_trait_names` for trait imports ([#2542](https://github.com/maplibre/martin/pull/2542))

## [0.2.6](https://github.com/maplibre/martin/compare/martin-core-v0.2.5...martin-core-v0.2.6) - 2026-01-27

### Added

- migrate our log library to tracing ([#2494](https://github.com/maplibre/martin/pull/2494), [#2500](https://github.com/maplibre/martin/pull/2500))
- *(martin-core)* Allow glyph ranges more than 0xFFFF ([#2438](https://github.com/maplibre/martin/pull/2438))

### Fixed

- *(perf)* Remove FontSources.masks as constructing it was consuming large amounts of memory and some startup time even when no font sources were set ([#2519](https://github.com/maplibre/martin/pull/2519))
- improve error message if no SVG sprite files are present ([#2516](https://github.com/maplibre/martin/pull/2516))

### Other

- *(deps)* `cargo-shear` out unused dependencies ([#2497](https://github.com/maplibre/martin/pull/2497))

## [0.2.5](https://github.com/maplibre/martin/compare/martin-core-v0.2.4...martin-core-v0.2.5) - 2026-01-03

- *(deps)* bump spreet to fix Scale SDF buffer and radius by pixel ratio leading to weird artifacts when using retina sdf sprites ([#2458](https://github.com/maplibre/martin/pull/2458))
- *(pmtiles)* add pmtiles test in `martin-core` ([#2443](https://github.com/maplibre/martin/pull/2443))

## [0.2.4](https://github.com/maplibre/martin/compare/martin-core-v0.2.3...martin-core-v0.2.4) - 2025-12-11

### Added

- *(martin-core)* add an pmtiles example ([#2370](https://github.com/maplibre/martin/pull/2370))

## [0.2.3](https://github.com/maplibre/martin/compare/martin-core-v0.2.2...martin-core-v0.2.3) - 2025-11-18

A recent release of pmtiles had a breaking change.
This release migrates to the new usage.

## [0.2.2](https://github.com/maplibre/martin/compare/martin-core-v0.2.1...martin-core-v0.2.2) - 2025-11-07

### Other

- updated the following local packages: martin-tile-utils, mbtiles

## [0.2.1](https://github.com/maplibre/martin/compare/martin-core-v0.2.0...martin-core-v0.2.1) - 2025-11-03

### Other

- updated the following local packages: mbtiles

## [0.2.0](https://github.com/maplibre/martin/compare/martin-core-v0.1.3...martin-core-v0.2.0) - 2025-10-27

### Added

- unstable style rendering ([#2306](https://github.com/maplibre/martin/pull/2306))
- *(cache)* implement sprite caching ([#2295](https://github.com/maplibre/martin/pull/2295))
- add font caching ([#2304](https://github.com/maplibre/martin/pull/2304))
- *(cache)* [**breaking**] split the cache configuration of tiles and pmtiles directories ([#2303](https://github.com/maplibre/martin/pull/2303))
- *(core)* enable overriding of the automatic hashing for source traits ([#2293](https://github.com/maplibre/martin/pull/2293))
- *(pmtiles)* [**breaking**] change pmtiles to base the implementation on `object_storage` instead ([#2251](https://github.com/maplibre/martin/pull/2251))

### Fixed

- *(cog)* [**breaking**] rename `cog` feature to `unstable-cog` ([#2285](https://github.com/maplibre/martin/pull/2285))

### Other

- *(lints)* audit all allows, add reasons and remove unnecessary ones ([#2288](https://github.com/maplibre/martin/pull/2288))
- *(core)* add a `_tiles` feature  to simplify our feature configuration ([#2296](https://github.com/maplibre/martin/pull/2296))
- move `MainCache` to be a `TileCache` ([#2297](https://github.com/maplibre/martin/pull/2297))
- *(lints)* migrate a few of our expects to unwraps ([#2284](https://github.com/maplibre/martin/pull/2284))

## [0.1.3](https://github.com/maplibre/martin/compare/martin-core-v0.1.2...martin-core-v0.1.3) - 2025-10-01

### Added

- `Source::get_version` which returns the version of pmtiles sources allowing for better caching in some circumstances ([#2198](https://github.com/maplibre/martin/pull/2198))

### Other

- release ([#2265](https://github.com/maplibre/martin/pull/2265))

## [0.1.2](https://github.com/maplibre/martin/compare/martin-core-v0.1.1...martin-core-v0.1.2) - 2025-09-28

### Other

- The previous `martin-0.19.1` release had another bug which prevented proper releasing which is now fixed ([#2262](https://github.com/maplibre/martin/pull/2262))
- updated the following local packages: mbtiles

## [0.1.1](https://github.com/maplibre/martin/compare/martin-core-v0.1.0...martin-core-v0.1.1) - 2025-09-27

- fix release not working for some packages due to outdated dependency definitions
- update documentation to reflect the features better

## [0.1.0](https://github.com/maplibre/martin/releases/tag/martin-core-v0.1.0) - 2025-09-26

This marks the v0.1 release, where we moved over the largest part of the previous `martin` crate.
The motivation for this split is mostly to be able to not couple the SemVer promise for `martin` and `martin-core`, i.e. just because something gets refactored in `martin`, `martin-core` has a breaking release without breakage.

### Other

- *(release)* bump pmtiles ([#2232](https://github.com/maplibre/martin/pull/2232))
- *(core)* remove the last bit of the onetime use utils ([#2227](https://github.com/maplibre/martin/pull/2227))
- *(ci)* Split tests and lints in CI ([#2225](https://github.com/maplibre/martin/pull/2225))
- *(core)* be consistent in Postgres naming ([#2215](https://github.com/maplibre/martin/pull/2215))
- *(core)* more consistently use `#[non_exhaustive]` and `#[source]` in our public `thiserror` errors ([#2217](https://github.com/maplibre/martin/pull/2217))
- *(core)* move error types to more appropriate places ([#2213](https://github.com/maplibre/martin/pull/2213))
- *(core)* fix MartinCoreError being a `Box<dyn Error>` ([#2216](https://github.com/maplibre/martin/pull/2216))
- *(core)* minimize the dependency Postgres needs for both core and non-core ([#2194](https://github.com/maplibre/martin/pull/2194))
- apply the no `use super::..` except in tests guidance ([#2193](https://github.com/maplibre/martin/pull/2193))
- *(core)* move postgres' `PgPool` and `PgSource` to the core ([#2191](https://github.com/maplibre/martin/pull/2191))
- *(core)* move config handling out of the pool ([#2185](https://github.com/maplibre/martin/pull/2185))
- *(core)* move pmtiles to the new location ([#2182](https://github.com/maplibre/martin/pull/2182))
- *(core)* move the postgres errors to the core ([#2184](https://github.com/maplibre/martin/pull/2184))
- *(core)* move the cache to the core ([#2179](https://github.com/maplibre/martin/pull/2179))
- *(core)* move the cog source to the core ([#2172](https://github.com/maplibre/martin/pull/2172))
- *(core)* migrate mbtiles to the core ([#2171](https://github.com/maplibre/martin/pull/2171))
- *(core)* move `Source` to the core ([#2167](https://github.com/maplibre/martin/pull/2167))
- *(core)* change the errors of the Source trait to be dyn based ([#2158](https://github.com/maplibre/martin/pull/2158))
- use Path instead of PathBuf for strs ([#2130](https://github.com/maplibre/martin/pull/2130))
- *(core)* move sprites to `martin_core` ([#2105](https://github.com/maplibre/martin/pull/2105))
- *(core)* move styles to `martin_core` ([#2106](https://github.com/maplibre/martin/pull/2106))
- *(core)* migrate the configuration to be core capable ([#2104](https://github.com/maplibre/martin/pull/2104))
- *(core)* Move fonts to `martin_core` ([#2050](https://github.com/maplibre/martin/pull/2050))
- *(core)* move initial part of the tile catalog to be `martin_core` (3/n) ([#2049](https://github.com/maplibre/martin/pull/2049))
- *(core)* migrate environment tracking and testing (2/n) ([#2048](https://github.com/maplibre/martin/pull/2048))
- *(core)* moved the config utils to `martin-core` (1/n) ([#1944](https://github.com/maplibre/martin/pull/1944))
