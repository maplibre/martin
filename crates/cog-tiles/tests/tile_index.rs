#![cfg(feature = "tile-index")]
#![expect(clippy::unwrap_used, reason = "tests fail by panicking")]

mod common;

use std::fs;
use std::path::{Path as StdPath, PathBuf};
use std::sync::{Arc, Mutex};

use cog_tiles::{
    AsyncIndexedMosaic, CogError, DEFAULT_LOCATION_FIELD, HrefResolver, IndexedMosaicOptions, MosaicIndex as _,
    TileCoord, TileIndex,
};
use common::decode_png;
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt as _, PutPayload};
use rstest::rstest;
use sqlx::ConnectOptions as _;
use sqlx::sqlite::SqliteConnectOptions;

const UTM_BOUNDS: [f64; 4] = [-122.454_75, 37.790_5, -122.437_3, 37.802_2];

/// Builds a minimal `GeoPackage` geometry header containing `[west, south, east, north]`.
fn gpkg_envelope(bounds: [f64; 4], little_endian: bool) -> Vec<u8> {
    let [west, south, east, north] = bounds;
    let flags: u8 = if little_endian { 0b0011 } else { 0b0010 };
    let mut blob = Vec::with_capacity(40);
    blob.extend_from_slice(&[b'G', b'P', 0, flags]);
    if little_endian {
        blob.extend_from_slice(&4326_i32.to_le_bytes());
        for v in [west, east, south, north] {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    } else {
        blob.extend_from_slice(&4326_i32.to_be_bytes());
        for v in [west, east, south, north] {
            blob.extend_from_slice(&v.to_be_bytes());
        }
    }
    blob
}

async fn init_gpkg_schema(path: &StdPath) -> sqlx::SqliteConnection {
    let mut conn = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE gpkg_spatial_ref_sys (
            srs_id INTEGER PRIMARY KEY,
            organization TEXT NOT NULL,
            organization_coordsys_id INTEGER NOT NULL
        )",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TABLE gpkg_contents (
            table_name TEXT PRIMARY KEY,
            data_type TEXT NOT NULL
        )",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TABLE gpkg_geometry_columns (
            table_name TEXT PRIMARY KEY,
            column_name TEXT NOT NULL,
            srs_id INTEGER NOT NULL
        )",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn
}

async fn add_srs(conn: &mut sqlx::SqliteConnection, srs_id: i64, org: &str, code: i64) {
    sqlx::query("INSERT INTO gpkg_spatial_ref_sys (srs_id, organization, organization_coordsys_id) VALUES (?, ?, ?)")
        .bind(srs_id)
        .bind(org)
        .bind(code)
        .execute(conn)
        .await
        .unwrap();
}

async fn add_layer(
    conn: &mut sqlx::SqliteConnection,
    table: &str,
    location_col: &str,
    geom_col: &str,
    srs_id: i64,
    rows: &[(&str, Vec<u8>)],
) {
    let q = |ident: &str| format!("\"{}\"", ident.replace('"', "\"\""));
    sqlx::query("INSERT INTO gpkg_contents (table_name, data_type) VALUES (?, 'features')")
        .bind(table)
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO gpkg_geometry_columns (table_name, column_name, srs_id) VALUES (?, ?, ?)")
        .bind(table)
        .bind(geom_col)
        .bind(srs_id)
        .execute(&mut *conn)
        .await
        .unwrap();
    let create_sql = format!(
        "CREATE TABLE {} ({} TEXT NOT NULL, {} BLOB NOT NULL)",
        q(table),
        q(location_col),
        q(geom_col)
    );
    sqlx::query(sqlx::AssertSqlSafe(create_sql))
        .execute(&mut *conn)
        .await
        .unwrap();
    let insert_sql = format!(
        "INSERT INTO {} ({}, {}) VALUES (?, ?)",
        q(table),
        q(location_col),
        q(geom_col)
    );
    for (location, blob) in rows {
        sqlx::query(sqlx::AssertSqlSafe(insert_sql.clone()))
            .bind(location)
            .bind(blob)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[
            (
                "https://example.com/first.tif",
                gpkg_envelope([-10.0, 10.0, 10.0, 20.0], true),
            ),
            (
                "https://example.com/far.tif",
                gpkg_envelope([100.0, -20.0, 110.0, -10.0], true),
            ),
            (
                "https://example.com/second.tif",
                gpkg_envelope([-5.0, 12.0, 15.0, 25.0], true),
            ),
        ],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&path, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    assert_eq!(index.bounds(), Some([-10.0, -20.0, 110.0, 25.0]));
    assert!(format!("{index:?}").contains("files: 3"));

    // Tile covering (0, 15) overlaps `first` and `second`, not `far`, and preserves row order.
    let overlapping = TileCoord::new(4, 8, 7).unwrap();
    let files = index.files_for(overlapping).await.unwrap();
    let locations: Vec<&str> = files.iter().map(|f| f.location.as_ref()).collect();
    assert_eq!(
        locations,
        ["https://example.com/first.tif", "https://example.com/second.tif"]
    );

    // Tile in the north-west hemisphere (around -150, 70) hits nothing.
    let empty_tile = TileCoord::new(4, 1, 3).unwrap();
    assert!(index.files_for(empty_tile).await.unwrap().is_empty());
}

#[tokio::test]
async fn big_endian_envelope_and_lowercase_epsg_organization_are_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("be.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "epsg", 4326).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[(
            "https://example.com/be.tif",
            gpkg_envelope([-2.0, 48.0, 4.0, 52.0], false),
        )],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&path, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    assert_eq!(index.bounds(), Some([-2.0, 48.0, 4.0, 52.0]));
}

#[tokio::test]
async fn custom_location_field_and_quoted_identifiers_are_supported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quoted.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "tile \"layer\"",
        "file path",
        "the geom",
        4326,
        &[("https://example.com/a.tif", gpkg_envelope([0.0, 0.0, 1.0, 1.0], true))],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let index = TileIndex::open(&path, Some("tile \"layer\""), "file path", &resolve)
        .await
        .unwrap();
    let files = index.files_for(TileCoord::new(0, 0, 0).unwrap()).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].location.as_ref(), "https://example.com/a.tif");
}

#[tokio::test]
async fn gdal_vsi_and_local_locations_resolve_to_expected_urls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vsi.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    let env = gpkg_envelope([-1.0, -1.0, 1.0, 1.0], true);
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[
            ("/vsis3/my-bucket/a.tif", env.clone()),
            ("/vsigs/my-bucket/b.tif", env.clone()),
            ("/vsiaz/my-container/c.tif", env.clone()),
            (
                "/vsicurl/https://user:pass@example.com/d.tif?sig=secret#frag",
                env.clone(),
            ),
            ("relative/local.tif", env),
        ],
    )
    .await;
    drop(conn);

    let (resolve, seen) = recording_resolver();
    let index = TileIndex::open(&path, Some("tiles"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();

    let resolved = seen.lock().unwrap().clone();
    assert_eq!(resolved[0], "s3://my-bucket/a.tif");
    assert_eq!(resolved[1], "gs://my-bucket/b.tif");
    assert_eq!(resolved[2], "az://my-container/c.tif");
    assert_eq!(resolved[3], "https://user:pass@example.com/d.tif?sig=secret#frag");
    assert!(resolved[4].starts_with("file://"), "{}", resolved[4]);
    assert!(resolved[4].ends_with("/relative/local.tif"), "{}", resolved[4]);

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
async fn zero_or_multiple_feature_tables_require_explicit_layer() {
    let dir = tempfile::tempdir().unwrap();
    let (resolve, _) = recording_resolver();

    let empty_path = dir.path().join("no_tables.gpkg");
    let conn = init_gpkg_schema(&empty_path).await;
    drop(conn);
    let err = TileIndex::open(&empty_path, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLayer { ref layers, .. } if layers.is_empty()),
        "{err:?}"
    );

    let multi_path = dir.path().join("two_tables.gpkg");
    let mut conn = init_gpkg_schema(&multi_path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    let env = gpkg_envelope([0.0, 0.0, 1.0, 1.0], true);
    add_layer(
        &mut conn,
        "beta",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[("https://example.com/b.tif", env.clone())],
    )
    .await;
    add_layer(
        &mut conn,
        "alpha",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[("https://example.com/a.tif", env)],
    )
    .await;
    drop(conn);

    let err = TileIndex::open(&multi_path, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLayer { ref layers, .. } if layers == "alpha, beta"),
        "{err:?}"
    );

    // Selecting one explicitly succeeds.
    let index = TileIndex::open(&multi_path, Some("alpha"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap();
    let files = index.files_for(TileCoord::new(0, 0, 0).unwrap()).await.unwrap();
    assert_eq!(files[0].location.as_ref(), "https://example.com/a.tif");
}

#[tokio::test]
async fn unknown_layer_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing_layer.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&path, Some("ghost"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexNoLayer { ref layer, .. } if layer == "ghost"),
        "{err:?}"
    );
}

#[tokio::test]
async fn non_wgs84_srs_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mercator.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 3857, "EPSG", 3857).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        3857,
        &[("https://example.com/a.tif", gpkg_envelope([0.0, 0.0, 1.0, 1.0], true))],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&path, Some("tiles"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexSrs { ref srs, .. } if srs == "EPSG:3857"),
        "{err:?}"
    );
}

#[tokio::test]
async fn empty_feature_table_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(&mut conn, "tiles", DEFAULT_LOCATION_FIELD, "geom", 4326, &[]).await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&path, Some("tiles"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexEmpty { ref layer, .. } if layer == "tiles"),
        "{err:?}"
    );
}

#[rstest]
#[case::bad_magic(vec![b'X', b'X', 0, 0b0011, 0, 0, 0, 0])]
#[case::empty_geometry_flag(vec![b'G', b'P', 0, 0b1_0011, 0, 0, 0, 0])]
#[case::no_envelope_indicator(vec![b'G', b'P', 0, 0b0001, 0, 0, 0, 0])]
#[case::truncated_envelope(vec![b'G', b'P', 0, 0b0011, 0, 0, 0, 0, 1, 2, 3])]
#[tokio::test]
async fn malformed_or_empty_footprints_are_rejected(#[case] blob: Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad_fp.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[("https://example.com/bad.tif", blob)],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&path, Some("tiles"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexFootprint { ref location, .. } if location == "https://example.com/bad.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn unsupported_vsi_prefix_and_resolver_failure_report_tile_index_location() {
    let dir = tempfile::tempdir().unwrap();

    // Unsupported GDAL /vsi prefix.
    let vsi_path = dir.path().join("bad_vsi.gpkg");
    let mut conn = init_gpkg_schema(&vsi_path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[("/vsizip/archive.zip/a.tif", gpkg_envelope([0.0, 0.0, 1.0, 1.0], true))],
    )
    .await;
    drop(conn);

    let (resolve, _) = recording_resolver();
    let err = TileIndex::open(&vsi_path, Some("tiles"), DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLocation { ref location, .. } if location == "/vsizip/archive.zip/a.tif"),
        "{err:?}"
    );

    // Resolver returns an error.
    let resolver_path = dir.path().join("resolver_err.gpkg");
    let mut conn = init_gpkg_schema(&resolver_path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "tiles",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[(
            "https://user:pw@example.com/fail.tif?sig=1",
            gpkg_envelope([0.0, 0.0, 1.0, 1.0], true),
        )],
    )
    .await;
    drop(conn);

    let failing: HrefResolver = Arc::new(|_href| Err("denied".into()));
    let err = TileIndex::open(&resolver_path, Some("tiles"), DEFAULT_LOCATION_FIELD, &failing)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::TileIndexLocation { ref location, .. } if location == "https://example.com/fail.tif"),
        "{err:?}"
    );
}

#[tokio::test]
async fn missing_or_invalid_database_returns_read_error() {
    let dir = tempfile::tempdir().unwrap();
    let (resolve, _) = recording_resolver();

    let missing = dir.path().join("does_not_exist.gpkg");
    let err = TileIndex::open(&missing, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");

    let corrupt = dir.path().join("corrupt.gpkg");
    fs::write(&corrupt, b"not a sqlite database").unwrap();
    let err = TileIndex::open(&corrupt, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");

    let empty_db = dir.path().join("empty_db.gpkg");
    let conn = SqliteConnectOptions::new()
        .filename(&empty_db)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    drop(conn);
    let err = TileIndex::open(&empty_db, None, DEFAULT_LOCATION_FIELD, &resolve)
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::TileIndexRead { .. }), "{err:?}");
}

#[tokio::test]
async fn open_tile_index_serves_tiles_from_indexed_utm_cog() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("utm.gpkg");
    let mut conn = init_gpkg_schema(&path).await;
    add_srs(&mut conn, 4326, "EPSG", 4326).await;
    add_layer(
        &mut conn,
        "utm",
        DEFAULT_LOCATION_FIELD,
        "geom",
        4326,
        &[("https://example.com/utm.tif", gpkg_envelope(UTM_BOUNDS, true))],
    )
    .await;
    drop(conn);

    let utm_bytes =
        fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cog/warped/utm.tif")).unwrap();
    let store = Arc::new(InMemory::new());
    store
        .put(&Path::from("utm.tif"), PutPayload::from(utm_bytes))
        .await
        .unwrap();
    let store_dyn: Arc<dyn ObjectStore> = store;
    let resolve: HrefResolver = Arc::new(move |_href| Ok((Arc::clone(&store_dyn), Path::from("utm.tif"))));

    let index = TileIndex::open(&path, None, DEFAULT_LOCATION_FIELD, &resolve)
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
