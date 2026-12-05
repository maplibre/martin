# Martin demo site

The site behind [martin.maplibre.org](https://martin.maplibre.org): a live map with one scene per kind of source Martin serves.
Every tile, style and font on it goes through a single Martin instance (`tiles/config.yaml`):

| Scene     | What                 | Martin source                                     | Where it comes from                |
|-----------|----------------------|---------------------------------------------------|------------------------------------|
| Taxi      | Taxi zones           | PostGIS function `get_trips` (`db/initdb/01.sql`) | the `db` service                   |
| Terrain   | 3D ground            | passthrough `elevation`                           | Mapzen Terrain Tiles on AWS        |
| Terrain   | Shaded relief        | passthrough `hillshade`, `convert_to_hillshade`   | Mapzen Terrain Tiles on AWS        |
| Terrain   | Contour lines        | passthrough `contours`, `convert_to_contour`      | Mapzen Terrain Tiles on AWS        |
| both      | Basemap              | MBTiles `basemap`                                 | `just demo::basemap` (`martin cp`) |
| both      | Light and dark style | styles `light`, `dark` (`tiles/styles`)           | `tiles/prepare_styles.py`          |
| both      | Label fonts          | Noto Sans                                         | `just demo::basemap`               |
| both      | Map icons            | sprite `basemap` (`tiles/sprites/basemap`)        | in this repo                       |
| -         | Web UI at `/tiles/`  | `web_ui: enableforall`                            | built into Martin                  |

The terrain sources fetch their input from `elevation-tiles-prod.s3.amazonaws.com` on demand,
so that scene needs Martin to reach the internet. nginx caches what Martin returns.

## Run it

```shell
just demo::basemap   # once: downloads New York from OSM and builds tiles/data/nyc.mbtiles (about 90 seconds)
just demo::up
```

Open https://localhost. nginx serves the site and proxies `/tiles/` to Martin.

## Work on the frontend

```shell
just demo::up-backend          # db and Martin on :3000
cd frontend && npm install && npm run dev
```

The dev server proxies `/tiles` to `MARTIN_URL` (default `http://localhost:3000`).

## Regenerate the map styles

The styles are Positron and Dark Matter from OpenMapTiles, rewritten to use Martin's basemap, fonts and sprites:

```shell
curl -sSfLo positron.raw.json https://raw.githubusercontent.com/openmaptiles/positron-gl-style/master/style.json
curl -sSfLo dark-matter.raw.json https://raw.githubusercontent.com/openmaptiles/dark-matter-gl-style/master/style.json
python3 tiles/prepare_styles.py positron.raw.json dark-matter.raw.json
npx @biomejs/biome format --write tiles/styles   # the repo's JSON formatting
```
