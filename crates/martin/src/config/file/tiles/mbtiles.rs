use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;

use martin_core::tiles::BackendSource;
use martin_core::tiles::mbtiles::MbtSource;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::file::{
    CachePolicy, CollectUnrecognizedKeys, ConfigurationLivecycleHooks, SourceBuildError, SourceBuildResult,
    TileSourceConfiguration, UnrecognizedValues,
};
#[cfg(feature = "_tiles")]
use crate::config::file::{MltProcessConfig, MvtProcessConfig};

#[serde_with::skip_serializing_none]
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, CollectUnrecognizedKeys, ConfigurationLivecycleHooks,
)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema))]
pub struct MbtConfig {
    /// MVT->MLT encoder settings for all `MBTiles` sources.
    /// Overrides global; overridden by per-source `convert_to_mlt`.
    #[cfg(feature = "_tiles")]
    #[serde(default)]
    pub convert_to_mlt: Option<MltProcessConfig>,

    /// MLT->MVT conversion settings for all `MBTiles` sources.
    /// Overrides global; overridden by per-source `convert_to_mvt`.
    #[cfg(feature = "_tiles")]
    #[serde(default)]
    pub convert_to_mvt: Option<MvtProcessConfig>,

    /// Whether `paths` are scanned recursively
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "unstable-schemas", schemars(example = &false))]
    pub recursive: Option<bool>,
    /// Zoom-level bounds for caching the tiles of every `MBTiles` source without its own `cache`.
    /// Overrides the top-level `cache` bounds.
    #[serde(default, skip_serializing_if = "CachePolicy::is_empty")]
    #[cfg_attr(
        feature = "unstable-schemas",
        schemars(with = "crate::config::file::CachePolicyShape")
    )]
    pub cache: CachePolicy,

    #[serde(flatten, skip_serializing)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub unrecognized: UnrecognizedValues,
}

impl TileSourceConfiguration for MbtConfig {
    fn parse_urls() -> bool {
        false
    }

    fn cache(&self) -> CachePolicy {
        self.cache.clone()
    }
    async fn new_sources(&self, id: String, path: PathBuf, cache: CachePolicy) -> SourceBuildResult<BackendSource> {
        Ok(BackendSource::Mbtiles(MbtSource::new(id, path, cache.zoom()).await?))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the trait method is async, this one returns an error right away"
    )]
    async fn new_sources_url(
        &self,
        _id: String,
        url: Url,
        _headers: BTreeMap<String, String>,
        _cache: CachePolicy,
    ) -> SourceBuildResult<BackendSource> {
        Err(SourceBuildError::UnsupportedUrl { url: url.to_string() })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use indoc::indoc;
    use martin_core::CacheZoomRange;

    use crate::config::file::mbtiles::MbtConfig;
    use crate::config::file::{
        CachePolicy, CollectUnrecognizedKeys as _, ConfigurationLivecycleHooks as _, FileConfig, FileConfigSource,
        FileConfigSrc, UnrecognizedValues,
    };

    #[tokio::test]
    async fn unrecognized_source_keys_are_reported() {
        let mut cfg = serde_saphyr::from_str::<FileConfig<MbtConfig>>(indoc! {"
            sources:
              world:
                path: /tmp/world.mbtiles
                cache_contorl: max-age=60
        "})
        .unwrap();
        cfg.finalize().await.unwrap();
        insta::assert_debug_snapshot!(cfg.get_unrecognized_keys(), @r#"
        {
            "sources.world.cache_contorl",
        }
        "#);
    }

    #[tokio::test]
    async fn parse() {
        let mut cfg = serde_saphyr::from_str::<FileConfig<MbtConfig>>(indoc! {"
            paths:
              - /dir-path
              - /path/to/file2.ext
              - http://example.org/file.ext
            sources:
                pm-src1: /tmp/file.ext
                pm-src2:
                  path: /tmp/file.ext
                pm-src3: https://example.org/file3.ext
                pm-src4:
                  path: https://example.org/file4.ext
                pm-src5:
                  path: /tmp/cached.ext
                  cache:
                    minzoom: 0
                    maxzoom: 6
        "})
        .unwrap();
        cfg.finalize().await.unwrap();
        let unrecognised = cfg.get_unrecognized_keys();
        assert!(unrecognised.is_empty(), "unrecognized config: {unrecognised:?}");
        assert_eq!(
            cfg.paths,
            vec![
                PathBuf::from("/dir-path"),
                PathBuf::from("/path/to/file2.ext"),
                PathBuf::from("http://example.org/file.ext"),
            ]
        );
        assert_eq!(
            cfg.sources,
            BTreeMap::from_iter(vec![
                (
                    "pm-src1".to_owned(),
                    FileConfigSrc::Path(PathBuf::from("/tmp/file.ext"))
                ),
                (
                    "pm-src2".to_owned(),
                    FileConfigSrc::Obj(Box::new(FileConfigSource {
                        headers: BTreeMap::new(),
                        tile_grid: None,
                        path: PathBuf::from("/tmp/file.ext"),
                        #[cfg(feature = "_tiles")]
                        convert_to_mlt: None,
                        #[cfg(feature = "_tiles")]
                        convert_to_mvt: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_hillshade: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_contour: None,
                        cache: CachePolicy::default(),
                        cache_control: None,
                        unrecognized: UnrecognizedValues::default(),
                    }))
                ),
                (
                    "pm-src3".to_owned(),
                    FileConfigSrc::Path(PathBuf::from("https://example.org/file3.ext"))
                ),
                (
                    "pm-src4".to_owned(),
                    FileConfigSrc::Obj(Box::new(FileConfigSource {
                        headers: BTreeMap::new(),
                        tile_grid: None,
                        path: PathBuf::from("https://example.org/file4.ext"),
                        #[cfg(feature = "_tiles")]
                        convert_to_mlt: None,
                        #[cfg(feature = "_tiles")]
                        convert_to_mvt: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_hillshade: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_contour: None,
                        cache: CachePolicy::default(),
                        cache_control: None,
                        unrecognized: UnrecognizedValues::default(),
                    }))
                ),
                (
                    "pm-src5".to_owned(),
                    FileConfigSrc::Obj(Box::new(FileConfigSource {
                        headers: BTreeMap::new(),
                        tile_grid: None,
                        path: PathBuf::from("/tmp/cached.ext"),
                        #[cfg(feature = "_tiles")]
                        convert_to_mlt: None,
                        #[cfg(feature = "_tiles")]
                        convert_to_mvt: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_hillshade: None,
                        #[cfg(all(feature = "processing", feature = "_tiles"))]
                        convert_to_contour: None,
                        cache: CachePolicy::new(CacheZoomRange::new(Some(0), Some(6))),
                        cache_control: None,
                        unrecognized: UnrecognizedValues::default(),
                    }))
                ),
            ])
        );
    }
}
