//! The objects of a table's inside sets, found in up to three passes over the whole file before any feature is read,
//! and which of them lie inside a polygon.
//!
//! A node is inside a polygon when its location is in the polygon's interior. A way or `multipolygon` relation read as
//! a polygon is inside when its point on surface is. A way read as a line is inside when some part of it runs through
//! the polygon's interior, not only along its boundary. All of it is decided in WGS84 degrees, so no zoom changes it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use cel::Value;
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::{BoundingRect as _, Contains as _, InteriorPoint as _, MapCoords as _, Relate as _};
use geo_index::rtree::sort::HilbertSort;
use geo_index::rtree::{RTree, RTreeBuilder, RTreeIndex as _};
use geo_types::{Coord, Geometry, LineString, Polygon, Rect};
use osmflow::{Block, BlockStrings, GeometryError, Locator, MemberType, PbfError, PbfReader, Select, TagKey};

use super::condition::may_be_in_block;
use super::{Kind, OSM_ID, OSM_TYPE, Store, StoreReader, is_tag, member_ways};
use crate::expr::{ExprKeys, InsideReads, PropSlots};
use crate::phase1::project::from_lonlat;
use crate::plan::{ColumnDef, Condition, GeometryType, InsideGeometry, PlannedInsideSet, ValueKind};
use crate::props::{KeyId, Prop, SourceStr};
use crate::source::InsideMember;

/// The members of a table's inside sets, each set with an R-tree of their bounding boxes.
#[derive(Default)]
pub(super) struct InsideIndex {
    /// By position of the set among the table's inside sets; a set no layer reads has no members.
    sets: Vec<SetIndex>,
}

/// The members of one inside set.
#[derive(Default)]
struct SetIndex {
    /// By type, then id.
    members: Vec<Member>,
    /// The bounding boxes of `members`, by position; `None` without members.
    tree: Option<RTree<f64>>,
}

/// An object's value of each of a set's tags, by position.
type Tags = Box<[Option<Box<str>>]>;

/// An object of an inside set.
struct Member {
    kind: Kind,
    id: i64,
    /// Its value of each of the set's tags, by position.
    tags: Tags,
    /// What must lie in a polygon's interior for the member to be inside it, in WGS84 degrees.
    test: Test,
    /// Its point, line or polygon in Web Mercator unit coordinates, when some layer cuts by the set.
    shape: Option<Arc<Geometry<f64>>>,
}

/// What must lie in a polygon's interior for a member to be inside it.
#[derive(Clone)]
enum Test {
    /// This point: a node's location, or the point on surface of a polygon.
    Point(Coord<f64>),
    /// Some part of this line.
    Line(LineString<f64>),
}

impl Test {
    /// Whether the member lies inside the polygon made of `polygons`.
    fn inside(&self, polygons: &[Polygon<f64>]) -> bool {
        match self {
            Self::Point(point) => polygons.iter().any(|polygon| polygon.contains(point)),
            Self::Line(line) => polygons
                .iter()
                .any(|polygon| polygon.relate(line).get(CoordPos::Inside, CoordPos::Inside) != Dimensions::Empty),
        }
    }
}

impl InsideIndex {
    /// How many members the sets have.
    pub(super) fn members(&self) -> usize {
        self.sets.iter().map(|set| set.members.len()).sum()
    }

    /// The members inside the polygon made of `polygons`, in WGS84 degrees, of the object of type `kind` with OSM id
    /// `id`, which is never inside itself; by set, then type, then id, with their text copied by `copy`.
    pub(super) fn within(
        &self,
        kind: Kind,
        id: i64,
        polygons: &[Polygon<f64>],
        copy: &mut impl FnMut(&str) -> SourceStr,
    ) -> Vec<InsideMember> {
        let Some(rect) = polygons.iter().filter_map(Polygon::bounding_rect).reduce(|a, b| {
            let min = Coord {
                x: a.min().x.min(b.min().x),
                y: a.min().y.min(b.min().y),
            };
            let max = Coord {
                x: a.max().x.max(b.max().x),
                y: a.max().y.max(b.max().y),
            };
            Rect::new(min, max)
        }) else {
            return Vec::new();
        };
        let mut inside = Vec::new();
        for (set, index) in (0u16..).zip(&self.sets) {
            let Some(tree) = &index.tree else {
                continue;
            };
            let mut hits = tree.search(rect.min().x, rect.min().y, rect.max().x, rect.max().y);
            hits.sort_unstable();
            for hit in hits {
                let member = &index.members[hit as usize];
                if (member.kind, member.id) == (kind, id) || !member.test.inside(polygons) {
                    continue;
                }
                inside.push(InsideMember {
                    set,
                    osm_type: member.kind.name(),
                    id: member.id,
                    tags: member.tags.iter().map(|tag| tag.as_deref().map(&mut *copy)).collect(),
                    shape: member.shape.clone(),
                });
            }
        }
        inside
    }
}

/// The passes over a whole file that find the objects of the inside sets some layer reads or cuts by: nodes and ways,
/// `multipolygon` relations, then the ways of those relations.
pub(super) struct InsidePass<'p> {
    /// How many inside sets the table has.
    count: usize,
    /// The sets some layer reads.
    sets: Vec<SetTest<'p>>,
}

/// An inside set, and how its `where` is checked on an object.
struct SetTest<'p> {
    /// The set's position among the table's inside sets.
    position: usize,
    set: &'p PlannedInsideSet,
    /// The key of each of the set's [`columns`](PlannedInsideSet::columns), by position.
    keys: ExprKeys,
    /// The objects whose block strings can hold a match, unless the `where` cannot tell.
    condition: Option<Condition>,
}

/// One member, of the set at this position, as the pass finds it.
type Found = (usize, Member);

impl<'p> InsidePass<'p> {
    /// The pass finding the members of the inside sets of `sets` that some layer reads.
    pub(super) fn new(sets: &'p [PlannedInsideSet]) -> Self {
        let tests = sets
            .iter()
            .enumerate()
            .filter(|(_, set)| set.read)
            .map(|(position, set)| {
                let defs: Vec<ColumnDef> = set
                    .columns
                    .iter()
                    .map(|name| {
                        let kind = if name == OSM_ID {
                            ValueKind::Int
                        } else {
                            ValueKind::String
                        };
                        ColumnDef::Value(name.clone(), Some(kind))
                    })
                    .collect();
                SetTest {
                    position,
                    set,
                    keys: ExprKeys::columns(&set.columns),
                    condition: set.filter.condition(&defs, &[], InsideReads::Column).ok(),
                }
            })
            .collect();
        Self {
            count: sets.len(),
            sets: tests,
        }
    }

    /// Whether no layer reads an inside set, so the pass has nothing to find.
    pub(super) fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    /// Finds the members of the sets among the nodes, ways and `multipolygon` relations of `file`, with the node
    /// locations of `store`; returns them and how many objects were skipped for ways or nodes missing from the file,
    /// or for making no area.
    pub(super) fn run(&self, file: &PbfReader, store: &Store) -> Result<(InsideIndex, u64), PbfError> {
        let mut found = Vec::new();
        let missing = self.read_nodes_and_ways(file, store, &mut found)?;
        let relations = self.read_relations(file)?;
        let failed = self.assemble(file, store, relations, &mut found)?;
        let mut sets: Vec<SetIndex> = std::iter::repeat_with(SetIndex::default).take(self.count).collect();
        for (set, member) in found {
            sets[set].members.push(member);
        }
        for set in &mut sets {
            set.members.sort_unstable_by_key(|member| (member.kind, member.id));
            set.tree = tree(&set.members);
        }
        Ok((InsideIndex { sets }, missing + failed))
    }

    /// Whether a block with given strings may hold an object whose geometry is one of `types` that some set holds.
    fn block_test(&self, types: &'static [GeometryType]) -> impl Fn(&BlockStrings<'_>) -> bool + Send + Sync + 'static {
        let conditions: Option<Vec<Condition>> = self.sets.iter().map(|test| test.condition.clone()).collect();
        move |strings| {
            conditions.as_ref().is_none_or(|conditions| {
                conditions
                    .iter()
                    .any(|condition| may_be_in_block(condition, types, &is_tag, strings))
            })
        }
    }

    /// Adds to `found` the tagged nodes and ways of `file` that some set holds; returns how many ways were skipped for
    /// nodes missing from the file.
    fn read_nodes_and_ways(&self, file: &PbfReader, store: &Store, found: &mut Vec<Found>) -> Result<u64, PbfError> {
        let file = file
            .clone()
            .nodes_where(self.block_test(&[GeometryType::Point]))
            .ways_where(self.block_test(&[GeometryType::Line, GeometryType::Polygon]));
        let out = Mutex::new((Vec::new(), 0u64));
        let idle = Mutex::new(Vec::new());
        let select = Select::all().without_relations().without_metadata();
        file.par_unordered(select, |block| {
            let mut lookup = idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop()
                .unwrap_or_else(|| store.locator());
            let mut block_found = Vec::new();
            self.nodes_of(&block, &mut block_found);
            let missing = self.ways_of(&block, &mut lookup, &mut block_found);
            idle.lock().unwrap_or_else(PoisonError::into_inner).push(lookup);
            let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
            out.0.extend(block_found);
            out.1 += missing;
            Ok(())
        })?;
        let (block_found, missing) = out.into_inner().unwrap_or_else(PoisonError::into_inner);
        found.extend(block_found);
        Ok(missing)
    }

    /// Adds to `found` the tagged nodes of `block` that some set holds.
    fn nodes_of(&self, block: &Block, found: &mut Vec<Found>) {
        let keys = self.block_keys(block);
        let mut slots = PropSlots::default();
        for node in block.nodes() {
            if node.tags().len() == 0 {
                continue;
            }
            let coord = Coord {
                x: f64::from(node.decimicro_lon()) / 1e7,
                y: f64::from(node.decimicro_lat()) / 1e7,
            };
            for (test, keys) in self.sets.iter().zip(&keys) {
                let tag = |key: TagKey<'_>| node.tag(key);
                if test.holds(Kind::Node, node.id(), &keys.columns, &tag, &mut slots) {
                    found.push((
                        test.position,
                        Member {
                            kind: Kind::Node,
                            id: node.id(),
                            tags: keys.tags(&tag),
                            test: Test::Point(coord),
                            shape: test
                                .set
                                .cut
                                .then(|| Arc::new(Geometry::Point(from_lonlat(coord).into()))),
                        },
                    ));
                }
            }
        }
    }

    /// Adds to `found` the tagged ways of `block` that some set holds, as the set's
    /// [`geometry`](crate::plan::InsideSetDef::geometry) reads them; returns how many were skipped for nodes missing
    /// from the file.
    fn ways_of(&self, block: &Block, lookup: &mut Locator<StoreReader<'_>>, found: &mut Vec<Found>) -> u64 {
        let keys = self.block_keys(block);
        let area_key = block.tag_key("area");
        let mut slots = PropSlots::default();
        let mut missing = 0;
        for way in block.ways() {
            if way.tags().len() == 0 {
                continue;
            }
            let tag = |key: TagKey<'_>| way.tag(key);
            let sets: Vec<usize> = (0..self.sets.len())
                .filter(|&i| self.sets[i].holds(Kind::Way, way.id(), &keys[i].columns, &tag, &mut slots))
                .collect();
            if sets.is_empty() {
                continue;
            }
            let line = match lookup.line_string(&way) {
                Ok(line) => line,
                Err(GeometryError::MissingNode(_)) => {
                    missing += 1;
                    continue;
                }
                Err(GeometryError::TooFewNodes | GeometryError::NotClosed | GeometryError::NoRing) => continue,
            };
            let mut refs = way.refs();
            let first = refs.next();
            let closed = refs.len() >= 3 && refs.last() == first && line.is_closed();
            let can_be_polygon = closed && area_key.and_then(|key| way.tag(key)) != Some("no");
            let mut as_line = None;
            let mut as_polygon = None;
            let mut line_shape = None;
            let mut polygon_shape = None;
            for set in sets {
                let test_set = &self.sets[set];
                let polygon = match test_set.set.def.geometry {
                    InsideGeometry::Any => can_be_polygon,
                    InsideGeometry::Line => false,
                    InsideGeometry::Polygon if can_be_polygon => true,
                    InsideGeometry::Polygon => continue,
                };
                let test = if polygon {
                    as_polygon.get_or_insert_with(|| polygon_test(&line))
                } else {
                    as_line.get_or_insert_with(|| Some(Test::Line(line.clone())))
                };
                let Some(test) = test else {
                    continue;
                };
                let shape = test_set.set.cut.then(|| {
                    let shape = if polygon { &mut polygon_shape } else { &mut line_shape };
                    Arc::clone(shape.get_or_insert_with(|| way_shape(&line, polygon)))
                });
                found.push((
                    test_set.position,
                    Member {
                        kind: Kind::Way,
                        id: way.id(),
                        tags: keys[set].tags(&tag),
                        test: test.clone(),
                        shape,
                    },
                ));
            }
        }
        missing
    }

    /// The `multipolygon` relations of `file` that some set holds, with the sets and their tags.
    fn read_relations(&self, file: &PbfReader) -> Result<Vec<SetRelation>, PbfError> {
        let block_test = self.block_test(&[GeometryType::Polygon]);
        let file = file
            .clone()
            .relations_where(move |strings| strings.has("multipolygon") && block_test(strings));
        let out = Mutex::new(Vec::new());
        let select = Select::all().without_nodes().without_ways().without_metadata();
        file.par_unordered(select, |block| {
            let keys = self.block_keys(&block);
            let mut slots = PropSlots::default();
            let mut block_found = Vec::new();
            for relation in block.relations() {
                if !relation
                    .tags()
                    .any(|(key, value)| key == "type" && value == "multipolygon")
                {
                    continue;
                }
                let tag = |key: TagKey<'_>| relation.tag(key);
                let sets: Vec<(usize, Tags)> = (0..self.sets.len())
                    .filter(|&i| self.sets[i].set.def.geometry != InsideGeometry::Line)
                    .filter(|&i| self.sets[i].holds(Kind::Relation, relation.id(), &keys[i].columns, &tag, &mut slots))
                    .map(|i| (i, keys[i].tags(&tag)))
                    .collect();
                if sets.is_empty() {
                    continue;
                }
                block_found.push(SetRelation {
                    id: relation.id(),
                    sets,
                    ways: relation
                        .members()
                        .filter(|member| member.kind == MemberType::Way)
                        .map(|member| member.id)
                        .collect(),
                });
            }
            out.lock().unwrap_or_else(PoisonError::into_inner).extend(block_found);
            Ok(())
        })?;
        Ok(out.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    /// Adds to `found` each of `relations` as a polygon, from the member ways of `file` and the node locations of
    /// `store`; returns how many were left out for member ways or nodes missing from the file, or making no area.
    fn assemble(
        &self,
        file: &PbfReader,
        store: &Store,
        relations: Vec<SetRelation>,
        found: &mut Vec<Found>,
    ) -> Result<u64, PbfError> {
        if relations.is_empty() {
            return Ok(0);
        }
        let wanted: HashSet<i64> = relations.iter().flat_map(|r| r.ways.iter().copied()).collect();
        let ways: HashMap<i64, Vec<i64>> = member_ways(file, &wanted)?;
        let mut lookup = store.locator();
        let mut failed = 0;
        for relation in relations {
            let area = relation
                .ways
                .iter()
                .map(|id| ways.get(id).map(Vec::as_slice))
                .collect::<Option<Vec<_>>>()
                .and_then(|refs| lookup.multi_polygon(refs).ok());
            let Some((area, point)) = area.and_then(|area| area.interior_point().map(|point| (area, point))) else {
                failed += 1;
                continue;
            };
            let cut = relation.sets.iter().any(|&(set, _)| self.sets[set].set.cut);
            let shape = cut.then(|| Arc::new(Geometry::MultiPolygon(area.map_coords(from_lonlat))));
            for (set, tags) in relation.sets {
                let test_set = &self.sets[set];
                found.push((
                    test_set.position,
                    Member {
                        kind: Kind::Relation,
                        id: relation.id,
                        tags,
                        test: Test::Point(point.0),
                        shape: shape.as_ref().filter(|_| test_set.set.cut).map(Arc::clone),
                    },
                ));
            }
        }
        Ok(failed)
    }

    /// The keys of each set's columns and tags in `block`, by position of the set among [`Self::sets`].
    fn block_keys<'b>(&self, block: &'b Block) -> Vec<BlockKeys<'b>> {
        self.sets
            .iter()
            .map(|test| BlockKeys {
                columns: test.set.columns.iter().map(|c| block.tag_key(c)).collect(),
                tags: test.set.def.tags.iter().map(|t| block.tag_key(t)).collect(),
            })
            .collect()
    }
}

/// What must lie in a polygon for the closed way, read as a polygon, to be inside it: its point on surface, `None`
/// without one.
fn polygon_test(line: &LineString<f64>) -> Option<Test> {
    let point = Polygon::new(line.clone(), Vec::new()).interior_point()?;
    Some(Test::Point(point.0))
}

/// The way in Web Mercator unit coordinates, as a polygon or as a line, a closed one as a ring.
fn way_shape(line: &LineString<f64>, polygon: bool) -> Arc<Geometry<f64>> {
    let line = line.map_coords(from_lonlat);
    Arc::new(if polygon {
        Geometry::Polygon(Polygon::new(line, Vec::new()))
    } else {
        Geometry::LineString(line)
    })
}

/// A `multipolygon` relation that some sets hold.
struct SetRelation {
    id: i64,
    /// The position of each set among [`InsidePass::sets`], with the relation's value of each of the set's tags.
    sets: Vec<(usize, Tags)>,
    /// Its member ways, by id.
    ways: Vec<i64>,
}

/// The keys of one set's columns and tags in one block.
struct BlockKeys<'b> {
    /// Of the columns its `where` reads, by position.
    columns: Vec<Option<TagKey<'b>>>,
    /// Of its tags, by position.
    tags: Vec<Option<TagKey<'b>>>,
}

impl<'b> BlockKeys<'b> {
    /// The object's value of each of the set's tags, through `tag`, by position.
    fn tags<'t>(&self, tag: &impl Fn(TagKey<'b>) -> Option<&'t str>) -> Tags {
        self.tags
            .iter()
            .map(|key| key.and_then(tag).filter(|v| !v.is_empty()).map(Box::from))
            .collect()
    }
}

impl SetTest<'_> {
    /// Whether the set holds the object of type `kind` with OSM id `id`, whose tags `tag` gives by the block's `keys`
    /// of the set's columns.
    fn holds<'b, 't>(
        &self,
        kind: Kind,
        id: i64,
        keys: &[Option<TagKey<'b>>],
        tag: &impl Fn(TagKey<'b>) -> Option<&'t str>,
        slots: &mut PropSlots,
    ) -> bool {
        let props: Vec<(KeyId, Prop<&str>)> = (0u32..)
            .zip(self.set.columns.iter().zip(keys))
            .filter_map(|(pos, (column, key))| {
                let value = match column.as_str() {
                    OSM_TYPE => Prop::Str(kind.name()),
                    OSM_ID => Prop::I64(id),
                    _ => Prop::Str((*key).and_then(tag).filter(|v| !v.is_empty())?),
                };
                Some((KeyId::new(pos), value))
            })
            .collect();
        self.set.filter.eval(&slots.bind(&self.keys, &props)) == Ok(Value::Bool(true))
    }
}

/// An R-tree of the bounding boxes of `members`, `None` if there are none.
fn tree(members: &[Member]) -> Option<RTree<f64>> {
    if members.is_empty() {
        return None;
    }
    let count = u32::try_from(members.len()).expect("fewer than 2^32 members of a set");
    let mut builder = RTreeBuilder::<f64>::new(count);
    for member in members {
        let rect = match &member.test {
            Test::Point(point) => Rect::new(*point, *point),
            // A line of the pass has two points or more, so it has a bounding box.
            Test::Line(line) => line
                .bounding_rect()
                .unwrap_or_else(|| Rect::new(Coord::zero(), Coord::zero())),
        };
        builder.add(rect.min().x, rect.min().y, rect.max().x, rect.max().y);
    }
    Some(builder.finish::<HilbertSort>())
}
