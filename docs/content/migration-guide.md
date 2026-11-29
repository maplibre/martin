---
description: Upgrading from Martin 1.x to 2.0
icon: material/update
tags:
  - configuration
  - deployment
---

# Migration Guide

Use this guide to update an existing Martin setup after a major release. See the [changelog](changelog.md) for other changes.

## From 1.x to 2.0

Martin 2.0 removes deprecated options and changes several defaults. Existing routes and legacy URL redirects remain available when their Cargo features are enabled. The configuration file format is unchanged apart from the keys and substitution syntax below.

Review the [database versions](#postgresql-sources-need-postgresql-15-and-postgis-35), [`martin cp`](#martin-cp-is-now-martin-cp), the [terminal dashboard](#the-terminal-dashboard-is-on-by-default), the [web UI](#the-web-ui-is-served-to-localhost-by-default), [archive tile caching](#pmtiles-and-mbtiles-tiles-attach-the-cache-control-header-by-default), [cache keys](#cache-sizes-have-one-spelling), the [MBTiles schema](#normalized-mbtiles-files-use-tiles_shallow-and-tiles_data) and the [Docker images](#docker-images-have-no-shell-and-run-as-a-non-root-user) even if 1.x showed no deprecation warnings.

### `martin-cp` is now `martin cp`

Replace `martin-cp` with `martin cp` in scripts and commands.
The copy options and configuration file still apply, subject to the changes below. Release tarballs, Docker and Homebrew no longer include a separate `martin-cp` binary.
The `mbtiles` binary keeps its name and loses its hidden `--verbose` flag, which did nothing.
Use `RUST_LOG` to control logging.

```bash
# 1.x
martin-cp --output-file tileset.mbtiles --source my_source postgres://postgres@localhost/db
# 2.0
martin cp --output-file tileset.mbtiles --source my_source postgres://postgres@localhost/db
```

See [Generating Tiles in Bulk](martin-cp.md).

### `mbtiles` is released separately

The Martin release archives and Debian package contain only `martin`.
Get `mbtiles` from the `mbtiles-<target>` archives on the [`mbtiles-v*` releases](https://github.com/maplibre/martin/releases?q=mbtiles-v&expanded=true), with `cargo binstall mbtiles`, or from the Docker image, which still includes it.

See [MBTiles tool](mbtiles/index.md).

### The terminal dashboard is on by default

Remove `--tui`. Martin now shows the dashboard when stdout is a terminal. Use `--no-tui` for the log stream instead. When stdout is not a terminal, as in a service or pipe, Martin keeps the plain log automatically.

The dashboard's log pane follows `RUST_LOG_FORMAT` and defaults to `pretty`.

See [Terminal dashboard](run-with-cli.md).

### The web UI is served to localhost by default

`--webui` now defaults to `enable` instead of `disable`. Loopback clients get the web UI at `/`. Other clients get the same text response as with `disable`. Set `--webui disable` or `web_ui: disable` to restore the 1.x behavior. `--webui enable-for-all` is unchanged.

!!! note "Reverse proxies and containers"
    Martin checks the TCP peer address, ignoring forwarded headers. A proxy connecting over loopback exposes the web UI to its clients unless you set `--webui disable`. With Docker bridge networking, connections from the host are not loopback. Use `--webui enable-for-all` to expose the UI as described in [Running with Docker](run-with-docker.md).

### PMTiles and MBTiles tiles attach the `Cache-Control` header by default

When no `cache_control` is configured, PMTiles and MBTiles tiles have `max-age=0, stale-while-revalidate=86400` by default.
1.x sent no `Cache-Control` header for them.
This means that a returning visitor's browser can now use tiles which are assumed to be static and only checks them with the server in the background.
A server side rewritten archive may only show up on the visitor's next load due to invalidation if the tiles are cached on the client and the `stale-while-revalidate`-check in the background suggests that the tiles martin offers are stale.

!!! tip "Set `cache_control: no-cache` for browsers to check before drawing it"

    A top-level or per-source `cache_control` replaces this default.

    ```yaml
    cache_control: no-cache
    ```

    See [Tile Sources](sources-tiles/index.md).

### PostgreSQL sources need PostgreSQL 15 and PostGIS 3.5

Martin 2.0 refuses to start against older databases, where 1.x accepted PostgreSQL 11 and PostGIS 3.0.
Upgrade the database before upgrading Martin.

| Requirement | 1.x | 2.0 |
| ----------- | --- | --- |
| PostgreSQL  | 11  | 15  |
| PostGIS     | 3.0 | 3.5 |

PostgreSQL 12, 13 and 14 are end-of-life, and PostGIS 3.5 fixes geometry that older versions hid on some zoom levels.

### PostgreSQL settings come from the command line or the configuration file

Replace these environment variables with command-line options or configuration keys.

| 1.x environment variable   | 2.0 command line                                 | 2.0 configuration file         |
| -------------------------- | ------------------------------------------------ | ------------------------------ |
| `DATABASE_URL`             | the connection string as a positional argument   | `postgres.connection_string`   |
| `DEFAULT_SRID`             | `--default-srid`                                 | `postgres.default_srid`        |
| `PGSSLCERT`                | `--ssl-cert`                                     | `postgres.ssl_cert`            |
| `PGSSLKEY`                 | `--ssl-key`                                      | `postgres.ssl_key`             |
| `PGSSLROOTCERT`            | `--ca-root-file`                                 | `postgres.ssl_root_cert`       |

Martin ignores the old variables. Starting with only `DATABASE_URL` exported fails with `No tile sources found`. On grids with a coordinate reference system, auto-discovered tables with SRID 0 are skipped with a warning unless you set `default_srid`. Simple grids use SRID 0 and need no fallback. Client certificates previously supplied through `PGSSLCERT` are not sent unless you configure them explicitly.

```bash
# 1.x
export DATABASE_URL=postgres://postgres@localhost/db
martin
# 2.0
martin postgres://postgres@localhost/db
```

To keep using an environment variable, reference it in the configuration file. See [Configuration](config-file/index.md) for the substitution syntax.

```yaml
postgres:
  connection_string: ${DATABASE_URL}
```

With Docker, pass the connection string after the image name or pass the variable to a mounted configuration file.

```bash
# 1.x
docker run -p 3000:3000 -e DATABASE_URL=postgres://postgres@postgres.example.org/db ghcr.io/maplibre/martin
# 2.0
docker run -p 3000:3000 ghcr.io/maplibre/martin postgres://postgres@postgres.example.org/db
# 2.0, keeping the variable
docker run -p 3000:3000 -e DATABASE_URL -v "$PWD/config.yaml:/config.yaml" ghcr.io/maplibre/martin --config /config.yaml
```

See [Environment Variables](env-vars.md) and [SSL Connections](pg-connections/index.md#ssl-connections).

### Default values in the configuration file use `${VAR:-default}`

Replace `${VAR:default}` with `${VAR:-default}`. The old syntax fails at startup with a substitution error.

```yaml
# 1.x
connection_string: ${DATABASE_URL:postgres://postgres@localhost/db}
# 2.0
connection_string: ${DATABASE_URL:-postgres://postgres@localhost/db}
```

### Cache sizes have one spelling

Replace the old cache keys below. Martin reports them as unrecognized and ignores their values, so a cache can fall back to its default size. Most migrated silently in 1.x unless both spellings were set. `pmtiles.dir_cache_size_mb` was already ignored with a deprecation warning.

| 1.x                                 | 2.0                                 |
| ----------------------------------- | ----------------------------------- |
| `cache_size_mb`                     | `cache.size_mb`                     |
| `tile_cache_size_mb`                | `cache.tile_size_mb`                |
| `fonts.cache_size_mb`               | `fonts.cache.size_mb`               |
| `sprites.cache_size_mb`             | `sprites.cache.size_mb`             |
| `pmtiles.directory_cache_size_mb`   | `pmtiles.directory_cache.size_mb`   |
| `pmtiles.dir_cache_size_mb`         | `pmtiles.directory_cache.size_mb`   |

```yaml
# 1.x
cache_size_mb: 1024
pmtiles:
  directory_cache_size_mb: 128
# 2.0
cache:
  size_mb: 1024
pmtiles:
  directory_cache:
    size_mb: 128
```

See the `cache` section of the [full configuration](config-file/index.md#full-configuration).

### Object storage options use their `object_store` names

Replace these legacy settings with configuration keys directly under `pmtiles` or `cog`. Old environment variables are ignored silently. Old configuration keys are reported as unrecognized.

| 1.x                                                                                                          | 2.0                                                               |
| ------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------- |
| `AWS_S3_FORCE_PATH_STYLE=1`, `aws_s3_force_path_style: true`, `force_path_style: true`                       | `virtual_hosted_style_request: false` (the meaning is inverted)   |
| `AWS_SKIP_CREDENTIALS=1`, `AWS_NO_CREDENTIALS=1`, `aws_skip_credentials: true`, `aws_no_credentials: true`   | `skip_signature: true`                                            |
| `AWS_PROFILE=name`                                                                                           | `profile: name`                                                   |

The standard `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN` and `AWS_REGION` variables still work.

```yaml
pmtiles:
  skip_signature: true
  sources:
    tiles: s3://public-bucket/tiles.pmtiles
```

A public bucket previously accessed with `AWS_SKIP_CREDENTIALS=1` can now fail during instance credential lookup outside AWS. The error does not name the removed variable. Set `skip_signature: true` for unsigned requests. This requires a configuration file, including when replacing a command such as `martin s3://public-bucket/tiles.pmtiles`.

See [Remote files and prefixes](sources-pmtiles.md#remote-files-and-prefixes).

### Plain `http://` sources must opt in

Set `allow_http: true` in the configuration file for PMTiles or COG sources using `http://`. It now defaults to `false`, so plain HTTP sources are refused at startup with an error naming the option. HTTPS URLs are unaffected.

```yaml
pmtiles:
  allow_http: true
  sources:
    tiles: http://tiles.internal/tiles.pmtiles
```

The bare command `martin http://tiles.internal/tiles.pmtiles` needs a configuration file to enable `allow_http`.

See [HTTP(S)](sources-pmtiles.md#https).

### Normalized MBTiles files use `tiles_shallow` and `tiles_data`

New files created with `mbtiles copy --dst-type normalized` or `martin cp --mbtiles-type normalized` use `tiles_shallow` and `tiles_data`, the layout [Planetiler](https://github.com/onthegomap/planetiler) writes. This is also the `martin cp` default. Both layouts expose the standard `tiles` view, so readers using that view keep working.

Existing `map` and `images` files remain readable. Copying one to a new file without `--dst-type` preserves its schema. The CLI no longer offers that layout when converting from another schema.

New normalized files have no per-tile hashes or `tiles_with_hash` view. `mbtiles validate` checks tile references instead. `agg_tiles_hash` still covers the content. Choose `flat-with-hash` if you need per-tile hashes.

See [MBTiles Schemas](mbtiles-schema.md#normalized).

### Rendering is not part of the default build

For server-side style rendering on Linux, use the `-full` Docker image (`:latest-full` or `:<version>-full`), a `-full` Linux-gnu tarball, or `cargo install martin --features rendering`. The default builds no longer include rendering.

Rendering is stable as of 2.0. The configuration is unchanged. Set `styles.rendering: true` to enable it, or keep your existing rendering options.

See [Server-side raster tile rendering](sources-styles/rendering.md) and [Installation](installation.md).

### Rendering uses mln-rs instead of MapLibre Native's C++ core

Martin 2.0 renders with [mln-rs](https://github.com/louwers/mln-rs), a Rust rewrite of MapLibre Native.
mln-rs brings static rendering to more platforms, renders more tiles per second with several workers, and uses less memory.
Because mln-rs is written in Rust, memory-safety bugs are less likely to crash Martin.

The main reason for the switch is [GHSA-5xxm-54w8-h85j](https://github.com/maplibre/martin/security/advisories/GHSA-5xxm-54w8-h85j):
Martin 1.x rendered through Vulkan by default, and concurrent render requests could crash the server.
Martin 2.0 renders through OpenGL ES by default.
To pick another graphics backend, see [Graphics backend](sources-styles/rendering.md#graphics-backend).

### Static images follow the style's projection

Martin 2.0 draws a static image of a style that sets `"projection": {"type": "globe"}` as a globe, as MapLibre GL JS does.
Martin 1.x drew every static image in Web Mercator.
Raster tiles and [OGC API - Maps](ogc-api.md#maps) images still draw in Web Mercator.

To keep flat static images, remove `projection` from the style or set it to `{"type": "mercator"}`.

### The catalog reports rendering limits instead of `true`

`/catalog` reports `settings.rendering` as the limits of the rendering endpoints, or `null` when the server does not render.
1.x reported `true` or `false`, and left the key out of builds without rendering.
Checks for a truthy value keep working.
A client that parses it as a boolean needs to accept an object or `null`.

```json
"settings": {
  "rendering": {
    "tile_size": 512,
    "pixel_ratios": [1, 2],
    "max_static_width": 2048,
    "max_static_height": 2048
  },
  "purge_cache": false,
  "ogc_api": true,
  "metrics": true
}
```

See [Catalog](using.md#catalog).

### x86_64 binaries require an x86-64-v3 CPU

The prebuilt x86_64 binaries, Debian package and Docker images are built for the x86-64-v3 feature level (AVX2, BMI2, FMA; Intel Haswell / AMD Excavator, 2015 or newer).
On older CPUs they fail with an illegal instruction error. aarch64 builds are unaffected.

To run Martin on an older CPU, use the `martin-x86_64-unknown-linux-musl-legacycpu.tar.gz` release asset or the `:latest-legacycpu` Docker image, or [build it from source](development/index.md) without `-C target-cpu=x86-64-v3`.

### Docker images have no shell and run as a non-root user

The Docker images contain Martin and the [Wolfi](https://wolfi.dev) packages Martin loads, on an empty `scratch` base.
They have no shell and no package manager, and run as a non-root user.
Image scanners such as Trivy report fewer vulnerabilities because the images contain fewer packages.

|                  | 1.x                                          | 2.0                                                      |
|------------------|----------------------------------------------|----------------------------------------------------------|
| Base             | Ubuntu 24.04                                 | Wolfi packages on `scratch`                              |
| User             | `root`                                       | `nonroot`, uid and gid `65532`                           |
| `HEALTHCHECK`    | `wget --spider http://127.0.0.1:3000/health` | `martin health`                                          |
| Shell, `apt-get` | yes                                          | no                                                       |
| Tags             | `:<version>`, `:latest`                      | also `:2` and `:2.0`, which every stable release moves   |

The `-full` and `-legacycpu` variants get the same tags with their suffix, such as `:2-full`.
Update your setup if it relies on any of the following 1.x behaviors:

- **Shell health checks.** A health check that runs a shell command, such as `wget --spider ...` or any `docker run --health-cmd`, fails with `exec: "/bin/sh": ... no such file or directory`.
  Remove it and rely on the image's `HEALTHCHECK`.
  If Martin listens on a port other than `3000`, set `MARTIN_HEALTH_URL=http://127.0.0.1:<port>/health`.
  See [Health Check](run-with-docker.md#health-check) for what `martin health` checks.
  A health check of your own must run `martin health` in exec form:

    ```yaml
    healthcheck:
      test: ["CMD", "/usr/local/bin/martin", "health", "--url", "http://127.0.0.1:8080/health"]
    ```

- **Writing to bind mounts.** Martin runs as uid `65532`, so it fails with a permission error when it writes into a bind-mounted directory that this uid cannot write to.
  This affects the output of `martin cp` and `--save-config`.
  Run the container as your own user with `--user "$(id -u):$(id -g)"`, or as root with `--user 0` as in 1.x.
  Files that Martin serves must be readable by the user the container runs as.
- **Derived images.** A Dockerfile that starts `FROM ghcr.io/maplibre/martin` cannot `RUN` commands, because the image has no shell.
  Copy the binaries into your own base image instead:

    ```dockerfile
    FROM your-base-image
    COPY --from=ghcr.io/maplibre/martin:2 /usr/local/bin/martin /usr/local/bin/
    ```

    The default binaries need glibc 2.39 or newer.
    The `-full` binary also needs Mesa's `libEGL.so.1`.
    The `-legacycpu` binaries are static and need no shared libraries.

- **Interactive shells.** `docker exec <container> sh` fails because the image has no shell.
  Binaries in the image still run, such as `docker exec <container> /usr/local/bin/martin health`.
  To inspect a running container with a shell, use `docker debug <container>`, which needs Docker Desktop.

### Cargo features were merged

If you build Martin or `martin-core` yourself with `--features` or `--no-default-features`, rename the features:

| 1.x features                      | 2.0 feature          |
|-----------------------------------|----------------------|
| `fonts`, `sprites`, `styles`      | `resources`          |
| `hillshade`, `contour`, `geojson` | `processing`         |
| `mlt`                             | none, always enabled |
| `unstable-cog`                    | `cog`                |

All are enabled by default, so default builds, release binaries and Docker images keep their features and now also serve [COG sources](sources-cog-files.md). `metrics`, `webui`, `tui`, `lambda` and the source features `postgres`, `pmtiles`, `mbtiles` and `passthrough` keep their names.

```bash
# 1.x
cargo install martin --locked --no-default-features --features postgres,fonts,sprites,styles
# 2.0
cargo install martin --locked --no-default-features --features postgres,resources
```

### For users of the crates

- In `martin-tile-utils`, `TileCoord` fields are private. Construct coordinates with `TileCoord::new_checked` or `TileCoord::new_unchecked` and read them with `z()`, `x()` and `y()`.
- `TileData` is now `bytes::Bytes` instead of `Vec<u8>`, including data returned by `mbtiles::Mbtiles::stream_tiles`.
- In `martin-core`, `Source` is no longer dyn compatible. Its `clone_source` and `cancel_registry` methods were removed. Sources use the closed `AnySource` enum, and `BoxedSource` is now `Arc<AnySource>`. With the `postgres` feature, call `cancel_registry()` on `AnySource` or `BoxedSource`.
- `CatalogSourceEntry` gained `tile_grid`, `PostgresSource::new` requires the source's `TileGrid`, and `CogError::TooManyImages` was removed.
- `mbtiles::Mbtiles::insert_tiles` now requires tile data to implement `Sync`. The copier writes the normalized layout described above.

See the [martin-core](https://github.com/maplibre/martin/blob/main/crates/martin-core/CHANGELOG.md) and [mbtiles](https://github.com/maplibre/martin/blob/main/crates/mbtiles/CHANGELOG.md) changelogs for crate releases.
