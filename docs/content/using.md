---
description: HTTP API for tiles, TileJSON, catalog, sprites and fonts
icon: material/api
tags:
  - api
---

# Martin Endpoints

!!! tip "OpenAPI Documentation"
    If you want to explore the API endpoints programmatically or generate client code, you can use Martin's [OpenAPI Documentation](https://raw.githubusercontent.com/maplibre/martin/refs/heads/main/crates/martin/openapi.json).

!!! tip "OGC compliant API endpoints"
    Martin also serves its tiles through [OGC API - Tiles](ogc-api.md) under `/ogc`, for clients that need an OGC compliant API.
    We only recommend them if OGC compliance is a requirement, because they are more complicated to use than the endpoints below.

Martin data is available via these HTTP `GET` endpoints:

| URL                                           | Description                                                        |
|-----------------------------------------------|--------------------------------------------------------------------|
| `/`                                           | Web UI                                                             |
| `/catalog`                                    | [List of all sources](#catalog)                                    |
| `/{sourceID}`                                 | [Source TileJSON](#source-tilejson)                                |
| `/{sourceID}/{z}/{x}/{y}`                     | Map Tiles                                                          |
| `/{source1},…,{sourceN}`                      | [Composite Source TileJSON](#source-tilejson)                      |
| `/{source1},…,{sourceN}/{z}/{x}/{y}`          | [Composite Source Tiles](sources-composite.md)                     |
| `/sprite/{spriteID}[@2x].{json,png}`          | [Sprite sources](sources-sprites.md)                               |
| `/sdf_sprite/{spriteID}[@2x].{json,png}`      | [SDF Sprite sources](sources-sprites.md)                           |
| `/font/{font}/{start}-{end}`                  | [Font source](sources-fonts.md)                                    |
| `/font/{font1},…,{fontN}/{start}-{end}`       | [Composite Font source](sources-fonts.md)                          |
| `/style/{style}`                              | [Style source](sources-styles/index.md)                            |
| `/style/{style}/{z}/{x}/{y}.{ext}`            | [Rendered raster tiles](sources-styles/rendering.md)               |
| `/style/{style}/static/{camera}/{size}.{ext}` | [Static images](sources-styles/rendering.md#static-images)         |
| `/ogc`, `/ogc/...`                            | [OGC API - Tiles](ogc-api.md)                                      |
| `/health`                                     | Martin server health check: returns 200 `OK`                       |
| `/_/metrics`                                  | Martin server Prometheus metrics                                   |

### Postprocessing

Martin can postprocess tiles before serving - for example, converting between MVT and [MLT format](postprocessing/mlt.md) in either direction.
Postprocessing is configured via the `convert_to_mlt` and `convert_to_mvt` keys in the [configuration file](postprocessing/index.md), not through the HTTP API.
Clients receive the postprocessed tiles transparently.

### Duplicate Source ID

In case there is more than one source that has the same name, e.g. a PG function is available in two
schemas/connections, or a table has more than one geometry columns, sources will be assigned unique IDs such
as `/points`, `/points.1`, etc.

### Reserved Source IDs

Some source IDs are reserved for internal use.
If you try to use them, they will be automatically renamed to a unique ID
the same way as duplicate source IDs are handled, e.g. a `catalog` source will become `catalog.1`.

Here are the reserved source IDs: `_`, `catalog`, `config`, `font`, `font.json`, `health`, `help`, `index`, `manifest`, `metrics`, `ogc`, `refresh`, `reload`, `sprite`, `status`.

### Source TileJSON

All tile sources have a [TileJSON](https://github.com/mapbox/tilejson-spec) endpoint available at the `/{SourceID}`.

For example, a `points` function or a table will be available as `/points`. Composite source combining `points`
and `lines` sources will be available at `/points,lines` endpoint.

```bash
curl localhost:3000/points | jq
curl localhost:3000/points,lines | jq
```

### Catalog

A list of all available sources is available via catalogue endpoint

```bash
curl localhost:3000/catalog | jq
```

??? example "Example"

    ```yaml
    {
      "tiles" {
        "function_zxy_query": {
          "name": "public.function_zxy_query",
          "content_type": "application/x-protobuf"
        },
        "points1": {
          "name": "public.points1.geom",
          "content_type": "image/webp"
        },
        ...
      },
      "sprites": {
        "cool_icons": {
          "images": [
            "bicycle",
            "bear",
          ]
        },
        ...
      },
      "fonts": {
        "Noto Mono Regular": {
          "family": "Noto Mono",
          "style": "Regular",
          "glyphs": 875,
          "start": 0,
          "end": 65533
        },
        ...
      },
      "styles": {
        "maplibre_demo": {
          "path": "path/to/maplibre_demo.json",
        },
      },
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
    }
    ```

`settings` lists the optional features this server serves, so a client offers only those:

- **`rendering`** - the [tile size](sources-styles/rendering.md#tile-size), the [pixel ratios](sources-styles/rendering.md#pixel-ratio) and the largest [static image](sources-styles/rendering.md#static-images), or `null` when Martin does not render.
- **`purge_cache`** - whether `DELETE /cache/{source_id}` is served.
- **`ogc_api`** - whether the [OGC API](ogc-api.md) is served under `/ogc`.
- **`metrics`** - whether Prometheus metrics are served at `/_/metrics`.
