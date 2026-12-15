# Martin demo site

The site behind [martin.maplibre.org](https://martin.maplibre.org): a live map of January 2017 NYC taxi pickups.
Martin serves the taxi zones from the PostGIS function `get_trips` (`db/initdb/01.sql`); the basemap comes from Carto.

## Run it

```shell
just demo::up
```

Open https://localhost. nginx serves the site and proxies `/tiles/` to Martin.

## Work on the frontend

```shell
just demo::up-backend          # db and Martin on :3000
cd frontend && npm install && npm run dev
```

The dev server proxies `/tiles` to `MARTIN_URL` (default `http://localhost:3000`).
