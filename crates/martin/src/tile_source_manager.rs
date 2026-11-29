use std::collections::BTreeSet;
use std::sync::Arc;

use dashmap::DashMap;
use martin_core::SourceId;
use martin_core::tiles::{BoxedSource, OptTileCache};
#[cfg(feature = "ogcapi")]
use martin_tile_utils::{TileGrid, WEB_MERCATOR_QUAD};
use tokio::sync::watch;
use tracing::{info, warn};

use crate::config::file::driver::{ApplyOutcome, Sink};
use crate::config::file::{OnInvalid, ResolvedProcess, SourceBuildResult};
use crate::reload::{NewSource, ReloadAdvisory, SourceProvenance};
use crate::source::{SourceEntry, TileSources};

/// Manages the live set of tile sources and their caches.
///
/// A broad lock is not needed because each reloader manages a mutually exclusive
/// set of sources, and [`DashMap`] provides atomic per-key operations.
///
/// `TileCache` has an inner `Arc`, so the whole
/// `TileSourceManager` is cheap to clone.
#[derive(Clone)]
pub struct TileSourceManager {
    tile_sources: Arc<DashMap<String, SourceEntry>>,
    /// Named combinations of tile sources, served like a single source.
    aliases: Arc<DashMap<String, Vec<String>>>,
    /// Kept beside the serving map so `--save-config` can serialize what is actually served.
    provenance: Arc<DashMap<String, SourceProvenance>>,
    tile_cache: OptTileCache,
    on_invalid: OnInvalid,
    /// Whether the sources have loaded, so a request for a source that is not published yet can wait for it.
    loaded: Arc<watch::Sender<bool>>,
}

impl TileSourceManager {
    /// Creates a new empty manager with the given cache and invalidation policy.
    #[must_use]
    pub fn new(tile_cache: OptTileCache, on_invalid: OnInvalid) -> Self {
        Self {
            tile_sources: Arc::new(DashMap::new()),
            aliases: Arc::new(DashMap::new()),
            provenance: Arc::new(DashMap::new()),
            tile_cache,
            on_invalid,
            loaded: Arc::new(watch::Sender::new(true)),
        }
    }

    /// Creates a manager pre-populated with the given sources.
    ///
    /// All sources receive the default [`ResolvedProcess`].
    #[must_use]
    pub fn from_sources(
        tile_cache: OptTileCache,
        on_invalid: OnInvalid,
        sources: Vec<Vec<(BoxedSource, ResolvedProcess)>>,
    ) -> Self {
        let map: DashMap<String, SourceEntry> = sources
            .into_iter()
            .flatten()
            .map(|(src, pc)| {
                let id = src.get_id().to_owned();
                let entry = SourceEntry::new(&id, src, pc);
                (id, entry)
            })
            .collect();
        Self {
            tile_sources: Arc::new(map),
            aliases: Arc::new(DashMap::new()),
            provenance: Arc::new(DashMap::new()),
            tile_cache,
            on_invalid,
            loaded: Arc::new(watch::Sender::new(true)),
        }
    }

    /// Marks the sources as loading.
    pub fn start_loading(&self) {
        self.loaded.send_replace(false);
    }

    /// Marks the sources as loaded and releases the requests waiting for them.
    pub fn finish_loading(&self) {
        self.loaded.send_replace(true);
    }

    /// Waits until `source_ids` resolve or the sources have loaded.
    pub async fn wait_for_sources(&self, source_ids: &str) {
        let resolves = || self.tile_sources().get_sources(source_ids, None).is_ok();
        if *self.loaded.borrow() || resolves() {
            return;
        }
        let mut loaded = self.loaded.subscribe();
        // The manager holds the sender, so the channel cannot close while this waits.
        let _ = loaded.wait_for(|loaded| *loaded || resolves()).await;
    }

    /// Waits for the sources to load.
    pub async fn wait_until_loaded(&self) {
        let mut loaded = self.loaded.subscribe();
        // The manager holds the sender, so the channel cannot close while this waits.
        let _ = loaded.wait_for(|loaded| *loaded).await;
    }

    /// Returns a [`TileSources`] view for read-only tile serving.
    #[must_use]
    pub fn tile_sources(&self) -> TileSources {
        TileSources::from_maps(Arc::clone(&self.tile_sources), Arc::clone(&self.aliases))
    }

    /// The grids the served sources are on, Web Mercator always first.
    #[cfg(feature = "ogcapi")]
    #[must_use]
    pub fn served_grids(&self) -> Vec<TileGrid> {
        let sources = self.tile_sources();
        let mut grids = vec![WEB_MERCATOR_QUAD];
        for id in sources.source_names() {
            let Ok(SourceEntry { source, .. }) = sources.get_source(&id) else {
                continue;
            };
            let grid = source.tile_grid();
            if !grids.iter().any(|served| served.id() == grid.id()) {
                grids.push(grid.clone());
            }
        }
        if let [_, rest @ ..] = grids.as_mut_slice() {
            rest.sort_by(|a, b| a.id().cmp(b.id()));
        }
        grids
    }

    /// Returns a reference to the optional tile cache.
    #[must_use]
    pub const fn tile_cache(&self) -> &OptTileCache {
        &self.tile_cache
    }

    /// The [`OnInvalid`] policy this catalog applies to sources that fail to build.
    #[must_use]
    pub const fn on_invalid(&self) -> OnInvalid {
        self.on_invalid
    }

    /// Provenance of every served source that has one, sorted by id.
    #[must_use]
    pub fn provenance(&self) -> Vec<(String, SourceProvenance)> {
        let mut out: Vec<_> = self
            .provenance
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn insert(&self, id: String, src: BoxedSource, process: ResolvedProcess, provenance: Option<SourceProvenance>) {
        if let Some(p) = provenance {
            self.provenance.insert(id.clone(), p);
        }
        let entry = SourceEntry::new(&id, src, process);
        self.tile_sources.insert(id, entry);
    }
}

impl Sink for TileSourceManager {
    /// Applies a [`ReloadAdvisory`] to the live source set.
    ///
    /// When a source fails to initialize, the configured [`OnInvalid`] policy
    /// controls the behavior:
    /// - [`OnInvalid::Abort`] - return the error immediately.
    /// - [`OnInvalid::Warn`] - log a warning and skip the source.
    ///
    /// Order of operations:
    /// 1. **Updates** - time-critical; invalidate cache then replace the source.
    /// 2. **Additions** - make new sources available.
    /// 3. **Removals** - garbage-collect stale sources and their cached tiles.
    fn contains(&self, id: &str) -> bool {
        self.tile_sources.contains_key(id)
    }

    async fn apply_changes(&self, advisory: ReloadAdvisory) -> SourceBuildResult<ApplyOutcome> {
        let mut failed = BTreeSet::new();
        if advisory.is_empty() {
            return Ok(ApplyOutcome { failed });
        }

        // 1. Updates: time-critical, invalidate cache then swap
        for NewSource {
            id,
            source,
            process,
            provenance,
        } in advisory.updates
        {
            match source {
                Ok(src) => {
                    if let Some(cache) = &self.tile_cache {
                        cache.invalidate_source(SourceId::intern(&id));
                    }
                    info!(source.id = %id, "Updated source");
                    self.insert(id, src, process, provenance);
                }
                Err(err) => match self.on_invalid {
                    OnInvalid::Abort => return Err(err),
                    OnInvalid::Warn => {
                        warn!(source.id = %id, error = %err, "Skipping update");
                        failed.insert(id);
                    }
                },
            }
        }

        // 2. Additions: make new sources available
        for NewSource {
            id,
            source,
            process,
            provenance,
        } in advisory.additions
        {
            match source {
                Ok(src) => {
                    info!(source.id = %id, "Added source");
                    self.insert(id, src, process, provenance);
                }
                Err(err) => match self.on_invalid {
                    OnInvalid::Abort => return Err(err),
                    OnInvalid::Warn => {
                        warn!(source.id = %id, error = %err, "Skipping addition");
                        failed.insert(id);
                    }
                },
            }
        }

        // 3. Removals: GC stale sources
        for deleted_source in &advisory.removals {
            let removed = self.tile_sources.remove(&deleted_source.id);
            self.provenance.remove(&deleted_source.id);
            if let (Some(cache), Some((_, entry))) = (&self.tile_cache, removed) {
                cache.invalidate_source(entry.id);
            }
            info!(source.id = %deleted_source.id, "Removed source");
        }

        // 4. Flush pending cache maintenance (e.g. invalidation predicates)
        if let Some(cache) = &self.tile_cache {
            cache.run_pending_tasks().await;
        }

        // 5. Wake the requests waiting for sources that may exist now
        self.loaded.send_modify(|_| {});

        Ok(ApplyOutcome { failed })
    }
}

#[cfg(test)]
mod tests {

    use insta::assert_yaml_snapshot;
    use martin_core::tiles::TileCache;
    use martin_core::tiles::testing::TestSource;

    use super::*;
    use crate::reload::DeletedSource;

    fn make_manager() -> TileSourceManager {
        let cache = TileCache::new(1024 * 1024, None, None); // 1 MB
        TileSourceManager::new(Some(cache), OnInvalid::Abort)
    }

    fn new_source(name: &str) -> NewSource {
        NewSource {
            id: name.to_owned(),
            source: Ok(TestSource::empty(name.to_owned()).boxed()),
            process: ResolvedProcess::default(),
            provenance: None,
        }
    }

    fn sorted_source_names(mgr: &TileSourceManager) -> Vec<String> {
        let mut names = mgr.tile_sources().source_names();
        names.sort();
        names
    }

    #[tokio::test]
    async fn apply_additions() {
        let mgr = make_manager();
        let advisory = ReloadAdvisory {
            additions: vec![new_source("src_a"), new_source("src_b")],
            ..Default::default()
        };
        mgr.apply_changes(advisory).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"
        - src_a
        - src_b
        ");
    }

    #[tokio::test]
    async fn apply_removals() {
        let mgr = make_manager();
        let add = ReloadAdvisory {
            additions: vec![new_source("src_a"), new_source("src_b")],
            ..Default::default()
        };
        mgr.apply_changes(add).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"
        - src_a
        - src_b
        ");

        let mut removals = BTreeSet::new();
        removals.insert(DeletedSource { id: "src_a".to_owned() });
        let remove = ReloadAdvisory {
            removals,
            ..Default::default()
        };
        mgr.apply_changes(remove).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"- src_b");
    }

    #[tokio::test]
    async fn apply_updates() {
        let mgr = make_manager();
        let add = ReloadAdvisory {
            additions: vec![new_source("src_a")],
            ..Default::default()
        };
        mgr.apply_changes(add).await.unwrap();

        let update = ReloadAdvisory {
            updates: vec![new_source("src_a")],
            ..Default::default()
        };
        mgr.apply_changes(update).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"- src_a");
    }

    #[tokio::test]
    async fn empty_advisory_is_noop() {
        let mgr = make_manager();
        mgr.apply_changes(ReloadAdvisory::default()).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"[]");
    }

    #[tokio::test]
    async fn requests_for_missing_sources_wait_until_the_sources_load() {
        let mgr = make_manager();
        let advisory = ReloadAdvisory {
            additions: vec![new_source("src_a")],
            ..Default::default()
        };
        mgr.apply_changes(advisory).await.unwrap();
        mgr.start_loading();
        mgr.wait_for_sources("src_a").await;
        let waiting = tokio::spawn({
            let mgr = mgr.clone();
            async move { mgr.wait_for_sources("src_b").await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a missing source waits while the sources load");
        mgr.finish_loading();
        waiting
            .await
            .expect("a missing source stops waiting once the sources have loaded");
    }

    #[tokio::test]
    async fn a_request_for_a_source_proceeds_once_the_source_is_published() {
        let mgr = make_manager();
        mgr.start_loading();
        let waiting = tokio::spawn({
            let mgr = mgr.clone();
            async move { mgr.wait_for_sources("src_b").await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a missing source waits while the sources load");
        let advisory = ReloadAdvisory {
            additions: vec![new_source("src_b")],
            ..Default::default()
        };
        mgr.apply_changes(advisory).await.unwrap();
        waiting.await.expect("a source published during the load ends the wait");
    }

    #[test]
    fn from_sources_populates_map() {
        let src = TestSource::empty("x".to_owned()).boxed() as BoxedSource;
        let mgr =
            TileSourceManager::from_sources(None, OnInvalid::Abort, vec![vec![(src, ResolvedProcess::default())]]);
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"- x");
        assert!(mgr.tile_cache().is_none());
    }

    #[tokio::test]
    async fn apply_changes_without_cache() {
        let mgr = TileSourceManager::new(None, OnInvalid::Abort);
        let advisory = ReloadAdvisory {
            additions: vec![new_source("a")],
            ..Default::default()
        };
        mgr.apply_changes(advisory).await.unwrap();
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"- a");
    }

    /// Regression test for <https://github.com/maplibre/martin/discussions/2767>:
    /// a persistently-failing source must not block later additions or removals
    /// from reaching the live catalog when `OnInvalid::Warn` is in effect.
    ///
    /// Simulates the directory-watcher loop:
    /// 1. Watch a directory with one bad file -> catalog empty.
    /// 2. Add a valid file -> catalog gains it.
    /// 3. Delete the valid file -> catalog drops it.
    #[tokio::test]
    async fn watcher_loop_around_persistent_bad_file() {
        use std::collections::BTreeMap;
        use std::path::{Path, PathBuf};

        use tempfile::TempDir;

        use crate::config::file::discovery::BuiltSource;
        use crate::config::file::{ConfigFileError, ResolvedProcess, SourceBuildError};

        const BAD_PREFIX: &str = "bad_";

        fn scan(dir: &Path) -> BTreeMap<String, u64> {
            let mut out = BTreeMap::new();
            for entry in std::fs::read_dir(dir).expect("read tempdir").flatten() {
                if !entry.file_type().is_ok_and(|t| !t.is_dir()) {
                    continue;
                }
                let id = entry
                    .path()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
                    .expect("file stem is valid utf-8");
                out.insert(id, 1);
            }
            out
        }

        #[expect(clippy::unused_async, reason = "must satisfy AsyncFn for ReloadAdvisory::from_maps")]
        async fn build(id: String, dir: PathBuf) -> SourceBuildResult<BuiltSource> {
            if id.starts_with(BAD_PREFIX) {
                return Err(SourceBuildError::from(ConfigFileError::InvalidFilePath(
                    dir.join(format!("{id}.tiles")),
                )));
            }
            let source: BoxedSource = TestSource::empty(id).boxed();
            Ok(source.into())
        }

        let dir = TempDir::new().expect("create tempdir");
        let dir_path = dir.path().to_path_buf();
        let mgr = TileSourceManager::new(None, OnInvalid::Warn);
        let mut state: BTreeMap<String, u64> = BTreeMap::new();

        // Reconciles the manager with the current on-disk state and advances `state`.
        let tick = async |state: &mut BTreeMap<String, u64>| {
            let next = scan(&dir_path);
            let advisory = ReloadAdvisory::from_maps(
                state,
                &next,
                async |id| build(id, dir_path.clone()).await,
                ResolvedProcess::default(),
            )
            .await;
            let outcome = mgr
                .apply_changes(advisory)
                .await
                .expect("warn policy must not abort on a bad file");
            *state = next;
            outcome.failed
        };

        std::fs::write(dir.path().join("bad_a.tiles"), b"").unwrap();
        assert_eq!(tick(&mut state).await, BTreeSet::from(["bad_a".to_owned()]));
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"[]");

        std::fs::write(dir.path().join("good_x.tiles"), b"").unwrap();
        tick(&mut state).await;
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"- good_x");

        std::fs::remove_file(dir.path().join("good_x.tiles")).unwrap();
        tick(&mut state).await;
        assert_yaml_snapshot!(sorted_source_names(&mgr), @"[]");
    }
}
