use std::sync::Arc;

use dashmap::DashMap;
use martin_core::SourceId;
use martin_core::tiles::catalog::{CatalogSourceEntry, TileCatalog};
use martin_core::tiles::{AnySource, BoxedSource};
use martin_tile_utils::TileInfo;
use smallvec::SmallVec;
use tracing::{debug, info};

use crate::config::file::ResolvedProcess;
use crate::srv::TileError;

/// Maximum number of comma-separated source ids accepted in a single
/// composite tile request (`/{source_ids}/{z}/{x}/{y}`), or OGC dataset map.
/// It also caps the distinct sources a tile request combines once aliases are expanded.
pub(crate) const MAX_SOURCE_IDS_PER_REQUEST: usize = 128;

/// A registered source with its interned id and its process config.
#[derive(Clone)]
pub struct SourceEntry {
    /// The interned name the source is registered under.
    pub id: SourceId,
    /// The source itself.
    pub source: BoxedSource,
    /// The process config, shared so a request never copies it.
    pub process: Arc<ResolvedProcess>,
}

impl SourceEntry {
    /// Registers `source` under `id`; this interns `id`, so call it only with server-side names.
    #[must_use]
    pub fn new(id: &str, source: BoxedSource, process: ResolvedProcess) -> Self {
        Self {
            id: SourceId::intern(id),
            source,
            process: Arc::new(process),
        }
    }
}

/// The sources of one request, inline for the common single-source case.
pub type SourceList = SmallVec<[SourceEntry; 1]>;

/// Result of resolving multiple sources for a composite tile request.
pub struct ResolvedSources {
    pub sources: SourceList,
    pub use_url_query: bool,
    pub info: TileInfo,
}

/// Errors from registering a tile source alias.
#[derive(Debug, thiserror::Error)]
pub enum TileAliasError {
    /// The alias name cannot be requested.
    #[error("Tile source alias {0:?} is invalid: alias names must be non-empty and must not contain commas")]
    InvalidAliasName(String),

    /// The alias lists no sources.
    #[error("Tile source alias {0:?} does not reference any tile sources")]
    EmptyAlias(String),

    /// The alias references more sources than a single request may use.
    #[error("Tile source alias {alias:?} references {requested} tile sources, but at most {max} are allowed")]
    TooManySourcesInAlias {
        /// Alias name.
        alias: String,
        /// Referenced source count.
        requested: usize,
        /// Allowed maximum.
        max: usize,
    },

    /// The alias references another alias instead of a tile source.
    #[error(
        "Tile source alias {alias:?} references {source_id:?}, which is itself an alias; aliases may only reference tile sources"
    )]
    AliasWithinAlias {
        /// Alias name.
        alias: String,
        /// The referenced alias.
        source_id: String,
    },

    /// The alias references a tile source that is not registered.
    #[error("Tile source alias {alias:?} references unknown tile source {source_id:?}")]
    AliasSourceNotFound {
        /// Alias name.
        alias: String,
        /// The referenced tile source.
        source_id: String,
    },
}

/// Thread-safe registry of tile sources indexed by ID.
///
/// Uses a [`DashMap`] for concurrent access without explicit locking.
/// Each source is paired with its resolved [`ResolvedProcess`].
#[derive(Default, Clone)]
pub struct TileSources {
    sources: Arc<DashMap<String, SourceEntry>>,
    /// Map of alias name to the tile source ids it combines.
    aliases: Arc<DashMap<String, Vec<String>>>,
}

impl TileSources {
    /// Creates a new registry from flattened source collections.
    ///
    /// All sources receive the default [`ResolvedProcess`].
    #[must_use]
    pub fn new(sources: Vec<Vec<BoxedSource>>) -> Self {
        Self::new_with_process(
            sources
                .into_iter()
                .map(|group| group.into_iter().map(|src| (src, ResolvedProcess::default())).collect())
                .collect(),
        )
    }

    /// Creates a new registry from sources paired with their resolved process configs.
    #[must_use]
    pub fn new_with_process(sources: Vec<Vec<(BoxedSource, ResolvedProcess)>>) -> Self {
        Self {
            sources: Arc::new(
                sources
                    .into_iter()
                    .flatten()
                    .map(|(src, pc)| {
                        let id = src.get_id().to_owned();
                        let entry = SourceEntry::new(&id, src, pc);
                        (id, entry)
                    })
                    .collect(),
            ),
            aliases: Arc::default(),
        }
    }

    /// Creates a registry backed by existing shared maps.
    #[must_use]
    pub(crate) fn from_maps(
        sources: Arc<DashMap<String, SourceEntry>>,
        aliases: Arc<DashMap<String, Vec<String>>>,
    ) -> Self {
        Self { sources, aliases }
    }

    /// Returns a catalog of all sources and aliases with their metadata.
    ///
    /// An alias is listed under its own name with the format its member sources serve.
    #[must_use]
    pub fn get_catalog(&self) -> TileCatalog {
        let mut catalog: TileCatalog = self
            .sources
            .iter()
            .map(|v| {
                let SourceEntry {
                    source: src,
                    process: pc,
                    ..
                } = v.value();
                let mut entry = src.get_catalog_entry();
                let info = pc.advertised_tile_info(src.get_tile_info());
                info.format.content_type().clone_into(&mut entry.content_type);
                entry.content_encoding = info.encoding.compression().map(str::to_owned);
                (v.key().clone(), entry)
            })
            .collect();
        for alias in self.aliases.iter() {
            let Some(member) = alias.value().iter().find_map(|id| self.sources.get(id)) else {
                continue;
            };
            let SourceEntry {
                source: src,
                process: pc,
                ..
            } = member.value();
            let info = pc.advertised_tile_info(src.get_tile_info());
            let mut entry = CatalogSourceEntry::default();
            info.format.content_type().clone_into(&mut entry.content_type);
            entry.content_encoding = info.encoding.compression().map(str::to_owned);
            catalog.insert(alias.key().clone(), entry);
        }
        catalog
    }

    /// Returns all source IDs.
    #[must_use]
    pub fn source_names(&self) -> Vec<String> {
        self.sources.iter().map(|v| v.key().clone()).collect()
    }

    /// Whether `id` names a tile source or an alias.
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.sources.contains_key(id) || self.aliases.contains_key(id)
    }

    /// Registers a named combination of tile sources that serves like a single source.
    ///
    /// No member may name another alias.
    /// Members may still be loading, so call [`Self::check_alias`] once the sources have loaded.
    /// An alias may share the name of a source it references.
    /// Requests for such a name serve the alias.
    pub fn add_alias(&self, name: String, sources: Vec<String>) -> Result<(), TileAliasError> {
        if name.is_empty() || name.contains(',') {
            return Err(TileAliasError::InvalidAliasName(name));
        }
        if sources.is_empty() {
            return Err(TileAliasError::EmptyAlias(name));
        }
        if sources.len() > MAX_SOURCE_IDS_PER_REQUEST {
            return Err(TileAliasError::TooManySourcesInAlias {
                alias: name,
                requested: sources.len(),
                max: MAX_SOURCE_IDS_PER_REQUEST,
            });
        }
        if let Some(nested) = sources.iter().find(|source| self.aliases.contains_key(*source)) {
            return Err(TileAliasError::AliasWithinAlias {
                source_id: nested.clone(),
                alias: name,
            });
        }
        self.aliases.insert(name, sources);
        Ok(())
    }

    /// Checks that every member of an alias names a registered tile source.
    pub fn check_alias(&self, name: &str, sources: &[String]) -> Result<(), TileAliasError> {
        let mut members = Vec::with_capacity(sources.len());
        for source in sources {
            let Some(entry) = self.sources.get(source) else {
                return Err(TileAliasError::AliasSourceNotFound {
                    alias: name.to_owned(),
                    source_id: source.clone(),
                });
            };
            members.push(entry.id);
        }
        // Interned so a request for the alias, or for the same list spelled out, shares one cache entry.
        let _set = SourceId::intern_set(&members);
        if self.sources.contains_key(name) {
            info!(
                source.alias = name,
                "Tile source alias shadows a tile source of the same name; requests for it will serve the alias"
            );
        }
        info!(
            source.alias = name,
            source.ids = %sources.join(", "),
            "Configured tile source alias"
        );
        Ok(())
    }

    /// Splits a request id list and replaces every alias with its member sources, in order.
    #[must_use]
    pub fn expand_ids(&self, source_ids: &str) -> Vec<String> {
        let mut expanded = Vec::new();
        for id in source_ids.split(',') {
            if let Some(alias) = self.aliases.get(id) {
                expanded.extend(alias.value().iter().cloned());
            } else {
                expanded.push(id.to_owned());
            }
        }
        expanded
    }

    /// Gets a source and its process config by ID, returning 404 error if not found.
    pub fn get_source(&self, id: &str) -> Result<SourceEntry, TileError> {
        Ok(self
            .sources
            .get(id)
            .ok_or_else(|| TileError::UnknownSource(id.to_owned()))?
            .value()
            .clone())
    }

    /// Gets multiple sources for composite tiles, ensuring format compatibility.
    ///
    /// Parses comma-separated source IDs, replaces aliases with their member sources,
    /// keeps each source once at its first position,
    /// and validates all sources have matching format/encoding.
    /// Optionally filters by zoom level support.
    ///
    #[hotpath::measure]
    pub fn get_sources(&self, source_ids: &str, zoom: Option<u8>) -> Result<ResolvedSources, TileError> {
        let id_count = source_ids.split(',').count();
        if id_count > MAX_SOURCE_IDS_PER_REQUEST {
            return Err(TileError::TooManySources {
                requested: id_count,
                max: MAX_SOURCE_IDS_PER_REQUEST,
            });
        }

        let mut sources = SourceList::new();
        let mut info: Option<TileInfo> = None;
        let mut grid: Option<BoxedSource> = None;
        let mut use_url_query = false;

        for id in source_ids.split(',') {
            if let Some(alias) = self.aliases.get(id) {
                for member in alias.value() {
                    self.collect_source(member, zoom, &mut sources, &mut info, &mut grid, &mut use_url_query)?;
                }
            } else {
                self.collect_source(id, zoom, &mut sources, &mut info, &mut grid, &mut use_url_query)?;
            }
        }

        Ok(ResolvedSources {
            sources,
            use_url_query,
            info: info.expect("at least one source must be present"),
        })
    }

    /// Adds one source to a composite resolution, checking its format and tile grid against the others.
    ///
    /// A source already added is skipped.
    fn collect_source(
        &self,
        id: &str,
        zoom: Option<u8>,
        sources: &mut SourceList,
        info: &mut Option<TileInfo>,
        grid: &mut Option<BoxedSource>,
        use_url_query: &mut bool,
    ) -> Result<(), TileError> {
        let entry = self.get_source(id)?;
        if sources.iter().any(|s| s.id == entry.id) {
            return Ok(()); // already named earlier in the request
        }
        let (src, pc) = (&entry.source, &entry.process);
        let src_inf = pc.advertised_tile_info(src.get_tile_info());
        *use_url_query |= src.support_url_query();

        // make sure all sources have the same format and encoding
        // TODO: support multiple encodings of the same format
        match *info {
            Some(inf) if inf == src_inf => {}
            Some(inf) => {
                return Err(TileError::MismatchedSources {
                    left: inf,
                    right: src_inf,
                });
            }
            None => *info = Some(src_inf),
        }

        // and in the same tile grid, or the same z/x/y would name different ground
        match grid {
            Some(g) if g.tile_grid() == src.tile_grid() => {}
            Some(g) => {
                return Err(TileError::MismatchedGrids {
                    left: g.tile_grid().id().to_owned(),
                    right: src.tile_grid().id().to_owned(),
                });
            }
            None => *grid = Some(BoxedSource::clone(src)),
        }

        // TODO: Use chained-if-let once available
        if match zoom {
            Some(zoom) if Self::check_zoom(src, id, zoom) => true,
            None => true,
            _ => false,
        } {
            if sources.len() >= MAX_SOURCE_IDS_PER_REQUEST {
                return Err(TileError::TooManySources {
                    requested: sources.len() + 1,
                    max: MAX_SOURCE_IDS_PER_REQUEST,
                });
            }
            sources.push(entry);
        }
        Ok(())
    }

    /// Validates zoom level support for a source
    #[must_use]
    pub fn check_zoom(src: &AnySource, id: &str, zoom: u8) -> bool {
        let is_valid = src.is_valid_zoom(zoom);
        if !is_valid {
            let tilejson = src.get_tilejson();
            debug!(
                source.id = id,
                requested.zoom = zoom,
                source.minzoom = ?tilejson.minzoom,
                source.maxzoom = ?tilejson.maxzoom,
                "Requested zoom not supported by source",
            );
        }
        is_valid
    }

    /// Returns if any source benefits from concurrent scraping by `martin cp`
    #[must_use]
    pub fn benefits_from_concurrent_scraping(&self) -> bool {
        self.sources
            .iter()
            .any(|s| s.value().source.benefits_from_concurrent_scraping())
    }
}

#[cfg(test)]
mod tests {

    use martin_core::tiles::testing::TestSource;

    use super::*;

    fn mvt_source(id: impl Into<String>) -> TestSource {
        TestSource::new(id, martin_tile_utils::TileData::from_static(&[1, 2, 3]))
            .with_format(martin_tile_utils::Format::Mvt)
    }

    fn mvt_sources(ids: impl IntoIterator<Item = String>) -> TileSources {
        TileSources::new(vec![ids.into_iter().map(|id| mvt_source(id).boxed()).collect()])
    }

    fn sources_with_one_valid() -> TileSources {
        mvt_sources(["valid".to_owned()])
    }

    fn resolved_ids(sources: &TileSources, source_ids: &str, zoom: Option<u8>) -> Vec<&'static str> {
        let resolved = sources.get_sources(source_ids, zoom).unwrap();
        resolved.sources.iter().map(|entry| entry.id.name().unwrap()).collect()
    }

    #[test]
    fn requesting_unknown_sources_interns_nothing() {
        let sources = sources_with_one_valid();
        sources
            .add_alias("pair".to_owned(), vec!["valid".to_owned(), "valid".to_owned()])
            .unwrap();
        assert!(sources.get_sources("valid,request-only-name", None).is_err());
        assert!(sources.get_sources("request-only-alias", None).is_err());

        assert_eq!(SourceId::lookup("request-only-name"), None);
        assert_eq!(SourceId::lookup("request-only-alias"), None);
    }

    #[test]
    fn too_many_source_ids_are_rejected() {
        let sources = sources_with_one_valid();
        let ids = vec!["valid"; MAX_SOURCE_IDS_PER_REQUEST + 1].join(",");
        assert!(sources.get_sources(&ids, None).is_err());
    }

    #[test]
    fn exactly_max_source_ids_is_not_rejected_by_the_count_check() {
        let sources = sources_with_one_valid();
        let ids = vec!["valid"; MAX_SOURCE_IDS_PER_REQUEST].join(",");
        assert_eq!(resolved_ids(&sources, &ids, None), ["valid"]);
    }

    #[test]
    fn repeated_sources_resolve_once_at_their_first_position() {
        let sources = mvt_sources(["a".to_owned(), "b".to_owned()]);
        assert_eq!(resolved_ids(&sources, "a,a", None), ["a"]);
        assert_eq!(resolved_ids(&sources, "b,a,b,a", None), ["b", "a"]);
    }

    #[test]
    fn repeats_of_a_source_outside_the_zoom_stay_filtered() {
        let low = mvt_source("low").with_tilejson(tilejson::tilejson! { tiles: vec![], maxzoom: 5 });
        let sources = TileSources::new(vec![vec![low.boxed(), mvt_source("any").boxed()]]);
        assert_eq!(resolved_ids(&sources, "low,any,low", Some(6)), ["any"]);
        assert_eq!(resolved_ids(&sources, "low,any,low", Some(5)), ["low", "any"]);
        assert_eq!(resolved_ids(&sources, "low,low", Some(6)), Vec::<&str>::new());
    }

    #[test]
    fn an_alias_expands_to_its_member_sources_in_order() {
        let sources = sources_with_one_valid();
        sources
            .add_alias("both".to_owned(), vec!["valid".to_owned(), "valid".to_owned()])
            .unwrap();
        assert_eq!(sources.expand_ids("both,valid"), ["valid", "valid", "valid"]);
        assert_eq!(resolved_ids(&sources, "both,valid", None), ["valid"]);
    }

    #[test]
    fn an_alias_next_to_its_members_resolves_each_source_once() {
        let sources = mvt_sources(["a".to_owned(), "b".to_owned()]);
        sources
            .add_alias("ab".to_owned(), vec!["a".to_owned(), "b".to_owned(), "a".to_owned()])
            .unwrap();
        assert_eq!(resolved_ids(&sources, "ab", None), ["a", "b"]);
        assert_eq!(resolved_ids(&sources, "b,ab,ab", None), ["b", "a"]);
        assert_eq!(resolved_ids(&sources, "ab,a", None), ["a", "b"]);
    }

    #[test]
    fn an_alias_shadowing_its_member_resolves_the_member_once() {
        let sources = mvt_sources(["roads".to_owned(), "buildings".to_owned()]);
        sources
            .add_alias("roads".to_owned(), vec!["roads".to_owned(), "buildings".to_owned()])
            .unwrap();
        assert_eq!(resolved_ids(&sources, "roads,roads", None), ["roads", "buildings"]);
        assert_eq!(resolved_ids(&sources, "buildings,roads", None), ["buildings", "roads"]);
    }

    #[test]
    fn more_distinct_sources_than_allowed_after_expansion_are_rejected() {
        let ids: Vec<String> = (0..=MAX_SOURCE_IDS_PER_REQUEST).map(|i| format!("s{i}")).collect();
        let sources = mvt_sources(ids.clone());
        sources
            .add_alias("most".to_owned(), ids[..MAX_SOURCE_IDS_PER_REQUEST].to_vec())
            .unwrap();
        assert_eq!(
            sources.get_sources("most", None).unwrap().sources.len(),
            MAX_SOURCE_IDS_PER_REQUEST
        );
        assert_eq!(
            sources.get_sources("most,most,s0", None).unwrap().sources.len(),
            MAX_SOURCE_IDS_PER_REQUEST
        );
        let extra = &ids[MAX_SOURCE_IDS_PER_REQUEST];
        assert!(matches!(
            sources.get_sources(&format!("most,{extra}"), None),
            Err(TileError::TooManySources { requested, max: MAX_SOURCE_IDS_PER_REQUEST })
                if requested == MAX_SOURCE_IDS_PER_REQUEST + 1
        ));
    }

    #[test]
    fn an_alias_must_name_registered_sources_and_never_another_alias() {
        let sources = sources_with_one_valid();
        assert!(matches!(
            sources.check_alias("cities", &["missing".to_owned()]),
            Err(TileAliasError::AliasSourceNotFound { .. })
        ));
        sources
            .add_alias("cities".to_owned(), vec!["valid".to_owned()])
            .unwrap();
        assert!(matches!(
            sources.add_alias("nested".to_owned(), vec!["cities".to_owned()]),
            Err(TileAliasError::AliasWithinAlias { .. })
        ));
    }
}
