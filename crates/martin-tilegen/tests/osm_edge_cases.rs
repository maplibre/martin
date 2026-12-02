#![expect(clippy::unwrap_used, clippy::panic, reason = "tests fail by panicking")]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a protobuf encoder reinterprets integers on purpose"
)]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use geo::{Area, MapCoordsInPlace as _, Validation as _};
use geo_types::{Coord, LineString, MultiPolygon, Polygon, coord};
use indoc::indoc;
use martin_tilegen::osm::{NodeStore, Objects, OsmSource, OsmTable, columns};
use martin_tilegen::plan::{
    AttributesDef, ColumnDef, ComputedAttr, CutDef, CutKeep, DerivedPoint, GeometryDef, GeometryType, InsideGeometry,
    InsideSetDef, LayerDef, Plan, RelationSetDef, TableDef, ValueDef,
};
use martin_tilegen::source::{FeatureSource as _, Geometry};
use martin_tilegen::{FeatureGeom, LayerGrid, project};
use tilejson::Bounds;
use wkt::ToWkt as _;

const GRID: LayerGrid = LayerGrid {
    extent: 4096,
    buffer: 64,
};

#[derive(Default)]
struct Pb(Vec<u8>);

impl Pb {
    fn varint(&mut self, mut v: u64) -> &mut Self {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
        self
    }

    fn uint(&mut self, field: u32, v: u64) -> &mut Self {
        self.varint(u64::from(field << 3)).varint(v)
    }

    fn sint(&mut self, field: u32, v: i64) -> &mut Self {
        self.uint(field, zigzag(v))
    }

    fn bytes(&mut self, field: u32, b: &[u8]) -> &mut Self {
        self.varint(u64::from((field << 3) | 2)).varint(b.len() as u64);
        self.0.extend_from_slice(b);
        self
    }

    fn packed(&mut self, field: u32, values: impl IntoIterator<Item = u64>) -> &mut Self {
        let mut inner = Self::default();
        for v in values {
            inner.varint(v);
        }
        self.bytes(field, &inner.0)
    }

    fn deltas(&mut self, field: u32, values: &[i64]) -> &mut Self {
        let mut last = 0;
        self.packed(
            field,
            values.iter().map(|&v| {
                let delta = v - last;
                last = v;
                zigzag(delta)
            }),
        )
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn blob(out: &mut Vec<u8>, kind: &str, data: &[u8]) {
    let mut blob = Pb::default();
    blob.bytes(1, data).uint(2, data.len() as u64);
    let mut header = Pb::default();
    header.bytes(1, kind.as_bytes()).uint(3, blob.0.len() as u64);
    out.extend_from_slice(&u32::try_from(header.0.len()).unwrap().to_be_bytes());
    out.extend_from_slice(&header.0);
    out.extend_from_slice(&blob.0);
}

fn field<'a>(words: &[&'a str], prefix: char) -> &'a str {
    words.iter().find_map(|w| w.strip_prefix(prefix)).unwrap_or("")
}

fn list(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').filter(|s| !s.is_empty())
}

fn object(line: &str, strings: &mut Vec<String>, index: &mut HashMap<String, u64>) -> (u32, Pb) {
    let mut sid = |s: &str| {
        *index.entry(s.to_owned()).or_insert_with(|| {
            strings.push(s.to_owned());
            strings.len() as u64 - 1
        })
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let kind = words[0].chars().next().unwrap();
    let id: i64 = words[0].split_at(1).1.parse().unwrap();
    let (keys, vals): (Vec<u64>, Vec<u64>) = list(field(&words, 'T'))
        .map(|kv| kv.split_once('=').unwrap())
        .map(|(k, v)| (sid(k), sid(v)))
        .unzip();
    let mut pb = Pb::default();
    match kind {
        'n' => {
            let deg = |c| (field(&words, c).parse::<f64>().unwrap() * 1e7).round() as i64;
            pb.sint(1, id)
                .packed(2, keys)
                .packed(3, vals)
                .sint(8, deg('y'))
                .sint(9, deg('x'));
        }
        'w' => {
            let refs: Vec<i64> = list(field(&words, 'N'))
                .map(|n| n.split_at(1).1.parse().unwrap())
                .collect();
            pb.uint(1, id as u64).packed(2, keys).packed(3, vals).deltas(8, &refs);
        }
        'r' => {
            let members: Vec<(u64, i64, u64)> = list(field(&words, 'M'))
                .map(|m| {
                    let (member, role) = m.split_once('@').unwrap();
                    let (kind, id) = member.split_at(1);
                    let kind = match kind {
                        "n" => 0,
                        "w" => 1,
                        _ => 2,
                    };
                    (sid(role), id.parse().unwrap(), kind)
                })
                .collect();
            let ids: Vec<i64> = members.iter().map(|m| m.1).collect();
            pb.uint(1, id as u64)
                .packed(2, keys)
                .packed(3, vals)
                .packed(8, members.iter().map(|m| m.0))
                .deltas(9, &ids)
                .packed(10, members.iter().map(|m| m.2));
        }
        _ => panic!("unknown object {line}"),
    }
    let group_field = match kind {
        'n' => 1,
        'w' => 3,
        _ => 4,
    };
    (group_field, pb)
}

fn block(text: &str) -> Vec<u8> {
    let mut strings = vec![String::new()];
    let mut index = HashMap::new();
    let mut groups: Vec<(u32, Pb)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (field, pb) = object(line, &mut strings, &mut index);
        if groups.last().is_none_or(|(last, _)| *last != field) {
            groups.push((field, Pb::default()));
        }
        groups.last_mut().unwrap().1.bytes(field, &pb.0);
    }
    let mut table = Pb::default();
    for s in &strings {
        table.bytes(1, s.as_bytes());
    }
    let mut out = Pb::default();
    out.bytes(1, &table.0);
    for (_, group) in &groups {
        out.bytes(2, &group.0);
    }
    out.0
}

fn write_pbf(path: &Path, optional_features: &[&str], opl: &str) {
    let mut header = Pb::default();
    header.bytes(4, b"OsmSchema-V0.6");
    for feature in optional_features {
        header.bytes(5, feature.as_bytes());
    }
    let mut file = Vec::new();
    blob(&mut file, "OSMHeader", &header.0);
    for text in opl.split("---") {
        blob(&mut file, "OSMData", &block(text));
    }
    std::fs::write(path, file).unwrap();
}

fn wkt(geometry: Geometry) -> String {
    match geometry {
        Geometry::Point(c) => geo_types::Point(c).wkt_string(),
        Geometry::Line(l) => l.wkt_string(),
        Geometry::Polygon(p) => p.wkt_string(),
        Geometry::Polygons(ps) => MultiPolygon(ps).wkt_string(),
        Geometry::Outline(l) => format!("outline {}", l.wkt_string()),
        other @ (Geometry::Points(_) | Geometry::Lines(_) | Geometry::Wkb(_)) => format!("{other:?}"),
    }
}

#[derive(Clone, Copy)]
enum Store {
    Memory,
    Paged,
}

fn read(store: Store, optional_features: &[&str], opl: &str) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("test.osm.pbf");
    write_pbf(&path, optional_features, opl);
    let node_store = match store {
        Store::Memory => NodeStore::Memory,
        Store::Paged => NodeStore::Paged(dir.path().to_path_buf()),
    };
    let table = OsmTable {
        path: path.clone(),
        node_store,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![LayerDef::new("layer", 0..=14, GRID)],
    };
    let source = OsmSource::new(vec![(def, table)], 1)
        .map_err(|error| error.to_string().replace(&path.display().to_string(), "test.osm.pbf"))?;
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    let id = feature.id.unwrap();
                    let kind = ["", "n", "w", "r"][(id % 10) as usize];
                    writeln!(out, "{kind}{} {}", id / 10, wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .map_err(|error| error.to_string())?;
    }
    Ok(out)
}

fn features(store: Store, optional_features: &[&str], opl: &str) -> String {
    read(store, optional_features, opl).unwrap()
}

fn read_error(store: Store, optional_features: &[&str], opl: &str) -> String {
    read(store, optional_features, opl).unwrap_err()
}

fn layer_features(def: TableDef, opl: &str) -> String {
    layer_features_of(def, opl, Objects::Taken, None)
}

/// The props each layer gives the features of `opl` that a table reading `objects` within `bounds` reads.
fn layer_features_of(def: TableDef, opl: &str, objects: Objects, bounds: Option<Bounds>) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(&path, &[], opl);
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds,
        objects,
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut evaluator = source.plan().evaluator();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in &batch.features {
                    let geom = feature.geometry.feature_geom().unwrap();
                    evaluator
                        .evaluate(0, feature, geom, |evaluated| {
                            let debug = format!("{evaluated:?}");
                            let props = debug
                                .split_once(", props: ")
                                .unwrap()
                                .1
                                .split_once(", bands")
                                .unwrap()
                                .0;
                            writeln!(out, "{} {props}", feature.id.unwrap()).unwrap();
                            Ok(())
                        })
                        .unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    out
}

#[test]
fn way_between_the_blocks_of_its_nodes() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n3 x1 y1
        n4 x0 y1
    "};
    insta::assert_snapshot!(features(Store::Memory, &[], opl), @"w10 LINESTRING(0 0,1 0,1 1,0 1)");
}

#[test]
fn way_between_the_blocks_of_its_nodes_in_the_paged_node_store() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n3 x1 y1
        n4 x0 y1
    "};
    insta::assert_snapshot!(features(Store::Paged, &[], opl), @"w10 LINESTRING(0 0,1 0,1 1,0 1)");
}

#[test]
fn way_between_the_blocks_of_its_nodes_in_a_file_declared_sorted() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n3 x1 y1
        n4 x0 y1
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"w10 LINESTRING(0 0,1 0,1 1,0 1)");
}

#[test]
fn way_between_the_blocks_of_its_nodes_in_a_file_declared_sorted_in_the_paged_node_store() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n3 x1 y1
        n4 x0 y1
    "};
    insta::assert_snapshot!(features(Store::Paged, &["Sort.Type_then_ID"], opl), @"w10 LINESTRING(0 0,1 0,1 1,0 1)");
}

#[test]
fn way_before_its_nodes_in_one_block() {
    let opl = indoc! {"
        w10 Tname=road Nn1,n2
        n1 x0 y0
        n2 x1 y0
    "};
    insta::assert_snapshot!(features(Store::Memory, &[], opl), @"w10 LINESTRING(0 0,1 0)");
}

#[test]
fn way_before_its_nodes_in_one_block_in_the_paged_node_store() {
    let opl = indoc! {"
        w10 Tname=road Nn1,n2
        n1 x0 y0
        n2 x1 y0
    "};
    insta::assert_snapshot!(features(Store::Paged, &[], opl), @"w10 LINESTRING(0 0,1 0)");
}

#[test]
fn relations_then_ways_then_nodes() {
    let opl = indoc! {"
        r100 Ttype=multipolygon,name=area Mw10@outer
        ---
        w10 Nn1,n2,n3,n1
        ---
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
    "};
    insta::assert_snapshot!(features(Store::Memory, &[], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn relations_then_ways_then_nodes_in_the_paged_node_store() {
    let opl = indoc! {"
        r100 Ttype=multipolygon,name=area Mw10@outer
        ---
        w10 Nn1,n2,n3,n1
        ---
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
    "};
    insta::assert_snapshot!(features(Store::Paged, &[], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn node_ids_out_of_order_fail_the_read() {
    let opl = indoc! {"
        n3 x1 y1
        n4 x0 y1
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n1 x0 y0
        n2 x1 y0
    "};
    insta::assert_snapshot!(read_error(Store::Memory, &[], opl), @"Cannot read test.osm.pbf: node IDs must be loaded in ascending order: 1 after 4");
}

#[test]
fn node_ids_out_of_order_fail_the_read_in_the_paged_node_store() {
    let opl = indoc! {"
        n3 x1 y1
        n4 x0 y1
        ---
        w10 Tname=road Nn1,n2,n3,n4
        ---
        n1 x0 y0
        n2 x1 y0
    "};
    insta::assert_snapshot!(read_error(Store::Paged, &[], opl), @"Cannot read test.osm.pbf: node IDs must be loaded in ascending order: 1 after 4");
}

#[test]
fn node_twice_fails_the_read() {
    let opl = indoc! {"
        n1 x0 y0 Tname=a
        ---
        n1 x1 y1 Tname=b
    "};
    insta::assert_snapshot!(read_error(Store::Memory, &[], opl), @"Cannot read test.osm.pbf: node IDs must be loaded in ascending order: 1 after 1");
}

#[test]
fn node_twice_fails_the_read_in_the_paged_node_store() {
    let opl = indoc! {"
        n1 x0 y0 Tname=a
        ---
        n1 x1 y1 Tname=b
    "};
    insta::assert_snapshot!(read_error(Store::Paged, &[], opl), @"Cannot read test.osm.pbf: node IDs must be loaded in ascending order: 1 after 1");
}

#[test]
fn relation_that_is_its_own_member() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=self Mw10@outer,r100@
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn relations_that_are_members_of_each_other() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        n4 x0 y1
        ---
        w10 Nn1,n2,n3,n1
        w11 Nn1,n3,n4,n1
        ---
        r100 Ttype=multipolygon,name=a Mw10@outer,r101@
        r101 Ttype=multipolygon,name=b Mw11@outer,r100@
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"
    r100 POLYGON((1 1,0 0,1 0,1 1))
    r101 POLYGON((0 1,0 0,1 1,0 1))
    ");
}

#[test]
fn boundary_of_only_subareas_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3,n1
        ---
        r100 Ttype=boundary,name=sub Mw10@outer
        r101 Ttype=boundary,name=super Mr100@subarea,r101@subarea
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn closed_way_listed_twice_counts_once() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=twice Mw10@outer,w10@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn open_way_listed_twice_counts_once() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3
        w11 Nn3,n1
        ---
        r100 Ttype=multipolygon,name=twice Mw10@outer,w11@outer,w10@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn ring_of_open_ways_in_any_order_and_direction() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        n4 x0 y1
        ---
        w10 Nn1,n2
        w11 Nn3,n2
        w12 Nn3,n4
        w13 Nn1,n4
        ---
        r100 Ttype=multipolygon,name=rev Mw11@outer,w13@outer,w10@outer,w12@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((0 1,0 0,1 0,1 1,0 1))");
}

#[test]
fn rings_touching_at_a_node_become_two_polygons() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        n4 x2 y1
        n5 x2 y2
        ---
        w10 Nn1,n2,n3
        w11 Nn3,n1
        w12 Nn3,n4,n5
        w13 Nn5,n3
        ---
        r100 Ttype=multipolygon,name=eight Mw10@outer,w12@outer,w11@outer,w13@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 MULTIPOLYGON(((1 1,0 0,1 0,1 1)),((2 2,1 1,2 1,2 2)))");
}

#[test]
fn inner_ring_is_a_hole() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x4 y0
        n3 x4 y4
        n4 x0 y4
        n5 x1 y1
        n6 x2 y1
        n7 x2 y2
        ---
        w10 Nn1,n2,n3,n4,n1
        w11 Nn5,n6,n7,n5
        ---
        r100 Ttype=multipolygon,name=hole Mw11@inner,w10@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r100 POLYGON((0 4,0 0,4 0,4 4,0 4),(1 1,2 2,2 1,1 1))");
}

#[test]
fn relation_with_a_way_the_file_lacks_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=partial Mw10@outer,w99@outer
        r101 Ttype=multipolygon,name=whole Mw10@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r101 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn relation_with_a_node_the_file_lacks_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n99,n1
        w11 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=lacks Mw10@outer
        r101 Ttype=multipolygon,name=whole Mw11@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r101 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn relation_with_a_node_the_file_lacks_is_left_out_in_the_paged_node_store() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n99,n1
        w11 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=lacks Mw10@outer
        r101 Ttype=multipolygon,name=whole Mw11@outer
    "};
    insta::assert_snapshot!(features(Store::Paged, &["Sort.Type_then_ID"], opl), @"r101 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn relation_whose_ways_do_not_close_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2,n3
        w11 Nn1,n2,n3,n1
        ---
        r100 Ttype=multipolygon,name=open Mw10@outer
        r101 Ttype=multipolygon,name=whole Mw11@outer
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"r101 POLYGON((1 1,0 0,1 0,1 1))");
}

#[test]
fn way_with_a_node_the_file_lacks_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n99
        w11 Tname=road Nn1,n2
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"w11 LINESTRING(0 0,1 0)");
}

#[test]
fn way_with_a_node_the_file_lacks_is_left_out_in_the_paged_node_store() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n99
        w11 Tname=road Nn1,n2
    "};
    insta::assert_snapshot!(features(Store::Paged, &["Sort.Type_then_ID"], opl), @"w11 LINESTRING(0 0,1 0)");
}

#[test]
fn way_of_one_node_is_left_out() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1
        w11 Tname=road Nn1,n2
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"w11 LINESTRING(0 0,1 0)");
}

#[test]
fn way_that_revisits_its_nodes_keeps_them() {
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Tname=road Nn1,n2,n1,n2,n3
    "};
    insta::assert_snapshot!(features(Store::Memory, &["Sort.Type_then_ID"], opl), @"w10 LINESTRING(0 0,1 0,0 0,1 0,1 1)");
}

#[test]
fn empty_tag_value_reads_as_null() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 Tname=,amenity=cafe x0 y0
            n2 Tname=Berlin,amenity=cafe x1 y0
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned(), "amenity".to_owned()]),
        layers: vec![LayerDef {
            filter: Some("name == null || name == ''".to_owned()),
            ..LayerDef::new("layer", 0..=14, GRID)
        }],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    let props: Vec<String> = feature
                        .props
                        .iter()
                        .map(|(key, value)| format!("{}={value:?}", key.index()))
                        .collect();
                    writeln!(out, "{} {}", feature.id.unwrap(), props.join(" ")).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @r#"11 0=Str("node") 1=I64(1) 3=Str("cafe")"#);
}

#[test]
fn closed_way_is_a_polygon_and_its_outline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Tname=square Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"
    102 POLYGON((0 0,1 0,1 1,0 1,0 0))
    102 outline LINESTRING(0 0,1 0,1 1,0 1,0 0)
    ");
}

#[test]
fn closed_building_is_a_polygon_and_its_outline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"
    102 POLYGON((0 0,1 0,1 1,0 1,0 0))
    102 outline LINESTRING(0 0,1 0,1 1,0 1,0 0)
    ");
}

#[test]
fn closed_way_with_area_yes_is_only_a_polygon() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Thighway=pedestrian,area=yes Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"102 POLYGON((0 0,1 0,1 1,0 1,0 0))");
}

#[test]
fn closed_way_with_area_no_is_only_a_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Tbuilding=yes,area=no Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"102 LINESTRING(0 0,1 0,1 1,0 1,0 0)");
}

#[test]
fn closed_way_with_another_area_value_is_a_polygon_and_its_outline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Tname=square,area=Yes Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"
    102 POLYGON((0 0,1 0,1 1,0 1,0 0))
    102 outline LINESTRING(0 0,1 0,1 1,0 1,0 0)
    ");
}

#[test]
fn closed_way_of_three_nodes_is_only_a_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            ---
            w10 Tbuilding=yes Nn1,n2,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"102 LINESTRING(0 0,1 0,0 0)");
}

#[test]
fn closed_way_of_three_nodes_with_area_yes_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            ---
            w10 Tbuilding=yes,area=yes Nn1,n2,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"");
}

#[test]
fn open_way_with_area_yes_is_a_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            ---
            w10 Tname=open,area=yes Nn1,n2,n3
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["name".to_owned()]),
        layers: vec![
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                ..LayerDef::new("lines", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Polygon.into()],
                ..LayerDef::new("polygons", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"102 LINESTRING(0 0,1 0,1 1)");
}

#[test]
fn layer_of_lines_reads_closed_ways_as_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Thighway=pedestrian Nn1,n2,n3,n4,n1
            w11 Thighway=pedestrian,area=yes Nn1,n2,n3,n4,n1
            w12 Thighway=pedestrian,area=no Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["highway".to_owned()]),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Line.into()],
            filter: Some("highway == 'pedestrian'".to_owned()),
            ..LayerDef::new("streets", 0..=14, GRID)
        }],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"
    102 outline LINESTRING(0 0,1 0,1 1,0 1,0 0)
    122 LINESTRING(0 0,1 0,1 1,0 1,0 0)
    ");
}

#[test]
fn layer_of_polygons_reads_no_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Thighway=pedestrian Nn1,n2,n3,n4,n1
            w11 Thighway=pedestrian,area=yes Nn1,n2,n3,n4,n1
            w12 Thighway=pedestrian,area=no Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["highway".to_owned()]),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Polygon.into()],
            filter: Some("highway == 'pedestrian'".to_owned()),
            ..LayerDef::new("street_polygons", 0..=14, GRID)
        }],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"
    102 POLYGON((0 0,1 0,1 1,0 1,0 0))
    112 POLYGON((0 0,1 0,1 1,0 1,0 0))
    ");
}

#[test]
fn layer_of_any_geometry_with_a_where_reads_no_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(
        &path,
        &[],
        indoc! {"
            n1 x0 y0
            n2 x1 y0
            n3 x1 y1
            n4 x0 y1
            ---
            w10 Tamenity=school Nn1,n2,n3,n4,n1
        "},
    );
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: columns(&["amenity".to_owned(), "highway".to_owned()]),
        layers: vec![
            LayerDef {
                filter: Some("amenity == 'school'".to_owned()),
                ..LayerDef::new("pois", 0..=14, GRID)
            },
            LayerDef {
                geometry: vec![GeometryType::Line.into()],
                filter: Some("highway == 'pedestrian'".to_owned()),
                ..LayerDef::new("streets", 0..=14, GRID)
            },
        ],
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |batch| {
                for feature in batch.features {
                    writeln!(out, "{} {}", feature.id.unwrap(), wkt(feature.geometry)).unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    insta::assert_snapshot!(out, @"102 POLYGON((0 0,1 0,1 1,0 1,0 0))");
}

#[test]
fn a_way_in_two_admin_relations_sees_both_ordered_by_id() {
    let def = TableDef {
        columns: [
            columns(&["name".to_owned()]),
            vec![ColumnDef::Relations(vec![RelationSetDef {
                name: "admin".to_owned(),
                filter: "type == 'boundary' && boundary == 'administrative'".to_owned(),
                tags: vec!["admin_level".to_owned(), "name".to_owned()],
            }])],
        ]
        .concat(),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Line.into()],
            attributes: AttributesDef::Computed {
                attributes: vec![
                    ComputedAttr {
                        name: "admin".to_owned(),
                        value: ValueDef::Expr(
                            "relations.admin.map(r, string(r.id) + ' ' + r.role + ' ' + r.name).join(', ')".to_owned(),
                        ),
                        zooms: 0..=14,
                    },
                    ComputedAttr {
                        name: "admin_level".to_owned(),
                        value: ValueDef::Expr("relations.admin.map(r, int(r.admin_level)).min()".to_owned()),
                        zooms: 0..=14,
                    },
                ],
                prefixes: vec![],
            },
            ..LayerDef::new("boundary", 0..=14, GRID)
        }],
    };
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=border Nn1,n2
        ---
        r30 Ttype=boundary,boundary=administrative,admin_level=6,name=County Mw10@outer
        r20 Ttype=boundary,boundary=administrative,admin_level=4,name=State Mw10@outer
        r25 Ttype=route,route=hiking,name=Trail Mw10@
    "};
    insta::assert_snapshot!(layer_features(def, opl), @r#"102 {"admin": Str("20 outer State, 30 outer County"), "admin_level": I64(4)}"#);
}

#[test]
fn an_untagged_member_way_becomes_a_feature() {
    let def = TableDef {
        columns: [
            columns(&["name".to_owned()]),
            vec![ColumnDef::Relations(vec![RelationSetDef {
                name: "admin".to_owned(),
                filter: "type == 'boundary'".to_owned(),
                tags: vec!["admin_level".to_owned()],
            }])],
        ]
        .concat(),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Line.into()],
            filter: Some("size(relations.admin) > 0".to_owned()),
            attributes: AttributesDef::Computed {
                attributes: vec![
                    ComputedAttr {
                        name: "name".to_owned(),
                        value: ValueDef::Expr("name".to_owned()),
                        zooms: 0..=14,
                    },
                    ComputedAttr {
                        name: "admin_level".to_owned(),
                        value: ValueDef::Expr("relations.admin[0].admin_level".to_owned()),
                        zooms: 0..=14,
                    },
                ],
                prefixes: vec![],
            },
            ..LayerDef::new("boundary", 0..=14, GRID)
        }],
    };
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        n3 x1 y1
        ---
        w10 Nn1,n2
        w11 Nn2,n3
        ---
        r20 Ttype=boundary,admin_level=2 Mw10@outer
    "};
    insta::assert_snapshot!(layer_features(def, opl), @r#"102 {"admin_level": Str("2")}"#);
}

#[test]
fn a_way_in_no_relation_of_a_set_gets_an_empty_list() {
    let def = TableDef {
        columns: [
            columns(&["name".to_owned()]),
            vec![ColumnDef::Relations(vec![RelationSetDef {
                name: "admin".to_owned(),
                filter: "type == 'boundary'".to_owned(),
                tags: vec!["admin_level".to_owned()],
            }])],
        ]
        .concat(),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Line.into()],
            attributes: AttributesDef::Computed {
                attributes: vec![ComputedAttr {
                    name: "admin".to_owned(),
                    value: ValueDef::Expr("size(relations.admin)".to_owned()),
                    zooms: 0..=14,
                }],
                prefixes: vec![],
            },
            ..LayerDef::new("roads", 0..=14, GRID)
        }],
    };
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2
        ---
        r20 Ttype=route,route=road Mw10@
    "};
    insta::assert_snapshot!(layer_features(def, opl), @r#"102 {"admin": I64(0)}"#);
}

#[test]
fn a_member_with_two_roles_sees_the_relation_once_per_role() {
    let def = TableDef {
        columns: [
            columns(&["name".to_owned()]),
            vec![ColumnDef::Relations(vec![RelationSetDef {
                name: "route".to_owned(),
                filter: "type == 'route'".to_owned(),
                tags: vec!["ref".to_owned()],
            }])],
        ]
        .concat(),
        layers: vec![LayerDef {
            geometry: vec![GeometryType::Line.into()],
            attributes: AttributesDef::Computed {
                attributes: vec![ComputedAttr {
                    name: "routes".to_owned(),
                    value: ValueDef::Expr("relations.route.map(r, r.ref + ' ' + r.role).join(', ')".to_owned()),
                    zooms: 0..=14,
                }],
                prefixes: vec![],
            },
            ..LayerDef::new("roads", 0..=14, GRID)
        }],
    };
    let opl = indoc! {"
        n1 x0 y0
        n2 x1 y0
        ---
        w10 Tname=road Nn1,n2
        ---
        r20 Ttype=route,ref=A1 Mw10@forward,w10@backward,w10@forward
    "};
    insta::assert_snapshot!(layer_features(def, opl), @r#"102 {"routes": Str("A1 backward, A1 forward")}"#);
}

#[test]
fn an_unknown_relation_set_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(&path, &[], "n1 x0 y0");
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let def = TableDef {
        columns: [
            columns(&["name".to_owned()]),
            vec![ColumnDef::Relations(vec![RelationSetDef {
                name: "admin".to_owned(),
                filter: "type == 'boundary'".to_owned(),
                tags: vec![],
            }])],
        ]
        .concat(),
        layers: vec![LayerDef {
            filter: Some("size(relations.route) > 0".to_owned()),
            ..LayerDef::new("roads", 0..=14, GRID)
        }],
    };
    let error = OsmSource::new(vec![(def, table)], 1).unwrap_err();
    insta::assert_snapshot!(error, @"layer `roads`: `size(relations.route) > 0` reads unknown relation set `route`");
}

/// A table reading `tags`, with the inside sets `sets` and the layers `layers`.
fn inside_table(tags: &[&str], sets: Vec<InsideSetDef>, layers: Vec<LayerDef>) -> TableDef {
    let tags: Vec<String> = tags.iter().map(|&tag| tag.to_owned()).collect();
    TableDef {
        columns: [columns(&tags), vec![ColumnDef::Inside(sets)]].concat(),
        layers,
    }
}

/// The inside set `name` holding the objects for which `filter` holds, which polygons see with `tags`.
fn inside_set(name: &str, filter: &str, tags: &[&str]) -> InsideSetDef {
    InsideSetDef {
        name: name.to_owned(),
        filter: filter.to_owned(),
        tags: tags.iter().map(|&tag| tag.to_owned()).collect(),
        geometry: InsideGeometry::Any,
    }
}

/// A layer `name` of polygons for which `filter` holds, with the attribute `value` from `expr`.
fn polygon_layer(name: &str, filter: &str, expr: &str) -> LayerDef {
    LayerDef {
        geometry: vec![GeometryType::Polygon.into()],
        filter: Some(filter.to_owned()),
        attributes: AttributesDef::Computed {
            attributes: vec![ComputedAttr {
                name: "value".to_owned(),
                value: ValueDef::Expr(expr.to_owned()),
                zooms: 0..=14,
            }],
            prefixes: vec![],
        },
        ..LayerDef::new(name, 0..=14, GRID)
    }
}

/// The nodes `n1` to `n4` of an outline about 111 by 111 meters at `(0, 0)`, which the tests close as way `w10`.
const OUTLINE: &str = "
    n1 x0 y0
    n2 x0.001 y0
    n3 x0.001 y0.001
    n4 x0 y0.001
";

/// The layers of building outlines, with `value` from `expr`.
fn outlines(expr: &str) -> Vec<LayerDef> {
    vec![polygon_layer("buildings", "building != null", expr)]
}

/// The inside set of building parts, which polygons see with their `building:part`.
fn parts() -> Vec<InsideSetDef> {
    vec![inside_set(
        "parts",
        "feature['building:part'] != null && feature['building:part'] != 'no'",
        &["building:part"],
    )]
}

/// Each member of `inside.<set>` as its type and id.
fn members_of(set: &str) -> String {
    format!("inside.{set}.map(m, m.osm_type + ' ' + string(m.id)).join(', ')")
}

#[test]
fn an_outline_sees_the_parts_whose_point_on_surface_is_inside_it() {
    let def = inside_table(&["building", "building:part"], parts(), outlines(&members_of("parts")));
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n5 x0.0002 y0.0002
            n6 x0.0004 y0.0002
            n7 x0.0004 y0.0004
            n8 x0.0002 y0.0004
            n9 x0.0009 y0.0002
            n11 x0.0015 y0.0002
            n12 x0.0015 y0.0004
            n13 x0.0009 y0.0004
            n14 x0.002 y0
            n15 x0.003 y0
            n16 x0.003 y0.001
            n17 x0.002 y0.001
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w20 Tbuilding:part=yes Nn5,n6,n7,n8,n5
            w30 Tbuilding:part=yes Nn9,n11,n12,n13,n9
            w40 Tbuilding=university,building:part=university Nn14,n15,n16,n17,n14
            w50 Tbuilding:part=no Nn5,n6,n7,n8,n5
        "}
    );
    insta::assert_snapshot!(layer_features(def, &opl), @r#"
    102 {"value": Str("way 20")}
    402 {"value": Str("")}
    "#);
}

#[test]
fn multipolygon_relations_are_parts_and_outlines() {
    let def = inside_table(
        &["building", "building:part", "type"],
        parts(),
        outlines(&members_of("parts")),
    );
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n5 x0.0002 y0.0002
            n6 x0.0004 y0.0002
            n7 x0.0004 y0.0004
            n8 x0.0002 y0.0004
            n14 x0.002 y0
            n15 x0.003 y0
            n16 x0.003 y0.001
            n17 x0.002 y0.001
            n18 x0.0022 y0.0002
            n19 x0.0024 y0.0002
            n21 x0.0024 y0.0004
            n22 x0.0022 y0.0004
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w51 Nn5,n6,n7,n8,n5
            w61 Nn14,n15,n16,n17,n14
            w62 Tbuilding:part=roof Nn18,n19,n21,n22,n18
            ---
            r50 Ttype=multipolygon,building:part=yes Mw51@outer
            r60 Ttype=multipolygon,building=yes Mw61@outer
        "}
    );
    insta::assert_snapshot!(layer_features(def, &opl), @r#"
    102 {"value": Str("relation 50")}
    603 {"value": Str("way 62")}
    "#);
}

#[test]
fn a_node_is_inside_when_it_is_in_the_interior() {
    let def = inside_table(
        &["building", "entrance"],
        vec![inside_set("entrances", "entrance != null", &["entrance"])],
        outlines("inside.entrances.map(e, string(e.id) + ' ' + e.entrance).join(', ')"),
    );
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n100 x0.0005 y0.0005 Tentrance=main
            n101 x0.001 y0.0005 Tentrance=service
            n102 x0.002 y0.0005 Tentrance=garage
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
        "}
    );
    insta::assert_snapshot!(layer_features(def, &opl), @r#"102 {"value": Str("100 main")}"#);
}

#[test]
fn a_line_is_inside_when_it_runs_through_the_interior() {
    let def = inside_table(
        &["building", "tunnel"],
        vec![inside_set("passages", "tunnel == 'building_passage'", &[])],
        outlines(&members_of("passages")),
    );
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            n22 x0.0005 y-0.0005
            n23 x0.0005 y0.0005
            n24 x0.002 y0
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
            w71 Ttunnel=building_passage Nn1,n2,n24
            w72 Ttunnel=building_passage Nn22,n23
            w73 Ttunnel=culvert Nn20,n21
        "}
    );
    insta::assert_snapshot!(layer_features(def, &opl), @r#"102 {"value": Str("way 70, way 72")}"#);
}

#[test]
fn members_are_ordered_by_type_then_id_with_the_tags_of_their_set() {
    let def = inside_table(
        &["building", "amenity", "name", "type"],
        vec![inside_set("amenities", "amenity != null", &["amenity", "name"])],
        outlines(
            "inside.amenities.map(a, a.osm_type + ' ' + string(a.id) + ' ' + a.amenity + ' ' + \
             (a.name == null ? 'null' : a.name)).join(', ')",
        ),
    );
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n5 x0.0002 y0.0002
            n6 x0.0004 y0.0002
            n7 x0.0004 y0.0004
            n8 x0.0002 y0.0004
            n9 x0.0006 y0.0006
            n11 x0.0008 y0.0006
            n12 x0.0008 y0.0008
            n13 x0.0006 y0.0008
            n102 x0.0006 y0.0005 Tamenity=waste_basket,name=Bin
            n150 x0.0005 y0.0005 Tamenity=bench
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w80 Tamenity=shelter,name=Hut Nn9,n11,n12,n13,n9
            w91 Nn5,n6,n7,n8,n5
            ---
            r90 Ttype=multipolygon,amenity=parking,name=P Mw91@outer
        "}
    );
    insta::assert_snapshot!(layer_features(def, &opl), @r#"102 {"value": Str("node 102 waste_basket Bin, node 150 bench null, way 80 shelter Hut, relation 90 parking P")}"#);
}

/// A part `w20` inside the east half of [`OUTLINE`].
const EAST_PART: &str = "
    n5 x0.0007 y0.0002
    n6 x0.0009 y0.0002
    n7 x0.0009 y0.0004
    n8 x0.0007 y0.0004
    ---
    w10 Tbuilding=yes Nn1,n2,n3,n4,n1
    w20 Tbuilding:part=yes Nn5,n6,n7,n8,n5
";

#[test]
fn reading_only_one_object_still_finds_every_member() {
    let def = inside_table(&["building", "building:part"], parts(), outlines(&members_of("parts")));
    let opl = format!("{OUTLINE}{EAST_PART}");
    insta::assert_snapshot!(layer_features_of(def, &opl, Objects::One(102), None), @r#"102 {"value": Str("way 20")}"#);
}

#[test]
fn bounds_do_not_limit_the_members() {
    let def = inside_table(&["building", "building:part"], parts(), outlines(&members_of("parts")));
    let opl = format!("{OUTLINE}{EAST_PART}");
    let west = Bounds::new(-0.001, -0.001, 0.0005, 0.002);
    insta::assert_snapshot!(layer_features_of(def, &opl, Objects::Taken, Some(west)), @r#"102 {"value": Str("way 20")}"#);
}

#[test]
fn a_line_or_point_sees_no_members() {
    let def = inside_table(
        &["building", "building:part"],
        parts(),
        vec![LayerDef {
            filter: Some("building != null".to_owned()),
            attributes: AttributesDef::Computed {
                attributes: vec![ComputedAttr {
                    name: "value".to_owned(),
                    value: ValueDef::Expr(members_of("parts")),
                    zooms: 0..=14,
                }],
                prefixes: vec![],
            },
            ..LayerDef::new("any", 0..=14, GRID)
        }],
    );
    let opl = format!("{OUTLINE}{EAST_PART}n30 x0.0008 y0.0003 Tbuilding=yes\n");
    insta::assert_snapshot!(layer_features(def, &opl), @r#"
    301 {"value": Str("")}
    102 {"value": Str("way 20")}
    "#);
}

/// Each feature of `opl` as each layer of `def` draws it, projected as the renderer projects it: the layer, the id,
/// how many polygons it has, their area as a share of the source polygon's, and whether they are invalid once snapped
/// to the grid of a tile at zoom 15. Then the expressions that failed, and how often.
fn cut_features(def: TableDef, opl: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.osm.pbf");
    write_pbf(&path, &[], opl);
    let table = OsmTable {
        path,
        node_store: NodeStore::Memory,
        bounds: None,
        objects: Objects::Taken,
    };
    let source = OsmSource::new(vec![(def, table)], 1).unwrap();
    let mut evaluator = source.plan().evaluator();
    let mut out = String::new();
    for partition in 0..source.partitions() {
        source
            .read(partition, source.plan().table_keys(), &mut |mut batch| {
                for feature in &mut batch.features {
                    let Geometry::Polygon(polygon) = &mut feature.geometry else {
                        continue;
                    };
                    polygon.map_coords_in_place(project::from_lonlat);
                    let area = polygon.unsigned_area();
                    let geom = feature.geometry.feature_geom().unwrap();
                    evaluator
                        .evaluate(0, feature, geom, |evaluated| {
                            let debug = format!("{evaluated:?}");
                            let layer = debug.split('"').nth(1).unwrap();
                            let FeatureGeom::Polygons(polygons) = evaluated.feature().geom else {
                                panic!("{layer} draws no polygons");
                            };
                            let share = polygons.iter().map(Area::unsigned_area).sum::<f64>() / area;
                            let id = feature.id.unwrap();
                            let invalid = if valid_at_z15(polygons) { "" } else { ", invalid at z15" };
                            writeln!(out, "{layer} {id}: {} polygons, {share:.4}{invalid}", polygons.len()).unwrap();
                            Ok(())
                        })
                        .unwrap();
                }
                Ok(())
            })
            .unwrap();
    }
    for failed in source.plan().expr_errors(&evaluator.finish()) {
        writeln!(out, "{} failed {} times: {}", failed.layer, failed.errors, failed.expr).unwrap();
    }
    out
}

/// Whether `polygons`, in Web Mercator unit coordinates, are valid once snapped to the grid of a tile at zoom 15, as
/// the renderer snaps them, dropping repeated vertices and rings without area.
fn valid_at_z15(polygons: &[Polygon<f64>]) -> bool {
    let scale = f64::from(1u32 << 15) * 4096.0;
    let ring = |ring: &LineString<f64>| {
        let mut coords: Vec<Coord<f64>> = Vec::new();
        for c in &ring.0 {
            let c = coord! { x: (c.x * scale).round(), y: (c.y * scale).round() };
            if coords.last() != Some(&c) {
                coords.push(c);
            }
        }
        let ring = LineString::new(coords);
        (Polygon::new(ring.clone(), vec![]).unsigned_area() > 0.0).then_some(ring)
    };
    let snapped: MultiPolygon<f64> = polygons
        .iter()
        .filter_map(|polygon| {
            Some(Polygon::new(
                ring(polygon.exterior())?,
                polygon.interiors().iter().filter_map(ring).collect(),
            ))
        })
        .collect();
    snapped.is_valid()
}

/// Buildings cut by the passages inside them, each as wide as `width`: the rest at `buildings`, and the part over the
/// passages at `roofs`.
fn passage_table(width: &str) -> TableDef {
    passage_table_with(width, 0.0, InsideGeometry::Any)
}

/// [`passage_table`] with a `min_width`, and passages of `geometry`.
fn passage_table_with(width: &str, min_width: f64, geometry: InsideGeometry) -> TableDef {
    let layer = |name: &str, keep: CutKeep| LayerDef {
        cut: Some(CutDef {
            inside: "passages".to_owned(),
            width: width.to_owned(),
            keep,
            min_width,
        }),
        ..polygon_layer(name, "building != null", "null")
    };
    inside_table(
        &["building", "tunnel", "width"],
        vec![InsideSetDef {
            geometry,
            ..inside_set("passages", "tunnel == 'building_passage'", &["width"])
        }],
        vec![layer("buildings", CutKeep::Uncovered), layer("roofs", CutKeep::Covered)],
    )
}

#[test]
fn a_passage_through_a_building_splits_it_and_makes_a_roof() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
        "}
    );
    // 4 of the building's 111.3 meters: 0.0359 of it.
    insta::assert_snapshot!(cut_features(passage_table("4"), &opl), @"
    buildings 102: 2 polygons, 0.9641
    roofs 102: 1 polygons, 0.0359
    ");
}

#[test]
fn a_passage_ending_inside_a_building_cuts_a_notch_with_a_round_end() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n22 x0.0005 y-0.0005
            n23 x0.0005 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w72 Ttunnel=building_passage Nn22,n23
        "}
    );
    // 4 by 55.7 meters and a half disc of 2 meters: 0.0185 of the building.
    insta::assert_snapshot!(cut_features(passage_table("4"), &opl), @"
    buildings 102: 1 polygons, 0.9815
    roofs 102: 1 polygons, 0.0185
    ");
}

#[test]
fn a_passage_without_a_width_above_zero_cuts_nothing() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            n22 x0.0005 y-0.0005
            n23 x0.0005 y0.0015
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage,width=0 Nn20,n21
            w71 Ttunnel=building_passage,width=wide Nn20,n21
            w72 Ttunnel=building_passage Nn22,n23
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("width == null ? null : double(width)"), &opl), @"
    buildings 102: 1 polygons, 1.0000
    buildings failed 1 times: width == null ? null : double(width)
    roofs failed 1 times: width == null ? null : double(width)
    ");
}

#[test]
fn a_node_cuts_a_disc_and_a_polygon_itself_grown_by_half_the_width() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n30 x0.0002 y0.0002 Ttunnel=building_passage
            n31 x0.0005 y0.0005
            n32 x0.0007 y0.0005
            n33 x0.0007 y0.0007
            n34 x0.0005 y0.0007
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w80 Ttunnel=building_passage Nn31,n32,n33,n34,n31
        "}
    );
    // A disc of 2 meters, 12.6 square meters, and a square of 22.3 meters grown by 2, 686 square meters, out of
    // the building's 12,390: 0.0564 of it.
    insta::assert_snapshot!(cut_features(passage_table("4"), &opl), @"
    buildings 102: 1 polygons, 0.9436
    roofs 102: 2 polygons, 0.0564
    ");
}

#[test]
fn a_polygon_of_width_zero_cuts_nothing() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n31 x0.0005 y0.0005
            n32 x0.0007 y0.0005
            n33 x0.0007 y0.0007
            n34 x0.0005 y0.0007
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w80 Ttunnel=building_passage Nn31,n32,n33,n34,n31
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("0"), &opl), @"buildings 102: 1 polygons, 1.0000");
}

#[test]
fn a_passage_through_a_multipolygon_building_splits_it() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            ---
            w10 Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
            ---
            r50 Ttype=multipolygon,building=yes Mw10@outer
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("4"), &opl), @"
    buildings 503: 2 polygons, 0.9641
    roofs 503: 1 polygons, 0.0359
    ");
}

#[test]
fn a_passage_wider_than_100_meters_or_not_finite_cuts_nothing_and_counts_as_failed() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage,width=150 Nn20,n21
            w71 Ttunnel=building_passage,width=1e999 Nn20,n21
            w72 Ttunnel=building_passage,width=NaN Nn20,n21
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("double(width)"), &opl), @"
    buildings 102: 1 polygons, 1.0000
    buildings failed 3 times: double(width)
    roofs failed 3 times: double(width)
    ");
}

/// Berlin, way 342996141: a service passage from one wall to the far corner cuts the building in two, and both parts
/// stay valid on the grid of zoom 15.
#[test]
fn a_passage_to_a_corner_cuts_a_building_into_valid_parts() {
    let opl = indoc! {"
        n1 x13.4173688 y52.4952724
        n2 x13.4174559 y52.4951156
        n3 x13.4174854 y52.4950632
        n4 x13.4175799 y52.495083
        n5 x13.4175629 y52.4950895
        n6 x13.4175084 y52.4951867
        n7 x13.4176077 y52.4952246
        n8 x13.4176271 y52.4952297
        n9 x13.4176512 y52.495236
        n10 x13.4176447 y52.4952482
        n11 x13.4176124 y52.4953057
        n12 x13.4175678 y52.4953494
        n13 x13.4175404 y52.4953388
        n14 x13.4175841 y52.4952978
        ---
        w10 Tbuilding=yes Nn1,n2,n3,n4,n5,n6,n7,n8,n9,n10,n11,n12,n13,n1
        w70 Ttunnel=building_passage Nn8,n14,n13
    "};
    insta::assert_snapshot!(cut_features(passage_table("4"), opl), @"
    buildings 102: 2 polygons, 0.8179
    roofs 102: 1 polygons, 0.1821
    ");
}

/// Berlin, way 16970136: a footway enters the building and loops around its courtyard, which stays an island of the
/// building. The footway does not end where it starts, so the set reads it as a line and cuts a ring.
#[test]
fn a_passage_looping_around_a_courtyard_cuts_a_ring() {
    let opl = indoc! {"
        n1 x13.3369653 y52.5073128
        n2 x13.3369225 y52.5073712
        n3 x13.3369245 y52.5074247
        n4 x13.3369416 y52.5074699
        n5 x13.3369751 y52.5075017
        n6 x13.3370403 y52.5075445
        n7 x13.3370966 y52.5075642
        n8 x13.3372029 y52.5075777
        n9 x13.337286 y52.5075719
        n10 x13.3373524 y52.5075496
        n11 x13.3374036 y52.5075182
        n12 x13.3374562 y52.5074904
        n13 x13.3374757 y52.5074699
        n14 x13.3375242 y52.5074834
        n15 x13.3375691 y52.5074298
        n16 x13.3376148 y52.5073754
        n17 x13.3375656 y52.5073611
        n18 x13.3375847 y52.5073353
        n19 x13.3376052 y52.5072986
        n20 x13.3376109 y52.5072487
        n21 x13.337594 y52.5071917
        n22 x13.3375402 y52.5071443
        n23 x13.3374715 y52.507108
        n24 x13.3374065 y52.5070955
        n25 x13.3373765 y52.5070915
        n26 x13.337346 y52.507091
        n27 x13.3372342 y52.5070983
        n28 x13.337131 y52.5071497
        n29 x13.33706 y52.5071995
        n30 x13.3369994 y52.5071832
        n31 x13.3369133 y52.507293
        n32 x13.3373948 y52.5073726
        n33 x13.3373342 y52.5074382
        n34 x13.3372815 y52.5074735
        n35 x13.3372202 y52.5074819
        n36 x13.337159 y52.5074799
        n37 x13.3371094 y52.5074619
        n38 x13.3370778 y52.5074253
        n39 x13.3370852 y52.5073945
        n40 x13.3372143 y52.5072221
        n41 x13.3372224 y52.5072114
        n42 x13.3372551 y52.5071864
        n43 x13.33733 y52.5071748
        n44 x13.3373902 y52.5071825
        n45 x13.337425 y52.5071954
        n46 x13.3374598 y52.5072243
        n47 x13.3374672 y52.5072577
        n48 x13.3374566 y52.5072949
        n49 x13.3374097 y52.5073539
        ---
        w10 Tbuilding=yes Nn1,n2,n3,n4,n5,n6,n7,n8,n9,n10,n11,n12,n13,n14,n15,n16,n17,n18,n19,n20,n21,n22,n23,n24,n25,n26,n27,n28,n29,n30,n31,n1
        w70 Ttunnel=building_passage Nn15,n32,n33,n34,n35,n36,n37,n38,n39,n40,n41,n42,n43,n44,n45,n46,n47,n48,n49,n32
        w71 Ttunnel=building_passage Nn49,n40
    "};
    insta::assert_snapshot!(cut_features(passage_table("2.5"), opl), @"
    buildings 102: 3 polygons, 0.8416
    roofs 102: 1 polygons, 0.1584
    ");
}

/// A closed passage around a courtyard: a ring when the set takes lines, the courtyard too when it takes polygons.
#[test]
fn a_closed_passage_is_a_ring_in_a_set_of_lines_and_an_area_in_a_set_of_polygons() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n31 x0.0003 y0.0003
            n32 x0.0007 y0.0003
            n33 x0.0007 y0.0007
            n34 x0.0003 y0.0007
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w80 Ttunnel=building_passage Nn31,n32,n33,n34,n31
        "}
    );
    let cut = |geometry| cut_features(passage_table_with("4", 0.0, geometry), &opl);
    insta::assert_snapshot!(cut(InsideGeometry::Line), @"
    buildings 102: 2 polygons, 0.9428
    roofs 102: 1 polygons, 0.0572
    ");
    insta::assert_snapshot!(cut(InsideGeometry::Polygon), @"
    buildings 102: 1 polygons, 0.8102
    roofs 102: 1 polygons, 0.1898
    ");
}

#[test]
fn an_open_passage_is_not_in_a_set_of_polygons() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table_with("4", 0.0, InsideGeometry::Polygon), &opl), @"buildings 102: 1 polygons, 1.0000");
}

/// An arcade: a passage along a wall, behind a strip of pillars narrower than `min_width`, which the roof then takes.
#[test]
fn a_min_width_gives_the_roof_the_strip_of_wall_beside_a_passage() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.00003
            n21 x0.0015 y0.00003
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
        "}
    );
    let cut = |min_width| cut_features(passage_table_with("4", min_width, InsideGeometry::Any), &opl);
    insta::assert_snapshot!(cut(0.0), @"
    buildings 102: 2 polygons, 0.9641
    roofs 102: 1 polygons, 0.0359
    ");
    insta::assert_snapshot!(cut(3.0), @"
    buildings 102: 1 polygons, 0.9520
    roofs 102: 1 polygons, 0.0480
    ");
}

#[test]
fn a_min_width_must_be_at_least_zero_and_at_most_100_meters() {
    let errors: Vec<String> = [-1.0, 101.0, f64::NAN]
        .into_iter()
        .map(|min_width| plan_error(passage_table_with("4", min_width, InsideGeometry::Any)))
        .collect();
    insta::assert_snapshot!(errors.join("\n"), @"
    layer `buildings`: `cut.min_width` must be at least 0 and at most 100 meters, got -1
    layer `buildings`: `cut.min_width` must be at least 0 and at most 100 meters, got 101
    layer `buildings`: `cut.min_width` must be at least 0 and at most 100 meters, got NaN
    ");
}

/// A passage 222 kilometers long and a millimeter wide, of which only the part near the building cuts. The 1 mm gap
/// closes on the z15 grid.
#[test]
fn a_long_thin_passage_cuts_only_near_the_building() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-1 y0.0005
            n21 x1 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("0.001"), &opl), @"
    buildings 102: 2 polygons, 1.0000, invalid at z15
    roofs 102: 1 polygons, 0.0000
    ");
}

/// A passage of width 0, which gives no area.
#[test]
fn a_building_whose_passages_give_no_area_is_kept_whole_and_has_no_roof() {
    let opl = format!(
        "{OUTLINE}{}",
        indoc! {"
            n20 x-0.0005 y0.0005
            n21 x0.0015 y0.0005
            ---
            w10 Tbuilding=yes Nn1,n2,n3,n4,n1
            w70 Ttunnel=building_passage Nn20,n21
        "}
    );
    insta::assert_snapshot!(cut_features(passage_table("0"), &opl), @"buildings 102: 1 polygons, 1.0000");
}

#[test]
fn a_building_without_passages_is_kept_whole_and_has_no_roof() {
    let opl = format!("{OUTLINE}---\nw10 Tbuilding=yes Nn1,n2,n3,n4,n1\n");
    insta::assert_snapshot!(cut_features(passage_table("4"), &opl), @"buildings 102: 1 polygons, 1.0000");
}

/// Why planning `def` fails.
fn plan_error(def: TableDef) -> String {
    Plan::new(vec![def]).unwrap_err().to_string()
}

#[test]
fn an_unknown_inside_set_is_refused() {
    let def = inside_table(
        &["building", "building:part"],
        parts(),
        outlines("size(inside.walls) > 0"),
    );
    insta::assert_snapshot!(plan_error(def), @"layer `buildings`: `size(inside.walls) > 0` reads unknown inside set `walls`");
}

#[test]
fn an_inside_set_reading_a_key_the_source_does_not_read_is_refused() {
    let sets = vec![inside_set("parts", "feature['roof:shape'] != null", &[])];
    let def = inside_table(&["building", "building:part"], sets, outlines("size(inside.parts)"));
    insta::assert_snapshot!(plan_error(def), @"inside set `parts`: `feature['roof:shape'] != null` references unknown property `roof:shape`");
}

#[test]
fn an_inside_set_calling_area_is_refused() {
    let sets = vec![inside_set(
        "parts",
        "feature['building:part'] != null && area('m2') > 1.0",
        &[],
    )];
    let def = inside_table(&["building", "building:part"], sets, outlines("size(inside.parts)"));
    insta::assert_snapshot!(plan_error(def), @"inside set `parts`: `feature['building:part'] != null && area('m2') > 1.0` calls `area`, which an inside set's `where` cannot read");
}

#[test]
fn an_inside_set_tag_must_be_a_source_tag_and_not_a_member_key() {
    let errors: Vec<String> = ["roof:shape", "id", "osm_id", "osm_type"]
        .into_iter()
        .map(|tag| {
            let sets = vec![inside_set("parts", "feature['building:part'] != null", &[tag])];
            plan_error(inside_table(
                &["building", "building:part"],
                sets,
                outlines("size(inside.parts)"),
            ))
        })
        .collect();
    insta::assert_snapshot!(errors.join("\n"), @"
    inside set `parts`: tag `roof:shape` must be one of the source's `tags`, and not `id`, `osm_id` or `osm_type`, which every object has
    inside set `parts`: tag `id` must be one of the source's `tags`, and not `id`, `osm_id` or `osm_type`, which every object has
    inside set `parts`: tag `osm_id` must be one of the source's `tags`, and not `id`, `osm_id` or `osm_type`, which every object has
    inside set `parts`: tag `osm_type` must be one of the source's `tags`, and not `id`, `osm_id` or `osm_type`, which every object has
    ");
}

#[test]
fn a_cut_by_an_unknown_set_or_on_a_layer_without_polygons_is_refused() {
    let cut = |inside: &str| {
        Some(CutDef {
            inside: inside.to_owned(),
            width: "4".to_owned(),
            keep: CutKeep::Uncovered,
            min_width: 0.0,
        })
    };
    let unknown = LayerDef {
        cut: cut("walls"),
        ..LayerDef::new("buildings", 0..=14, GRID)
    };
    let def = inside_table(&["building", "building:part"], parts(), vec![unknown]);
    insta::assert_snapshot!(plan_error(def), @"layer `buildings`: `cut` reads inside set `walls`, which the source does not define; only `osm` sources have `inside` sets");
    let lines = LayerDef {
        geometry: vec![GeometryType::Line.into()],
        cut: cut("parts"),
        ..LayerDef::new("buildings", 0..=14, GRID)
    };
    let def = inside_table(&["building", "building:part"], parts(), vec![lines]);
    insta::assert_snapshot!(plan_error(def), @"layer `buildings`: `cut` needs a `geometry` that draws polygons");
    let centroids = LayerDef {
        geometry: vec![GeometryDef {
            takes: Some(GeometryType::Polygon),
            point: Some(DerivedPoint::Centroid),
        }],
        cut: cut("parts"),
        ..LayerDef::new("buildings", 0..=14, GRID)
    };
    let def = inside_table(&["building", "building:part"], parts(), vec![centroids]);
    insta::assert_snapshot!(plan_error(def), @"layer `buildings`: `cut` needs a `geometry` that draws polygons");
}

#[test]
fn a_cut_width_reads_only_the_tags_of_its_set() {
    let layer = LayerDef {
        cut: Some(CutDef {
            inside: "parts".to_owned(),
            width: "double(building)".to_owned(),
            keep: CutKeep::Uncovered,
            min_width: 0.0,
        }),
        ..LayerDef::new("buildings", 0..=14, GRID)
    };
    let def = inside_table(&["building", "building:part"], parts(), vec![layer]);
    insta::assert_snapshot!(plan_error(def), @"layer `buildings`: `double(building)` references unknown property `building`");
}

#[test]
fn a_where_reading_inside_takes_every_row_it_could_take_and_keeps_the_other_layers_pushdown() {
    let layers = vec![
        polygon_layer("buildings", "building != null && size(inside.parts) == 0", "null"),
        polygon_layer(
            "parts",
            "!(inside.parts.exists(p, p.id > 5)) && feature['building:part'] != null",
            "null",
        ),
        polygon_layer("roads", "highway == 'primary'", "null"),
    ];
    let def = inside_table(&["building", "building:part", "highway"], parts(), layers);
    let plan = Plan::new(vec![def]).unwrap();
    let rows = plan.row_filter(0, 0..=14);
    insta::assert_snapshot!(rows.condition().unwrap(), @r#"(geometry is a Polygon AND building IS NOT NULL) OR (geometry is a Polygon AND "building:part" IS NOT NULL) OR (geometry is a Polygon AND highway = 'primary')"#);
}
