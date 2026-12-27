use std::fmt;
use std::num::NonZeroUsize;

use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, IntoDeserializer as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, de};

use crate::config::args::BoundsCalcType;
#[cfg(feature = "_tiles")]
use crate::config::file::MltProcessConfig;
use crate::config::file::process::ProcessConfig;
use crate::config::file::tiles::duckdb::sources::{DuckDbDatabaseEntry, DuckDbSourceDefaults, GeoParquetEntry};
use crate::config::file::{
    CachePolicy, CollectUnrecognizedKeys, ConfigFileResult, ConfigurationLivecycleHooks, ObjectStoreConfig,
    UnrecognizedValues,
};

const DEFAULT_POOL_SIZE: usize = 4;

fn default_pool_size() -> NonZeroUsize {
    NonZeroUsize::new(DEFAULT_POOL_SIZE).expect("default pool size must be non-zero")
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires `&T`"
)]
fn is_default_pool_size(v: &NonZeroUsize) -> bool {
    v.get() == DEFAULT_POOL_SIZE
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires `&T`"
)]
fn is_default_auto_bounds(v: &BoundsCalcType) -> bool {
    *v == BoundsCalcType::default()
}

#[serde_with::skip_serializing_none]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, CollectUnrecognizedKeys)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema))]
pub struct DuckDbConfig {
    /// Connection pool size used by `DuckDB` sources unless overridden per-source. \[default: 4\]
    #[serde(default = "default_pool_size", skip_serializing_if = "is_default_pool_size")]
    #[cfg_attr(feature = "unstable-schemas", schemars(example = &DEFAULT_POOL_SIZE))]
    pub pool_size: NonZeroUsize,
    /// Optional `DuckDB` execution thread count for each connection.
    pub threads: Option<NonZeroUsize>,
    /// Optional `DuckDB` memory limit in megabytes for each connection.
    pub memory_limit_mb: Option<NonZeroUsize>,
    /// Bounds behavior for auto-generated `TileJSON` bounds.
    #[serde(default, skip_serializing_if = "is_default_auto_bounds")]
    pub auto_bounds: BoundsCalcType,
    /// Ordered source definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<DuckDbSourceEntry>,
    #[cfg(feature = "_tiles")]
    #[serde(default)]
    pub convert_to_mlt: Option<MltProcessConfig>,

    /// Zoom-level bounds for caching the tiles of every `DuckDB` source without its own `cache`.
    /// Overrides the top-level `cache` bounds.
    #[serde(default, skip_serializing_if = "CachePolicy::is_empty")]
    #[cfg_attr(
        feature = "unstable-schemas",
        schemars(with = "crate::config::file::CachePolicyShape")
    )]
    pub cache: CachePolicy,
    /// Remote object-store settings (as for `PMTiles`) for remote `GeoParquet` sources unless
    /// overridden per-source. `s3://` sources get them as a `DuckDB` S3 secret.
    #[serde(flatten)]
    pub object_store: ObjectStoreConfig,
    #[serde(flatten, skip_serializing)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub unrecognized: UnrecognizedValues,
}

impl Default for DuckDbConfig {
    fn default() -> Self {
        Self {
            pool_size: default_pool_size(),
            threads: None,
            memory_limit_mb: None,
            auto_bounds: BoundsCalcType::default(),
            sources: Vec::new(),
            #[cfg(feature = "_tiles")]
            convert_to_mlt: None,
            cache: CachePolicy::default(),
            object_store: ObjectStoreConfig::default(),
            unrecognized: UnrecognizedValues::default(),
        }
    }
}

impl DuckDbConfig {
    /// Returns `true` when no sources are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    #[must_use]
    pub fn process_config(&self) -> ProcessConfig {
        ProcessConfig {
            #[cfg(feature = "_tiles")]
            convert_to_mlt: self.convert_to_mlt.clone(),
            ..ProcessConfig::default()
        }
    }
}

impl ConfigurationLivecycleHooks for DuckDbConfig {
    async fn finalize(&mut self) -> ConfigFileResult<()> {
        self.object_store.prepare(&mut self.unrecognized, "duckdb");
        self.object_store.finalize_runtime("duckdb").await;

        let defaults = DuckDbSourceDefaults {
            pool_size: self.pool_size,
            threads: self.threads,
            memory_limit_mb: self.memory_limit_mb,
            auto_bounds: self.auto_bounds,
        };

        for source in &mut self.sources {
            source.finalize()?;
            source.apply_defaults(defaults);
            if let DuckDbSourceEntry::GeoParquet(entry) = source {
                entry
                    .object_store
                    .finalize_source(&mut entry.unrecognized, "duckdb.sources", &self.object_store)
                    .await;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, CollectUnrecognizedKeys)]
#[serde(untagged)]
pub enum DuckDbSourceEntry {
    Database(Box<DuckDbDatabaseEntry>),
    GeoParquet(Box<GeoParquetEntry>),
}

/// Picks the variant by the first `database` or `geoparquet` key and streams the rest of the map
/// into it, so errors keep their YAML location.
impl<'de> Deserialize<'de> for DuckDbSourceEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(SourceEntryVisitor)
    }
}

struct SourceEntryVisitor;

impl<'de> Visitor<'de> for SourceEntryVisitor {
    type Value = DuckDbSourceEntry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a DuckDB source map with a `database` or a `geoparquet` key")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<DuckDbSourceEntry, M::Error> {
        let mut before = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if key == "database" || key == "geoparquet" {
                let is_database = key == "database";
                let rest = MapAccessDeserializer::new(PrefixedMap {
                    before: before.into_iter(),
                    key: Some(key),
                    value: None,
                    map,
                });
                return if is_database {
                    DuckDbDatabaseEntry::deserialize(rest).map(|entry| DuckDbSourceEntry::Database(Box::new(entry)))
                } else {
                    GeoParquetEntry::deserialize(rest).map(|entry| DuckDbSourceEntry::GeoParquet(Box::new(entry)))
                };
            }
            before.push((key, map.next_value::<serde_json::Value>()?));
        }
        Err(de::Error::custom(
            "a DuckDB source needs either a `database` or a `geoparquet` key",
        ))
    }
}

/// The entries read before the variant key, then that key, then the rest of the live map.
struct PrefixedMap<M> {
    before: std::vec::IntoIter<(String, serde_json::Value)>,
    key: Option<String>,
    value: Option<serde_json::Value>,
    map: M,
}

impl<'de, M: MapAccess<'de>> MapAccess<'de> for PrefixedMap<M> {
    type Error = M::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, M::Error> {
        if let Some((key, value)) = self.before.next() {
            self.value = Some(value);
            return seed.deserialize(key.into_deserializer()).map(Some);
        }
        if let Some(key) = self.key.take() {
            return seed.deserialize(key.into_deserializer()).map(Some);
        }
        self.map.next_key_seed(seed)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, M::Error> {
        match self.value.take() {
            Some(value) => seed.deserialize(value).map_err(de::Error::custom),
            None => self.map.next_value_seed(seed),
        }
    }
}

impl DuckDbSourceEntry {
    pub(crate) fn finalize(&mut self) -> ConfigFileResult<()> {
        match self {
            Self::Database(v) => v.finalize(),
            Self::GeoParquet(v) => v.finalize(),
        }
    }

    pub(crate) fn apply_defaults(&mut self, defaults: DuckDbSourceDefaults) {
        match self {
            Self::Database(v) => v.settings.apply_defaults(defaults),
            Self::GeoParquet(v) => v.settings.apply_defaults(defaults),
        }
    }

    #[must_use]
    pub fn process_config(&self) -> ProcessConfig {
        match self {
            Self::Database(v) => v.process_config(),
            Self::GeoParquet(v) => v.process_config(),
        }
    }
}

#[cfg(feature = "unstable-schemas")]
impl schemars::JsonSchema for DuckDbSourceEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "DuckDbSourceEntry".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let database = generator.subschema_for::<DuckDbDatabaseEntry>();
        let geoparquet = generator.subschema_for::<GeoParquetEntry>();
        schemars::json_schema!({
            "description": "DuckDB source entry: exactly one of `database` or `geoparquet` must be present.",
            "oneOf": [
                database,
                geoparquet,
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use indoc::indoc;

    use super::*;
    use crate::config::file::tiles::duckdb::GeoParquetLocation;
    use crate::config::test_helpers::render_failure;

    const GEOPARQUET_FIXTURE: &str = "../../tests/fixtures/duckdb/geoparquet_polygons.parquet";

    #[test]
    #[expect(clippy::too_many_lines, reason = "one debug snapshot of both entry kinds")]
    fn source_list_may_mix_database_and_geoparquet() {
        let yaml = "
pool_size: 4
auto_bounds: quick
sources:
  - database: /data/tiles.duckdb
    auto_publish:
      tables:
        from_schemas: autodetect
  - geoparquet: /data/buildings.parquet
    layer_id: buildings
    geometry_column: geom
    srid: 4326
    minzoom: 0
    maxzoom: 14
    extent: 4096
    buffer: 64
";
        let cfg: DuckDbConfig = serde_saphyr::from_str(yaml).expect("duckdb config");

        insta::assert_debug_snapshot!(cfg, @r#"
        DuckDbConfig {
            pool_size: 4,
            threads: None,
            memory_limit_mb: None,
            auto_bounds: Quick,
            sources: [
                Database(
                    DuckDbDatabaseEntry {
                        database: "/data/tiles.duckdb",
                        path: None,
                        settings: DuckDbSourceSettings {
                            pool_size: None,
                            threads: None,
                            memory_limit_mb: None,
                            auto_bounds: None,
                        },
                        auto_publish: Object(
                            DuckDbCfgPublish {
                                from_schemas: [],
                                tables: Object(
                                    DuckDbCfgPublishTables {
                                        from_schemas: [
                                            "autodetect",
                                        ],
                                        source_id_format: None,
                                        id_columns: [],
                                        clip_geom: None,
                                        buffer: None,
                                        extent: None,
                                        unrecognized: UnrecognizedValues(
                                            {},
                                        ),
                                    },
                                ),
                                macros: NoValue,
                                unrecognized: UnrecognizedValues(
                                    {},
                                ),
                            },
                        ),
                        tables: None,
                        macros: None,
                        convert_to_mlt: None,
                        unrecognized: UnrecognizedValues(
                            {},
                        ),
                    },
                ),
                GeoParquet(
                    GeoParquetEntry {
                        geoparquet: "/data/buildings.parquet",
                        location: None,
                        layer_id: Some(
                            "buildings",
                        ),
                        layer: MvtLayerOptions {
                            id_column: None,
                            geometry_column: Some(
                                "geom",
                            ),
                            srid: Some(
                                4326,
                            ),
                            minzoom: Some(
                                0,
                            ),
                            maxzoom: Some(
                                14,
                            ),
                            extent: Some(
                                4096,
                            ),
                            buffer: Some(
                                64,
                            ),
                            clip_geom: None,
                            filter: None,
                        },
                        settings: DuckDbSourceSettings {
                            pool_size: None,
                            threads: None,
                            memory_limit_mb: None,
                            auto_bounds: None,
                        },
                        convert_to_mlt: None,
                        object_store: ObjectStoreConfig {
                            profile: None,
                            options: {},
                            persisted_options: {},
                            persist_profile: false,
                            aws_credentials: None,
                            http_clients: SharedHttpClients(
                                {},
                            ),
                            aws_profile_files: None,
                        },
                        unrecognized: UnrecognizedValues(
                            {},
                        ),
                    },
                ),
            ],
            convert_to_mlt: None,
            cache: CachePolicy {
                zoom: CacheZoomRange {
                    minzoom: None,
                    maxzoom: None,
                },
                unrecognized: UnrecognizedValues(
                    {},
                ),
            },
            object_store: ObjectStoreConfig {
                profile: None,
                options: {},
                persisted_options: {},
                persist_profile: false,
                aws_credentials: None,
                http_clients: SharedHttpClients(
                    {},
                ),
                aws_profile_files: None,
            },
            unrecognized: UnrecognizedValues(
                {},
            ),
        }
        "#);
    }

    #[tokio::test]
    async fn source_overrides_from_yaml_take_precedence_over_top_level() {
        let yaml = indoc::formatdoc! {"
            pool_size: 8
            threads: 2
            memory_limit_mb: 1024
            auto_bounds: quick
            sources:
              - geoparquet: {GEOPARQUET_FIXTURE}
                pool_size: 3
                memory_limit_mb: 256
                auto_bounds: skip
        "};
        let mut cfg: DuckDbConfig = serde_saphyr::from_str(&yaml).expect("duckdb config");
        cfg.finalize().await.expect("finalize duckdb config");

        assert_eq!(cfg.pool_size.get(), 8);
        assert_eq!(cfg.threads.map(NonZeroUsize::get), Some(2));
        assert_eq!(cfg.memory_limit_mb.map(NonZeroUsize::get), Some(1024));

        let DuckDbSourceEntry::GeoParquet(entry) = &cfg.sources[0] else {
            panic!("expected geoparquet entry");
        };
        assert_eq!(entry.geoparquet, GEOPARQUET_FIXTURE);
        assert_matches!(entry.location, Some(GeoParquetLocation::Local(_)));
        insta::assert_debug_snapshot!(entry.settings, @"
        DuckDbSourceSettings {
            pool_size: Some(
                3,
            ),
            threads: Some(
                2,
            ),
            memory_limit_mb: Some(
                256,
            ),
            auto_bounds: Some(
                Skip,
            ),
        }
        ");
    }

    #[test]
    fn source_entry_with_keys_before_database_deserializes_as_database() {
        let yaml = "
sources:
  - pool_size: 2
    auto_publish: false
    database: /data/tiles.duckdb
    macros:
      tiles: { macro: tiles }
";
        let cfg: DuckDbConfig = serde_saphyr::from_str(yaml).expect("duckdb config");
        insta::assert_yaml_snapshot!(cfg, @"
        sources:
          - database: /data/tiles.duckdb
            pool_size: 2
            auto_publish: false
            macros:
              tiles:
                macro: tiles
        ");
    }

    #[test]
    fn source_entry_with_both_keys_deserializes_as_the_first() {
        let yaml = "
sources:
  - database: /data/tiles.duckdb
    geoparquet: /data/buildings.parquet
";
        let cfg: DuckDbConfig = serde_saphyr::from_str(yaml).expect("duckdb config");

        insta::assert_debug_snapshot!(cfg, @r#"
        DuckDbConfig {
            pool_size: 4,
            threads: None,
            memory_limit_mb: None,
            auto_bounds: Quick,
            sources: [
                Database(
                    DuckDbDatabaseEntry {
                        database: "/data/tiles.duckdb",
                        path: None,
                        settings: DuckDbSourceSettings {
                            pool_size: None,
                            threads: None,
                            memory_limit_mb: None,
                            auto_bounds: None,
                        },
                        auto_publish: NoValue,
                        tables: None,
                        macros: None,
                        convert_to_mlt: None,
                        unrecognized: UnrecognizedValues(
                            {
                                "geoparquet": String("/data/buildings.parquet"),
                            },
                        ),
                    },
                ),
            ],
            convert_to_mlt: None,
            cache: CachePolicy {
                zoom: CacheZoomRange {
                    minzoom: None,
                    maxzoom: None,
                },
                unrecognized: UnrecognizedValues(
                    {},
                ),
            },
            object_store: ObjectStoreConfig {
                profile: None,
                options: {},
                persisted_options: {},
                persist_profile: false,
                aws_credentials: None,
                http_clients: SharedHttpClients(
                    {},
                ),
                aws_profile_files: None,
            },
            unrecognized: UnrecognizedValues(
                {},
            ),
        }
        "#);
    }

    #[test]
    fn source_entry_rejects_missing_database_and_geoparquet() {
        let yaml = "
sources:
  - layer_id: buildings
    srid: 4326
";
        let err = serde_saphyr::from_str::<DuckDbConfig>(yaml).expect_err("missing entry keys");
        insta::assert_snapshot!(err, @"
        error: line 3 column 5: a DuckDB source needs either a `database` or a `geoparquet` key
         --> <input>:3:5
          |
        1 |
        2 | sources:
        3 |   - layer_id: buildings
          |     ^ a DuckDB source needs either a `database` or a `geoparquet` key
        4 |     srid: 4326
          |
        ");
    }

    #[tokio::test]
    async fn top_level_config_finalizes_defaults_and_serializes() {
        use std::collections::HashMap;
        use std::path::Path;

        use crate::config::file::{Config, parse_config};

        let yaml = indoc::formatdoc! {"
            duckdb:
              pool_size: 8
              threads: 2
              memory_limit_mb: 1024
              sources:
                - geoparquet: {GEOPARQUET_FIXTURE}
                  layer_id: buildings
                - geoparquet: {GEOPARQUET_FIXTURE}
                  pool_size: 3
                  memory_limit_mb: 256
                  auto_bounds: skip
        "};
        let mut config: Config = parse_config(&yaml, &HashMap::new(), Path::new("<test>")).expect("parse config");
        config.finalize().await.expect("finalize");

        insta::assert_snapshot!(
            serde_saphyr::to_string(&config).expect("serialize config"),
            @"
        duckdb:
          pool_size: 8
          threads: 2
          memory_limit_mb: 1024
          sources:
          - geoparquet: ../../tests/fixtures/duckdb/geoparquet_polygons.parquet
            layer_id: buildings
            pool_size: 8
            threads: 2
            memory_limit_mb: 1024
            auto_bounds: quick
          - geoparquet: ../../tests/fixtures/duckdb/geoparquet_polygons.parquet
            pool_size: 3
            threads: 2
            memory_limit_mb: 256
            auto_bounds: skip
        "
        );
    }

    #[test]
    fn table_id_format_with_an_unknown_placeholder_is_rejected() {
        insta::assert_snapshot!(render_failure(indoc! {"
            duckdb:
              sources:
                - database: /data/tiles.duckdb
                  auto_publish:
                    tables:
                      source_id_format: '{schema}.{tabel}'
        "}), @r#"
        martin::config::yaml (https://maplibre.org/martin/config-file/)

          × source id format "{schema}.{tabel}" uses the unknown placeholder {tabel},
          │ it may use {schema}, {table}, {column}
           ╭─[config.yaml:6:29]
         5 │         tables:
         6 │           source_id_format: '{schema}.{tabel}'
           ·                             ──────────────────
           ╰────
          help: Check the highlighted token in your YAML. The error usually indicates
                a mismatched type or an unexpected shape.
        "#);
    }

    #[test]
    fn macro_id_format_with_a_table_placeholder_is_rejected() {
        insta::assert_snapshot!(render_failure(indoc! {"
            duckdb:
              sources:
                - database: /data/tiles.duckdb
                  auto_publish:
                    macros:
                      source_id_format: '{schema}.{table}'
        "}), @r#"
        martin::config::yaml (https://maplibre.org/martin/config-file/)

          × source id format "{schema}.{table}" uses the unknown placeholder {table},
          │ it may use {schema}, {macro}
           ╭─[config.yaml:6:29]
         5 │         macros:
         6 │           source_id_format: '{schema}.{table}'
           ·                             ──────────────────
           ╰────
          help: Check the highlighted token in your YAML. The error usually indicates
                a mismatched type or an unexpected shape.
        "#);
    }

    #[test]
    fn id_formats_with_known_placeholders_are_accepted() {
        let yaml = "
sources:
  - database: /data/tiles.duckdb
    auto_publish:
      tables:
        source_id_format: 'tiles_{schema}_{table}_{column}'
      macros:
        source_id_format: '{schema}.{macro}'
";
        let cfg: DuckDbConfig = serde_saphyr::from_str(yaml).expect("duckdb config");
        insta::assert_yaml_snapshot!(cfg, @r#"
        sources:
          - database: /data/tiles.duckdb
            auto_publish:
              tables:
                source_id_format: "tiles_{schema}_{table}_{column}"
              macros:
                source_id_format: "{schema}.{macro}"
        "#);
    }
}
