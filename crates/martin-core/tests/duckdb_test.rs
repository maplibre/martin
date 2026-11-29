#![cfg(feature = "unstable-duckdb")]

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use duckdb::{Connection, params};
use futures::future::join_all;
use martin_core::CacheZoomRange;
use martin_core::tiles::Source as _;
use martin_core::tiles::duckdb::{
    DuckDBError, DuckDBPool, DuckDBResult, DuckDBSecret, DuckDBSecretProvider, DuckDBSource, DuckDBSqlInfo,
};
use martin_tile_utils::{Encoding, Format, TileCoord, TileInfo};
use tempfile::TempDir;
use tilejson::tilejson;
use url::Url;

const SOURCE_ID: &str = "duckdb-test-source";
const POOL_ID: &str = "duckdb-test-pool";
const XYZ: TileCoord = TileCoord::new_unchecked(3, 4, 5);

struct TestDatabase {
    _dir: TempDir,
    path: PathBuf,
}

impl TestDatabase {
    fn new() -> Self {
        let dir = TempDir::new().expect("temporary DuckDB directory");
        let path = dir.path().join("tiles.duckdb");
        let conn = Connection::open(&path).expect("writable DuckDB database");
        conn.execute_batch("INSTALL spatial;")
            .expect("spatial extension installed");
        conn.execute_batch("LOAD spatial;").expect("spatial extension loaded");
        conn.execute_batch(
            "
CREATE TABLE tiles (
    z SMALLINT,
    x BIGINT,
    y BIGINT,
    tile BLOB
);

CREATE TABLE mvt_points (
    id INTEGER,
    name VARCHAR,
    geom GEOMETRY
);
",
        )
        .expect("tiles table created");
        conn.execute(
            "INSERT INTO tiles VALUES (?, ?, ?, ?)",
            params![3_i16, 4_i64, 5_i64, b"tile-data".to_vec()],
        )
        .expect("tile row inserted");
        conn.execute(
            "INSERT INTO tiles VALUES (?, ?, ?, ?)",
            params![6_i16, 7_i64, 8_i64, Option::<Vec<u8>>::None],
        )
        .expect("null tile row inserted");
        conn.execute(
            "INSERT INTO mvt_points VALUES (?, ?, ST_Point(?, ?))",
            params![1_i32, "origin", 0.0_f64, 0.0_f64],
        )
        .expect("MVT point row inserted");
        drop(conn);

        Self { _dir: dir, path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

//creates a duckdb file pool for testing
fn create_file_pool(path: &Path, pool_size: usize) -> DuckDBPool {
    DuckDBPool::new_database_file(
        POOL_ID.to_owned(),
        path.to_path_buf(),
        pool_size,
        NonZeroUsize::new(4),
        NonZeroUsize::new(1024),
    )
    .expect("test pool created")
}
//duckdb tile error helper function
fn map_duckdb_error(e: duckdb::Error) -> DuckDBError {
    DuckDBError::GetTileError(Box::new(e), POOL_ID.to_owned(), XYZ)
}

// a simple query for testing purposes
fn row_count(conn: &mut Connection) -> DuckDBResult<i64> {
    conn.query_row("SELECT COUNT(*) FROM tiles;", [], |row| row.get(0))
        .map_err(map_duckdb_error)
}

// creates a duckdb file source for testing
fn create_source(path: &Path, sql_query: &str) -> DuckDBSource {
    DuckDBSource::new(
        SOURCE_ID.to_owned(),
        DuckDBSqlInfo::new(sql_query.to_owned(), false, "z, x, y".to_owned()),
        tilejson! {
            "http://example.test/tiles/{z}/{x}/{y}.mvt".to_owned(),
            minzoom: 1,
            maxzoom: 10,
            name: "DuckDB Test".to_owned(),
        },
        create_file_pool(path, 2),
        TileInfo::new(Format::Mvt, Encoding::Uncompressed),
        CacheZoomRange::new(Some(1), Some(8)),
    )
}

#[tokio::test]
async fn database_file_pool_creation() {
    let db = TestDatabase::new();
    let pool = create_file_pool(db.path(), 2);
    assert_eq!(pool.get_id(), POOL_ID);
}
#[tokio::test(flavor = "multi_thread")]
async fn pool_reuses_connections_after_successful_queries() {
    let db = TestDatabase::new();
    let pool = create_file_pool(db.path(), 1);

    pool.generate_tile(|conn| {
        conn.execute_batch(
            "
CREATE TEMP TABLE connection_reuse_marker (value INTEGER);
INSERT INTO connection_reuse_marker VALUES (42);
",
        )
        .map_err(map_duckdb_error)
    })
    .await
    .expect("temporary marker created on pooled connection");

    let marker: i32 = pool
        .generate_tile(|conn| {
            conn.query_row("SELECT value FROM connection_reuse_marker;", [], |row| {
                row.get::<_, i32>(0)
            })
            .map_err(map_duckdb_error)
        })
        .await
        .expect("temporary marker read from reused pooled connection");

    assert_eq!(marker, 42);
}

#[tokio::test(flavor = "multi_thread")]
async fn pool_runs_concurrent_queries() {
    let db = TestDatabase::new();
    let pool = create_file_pool(db.path(), 2);

    let results = join_all(
        std::iter::repeat_with(|| {
            let pool = pool.clone();
            async move { pool.generate_tile(row_count).await }
        })
        .take(5),
    )
    .await;

    for result in results {
        assert_eq!(result.expect("concurrent row count query"), 2);
    }
}

#[tokio::test]
async fn pool_propagates_connection_work_errors() {
    let db = TestDatabase::new();
    let pool = create_file_pool(db.path(), 2);

    let err = pool
        .generate_tile(|conn| {
            conn.execute_batch("THIS IS NOT SQL").map_err(map_duckdb_error)?;
            Ok(())
        })
        .await
        .expect_err("invalid SQL should be returned from generate_tile");

    match err {
        DuckDBError::GetTileError(_, source_id, xyz) => {
            assert_eq!(source_id, POOL_ID);
            assert_eq!(xyz, XYZ);
        }
        other @ (DuckDBError::DuckDBPoolBuildError(..)
        | DuckDBError::DuckDBPoolConnError(..)
        | DuckDBError::DuckDBTaskJoinError(..)
        | DuckDBError::PrepareQueryError { .. }
        | DuckDBError::GetTileWithQueryError(..)) => {
            panic!("expected GetTileError, got {other:?}")
        }
    }
}

#[tokio::test]
async fn database_file_pool_is_read_only() {
    let db = TestDatabase::new();
    let pool = create_file_pool(db.path(), 2);

    let err = pool
        .generate_tile(|conn| {
            conn.execute_batch("CREATE TABLE writes_are_rejected (id INTEGER)")
                .map_err(map_duckdb_error)?;
            Ok(())
        })
        .await
        .expect_err("read-only pool should reject writes");

    match err {
        DuckDBError::GetTileError(_, source_id, xyz) => {
            assert_eq!(source_id, POOL_ID);
            assert_eq!(xyz, XYZ);
        }
        other @ (DuckDBError::DuckDBPoolBuildError(..)
        | DuckDBError::DuckDBPoolConnError(..)
        | DuckDBError::DuckDBTaskJoinError(..)
        | DuckDBError::PrepareQueryError { .. }
        | DuckDBError::GetTileWithQueryError(..)) => {
            panic!("expected GetTileError, got {other:?}")
        }
    }
}

// ============================================================================
// Source Tests
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn source_serves_tiles_and_cloned_source_remains_usable() {
    let db = TestDatabase::new();
    let source = create_source(db.path(), "SELECT tile FROM tiles WHERE z = $z AND x = $x AND y = $y");

    assert_eq!(source.get_id(), SOURCE_ID);
    assert_eq!(source.get_tilejson().name.as_deref(), Some("DuckDB Test"));
    assert_eq!(
        source.get_tile_info(),
        TileInfo::new(Format::Mvt, Encoding::Uncompressed)
    );
    assert_eq!(source.cache_zoom(), CacheZoomRange::new(Some(1), Some(8)));
    assert!(!source.support_url_query());
    assert!(!source.benefits_from_concurrent_scraping());

    let tile = source.get_tile(XYZ, None).await.expect("source tile");
    assert_eq!(tile.as_ref(), b"tile-data");

    let cloned = source.clone();
    let cloned_tile = cloned.get_tile(XYZ, None).await.expect("cloned source tile");
    assert_eq!(cloned_tile.as_ref(), b"tile-data");
}

#[tokio::test(flavor = "multi_thread")]
async fn source_returns_empty_tiles_for_missing_or_null_rows() {
    let db = TestDatabase::new();
    let source = create_source(db.path(), "SELECT tile FROM tiles WHERE z = $z AND x = $x AND y = $y");

    let missing = source
        .get_tile(TileCoord::new_unchecked(0, 0, 0), None)
        .await
        .expect("missing tile query");
    let null = source
        .get_tile(TileCoord::new_unchecked(6, 7, 8), None)
        .await
        .expect("null tile query");

    assert!(missing.is_empty());
    assert!(null.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn source_generates_mvt_with_duckdb_spatial_functions() {
    let db = TestDatabase::new();
    let source = create_source(
        db.path(),
        "
WITH bounds AS (
    SELECT ST_TileEnvelope(
        CAST($z AS INTEGER),
        CAST($x AS INTEGER),
        CAST($y AS INTEGER)
    ) AS geom
),
features AS (
    SELECT struct_pack(
        geom := ST_AsMVTGeom(mvt_points.geom, ST_Extent(bounds.geom), 4096, 256, TRUE),
        id := mvt_points.id,
        name := mvt_points.name
    ) AS feature
    FROM mvt_points, bounds
    WHERE ST_Intersects(mvt_points.geom, bounds.geom)
)
SELECT ST_AsMVT(feature, 'mvt_points', 4096, 'geom', 'id')
FROM features
",
    );

    let tile = source
        .get_tile(TileCoord::new_unchecked(0, 0, 0), None)
        .await
        .expect("DuckDB spatial MVT tile");

    assert!(!tile.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn end_to_end_tile_retrieval_at_multiple_zoom_levels() {
    let db = TestDatabase::new();
    let conn = Connection::open(db.path()).expect("read database");

    // Insert test data at multiple zoom levels
    conn.execute(
        "INSERT INTO tiles VALUES (?, ?, ?, ?)",
        params![0_i16, 0_i64, 0_i64, b"z0-tile".to_vec()],
    )
    .expect("z0 tile inserted");
    conn.execute(
        "INSERT INTO tiles VALUES (?, ?, ?, ?)",
        params![1_i16, 0_i64, 0_i64, b"z1-tile-0-0".to_vec()],
    )
    .expect("z1 tile 0,0 inserted");
    conn.execute(
        "INSERT INTO tiles VALUES (?, ?, ?, ?)",
        params![1_i16, 1_i64, 1_i64, b"z1-tile-1-1".to_vec()],
    )
    .expect("z1 tile 1,1 inserted");
    drop(conn);

    let source = create_source(db.path(), "SELECT tile FROM tiles WHERE z = $z AND x = $x AND y = $y");

    // Test zoom level 0
    let tile_z0 = source
        .get_tile(TileCoord::new_unchecked(0, 0, 0), None)
        .await
        .expect("z0 tile");
    assert_eq!(tile_z0.to_vec(), b"z0-tile");

    // Test zoom level 1
    let tile_z1_00 = source
        .get_tile(TileCoord::new_unchecked(1, 0, 0), None)
        .await
        .expect("z1 tile 0,0");
    assert_eq!(tile_z1_00.to_vec(), b"z1-tile-0-0");

    let tile_z1_11 = source
        .get_tile(TileCoord::new_unchecked(1, 1, 1), None)
        .await
        .expect("z1 tile 1,1");
    assert_eq!(tile_z1_11.to_vec(), b"z1-tile-1-1");

    // Test original z3 tile
    let tile_z3 = source.get_tile(XYZ, None).await.expect("z3 tile");
    assert_eq!(tile_z3.as_ref(), b"tile-data");
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_tile_requests_from_different_coordinates() {
    let db = TestDatabase::new();
    let conn = Connection::open(db.path()).expect("read database");

    // Insert tiles at different coordinates
    for z in 0_i16..3 {
        for x in 0_i64..4 {
            for y in 0_i64..4 {
                let data = format!("tile_z{z}_x{x}_y{y}").into_bytes();
                conn.execute("INSERT INTO tiles VALUES (?, ?, ?, ?)", params![z, x, y, data])
                    .expect("tile inserted");
            }
        }
    }
    drop(conn);

    let source = create_source(db.path(), "SELECT tile FROM tiles WHERE z = $z AND x = $x AND y = $y");

    // Create concurrent requests for different tiles
    let tasks = [
        TileCoord::new_unchecked(0, 0, 0),
        TileCoord::new_unchecked(1, 1, 1),
        TileCoord::new_unchecked(2, 2, 2),
        TileCoord::new_unchecked(2, 3, 0),
        TileCoord::new_unchecked(1, 0, 3),
    ];

    let results = join_all(tasks.iter().map(|&coord| {
        let source = source.clone();
        async move { source.get_tile(coord, None).await.expect("concurrent tile request") }
    }))
    .await;

    // Verify each returned tile matches expected content
    for (i, coord) in tasks.iter().enumerate() {
        let expected = format!("tile_z{}_x{}_y{}", coord.z(), coord.x(), coord.y());
        assert_eq!(results[i], expected.as_bytes(), "tile mismatch at coord {i}");
    }
}

#[derive(Debug)]
struct ScriptedSecrets(std::sync::Mutex<std::collections::VecDeque<Result<DuckDBSecret, String>>>);

impl DuckDBSecretProvider for ScriptedSecrets {
    fn secret(&self) -> Pin<Box<dyn Future<Output = Result<DuckDBSecret, String>> + Send + '_>> {
        let next = self
            .0
            .lock()
            .expect("an unpoisoned script")
            .pop_front()
            .expect("a scripted secret for every checkout");
        Box::pin(async move { next })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_pool_creates_a_secret_whose_values_contain_quotes() {
    let secret = DuckDBSecret::new("s3")
        .with_str("KEY_ID", "it's-a-key")
        .with_str("SECRET", "it's-a-secret")
        .with_str("REGION", "eu-'central'-1")
        .with_bool("USE_SSL", false);
    let pool = DuckDBPool::new_remote_geoparquet(
        POOL_ID.to_owned(),
        Url::parse("s3://bucket/points.parquet").expect("valid url"),
        Some(Arc::new(secret)),
        1,
        NonZeroUsize::new(1),
        None,
    )
    .expect("remote pool created");

    let created = pool
        .generate_tile(|conn| {
            conn.query_row(
                "SELECT secret_string FROM duckdb_secrets() WHERE name = 'martin'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_duckdb_error)
        })
        .await
        .expect("secret query succeeds");
    insta::assert_snapshot!(created, @"name=martin;type=s3;provider=config;serializable=true;scope=s3://,s3n://,s3a://;key_id=it's-a-key;region=eu-'central'-1;secret=redacted;use_ssl=false");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_pool_creates_the_secret_from_the_provider_on_first_checkout() {
    let secrets = ScriptedSecrets(std::sync::Mutex::new(
        [Ok(DuckDBSecret::new("s3")
            .with_str("KEY_ID", "first")
            .with_str("SECRET", "s"))]
        .into(),
    ));
    let pool = DuckDBPool::new_remote_geoparquet(
        POOL_ID.to_owned(),
        Url::parse("s3://bucket/points.parquet").expect("valid url"),
        Some(Arc::new(secrets)),
        1,
        NonZeroUsize::new(1),
        None,
    )
    .expect("remote pool created");

    let created = pool
        .generate_tile(|conn| {
            conn.query_row(
                "SELECT secret_string FROM duckdb_secrets() WHERE name = 'martin'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_duckdb_error)
        })
        .await
        .expect("secret query succeeds");
    insta::assert_snapshot!(created, @"name=martin;type=s3;provider=config;serializable=true;scope=s3://,s3n://,s3a://;key_id=first;secret=redacted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_pool_keeps_the_secret_when_the_provider_hands_out_the_same_one() {
    let secrets = ScriptedSecrets(std::sync::Mutex::new(
        [
            Ok(DuckDBSecret::new("s3")
                .with_str("KEY_ID", "first")
                .with_str("SECRET", "s")),
            Ok(DuckDBSecret::new("s3")
                .with_str("KEY_ID", "first")
                .with_str("SECRET", "s")),
        ]
        .into(),
    ));
    let pool = DuckDBPool::new_remote_geoparquet(
        POOL_ID.to_owned(),
        Url::parse("s3://bucket/points.parquet").expect("valid url"),
        Some(Arc::new(secrets)),
        1,
        NonZeroUsize::new(1),
        None,
    )
    .expect("remote pool created");

    pool.generate_tile(|_| Ok(())).await.expect("first checkout succeeds");

    let unchanged = pool
        .generate_tile(|conn| {
            conn.query_row(
                "SELECT secret_string FROM duckdb_secrets() WHERE name = 'martin'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_duckdb_error)
        })
        .await
        .expect("secret query succeeds");
    insta::assert_snapshot!(unchanged, @"name=martin;type=s3;provider=config;serializable=true;scope=s3://,s3n://,s3a://;key_id=first;secret=redacted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_pool_replaces_the_secret_when_the_provider_hands_out_a_new_one() {
    let secrets = ScriptedSecrets(std::sync::Mutex::new(
        [
            Ok(DuckDBSecret::new("s3")
                .with_str("KEY_ID", "first")
                .with_str("SECRET", "s")),
            Ok(DuckDBSecret::new("s3")
                .with_str("KEY_ID", "second")
                .with_str("SECRET", "s")),
        ]
        .into(),
    ));
    let pool = DuckDBPool::new_remote_geoparquet(
        POOL_ID.to_owned(),
        Url::parse("s3://bucket/points.parquet").expect("valid url"),
        Some(Arc::new(secrets)),
        1,
        NonZeroUsize::new(1),
        None,
    )
    .expect("remote pool created");

    pool.generate_tile(|_| Ok(())).await.expect("first checkout succeeds");

    let refreshed = pool
        .generate_tile(|conn| {
            conn.query_row(
                "SELECT secret_string FROM duckdb_secrets() WHERE name = 'martin'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_duckdb_error)
        })
        .await
        .expect("secret query succeeds");
    insta::assert_snapshot!(refreshed, @"name=martin;type=s3;provider=config;serializable=true;scope=s3://,s3n://,s3a://;key_id=second;secret=redacted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_pool_keeps_the_held_secret_when_the_provider_fails() {
    let secrets = ScriptedSecrets(std::sync::Mutex::new(
        [
            Ok(DuckDBSecret::new("s3")
                .with_str("KEY_ID", "first")
                .with_str("SECRET", "s")),
            Err("token endpoint unreachable".to_owned()),
        ]
        .into(),
    ));
    let pool = DuckDBPool::new_remote_geoparquet(
        POOL_ID.to_owned(),
        Url::parse("s3://bucket/points.parquet").expect("valid url"),
        Some(Arc::new(secrets)),
        1,
        NonZeroUsize::new(1),
        None,
    )
    .expect("remote pool created");

    pool.generate_tile(|_| Ok(())).await.expect("first checkout succeeds");

    let after_failure = pool
        .generate_tile(|conn| {
            conn.query_row(
                "SELECT secret_string FROM duckdb_secrets() WHERE name = 'martin'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_duckdb_error)
        })
        .await
        .expect("secret query succeeds");
    insta::assert_snapshot!(after_failure, @"name=martin;type=s3;provider=config;serializable=true;scope=s3://,s3n://,s3a://;key_id=first;secret=redacted");
}
