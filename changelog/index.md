# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](<https://keepachangelog.com/en/1.0.0/>), and this project adheres to [Semantic Versioning](<https://semver.org/spec/v2.0.0.html>).

## \[Unreleased\]

## [2.1.0](<https://github.com/maplibre/martin/compare/martin-v2.0.0...martin-v2.1.0>) - 2026-12-07

- to improve performance, the static renderer now can fetch the possibly underlying MVT tiles instead of going via MLT conversions ([\#4177](<https://github.com/maplibre/martin/pull/4177>))
- bulk mode can set and delete metadata of a .pmtiles output ([\#4181](<https://github.com/maplibre/martin/pull/4181>))
- we now show every crate's warnings by default to prevent static rendering warnings going "missing"/unnoticed ([\#4176](<https://github.com/maplibre/martin/pull/4176>))
- various dependency updates

## [2.0.0](<https://github.com/maplibre/martin/compare/martin-v1.16.1...martin-v2.0.0>) - 2026-12-02

> \[!NOTE\] Martin 2.0 is the first stable release since 1.16.1. These notes cover everything since 1.16.1, so you do not need to read the notes of the ten betas. If you ran a beta, [Since 2.0.0-beta.8](<#since-200-beta8>) lists what changed since the last one.
>
> \[!IMPORTANT\] Martin 2.0 removes options that 1.x deprecated, changes several defaults and raises the minimum PostgreSQL and PostGIS versions. Read the [migration guide](<https://maplibre.org/martin/migration-guide/>) before upgrading. The Docker `:latest` tag and the [homebrew-core formula](<https://formulae.brew.sh/formula/martin>) move to 2.0 with this release. Pin `:1.16.1` until you have migrated.

### Highlights

- **Bulk tile generation.** `martin cp --mode bulk` reads each table once and builds the whole tileset itself, as MBTiles or PMTiles, with a method adapted from [Planetiler](<https://github.com/onthegomap/planetiler>). On a Germany extract (zooms 0 to 14, 16 threads), it took under 2 minutes where tile mode took about 20, and PostgreSQL used 100 CPU seconds instead of 10,300. Table [`layers`](<https://maplibre.org/martin/sources-pg-layers/>) shape the output with CEL expressions, per-feature rules, `sort_by` and per-tile operations such as `merge_lines`, `thinning` and `limit`, and are also served by the tile server. Bulk mode also reads [OpenStreetMap `.osm.pbf` extracts](<https://maplibre.org/martin/sources-osm/>) and [shapefiles](<https://maplibre.org/martin/sources-shapefile/>). The [Shortbread](<https://maplibre.org/martin/recipe-osm-basemap/>) recipe builds Germany in 3 minutes, and the [OpenMapTiles](<https://maplibre.org/martin/recipe-osm-openmaptiles/>) recipe has all 16 layers. [`martin test`](<https://maplibre.org/martin/martin-test/>) records how real rows render through `layers` in a spec file, and shows what a change to the layers changed. `--mode auto` still picks `tile`, and the configuration of `layers` may still change. See [Generating Tilesets](<https://maplibre.org/martin/martin-generate/>).
- **OGC API.** Martin serves its tiles, styles and rendered maps under `/ogc` as OGC API - Tiles, Styles and Maps, for tools that only speak OGC, such as GDAL. It is in the default build, and the official OGC test suites run against Martin in CI. See [OGC API](<https://maplibre.org/martin/ogc-api/>).
- **Tile grids other than Web Mercator.** A PostgreSQL table or function, an MBTiles file or a PMTiles file can be served on a national or polar grid with `tile_grid`. Seven grids from the OGC registry, such as `NZTM2000Quad`, are built in. See [Tile Grids](<https://maplibre.org/martin/tile-grids/>).
- **Server-side rendering is stable.** It renders through [mln-rs](<https://github.com/louwers/mln-rs>), a Rust rewrite of MapLibre Native, on Linux, macOS and Windows. Rendered tiles come in 256 or 512 px and at `@2x` and higher for HiDPI clients, PNGs are indexed, and WebP is lossy, so the median WebP tile shrank from 62.6 KB to 10.3 KB. With 8 workers on llvmpipe, rendering went from 165 to 226 tiles/s, and a free worker prefers requests for a style it has loaded. Rendering is in the `-full` builds only. See [Rendering](<https://maplibre.org/martin/sources-styles/rendering/>).
- **COG sources are stable** and in the default build. Beside single files, `cog.mosaics` serves one COG per tile, `cog.stac` serves the scenes a STAC API such as Earth Search finds, and `cog.tile_index` serves the files a `gdaltindex` GeoPackage lists. Tiles can be re-encoded as WebP or JPEG. See [COG Sources](<https://maplibre.org/martin/sources-cog-files/>).
- **A new web UI**, served to localhost by default. It has a built-in style editor instead of Maputnik, and a static image editor that draws overlays and gives you the URL, the POST body and code snippets.
- **Smaller, safer Docker images.** They are Wolfi packages on `scratch`, run as a non-root user and have no shell. Trivy reports 0 OS-package CVEs in each image, where the 1.16.1 image had 287. `martin health` replaces shell health checks, and the `:2` and `:2.0` tags follow stable releases.
- **Faster serving.** Martin accepts connections while its sources load. Composite tiles are cached already merged, which cut CPU per request from 2,504 µs to 72 µs. A PMTiles archive bigger than memory served 11,000 tiles/s at p99 under 50 ms, against 5,500 for 1.16.1.

### Security

Two vulnerabilities reported through our security advisories are fixed. 1.16.1 has both.

- **Empty tiles could make the tile cache use unbounded memory** ([GHSA-fqq6-m93g-6cm3](<https://github.com/maplibre/martin/security/advisories/GHSA-fqq6-m93g-6cm3>), high severity). The tile cache counted each tile by its size in bytes, so an empty tile counted as 0 B and never filled the cache. Requests for many different empty tiles grew memory until the server ran out of it. This needs no authentication, and normal traffic on a source with large empty areas triggers it too. You are affected if the tile cache is on, which is the default, and neither `cache.idle_timeout` nor `cache.tile_idle_timeout` is set. Martin now also counts each entry's key and bookkeeping, so the cache stays within `cache.tile_size_mb`. If you cannot upgrade yet, set `cache.tile_idle_timeout: 5m` so that empty tiles leave the cache after 5 minutes without a request. Done in [\#4075](<https://github.com/maplibre/martin/pull/4075>).
- **Concurrent render requests could crash the server** ([GHSA-5xxm-54w8-h85j](<https://github.com/maplibre/martin/security/advisories/GHSA-5xxm-54w8-h85j>), high severity). Renderers created and dropped at the same time raced inside Vulkan loaders older than 1.4.345, such as those of Debian 12 and Ubuntu 24.04. This needs no authentication. You are affected if rendering is on and Martin renders through Vulkan, the 1.x default on Linux. Martin now renders through OpenGL ES by default. If you cannot upgrade yet, update the host's `libvulkan1` to 1.4.345 or newer. Fixed in 2.0.0-beta.2, and the default changed in [\#3951](<https://github.com/maplibre/martin/pull/3951>).

Dependency updates also fix RUSTSEC-2026-0446 to 0448, 0552 to 0554 and 0592 in `actix-http`, `actix-web` and `url` ([\#3912](<https://github.com/maplibre/martin/pull/3912>), [\#3990](<https://github.com/maplibre/martin/pull/3990>), [\#4052](<https://github.com/maplibre/martin/pull/4052>)).

### Breaking changes

> \[!WARNING\] Some removed settings are ignored silently instead of refused. A leftover `DATABASE_URL`, `DEFAULT_SRID`, `PGSSL*` or `AWS_*` environment variable has no effect, and an old cache key only gets the unrecognized-key warning while the cache falls back to its default size. 1.16 warns about all of these, so if it starts without warnings, most of this list does not affect you.

Installing and running:

- `martin-cp` is now the `martin cp` subcommand ([\#3327](<https://github.com/maplibre/martin/pull/3327>)). See [migration](<https://maplibre.org/martin/migration-guide/#martin-cp-is-now-martin-cp>).
- The release archives and the Debian package contain only `martin`. `mbtiles` comes from the `mbtiles-v*` releases, and the Docker image still includes both ([\#3917](<https://github.com/maplibre/martin/pull/3917>)). See [migration](<https://maplibre.org/martin/migration-guide/#mbtiles-is-released-separately>).
- The `maplibre/martin` Homebrew tap is no longer updated. Switch with `brew uninstall martin && brew untap maplibre/martin && brew install martin` ([\#3918](<https://github.com/maplibre/martin/pull/3918>)).
- The prebuilt x86\_64 binaries, Debian package and Docker images need an x86-64-v3 CPU (AVX2, 2015 or newer). Use the `-legacycpu` builds on older CPUs ([\#3464](<https://github.com/maplibre/martin/pull/3464>)). See [migration](<https://maplibre.org/martin/migration-guide/#x86_64-binaries-require-an-x86-64-v3-cpu>).
- Docker images have no shell or package manager, and run as uid `65532` instead of root. Shell health checks, `RUN` in derived images and writes into root-owned bind mounts stop working ([\#4089](<https://github.com/maplibre/martin/pull/4089>), [\#4090](<https://github.com/maplibre/martin/pull/4090>)). See [migration](<https://maplibre.org/martin/migration-guide/#docker-images-have-no-shell-and-run-as-a-non-root-user>).
- Rendering is not in the default build. Use the `-full` Docker image or archive, or `--features rendering` ([\#2945](<https://github.com/maplibre/martin/pull/2945>)). See [migration](<https://maplibre.org/martin/migration-guide/#rendering-is-not-part-of-the-default-build>).
- Cargo features were merged: `fonts`, `sprites` and `styles` are `resources`, `hillshade`, `contour` and `geojson` are `processing`, `unstable-cog` is `cog`, and `mlt` is always on ([\#3466](<https://github.com/maplibre/martin/pull/3466>), [\#3626](<https://github.com/maplibre/martin/pull/3626>)). See [migration](<https://maplibre.org/martin/migration-guide/#cargo-features-were-merged>).
- A build from a git checkout embeds a placeholder page until `just ui::build` has run. `cargo install martin` no longer needs Node.js ([\#3939](<https://github.com/maplibre/martin/pull/3939>)).
- The terminal dashboard is on when stdout is a terminal. `--tui` is gone, and `--no-tui` keeps the log ([\#3329](<https://github.com/maplibre/martin/pull/3329>)). See [migration](<https://maplibre.org/martin/migration-guide/#the-terminal-dashboard-is-on-by-default>).
- `--webui` defaults to `enable`, which serves the web UI to loopback clients only ([\#3328](<https://github.com/maplibre/martin/pull/3328>)). See [migration](<https://maplibre.org/martin/migration-guide/#the-web-ui-is-served-to-localhost-by-default>).

Configuration:

- Martin no longer reads `DATABASE_URL`, `DEFAULT_SRID`, `PGSSLCERT`, `PGSSLKEY` or `PGSSLROOTCERT` ([\#3371](<https://github.com/maplibre/martin/pull/3371>)). See [migration](<https://maplibre.org/martin/migration-guide/#postgresql-settings-come-from-the-command-line-or-the-configuration-file>).
- `${VAR:default}` substitution is gone. Use `${VAR:-default}` ([\#3351](<https://github.com/maplibre/martin/pull/3351>)).
- The cache keys `cache_size_mb`, `tile_cache_size_mb`, `directory_cache_size_mb` and `pmtiles.dir_cache_size_mb` are gone ([\#3353](<https://github.com/maplibre/martin/pull/3353>)). See [migration](<https://maplibre.org/martin/migration-guide/#cache-sizes-have-one-spelling>).
- The legacy `AWS_*` environment variables and object storage keys are no longer read ([\#3363](<https://github.com/maplibre/martin/pull/3363>)). See [migration](<https://maplibre.org/martin/migration-guide/#object-storage-options-use-their-object_store-names>).
- `allow_http` defaults to `false` for PMTiles and COG, so `http://` sources must opt in ([\#3352](<https://github.com/maplibre/martin/pull/3352>)). See [migration](<https://maplibre.org/martin/migration-guide/#plain-http-sources-must-opt-in>).

Sources and output:

- PostgreSQL sources need PostgreSQL 15 and PostGIS 3.5, up from 11 and 3.0 ([\#3400](<https://github.com/maplibre/martin/pull/3400>), [\#3563](<https://github.com/maplibre/martin/pull/3563>)). See [migration](<https://maplibre.org/martin/migration-guide/#postgresql-sources-need-postgresql-15-and-postgis-35>).
- An auto-published table no longer takes the id of a skipped table, so `roads.1` can become `roads` ([\#3675](<https://github.com/maplibre/martin/pull/3675>)).
- PMTiles and MBTiles tiles send `Cache-Control: max-age=0, stale-while-revalidate=86400` when no `cache_control` is set. Set `cache_control: no-cache` for the 1.x behavior ([\#3552](<https://github.com/maplibre/martin/pull/3552>)). See [migration](<https://maplibre.org/martin/migration-guide/#pmtiles-and-mbtiles-tiles-attach-the-cache-control-header-by-default>).
- New normalized MBTiles files use `tiles_shallow` and `tiles_data`, as Planetiler writes them ([\#3367](<https://github.com/maplibre/martin/pull/3367>)). See [migration](<https://maplibre.org/martin/migration-guide/#normalized-mbtiles-files-use-tiles_shallow-and-tiles_data>).
- Rendered PNGs are indexed instead of RGBA, WebP is lossy at quality 80 instead of lossless, and JPEG goes from quality 75 to 80. Bytes and `ETag`s change once. `styles.rendering.png_palette: false` and `quality: { webp: lossless, jpeg: 75 }` restore the 1.x output ([\#3456](<https://github.com/maplibre/martin/pull/3456>), [\#3813](<https://github.com/maplibre/martin/pull/3813>)).
- A static image of a style with `"projection": {"type": "globe"}` is drawn as a globe. Set the style's `projection` to `{"type": "mercator"}` for flat images ([\#4094](<https://github.com/maplibre/martin/pull/4094>)). See [migration](<https://maplibre.org/martin/migration-guide/#static-images-follow-the-styles-projection>).
- `/catalog` reports `settings.rendering` as the rendering limits, or `null`, instead of `true` or `false` ([\#4147](<https://github.com/maplibre/martin/pull/4147>)). See [migration](<https://maplibre.org/martin/migration-guide/#the-catalog-reports-rendering-limits-instead-of-true>).
- The `martin-core`, `martin-tile-utils` and `mbtiles` crates change their public APIs. See [migration](<https://maplibre.org/martin/migration-guide/#for-users-of-the-crates>).

### Added

Serving:

- `postgres.order_by` (or `--order-by`) sorts table features by id, so `max_feature_count` drops a predictable set ([\#3572](<https://github.com/maplibre/martin/pull/3572>)).
- `martin health` checks a running Martin and exits 0 or 1, also inside an image without a shell ([\#4087](<https://github.com/maplibre/martin/pull/4087>)). See [Health Check](<https://maplibre.org/martin/run-with-docker/#health-check>).
- `/catalog` reports which optional endpoints the server has: `purge_cache`, `ogc_api` and `metrics` ([\#4147](<https://github.com/maplibre/martin/pull/4147>)).
- Contour tiles beyond the elevation source's depth are traced from the nearest ancestor tile instead of answering `204`. Past z12 the default interval narrows to 20 m and 10 m, and lines are smoothed with `elevation_blur` and `smoothing_iterations` and meet exactly at tile edges ([\#3989](<https://github.com/maplibre/martin/pull/3989>), [\#4150](<https://github.com/maplibre/martin/pull/4150>), [\#4151](<https://github.com/maplibre/martin/pull/4151>)). See [Contour](<https://maplibre.org/martin/postprocessing/contour/>).
- `convert_to_mlt` takes `profile` and `network`, which pick the MLT encoder defaults ([\#3985](<https://github.com/maplibre/martin/pull/3985>)). See [Tuning the Encoder](<https://maplibre.org/martin/postprocessing/mlt/#tuning-the-encoder>).
- The graceful shutdown timeout is configurable ([\#3430](<https://github.com/maplibre/martin/pull/3430>)).
- Log lines carry their values as structured fields, such as `cache.name` or `tile.coord` ([\#3602](<https://github.com/maplibre/martin/pull/3602>)).

Tools:

- `martin cp --delete-meta KEY` and `mbtiles meta-update --delete-meta KEY` delete a metadata key ([\#3755](<https://github.com/maplibre/martin/pull/3755>), [\#3777](<https://github.com/maplibre/martin/pull/3777>)).
- `--cache-size` and the `mbtiles` size flags take sizes such as `512MB` or `1GiB` ([\#3596](<https://github.com/maplibre/martin/pull/3596>)).
- `mbtiles diff` records `agg_tiles_hash` before and after, and `apply-patch` checks the base file and rolls back on a mismatch ([\#3916](<https://github.com/maplibre/martin/pull/3916>)). `--patch-type zstd-raw` and `zstd-gz` make patches as small as `bin-diff-*` with 175 to 570 times less CPU ([\#4067](<https://github.com/maplibre/martin/pull/4067>)). See [Diffing MBTiles](<https://maplibre.org/martin/mbtiles-diff/>).

Releases:

- `-full` archives with rendering for macOS arm64 and Windows x64 ([\#4096](<https://github.com/maplibre/martin/pull/4096>), [\#4097](<https://github.com/maplibre/martin/pull/4097>), [\#4128](<https://github.com/maplibre/martin/pull/4128>)), and FreeBSD 14.0+ binaries for x86\_64 and aarch64 ([\#3783](<https://github.com/maplibre/martin/pull/3783>)).
- Release archives include an SPDX SBOM, and each release has a `provenance.json` attestation bundle for offline `gh attestation verify` ([\#3874](<https://github.com/maplibre/martin/pull/3874>), [\#3888](<https://github.com/maplibre/martin/pull/3888>)). See [Installation](<https://maplibre.org/martin/installation/>).
- The base Docker images ship PGO-optimized binaries, and BOLT-optimized on x86\_64, for 3 to 7% more PostGIS throughput ([\#3569](<https://github.com/maplibre/martin/pull/3569>)).
- `--features fips` builds Martin with FIPS 140-3 compliant TLS. No release binary is built with it ([\#3809](<https://github.com/maplibre/martin/pull/3809>)).
- `mbtiles` installs with `cargo binstall` ([\#3570](<https://github.com/maplibre/martin/pull/3570>)).

### Fixed

- `martin cp` without `--bbox` copies the source's bounds again, as `--help` says. Since 1.1.0 it copied the whole world ([\#3489](<https://github.com/maplibre/martin/pull/3489>)). It exits right after Ctrl+C instead of waiting 10 s and losing the unsaved batch ([\#3498](<https://github.com/maplibre/martin/pull/3498>)).
- Tile responses send `Vary: Accept-Encoding`, so shared caches such as nginx no longer hand one client's encoding to everyone ([\#3520](<https://github.com/maplibre/martin/pull/3520>)). A tile request answers `304` when a proxy weakened the `ETag` ([\#3521](<https://github.com/maplibre/martin/pull/3521>)).
- Martin no longer crashes with SIGBUS when a served PMTiles archive is rewritten in place ([\#3487](<https://github.com/maplibre/martin/pull/3487>)). A remote PMTiles archive whose leaf directories moved reloads instead of failing ([\#3450](<https://github.com/maplibre/martin/pull/3450>)).
- MLT tiles are no longer detected as MVT or JPEG XL, which broke the catalog, the web UI inspector and MBTiles loading ([\#3486](<https://github.com/maplibre/martin/pull/3486>), [\#3522](<https://github.com/maplibre/martin/pull/3522>)).
- GeoJSON sources keep polygons that clipping turned inside out. Before, up to 55 French communes per tile were missing at z0 to 4 ([\#4011](<https://github.com/maplibre/martin/pull/4011>)).
- A font stack takes each shared character from its first font ([\#3524](<https://github.com/maplibre/martin/pull/3524>)).
- Table `properties` keep the order the configuration lists them in ([\#3810](<https://github.com/maplibre/martin/pull/3810>)).
- A configuration error points at the bad value instead of its section's first key ([\#3695](<https://github.com/maplibre/martin/pull/3695>), [\#3748](<https://github.com/maplibre/martin/pull/3748>)).
- `mbtiles diff` and `apply-patch` are linear on normalized and flat-with-hash files. A one-day Germany diff went from an extrapolated 58 h to 4 s ([\#4066](<https://github.com/maplibre/martin/pull/4066>)). `mbtiles summary` and `copy` warn about a missing unique tile index instead of failing, and `copy` repairs it ([\#3871](<https://github.com/maplibre/martin/pull/3871>)).
- Martin builds with GCC 16 and newer clang ([\#3623](<https://github.com/maplibre/martin/pull/3623>)).

### Performance

- Font glyph ranges are cached compressed: 553 µs to 38 µs of CPU per gzip request ([\#3472](<https://github.com/maplibre/martin/pull/3472>)).
- On OpenFreeMap's 87 GB planet PMTiles on a c8g.xlarge, Martin served 11,000 tiles/s at p99 under 50 ms, against 5,500 for 1.16.1. A local archive is checked for changes at most once a second ([\#3858](<https://github.com/maplibre/martin/pull/3858>), [\#3900](<https://github.com/maplibre/martin/pull/3900>)).
- A connection waiting on a slow client shares the tile instead of copying it: 193 KB to 12.5 KB per stalled client ([\#3923](<https://github.com/maplibre/martin/pull/3923>)).
- The tile cache holds the same tiles in about 17% less memory, and its keys are smaller ([\#3473](<https://github.com/maplibre/martin/pull/3473>), [\#4076](<https://github.com/maplibre/martin/pull/4076>), [\#4077](<https://github.com/maplibre/martin/pull/4077>), [\#4078](<https://github.com/maplibre/martin/pull/4078>), [\#4079](<https://github.com/maplibre/martin/pull/4079>)).
- Table sources serve 4-5% more z14 tiles per second, and discovering 1,004 tables takes 21% less time ([\#3935](<https://github.com/maplibre/martin/pull/3935>), [\#3958](<https://github.com/maplibre/martin/pull/3958>)).
- Local COG tiles take 35 µs of CPU instead of 102 µs ([\#3477](<https://github.com/maplibre/martin/pull/3477>)).
- Contour tiles trace every threshold in one pass. A z14 Matterhorn tile went from 132 to 79 ms ([\#4155](<https://github.com/maplibre/martin/pull/4155>)).
- `martin cp` writes MBTiles in bulk: 349,525 PNG tiles went from 218 s to 76 s ([\#3500](<https://github.com/maplibre/martin/pull/3500>)). `mbtiles validate` on Germany went from 22 to 7 s ([\#4068](<https://github.com/maplibre/martin/pull/4068>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a nightly build or a build with `--features unstable-duckdb` or `unstable-mlt-v2`, and its configuration may still change.

- DuckDB sources serve `.duckdb` files and local or remote GeoParquet, with a CQL2 `filter` and hot reload. They need DuckDB 2.0 ([\#3345](<https://github.com/maplibre/martin/pull/3345>), [\#3346](<https://github.com/maplibre/martin/pull/3346>), [\#3388](<https://github.com/maplibre/martin/pull/3388>), [\#3409](<https://github.com/maplibre/martin/pull/3409>), [\#3864](<https://github.com/maplibre/martin/pull/3864>), [\#4057](<https://github.com/maplibre/martin/pull/4057>)). See [DuckDB Sources](<https://maplibre.org/martin/sources-duckdb/>).
- `martin cp --mode bulk --format mlt2` writes the MLT v2 wire format. The nightly binaries and Docker images include it ([\#3986](<https://github.com/maplibre/martin/pull/3986>), [\#4073](<https://github.com/maplibre/martin/pull/4073>)).

### Since 2.0.0-beta.8

What changed for you if you ran the last beta. All of it is also listed above.

- **Security:** GHSA-fqq6-m93g-6cm3, unbounded tile cache memory from empty tiles ([\#4075](<https://github.com/maplibre/martin/pull/4075>)).
- **Breaking:** rendering through mln-rs with globe static images ([\#3951](<https://github.com/maplibre/martin/pull/3951>), [\#4094](<https://github.com/maplibre/martin/pull/4094>), [\#4128](<https://github.com/maplibre/martin/pull/4128>)), Docker images without a shell ([\#4089](<https://github.com/maplibre/martin/pull/4089>), [\#4090](<https://github.com/maplibre/martin/pull/4090>)), and `settings.rendering` in `/catalog` ([\#4147](<https://github.com/maplibre/martin/pull/4147>)).
- **Added:** `martin health` ([\#4087](<https://github.com/maplibre/martin/pull/4087>)), rendering on macOS and Windows ([\#4096](<https://github.com/maplibre/martin/pull/4096>), [\#4097](<https://github.com/maplibre/martin/pull/4097>)), the static image editor ([\#4148](<https://github.com/maplibre/martin/pull/4148>)), and smoother contours with narrower intervals past z12. Contour tiles grow about 26% ([\#4150](<https://github.com/maplibre/martin/pull/4150>), [\#4151](<https://github.com/maplibre/martin/pull/4151>)).
- **Fixed:** the web UI shows a failed `/catalog` after about 1.5 s, where its fourth retry waited 35 h ([\#4118](<https://github.com/maplibre/martin/pull/4118>)). Thumbnails no longer request tiles below the source's `minzoom` ([\#4115](<https://github.com/maplibre/martin/pull/4115>)).
- **Performance:** `martin cp --mode bulk --bbox` skips zooms at which a feature cannot reach the box, cutting Berlin Shortbread CPU time by 70% ([\#4085](<https://github.com/maplibre/martin/pull/4085>)). Layer expressions compile `matches()` once and evaluate `in` without the interpreter ([\#4082](<https://github.com/maplibre/martin/pull/4082>), [\#4083](<https://github.com/maplibre/martin/pull/4083>), [\#4084](<https://github.com/maplibre/martin/pull/4084>)). Smaller cache keys ([\#4076](<https://github.com/maplibre/martin/pull/4076>), [\#4077](<https://github.com/maplibre/martin/pull/4077>), [\#4078](<https://github.com/maplibre/martin/pull/4078>), [\#4079](<https://github.com/maplibre/martin/pull/4079>)) and one-pass contour tracing ([\#4155](<https://github.com/maplibre/martin/pull/4155>)).
- **Unstable:** nightlies include `unstable-mlt-v2`, now on `mlt-core` 0.25 ([\#4073](<https://github.com/maplibre/martin/pull/4073>), [\#4161](<https://github.com/maplibre/martin/pull/4161>)).
- **Other:** dependency updates ([\#4101](<https://github.com/maplibre/martin/pull/4101>), [\#4102](<https://github.com/maplibre/martin/pull/4102>), [\#4103](<https://github.com/maplibre/martin/pull/4103>), [\#4104](<https://github.com/maplibre/martin/pull/4104>), [\#4105](<https://github.com/maplibre/martin/pull/4105>), [\#4106](<https://github.com/maplibre/martin/pull/4106>), [\#4107](<https://github.com/maplibre/martin/pull/4107>), [\#4108](<https://github.com/maplibre/martin/pull/4108>), [\#4109](<https://github.com/maplibre/martin/pull/4109>), [\#4110](<https://github.com/maplibre/martin/pull/4110>), [\#4124](<https://github.com/maplibre/martin/pull/4124>), [\#4125](<https://github.com/maplibre/martin/pull/4125>), [\#4126](<https://github.com/maplibre/martin/pull/4126>), [\#4127](<https://github.com/maplibre/martin/pull/4127>), [\#4154](<https://github.com/maplibre/martin/pull/4154>), [\#4160](<https://github.com/maplibre/martin/pull/4160>)), web UI tests ([\#4111](<https://github.com/maplibre/martin/pull/4111>), [\#4113](<https://github.com/maplibre/martin/pull/4113>), [\#4114](<https://github.com/maplibre/martin/pull/4114>), [\#4116](<https://github.com/maplibre/martin/pull/4116>), [\#4117](<https://github.com/maplibre/martin/pull/4117>), [\#4120](<https://github.com/maplibre/martin/pull/4120>), [\#4121](<https://github.com/maplibre/martin/pull/4121>)), lints ([\#4135](<https://github.com/maplibre/martin/pull/4135>), [\#4136](<https://github.com/maplibre/martin/pull/4136>)) and CI ([\#4071](<https://github.com/maplibre/martin/pull/4071>), [\#4088](<https://github.com/maplibre/martin/pull/4088>), [\#4092](<https://github.com/maplibre/martin/pull/4092>), [\#4093](<https://github.com/maplibre/martin/pull/4093>), [\#4099](<https://github.com/maplibre/martin/pull/4099>), [\#4100](<https://github.com/maplibre/martin/pull/4100>), [\#4112](<https://github.com/maplibre/martin/pull/4112>), [\#4122](<https://github.com/maplibre/martin/pull/4122>), [\#4123](<https://github.com/maplibre/martin/pull/4123>), [\#4129](<https://github.com/maplibre/martin/pull/4129>), [\#4130](<https://github.com/maplibre/martin/pull/4130>), [\#4131](<https://github.com/maplibre/martin/pull/4131>), [\#4132](<https://github.com/maplibre/martin/pull/4132>), [\#4146](<https://github.com/maplibre/martin/pull/4146>), [\#4152](<https://github.com/maplibre/martin/pull/4152>), [\#4156](<https://github.com/maplibre/martin/pull/4156>), [\#4158](<https://github.com/maplibre/martin/pull/4158>), [\#4162](<https://github.com/maplibre/martin/pull/4162>), [\#4163](<https://github.com/maplibre/martin/pull/4163>))

## [2.0.0-beta.8](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.7...martin-v2.0.0-beta.8>) - 2026-11-25

> \[!NOTE\] This is the eighth beta of Martin 2.0. It has one breaking change relative to [2.0.0-beta.7](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.7>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- A build from a git checkout embeds a placeholder page instead of the web UI until `just ui::build` has run. The UI now comes prebuilt from the new `martin-ui` crate, so `cargo install martin` no longer needs Node.js, and without source maps the embedded UI shrinks from 8.5 MB to 2.6 MB. Release binaries and Docker images are unchanged ([\#3939](<https://github.com/maplibre/martin/pull/3939>)).

### Added

- `martin cp --mode bulk` reads OpenStreetMap `.osm.pbf` extracts from a new `osm:` section, with the same `layers` as table sources ([\#3954](<https://github.com/maplibre/martin/pull/3954>), [\#3967](<https://github.com/maplibre/martin/pull/3967>), [\#3977](<https://github.com/maplibre/martin/pull/3977>), [\#3978](<https://github.com/maplibre/martin/pull/3978>)). See [OpenStreetMap PBF Sources](<https://maplibre.org/martin/sources-osm/>). A closed way is a polygon unless `area=no`, and also a line unless `area=yes`, as in Planetiler. `relations:` names sets of relations whose tags, `id` and `role` the members read as `relations.<set>`, and every feature has an integer `osm_id`. On a Germany extract (4.9 GB, 24 threads), a run took 3 min 15 s and 9.5 GB of memory for 241,142 tiles. The tile server does not serve `osm` sources.
- A new `shapefile:` section reads ESRI shapefiles (`.shp`, or a `.zip` holding one, in EPSG:4326 or EPSG:3857). They render in one run together with `osm` sources, but not with database sources ([\#3971](<https://github.com/maplibre/martin/pull/3971>), [\#3972](<https://github.com/maplibre/martin/pull/3972>)). See [Shapefile Sources](<https://maplibre.org/martin/sources-shapefile/>).
- Two basemap recipes build from an extract and the ocean polygons ([\#3956](<https://github.com/maplibre/martin/pull/3956>), [\#3966](<https://github.com/maplibre/martin/pull/3966>), [\#3967](<https://github.com/maplibre/martin/pull/3967>), [\#3968](<https://github.com/maplibre/martin/pull/3968>), [\#3969](<https://github.com/maplibre/martin/pull/3969>), [\#3970](<https://github.com/maplibre/martin/pull/3970>), [\#3971](<https://github.com/maplibre/martin/pull/3971>), [\#3972](<https://github.com/maplibre/martin/pull/3972>), [\#3978](<https://github.com/maplibre/martin/pull/3978>)): [Shortbread](<https://maplibre.org/martin/recipe-osm-basemap/>) (`shortbread.yaml`) matches all 67 examples of Planetiler's `shortbread.spec.yml` and builds Germany in 2m 54s with 19.1 GB of memory. [OpenMapTiles](<https://maplibre.org/martin/recipe-osm-openmaptiles/>) has all 16 layers, matches 231 of Planetiler's 341 layer-test examples, and builds Berlin in 1m 8s against Planetiler's 1m 19s.
- `martin test` tests `osm` and `shapefile` sources of a configuration without a `postgres` section. Each case is one object of the file, with its feature id as `id` and its WKT as `geometry` ([\#3955](<https://github.com/maplibre/martin/pull/3955>), [\#3972](<https://github.com/maplibre/martin/pull/3972>)). See [OpenStreetMap sources](<https://maplibre.org/martin/martin-test/#openstreetmap-sources>).
- Several `layers` can write into one output layer by naming it in `layer`. Before, a duplicate name was refused. They must agree on `extent`, `sort_by` and per-tile operations ([\#3973](<https://github.com/maplibre/martin/pull/3973>)). See [Combining layers](<https://maplibre.org/martin/sources-pg-layers/#combining-layers>).
- `geometry` can be a list, such as `[point, polygon_point_on_surface]`, and each feature is drawn by the first entry that takes its type. `polygon_point_on_surface` and `polygon_centroid_if_convex` are no longer refused ([\#3968](<https://github.com/maplibre/martin/pull/3968>), [\#3969](<https://github.com/maplibre/martin/pull/3969>), [\#3970](<https://github.com/maplibre/martin/pull/3970>)). See [Geometry](<https://maplibre.org/martin/sources-pg-layers/#geometry>).
- Layer expressions take `area(unit)` on a spherical Earth with Planetiler's units, `matches`, `regex.replace`, `min`, `max`, `list.min()`, `list.max()`, and Planetiler's `isLatin` and `removeLatin`. A `where` that calls them is checked in Martin, not in PostgreSQL, and `area` is not available in `where` ([\#3956](<https://github.com/maplibre/martin/pull/3956>), [\#3966](<https://github.com/maplibre/martin/pull/3966>), [\#3974](<https://github.com/maplibre/martin/pull/3974>), [\#3977](<https://github.com/maplibre/martin/pull/3977>)). See [Expressions](<https://maplibre.org/martin/sources-pg-layers/#expressions>).
- Grid `thinning` can write each kept point's place in its square to a `rank` attribute, as OpenMapTiles' `place` layer does, and then needs no `limit`. An attribute with `hidden: true` can be read by per-tile operations but is left out of the tile and `vector_layers` ([\#3975](<https://github.com/maplibre/martin/pull/3975>), [\#3976](<https://github.com/maplibre/martin/pull/3976>)). See [`thinning`](<https://maplibre.org/martin/sources-pg-layers/#thinning>) and [hidden attributes](<https://maplibre.org/martin/sources-pg-layers/#hidden-attributes>).
- `convert_to_mlt` takes `profile` (`web` by default, `native`, `min-size`, `diffable`, `fast-encoding`) and `network` (`offline` by default, `3g`, `4g`, `5g`), which pick the encoder defaults the other keys override, and `tessellate: auto` keeps only the triangles that pay off on that network. The defaults encode as before ([\#3985](<https://github.com/maplibre/martin/pull/3985>)). See [Tuning the Encoder](<https://maplibre.org/martin/postprocessing/mlt/#tuning-the-encoder>).
- The web UI edits styles in a built-in editor instead of an embedded Maputnik, with a layer list, the live map, and Layer, Palette and Checks tabs. Attribute names and example values come from the tile source, the Palette tab recolors every layer using a color, and Checks reports low-contrast labels and spec errors. Edits stay in the browser until you download the style JSON. Catalogs show their count as the heading and tile formats by name, such as MVT ([\#3938](<https://github.com/maplibre/martin/pull/3938>), [\#4044](<https://github.com/maplibre/martin/pull/4044>)). See [Style Sources](<https://maplibre.org/martin/sources-styles/>).
- A contour tile beyond the elevation source's depth is traced from the nearest ancestor tile, upsampled bilinearly, with the requested zoom's interval. Before, it answered `204`. With Mapterhorn at `maxzoom: 17`, Kilimanjaro now answers `200` at z13 instead of `204` ([\#3981](<https://github.com/maplibre/martin/issues/3981>), [\#3989](<https://github.com/maplibre/martin/pull/3989>)). See [Variable-depth sources](<https://maplibre.org/martin/postprocessing/contour/#variable-depth-sources>).
- Rendering uses MapLibre Native through the prebuilt `maplibre-native-ffi` library. Building with `rendering` needs no system packages, and the `-full` image needs 3 runtime packages instead of 8. A renderer that does not answer within a minute is dropped, and MapLibre logs under the `maplibre_native` target ([\#3849](<https://github.com/maplibre/martin/pull/3849>), [\#3963](<https://github.com/maplibre/martin/pull/3963>)). See [Logs](<https://maplibre.org/martin/sources-styles/rendering/#logs>).
- `mbtiles diff --patch-type zstd-raw` and `zstd-gz` store each changed tile as zstd compressed against the old tile. On Germany Shortbread pairs the patches are as small as `bin-diff-*` ones and take 175 to 570 times less CPU to create. `mbtiles copy --apply-patch` reads them ([\#4067](<https://github.com/maplibre/martin/pull/4067>)). See [Binary diff support](<https://maplibre.org/martin/mbtiles-diff/#binary-diff-support>).

### Fixed

- `martin cp --mode bulk` follows the same configuration as tile mode ([\#3940](<https://github.com/maplibre/martin/pull/3940>), [\#3941](<https://github.com/maplibre/martin/pull/3941>), [\#3942](<https://github.com/maplibre/martin/pull/3942>), [\#3943](<https://github.com/maplibre/martin/pull/3943>), [\#3944](<https://github.com/maplibre/martin/pull/3944>), [\#3987](<https://github.com/maplibre/martin/pull/3987>)). See [Generating Tilesets](<https://maplibre.org/martin/martin-generate/>). It refuses a connection `tile_grid` other than Web Mercator, and `convert_to_mlt: disabled` without `--format mvt`. Tables without `layers` follow `order_by`. Without `--bbox`, it renders only the tiles touching the sources' `bounds` and writes their union as `bounds`, where it rendered the whole world. The table comment's TileJSON metadata and `compression` are kept. Web Mercator tables scan at zoom 0 without PostGIS 3.5 failing on the poles. Before, it ignored each of these.
- `martin cp --mode bulk` gives each property key one MLT column type in every tile of a layer, so `3` in one tile and `"n/a"` in another are both strings, with one warning. Integers rounded into a float column are warned about, and an encode error names its layer and tile ([\#3982](<https://github.com/maplibre/martin/pull/3982>), [\#3983](<https://github.com/maplibre/martin/pull/3983>)).
- GeoJSON sources keep polygons that clipping and snapping turned inside out. Before, such a polygon was dropped or served as a sliver: at z0 to 4, up to 55 French communes per tile were missing ([\#4010](<https://github.com/maplibre/martin/issues/4010>), [\#4011](<https://github.com/maplibre/martin/pull/4011>)).
- `where: '!(f > 1.0)'` keeps rows where `f` is NaN, in Martin and in the SQL pushed to PostgreSQL alike (`cel` 0.16) ([\#3994](<https://github.com/maplibre/martin/pull/3994>)).
- `martin test` compares float attributes up to a relative difference of 1e-9, so a spec recorded on Linux passes on macOS ([\#4036](<https://github.com/maplibre/martin/pull/4036>)). `martin test generate` finds its own cases again, and paths are named `` `where` is false `` without repeating the expression, so rerun `generate` on older spec files ([\#3956](<https://github.com/maplibre/martin/pull/3956>)).
- `mbtiles diff` and `mbtiles copy --apply-patch` are linear on normalized and flat-with-hash files. Before, joining their `tiles` view was quadratic: a one-day Germany diff of a normalized file extrapolated to 58 h and now takes 4 s ([\#4066](<https://github.com/maplibre/martin/pull/4066>)).
- `actix-http` 3.22.0 fixes RUSTSEC-2026-0552, RUSTSEC-2026-0553 and RUSTSEC-2026-0554, and `url` 2.5.9 fixes RUSTSEC-2026-0592, which a STAC API could trigger through `cog.stac` sources ([\#3990](<https://github.com/maplibre/martin/pull/3990>), [\#4052](<https://github.com/maplibre/martin/pull/4052>)).

### Performance

- A free render worker prefers requests for a renderer it already holds, and waits at most the measured switch cost for one. For static images with 2 styles at `@1x`/`@2x` on 8 workers, throughput went from 39.4 to 82.8 req/s. Static workers keep 2 renderers each instead of 1, set by the new `static_renderers_per_worker` ([\#4006](<https://github.com/maplibre/martin/pull/4006>)). See [Request scheduling](<https://maplibre.org/martin/sources-styles/rendering/#request-scheduling>).
- Table sources cast the tile envelope once per tile instead of once per feature, serving 4-5% more z14 road and POI tiles per second on PostGIS 3.7.0. With 1,004 tables, table discovery takes 21% less time ([\#3935](<https://github.com/maplibre/martin/pull/3935>), [\#3958](<https://github.com/maplibre/martin/pull/3958>)).
- Without `network`, `martin cp --mode bulk` encodes compressed MLT tiles for `4g` instead of `offline`, as FSST and FastPFOR cost bytes under gzip. Germany z2-14 as gzip MBTiles went from 3361 to 3108 MB (-7.5%) ([\#3988](<https://github.com/maplibre/martin/pull/3988>)).
- `agg_tiles_hash` is computed by reading tiles in key order instead of sorting every blob in SQLite: `mbtiles validate` on Germany went from 22 to 7 s, which also speeds up `diff` and `apply-patch`. An empty file hashed with `fnv1a-decimal` now gets the right hash ([\#4068](<https://github.com/maplibre/martin/pull/4068>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a build with `--features unstable-mlt-v2` or `--features unstable-duckdb`, and its configuration may still change.

- `martin cp --mode bulk --format mlt2` writes the MLT v2 wire format, reads the v2-only `convert_to_mlt` keys `allow_delta2` and `allow_rans_vertices`, and keeps a `jsonb` column whole as one nested column ([\#3986](<https://github.com/maplibre/martin/pull/3986>), [\#4026](<https://github.com/maplibre/martin/pull/4026>), [\#4027](<https://github.com/maplibre/martin/pull/4027>), [\#4029](<https://github.com/maplibre/martin/pull/4029>), [\#4030](<https://github.com/maplibre/martin/pull/4030>)). In every build, MLT v2 tiles are detected as MLT instead of MVT.
- Remote GeoParquet reads stay in DuckDB 2.0's file cache. On the file from [\#4007](<https://github.com/maplibre/martin/issues/4007>), a warm tile went from 15 GETs and 94 MiB to none, and p50 from 1.25 to 0.24 s. DuckDB 1.5 is no longer supported ([\#4057](<https://github.com/maplibre/martin/pull/4057>)).

### Other

- *(docs)* "Martin" for what the software does, "you" for what the reader does, and a `render-tileserver` example in martin-core ([\#3979](<https://github.com/maplibre/martin/pull/3979>), [\#4043](<https://github.com/maplibre/martin/pull/4043>))
- *(deps)* web UI dependencies with `maplibre-gl` 6.18, the Docker base images, `mlt-core` 0.23, `notify` 9, `zip` 9.6, `actix-web` 4.20 and `pmtiles` 0.28.1, with `cql2` vendored as `martin-vendored-cql2` ([\#3932](<https://github.com/maplibre/martin/pull/3932>), [\#3933](<https://github.com/maplibre/martin/pull/3933>), [\#3952](<https://github.com/maplibre/martin/pull/3952>), [\#3960](<https://github.com/maplibre/martin/pull/3960>), [\#3961](<https://github.com/maplibre/martin/pull/3961>), [\#3992](<https://github.com/maplibre/martin/pull/3992>), [\#3993](<https://github.com/maplibre/martin/pull/3993>), [\#3999](<https://github.com/maplibre/martin/pull/3999>), [\#4008](<https://github.com/maplibre/martin/pull/4008>), [\#4045](<https://github.com/maplibre/martin/pull/4045>), [\#4048](<https://github.com/maplibre/martin/pull/4048>), [\#4051](<https://github.com/maplibre/martin/pull/4051>), [\#4056](<https://github.com/maplibre/martin/pull/4056>), [\#4060](<https://github.com/maplibre/martin/pull/4060>), [\#4061](<https://github.com/maplibre/martin/pull/4061>))
- *(ci)* faster CI, with every crate moved under `crates/` ([\#3937](<https://github.com/maplibre/martin/pull/3937>), [\#4009](<https://github.com/maplibre/martin/pull/4009>), [\#4032](<https://github.com/maplibre/martin/pull/4032>), [\#4037](<https://github.com/maplibre/martin/pull/4037>), [\#4038](<https://github.com/maplibre/martin/pull/4038>), [\#4039](<https://github.com/maplibre/martin/pull/4039>), [\#4040](<https://github.com/maplibre/martin/pull/4040>), [\#4042](<https://github.com/maplibre/martin/pull/4042>), [\#4054](<https://github.com/maplibre/martin/pull/4054>), [\#4058](<https://github.com/maplibre/martin/pull/4058>), [\#4059](<https://github.com/maplibre/martin/pull/4059>), [\#4070](<https://github.com/maplibre/martin/pull/4070>))

## [2.0.0-beta.7](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.6...martin-v2.0.0-beta.7>) - 2026-11-11

> \[!NOTE\] This is the seventh beta of Martin 2.0. It has three breaking changes relative to [2.0.0-beta.6](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.6>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- The Martin release archives and the Debian package contain only `martin`. `mbtiles` is attached to the `mbtiles-v*` releases instead, as `mbtiles-<target>` archives with their own SBOM, and the Docker image still includes both ([\#3917](<https://github.com/maplibre/martin/pull/3917>)). See [`mbtiles` is released separately](<https://maplibre.org/martin/migration-guide/#mbtiles-is-released-separately>).
- The `maplibre/martin` Homebrew tap is no longer updated. `brew install martin` installs the [homebrew-core formula](<https://formulae.brew.sh/formula/martin>), which follows stable releases only ([\#3918](<https://github.com/maplibre/martin/pull/3918>)). Switch with `brew uninstall martin && brew untap maplibre/martin && brew install martin`. See [installation](<https://maplibre.org/martin/installation/>).
- The derived `geometry` values of table `layers` have Planetiler's names: `centroid_if_convex` is now `polygon_centroid_if_convex`, `label_point` is gone, and `polygon_centroid`, `line_centroid`, `polygon_point_on_surface` and `point_on_line` are new ([\#3913](<https://github.com/maplibre/martin/pull/3913>)).

### Added

- Table [`layers`](<https://maplibre.org/martin/sources-pg-layers/#per-tile-operations>) take per-tile operations, which act on a layer's whole feature list in one tile, after `sort_by`: `merge_lines` joins lines whose ends meet, `merge_polygons` unions a group's polygons, `thinning` drops features crowded out by earlier ones (`method: grid`, `distance` or `tile`), `merge_multi` combines a group into one multi-feature, and `limit` keeps the first `count` features ([\#3902](<https://github.com/maplibre/martin/pull/3902>), [\#3903](<https://github.com/maplibre/martin/pull/3903>), [\#3904](<https://github.com/maplibre/martin/pull/3904>), [\#3905](<https://github.com/maplibre/martin/pull/3905>), [\#3906](<https://github.com/maplibre/martin/pull/3906>), [\#3907](<https://github.com/maplibre/martin/pull/3907>)). Each one can take different settings per zoom range, and a bulk run logs what each did. They work in bulk mode and when `layers` are served. The configuration of `layers` may still change.

```yaml
layers:
  pois:
    sort_by: [rank]
    thinning: { method: grid, size: 64, limit: 1 }
    limit:
      - { maxzoom: 10, count: 50 }
      - { minzoom: 11, count: 200 }
```

- `geometry: polygon_centroid`, `line_centroid` and `centroid` draw a feature as its centroid point. Before, they were refused ([\#3920](<https://github.com/maplibre/martin/pull/3920>)).
- `martin cp --mode bulk` shows each stage, a progress bar with an ETA and how busy the merge, encode and write threads are, updated every 250 ms. Without a terminal, it still logs every 10 s ([\#3911](<https://github.com/maplibre/martin/pull/3911>), [\#3931](<https://github.com/maplibre/martin/pull/3931>)). See [Generating Tilesets](<https://maplibre.org/martin/martin-generate/>).
- The web UI is redesigned, with fixes for mobile layouts, dark mode and contrast. Tile thumbnails load only once their card is near the viewport, at most 4 at a time ([\#3921](<https://github.com/maplibre/martin/pull/3921>), [\#3922](<https://github.com/maplibre/martin/pull/3922>)).
- When `$XDG_CACHE_HOME` and `~/.cache` are not writable, as in a read-only container, rendering keeps Mesa's shader cache in a temporary directory until Martin exits. With renderers being replaced, a request went from 622 to 108 ms ([\#3898](<https://github.com/maplibre/martin/pull/3898>)). See [Shader cache](<https://maplibre.org/martin/sources-styles/rendering/#shader-cache>).

### Fixed

- `mbtiles diff` computes a missing `agg_tiles_hash` instead of refusing, so every diff records the hash before and after. `mbtiles apply-patch` and `mbtiles copy --apply-patch` check the base file's hash first, and `apply-patch` rolls back when the result does not match. `apply-patch --validate` recomputes the base hash instead of trusting the stored one ([\#1244](<https://github.com/maplibre/martin/issues/1244>), [\#3916](<https://github.com/maplibre/martin/pull/3916>)). See [Diffing MBTiles](<https://maplibre.org/martin/mbtiles-diff/>).
- A local PMTiles archive renamed over a source while it opens is noticed on the first read, and the source reloads. Before, the old file was served until the next change ([\#3897](<https://github.com/maplibre/martin/pull/3897>)).
- `actix-http` 3.20.3 and `actix-web` 4.18.2 fix RUSTSEC-2026-0446, RUSTSEC-2026-0447 and RUSTSEC-2026-0448 ([\#3912](<https://github.com/maplibre/martin/pull/3912>)).

### Performance

- Local PMTiles archives bigger than memory are served without the 2.0 slowdown, by reading the file instead of a memory map. On OpenFreeMap's 87 GB planet on a c8g.xlarge, Martin served 11,000 tiles/s at p99 under 50 ms, against 1,750 for 2.0.0-beta.4 and 5,500 for 1.16.1 ([\#3858](<https://github.com/maplibre/martin/pull/3858>)). A local archive is checked for changes at most once a second, off the async workers, so a changed archive is noticed up to a second later ([\#3900](<https://github.com/maplibre/martin/pull/3900>)).
- A connection waiting on a slow client keeps a reference to the tile instead of its own copy. With 1,000 stalled clients on Berlin's 50 largest tiles, memory per client fell from 193 KB to 12.5 KB (`actix-http` 3.21.0) ([\#3923](<https://github.com/maplibre/martin/pull/3923>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a build with `--features unstable-duckdb`, and its configuration may still change.

- DuckDB S3 secrets are built from the same options as the object store. `aws_endpoint_url_s3` always wins over `aws_endpoint`, and `skip_signature` also accepts `on`, `yes` and `y` ([\#3872](<https://github.com/maplibre/martin/pull/3872>)).
- A directory given on the command line no longer fails as an unrecognizable connection. Before, DuckDB skipping it undid the claim of the file sources before it ([\#3893](<https://github.com/maplibre/martin/pull/3893>)).

### Other

- *(docs)* schema examples for the optional DuckDB fields ([\#3894](<https://github.com/maplibre/martin/pull/3894>))
- *(ci)* more reliable CI and release PRs ([\#3892](<https://github.com/maplibre/martin/pull/3892>), [\#3896](<https://github.com/maplibre/martin/pull/3896>), [\#3899](<https://github.com/maplibre/martin/pull/3899>), [\#3924](<https://github.com/maplibre/martin/pull/3924>), [\#3925](<https://github.com/maplibre/martin/pull/3925>), [\#3930](<https://github.com/maplibre/martin/pull/3930>))

## [2.0.0-beta.6](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.5...martin-v2.0.0-beta.6>) - 2026-11-04

> \[!NOTE\] This is the sixth beta of Martin 2.0. It has one breaking change relative to [2.0.0-beta.5](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.5>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- The `unstable-generate` cargo feature is gone. Bulk mode, table `layers` and `martin test` are built with `postgres`, which now also enables `mbtiles` ([\#3891](<https://github.com/maplibre/martin/pull/3891>)). Builds that pass `--features unstable-generate` fail and pass `postgres` instead. Default builds, release binaries and Docker images need no change.

### Added

- The release binaries and Docker images include [`martin cp --mode bulk`](<https://maplibre.org/martin/martin-generate/>), which reads each table once and builds the whole tileset itself, as MBTiles or PMTiles. They also include table [`layers`](<https://maplibre.org/martin/sources-pg-layers/>) and [`martin test`](<https://maplibre.org/martin/martin-test/>) ([\#3891](<https://github.com/maplibre/martin/pull/3891>)). On a Germany extract (zooms 0 to 14, 16 threads), bulk mode built a tileset with one layer per table in under 2 minutes, where tile mode took about 20. PostgreSQL used about 100 CPU seconds instead of 10,300. With `layers`, the same data takes about 1 minute. `--mode auto` still picks `tile`, and the configuration of `layers` may still change.

```bash
martin cp --mode bulk --output-file germany.pmtiles --max-zoom 14 postgres://localhost/osm
```

- Release archives include an SPDX SBOM, `martin.spdx.json` ([\#3888](<https://github.com/maplibre/martin/pull/3888>)). Each release also has a `provenance.json` attestation bundle, so `gh attestation verify --bundle` checks a download without network access. See [installation](<https://maplibre.org/martin/installation/>) ([\#3874](<https://github.com/maplibre/martin/pull/3874>)).

### Fixed

- `mbtiles summary`, and `mbtiles copy` from an MBTiles file without a unique tile index, print a warning instead of failing. `mbtiles copy` adds the index to its output, so it repairs the file. Martin logs a warning when it serves such a file, and writing into one still fails ([\#782](<https://github.com/maplibre/martin/issues/782>), [\#3870](<https://github.com/maplibre/martin/issues/3870>), [\#3871](<https://github.com/maplibre/martin/pull/3871>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a build with `--features unstable-duckdb`, and its configuration may still change.

- DuckDB sources work with DuckDB 2.0. Before, discovery failed on it and auto-publish found no tables ([\#3864](<https://github.com/maplibre/martin/pull/3864>)).

### Other

- *(deps)* update `pmtiles` to 0.26, `duckdb` to allow 2.0, `vt100` to 0.18, `hotpath`, `maplibre-gl` to 6.16 and the frontend's npm dependencies, the PostGIS image, the pre-commit hooks and the GitHub Actions, and drop the last crates still on `syn` 1 and the `wkb` git patch ([\#3879](<https://github.com/maplibre/martin/pull/3879>), [\#3860](<https://github.com/maplibre/martin/pull/3860>), [\#3865](<https://github.com/maplibre/martin/pull/3865>), [\#3878](<https://github.com/maplibre/martin/pull/3878>), [\#3863](<https://github.com/maplibre/martin/pull/3863>), [\#3880](<https://github.com/maplibre/martin/pull/3880>), [\#3875](<https://github.com/maplibre/martin/pull/3875>), [\#3876](<https://github.com/maplibre/martin/pull/3876>), [\#3877](<https://github.com/maplibre/martin/pull/3877>), [\#3862](<https://github.com/maplibre/martin/pull/3862>), [\#3881](<https://github.com/maplibre/martin/pull/3881>), [\#3854](<https://github.com/maplibre/martin/pull/3854>), [\#3853](<https://github.com/maplibre/martin/pull/3853>), [\#3883](<https://github.com/maplibre/martin/pull/3883>), [\#3890](<https://github.com/maplibre/martin/pull/3890>))
- *(ci)* more reliable CI ([\#3866](<https://github.com/maplibre/martin/pull/3866>), [\#3867](<https://github.com/maplibre/martin/pull/3867>), [\#3884](<https://github.com/maplibre/martin/pull/3884>), [\#3885](<https://github.com/maplibre/martin/pull/3885>))

## [2.0.0-beta.5](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.4...martin-v2.0.0-beta.5>) - 2026-10-29

> \[!NOTE\] This is the fifth beta of Martin 2.0. It has one breaking change relative to [2.0.0-beta.4](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.4>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- Rendered WebP tiles and static images are lossy at quality 80 instead of lossless, and JPEG goes from quality 75 to 80 ([\#3813](<https://github.com/maplibre/martin/pull/3813>)). The median rendered WebP tile went from 62.6 KB to 10.3 KB. Bytes and `ETag`s change once on upgrade. Set `styles.rendering.quality: { webp: lossless, jpeg: 75 }` for the previous output. See [quality](<https://maplibre.org/martin/sources-styles/rendering/#quality>).

### Added

- Martin serves its tiles, styles and rendered maps through the [OGC API](<https://maplibre.org/martin/ogc-api/>) under `/ogc`, for tools that only speak OGC, such as GDAL. It is in the default build, as the `ogcapi` feature. OGC API - Tiles serves every tile source as a collection, with tilesets and tile matrix sets ([\#3763](<https://github.com/maplibre/martin/pull/3763>), [\#3764](<https://github.com/maplibre/martin/pull/3764>)). OGC API - Styles lists the styles ([\#3800](<https://github.com/maplibre/martin/pull/3800>)), and `/ogc/api` serves the OpenAPI 3.1 definition ([\#3801](<https://github.com/maplibre/martin/pull/3801>)). With rendering enabled, OGC API - Maps draws styles and raster sources as PNG, JPEG or GeoTIFF images and map tiles ([\#3802](<https://github.com/maplibre/martin/pull/3802>), [\#3803](<https://github.com/maplibre/martin/pull/3803>), [\#3804](<https://github.com/maplibre/martin/pull/3804>), [\#3805](<https://github.com/maplibre/martin/pull/3805>), [\#3806](<https://github.com/maplibre/martin/pull/3806>)). The official OGC test suites run against Martin in CI ([\#3765](<https://github.com/maplibre/martin/pull/3765>), [\#3771](<https://github.com/maplibre/martin/pull/3771>), [\#3799](<https://github.com/maplibre/martin/pull/3799>)).
- `cog.stac` serves the imagery a STAC API such as [Earth Search](<https://earth-search.aws.element84.com/v1>) finds for each tile as one source, reprojected from each scene's UTM zone to Web Mercator ([\#3814](<https://github.com/maplibre/martin/pull/3814>), [\#3815](<https://github.com/maplibre/martin/pull/3815>), [\#3816](<https://github.com/maplibre/martin/pull/3816>)). See [Imagery from a STAC API](<https://maplibre.org/martin/sources-cog-files/#imagery-from-a-stac-api>).

```yaml
cog:
  aws_request_payer: true
  stac:
    naip:
      url: https://earth-search.aws.element84.com/v1
      collection: naip
      asset: image
      minzoom: 13
```

- `cog.tile_index` serves the COGs a `gdaltindex` GeoPackage lists as one source ([\#3820](<https://github.com/maplibre/martin/pull/3820>)). See [Imagery listed by a tile index](<https://maplibre.org/martin/sources-cog-files/#imagery-listed-by-a-tile-index>) and the [NAIP recipe](<https://maplibre.org/martin/recipe-cog-naip/>).
- COG sources re-encode their tiles with `format` (`png`, `webp` or `jpeg`), `quality` and `background` ([\#3822](<https://github.com/maplibre/martin/pull/3822>), [\#3823](<https://github.com/maplibre/martin/pull/3823>)). WebP at quality 80 is 5 to 12 times smaller than PNG on NAIP. See [Tile format](<https://maplibre.org/martin/sources-cog-files/#tile-format>).
- COGs stored in uncompressed strips are served, cut into 256 px tiles, and overviews can be pages that halve in size. A mosaic file without GeoTIFF tags is placed at its mosaic tile ([\#3728](<https://github.com/maplibre/martin/pull/3728>)).
- `martin cp --delete-meta KEY` deletes a metadata key, next to `--set-meta` ([\#1081](<https://github.com/maplibre/martin/issues/1081>), [\#3777](<https://github.com/maplibre/martin/pull/3777>)). `mbtiles meta-update` takes both flags ([\#3755](<https://github.com/maplibre/martin/pull/3755>)).
- FreeBSD 14.0+ binaries for x86\_64 and aarch64, and an `x86_64-unknown-freebsd-legacycpu` tarball ([\#3783](<https://github.com/maplibre/martin/pull/3783>)).
- `--features fips` builds Martin with FIPS 140-3 compliant TLS. No release binary is built with it. See [installation](<https://maplibre.org/martin/installation/>) ([\#3809](<https://github.com/maplibre/martin/pull/3809>)).

### Fixed

- `--order-by` no longer breaks tables without an id column, which includes every auto-published table unless `id_columns` is set. Before, all their tiles failed with an SQL syntax error ([\#3762](<https://github.com/maplibre/martin/pull/3762>)).
- Table `properties` keep the order the config lists them in. Before, they were sorted by name ([\#3810](<https://github.com/maplibre/martin/pull/3810>)).
- A source no longer advertises zooms above 30 in its TileJSON. It is capped with a warning naming the source ([\#3772](<https://github.com/maplibre/martin/pull/3772>)).
- A static image with a fractional pixel ratio, such as `@1.005x`, has its own size. Before, a cached `@1x` renderer answered it ([\#3753](<https://github.com/maplibre/martin/pull/3753>)).
- Rendered image encodes stay limited to the number of cores when clients disconnect, for example while a map is panned quickly ([\#3750](<https://github.com/maplibre/martin/pull/3750>)).
- A configuration error inside a `pmtiles`, `mbtiles`, `cog`, `geojson`, `styles`, `sprites` or `fonts` section points at the bad value instead of the section's first key ([\#3748](<https://github.com/maplibre/martin/pull/3748>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a build with `--features unstable-generate`, and its configuration may still change.

- [`martin test`](<https://maplibre.org/martin/martin-test/>) renders real rows through the `layers` of table sources in bulk mode, and keeps the result in a spec file ([\#3685](<https://github.com/maplibre/martin/pull/3685>), [\#3686](<https://github.com/maplibre/martin/pull/3686>), [\#3688](<https://github.com/maplibre/martin/pull/3688>), [\#3696](<https://github.com/maplibre/martin/pull/3696>), [\#3697](<https://github.com/maplibre/martin/pull/3697>), [\#3741](<https://github.com/maplibre/martin/pull/3741>), [\#3749](<https://github.com/maplibre/martin/pull/3749>)). `generate` finds a row for each path a feature can take through a layer, and reviews new and changed cases in the terminal. `run` shows how the cases changed after a change to the layers.
- Bulk mode matches tile mode more closely: halves round to even ([\#3766](<https://github.com/maplibre/martin/pull/3766>), [\#3778](<https://github.com/maplibre/martin/pull/3778>)), what lies on a tile's buffer edge is kept ([\#3767](<https://github.com/maplibre/martin/pull/3767>)), tiles for points and unclipped features are picked from the source geometry ([\#3780](<https://github.com/maplibre/martin/pull/3780>)), simplification keeps the first of equally far vertices ([\#3779](<https://github.com/maplibre/martin/pull/3779>)), unclipped features are whole in every tile any part reaches ([\#3731](<https://github.com/maplibre/martin/pull/3731>)), MultiPolygon parts that round onto each other merge ([\#3752](<https://github.com/maplibre/martin/pull/3752>)), a multipoint with an `EMPTY` part is kept ([\#3751](<https://github.com/maplibre/martin/pull/3751>)), and MLT is encoded with the configured `convert_to_mlt` settings ([\#3761](<https://github.com/maplibre/martin/pull/3761>)).
- A polygon ring in a tile that gets its whole polygon starts where `ST_AsMVTGeom` starts it. [`--mvt-quirk`](<https://maplibre.org/martin/martin-generate/#mvt-quirks>) `preserve-ring-start` keeps the source start, and `keep-unused-keys` lists every key the config gives a layer, as `ST_AsMVT` does ([\#3811](<https://github.com/maplibre/martin/pull/3811>), [\#3812](<https://github.com/maplibre/martin/pull/3812>)).
- Bulk mode stops on a geometry a tile cannot hold, such as a `GEOMETRYCOLLECTION` or `TRIANGLE`, naming the source and feature and printing a query that counts such rows. Before, it skipped them or drew a wrong point ([\#3756](<https://github.com/maplibre/martin/pull/3756>), [\#3757](<https://github.com/maplibre/martin/pull/3757>)).
- Bulk mode reads `--mbtiles-type`, `--skip-agg-tiles-hash`, `--set-meta` and `--delete-meta`. The flags it cannot read each get their own reason, and a config with `max_feature_count` is refused instead of silently ignored ([\#3840](<https://github.com/maplibre/martin/pull/3840>)).
- Bulk mode is faster on a Germany extract: CEL comparisons and boolean logic skip the interpreter (layered -9.6%) ([\#3830](<https://github.com/maplibre/martin/pull/3830>)), up to 4096 sort runs merge at once instead of 256 (plain -4.8%) ([\#3831](<https://github.com/maplibre/martin/pull/3831>)), and small polygons are checked without a grid (render CPU -8%) ([\#3832](<https://github.com/maplibre/martin/pull/3832>)).
- DuckDB sources (`unstable-duckdb`) no longer publish a configured table a second time, nor take the id of a broken one, so `points.1` can become `points` ([\#3692](<https://github.com/maplibre/martin/pull/3692>)).

### Other

- *(docs)* the OGC API and `martin test` with diagrams, five top-level tabs and a fuller troubleshooting page ([\#3773](<https://github.com/maplibre/martin/pull/3773>), [\#3741](<https://github.com/maplibre/martin/pull/3741>), [\#3743](<https://github.com/maplibre/martin/pull/3743>))
- *(deps)* update `mlt-core` to 0.22.1, `spreet` to 0.14 (dropping the unmaintained `ttf-parser` and `rustybuzz`), `oxipng`, `similar`, `vt100`, `roxmltree`, the Docker images and the pre-commit hooks, and bump `ctutils` past RUSTSEC-2026-0385 ([\#3833](<https://github.com/maplibre/martin/pull/3833>), [\#3781](<https://github.com/maplibre/martin/pull/3781>), [\#3797](<https://github.com/maplibre/martin/pull/3797>), [\#3790](<https://github.com/maplibre/martin/pull/3790>), [\#3789](<https://github.com/maplibre/martin/pull/3789>), [\#3788](<https://github.com/maplibre/martin/pull/3788>), [\#3792](<https://github.com/maplibre/martin/pull/3792>), [\#3791](<https://github.com/maplibre/martin/pull/3791>), [\#3784](<https://github.com/maplibre/martin/pull/3784>), [\#3785](<https://github.com/maplibre/martin/pull/3785>), [\#3754](<https://github.com/maplibre/martin/pull/3754>), [\#3740](<https://github.com/maplibre/martin/pull/3740>), [\#3730](<https://github.com/maplibre/martin/pull/3730>), [\#3798](<https://github.com/maplibre/martin/pull/3798>), [\#3839](<https://github.com/maplibre/martin/pull/3839>))
- *(ci)* faster and more reliable CI and benchmarks ([\#3793](<https://github.com/maplibre/martin/pull/3793>), [\#3760](<https://github.com/maplibre/martin/pull/3760>), [\#3782](<https://github.com/maplibre/martin/pull/3782>), [\#3739](<https://github.com/maplibre/martin/pull/3739>), [\#3747](<https://github.com/maplibre/martin/pull/3747>), [\#3774](<https://github.com/maplibre/martin/pull/3774>), [\#3775](<https://github.com/maplibre/martin/pull/3775>), [\#3794](<https://github.com/maplibre/martin/pull/3794>), [\#3795](<https://github.com/maplibre/martin/pull/3795>), [\#3796](<https://github.com/maplibre/martin/pull/3796>), [\#3819](<https://github.com/maplibre/martin/pull/3819>), [\#3835](<https://github.com/maplibre/martin/pull/3835>), [\#3836](<https://github.com/maplibre/martin/pull/3836>), [\#3837](<https://github.com/maplibre/martin/pull/3837>))

## [2.0.0-beta.4](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.3...martin-v2.0.0-beta.4>) - 2026-10-22

> \[!NOTE\] This is the fourth beta of Martin 2.0. It has four breaking changes relative to [2.0.0-beta.3](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.3>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- PostgreSQL sources need PostgreSQL 15 or newer, up from 12 ([\#3563](<https://github.com/maplibre/martin/pull/3563>)). See [migration](<https://maplibre.org/martin/migration-guide/#postgresql-sources-need-postgresql-15-and-postgis-35>).
- PMTiles and MBTiles tiles send `Cache-Control: max-age=0, stale-while-revalidate=86400` when no `cache_control` is configured. Before, they sent none ([\#3552](<https://github.com/maplibre/martin/pull/3552>)). A returning visitor's browser draws its cached tiles at once and revalidates them in the background, so a rewritten archive shows up on the next load. A quick zoom in and out on a Berlin archive over 4G went from 827 ms to 345 ms. Set `cache_control: no-cache` for the previous behaviour. See [migration](<https://maplibre.org/martin/migration-guide/#pmtiles-and-mbtiles-tiles-attach-the-cache-control-header-by-default>).
- COG sources are stable and part of the default build. Builds that pass `--features unstable-cog` pass `cog` instead ([\#3626](<https://github.com/maplibre/martin/pull/3626>)). See [migration](<https://maplibre.org/martin/migration-guide/#cargo-features-were-merged>).
- An auto-published PostgreSQL table no longer takes the id of a table that was skipped, so `roads.1` can become `roads`. A configured table is no longer published a second time when the catalog spells it in a different case ([\#3675](<https://github.com/maplibre/martin/pull/3675>)).

### Added

- COGs are read with the new [`cog-tiles`](<https://crates.io/crates/cog-tiles>) crate ([\#3620](<https://github.com/maplibre/martin/pull/3620>)). Gray and ZSTD COGs are served, PixelIsPoint files are placed correctly, and RGBA JPEG tiles are re-encoded as PNG. An image off the tile grid is skipped with a warning instead of being served shifted. Rotated, sheared or flipped images are rejected instead of being served misplaced.
- `cog.mosaics` serves many COG files, one per tile at a fixed zoom, as one source. `path` names each file with `{quadkey}`, or `{x}` and `{y}` with an optional `{z}` ([\#3621](<https://github.com/maplibre/martin/pull/3621>), [\#3626](<https://github.com/maplibre/martin/pull/3626>)). Files open on first use and are kept for `file_expiry`, or closed early after `file_idle_timeout`. See the [documentation](<https://maplibre.org/martin/sources-cog-files/#mosaic-of-many-cogs>).

```yaml
cog:
  mosaics:
    ortho:
      path: s3://my-bucket/ortho/{quadkey}.tif
      zoom: 16
```

- `postgres.order_by` (or `--order-by`) sorts table features by id, `id-asc` or `id-desc`, so `max_feature_count` drops a predictable set of features ([\#1455](<https://github.com/maplibre/martin/issues/1455>), [\#3572](<https://github.com/maplibre/martin/pull/3572>)).
- `styles.rendering.ambient_cache_size_mb` sizes MapLibre Native's own cache of fetched tiles, glyphs and sprites, or turns it off with `0` ([\#3609](<https://github.com/maplibre/martin/pull/3609>)). When a style's sources are Martin's own, that cache only costs CPU.
- `--cache-size` and `mbtiles` size flags take human-readable sizes such as `512MB` or `1GiB`. A bare number is still MB ([\#3596](<https://github.com/maplibre/martin/pull/3596>)).
- `mbtiles` installs with `cargo binstall` ([\#3570](<https://github.com/maplibre/martin/pull/3570>)).

### Fixed

- Martin refuses to start on an SRID PostGIS has no code for (outside 1 to 999999) and on an unknown placeholder in a source id format. Before, both failed later or published broken sources ([\#3678](<https://github.com/maplibre/martin/pull/3678>)).
- A configuration error in a top-level server key such as `cors` or `observability` points at the bad value instead of the key ([\#3695](<https://github.com/maplibre/martin/pull/3695>)).
- A PMTiles file under a polled object-store prefix that is also listed in `pmtiles.sources` is served once, under its configured id and settings. Before, the prefix poller replaced it with a default source ([\#3452](<https://github.com/maplibre/martin/issues/3452>), [\#3594](<https://github.com/maplibre/martin/pull/3594>)). Remote COG prefixes get the same fix.
- Martin builds with GCC 16 and newer clang (`libdeflater` 1.26.1) ([\#3608](<https://github.com/maplibre/martin/issues/3608>), [\#3623](<https://github.com/maplibre/martin/pull/3623>)).

### Performance

- The base Docker images ship PGO-optimized binaries (and BOLT on x86\_64). PostGIS throughput rose by 3 to 7% ([\#3569](<https://github.com/maplibre/martin/pull/3569>)).
- A configured table without `geometry_type` keeps its column's geometry type, so its tile query skips `ST_CurveToLine` ([\#3668](<https://github.com/maplibre/martin/pull/3668>)).

### Unstable

> \[!WARNING\] None of this is in the release binaries. It needs a build with `--features unstable-generate`, and its configuration may still change.

- `martin cp --mode bulk` reads each table once and builds the whole tileset itself, as MBTiles or PMTiles, using a method adapted from [Planetiler](<https://github.com/onthegomap/planetiler>). See [Generating Tilesets](<https://maplibre.org/martin/martin-generate/>) ([\#3510](<https://github.com/maplibre/martin/pull/3510>), [\#3511](<https://github.com/maplibre/martin/pull/3511>), [\#3512](<https://github.com/maplibre/martin/pull/3512>), [\#3513](<https://github.com/maplibre/martin/pull/3513>), [\#3514](<https://github.com/maplibre/martin/pull/3514>), [\#3515](<https://github.com/maplibre/martin/pull/3515>), [\#3517](<https://github.com/maplibre/martin/pull/3517>), [\#3553](<https://github.com/maplibre/martin/pull/3553>), [\#3554](<https://github.com/maplibre/martin/pull/3554>), [\#3629](<https://github.com/maplibre/martin/pull/3629>)).
- PostgreSQL table sources take [`layers`](<https://maplibre.org/martin/sources-pg-layers/>) with CEL `where`, zoom and id expressions, attribute maps, per-feature `rules` and `sort_by` ([\#3547](<https://github.com/maplibre/martin/pull/3547>), [\#3555](<https://github.com/maplibre/martin/pull/3555>), [\#3556](<https://github.com/maplibre/martin/pull/3556>), [\#3557](<https://github.com/maplibre/martin/pull/3557>), [\#3558](<https://github.com/maplibre/martin/pull/3558>), [\#3559](<https://github.com/maplibre/martin/pull/3559>), [\#3617](<https://github.com/maplibre/martin/pull/3617>)). The server tiles a table with `layers` through the same engine, in prefetched blocks ([\#3548](<https://github.com/maplibre/martin/pull/3548>), [\#3632](<https://github.com/maplibre/martin/pull/3632>), [\#3633](<https://github.com/maplibre/martin/pull/3633>), [\#3651](<https://github.com/maplibre/martin/pull/3651>)), and applies a layer's `geometry` and `where` in the table query ([\#3660](<https://github.com/maplibre/martin/pull/3660>), [\#3661](<https://github.com/maplibre/martin/pull/3661>), [\#3662](<https://github.com/maplibre/martin/pull/3662>), [\#3663](<https://github.com/maplibre/martin/pull/3663>), [\#3671](<https://github.com/maplibre/martin/pull/3671>)).
- Bulk mode is faster: RDP ranks each feature once ([\#3622](<https://github.com/maplibre/martin/pull/3622>)), tables are read over ctid ranges on several connections ([\#3643](<https://github.com/maplibre/martin/pull/3643>)) and views split by `abs(id) % 32` ([\#3659](<https://github.com/maplibre/martin/pull/3659>)), and the external sort, merge and encode do less work ([\#3618](<https://github.com/maplibre/martin/pull/3618>), [\#3619](<https://github.com/maplibre/martin/pull/3619>), [\#3624](<https://github.com/maplibre/martin/pull/3624>), [\#3650](<https://github.com/maplibre/martin/pull/3650>), [\#3652](<https://github.com/maplibre/martin/pull/3652>), [\#3653](<https://github.com/maplibre/martin/pull/3653>), [\#3669](<https://github.com/maplibre/martin/pull/3669>), [\#3682](<https://github.com/maplibre/martin/pull/3682>), [\#3684](<https://github.com/maplibre/martin/pull/3684>)).
- Bulk mode fixes: `--bbox` keeps every feature of the tiles it touches and stays inside +-180 ([\#3699](<https://github.com/maplibre/martin/pull/3699>), [\#3704](<https://github.com/maplibre/martin/pull/3704>)), and keeps rows of tables in projected CRSs ([\#3657](<https://github.com/maplibre/martin/pull/3657>)). Engine-served tiles read past the buffer edge ([\#3658](<https://github.com/maplibre/martin/pull/3658>)), and `max_feature_count` with a layer `where` or `geometry` is refused ([\#3656](<https://github.com/maplibre/martin/pull/3656>)). Signals, encodings, discovery warnings and scan timeouts are handled ([\#3606](<https://github.com/maplibre/martin/pull/3606>)).
- DuckDB sources (`unstable-duckdb`) refuse an unknown `source_id_format` placeholder at config load ([\#3691](<https://github.com/maplibre/martin/pull/3691>)).

### Other

- Log lines carry their values as structured fields, such as `cache.name` or `tile.coord`, instead of inside the message ([\#3602](<https://github.com/maplibre/martin/pull/3602>)).
- *(docs)* diagrams across the source, MBTiles and postprocessing pages, the architecture of bulk mode, and fixed changelog anchors ([\#3584](<https://github.com/maplibre/martin/pull/3584>), [\#3585](<https://github.com/maplibre/martin/pull/3585>), [\#3586](<https://github.com/maplibre/martin/pull/3586>), [\#3588](<https://github.com/maplibre/martin/pull/3588>), [\#3571](<https://github.com/maplibre/martin/pull/3571>), [\#3627](<https://github.com/maplibre/martin/pull/3627>), [\#3561](<https://github.com/maplibre/martin/pull/3561>))
- *(deps)* update `mlt-core` to 0.22.0, `pmtiles` to 0.25, `serde-saphyr` to v2, `rstest`, the AWS crates, `map-tile-toolkit` (now in this repository), the Docker images, the frontend's npm dependencies and the GitHub Actions, and bump crates past RUSTSEC advisories ([\#3712](<https://github.com/maplibre/martin/pull/3712>), [\#3705](<https://github.com/maplibre/martin/pull/3705>), [\#3706](<https://github.com/maplibre/martin/pull/3706>), [\#3708](<https://github.com/maplibre/martin/pull/3708>), [\#3709](<https://github.com/maplibre/martin/pull/3709>), [\#3710](<https://github.com/maplibre/martin/pull/3710>), [\#3711](<https://github.com/maplibre/martin/pull/3711>), [\#3713](<https://github.com/maplibre/martin/pull/3713>), [\#3714](<https://github.com/maplibre/martin/pull/3714>), [\#3715](<https://github.com/maplibre/martin/pull/3715>), [\#3598](<https://github.com/maplibre/martin/pull/3598>), [\#3611](<https://github.com/maplibre/martin/pull/3611>), [\#3601](<https://github.com/maplibre/martin/pull/3601>), [\#3600](<https://github.com/maplibre/martin/pull/3600>), [\#3648](<https://github.com/maplibre/martin/pull/3648>), [\#3575](<https://github.com/maplibre/martin/pull/3575>), [\#3576](<https://github.com/maplibre/martin/pull/3576>), [\#3597](<https://github.com/maplibre/martin/pull/3597>), [\#3616](<https://github.com/maplibre/martin/pull/3616>), [\#3703](<https://github.com/maplibre/martin/pull/3703>), [\#3574](<https://github.com/maplibre/martin/pull/3574>), [\#3577](<https://github.com/maplibre/martin/pull/3577>), [\#3599](<https://github.com/maplibre/martin/pull/3599>), [\#3607](<https://github.com/maplibre/martin/pull/3607>), [\#3645](<https://github.com/maplibre/martin/pull/3645>), [\#3681](<https://github.com/maplibre/martin/pull/3681>))
- *(ci)* faster and cheaper CI, release binaries built nightly, and pre-commit hooks run with prek ([\#3528](<https://github.com/maplibre/martin/pull/3528>), [\#3541](<https://github.com/maplibre/martin/pull/3541>), [\#3551](<https://github.com/maplibre/martin/pull/3551>), [\#3564](<https://github.com/maplibre/martin/pull/3564>), [\#3565](<https://github.com/maplibre/martin/pull/3565>), [\#3566](<https://github.com/maplibre/martin/pull/3566>), [\#3567](<https://github.com/maplibre/martin/pull/3567>), [\#3573](<https://github.com/maplibre/martin/pull/3573>), [\#3680](<https://github.com/maplibre/martin/pull/3680>))

## [2.0.0-beta.3](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.2...martin-v2.0.0-beta.3>) - 2026-10-09

> \[!NOTE\] This is the third beta of Martin 2.0. It has three breaking changes relative to [2.0.0-beta.2](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.2>), listed below. If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Breaking changes

- The prebuilt x86\_64 binaries, Debian package and Docker images require an x86-64-v3 CPU (AVX2, BMI2, FMA; Intel Haswell or AMD Excavator, 2015 or newer) ([\#3464](<https://github.com/maplibre/martin/pull/3464>)). See [migration](<https://maplibre.org/martin/migration-guide/#x86_64-binaries-require-an-x86-64-v3-cpu>).
- Some cargo features were merged to save CI time and reduce complexity. `fonts`, `sprites` and `styles` are now `resources`, `hillshade`, `contour` and `geojson` are now `processing` while `mlt` is always on ([\#3466](<https://github.com/maplibre/martin/pull/3466>)). Only builds that pass `--features` or `--no-default-features` need to change. See [migration](<https://maplibre.org/martin/migration-guide/#cargo-features-were-merged>).
- Rendered PNG tiles and static images are indexed (palette) PNGs instead of RGBA, about a quarter of the size on basemap tiles ([\#3456](<https://github.com/maplibre/martin/pull/3456>)). Bytes and `ETag`s change once on upgrade. Set `styles.rendering.png_palette: false` for the previous output, or `png_palette: { max_colors: 64 }` to tune the palette (2 to 256, default 128).

### Added

- Rendered tiles answer `{y}@{n}x.{format}` for HiDPI clients such as Leaflet's `{r}`. `styles.rendering.max_pixel_ratio` (default 4) bounds `n` ([\#3453](<https://github.com/maplibre/martin/pull/3453>)).
- `styles.rendering.tile_size` renders 256 or 512 px tiles (default 512) ([\#3457](<https://github.com/maplibre/martin/pull/3457>)).
- Each tile worker keeps up to `styles.rendering.renderers_per_worker` renderers (default 8), so serving several styles no longer reloads a style on almost every request ([\#3454](<https://github.com/maplibre/martin/pull/3454>)). Every loaded renderer holds its own memory. Lower the value, or `max_pixel_ratio`, to save memory.
- `martin cp` gets better performance via `MbtilesBulkWriter` ([\#3496](<https://github.com/maplibre/martin/pull/3496>)).

### Fixed

- PMTiles object store log lines name the source they belong to ([\#3502](<https://github.com/maplibre/martin/pull/3502>)).
- `martin cp` without `--bbox` copies the source's bounds again instead of the whole world, as `--help` says. It has done the latter since 1.1.0 ([\#3489](<https://github.com/maplibre/martin/pull/3489>)).
- `martin cp` refuses an inverted `--bbox` with an error instead of panicking ([\#3497](<https://github.com/maplibre/martin/pull/3497>)).
- `martin cp` exits right after Ctrl+C instead of waiting out a 10 s drain timeout and losing the unsaved batch ([\#3498](<https://github.com/maplibre/martin/pull/3498>)).
- Tile responses send `Vary: Accept-Encoding`, so shared caches such as nginx no longer hand one client's encoding to everyone ([\#3520](<https://github.com/maplibre/martin/pull/3520>)).
- A tile request answers `304` when a proxy has weakened the `ETag` (`W/"..."`) ([\#3521](<https://github.com/maplibre/martin/pull/3521>)).
- A font stack takes each shared character from its first font. Before, MapLibre drew them in the last one ([\#3524](<https://github.com/maplibre/martin/pull/3524>)).
- MLT tiles are no longer detected as MVT, which broke the catalog, the web UI inspector and `Accept: application/vnd.maplibre-tile` ([\#3486](<https://github.com/maplibre/martin/pull/3486>)), nor as JPEG XL, which stopped MBTiles files from loading ([\#3522](<https://github.com/maplibre/martin/pull/3522>)).
- Martin no longer crashes with SIGBUS, or serves the wrong bytes, when a served PMTiles archive is rewritten in place ([\#3487](<https://github.com/maplibre/martin/pull/3487>)).
- A remote PMTiles source whose leaf directories moved reloads instead of failing with `Invalid gzip header` ([\#3450](<https://github.com/maplibre/martin/pull/3450>)).

### Performance

- Composite tiles (`/a,b/{z}/{x}/{y}`) are cached in the encoding the client receives instead of being merged and compressed on every request. CPU per request went from 2,504 µs to 72 µs on a Berlin extract. Each composite takes one more cache entry per encoding ([\#3523](<https://github.com/maplibre/martin/pull/3523>)).
- Font glyph ranges are cached compressed. CPU per request dropped from 553 µs to 38 µs for gzip, and bodies are smaller ([\#3472](<https://github.com/maplibre/martin/pull/3472>)).
- `martin cp` writes MBTiles with the bulk writer. Copying 349,525 PNG tiles into a dedup-id file went from 218 s to 76 s ([\#3500](<https://github.com/maplibre/martin/pull/3500>)). MBTiles inserts also hash each tile once instead of three times ([\#3474](<https://github.com/maplibre/martin/pull/3474>)).
- Local COG tiles are read from one open file handle, which cut CPU per tile from 102 µs to 35 µs for JPEG COGs ([\#3477](<https://github.com/maplibre/martin/pull/3477>)).
- Decoded and re-encoded tiles carry no spare buffer capacity, which reduces tile cache memory by about 17% ([\#3473](<https://github.com/maplibre/martin/pull/3473>)).
- Rendered images are encoded off the actix workers ([\#3460](<https://github.com/maplibre/martin/pull/3460>)), and source resolution and `Accept` parsing allocate less per request ([\#3467](<https://github.com/maplibre/martin/pull/3467>), [\#3468](<https://github.com/maplibre/martin/pull/3468>)).

### Other

- *(deps)* update `mlt-core` to 0.19.0, `hotpath` (with `hotpath-cloud` enabled), `lucide-react`, `maplibre-gl`, the frontend's npm dependencies and the GitHub Actions ([\#3483](<https://github.com/maplibre/martin/pull/3483>), [\#3461](<https://github.com/maplibre/martin/pull/3461>), [\#3504](<https://github.com/maplibre/martin/pull/3504>), [\#3494](<https://github.com/maplibre/martin/pull/3494>), [\#3484](<https://github.com/maplibre/martin/pull/3484>), [\#3478](<https://github.com/maplibre/martin/pull/3478>), [\#3447](<https://github.com/maplibre/martin/pull/3447>), [\#3449](<https://github.com/maplibre/martin/pull/3449>))
- *(ci)* fmt, lint and pre-commit updates ([\#3491](<https://github.com/maplibre/martin/pull/3491>), [\#3476](<https://github.com/maplibre/martin/pull/3476>))

## [2.0.0-beta.2](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.1...martin-v2.0.0-beta.2>) - 2026-10-01

> \[!IMPORTANT\] This release contains the fix for https://github.com/maplibre/martin/security/advisories/GHSA-5xxm-54w8-h85j Which is an fairly trivial DOS attack IF your operating system has out of date dependencies. Docker is not affected, only binary installations.

### Fixed

- clippy issues ([\#3442](<https://github.com/maplibre/martin/pull/3442>))
- various dependency updates ([\#3441](<https://github.com/maplibre/martin/pull/3441>), [\#3436](<https://github.com/maplibre/martin/pull/3436>), [\#3439](<https://github.com/maplibre/martin/pull/3439>), [\#3438](<https://github.com/maplibre/martin/pull/3438>))

## [2.0.0-beta.1](<https://github.com/maplibre/martin/compare/martin-v2.0.0-beta.0...martin-v2.0.0-beta.1>) - 2026-09-30

> \[!NOTE\] This is the second beta of Martin 2.0. Nothing breaks relative to [2.0.0-beta.0](<https://github.com/maplibre/martin/releases/tag/martin-v2.0.0-beta.0>). If you are coming from 1.x, read the [migration guide](<https://maplibre.org/martin/migration-guide/>) first.

### Added

- DuckDB GeoParquet sources and DuckDB database tables accept a CQL2 `filter`, the same way PostgreSQL sources already do ([\#1659](<https://github.com/maplibre/martin/issues/1659>), [\#3409](<https://github.com/maplibre/martin/pull/3409>)). Only matching rows are served, and bounds are computed from those rows. An empty or malformed filter fails at startup. See the [documentation](<https://maplibre.org/martin/sources-duckdb/#filtering-rows>).

```yaml
duckdb:
  sources:
    - geoparquet: /data/buildings.parquet
      filter: height > 20 AND type = 'residential'
```

### Performance

- Martin tells MVT from MLT and JSON in a gzip or zlib tile from its first decompressed bytes instead of decompressing the whole tile ([\#3429](<https://github.com/maplibre/martin/pull/3429>)). MBTiles sources open faster, and `mbtiles unpack` of a Berlin OpenMapTiles archive went from 448 ms to 275 ms.
- *(srv)* make the graceful shutdown timeout configurable ([\#3430](<https://github.com/maplibre/martin/pull/3430>))

### Other

- *(config)* internal cleanups of how file-backed sections and one-or-many fields are parsed ([\#3424](<https://github.com/maplibre/martin/pull/3424>), [\#3425](<https://github.com/maplibre/martin/pull/3425>))
- *(deps)* update `utoipa` to v6, `mlt-core` to 0.16.0 and the frontend's npm dependencies ([\#3411](<https://github.com/maplibre/martin/pull/3411>), [\#3418](<https://github.com/maplibre/martin/pull/3418>), [\#3420](<https://github.com/maplibre/martin/pull/3420>))

## [2.0.0-beta.0](<https://github.com/maplibre/martin/compare/martin-v1.16.1...martin-v2.0.0-beta.0>) - 2026-09-29

> \[!NOTE\] This is the first beta of Martin 2.0. Please try it against your setup and [report](<https://github.com/maplibre/martin/issues>) anything that breaks.
>
> \[!IMPORTANT\] Martin 2.0 removes options that 1.x deprecated, changes several defaults and raises the minimum PostGIS version. Read the [migration guide](<https://maplibre.org/martin/migration-guide/>) before upgrading.

### Breaking changes

> \[!WARNING\] Some removed settings are ignored silently rather than rejected. A leftover `DATABASE_URL`, `DEFAULT_SRID`, `PGSSL*` or `AWS_*` environment variable no longer has any effect, and an old cache key only gets the unrecognized-key warning while the cache falls back to its default size. Under v1.x, all of these are warnings, so if you startup on 1.16 does not have any, you can mostly relax and skip this section.

- `martin-cp` is now the `martin cp` subcommand ([\#3327](<https://github.com/maplibre/martin/pull/3327>)). See [migration](<https://maplibre.org/martin/migration-guide/#martin-cp-is-now-martin-cp>).
- The terminal dashboard is on by default when stdout is an interactive terminal. `--tui` was thus removed and replaced with `--no-tui` ([\#3329](<https://github.com/maplibre/martin/pull/3329>)). See [migration](<https://maplibre.org/martin/migration-guide/#the-terminal-dashboard-is-on-by-default>).
- `--webui` defaults to `enable`, which serves the web UI to loopback clients only instead of `disable` ([\#3328](<https://github.com/maplibre/martin/pull/3328>)). See [migration](<https://maplibre.org/martin/migration-guide/#the-web-ui-is-served-to-localhost-by-default>).
- Martin no longer reads `DATABASE_URL`, `DEFAULT_SRID`, `PGSSLCERT`, `PGSSLKEY` or `PGSSLROOTCERT`. Pass them on the command line or in the configuration file ([\#3371](<https://github.com/maplibre/martin/pull/3371>)). See [migration](<https://maplibre.org/martin/migration-guide/#postgresql-settings-come-from-the-command-line-or-the-configuration-file>).
- PostgreSQL sources need PostGIS 3.5 or newer ([\#3400](<https://github.com/maplibre/martin/pull/3400>)).
- Legacy `${VAR:default}` substitution was removed. Use `${VAR:-default}` instead. ([\#3351](<https://github.com/maplibre/martin/pull/3351>)).
- The deprecated cache keys `cache_size_mb`, `tile_cache_size_mb`, `directory_cache_size_mb` and `pmtiles.dir_cache_size_mb` are no longer supported ([\#3353](<https://github.com/maplibre/martin/pull/3353>)). See [migration](<https://maplibre.org/martin/migration-guide/#cache-sizes-have-one-spelling>).
- The legacy `AWS_*` environment variables and object storage keys are no longer read ([\#3363](<https://github.com/maplibre/martin/pull/3363>)). See [migration](<https://maplibre.org/martin/migration-guide/#object-storage-options-use-their-object_store-names>).
- `allow_http` defaults to `false` for PMTiles and COG, so `http://` sources must opt in ([\#3352](<https://github.com/maplibre/martin/pull/3352>)). See [migration](<https://maplibre.org/martin/migration-guide/#plain-http-sources-must-opt-in>).
- New normalized MBTiles files use `tiles_shallow` and `tiles_data` ([\#3367](<https://github.com/maplibre/martin/pull/3367>)). See [migration](<https://maplibre.org/martin/migration-guide/#normalized-mbtiles-files-use-tiles_shallow-and-tiles_data>).
- Rendering is not part of the default build. Use the `-full` Docker image or tarball ([\#2945](<https://github.com/maplibre/martin/pull/2945>)). See [migration](<https://maplibre.org/martin/migration-guide/#rendering-is-not-part-of-the-default-build>).
- The `martin-core`, `martin-tile-utils` and `mbtiles` crates change their public APIs. See [migration](<https://maplibre.org/martin/migration-guide/#for-users-of-the-crates>).

### Tile grids other than Web Mercator

A PostgreSQL table or function, an MBTiles file or a PMTiles file can now be served on a tile grid other than Web Mercator, such as a national grid or a polar one. Name the grid with `tile_grid` on the source, or on a PostgreSQL connection to cover all of its sources. Seven grids from the OGC Two Dimensional Tile Matrix Set registry are built in, and others can be defined in the configuration.

```yaml
postgres:
  tables:
    nz_roads:
      schema: public
      table: roads
      srid: 2193
      geometry_column: geom
      tile_grid: NZTM2000Quad
```

PostGIS does the projection, URLs stay the same, and Web Mercator sources serve what they did before.

> \[!TIP\] There are built-in grids such as `NZTM2000Quad` that need no `tile_grids` block. You can just name them via `tile_grid`.

See the [documentation](<https://maplibre.org/martin/tile-grids/>). Done in [\#3261](<https://github.com/maplibre/martin/pull/3261>) and [\#3365](<https://github.com/maplibre/martin/pull/3365>).

### Server-side rendering is stable

Server-side style rendering no longer carries the experimental label or its startup warning.

> \[!NOTE\] The default Docker image, the Linux-gnu tarballs and `cargo install` no longer include rendering. Use the `-full` Docker image (`:latest-full`, `:<version>-full`), a `-full` Linux-gnu tarball or `cargo install martin --features rendering`.

Done in [\#3354](<https://github.com/maplibre/martin/pull/3354>) and [\#2945](<https://github.com/maplibre/martin/pull/2945>).

### Faster startup

Martin now accepts connections while its sources load. A request for a source that is still loading waits for it, and `/health` and `/catalog` answer once the load is done, so readiness probes still mean ready. PostgreSQL discovery also does less work per table and overlaps with loading PostGIS. Done in [\#3398](<https://github.com/maplibre/martin/pull/3398>), [\#3399](<https://github.com/maplibre/martin/pull/3399>), [\#3400](<https://github.com/maplibre/martin/pull/3400>), [\#3389](<https://github.com/maplibre/martin/pull/3389>), [\#3394](<https://github.com/maplibre/martin/pull/3394>), [\#3396](<https://github.com/maplibre/martin/pull/3396>) and [\#3397](<https://github.com/maplibre/martin/pull/3397>).

### Unstable sources

> \[!CAUTION\] These sources are behind `unstable-*` Cargo features and may change in any release.

- *(unstable-duckdb)* serve `.duckdb` database files and GeoParquet, pass either as a positional argument, and hot reload local files ([\#3346](<https://github.com/maplibre/martin/pull/3346>), [\#3345](<https://github.com/maplibre/martin/pull/3345>), [\#3388](<https://github.com/maplibre/martin/pull/3388>)).
- *(unstable-cog)* discover and poll remote COG prefixes, and reload replaced remote objects ([\#3344](<https://github.com/maplibre/martin/pull/3344>), [\#3268](<https://github.com/maplibre/martin/pull/3268>)).

### Added

- *(duckdb)* hot reload for local GeoParquet + MLT postprocessing config ([\#3388](<https://github.com/maplibre/martin/pull/3388>))
- *(cp)* encode MLT from PostgreSQL rows ([\#3358](<https://github.com/maplibre/martin/pull/3358>))
- \[**breaking**\] stop reading the Postgres env vars ([\#3371](<https://github.com/maplibre/martin/pull/3371>))
- *(mbtiles)* \[**breaking**\] make dedup-id the default normalized schema ([\#3367](<https://github.com/maplibre/martin/pull/3367>))
- *(tile-grids)* build in the OGC registry's quad grids ([\#3365](<https://github.com/maplibre/martin/pull/3365>))
- \[**breaking**\] drop the legacy AWS env vars and config keys ([\#3363](<https://github.com/maplibre/martin/pull/3363>))
- serve sources on tile grids other than Web Mercator ([\#3261](<https://github.com/maplibre/martin/pull/3261>))
- \[**breaking**\] drop the deprecated cache keys ([\#3353](<https://github.com/maplibre/martin/pull/3353>))
- *(rendering)* mark server-side style rendering as stable ([\#3354](<https://github.com/maplibre/martin/pull/3354>))
- \[**breaking**\] drop the single-colon `${VAR:default}` substitution syntax ([\#3351](<https://github.com/maplibre/martin/pull/3351>))
- \[**breaking**\] default `allow_http` to `false` ([\#3352](<https://github.com/maplibre/martin/pull/3352>))
- *(duckdb)* serve tables and (z, x, y) macros of `.duckdb` database files ([\#3346](<https://github.com/maplibre/martin/pull/3346>))
- *(cog)* discover and poll remote COG prefixes ([\#3344](<https://github.com/maplibre/martin/pull/3344>))
- *(duckdb)* accept .parquet and .duckdb paths as CLI positional args ([\#3345](<https://github.com/maplibre/martin/pull/3345>))
- implement `--webui enable` (localhost-only) and make it the default ([\#3328](<https://github.com/maplibre/martin/pull/3328>))
- \[**breaking**\] show the dashboard by default in a terminal, `--no-tui` keeps the log ([\#3329](<https://github.com/maplibre/martin/pull/3329>))
- \[**breaking**\] merge `martin-cp` into `martin` as the `cp` subcommand ([\#3327](<https://github.com/maplibre/martin/pull/3327>))
- drop rendering from default features; ship it in a `-full` variant ([\#2945](<https://github.com/maplibre/martin/pull/2945>))
- *(cog)* detect and reload replaced remote objects ([\#3268](<https://github.com/maplibre/martin/pull/3268>))
- *(mbtiles)* \[**breaking**\] drop the hidden --verbose flag ([\#3377](<https://github.com/maplibre/martin/pull/3377>))
- *(mbtiles)* write the dedup-id normalized schema ([\#3366](<https://github.com/maplibre/martin/pull/3366>))

### Fixed

- *(reload)* flake fix: skip a file removed mid-rescan ([\#3403](<https://github.com/maplibre/martin/pull/3403>))
- *(srv)* merge gzip composites into one gzip member ([\#3382](<https://github.com/maplibre/martin/pull/3382>))
- *(srv)* answer HEAD on the style and font routes ([\#3384](<https://github.com/maplibre/martin/pull/3384>))
- *(rendering)* rebuild a render worker after a panic instead of losing it ([\#3375](<https://github.com/maplibre/martin/pull/3375>))
- *(tui)* pin the version the dashboard snapshots render ([\#3368](<https://github.com/maplibre/martin/pull/3368>))
- *(postgres)* skip a table PostGIS cannot convert to its tile grid ([\#3360](<https://github.com/maplibre/martin/pull/3360>))
- *(reload)* retry sources skipped by warn policy ([\#3340](<https://github.com/maplibre/martin/pull/3340>))
- *(object-store)* preserve remote URL components ([\#3342](<https://github.com/maplibre/martin/pull/3342>))
- *(object-store)* retain listings after transient failures ([\#3341](<https://github.com/maplibre/martin/pull/3341>))
- *(deps)* update npm dependencies ([\#3339](<https://github.com/maplibre/martin/pull/3339>))
- *(deps)* update npm dependencies ([\#3321](<https://github.com/maplibre/martin/pull/3321>))
- *(deps)* update dependency maplibre-gl to v6.8.0 ([\#3313](<https://github.com/maplibre/martin/pull/3313>))
- *(deps)* update npm dependencies ([\#3307](<https://github.com/maplibre/martin/pull/3307>))
- *(srv)* reject a transcode the source is configured not to perform ([\#3297](<https://github.com/maplibre/martin/pull/3297>))
- *(srv)* let an explicit Accept type outrank a `*/*` wildcard ([\#3296](<https://github.com/maplibre/martin/pull/3296>))
- *(webui)* request MLT tiles with an Accept header ([\#3295](<https://github.com/maplibre/martin/pull/3295>))
- oversized tiles in contour ([\#3292](<https://github.com/maplibre/martin/pull/3292>))
- *(mbtiles)* copy forwarded tile hashes in upper case ([\#3379](<https://github.com/maplibre/martin/pull/3379>))
- *(mbtiles)* recompute hashes when --hash-algorithm differs from the source ([\#3383](<https://github.com/maplibre/martin/pull/3383>))
- *(mbtiles)* compute tile hashes when copying from a dedup-id file ([\#3364](<https://github.com/maplibre/martin/pull/3364>))

### Other

- *(postgres)* \[**breaking**\] discover tables while PostGIS loads ([\#3400](<https://github.com/maplibre/martin/pull/3400>))
- *(postgres)* \[**breaking**\] split the discovered table state out of TableInfo ([\#3401](<https://github.com/maplibre/martin/pull/3401>))
- publish the sources of the initial load a chunk at a time ([\#3399](<https://github.com/maplibre/martin/pull/3399>))
- *(postgres)* check table privileges only on relations a source can come from ([\#3397](<https://github.com/maplibre/martin/pull/3397>))
- *(postgres)* read only the schemas a table source can come from ([\#3396](<https://github.com/maplibre/martin/pull/3396>))
- *(postgres)* less work per row in table tile queries ([\#3392](<https://github.com/maplibre/martin/pull/3392>))
- start serving while the sources load ([\#3398](<https://github.com/maplibre/martin/pull/3398>))
- *(postgres)* discover tables without the geometry\_columns views ([\#3394](<https://github.com/maplibre/martin/pull/3394>))
- *(srv)* skip the request span when the log filter drops it ([\#3391](<https://github.com/maplibre/martin/pull/3391>))
- *(pmtiles)* open local archives on the runtime's workers ([\#3393](<https://github.com/maplibre/martin/pull/3393>))
- *(postgres)* stop preparing a statement per table at startup ([\#3389](<https://github.com/maplibre/martin/pull/3389>))
- split AnySource into a two-layer enum ([\#3387](<https://github.com/maplibre/martin/pull/3387>))
- *(duckdb)* lint the feature and clarify CLI usage ([\#3381](<https://github.com/maplibre/martin/pull/3381>))
- *(martin-core)* \[**breaking**\] mark CatalogSourceEntry as non-exhaustive ([\#3378](<https://github.com/maplibre/martin/pull/3378>))
- clarify web UI modes and default ([\#3373](<https://github.com/maplibre/martin/pull/3373>))
- *(deps)* autoupdate pre-commit ([\#3370](<https://github.com/maplibre/martin/pull/3370>))
- dispatch tile sources through a closed AnySource enum ([\#3362](<https://github.com/maplibre/martin/pull/3362>))
- stop deep-cloning the source on every tile request ([\#3359](<https://github.com/maplibre/martin/pull/3359>))
- run the security scans from the CI workflow ([\#3357](<https://github.com/maplibre/martin/pull/3357>))
- publish the changelog as its own page ([\#3347](<https://github.com/maplibre/martin/pull/3347>))
- *(config)* fix directory\_walking snapshot on Windows ([\#3331](<https://github.com/maplibre/martin/pull/3331>))
- *(deps)* update rust crate mlt-core to 0.13.0 ([\#3320](<https://github.com/maplibre/martin/pull/3320>))
- *(config)* cover ConfigFileError diagnostics, ArgsError elision and OptOneMany scalars ([\#3315](<https://github.com/maplibre/martin/pull/3315>))
- *(tui)* take key handling out of the draw loop ([\#3317](<https://github.com/maplibre/martin/pull/3317>))
- *(logging)* build the subscriber apart from installing it ([\#3316](<https://github.com/maplibre/martin/pull/3316>))
- *(deps)* autoupdate pre-commit ([\#3303](<https://github.com/maplibre/martin/pull/3303>))
- *(unstable-cog)* cover the requirements a COG has to meet ([\#3300](<https://github.com/maplibre/martin/pull/3300>))
- *(hotpath)* only profile PRs labeled "bench" ([\#3299](<https://github.com/maplibre/martin/pull/3299>))
- refactor the caching subsystem with less cloning ([\#3294](<https://github.com/maplibre/martin/pull/3294>))
- *(pmtiles)* read local files in place instead of through object\_store ([\#3293](<https://github.com/maplibre/martin/pull/3293>))
- add a benchmark to make sure we don't regress on cache usage ops ([\#3291](<https://github.com/maplibre/martin/pull/3291>))
- reduce public API of `TileCoord` ([\#3290](<https://github.com/maplibre/martin/pull/3290>))
- Change to Box where no resizing is necessary ([\#3289](<https://github.com/maplibre/martin/pull/3289>))
- fix a few clippy lints findings ([\#3273](<https://github.com/maplibre/martin/pull/3273>))
- *(pmtiles)* share cached directories instead of copying them ([\#3402](<https://github.com/maplibre/martin/pull/3402>))
- *(postgres)* cover the TLS verifiers with an in-process handshake ([\#3318](<https://github.com/maplibre/martin/pull/3318>))
- migrate the test suite to integration tests ([\#3288](<https://github.com/maplibre/martin/pull/3288>))
- *(tile-utils)* cover the Format name and content-type round trips ([\#3314](<https://github.com/maplibre/martin/pull/3314>))

## [1.16.1](<https://github.com/maplibre/martin/compare/martin-v1.16.0...martin-v1.16.1>) - 2026-09-07

### Fixed

- generate the config schema identically on every OS ([\#3276](<https://github.com/maplibre/martin/pull/3276>))

## [1.16.0](<https://github.com/maplibre/martin/compare/martin-v1.15.0...martin-v1.16.0>) - 2026-09-06

### Aliases for fonts, sprites and tile sources

A style no longer has to spell out a combination of sources on every request. `fonts.aliases`, `sprites.aliases` and the top-level `aliases` block each name a combination of sources that a client requests like a single one: a named font stack served in the listed fallback order, one sprite name covering several sprite sources, and `/{alias}/{z}/{x}/{y}` serving exactly what `/{a},{b}` serves.

```yaml
aliases:
  basemap: [roads, buildings]
fonts:
  aliases:
    Noto Sans Stack: [Noto Sans Regular, Noto Sans Arabic Regular]
sprites:
  aliases:
    icons: [transit, poi]
```

An alias may only reference real sources, never another alias, and it may share the name of a source it references, so an existing name can gain fallbacks or icons without touching a single style. Every alias is validated at startup, listed in the catalog under its own name, and its cache keys are the expanded sources, so purging a source also drops what its aliases served. See the documentation for [tile](<https://maplibre.org/martin/sources-composite/>), [font](<https://maplibre.org/martin/sources-fonts/>) and [sprite](<https://maplibre.org/martin/sources-sprites/>) aliases. Done in [\#3229](<https://github.com/maplibre/martin/pull/3229>), [\#3210](<https://github.com/maplibre/martin/pull/3210>) and [\#3220](<https://github.com/maplibre/martin/pull/3220>).

### CQL2 filters on table sources

A table source serves every row of its table, and narrowing it down used to mean writing a function source that re-declares by hand what table discovery already knows. A configured table now takes a `filter` written in CQL2 text, which Martin validates at startup and translates to SQL for the tile query, so a typo fails at load rather than on the first tile.

```yaml
postgres:
  tables:
    large_cities:
      filter: population > 100000 AND name NOT LIKE 'Old %'
```

The filter also narrows the computed bounds, and two entries on the same table with different filters are two distinct sources instead of the duplicate they used to warn about. See the [documentation](<https://maplibre.org/martin/sources-pg-tables/>). Done in [\#3238](<https://github.com/maplibre/martin/pull/3238>).

### A terminal dashboard behind `--tui`

`martin --tui` turns the terminal Martin runs in into a live view of the server: the sources with their request counts and timings, the request rate, the tile requests of the last minute on a world map, and the log in a pane at the bottom, with `q` stopping the server. It is meant for the moments where Prometheus and Grafana are too much setup, such as a demo, a first run against a new database, or a look at a deployment over ssh. The flag refuses a stdout that is not a terminal, so a service or a container keeps its plain log stream. See the [documentation](<https://maplibre.org/martin/run-with-cli/>). Done in [\#3244](<https://github.com/maplibre/martin/pull/3244>).

### Added

- *(unstable-cog)* an explicitly configured remote HTTP or S3-compatible COG object is read through a new async, range-based reader over the object-store configuration PMTiles uses, so authentication, endpoint, proxy and client options carry over, credentials are redacted from logs, errors and `--save-config` output, and malformed metadata is an error rather than a panic. This is a step of [\#875](<https://github.com/maplibre/martin/issues/875>): such an object is loaded once at startup, and replacement detection, remote prefix listing and the matching docs are not yet implemented ([\#3266](<https://github.com/maplibre/martin/pull/3266>))
- *(unstable-duckdb)* GeoParquet sources became usable on the datasets they are meant for. Locations accept `s3`, `gs`, `gcs`, `r2`, `az`, `azure`, `abfss` and `hf` URLs on top of `http(s)` and are handed to DuckDB to read: an `s3://` path (see Overture Maps documentation) could not be configured at all before, and DuckDB expands globs over it but not over plain HTTP, so one source can cover a dataset split across part files. Tile queries then prune row groups with the file's covering bbox, so a tile reads the parts of the file that can contain it instead of all of them. duckdb lacks this due to the interop between `duckdb-spatial` \<-\> `duckdb-parquet` this would require by default. ([\#3214](<https://github.com/maplibre/martin/pull/3214>), [\#3215](<https://github.com/maplibre/martin/pull/3215>))
- *(discovery)* an opt-in `recursive: true` next to `paths` for the mbtiles, pmtiles, cog and geojson kinds. A nested file is published under its path relative to the scanned directory with `/` replaced by `.`, so `2024/roads.pmtiles` becomes `2024.roads` and no existing id moves. The watcher follows the same flag ([\#3203](<https://github.com/maplibre/martin/pull/3203>))
- *(sprites, styles)* `collections`, which publishes every directory inside a listed root as its own source: a sprite per directory, and every `.json` inside one as `<directory>.<file>`. That is a per-project layout in one line of config, without the single merged sprite a recursive `paths` entry produces ([\#3230](<https://github.com/maplibre/martin/pull/3230>))
- *(cache)* a second cache entry keyed by the negotiated encoding, so a tile a source hands over uncompressed is no longer compressed again on every request. On a warm cache against PostgreSQL sources, `get_tile_content` dropped from 107 µs to 29 µs on average and throughput rose from 103k to 114k req/s ([\#3211](<https://github.com/maplibre/martin/pull/3211>))
- *(postgres)* an overloaded function is one source that routes on the request: a bare URL runs the queryless variant, a URL with a query string the query-taking one, and any further variant becomes its own source with a `.1` suffix. Previously whichever variant the discovery query listed last won, behind a warning nobody could act on ([\#3243](<https://github.com/maplibre/martin/pull/3243>))
- *(postgres)* functions returning gzip- or zlib-compressed tiles are detected by magic bytes and passed through to clients that accept the encoding, instead of being compressed a second time ([\#3236](<https://github.com/maplibre/martin/pull/3236>))
- *(postgres)* a function's key column is served as the tile ETag instead of a hash of the tile bytes, which was never stable for a PostGIS tile since PostgreSQL does not fix feature order without an `ORDER BY` ([\#3219](<https://github.com/maplibre/martin/pull/3219>))
- *(postgres)* `postgres.connection_retries` (`--pg-connection-retries`) retries the first connection once per second, 30 times by default, so Martin no longer exits when the database is not accepting connections yet a few seconds into a container stack boot. A wrong password or database name still fails at once ([\#3231](<https://github.com/maplibre/martin/pull/3231>))
- *(cache)* a per-connection `postgres.cache` and a per-kind `cache` in the `mbtiles`, `pmtiles`, `cog`, `geojson`, `duckdb` and `passthrough` blocks, layered over the global bounds. Keeping a whole discovered schema or kind out of the cache no longer means declaring every source ([\#3221](<https://github.com/maplibre/martin/pull/3221>), [\#3223](<https://github.com/maplibre/martin/pull/3223>))
- *(martin-cp)* copying zoom by zoom and skipping the tiles below an empty tile, wherever the source promises that an empty tile only has empty tiles below it, which PostgreSQL table sources do. On the test database's `table_source` over z0-z10, a world-bbox run went from 243 s and 1,398,101 fetched tiles to 11 s and 15,557, writing the same 14,619 tiles ([\#3208](<https://github.com/maplibre/martin/pull/3208>))
- *(mbtiles)* a startup warning naming the missing `CREATE UNIQUE INDEX` when a served file has no index on `(zoom_level, tile_column, tile_row)`, which made every tile request scan the table ([\#3234](<https://github.com/maplibre/martin/pull/3234>))
- *(mbtiles)* every hash is computed with the algorithm the file records in `hash_algorithm`, and every file the tool creates records one. `fnv1a`, `xxh64`, `xxh3` and tippecanoe's `fnv1a-decimal` join `md5`, which stays the meaning of a file without the key ([\#3262](<https://github.com/maplibre/martin/pull/3262>))
- *(mbtiles)* `copy` takes any number of source files before the destination and copies them in order, with `--on-duplicate` deciding which file wins ([\#3239](<https://github.com/maplibre/martin/pull/3239>))
- *(mbtiles)* progress for the long commands: a bar for `unpack`, a running tile count for `pack`, and a spinner with the elapsed time for `copy`, `diff`, `apply-patch` and `validate`. Nothing is drawn when stderr is not a terminal ([\#3235](<https://github.com/maplibre/martin/pull/3235>))

### Fixed

- *(duckdb)* cast or drop the property columns `ST_AsMVT` cannot encode, instead of failing the tile ([\#3213](<https://github.com/maplibre/martin/pull/3213>))
- *(contour)* run traced tiles through the MLT transcoder, so a contour source honours `convert_to_mlt` ([\#3202](<https://github.com/maplibre/martin/pull/3202>))
- *(reload)* apply the global cache zoom bounds to discovered files ([\#3222](<https://github.com/maplibre/martin/pull/3222>))
- *(mbtiles)* drop the kind-level `convert_to_hillshade` and `convert_to_contour` fields, which an inherited value would also have applied to sources that cannot be shaded ([\#3199](<https://github.com/maplibre/martin/pull/3199>))
- *(reload)* recover when a project or collection directory is removed mid-rescan, and recheck when a new directory appears ([\#3263](<https://github.com/maplibre/martin/pull/3263>), [\#3258](<https://github.com/maplibre/martin/pull/3258>), [\#3240](<https://github.com/maplibre/martin/pull/3240>))
- address misc static-analysis findings across docs, justfile, UI and tile-utils ([\#3259](<https://github.com/maplibre/martin/pull/3259>))
- *(deps)* update npm dependencies ([\#3249](<https://github.com/maplibre/martin/pull/3249>), [\#3205](<https://github.com/maplibre/martin/pull/3205>))

### Other

- *(postgres)* startup and query work that is not needed is skipped: only geometry columns that can hold arcs are linearized, the catalog queries for source kinds nothing publishes are not run, and the reload poll starts one interval after init ([\#3224](<https://github.com/maplibre/martin/pull/3224>), [\#3225](<https://github.com/maplibre/martin/pull/3225>), [\#3226](<https://github.com/maplibre/martin/pull/3226>))
- *(pmtiles)* extract the shared object-store configuration the remote COG reader builds on ([\#3242](<https://github.com/maplibre/martin/pull/3242>))
- *(config)* classify source paths through a `SourceLocation` type ([\#3218](<https://github.com/maplibre/martin/pull/3218>)) and enable the serde\_json `preserve_order` that cql2 requires ([\#3241](<https://github.com/maplibre/martin/pull/3241>))
- CI and lints: clippy fixes, a lighter `gen-schemas`, a shorter pipeline, a Windows-only unit test job that passes again, and some hardening and codeql cleanup ([\#3272](<https://github.com/maplibre/martin/pull/3272>), [\#3265](<https://github.com/maplibre/martin/pull/3265>), [\#3267](<https://github.com/maplibre/martin/pull/3267>), [\#3269](<https://github.com/maplibre/martin/pull/3269>), [\#3256](<https://github.com/maplibre/martin/pull/3256>))
- *(deps)* cargo and npm dependency updates and pre-commit autoupdates ([\#3253](<https://github.com/maplibre/martin/pull/3253>), [\#3233](<https://github.com/maplibre/martin/pull/3233>), [\#3204](<https://github.com/maplibre/martin/pull/3204>), [\#3201](<https://github.com/maplibre/martin/pull/3201>))
- *(docs)* the cache zoom default is overridable per source, not per source type ([\#3198](<https://github.com/maplibre/martin/pull/3198>))

## [1.15.0](<https://github.com/maplibre/martin/compare/martin-v1.14.0...martin-v1.15.0>) - 2026-08-31

### Hillshade postprocessing

Martin can now bake a hillshade from a source serving Mapzen normal tiles, so clients get shaded relief instead of a normal map they have to shade themselves.

```yaml
passthrough:
  sources:
    terrain:
      url: https://elevation-tiles-prod.s3.amazonaws.com/normal/{z}/{x}/{y}.png
      maxzoom: 14
      convert_to_hillshade: auto
```

`auto` bakes with the defaults, a map of settings overrides light angle, exaggeration, contrast, banding and output format (`png`, `webp` or `jxl`). It is a per-source key only, since an inherited value would also reach sources that cannot be shaded. Baking reads a 3x3 neighborhood so tiles do not have seams at their edges, and caches the normal maps rather than the baked output. See the [documentation](<https://maplibre.org/martin/postprocessing/hillshade/>). Done in [\#3180](<https://github.com/maplibre/martin/pull/3180>).

### Contour postprocessing

`convert_to_contour` traces contour lines from a source serving Mapzen Terrarium elevation tiles and serves them as MVT. Each tile has one `contour` layer of linestrings tagged with their elevation (`ele`) and whether they are a major line (`major`), with the interval per zoom set by `zoom_intervals`. Unlike hillshade the output is vector, so the client styles and labels the lines itself. See the [documentation](<https://maplibre.org/martin/postprocessing/contour/>). Done in [\#3183](<https://github.com/maplibre/martin/pull/3183>).

### Added

- JPEG XL: `jxl` tiles are detected and decoded (via `jxl-oxide`), and hillshade can encode its output as lossless JPEG XL (via `zune-jpegxl`), which is usually smaller than PNG or lossless WebP ([\#3181](<https://github.com/maplibre/martin/pull/3181>))
- *(cache-control)* per-source `Cache-Control` overrides on top of the server-wide default. A composite request only uses one if all of its sources are configured with the same value ([\#3167](<https://github.com/maplibre/martin/pull/3167>), [\#3148](<https://github.com/maplibre/martin/pull/3148>))
- *(postgres)* `--ssl-cert` and `--ssl-key` flags for the client certificate and key, mirroring `--ca-root-file` ([\#3150](<https://github.com/maplibre/martin/pull/3150>) by [@reddynitish](<https://github.com/reddynitish>))
- *(config)* warn once at startup when Martin falls back to a legacy Postgres env var (`DATABASE_URL`, `DEFAULT_SRID`, `PGSSLCERT`, `PGSSLKEY`, `PGSSLROOTCERT`), naming the config key that replaces it. All five keep working, the removal is deferred to v2 ([\#3151](<https://github.com/maplibre/martin/pull/3151>) by [@reddynitish](<https://github.com/reddynitish>))

### Fixed

- *(mbtiles)* avoid a full tiles scan when computing min/max zoom. Startup on a 5M tile file drops from 367ms to 203ms flat, and from 1650ms to 203ms normalized ([\#3185](<https://github.com/maplibre/martin/pull/3185>))
- *(catalog)* serialize the catalog in a stable key order, so `/catalog` no longer differs between restarts ([\#3189](<https://github.com/maplibre/martin/pull/3189>))
- *(fonts)* redirect glyph URLs ending in `.pbf` instead of answering 404, so OpenMapTiles styles work unedited ([\#3187](<https://github.com/maplibre/martin/pull/3187>))
- *(pmtiles)* pick up the ECS and EKS credential env vars, so S3 sources use the task role on Fargate and EKS ([\#3165](<https://github.com/maplibre/martin/pull/3165>))
- *(reload)* keep per-source `convert_to_*` overrides for file-backed ([\#3160](<https://github.com/maplibre/martin/pull/3160>)) and Postgres ([\#3144](<https://github.com/maplibre/martin/pull/3144>)) sources
- *(config)* gate the `resolve_process_config` imports on `_process` ([\#3191](<https://github.com/maplibre/martin/pull/3191>))
- fix cors logging logging `unrecognizable` ([\#3136](<https://github.com/maplibre/martin/pull/3136>))
- *(deps)* update npm dependencies ([\#3177](<https://github.com/maplibre/martin/pull/3177>), [\#3175](<https://github.com/maplibre/martin/pull/3175>))

### Other

- *(pmtiles)* open file sources concurrently and share one client per store ([\#3131](<https://github.com/maplibre/martin/pull/3131>))
- Reload and config refactors: the reloader is now the single writer of Postgres sources, the tile reloaders moved into `TileReloaders`, file source ids resolve before the sources open, and `Discovery::discover` returns its warnings ([\#3130](<https://github.com/maplibre/martin/pull/3130>), [\#3178](<https://github.com/maplibre/martin/pull/3178>), [\#3190](<https://github.com/maplibre/martin/pull/3190>), [\#3133](<https://github.com/maplibre/martin/pull/3133>), [\#3142](<https://github.com/maplibre/martin/pull/3142>), [\#3143](<https://github.com/maplibre/martin/pull/3143>))
- Split `MartinError` into separate error types ([\#3162](<https://github.com/maplibre/martin/pull/3162>))
- Docs: a postprocessing section for the two new guides ([\#3139](<https://github.com/maplibre/martin/pull/3139>), [\#3140](<https://github.com/maplibre/martin/pull/3140>)), authenticating requests with nginx `auth_request` ([\#3184](<https://github.com/maplibre/martin/pull/3184>)), typo fixes ([\#3147](<https://github.com/maplibre/martin/pull/3147>) by [@vaibhav8a](<https://github.com/vaibhav8a>))
- Lints and tests: warn on `wildcard_enum_match_arm`, adopt clippy 1.98, use `assert_matches!`, test cleanup and formatting ([\#3168](<https://github.com/maplibre/martin/pull/3168>), [\#3137](<https://github.com/maplibre/martin/pull/3137>), [\#3166](<https://github.com/maplibre/martin/pull/3166>), [\#3179](<https://github.com/maplibre/martin/pull/3179>), [\#3135](<https://github.com/maplibre/martin/pull/3135>))
- CI: the save-config e2e tests moved to rust and `tests/test.sh` is gone, the bundled DuckDB builds once and without debuginfo, build caches and duplicated job setup were cleaned up, and a few flaky tests were fixed ([\#3105](<https://github.com/maplibre/martin/pull/3105>), [\#3186](<https://github.com/maplibre/martin/pull/3186>), [\#3169](<https://github.com/maplibre/martin/pull/3169>), [\#3157](<https://github.com/maplibre/martin/pull/3157>), [\#3161](<https://github.com/maplibre/martin/pull/3161>), [\#3152](<https://github.com/maplibre/martin/pull/3152>), [\#3145](<https://github.com/maplibre/martin/pull/3145>), [\#3132](<https://github.com/maplibre/martin/pull/3132>), [\#3149](<https://github.com/maplibre/martin/pull/3149>), [\#3146](<https://github.com/maplibre/martin/pull/3146>))
- *(deps)* cargo dependencies, docker images, github actions and pre-commit autoupdates ([\#3172](<https://github.com/maplibre/martin/pull/3172>), [\#3174](<https://github.com/maplibre/martin/pull/3174>), [\#3171](<https://github.com/maplibre/martin/pull/3171>), [\#3173](<https://github.com/maplibre/martin/pull/3173>), [\#3176](<https://github.com/maplibre/martin/pull/3176>), [\#3155](<https://github.com/maplibre/martin/pull/3155>))

## [1.14.0](<https://github.com/maplibre/martin/compare/martin-v1.13.0...martin-v1.14.0>) - 2026-08-17

### Security

Two vulnerabilities reported through our security advisories are fixed in this release:

- **Out-of-gamut CIE colors in the static-overlay body could permanently kill render workers** ([GHSA-6774-6cqw-f586](<https://github.com/maplibre/martin/security/advisories/GHSA-6774-6cqw-f586>), high severity, only affects deployments with the opt-in, Linux-only `rendering` feature enabled). An unauthenticated `POST /style/{id}/static/...` body could carry a CSS color such as `lab()` or `oklch()` whose channels `csscolorparser` does not clamp to `0..=1`. That out-of-gamut value reached an unchecked assertion deep in the renderer, permanently killing one of martin's 2-8 render workers per request; a handful of \~180-byte requests could disable static rendering for the life of the process. Fixed by clamping colors to the valid gamut before they reach the renderer. Done in [\#3124](<https://github.com/maplibre/martin/pull/3124>).
- **Repeated sprite ids let a single request amplify into unbounded rasterization work** ([GHSA-5x5g-6p4c-jqfh](<https://github.com/maplibre/martin/security/advisories/GHSA-5x5g-6p4c-jqfh>), medium severity). `/sprite/{ids}.png` rasterized and cached one SVG per id in the comma-separated id list, with no cap on id count and no deduplication, so repeating a single valid id let an unauthenticated client multiply server work at a ratio of its own choosing. Fixed by capping ids per request, deduplicating before doing the work, and bounding rasterization concurrency. Done in [\#3123](<https://github.com/maplibre/martin/pull/3123>).

### Added

- e2e local geoparquet wiring via duckdb ([\#3054](<https://github.com/maplibre/martin/pull/3054>))

### Fixed

- install configuration in /etc for debian package ([\#3078](<https://github.com/maplibre/martin/pull/3078>))
- log the resolved listen address on startup ([\#3053](<https://github.com/maplibre/martin/pull/3053>))
- *(geojson)* advertise vector\_layers in TileJSON ([\#3082](<https://github.com/maplibre/martin/pull/3082>))

### Other

- migrated the COG source, MBTiles pack/unpack, and the remaining rendering e2e tests to Rust, dropping mitmproxy in the process ([\#3104](<https://github.com/maplibre/martin/pull/3104>), [\#3101](<https://github.com/maplibre/martin/pull/3101>), [\#3064](<https://github.com/maplibre/martin/pull/3064>))
- replace Codecov with GitHub-native code coverage ([\#3108](<https://github.com/maplibre/martin/pull/3108>))
- enable additional clippy restriction lints ([\#3095](<https://github.com/maplibre/martin/pull/3095>))
- Change dynamic brotli encoding level from 11 to 4 ([\#3061](<https://github.com/maplibre/martin/pull/3061>))
- *(deps)* update dependency lucide-react to v1.27.0 ([\#3096](<https://github.com/maplibre/martin/pull/3096>))
- *(deps)* update npm dependencies ([\#3083](<https://github.com/maplibre/martin/pull/3083>))
- *(deps)* Update hotpath and instrument decoders ([\#3059](<https://github.com/maplibre/martin/pull/3059>))
- *(deps)* dependency bumps and pre-commit autoupdates ([\#3110](<https://github.com/maplibre/martin/pull/3110>), [\#3109](<https://github.com/maplibre/martin/pull/3109>), [\#3100](<https://github.com/maplibre/martin/pull/3100>), [\#3099](<https://github.com/maplibre/martin/pull/3099>), [\#3098](<https://github.com/maplibre/martin/pull/3098>), [\#3071](<https://github.com/maplibre/martin/pull/3071>))

## [1.13.0](<https://github.com/maplibre/martin/compare/martin-v1.12.0...martin-v1.13.0>) - 2026-07-25

### Passthrough sources: config-file wiring

`1.12.0` introduced passthrough sources at the `martin-core` level; this release finishes the job by wiring them into `martin`'s config file. This adds a dedicated typed config section, clearer errors for unrecognized keys, and correct etag-suffixing so cached passthrough tiles don't collide with tiles from other sources. Done in [\#2910](<https://github.com/maplibre/martin/pull/2910>).

### New `cache` MBTiles schema

MBTiles files can now use a `cache` schema: like `flat`, but with `fetched`, `expires` and `etag` columns stored alongside each tile, so a `.mbtiles` file can double as a persistent, inspectable web-tile cache. It still exposes a spec-compatible `tiles` view, so any standard MBTiles reader (including `martin` itself) can serve a cache file unmodified. The `mbtiles` CLI gained a matching `cache-purge <file> [--max-size <MB>]` subcommand to evict expired (and, if needed, soonest-expiring) entries and reclaim space. Done in [\#3009](<https://github.com/maplibre/martin/pull/3009>).

### `martin-cp` now responds to Ctrl+C when copying from PostgreSQL

Previously, interrupting a `martin-cp` run against PostgreSQL could hang instead of exiting. In-flight Postgres queries are now tracked and cancelled on interrupt, and the copier drains already-queued tiles instead of getting stuck. Done in [\#2901](<https://github.com/maplibre/martin/pull/2901>).

### Added

- *(mbtiles)* read and validate the `hash_algorithm` metadata key, so files hashed with an algorithm other than MD5 (e.g. by `tippecanoe`) report a clear "unsupported algorithm" error instead of a misleading hash mismatch during validation ([\#2985](<https://github.com/maplibre/martin/pull/2985>))

### Fixed

- *(pmtiles)* restore AWS profile support ([\#3029](<https://github.com/maplibre/martin/pull/3029>))
- *(deps)* update npm dependencies ([\#3012](<https://github.com/maplibre/martin/pull/3012>))
- *(martin-ui)* center tile inspect map on tileset bounds, not 0/0/0 ([\#3002](<https://github.com/maplibre/martin/pull/3002>))
- *(postgres)* clearer error when a source schema exists but has no tile sources ([\#2979](<https://github.com/maplibre/martin/pull/2979>))
- *(martin-ui)* match metric endpoints when a route\_prefix is set ([\#2986](<https://github.com/maplibre/martin/pull/2986>))
- connect to prerelease PostgreSQL versions ([\#3024](<https://github.com/maplibre/martin/pull/3024>))
- *(postgres)* honor sslmode=verify-ca by skipping only the hostname check ([\#2987](<https://github.com/maplibre/martin/pull/2987>))
- *(mbtiles)* validate min/max zoom metadata against actual tiles ([\#2983](<https://github.com/maplibre/martin/pull/2983>))

### Other

- *(deps)* Bump the npm\_and\_yarn group across 2 directories with 1 update ([\#3045](<https://github.com/maplibre/martin/pull/3045>))
- *(deps)* update dependency postcss to v8.5.18 \[security\] ([\#3044](<https://github.com/maplibre/martin/pull/3044>))
- *(deps)* autoupdate pre-commit ([\#3040](<https://github.com/maplibre/martin/pull/3040>))
- use re-exported mvt from mlt ([\#3037](<https://github.com/maplibre/martin/pull/3037>))
- derive CollectUnrecognizedKeys instead of hand-written impls ([\#3031](<https://github.com/maplibre/martin/pull/3031>))
- make UnrecognizedValues a newtype ([\#3030](<https://github.com/maplibre/martin/pull/3030>))
- *(deps)* update cargo dependencies ([\#3011](<https://github.com/maplibre/martin/pull/3011>))
- *(deps)* update dependency pbf to v5.1.1 ([\#3020](<https://github.com/maplibre/martin/pull/3020>))
- *(deps)* update dependency @types/node to v26.1.1 ([\#3019](<https://github.com/maplibre/martin/pull/3019>))
- add render\_finalize\_failure helper and snapshot tests ([\#3000](<https://github.com/maplibre/martin/pull/3000>))
- *(deps)* autoupdate pre-commit ([\#2998](<https://github.com/maplibre/martin/pull/2998>))
- *(postgres)* use NonZeroUsize for pool\_size ([\#2996](<https://github.com/maplibre/martin/pull/2996>))
- run `just fmt` ([\#2981](<https://github.com/maplibre/martin/pull/2981>))
- *(deps)* lock file maintenance ([\#2961](<https://github.com/maplibre/martin/pull/2961>))
- split file sources into MBTiles and PMTiles subpages ([\#2978](<https://github.com/maplibre/martin/pull/2978>))
- update fast-mvt and other deps ([\#3028](<https://github.com/maplibre/martin/pull/3028>))
- update sqlite queries ([\#3003](<https://github.com/maplibre/martin/pull/3003>))
- address feedback from fast-mvt migration ([\#2993](<https://github.com/maplibre/martin/pull/2993>))
- migrate geozero to fast-mvt, make duckdb non-dflt ([\#2991](<https://github.com/maplibre/martin/pull/2991>))
- fix clippy lints for 1.97 release ([\#2989](<https://github.com/maplibre/martin/pull/2989>))
- more sqlx precompiled stmts ([\#3010](<https://github.com/maplibre/martin/pull/3010>))
- cleanup normalized-dedup sql ([\#2990](<https://github.com/maplibre/martin/pull/2990>))
- reuse .sql schema files in code ([\#2988](<https://github.com/maplibre/martin/pull/2988>))
- *(mbtiles)* refactor schemas to individual files ([\#2982](<https://github.com/maplibre/martin/pull/2982>))

## [1.12.0](<https://github.com/maplibre/martin/compare/martin-v1.11.0...martin-v1.12.0>) - 2026-07-07

### GeoJSON tile source

Martin can now serve vector tiles directly from a `.geojson`/`.json` file, no pre-processing into MBTiles/PMTiles required.

How it works:

- **On startup** the features are reprojected from WGS84 (EPSG:4326) to Web Mercator (EPSG:3857) and indexed in a packed Hilbert R-Tree.
- **Per tile request** Martin queries the R-Tree for geometries overlapping the tile bbox, clips them (with a configurable `buffer`), transforms into tile coordinate space and encodes MVT, all on the fly. The tile `extent` and `buffer` are configurable.

Because it's file-backed, GeoJSON sources **hot-reload**: point Martin at a directory and it watches for `.geojson`/`.json` changes via filesystem events, adding, updating and removing sources without a restart, just like PMTiles and COG.

Great for smaller datasets and quick prototyping. Done in [\#2538](<https://github.com/maplibre/martin/pull/2538>), [\#2925](<https://github.com/maplibre/martin/pull/2925>) by [@thomfuhrmann](<https://github.com/thomfuhrmann>).

### Static map overlays

Building on the static rendering core from the last release, we added an endpoint to render a static map image with overlays drawn on top:

```text
POST /style/{id}/static/{camera}/{wxh.fmt}
```

The camera can be a center point, a bounding box, or auto-fit to the overlays you pass in. Overlays support fills, lines and circles with configurable color/opacity. See the [documentation](<https://maplibre.org/martin/sources-styles/>) for the full field list and examples. Done in [\#2794](<https://github.com/maplibre/martin/pull/2794>), [\#2922](<https://github.com/maplibre/martin/pull/2922>).

### `mbtiles pack` and `mbtiles unpack`

The `mbtiles` CLI gained two subcommands for converting between an MBTiles archive and a `{z}/{x}/{y}.{ext}` directory tree. `unpack` extracts an archive into a directory (handy for inspecting individual tiles or serving them with any static HTTP server), and `pack` does the inverse. Done in [\#2199](<https://github.com/maplibre/martin/pull/2199>) by [@JakeLow](<https://github.com/JakeLow>).

### Passthrough sources

Martin can now proxy tiles from an upstream HTTP tile server. It fetches each tile from the configured upstream and serves the bytes verbatim, while the rest of Martin's pipeline (caching, headers, MVT\<-\>MLT conversion) applies on top. Use it to put Martin's cache in front of an existing tile server, hide an upstream API key from browsers, or spread requests across mirrors.

```yaml
passthrough:
  sources:
    osm: https://tile.openstreetmap.org/{z}/{x}/{y}.png
    secure:
      url: https://api.example.com/{z}/{x}/{y}
      headers:
        Authorization: ${API_TOKEN}
      timeout: 30s
```

An upstream can be a `{z}/{x}/{y}` template, a TileJSON document URL, a list of mirror templates, or the detailed object form above. See the [documentation](<https://maplibre.org/martin/sources-passthrough/>) for the full field list. Done in [\#2913](<https://github.com/maplibre/martin/pull/2913>), [\#2908](<https://github.com/maplibre/martin/pull/2908>), [\#2924](<https://github.com/maplibre/martin/pull/2924>).

### More capable config parsing

We reworked how config files are parsed by migrating YAML handling to `serde-saphyr` (dropping `serde_yaml`). YAML anchors and aliases now work, and the `${VAR:default}` (with all the docker-compose shorthands now also supported) environment-variable substitution syntax is still supported. Done in [\#2943](<https://github.com/maplibre/martin/pull/2943>), [\#2877](<https://github.com/maplibre/martin/pull/2877>), [\#2870](<https://github.com/maplibre/martin/pull/2870>), [\#2921](<https://github.com/maplibre/martin/pull/2921>).

### ☀️ GSoC spotlight: duckdb GeoParquet sources

**GeoParquet** (via DuckDB) config parsing and resolver wiring landed as a building block, continuing our GSoC DuckDB work. Top-level config/lifecycle wiring is planned for a follow-up. Done in [\#2931](<https://github.com/maplibre/martin/pull/2931>), [\#2902](<https://github.com/maplibre/martin/pull/2902>) by [@manbhav234](<https://github.com/manbhav234>).

### Fixed

- *(pg)* Redact the password in the `BadConnectionString` error so it can't leak into logs ([\#2944](<https://github.com/maplibre/martin/pull/2944>)).
- Improve logging when a requested zoom is out of range ([\#2893](<https://github.com/maplibre/martin/pull/2893>)).

### Other

- Documented the new passthrough and GeoJSON sources, plus assorted docs fixes ([\#2965](<https://github.com/maplibre/martin/pull/2965>)).
- Migrated dependency automation from Dependabot to Renovate ([\#2947](<https://github.com/maplibre/martin/pull/2947>), [\#2949](<https://github.com/maplibre/martin/pull/2949>), [\#2951](<https://github.com/maplibre/martin/pull/2951>), [\#2952](<https://github.com/maplibre/martin/pull/2952>), [\#2960](<https://github.com/maplibre/martin/pull/2960>), [\#2962](<https://github.com/maplibre/martin/pull/2962>), [\#2967](<https://github.com/maplibre/martin/pull/2967>), [\#2969](<https://github.com/maplibre/martin/pull/2969>)).
- Numerous CI stability fixes ([\#2920](<https://github.com/maplibre/martin/pull/2920>), [\#2916](<https://github.com/maplibre/martin/pull/2916>), [\#2963](<https://github.com/maplibre/martin/pull/2963>), [\#2903](<https://github.com/maplibre/martin/pull/2903>), [\#2909](<https://github.com/maplibre/martin/pull/2909>))
- various dependency bumps ([\#2899](<https://github.com/maplibre/martin/pull/2899>), [\#2955](<https://github.com/maplibre/martin/pull/2955>), [\#2966](<https://github.com/maplibre/martin/pull/2966>), [\#2906](<https://github.com/maplibre/martin/pull/2906>), [\#2933](<https://github.com/maplibre/martin/pull/2933>), [\#2932](<https://github.com/maplibre/martin/pull/2932>), [\#2940](<https://github.com/maplibre/martin/pull/2940>), [\#2900](<https://github.com/maplibre/martin/pull/2900>))

## [1.11.0](<https://github.com/maplibre/martin/compare/martin-v1.10.1...martin-v1.11.0>) - 2026-06-16

### Live reloading for PostgreSQL, PMTiles and COG sources

Back in `1.8.0` we taught Martin to hot-reload MBTiles directories. This release finishes the job: PostgreSQL, PMTiles and COG sources now reload automatically too, so Martin keeps serving fresh data without a restart.

Two reload mechanisms are used, depending on what the source can observe:

- **File system events** - local **PMTiles** and **COG** files reload as soon as the underlying file changes on disk ([\#2750](<https://github.com/maplibre/martin/pull/2750>), [\#2858](<https://github.com/maplibre/martin/pull/2858>)).
- **Fixed timer (polling)** - **PostgreSQL** and remote **PMTiles** (object stores) can't watch the file system, so Martin polls them on a timer (configurable, default 10m) and reloads when it detects a change. PostgreSQL picks up new and changed tables/functions as they appear, and remote object stores now track source data versions to know when to reload ([\#2841](<https://github.com/maplibre/martin/pull/2841>), [\#2864](<https://github.com/maplibre/martin/pull/2864>)).

Under the hood, every source type now shares a common `ReloadDriver`/`Discovery` mechanism, which should make future source types easier to support. ([\#2835](<https://github.com/maplibre/martin/pull/2835>), [\#2836](<https://github.com/maplibre/martin/pull/2836>), [\#2837](<https://github.com/maplibre/martin/pull/2837>), [\#2886](<https://github.com/maplibre/martin/pull/2886>), [\#2844](<https://github.com/maplibre/martin/pull/2844>), [\#2845](<https://github.com/maplibre/martin/pull/2845>), [\#2840](<https://github.com/maplibre/martin/pull/2840>), [\#2852](<https://github.com/maplibre/martin/pull/2852>), [\#2853](<https://github.com/maplibre/martin/pull/2853>), [\#2861](<https://github.com/maplibre/martin/pull/2861>), [\#2867](<https://github.com/maplibre/martin/pull/2867>)).

### ☀️ GSoC spotlight: a new `duckdb` source (in `martin-core`)

A warm welcome to [Manbhav Sugla (@manbhav234)](<https://github.com/manbhav234>), our Google Summer of Code student! This release lands his first PR, kicking off a brand-new DuckDB source for Martin and laying the groundwork for serving tiles from DuckDB.

It is still early and not currently entirely plumbed through the system, but it is a good start. Done in [\#2831](<https://github.com/maplibre/martin/pull/2831>).

### Static rendering core

We added the core machinery for static (single-image) rendering.

This allows you to do static rendering such as for example this OG-image showing the : ![OG-image](<https://nav.tum.de/api/locations/mi/preview>)

Done in [\#2804](<https://github.com/maplibre/martin/pull/2804>).

### Fixed

- *(martin)* Static rendering now rejects invalid scale values and inverted bounding boxes instead of producing broken output ([\#2830](<https://github.com/maplibre/martin/pull/2830>)).
- *(pg)* Use `ST_EstimatedExtent` for faster bounds calculation at startup ([\#1220](<https://github.com/maplibre/martin/pull/1220>)).
- *(sprites)* Ignored directories are now skipped during sprite resolution ([\#2815](<https://github.com/maplibre/martin/pull/2815>)).
- *(unstable-cog)* Allow up to 0.1% tolerance (up to 3m of error at z0) when matching a COG's zoom level to WebMercatorQuad ([\#2878](<https://github.com/maplibre/martin/pull/2878>)).

### Other

- The MapLibre Native renderer is now multi-threaded and was updated to `maplibre_native@8.1` ([\#2826](<https://github.com/maplibre/martin/pull/2826>), [\#2859](<https://github.com/maplibre/martin/pull/2859>)).
- A large refactor split the config code into dedicated `config`, parsing and lifecycle modules, added tests for exactly how config parsing behaves, and moved test helpers to `test_support` ([\#2874](<https://github.com/maplibre/martin/pull/2874>), [\#2875](<https://github.com/maplibre/martin/pull/2875>), [\#2876](<https://github.com/maplibre/martin/pull/2876>), [\#2872](<https://github.com/maplibre/martin/pull/2872>), [\#2885](<https://github.com/maplibre/martin/pull/2885>)).
- `martin-tile-utils` now has `#![forbid(unsafe_code)]`, error types with multiple identical fields got names, import ordering drift was fixed, and a pre-commit hook simplifies UTF characters ([\#2847](<https://github.com/maplibre/martin/pull/2847>), [\#2832](<https://github.com/maplibre/martin/pull/2832>), [\#2838](<https://github.com/maplibre/martin/pull/2838>), [\#2827](<https://github.com/maplibre/martin/pull/2827>)).
- Render fixtures are now cached in CI ([\#2828](<https://github.com/maplibre/martin/pull/2828>)).
- *(deps)* Updated `sqlx` to 0.9.0 (adapting MBTiles dynamic SQL to `SqlSafeStr`), refreshed the lockfile, autoupdated pre-commit, and bumped npm dependencies ([\#2821](<https://github.com/maplibre/martin/pull/2821>), [\#2822](<https://github.com/maplibre/martin/pull/2822>), [\#2849](<https://github.com/maplibre/martin/pull/2849>), [\#2896](<https://github.com/maplibre/martin/pull/2896>), [\#2856](<https://github.com/maplibre/martin/pull/2856>), [\#2889](<https://github.com/maplibre/martin/pull/2889>)).

## [1.10.1](<https://github.com/maplibre/martin/compare/martin-v1.10.0...martin-v1.10.1>) - 2026-05-19

### Fixed

- Do not use heavyweight compression with MLT ([\#2813](<https://github.com/maplibre/martin/pull/2813>))

### Other

- share code across the resource caches ([\#2810](<https://github.com/maplibre/martin/pull/2810>))

## [1.10.0](<https://github.com/maplibre/martin/compare/martin-v1.9.1...martin-v1.10.0>) - 2026-05-16

### Added

- add if rendering is active to the catalog ([\#2795](<https://github.com/maplibre/martin/pull/2795>))
- Expand relative URLs in style response ([\#2801](<https://github.com/maplibre/martin/pull/2801>))
- *(sprites)* warn early and explain `.svg`-only requirement ([\#2793](<https://github.com/maplibre/martin/pull/2793>))

### Other

- tests fail when terminal is not exactly 80 columns ([\#2803](<https://github.com/maplibre/martin/pull/2803>))
- *(ui)* generate `types.gen.ts` from OpenAPI and adopt openapi-fetch ([\#2797](<https://github.com/maplibre/martin/pull/2797>))
- make sure that unused variables are handled for MLT configuration ([\#2808](<https://github.com/maplibre/martin/pull/2808>))
- various minor docs improvements ([\#2807](<https://github.com/maplibre/martin/pull/2807>))
- fix all m-dashes to use regular dashes ([\#2805](<https://github.com/maplibre/martin/pull/2805>))
- *(deps)* autoupdate pre-commit ([\#2799](<https://github.com/maplibre/martin/pull/2799>))

## [1.9.1](<https://github.com/maplibre/martin/compare/martin-v1.9.0...martin-v1.9.1>) - 2026-05-09

### Other

- fix cargo-binstall metadata and add a test in CI ([\#2789](<https://github.com/maplibre/martin/pull/2789>))
- add a data underlay for the inspector ([\#2782](<https://github.com/maplibre/martin/pull/2782>))

## [1.9.0](<https://github.com/maplibre/martin/compare/martin-v1.8.2...martin-v1.9.0>) - 2026-05-06

### MVT - MLT pre-processing encoding

Martin can now serve [MLT (MapLibre Tiles)](<https://github.com/maplibre/maplibre-tile-spec>) by transcoding MVT on the fly. MLT is a columnar successor to MVT - for our test fixture it is roughly 39% smaller on the wire and 12% faster to serve from cache due to this size difference. No tile re-generation or schema migration is required: the conversion runs at request time when the client sends `Accept: application/vnd.maplibre-tile`. We also can convert MLT tiles back to MVT if the client requests it.

The `mlt` cargo feature is now part of the `default` feature set, so prebuilt binaries ship with MLT support. Builds without `mlt` will return an error if a client requests MLT.

You can configure this behavior with the new `convert-to-mlt` or `convert-to-mvt` config key. It accepts three states (`auto`, `disabled`, or an explicit encoder object) and can be set at three nesting levels (global, source-type, individual source). The most-specific level wins and the default is `auto`.

```yaml
convert-to-mlt: auto
convert-to-mvt: auto

postgres:
  connection_string: postgresql://localhost/mydb

pmtiles:
  sources:
    basemap:
      path: /data/basemap.pmtiles
      # inherits the global `auto`
    legacy:
      path: /data/legacy.pmtiles
      # this one source always serves MLT and configures how to serve it
      convert-to-mlt:
        tessellate: true
      convert-to-mvt: disabled
```

To override the encoder defaults (rarely needed; see the docs for the full field list), pass an explicit object:

```yaml
convert-to-mlt:
  tessellate: false # Enable if your client supports pre-tessellated polygons and you benchmarked that this improves your use case
  try_spatial_morton_sort: true # Disable if your data is already spatially ordered
  try_spatial_hilbert_sort: true # Disable if Morton sort doesn't compress well for your data
  try_id_sort: false # Enable when features have sequential IDs and spatial sorting isn't beneficial
  allow_fsst: true # Disable to reduce search space
  allow_fastpfor: true # Disable to reduce search space
  allow_shared_dict: true # Disable to reduce search space
```

[A full guide is available here](<https://github.com/maplibre/martin/blob/main/docs/content/postprocessing/mlt.md>). Implemented in [\#2769](<https://github.com/maplibre/martin/pull/2769>) [\#2773](<https://github.com/maplibre/martin/pull/2773>) and [\#2775](<https://github.com/maplibre/martin/pull/2775>)

### Improved sprite and font previews in the Web UI

The Web UI now renders sprites and font previews directly using MapLibre GL and SDF glyph data. Sprite catalogs support live PNG/SDF rendering, icon scaling, SDF tint and halo previews, and quick sprite ID copying. Font cards now render real sample text from `/font/{name}/0-255` instead of placeholder previews, with graceful fallback handling when glyph loading fails. Existing sprite and font endpoints are unchanged. ([\#2774](<https://github.com/maplibre/martin/pull/2774>), [\#2772](<https://github.com/maplibre/martin/pull/2772>))

### Structured logging for `martin-core` and `mbtiles`

`martin-core` and `mbtiles` now emit structured `tracing` fields instead of interpolated log strings. Human-readable logs remain unchanged, but external log scrapers that rely on the old free-text format may need updates. ([\#2777](<https://github.com/maplibre/martin/pull/2777>), [\#2778](<https://github.com/maplibre/martin/pull/2778>))

### Fixed

- *(mbtiles)* Prevent folder sources from disappearing when a single MBTiles file fails to initialize. Invalid files now emit a warning while the remaining sources continue loading normally. ([\#2768](<https://github.com/maplibre/martin/pull/2768>))

### Other

- Various dependency updates ([\#2780](<https://github.com/maplibre/martin/pull/2780>), [\#2770](<https://github.com/maplibre/martin/pull/2770>), [\#2776](<https://github.com/maplibre/martin/pull/2776>))

## [1.8.2](<https://github.com/maplibre/martin/compare/martin-v1.8.1...martin-v1.8.2>) - 2026-04-29

### Added

### Added

- We now publish an JSONSchema for our configuration and OpenAPI documentation for our HTTP API ([\#2760](<https://github.com/maplibre/martin/pull/2760>))

### Fixed

- The last release had some artifact not get attached, so this release fixes this

### Other

- add debug-only `#[tracing::instrument]` to hot-path entry points ([\#2759](<https://github.com/maplibre/martin/pull/2759>))
- *(deps)* Bump the all-npm-version-updates group across 2 directories with 5 updates ([\#2756](<https://github.com/maplibre/martin/pull/2756>))
- *(mbtiles)* migrate from log/env\_logger to tracing ([\#2755](<https://github.com/maplibre/martin/pull/2755>))

## [1.8.1](<https://github.com/maplibre/martin/compare/martin-v1.8.0...martin-v1.8.1>) - 2026-04-29

### Fixed

- *(styles)* default the optional `rendering` field so configs without it parse ([\#2752](<https://github.com/maplibre/martin/pull/2752>))

### Other

- *(deps)* autoupdate pre-commit ([\#2743](<https://github.com/maplibre/martin/pull/2743>))
- *(deps)* Bump the all-npm-version-updates group across 2 directories with 6 updates ([\#2745](<https://github.com/maplibre/martin/pull/2745>))
- update Cargo.toml dependencies

## [1.8.0](<https://github.com/maplibre/martin/compare/martin-v1.7.0...martin-v1.8.0>) - 2026-04-28

### Added

- Add MbtilesReloader (Tile Reload Phase 2) ([\#2717](<https://github.com/maplibre/martin/pull/2717>))

### MBTiles auto-reloading

Previously, if you configured an directory with us, we would list it once and then serve this. This is no longer the case, we now can hot-reload (including updates clearing a sources cache) mbtiles (!). Work towards PMtiles, PG or COG is underway, but if you want this faster a PR to finish the plumbing would be appreciated.

Done in [\#2717](<https://github.com/maplibre/martin/pull/2717>) by by [@Auspicus](<https://github.com/Auspicus>)

### Non-vector PG sources

Some users, might want to serve non-MVT sources from postgres. We now support this via the `content_type` in PostgreSQL function source SQL comments. For further information see our docs or [\#2671](<https://github.com/maplibre/martin/pull/2671>)

### Other

- remove a few unused deps from Cargo.toml to not waste time building them ([\#2738](<https://github.com/maplibre/martin/pull/2738>))
- update Cargo.toml dependencies

## [1.7.0](<https://github.com/maplibre/martin/compare/martin-v1.6.0...martin-v1.7.0>) - 2026-04-23

### `martin_tile_cache_requests_total` and `martin_cache_requests_total` metrics

We have added the following metrics, allowing for knowing what your cache hit rate. These are two metrics because for tiles we include the zoom while for fonts/sprites this does not make sense.

```text
# HELP martin_cache_requests_total Martin cache lookups, labeled by cache type and hit/miss result
# TYPE martin_cache_requests_total counter
martin_cache_requests_total{cache="font",result="miss"} NUMBER
martin_cache_requests_total{cache="sprite",result="miss"} NUMBER
# HELP martin_tile_cache_requests_total Martin tile-coordinate cache lookups, labeled by cache type, hit/miss result, and zoom
# TYPE martin_tile_cache_requests_total counter
martin_tile_cache_requests_total{cache="tile",result="hit",zoom="0"} NUMBER
martin_tile_cache_requests_total{cache="tile",result="miss",zoom="0"} NUMBER
```

> \[!TIP\] If you have concrete needs for what metrics you would like to see, please open an issue. The set of metrics we offer is quite early in its development lifecycle.

### Stabilized Server-side raster tile rendering backend

We have stabilized our rendering backend, which means that you can now render images using MapLibre Native. We have some work planned to improve performance by prefetching and better parallelism, or to add capabilities like overlaying lines/text/shapes.. via query params. If you have needs/interests towards this area, we would also invite you to open a discussion/issue on the API that you would like to see. If you need configurability, we would also like to know what kind of configurability you need.

To enable this feature, you need to add the following to your configuration file:

```yaml
styles:
    rendering: true
```

### Added

- *(ui)* Add Tile URLs TileJSON and XYZ Tiles URLs to the inspect UI ([\#2731](<https://github.com/maplibre/martin/pull/2731>))
- *(mbtiles)* add --strict flag to use STRICT SQLite tables ([\#2712](<https://github.com/maplibre/martin/pull/2712>))

### Fixed

- Keep /health available with `--route-prefix foo` instead of just moving it to /foo/health to enable docker healthchecks ([\#2723](<https://github.com/maplibre/martin/pull/2723>))

### Other

- Some refactorings to increase CI reliability ([\#2724](<https://github.com/maplibre/martin/pull/2724>), [\#2715](<https://github.com/maplibre/martin/pull/2715>), [\#2725](<https://github.com/maplibre/martin/pull/2725>))
- *(deps)* autoupdate pre-commit ([\#2720](<https://github.com/maplibre/martin/pull/2720>))

## [1.6.0](<https://github.com/maplibre/martin/compare/martin-v1.5.0...martin-v1.6.0>) - 2026-04-18

### Smarter, more configurable caching

The tile cache received several improvements in this release:

- **Configurable cache expiry** The in-memory tile cache Time To Live (TTL -\> e.g. `cache.expiry: 1h`) and Time To Idle (TTI -\> e.g. `cache.idle_timeout: 20m`) was previously hardcoded to "∞" (aka never expiring). You can now configure how long cached tiles stay in memory, allowing better trade-offs between freshness and performance for your specific workload.

```yaml
cache:
  # Maximum lifetime for all cache entries (time-to-live from creation).
  # Entries are evicted after this duration regardless of access.
  # Supports human-readable formats: "1h", "30m", "1d", "3600s".
  # default: null (no expiry, entries only evicted by size pressure)
  expiry: null

  # Maximum idle time for all cache entries (time-to-idle since last access).
  # Entries are evicted if not accessed within this duration.
  # default: null (no idle timeout)
  idle_timeout: null
```

Done in [\#2691](<https://github.com/maplibre/martin/pull/2691>). - **Per-source cache zoom levels** New `cache.minzoom` and `cache.maxzoom` options (both globally and per-source) let you skip caching at zoom levels that don't benefit from it. For example, you can avoid filling the cache with rarely-reused high-zoom tiles or low-detail overviews.

```yaml
cache:
  # Default minimum zoom level (inclusive) for tile caching.
  # Tiles further zoomed out than this will bypass the cache entirely.
  # Can be overridden per-source (e.g. cache.minzoom on a type of source or an individual source).
  # default: null (no lower bound, all zoom levels cached)
  minzoom: null

  # Default maximum zoom level (inclusive) for tile caching.
  # Tiles further zoomed in than this will bypass the cache entirely.
  # Can be overridden per-source.
  # default: null (no upper bound, all zoom levels cached)
  maxzoom: null
```

Done in [\#2673](<https://github.com/maplibre/martin/pull/2673>) by [@carderne](<https://github.com/carderne>). - **Cache deduplication under concurrency** Cache insertions now use moka's entry API, so concurrent requests for the same tile only compute it once instead of redundantly. This is a meaningful performance win under thundering-herd scenarios. Done in [\#2688](<https://github.com/maplibre/martin/pull/2688>). - **Accept header in cache key** -- The sanitized `Accept` HTTP header is now part of the cache key, preventing a cached response encoded for one client from being incorrectly served to another. This **previously did not have any effect and was also not incorrect**, but in the next release we will add MLT encoding support (which we worked hard for).

This also has the side-effect that if your client now says that you only `Accept` a certain format, we now correctly abort requests early. Done in [\#2703](<https://github.com/maplibre/martin/pull/2703>).

### Broader MBTiles compatibility

- **Planetiler `normalized` schema alias** -- Martin now recognizes Planetiler's `normalized` and `normalized-with-view` schema names as aliases for its own `norm` schema type, so MBTiles files produced by Planetiler no longer trigger schema-detection warnings. Done in [\#2681](<https://github.com/maplibre/martin/pull/2681>).
- **Compression type stored in metadata** -- When writing tiles to MBTiles (e.g. via martin-cp), the compression method (gzip, brotli, etc.) is now recorded in the metadata table. Previously this information was lost, forcing consumers to guess. Done in [\#2618](<https://github.com/maplibre/martin/pull/2618>).
- **Transcoder API for library consumers** -- The `mbtiles` crate now exposes a public API for converting between MBTiles storage schemas (flat, normalized, deduplicated) programmatically. Done in [\#2682](<https://github.com/maplibre/martin/pull/2682>).

### `--on-invalid` CLI argument

The `on_invalid` setting (which controls whether Martin warns or aborts when it encounters an invalid source at startup) was previously config-file-only. It is now available as `--on-invalid <warn|abort>` on the command line, which is especially handy in CI/CD and container environments.

Done in [\#2668](<https://github.com/maplibre/martin/pull/2668>) by [@Auspicus](<https://github.com/Auspicus>).

### Other

- Introduced `TileSourceManager` and `ReloadAdvisory` as groundwork for future live-reload of tile sources ([\#2661](<https://github.com/maplibre/martin/pull/2661>)) by [@Auspicus](<https://github.com/Auspicus>)
- Added hotpath-based profiling integration ([\#2663](<https://github.com/maplibre/martin/pull/2663>))
- Enabled React Compiler for martin-ui and demo frontend ([\#2686](<https://github.com/maplibre/martin/pull/2686>))
- Enabled `clippy::unwrap_used` workspace lint ([\#2670](<https://github.com/maplibre/martin/pull/2670>))
- Ensured unit tests run on macOS ([\#2648](<https://github.com/maplibre/martin/pull/2648>)) by [@Weixing-Zhang](<https://github.com/Weixing-Zhang>)
- Various dependency bumps ([\#2702](<https://github.com/maplibre/martin/pull/2702>), [\#2684](<https://github.com/maplibre/martin/pull/2684>), [\#2624](<https://github.com/maplibre/martin/pull/2624>), [\#2662](<https://github.com/maplibre/martin/pull/2662>), [\#2657](<https://github.com/maplibre/martin/pull/2657>))

## [1.5.0](<https://github.com/maplibre/martin/compare/martin-v1.4.0...martin-v1.5.0>) - 2026-04-02

### Fixed

- *(postgres)* startup crash when ST\_Extent returns LineString instead of Polygon ([\#2600](<https://github.com/maplibre/martin/pull/2600>))

### Other

- typos ([\#2651](<https://github.com/maplibre/martin/pull/2651>))
- migrate to workspaced justfiles using `mod` for demo and martin-ui ([\#2623](<https://github.com/maplibre/martin/pull/2623>))
- *(deps)* Bump the all-npm-security-updates group across 2 directories with 1 update ([\#2647](<https://github.com/maplibre/martin/pull/2647>))
- Enable `clippy::use_self` at workspace level and resolve all violations ([\#2645](<https://github.com/maplibre/martin/pull/2645>))
- *(deps-dev)* Bump flatted from 3.3.3 to 3.4.2 in /martin/martin-ui in the all-npm-security-updates group across 1 directory ([\#2640](<https://github.com/maplibre/martin/pull/2640>))
- *(perf)* don't test pg twice ([\#2619](<https://github.com/maplibre/martin/pull/2619>))

## [1.4.0](<https://github.com/maplibre/martin/compare/martin-v1.3.1...martin-v1.4.0>) - 2026-03-14

### ZSTD support

If your browser prefers this, we will now start sending ZSTD (or deflate) compressed tiles your way. Done in [\#2597](<https://github.com/maplibre/martin/pull/2597>) by [@nuts-rice](<https://github.com/nuts-rice>)

### A new documentation site

We migrated our documentation to zensical, a more modern documentation platform. Just have a look for yourself, does it not look pretty? -\> https://maplibre.org/martin Done in [\#2576](<https://github.com/maplibre/martin/pull/2576>) by [@manbhav234](<https://github.com/manbhav234>)

### Added

- *(martin-cp)* now has a prettier, indicatif based progress bar ([\#2495](<https://github.com/maplibre/martin/pull/2495>))
- Add retry mechanism on locked/busy mbtiles files was added ([\#2572](<https://github.com/maplibre/martin/pull/2572>))

### Fixed

- *(ui)* render MLT tiles correctly in Tile Inspector ([\#2601](<https://github.com/maplibre/martin/pull/2601>))
- redirect ignoring `--route-prefix` for .pbf tile requests ([\#2599](<https://github.com/maplibre/martin/pull/2599>))
- restrict zooming and panning on data inspector ([\#2574](<https://github.com/maplibre/martin/pull/2574>))
- Accept any INT-containing type in MBTiles validation to be an integer ([\#2560](<https://github.com/maplibre/martin/pull/2560>))

### Other

- rename the `webp.sql` fixture to `webp-no-primary.sql` ([\#2564](<https://github.com/maplibre/martin/pull/2564>))
- more cfg magic instead of \#\[allow(unused\_variables)\] ([\#2563](<https://github.com/maplibre/martin/pull/2563>))
- More restrictive expects ([\#2562](<https://github.com/maplibre/martin/pull/2562>))
- feature-gate PostgreSQL tests to remove external dependencies from `cargo test` ([\#2558](<https://github.com/maplibre/martin/pull/2558>))
- Bump some dependencies ([\#2608](<https://github.com/maplibre/martin/pull/2608>), [\#2602](<https://github.com/maplibre/martin/pull/2602>), [\#2592](<https://github.com/maplibre/martin/pull/2592>), [\#2577](<https://github.com/maplibre/martin/pull/2577>), [\#2575](<https://github.com/maplibre/martin/pull/2575>), [\#2567](<https://github.com/maplibre/martin/pull/2567>))

## [1.3.1](<https://github.com/maplibre/martin/compare/martin-v1.3.0...martin-v1.3.1>) - 2026-02-11

### Added

- *(srv)* Add HTTP 301 redirects for common URL mistakes ([\#2528](<https://github.com/maplibre/martin/pull/2528>))
- *(unstable-cog)* Change tile path semantics for COG sources to match other sources, expose COG bounds, center and tileSize in TileJSON ([\#2510](<https://github.com/maplibre/martin/pull/2510>))

### Fixed

- Fixed the `path-prefix` feature when it comes to frontend assets and log output ([\#2549](<https://github.com/maplibre/martin/pull/2549>), [\#2541](<https://github.com/maplibre/martin/pull/2541>))

### Other

- Add test coverage for header handling in tilejson requests ([\#2529](<https://github.com/maplibre/martin/pull/2529>))
- *(martin-core)* \[**breaking**\] remove the configuration from the martin-core crate ([\#2521](<https://github.com/maplibre/martin/pull/2521>))
- restrict `unused_trait_names` for trait imports ([\#2542](<https://github.com/maplibre/martin/pull/2542>))
- *(deps)* Bump various dependencies ([\#2553](<https://github.com/maplibre/martin/pull/2553>), [\#2545](<https://github.com/maplibre/martin/pull/2545>), [\#2533](<https://github.com/maplibre/martin/pull/2533>))

## [1.3.0](<https://github.com/maplibre/martin/compare/martin-v1.2.0...martin-v1.3.0>) - 2026-01-27

### More flexible log formatting

We migrated our `log` library to `tracing`. This gives us a few internal improvements, but also allows us to introduce a new `RUST_LOG_FORMAT` environment variable. The available values are: `json`, `full`, `compact` (default), `bare` or `pretty`.

Done in [\#2494](<https://github.com/maplibre/martin/pull/2494>), [\#2508](<https://github.com/maplibre/martin/pull/2508>), [\#2500](<https://github.com/maplibre/martin/pull/2500>) by @CommanderStorm

### Glyph ranges beyond `0xFFFF`

If you are using fonts which span beyond the `0xFFFF` range, this release improves how Martin loads and renders those glyphs so they are handled correctly.

Here is a short explanation of why this might matter to you based on [https://en.wikipedia.org/wiki/Unicode\_block](<https://en.wikipedia.org/wiki/Unicode_block>).

- `U+0000` - `U+FFFF` is Basic Multilingual Plane, which covers characters for almost all modern languages
- `U+10000` - `U+3347F` covers minor characters such as historic scripts and emojis
- `U+E0000` - `U+E01EF` is for tags and variation selectors
- `U+F0000` - `U+10FFFF` is for private use (i.e. can be assigned arbitrary custom characters without worrying about possible conflict with the future standards)

Done in ([\#2438](<https://github.com/maplibre/martin/pull/2438>)) by @yutannihilation

As a related performance optimization, we also removed `FontSources.masks` as it was consuming large amounts of memory and some startup time, even when no font sources were set ([\#2519](<https://github.com/maplibre/martin/pull/2519>)) by @Auspicus

### Simpler native subpath support

We added the `route_prefix` configuration and `--route-prefix` cli arguments. This allows you to configure the subpath martin is serving from without the need for your reverse proxy to strip these subpaths before getting to us.

Done in ([\#2523](<https://github.com/maplibre/martin/pull/2523>))

### MLT decoding support

Martin now supports the MapLibre Tiles Specification. This means that if you want to serve MLT based tiles with this tileserver, you now can. Read more about what the MapLibre Tile Specification is and why we are "reinventing the wheel on this one" in our [blog post](<https://maplibre.org/news/2026-01-23-mlt-release/>).

Done in ([\#2512](<https://github.com/maplibre/martin/pull/2512>))

### Added

- improve martin-cp progress output time estimate by displaying in human time instead of seconds ([\#2491](<https://github.com/maplibre/martin/pull/2491>))
- *(pg)* support PostgreSQL materialized views ([\#2279](<https://github.com/maplibre/martin/pull/2279>))
- *(pg)* include ID column info for tables ([\#2485](<https://github.com/maplibre/martin/pull/2485>))

### Fixed

- improve error message if no SVG sprite files are present ([\#2516](<https://github.com/maplibre/martin/pull/2516>))
- *(ui)* Fix clipboard copy for [http://0.0.0.0:3000](<http://0.0.0.0:3000>) and unify implementations and their design ([\#2487](<https://github.com/maplibre/martin/pull/2487>), [\#2489](<https://github.com/maplibre/martin/pull/2489>), [\#2483](<https://github.com/maplibre/martin/pull/2483>), [\#2482](<https://github.com/maplibre/martin/pull/2482>))

### Other

- *(deps)* `cargo-shear` our dependencies for improved compile times ([\#2497](<https://github.com/maplibre/martin/pull/2497>))
- *(mbtiles)* improve a few test cases ([\#2478](<https://github.com/maplibre/martin/pull/2478>), [\#2480](<https://github.com/maplibre/martin/pull/2480>), [\#2477](<https://github.com/maplibre/martin/pull/2477>))

## [1.2.0](<https://github.com/maplibre/martin/compare/martin-v1.1.0...martin-v1.2.0>) - 2026-01-03

### Optionally fail config loading/resolution for missing sources

We added the `on_invalid: abort` (default) and `on_invalid: warn` settings, which controls what happens when martin encounters an missing/invalid source.

Done in [\#2412](<https://github.com/maplibre/martin/pull/2412>), [\#2426](<https://github.com/maplibre/martin/pull/2426>) by @gabeschine

### Click to copy when clicking on various IDs in the UI

When clicking on various IDs in the UI, a click to copy feature is now available.

![image](<https://github.com/user-attachments/assets/6d062bb1-18f1-4827-a378-44b141eb11d5>)

Done in [\#2427](<https://github.com/maplibre/martin/pull/2427>) by @todtb

### Fixed

- *(pg)* Instead of reporting on all available tables, we now filter the result to the configured sources when `auto_publish: false` ([\#2411](<https://github.com/maplibre/martin/pull/2411>))
- *(sprites)* Scale SDF buffer and radius by pixel ratio leading to weird artifacts when using retina sdf sprites ([\#2458](<https://github.com/maplibre/martin/pull/2458>))

### Other

- made our dependency management more reproducible/stable ([\#2442](<https://github.com/maplibre/martin/pull/2442>), [\#2429](<https://github.com/maplibre/martin/pull/2429>), [\#2415](<https://github.com/maplibre/martin/pull/2415>))
- various dependency bumps ([\#2439](<https://github.com/maplibre/martin/pull/2439>), [\#2435](<https://github.com/maplibre/martin/pull/2435>), [\#2418](<https://github.com/maplibre/martin/pull/2418>), [\#2471](<https://github.com/maplibre/martin/pull/2471>))
- *(bench)* improve benchmark accuracy by adding black\_box for tables/functions ([\#2413](<https://github.com/maplibre/martin/pull/2413>))
- *(pmtiles)* add pmtiles test in `martin-core` ([\#2443](<https://github.com/maplibre/martin/pull/2443>))

## [1.1.0](<https://github.com/maplibre/martin/compare/martin-v1.0.0...martin-v1.1.0>) - 2025-12-11

### Added

- *(martin-cp)* infer default bounds from configured sources for better performance ([\#2385](<https://github.com/maplibre/martin/pull/2385>))
- *(martin-core)* add an pmtiles example ([\#2370](<https://github.com/maplibre/martin/pull/2370>))

### Fixed

- allow `az://` URL schemes in discovery ([\#2408](<https://github.com/maplibre/martin/pull/2408>))

### Other

- *(config)* move the resolve impl to a different function ([\#2397](<https://github.com/maplibre/martin/pull/2397>))
- *(docs)* fix martin-cp bbox docs ([\#2387](<https://github.com/maplibre/martin/pull/2387>))
- *(deps)* miscellaneous dependency bumps ([\#2403](<https://github.com/maplibre/martin/pull/2403>), [\#2404](<https://github.com/maplibre/martin/pull/2404>), [\#2373](<https://github.com/maplibre/martin/pull/2373>), [\#2375](<https://github.com/maplibre/martin/pull/2375>), [\#2374](<https://github.com/maplibre/martin/pull/2374>))

## [1.0.0](<https://github.com/maplibre/martin/compare/martin-v0.20.2...martin-v1.0.0>) - 2025-11-10

🎉🎉🎉 **After 8 years in development, we are excited to release v1.0.0 of martin.** 🎉🎉🎉 Functionally, it is the same as `v0.20.2`, just with our releases further automated. There are no breaking changes between `v0.20.X` and `v1.X.X`

### Fixed

- broken url to github release in web-ui ([\#2354](<https://github.com/maplibre/martin/pull/2354>))

## [0.20.2](<https://github.com/maplibre/martin/compare/martin-v0.20.1...martin-v0.20.2>) - 2025-11-07

In 0.20.1 we claimed to have fixed the bug regarding how our release script determines versions for docker containers. This was incorrect and is fixed now with a more manual approach instead of relying on `docker/metadata-action`. Done in [\#2348](<https://github.com/maplibre/martin/pull/2348>)

### Other

- Remove unused optional 'tiff' dependency from Cargo.toml ([\#2343](<https://github.com/maplibre/martin/pull/2343>))

## [0.20.1](<https://github.com/maplibre/martin/compare/martin-v0.20.0...martin-v0.20.1>) - 2025-11-03

## Fixed prefixes in ghcr tags

We fixed a bug where in the 0.20.0 release our ghcr.io tags always had the prefix `:martin-v0.20.0` and were also published under `:martin-core-v0.2.0` and `:mbtiles-v0.14.0`.

Sorry for users affected by this change. Done in [\#2338](<https://github.com/maplibre/martin/pull/2338>)

## Fix

Fixed a potential crash due to an off-by-one error when zooming in at exactly Zoom 30 (our limit). [\#2340](<https://github.com/maplibre/martin/pull/2340>)

## Maintenance

- *(ci)* add pre commit step to sync the fronted version to the backend ([\#2324](<https://github.com/maplibre/martin/pull/2324>))
- reduce pg discovery bench sizes ([\#2321](<https://github.com/maplibre/martin/pull/2321>))
- various dependency bumps ([\#2331](<https://github.com/maplibre/martin/pull/2331>), [\#2333](<https://github.com/maplibre/martin/pull/2333>), [\#2332](<https://github.com/maplibre/martin/pull/2332>))

## [0.20.0](<https://github.com/maplibre/martin/compare/martin-v0.19.3...martin-v0.20.0>) - 2025-10-27

> \[!NOTE\] This release can be considered the last beta of the v1.0 release. We have locked down key parts of the architecture.
>
> We will republish this release as v1.0 in roughly a week, unless we see any bugs in this release.

A big thank you to everyone who contributed to this release - through code, reviews, testing, and feedback. Your work and discussions continue to make Martin faster, more reliable, and more welcoming for new users.

We couldn't have done it without you ❤️

### A better, more configurable cache

In previous versions, the cache was a single monolithic cache. We have split this up into different parts and you can now specify how much sprites, fonts, pmtiles directories and tiles martin is allowed in the cache.

> \[!TIP\] We also now support caching sprites and fonts - speeding up the rendering of vector maps.

See our [documentation here](<https://maplibre.org/martin/config-file/>) for further context.

Done in [\#2295](<https://github.com/maplibre/martin/pull/2295>) [\#2304](<https://github.com/maplibre/martin/pull/2304>) [\#2303](<https://github.com/maplibre/martin/pull/2303>), [\#2297](<https://github.com/maplibre/martin/pull/2297>)

### Pmtiles support for Google Cloud, Azure and much more options

The good news first: - [greatly expanded](<https://maplibre.org/martin/sources-files/>) options for AWS and HTTP backends - New support for Google Cloud and Azure object storage - Local files remain unaffected

How did we do this? We replaced our entire pmtiles backend with the [`object_storage` crate](<http://docs.rs/object_storage>).

Most of the options are cleanly migratable, but we deprecated the following:

- AWS specific environment variable usages are deprecated.
- `pmtiles.allow_http` being unset is currently defaulting to `true`. In v2.0, we will change this to be `false` by default for better security defaults.

The deprecated items will be removed in v2.0 at the earliest.

> \[!TIP\] Each of the deprecations also has its own warning in the log, so you don't have to guess if you are affected 😉

`AWS_PROFILE` presented a challenge and we had to drop this environment variable. We asked for community feedback on Slack (see [here](<https://maplibre.org/community>)), and it seems this may not be a necessary feature. If you depend on `AWS_PROFILE`, we opened the following issue to discuss details: - https://github.com/maplibre/martin/issues/2286

For further details on the now available options, please [see our documentation](<https://maplibre.org/martin/sources-files/>).

Done in [\#2251](<https://github.com/maplibre/martin/pull/2251>)

### unstable style rendering support

We added an experimental option for server-side style rendering, allowing you to convert your configured styles into images on the server side instead of the client. See our [documentation here](<https://maplibre.org/martin/sources-styles/rendering/>) for further context.

Done in [\#2306](<https://github.com/maplibre/martin/pull/2306>)

### rename `cog` feature to `unstable-cog`

The `cog` feature was renamed to `unstable-cog` and thus removed from the features active by default. If you compile martin from source with this feature enabled, experimentation is still possible. This change signals that the feature is still evolving and allows us to iterate more freely as we add the missing functionality. Currently, our COG support does not support certain projection aspects required for good usability.

Done in [\#2285](<https://github.com/maplibre/martin/pull/2285>)

### Removal of deprecated functionality

We removed the long-deprecated `--watch` CLI option, which previously only displayed a deprecation warning in the log.

Done in [\#2294](<https://github.com/maplibre/martin/pull/2294>)

### Fix

- Make mbtiles dependency properly optional again ([\#2292](<https://github.com/maplibre/martin/pull/2292>))

### Other

- *(core)* enable overriding of the automatic hashing for source traits ([\#2293](<https://github.com/maplibre/martin/pull/2293>))
- *(pg)* Add benchmark for source discovery timing ([\#2263](<https://github.com/maplibre/martin/pull/2263>))
- *(admin)* move functionality into better modules ([\#2315](<https://github.com/maplibre/martin/pull/2315>))
- move config files to new folders ([\#2298](<https://github.com/maplibre/martin/pull/2298>))
- *(core)* add a `_tiles` feature to simplify our feature configuration ([\#2296](<https://github.com/maplibre/martin/pull/2296>))
- *(config)* refactor the lifecycle hooks to be cleaner and better documented ([\#2282](<https://github.com/maplibre/martin/pull/2282>))
- *(lints)* apply tighter clippy lints like `clippy::panic_in_result_fn`, `clippy::todo` or similar \[\#2284\](https://github.com/maplibre/martin/pull/2284 [\#2283](<https://github.com/maplibre/martin/pull/2283>), [\#2288](<https://github.com/maplibre/martin/pull/2288>), [\#2287](<https://github.com/maplibre/martin/pull/2287>)
- *(mbtiles)* Generate mbtiles dynamically from SQL files to increase debuggability, transparency and supply chain trust/security ([\#1868](<https://github.com/maplibre/martin/pull/1868>))
- A number of dependency updates [\#2277](<https://github.com/maplibre/martin/pull/2277>), [\#2308](<https://github.com/maplibre/martin/pull/2308>)

## [0.19.3](<https://github.com/maplibre/martin/compare/martin-v0.19.2...martin-v0.19.3>) - 2025-10-01

### Added

- add `tilejson_url_version_param` configuration which allows embedding the version of tile sources (specifically pmtiles) in tilejson tiles URL, resulting in better cache hit rates ([\#2198](<https://github.com/maplibre/martin/pull/2198>))

### Other

- fix docs.rs not build failing due to misconfiguration of the `cfg(feature="webui")` ([\#2273](<https://github.com/maplibre/martin/pull/2273>))
- release ([\#2265](<https://github.com/maplibre/martin/pull/2265>))

## [0.19.2](<https://github.com/maplibre/martin/compare/martin-v0.19.1...martin-v0.19.2>) - 2025-09-28

### Other

- The previous `0.19.1` release had another bug which prevented proper releasing which is now fixed ([\#2262](<https://github.com/maplibre/martin/pull/2262>))
- update Cargo.lock dependencies

## [0.19.1](<https://github.com/maplibre/martin/compare/martin-v0.19.0...martin-v0.19.1>) - 2025-09-28

### Fixed

- *(release)* Our release new process for `0.19.0` did not properly attach binaries and build docker files due to permission issues ([\#2253](<https://github.com/maplibre/martin/pull/2253>), [\#2260](<https://github.com/maplibre/martin/pull/2260>))

## [0.19.0](<https://github.com/maplibre/martin/compare/martin-v0.18.1...martin-v0.19.0>) - 2025-09-26

### Breaking Changes

- we migrated our internal codebase to be split into `martin-core` and `martin`. While this does have **NO** have an **public facing impact** for **API, Configuration and behavior**, this ensures that we can release v1.0 without breaking the SemVer promise. If you previously used **`martin` as a crates.io library, please use `martin-core` instead**. ([\#2227](<https://github.com/maplibre/martin/pull/2227>),[\#2215](<https://github.com/maplibre/martin/pull/2215>),[\#2217](<https://github.com/maplibre/martin/pull/2217>),[\#2213](<https://github.com/maplibre/martin/pull/2213>),[\#2216](<https://github.com/maplibre/martin/pull/2216>),[\#2192](<https://github.com/maplibre/martin/pull/2192>),[\#2194](<https://github.com/maplibre/martin/pull/2194>),[\#2191](<https://github.com/maplibre/martin/pull/2191>),[\#2185](<https://github.com/maplibre/martin/pull/2185>),[\#2182](<https://github.com/maplibre/martin/pull/2182>),[\#2181](<https://github.com/maplibre/martin/pull/2181>),[\#2184](<https://github.com/maplibre/martin/pull/2184>),[\#2179](<https://github.com/maplibre/martin/pull/2179>),[\#2176](<https://github.com/maplibre/martin/pull/2176>),[\#2178](<https://github.com/maplibre/martin/pull/2178>),[\#2177](<https://github.com/maplibre/martin/pull/2177>),[\#2172](<https://github.com/maplibre/martin/pull/2172>),[\#2171](<https://github.com/maplibre/martin/pull/2171>),[\#2167](<https://github.com/maplibre/martin/pull/2167>),[\#2158](<https://github.com/maplibre/martin/pull/2158>),[\#2157](<https://github.com/maplibre/martin/pull/2157>),[\#2160](<https://github.com/maplibre/martin/pull/2160>),[\#2156](<https://github.com/maplibre/martin/pull/2156>),[\#2105](<https://github.com/maplibre/martin/pull/2105>),[\#2048](<https://github.com/maplibre/martin/pull/2048>),[\#1944](<https://github.com/maplibre/martin/pull/1944>), [\#2159](<https://github.com/maplibre/martin/pull/2159>))
- *(martin-cp)* The `--cache-size` option has been removed from martin-cp. For most use cases, this is not what you want. ([\#2026](<https://github.com/maplibre/martin/pull/2026>))

### Added

- We updated Martins' Logo ([\#1959](<https://github.com/maplibre/martin/pull/1959>))
- *(config)* Implement unrecognized value in config file warning ([\#2151](<https://github.com/maplibre/martin/pull/2151>), [\#2152](<https://github.com/maplibre/martin/pull/2152>), [\#2236](<https://github.com/maplibre/martin/pull/2236>), [\#1967](<https://github.com/maplibre/martin/pull/1967>))
- *(martin-cp)* add a warning if `--concurrency 1` and an error if `--concurrency 0` ([\#2027](<https://github.com/maplibre/martin/pull/2027>))

### Fixed

- *(docs)* publish docs to docs.rs again ([\#2239](<https://github.com/maplibre/martin/pull/2239>))
- *(ui)* inspect button not working for raster sources ([\#2155](<https://github.com/maplibre/martin/pull/2155>))
- *(pg)* fixed if one has a table and an identically named view in another schemas, tile serving did not work ([\#2149](<https://github.com/maplibre/martin/pull/2149>), [\#2112](<https://github.com/maplibre/martin/pull/2112>))

### Documentation

- reworded the error messages for `InternalError`, `FontError` ([\#2226](<https://github.com/maplibre/martin/pull/2226>))
- add doc comments for pmtiles and mbtiles ([\#2164](<https://github.com/maplibre/martin/pull/2164>))
- document public parts of the `cog`-module ([\#2166](<https://github.com/maplibre/martin/pull/2166>))
- document the exposed parts of the `pg` module ([\#2165](<https://github.com/maplibre/martin/pull/2165>))
- improve `IdResolver::resolve` warnings ([\#2066](<https://github.com/maplibre/martin/pull/2066>))
- improve doc comment for `IdResolver::resolve` to remove ambiguity if we should log for reserved names ([\#2065](<https://github.com/maplibre/martin/pull/2065>))

### Other

- We have automated our release pipeline and are now releasing via `release-plz` ([\#2242](<https://github.com/maplibre/martin/pull/2242>))
- fix various clippy or related code style issues ([\#1904](<https://github.com/maplibre/martin/pull/1904>), [\#1903](<https://github.com/maplibre/martin/pull/1903>), [\#2092](<https://github.com/maplibre/martin/pull/2092>), [\#2052](<https://github.com/maplibre/martin/pull/2052>), [\#2193](<https://github.com/maplibre/martin/pull/2193>), [\#2130](<https://github.com/maplibre/martin/pull/2130>), [\#2233](<https://github.com/maplibre/martin/pull/2233>))
- Add comprehensive GitHub Copilot instructions for Martin development workflow ([\#2210](<https://github.com/maplibre/martin/pull/2210>))
- *(bench)* add an benchmark that tests the impact of the error variant ([\#2168](<https://github.com/maplibre/martin/pull/2168>))
- *(cog)* use binary snapshots for testing ([\#2129](<https://github.com/maplibre/martin/pull/2129>))
- *(ui)*make sure that the fronted forces esm instead of cjs ([\#2038](<https://github.com/maplibre/martin/pull/2038>))
- *(ui)* migration `jest` to `vitest` ([\#2040](<https://github.com/maplibre/martin/pull/2040>))
- *(ui)* move from eslint to biomejs for formatting/linting ([\#1909](<https://github.com/maplibre/martin/pull/1909>))
- *(ci)* add cargo-sort to consistently sort our `Cargo.toml` ([\#2020](<https://github.com/maplibre/martin/pull/2020>))
- *(ci)* Split tests and lints in CI ([\#2225](<https://github.com/maplibre/martin/pull/2225>))
- *dependencies* And a bunch of dependency updates ([\#2218](<https://github.com/maplibre/martin/pull/2218>), [\#2189](<https://github.com/maplibre/martin/pull/2189>)), [\#2161](<https://github.com/maplibre/martin/pull/2161>), [\#2143](<https://github.com/maplibre/martin/pull/2143>), [\#2147](<https://github.com/maplibre/martin/pull/2147>), [\#2139](<https://github.com/maplibre/martin/pull/2139>), [\#2128](<https://github.com/maplibre/martin/pull/2128>), [\#2135](<https://github.com/maplibre/martin/pull/2135>), [\#2125](<https://github.com/maplibre/martin/pull/2125>), [\#2126](<https://github.com/maplibre/martin/pull/2126>), [\#2120](<https://github.com/maplibre/martin/pull/2120>), [\#2119](<https://github.com/maplibre/martin/pull/2119>), [\#2111](<https://github.com/maplibre/martin/pull/2111>), [\#2082](<https://github.com/maplibre/martin/pull/2082>), [\#2093](<https://github.com/maplibre/martin/pull/2093>), [\#2084](<https://github.com/maplibre/martin/pull/2084>), [\#2081](<https://github.com/maplibre/martin/pull/2081>), [\#2069](<https://github.com/maplibre/martin/pull/2069>), [\#2070](<https://github.com/maplibre/martin/pull/2070>), [\#2013](<https://github.com/maplibre/martin/pull/2013>), [\#2106](<https://github.com/maplibre/martin/pull/2106>), [\#2104](<https://github.com/maplibre/martin/pull/2104>), [\#2050](<https://github.com/maplibre/martin/pull/2050>), [\#2049](<https://github.com/maplibre/martin/pull/2049>), [\#2100](<https://github.com/maplibre/martin/pull/2100>), [\#2232](<https://github.com/maplibre/martin/pull/2232>))
