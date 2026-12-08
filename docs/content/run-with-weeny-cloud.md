---
description: Deploying Martin and PostGIS together on Weeny Cloud
icon: material/server
tags:
  - deployment
  - docker
  - docker-compose
---

# Using with Weeny Cloud

[Weeny Cloud](https://weeny.cloud/) can deploy Martin and PostGIS together on one server. The installation includes a sample point in a PostGIS table and a private HTTPS endpoint for Martin.

## Deployment

1. Open [Deploy Martin on Weeny Cloud](https://weeny.cloud/deploy/martin).
2. Sign in and select a server for the installation.
3. Open the private HTTPS URL when the installation finishes.

Open `/catalog` to find the `places` source, `/places` for its TileJSON, and `/places/0/0/0` to fetch a vector tile. Requests to the private URL need Weeny Cloud authentication.

PostGIS is reachable from Martin over the internal Compose network. The [Weeny Cloud Martin guide](https://weeny.cloud/recipes/martin) shows how to load your own geometries into the database.
