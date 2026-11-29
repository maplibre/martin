#![expect(clippy::unwrap_used, clippy::panic, reason = "tests fail by panicking")]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a protobuf encoder reinterprets integers on purpose"
)]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use geo_types::MultiPolygon;
use indoc::indoc;
use martin_tilegen::LayerGrid;
use martin_tilegen::osm::{NodeStore, Objects, OsmSource, OsmTable, columns};
use martin_tilegen::plan::{
    AttributesDef, ColumnDef, ComputedAttr, GeometryType, LayerDef, RelationSetDef, TableDef, ValueDef,
};
use martin_tilegen::source::{FeatureSource as _, Geometry};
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
