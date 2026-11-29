#![cfg(feature = "_tiles")]
#![expect(clippy::panic, reason = "tests fail by panicking")]
#![expect(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::convert::Infallible;
use std::time::Duration;

use martin_core::SourceId;
use martin_core::tiles::{Tile, TileCache, TileCacheKey};
use martin_tile_utils::{Encoding, Format, TileCoord, TileInfo};

const CACHE_SIZE: u64 = 10 * 1024 * 1024;
const ORIGIN: TileCoord = TileCoord::new_unchecked(0, 0, 0);

#[tokio::test]
async fn cache_entry_available_before_ttl_expires() {
    let ttl = Duration::from_millis(200);
    let cache = TileCache::new(CACHE_SIZE, Some(ttl), None);

    insert(&cache, "src", ORIGIN, None, b"tile-data").await;

    let hit = assert_hit(&cache, "src", ORIGIN).await;
    assert_eq!(hit.data, b"tile-data".as_slice());
}

#[tokio::test]
async fn cache_entry_evicted_after_ttl_expires() {
    let ttl = Duration::from_millis(25);
    let cache = TileCache::new(CACHE_SIZE, Some(ttl), None);

    insert(&cache, "src", ORIGIN, None, b"original").await;

    wait_and_flush(&cache, ttl + Duration::from_millis(25)).await;

    assert_miss(&cache, "src", ORIGIN, None, b"refreshed").await;
}

#[tokio::test]
async fn cache_entry_evicted_after_idle_timeout() {
    let tti = Duration::from_millis(25);
    let cache = TileCache::new(CACHE_SIZE, None, Some(tti));

    insert(&cache, "src", ORIGIN, None, b"data").await;

    wait_and_flush(&cache, tti + Duration::from_millis(25)).await;

    assert_miss(&cache, "src", ORIGIN, None, b"new").await;
}

#[tokio::test]
async fn tti_evicts_before_ttl_when_idle() {
    let ttl = Duration::from_millis(200);
    let tti = Duration::from_millis(25);
    let cache = TileCache::new(CACHE_SIZE, Some(ttl), Some(tti));

    insert(&cache, "src", ORIGIN, None, b"data").await;

    // Wait past TTI but within TTL
    wait_and_flush(&cache, tti + Duration::from_millis(25)).await;

    assert_miss(&cache, "src", ORIGIN, None, b"new").await;
}

#[tokio::test]
async fn cache_entry_persists_without_ttl_or_tti() {
    let cache = TileCache::new(CACHE_SIZE, None, None);

    insert(&cache, "src", ORIGIN, None, b"data").await;

    wait_and_flush(&cache, Duration::from_millis(50)).await;

    let hit = assert_hit(&cache, "src", ORIGIN).await;
    assert_eq!(hit.data, b"data".as_slice());
}

#[tokio::test]
async fn different_sources_share_ttl_policy() {
    let ttl = Duration::from_millis(25);
    let cache = TileCache::new(CACHE_SIZE, Some(ttl), None);

    insert(&cache, "source_a", ORIGIN, None, b"a").await;
    insert(&cache, "source_b", ORIGIN, None, b"b").await;

    wait_and_flush(&cache, ttl + Duration::from_millis(25)).await;

    assert_miss(&cache, "source_a", ORIGIN, None, b"a-new").await;
    assert_miss(&cache, "source_b", ORIGIN, None, b"b-new").await;
}

#[tokio::test]
async fn query_params_create_separate_cache_entries_with_same_ttl() {
    let ttl = Duration::from_millis(25);
    let cache = TileCache::new(CACHE_SIZE, Some(ttl), None);

    insert(&cache, "src", ORIGIN, Some("filter=foo"), b"filtered").await;
    insert(&cache, "src", ORIGIN, None, b"unfiltered").await;

    wait_and_flush(&cache, ttl + Duration::from_millis(25)).await;

    assert_miss(&cache, "src", ORIGIN, None, b"unfiltered-new").await;
    assert_miss(&cache, "src", ORIGIN, Some("filter=foo"), b"filtered-new").await;
}

fn test_tile(data: &[u8]) -> Tile {
    Tile::new_hash_etag(data.to_vec(), TileInfo::new(Format::Mvt, Encoding::Uncompressed))
}

/// Sleep for the given duration then flush pending evictions.
async fn wait_and_flush(cache: &TileCache, duration: Duration) {
    tokio::time::sleep(duration).await;
    cache.run_pending_tasks().await;
}

fn key(source: &str, xyz: TileCoord, query: Option<&str>, format: Option<Format>) -> TileCacheKey {
    TileCacheKey::new_request_dynamic(&[SourceId::intern(source)], xyz, query.map(Into::into), format, None)
}

async fn insert(cache: &TileCache, source: &str, xyz: TileCoord, query: Option<&str>, data: &[u8]) -> Tile {
    let tile = test_tile(data);
    cache
        .get_or_insert(key(source, xyz, query, None), async || {
            Ok::<_, Infallible>(tile.clone())
        })
        .await
        .unwrap()
}

async fn assert_hit(cache: &TileCache, source: &str, xyz: TileCoord) -> Tile {
    cache
        .get_or_insert::<_, _, Infallible>(key(source, xyz, None, None), async || {
            panic!("expected cache hit, but compute was called");
        })
        .await
        .unwrap()
}

async fn assert_miss(cache: &TileCache, source: &str, xyz: TileCoord, query: Option<&str>, new_data: &[u8]) {
    let mut recomputed = false;
    let tile = test_tile(new_data);
    cache
        .get_or_insert(key(source, xyz, query, None), || {
            recomputed = true;
            let tile = tile.clone();
            async move { Ok::<_, Infallible>(tile) }
        })
        .await
        .unwrap();
    assert!(recomputed, "expected cache miss, but got a hit");
}

#[tokio::test]
async fn cache_differentiates_by_format() {
    let cache = TileCache::new(CACHE_SIZE, None, None);

    let tile_a = Tile::new_hash_etag(b"mvt-data".to_vec(), TileInfo::new(Format::Mvt, Encoding::Uncompressed));
    let tile_b = Tile::new_hash_etag(b"png-data".to_vec(), TileInfo::new(Format::Png, Encoding::Internal));

    // Insert with format=Mvt
    let got_a = cache
        .get_or_insert::<_, _, Infallible>(key("src", ORIGIN, None, Some(Format::Mvt)), || {
            let t = tile_a.clone();
            async move { Ok(t) }
        })
        .await
        .unwrap();
    assert_eq!(got_a.data, b"mvt-data".as_slice());

    // Same source/xyz/query but format=Png -> must be a miss
    let mut recomputed = false;
    let got_b = cache
        .get_or_insert::<_, _, Infallible>(key("src", ORIGIN, None, Some(Format::Png)), || {
            recomputed = true;
            let t = tile_b.clone();
            async move { Ok(t) }
        })
        .await
        .unwrap();
    assert!(recomputed, "different format should produce a cache miss");
    assert_eq!(got_b.data, b"png-data".as_slice());

    // Requesting format=Mvt again -> must be a hit (returns original data)
    let got_a2 = cache
        .get_or_insert::<_, _, Infallible>(key("src", ORIGIN, None, Some(Format::Mvt)), async || {
            panic!("expected cache hit for Mvt")
        })
        .await
        .unwrap();
    assert_eq!(got_a2.data, b"mvt-data".as_slice());

    // format=None is a separate key from format=Some(Mvt)
    let mut recomputed_none = false;
    cache
        .get_or_insert::<_, _, Infallible>(key("src", ORIGIN, None, None), || {
            recomputed_none = true;
            let t = tile_a.clone();
            async move { Ok(t) }
        })
        .await
        .unwrap();
    assert!(
        recomputed_none,
        "format=None should be a separate cache entry from format=Some(Mvt)"
    );
}

#[tokio::test]
async fn raw_and_rendered_entries_never_collide() {
    let cache = TileCache::new(CACHE_SIZE, None, None);
    let raw = TileCacheKey::new_request_static(SourceId::intern("src"), ORIGIN);
    let rendered = TileCacheKey::new_request_dynamic(&[SourceId::intern("src")], ORIGIN, None, None, None);

    assert_ne!(raw, rendered, "the discriminator must distinguish the keys");

    let stored = cache
        .get_or_insert(raw.clone(), async || Ok::<_, Infallible>(test_tile(b"raw-normals")))
        .await
        .unwrap();
    assert_eq!(stored.data, b"raw-normals".as_slice());

    // The rendered key must still miss: it is a different entry entirely.
    let mut recomputed = false;
    let served = cache
        .get_or_insert(rendered.clone(), || {
            recomputed = true;
            async { Ok::<_, Infallible>(test_tile(b"baked-hillshade")) }
        })
        .await
        .unwrap();
    assert!(recomputed, "a rendered key must not hit a raw entry");
    assert_eq!(served.data, b"baked-hillshade".as_slice());

    // ...and the raw entry is untouched by the rendered one.
    let reread = cache
        .get_or_insert::<_, _, Infallible>(raw, async || {
            panic!("the raw entry should still be cached");
        })
        .await
        .unwrap();
    assert_eq!(reread.data, b"raw-normals".as_slice());
}

#[tokio::test]
async fn raw_entries_ignore_request_shape() {
    let cache = TileCache::new(CACHE_SIZE, None, None);
    cache
        .get_or_insert(
            TileCacheKey::new_request_static(SourceId::intern("src"), ORIGIN),
            async || Ok::<_, Infallible>(test_tile(b"normals")),
        )
        .await
        .unwrap();

    // A second raw request for the same tile hits, whatever the caller was
    // asked for, because a raw key cannot express a request shape at all.
    let hit = cache
        .get_or_insert::<_, _, Infallible>(
            TileCacheKey::new_request_static(SourceId::intern("src"), ORIGIN),
            async || {
                panic!("raw entries must be shared across request shapes");
            },
        )
        .await
        .unwrap();
    assert_eq!(hit.data, b"normals".as_slice());
}

#[tokio::test]
async fn invalidation_reaches_raw_and_rendered_entries() {
    let cache = TileCache::new(CACHE_SIZE, None, None);
    cache
        .get_or_insert(
            TileCacheKey::new_request_static(SourceId::intern("src"), ORIGIN),
            async || Ok::<_, Infallible>(test_tile(b"normals")),
        )
        .await
        .unwrap();
    cache
        .get_or_insert(
            TileCacheKey::new_request_dynamic(&[SourceId::intern("src")], ORIGIN, None, None, None),
            async || Ok::<_, Infallible>(test_tile(b"baked")),
        )
        .await
        .unwrap();
    cache.run_pending_tasks().await;
    assert_eq!(cache.entry_count(), 2);

    cache.invalidate_source(SourceId::intern("src"));
    cache.run_pending_tasks().await;
    assert_eq!(cache.entry_count(), 0, "both entries must be invalidated");
}

#[test]
fn alias_and_the_same_explicit_list_share_a_key() {
    let a = SourceId::intern("shared-a");
    let b = SourceId::intern("shared-b");
    let alias = SourceId::intern_set(&[a, b]);

    let key = TileCacheKey::new_request_dynamic(&[a, b], ORIGIN, None, None, None);

    assert_eq!(
        key,
        TileCacheKey::Dynamic {
            sources: alias,
            xyz: ORIGIN.pack(),
            query: None,
            format: None,
            encoding: None,
        }
    );
}

#[test]
fn a_list_no_alias_defines_stays_ad_hoc() {
    let a = SourceId::intern("adhoc-a");
    let b = SourceId::intern("adhoc-b");

    let key = TileCacheKey::new_request_dynamic(&[b, a], ORIGIN, None, None, None);

    assert!(matches!(key, TileCacheKey::AdHoc { .. }));
    assert_eq!(SourceId::find_set(&[b, a]), None);
}

#[tokio::test]
async fn invalidating_a_member_reaches_alias_and_ad_hoc_entries() {
    let cache = TileCache::new(CACHE_SIZE, None, None);
    let a = SourceId::intern("member-a");
    let b = SourceId::intern("member-b");
    let c = SourceId::intern("member-c");
    let _alias = SourceId::intern_set(&[a, b]);
    for sources in [&[a, b][..], &[b, a], &[c]] {
        cache
            .get_or_insert(
                TileCacheKey::new_request_dynamic(sources, ORIGIN, None, None, None),
                async || Ok::<_, Infallible>(test_tile(b"tile")),
            )
            .await
            .unwrap();
    }
    cache.run_pending_tasks().await;
    assert_eq!(cache.entry_count(), 3);

    cache.invalidate_source(a);
    cache.run_pending_tasks().await;

    assert_eq!(cache.entry_count(), 1);
}
