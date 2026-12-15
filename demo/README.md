# Martin demo site

The site behind [martin.maplibre.org](https://martin.maplibre.org): a live map of January 2017 NYC taxi pickups.
A single Martin instance serves everything on the map:

| What                 | Martin source                                    | Where it comes from              |
|----------------------|--------------------------------------------------|----------------------------------|
| Taxi zones           | PostGIS function `get_trips` (`db/initdb/01.sql`) | the `db` service                 |
| Basemap              | MBTiles `basemap`                                | `just demo::basemap` (`martin cp`) |
| Light and dark style | styles `light`, `dark` (`tiles/styles`)           | `tiles/prepare_styles.py`        |
| Label fonts          | Noto Sans                                        | `just demo::basemap`             |
| Map icons            | sprite `basemap` (`tiles/sprites/basemap`)        | in this repo                     |

## Run it

```shell
just demo::basemap   # once: downloads New York from OSM and builds tiles/data/nyc.mbtiles (about a minute)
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
