//! OpenStreetMap PBF files, which only `martin cp --mode bulk` renders (unstable).

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::file::tiling::{Expr, Layers};
use crate::config::file::{CollectUnrecognizedKeys, UnrecognizedKeys, UnrecognizedValues};

/// OpenStreetMap PBF files, by source id (unstable)
///
/// ```yaml
/// osm:
///   sources:
///     roads:
///       path: berlin-latest.osm.pbf
///       tags: [highway, name]
///       layers:
///         roads:
///           geometry: line
///           where: feature.highway != null
/// ```
#[serde_with::skip_serializing_none]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, CollectUnrecognizedKeys)]
pub struct OsmConfig {
    /// Sources by id, each one PBF file and the layers made from it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, OsmSourceConfig>,

    /// Keys Martin does not know, warned about at startup.
    #[serde(flatten, skip_serializing)]
    pub unrecognized: UnrecognizedValues,
}

impl OsmConfig {
    /// Whether no source is configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }
}

/// One PBF file: its tagged nodes are points, and its tagged ways are lines, and when closed also polygons, as
/// Planetiler reads them.
#[serde_with::skip_serializing_none]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, CollectUnrecognizedKeys)]
pub struct OsmSourceConfig {
    /// The `.osm.pbf` file.
    pub path: PathBuf,
    /// The tag keys layers read, each a string column; `osm_type` (`node`, `way` or `relation`) and the integer `osm_id`
    /// are always columns too.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Raises the lowest zoom of `--min-zoom`.
    pub minzoom: Option<u8>,
    /// Lowers the highest zoom of `--max-zoom`.
    pub maxzoom: Option<u8>,
    /// The layers' tile extent, 4096 when unset.
    pub extent: Option<NonZeroU32>,
    /// The layers' buffer in tile units, 64 when unset.
    pub buffer: Option<u32>,
    /// Whether tiles get only their part of a line or polygon, `true` when unset.
    pub clip_geom: Option<bool>,
    /// Named sets of relations: a node or way that is a member of some of them sees them in layer expressions as
    /// `relations.<name>`, and is read even without tags of its own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relations: BTreeMap<String, OsmRelationSet>,
    /// Named sets of objects: in layer expressions, a polygon sees the objects of a set that lie inside it as
    /// `inside.<name>`, and a layer's `cut` can cut them out of it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inside: BTreeMap<String, OsmInsideSet>,
    /// Output layers, keyed by name.
    pub layers: Box<Layers>,

    /// Keys Martin does not know, warned about at startup.
    #[serde(flatten, skip_serializing)]
    pub unrecognized: UnrecognizedValues,
}

/// A set of relations, which each member node and way sees as a list of maps with the set's `tags`, the relation's
/// `id` and the member's `role`, ordered by relation id.
#[serde_with::skip_serializing_none]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, CollectUnrecognizedKeys)]
pub struct OsmRelationSet {
    /// A CEL expression over the relation's tags, `true` for the relations in the set.
    #[serde(rename = "where")]
    pub r#where: Expr,
    /// The relation tags its members see, `null` where the relation does not have one.
    #[serde(default)]
    pub tags: Vec<String>,

    /// Keys Martin does not know, warned about at startup.
    #[serde(flatten, skip_serializing)]
    pub unrecognized: UnrecognizedValues,
}

/// A set of nodes, ways and `multipolygon` relations. A polygon sees the objects of the set inside it as a list of
/// maps, one per object, with the set's `tags`, the object's `id` and its `osm_type`, ordered by type, then id.
#[serde_with::skip_serializing_none]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, CollectUnrecognizedKeys)]
pub struct OsmInsideSet {
    /// A CEL expression over the object, as a layer's `where` reads it, `true` for the objects in the set.
    #[serde(rename = "where")]
    pub r#where: Expr,
    /// The object tags the polygons see, `null` where the object does not have one; each one of the source's `tags`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// What its ways and relations are. Unset, closed ways without `area=no` and `multipolygon` relations are
    /// polygons, and other ways lines.
    pub geometry: Option<OsmInsideGeometry>,

    /// Keys Martin does not know, warned about at startup.
    #[serde(flatten, skip_serializing)]
    pub unrecognized: UnrecognizedValues,
}

/// What the ways and relations of an inside set are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsmInsideGeometry {
    /// Every way as a line, a closed one as a ring, and no relations.
    Line,
    /// Only closed ways without `area=no`, and `multipolygon` relations.
    Polygon,
}

impl CollectUnrecognizedKeys for OsmInsideGeometry {
    fn collect_unrecognized(&self, _path: &str, _out: &mut UnrecognizedKeys) {}
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

    #[test]
    fn a_source_names_sets_of_objects_inside_its_polygons() {
        let config: OsmConfig = serde_saphyr::from_str(indoc! {r#"
            sources:
              shortbread:
                path: munich.osm.pbf
                tags: [building, "building:part", tunnel, highway]
                inside:
                  parts:
                    where: "feature['building:part'] != null"
                  passages:
                    where: "tunnel == 'building_passage'"
                    tags: [highway]
                    geometry: line
                    height: 3
                layers:
                  buildings:
                    where: "building != null"
        "#})
        .expect("parses");
        let source = &config.sources["shortbread"];
        let names: Vec<&str> = source.inside.keys().map(String::as_str).collect();
        assert_eq!(names, ["parts", "passages"]);
        assert_eq!(source.inside["passages"].tags, ["highway"]);
        assert_eq!(source.inside["parts"].tags, [] as [String; 0]);
        assert_eq!(source.inside["passages"].geometry, Some(OsmInsideGeometry::Line));
        assert_eq!(source.inside["parts"].geometry, None);
        let mut unrecognized = UnrecognizedKeys::default();
        config.collect_unrecognized("osm.", &mut unrecognized);
        insta::assert_debug_snapshot!(unrecognized, @r#"
        {
            "osm.sources.shortbread.inside.passages.height",
        }
        "#);
    }

    #[test]
    fn an_inside_set_needs_a_where() {
        let error = serde_saphyr::from_str::<OsmConfig>(indoc! {"
            sources:
              shortbread:
                path: munich.osm.pbf
                inside:
                  parts: { tags: [] }
                layers:
                  buildings: {}
        "})
        .expect_err("must not parse")
        .to_string();
        insta::assert_snapshot!(error.lines().next().unwrap_or_default(), @"error: line 5 column 16: missing field `where`");
    }
}
