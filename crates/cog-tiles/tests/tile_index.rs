#![cfg(feature = "tile-index")]
#![expect(clippy::unwrap_used, reason = "tests fail by panicking")]

mod common;

use std::fs;
use std::path::{Path as StdPath, PathBuf, absolute};
use std::sync::{Arc, Mutex};

use cog_tiles::{
    AsyncIndexedMosaic, CogError, DEFAULT_LOCATION_FIELD, HrefResolver, IndexedMosaicOptions, MosaicIndex as _,
    TileCoord, TileIndex,
};
use common::decode_png;
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt as _, PutPayload};
use sqlx::ConnectOptions as _;
use sqlx::sqlite::SqliteConnectOptions;
use tempfile::TempDir;
use tokio::sync::OnceCell;
use url::Url;

const SCHEMA_SQL: &str = include_str!("fixtures/tile_index/schema.sql");
const SINGLE_LAYER_SQL: &str = include_str!("fixtures/tile_index/single_layer.sql");
const LAYERS_SQL: &str = include_str!("fixtures/tile_index/layers.sql");

struct Fixtures {
    dir: TempDir,
    empty_schema: PathBuf,
    single_layer: PathBuf,
    multi_layer: PathBuf,
    corrupt_file: PathBuf,
    empty_db: PathBuf,
}

static FIXTURES: OnceCell<Fixtures> = OnceCell::const_new();

async fn build_gpkg(path: &StdPath, scripts: &[&'static str]) {
    let mut conn = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    for &sql in scripts {
        sqlx::raw_sql(sql).execute(&mut conn).await.unwrap();
    }
}

async fn fixtures() -> &'static Fixtures {
    FIXTURES
        .get_or_init(|| async {
            let dir = tempfile::tempdir().unwrap();
            let empty_schema = dir.path().join("no_tables.gpkg");
            let single_layer = dir.path().join("single.gpkg");
            let multi_layer = dir.path().join("multi.gpkg");
            let corrupt_file = dir.path().join("corrupt.gpkg");
            let empty_db = dir.path().join("empty_db.gpkg");

            build_gpkg(&empty_schema, &[SCHEMA_SQL]).await;
            build_gpkg(&single_layer, &[SCHEMA_SQL, SINGLE_LAYER_SQL]).await;
            build_gpkg(&multi_layer, &[SCHEMA_SQL, LAYERS_SQL]).await;
            fs::write(&corrupt_file, b"not a sqlite database").unwrap();
            build_gpkg(&empty_db, &[]).await;

            Fixtures {
                dir,
                empty_schema,
                single_layer,
                multi_layer,
                corrupt_file,
                empty_db,
            }
        })
        .await
}

fn recording_resolver() -> (HrefResolver, Arc<Mutex<Vec<String>>>) {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let resolve: HrefResolver = Arc::new(move |href: &str| {
        seen_clone.lock().unwrap().push(href.to_owned());
        Ok((Arc::clone(&store), Path::from(href)))
    });
    (resolve, seen)
}

#[tokio::test]
async fn auto_detects_single_feature_table_and_preserves_row_order() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&fx.single_layer, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    assert_eq!(index.bounds(), Some([-10.0, -20.0, 110.0, 25.0]));
    assert!(format!("{index:?}").contains("files: 3"));

    let overlapping = TileCoord::new(4, 8, 7).unwrap();
    let files = index.files_for(overlapping).await.unwrap();
    let locations: Vec<&str> = files.iter().map(|f| f.location.as_ref()).collect();
    assert_eq!(
        locations,
        ["https://example.com/first.tif", "https://example.com/second.tif"]
    );

    let empty_tile = TileCoord::new(4, 1, 3).unwrap();
    assert!(index.files_for(empty_tile).await.unwrap().is_empty());
}

#[tokio::test]
async fn big_endian_envelope_and_lowercase_epsg_organization_are_accepted() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&fx.multi_layer, Some("big_endian"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    assert_eq!(index.bounds(), Some([-2.0, 48.0, 4.0, 52.0]));
}

#[tokio::test]
async fn custom_location_field_and_quoted_identifiers_are_supported() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&fx.multi_layer, Some("tile \"layer\""), "file path", &resolve)
        .await
        .unwrap();
    let files = index.files_for(TileCoord::new(0, 0, 0).unwrap()).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].location.as_ref(), "https://example.com/a.tif");
}

#[tokio::test]
async fn gdal_vsi_and_local_locations_resolve_to_expected_urls() {
    let fx = fixtures().await;
    let (resolve, seen) = recording_resolver();
    let index = TileIndex::open(&fx.multi_layer, Some("vsi_locations"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    let resolved = seen.lock().unwrap().clone();
    let expected_local = Url::from_file_path(absolute(fx.dir.path().join("relative/local.tif")).unwrap())
        .unwrap()
        .to_string();
    assert_eq!(
        resolved,
        [
            "s3://my-bucket/a.tif",
            "gs://my-bucket/b.tif",
            "az://my-container/c.tif",
            "https://user:pass@example.com/d.tif?sig=secret#frag",
            expected_local.as_str(),
        ]
    );

    let files = index.files_for(TileCoord::new(0, 0, 0).unwrap()).await.unwrap();
    let shown: Vec<&str> = files.iter().map(|f| f.location.as_ref()).collect();
    assert_eq!(
        shown,
        [
            "s3://my-bucket/a.tif",
            "gs://my-bucket/b.tif",
            "az://my-container/c.tif",
            "https://example.com/d.tif",
            "relative/local.tif",
        ]
    );
}

#[tokio::test]
async fn gpkg_without_feature_tables_requires_layer() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.empty_schema, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLayer { ref layers, .. } if layers.is_empty()),
        "{err:?}"
    );
}

#[tokio::test]
async fn multiple_feature_tables_require_explicit_layer() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    let CogError::TileIndexLayer { ref layers, .. } = err else {
        panic!("expected TileIndexLayer, got {err:?}");
    };
    let listed: Vec<&str> = layers.split(", ").collect();
    assert!(listed.contains(&"alpha") && listed.contains(&"beta"), "{layers}");

    let index = TileIndex::open(&fx.multi_layer, Some("alpha"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();
    let files = index.files_for(TileCoord::new(0, 0, 0).unwrap()).await.unwrap();
    assert_eq!(files[0].location.as_ref(), "https://example.com/a.tif");
}

#[tokio::test]
async fn unknown_layer_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("ghost"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexNoLayer { ref layer, .. } if layer == "ghost"),
        "{err:?}"
    );
}

#[tokio::test]
async fn non_wgs84_srs_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("mercator"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexSrs { ref srs, .. } if srs == "EPSG:3857"),
        "{err:?}"
    );
}

#[tokio::test]
async fn empty_feature_table_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("empty_layer"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexEmpty { ref layer, .. } if layer == "empty_layer"),
        "{err:?}"
    );
}

#[tokio::test]
async fn bad_magic_footprint_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("fp_bad_magic"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexFootprint { ref location, .. } if location == "https://example.com/bad.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn empty_footprint_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("fp_empty"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexFootprint { ref location, .. } if location == "https://example.com/bad.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn footprint_without_envelope_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(
        &fx.multi_layer,
        Some("fp_no_envelope"),
        DEFAULT_LOCATION_FIELD,
        &resolve,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexFootprint { ref location, .. } if location == "https://example.com/bad.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn truncated_footprint_is_rejected() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("fp_truncated"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexFootprint { ref location, .. } if location == "https://example.com/bad.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn unsupported_vsi_prefix_reports_tile_index_location() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.multi_layer, Some("bad_vsi"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLocation { ref location, .. } if location == "/vsizip/archive.zip/a.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn resolver_failure_redacts_credentials_and_query_in_error() {
    let fx = fixtures().await;
    let failing: HrefResolver = Arc::new(|_href| Err("denied".into()));
    let err = TileIndex::open(&fx.multi_layer, Some("signed_url"), DEFAULT_LOCATION_FIELD, &failing)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLocation { ref location, .. } if location == "https://example.com/fail.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn missing_database_returns_read_error() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(
        &fx.dir.path().join("does_not_exist.gpkg"),
        None,
        DEFAULT_LOCATION_FIELD,
        &resolve,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");
}

#[tokio::test]
async fn corrupt_database_returns_read_error() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.corrupt_file, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");
}

#[tokio::test]
async fn empty_sqlite_database_returns_read_error() {
    let fx = fixtures().await;
    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&fx.empty_db, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");
}

#[tokio::test]
async fn open_tile_index_serves_tiles_from_indexed_utm_cog() {
    let fx = fixtures().await;
    let utm_bytes =
        fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cog/warped/utm.tif")).unwrap();
    let store = Arc::new(InMemory::new());
    store
        .put(&Path::from("utm.tif"), PutPayload::from(utm_bytes))
        .await
        .unwrap();
    let store_dyn: Arc<dyn ObjectStore> = store;
    let resolve: HrefResolver = Arc::new(move |_href| Ok((Arc::clone(&store_dyn), Path::from("utm.tif"))));

    let index = TileIndex::open(&fx.multi_layer, Some("utm"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();
    let mosaic = AsyncIndexedMosaic::open_tile_index(
        index,
        IndexedMosaicOptions::new(13, vec![0, 1, 2]).with_max_zoom(Some(17)),
    )
    .await
    .unwrap();

    let tile = mosaic
        .get_tile(TileCoord::new(16, 10_477, 25_326).unwrap())
        .await
        .unwrap()
        .unwrap();
    let (width, height, channels, _) = decode_png(&tile);
    assert_eq!((width, height, channels), (256, 256, 4));
}
