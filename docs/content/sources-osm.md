---
description: Generating tilesets from OpenStreetMap PBF files with martin cp --mode bulk
icon: material/map-legend
tags:
  - openstreetmap
  - tile-sources
  - configuration
---

# OpenStreetMap PBF Sources

!!! note
    Only the [bulk mode](martin-generate.md) of `martin cp` and [`martin test`](martin-test.md) can process these sources.
    The tile serving mode can only serve them after they are brought into a more suitable format.

Martin reads one `.osm.pbf` file per source, using [layers](sources-pg-layers.md).

```yaml
osm:
  sources:
    berlin:
      path: berlin-latest.osm.pbf
      tags: [highway, name, building]
      layers:
        roads:
          geometry: line
          where: "highway in ['motorway', 'trunk', 'primary']"
          attributes: [highway, name]
        buildings:
          geometry: polygon
          minzoom: 14
          where: "building != null"
          attributes: []
```

```bash
martin cp --mode bulk --config config.yaml --source berlin --output-file berlin.mbtiles
```

A run renders `osm` and [`shapefile`](sources-shapefile.md) sources together, or database sources, not both.
[Building a basemap from OpenStreetMap](recipe-osm-basemap.md) has one possible basemap schema, and
[Building OpenMapTiles from OpenStreetMap](recipe-osm-openmaptiles.md) another.

## Settings

| Key                                   | Meaning                                                              |
|---------------------------------------|----------------------------------------------------------------------|
| `path`                                | The `.osm.pbf` file                                                  |
| `tags`                                | The tag keys the layers read, each a string property                 |
| `relations`                           | Named [relation sets](#relation-membership) that members can read    |
| `inside`                              | Named [sets](#objects-inside-a-polygon) of objects inside polygons   |
| `layers`                              | Output layers, as for [table sources](sources-pg-layers.md)          |
| `minzoom`, `maxzoom`                  | Narrow the zooms of `--min-zoom` and `--max-zoom`                    |
| `extent`, `buffer`, `clip_geom`       | Defaults for the contained layers                                    |

## Supported Features and handling

| OSM object                                           | Feature                      | `osm_type` | Feature id  |
|------------------------------------------------------|------------------------------|------------|-------------|
| Node with tags, or a member of a relation set        | point                        | `node`     | id * 10 + 1 |
| Way with tags, or a member of a relation set         | line, polygon or both, below | `way`      | id * 10 + 2 |
| Relation with `type=multipolygon` or `type=boundary` | polygon or multipolygon      | `relation` | id * 10 + 3 |

Martin leaves out objects without tags that are in no [relation set](#relation-membership), and other relations.
Martin reads a way as Planetiler does, whatever its other tags:

| Way                                     | Polygon | Line |
|-----------------------------------------|---------|------|
| Not closed                              | no      | yes  |
| Closed, no `area` tag or another value  | yes     | yes  |
| Closed, `area=yes`                      | yes     | no   |
| Closed, `area=no`                       | no      | yes  |
| Closed, fewer than 4 nodes              | no      | yes  |
| Closed, fewer than 4 nodes, `area=yes`  | no      | no   |

Layers of polygons take the polygon and layers of lines the line, both with the way's feature id.
A closed `highway=pedestrian` way can be both a street and a street area.
Layers of any geometry, such as `geometry: centroid`, take the polygon only, as does a layer whose `geometry`
list takes polygons and lines, so it draws the way once.
For a closed way, `line_centroid` is the centroid of the polygon it encloses, as in Planetiler.

A relation's member ways are joined into rings.
A ring inside an odd number of others is a hole, whatever its role.
A way or relation whose nodes are not in the file is left out, as is a relation with a member way that is not.

Each key in `tags` is a string property, `null` where the object does not have the tag or its value is empty.
`osm_type` and `osm_id` are always properties.
`osm_id` is the object's OSM id as an integer, not the feature id, which is `osm_id * 10 + 1`, `2` or `3`.
An expression reading a key not in `tags` fails the run. A tag such as `name:en` is read with
`feature['name:en']`.

## Relation membership

A node or way can read the relations it is a member of, as Planetiler's `relationInfo` does.
`relations` names sets of relations. Each set has a `where` over the relation's tags and the `tags` its members see.

```yaml
osm:
  sources:
    omt:
      path: berlin-latest.osm.pbf
      tags: [highway, name]
      relations:
        admin:
          where: "type == 'boundary' && boundary == 'administrative'"
          tags: [admin_level, disputed, name]
        route:
          where: "type == 'route' && route in ['road', 'hiking']"
          tags: [network, ref, name, colour]
      layers:
        boundary:
          geometry: line
          where: "size(relations.admin) > 0"
          attributes:
            admin_level: "relations.admin.map(r, int(r.admin_level)).min()"
        roads:
          geometry: line
          where: "highway != null"
          attributes:
            highway: highway
            network: "size(relations.route) > 0 ? relations.route[0].network : null"
```

In layer expressions, `relations.<set>` is a list with one map per relation of the set the object is a member of:

| Key                | Value                                                          |
|--------------------|----------------------------------------------------------------|
| each of the `tags` | The relation's tag, a string, `null` where it does not have it |
| `id`               | The relation's OSM id                                          |
| `role`             | The object's role in the relation, `''` without one            |

- The list is ordered by relation id. An object in the same relation with two roles sees it twice, once per role.
- An object in no relation of the set gets an empty list. Naming a set that `relations` does not define fails the run.
- A node or way without tags is read when it is a member of a relation of some set, with every tag `null`, so a
  layer of lines can draw the member ways of boundaries.
- Only nodes and ways see their relations. A relation drawn as a polygon gets empty lists.
- `list.min()` and `list.max()`, or `min(list)` and `max(list)`, give the smallest and largest element, `null` for an
  empty list. `min(a, b)` and `max(a, b)` compare their arguments.
- A set's `tags` cannot be `id` or `role`.

Martin finds the relations of the sets, and the nodes and ways that are their members, while it reads the relations
before the nodes and ways, in the same pass that reads the `multipolygon` and `boundary` relations. Memory grows with
the number of members: about 16 bytes per membership.

## Objects inside a polygon

A polygon can read the objects that lie inside it, such as the building parts of a building outline or the passages
through it. `inside` names sets of objects. Each set has a `where` over the object, as a layer's `where` reads it,
and the `tags` the polygon sees.

```yaml
osm:
  sources:
    munich:
      path: munich.osm.pbf
      tags: [building, "building:part", tunnel, highway, maxheight]
      inside:
        parts:
          where: "feature['building:part'] != null && feature['building:part'] != 'no'"
        passages:
          where: "tunnel == 'building_passage'"
          tags: [highway, maxheight]
          geometry: line
      layers:
        buildings:
          geometry: polygon
          where: "building != null || feature['building:part'] != null"
          attributes:
            hide_3d: "building != null && size(inside.parts) > 0 ? true : null"
```

In layer expressions, `inside.<set>` is a list with one map per object of the set inside the polygon:

| Key                | Value                                                        |
|--------------------|--------------------------------------------------------------|
| each of the `tags` | The object's tag, a string, `null` where it does not have it |
| `id`               | The object's OSM id                                          |
| `osm_type`         | `node`, `way` or `relation`                                  |

A set holds tagged nodes, tagged ways, and `type=multipolygon` relations. Its nodes are points, and its `geometry`
decides what its ways and relations are:

| `geometry` | Ways                                                    | `multipolygon` relations |
|------------|---------------------------------------------------------|--------------------------|
| unset      | A closed way is a polygon unless `area=no`, else a line | Polygons                 |
| `line`     | Every way is a line, a closed one a ring                | Not in the set           |
| `polygon`  | Only closed ways without `area=no`, as polygons         | Polygons                 |

An object is inside a polygon when:

| Object  | Inside when                                                        |
|---------|--------------------------------------------------------------------|
| Point   | It lies in the polygon's interior                                  |
| Line    | Some part of it runs through the interior, not only along the edge |
| Polygon | Its point on surface lies in the interior                          |

- The list is ordered by type, nodes first, then by id.
- A polygon is never inside itself, so a way tagged both `building` and `building:part` does not see itself.
- Only polygons see objects: a closed way's polygon, and a `multipolygon` or `boundary` relation. Points and lines get
  empty lists. Naming a set that `inside` does not define fails the run.
- No zoom changes which objects are inside, and `--bbox` and [`martin test`](martin-test.md) do not limit them.
- A set's `tags` must be keys of the source's `tags`, and cannot be `id`, `osm_id` or `osm_type`.
- A set's `where` cannot call `area`.

A closed footway around a courtyard is a polygon unless the set's `geometry` is `line`. As a polygon, a
[`cut`](sources-pg-layers.md#cut) takes the courtyard with it.

Martin finds the objects in up to three more passes over the whole file after it loads the node locations, and only
for the sets some layer reads or cuts by. Memory grows with the objects of the sets: about 100 bytes per object, plus
its tags, plus 16 bytes per node of a line. In a set a `cut` uses, each object also keeps its shape, with 16 more bytes
per node of a way or relation.

## Reading only what the layers take

The `where` and `geometry` of every layer are checked while the file is read, as PostgreSQL checks them for table
sources:

1. An object type no layer can take is not decoded. Without layers that take lines or polygons, the node
   locations are not even loaded.
2. A block of the file whose strings cannot hold a match, such as one without the string `highway` for
   `highway == 'primary'`, is skipped before it is decompressed in full.
3. Each object's tags are checked before the locations of a way's nodes are looked up.
4. A closed way is read as a line only if a layer with `geometry: line` may take it.

This needs the same equivalent of `where` as [table sources](sources-pg-layers.md#features) do. Without one, Martin
reads every tagged object and checks `where` itself, with the same result.
A `where` can read `relations` as `size(relations.<set>) > 0` or `size(relations.<set>) == 0`: the object is checked
against the members the relation pass found, but no block is skipped for it. Any other use of `relations` in a
`where` has no equivalent, and Martin then reads every object that is tagged or a member of a relation set.
To skip blocks, Martin treats each test in a `where` that reads `inside` as true, so the rest of the `where` still
skips them: `building != null && size(inside.parts) > 0` skips the blocks without a `building` tag.

## Node locations

Martin builds ways and relations from node locations, which it loads before it reads the file. For a PBF of up to
512 MiB, it keeps them in memory, about 30 bytes per node. For a larger file, it keeps them in a file of about
5 bytes per node in the first `--temp-dir`, and deletes that file when the run ends.

## Draw order

Without `sort_by`, features keep the order of the file, nodes before ways, then relations by id.
The output does not depend on `--threads`.
