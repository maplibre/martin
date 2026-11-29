use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use flume::{Receiver, Sender, bounded};
use futures::TryStreamExt as _;
use martin_tile_utils::{TileCoord, decode_brotli, decode_gzip, encode_brotli, encode_gzip};
use serde::{Deserialize, Serialize};
use sqlite_compressions::{BsdiffRawDiffer, Differ as _};
use sqlx::{AssertSqlSafe, Executor as _, Row as _, SqliteConnection, SqliteExecutor, query};
use tracing::{debug, error, info};
use xxhash_rust::xxh3::xxh3_64;

use crate::MbtType::{Cache, Flat, FlatWithHash, Normalized};
use crate::{HashAlgorithm, MbtError, MbtResult, MbtType, Mbtiles};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[strum(serialize_all = "kebab-case")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum PatchTypeCli {
    /// Patch file will contain the entire tile if it is different from the source
    #[default]
    Whole,
    /// Use bin-diff to store only the bytes changed between two versions of each tile. Treats content as gzipped blobs, decoding them before diffing.
    BinDiffGz,
    /// Use bin-diff to store only the bytes changed between two versions of each tile. Treats content as blobs without any special encoding.
    BinDiffRaw,
    /// Compress each new tile with zstd, using the gzip-decoded old tile as the prefix to match against.
    ZstdGz,
    /// Compress each new tile with zstd, using the old tile blob as the prefix to match against.
    ZstdRaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum PatchType {
    /// Use bin-diff to store only the bytes changed between two versions of each tile. Treats content as gzipped blobs, decoding them before diffing.
    BinDiffGz,
    /// Use bin-diff to store only the bytes changed between two versions of each tile. Treats content as blobs without any special encoding.
    BinDiffRaw,
    /// Compress each new tile with zstd, using the gzip-decoded old tile as the prefix to match against.
    ZstdGz,
    /// Compress each new tile with zstd, using the old tile blob as the prefix to match against.
    ZstdRaw,
}

impl PatchType {
    /// Whether tiles are gzip-decoded before diffing and re-encoded after patching.
    #[must_use]
    pub const fn is_gz(self) -> bool {
        matches!(self, Self::BinDiffGz | Self::ZstdGz)
    }

    /// Creates the patch bytes that turn `old` into `new`.
    fn diff(self, old: &[u8], new: &[u8]) -> MbtResult<Vec<u8>> {
        match self {
            Self::BinDiffGz | Self::BinDiffRaw => {
                let data = BsdiffRawDiffer::diff(old, new).expect("BinDiff failure");
                Ok(encode_brotli(&data)?)
            }
            Self::ZstdGz | Self::ZstdRaw => Ok(zstd_prefix_diff(old, new)?),
        }
    }

    /// Rebuilds the new tile from `old` and the patch bytes.
    fn patch(self, old: &[u8], patch: &[u8]) -> MbtResult<Vec<u8>> {
        match self {
            Self::BinDiffGz | Self::BinDiffRaw => {
                let patch = decode_brotli(patch)?;
                Ok(BsdiffRawDiffer::patch(old, &patch)?)
            }
            Self::ZstdGz | Self::ZstdRaw => Ok(zstd_prefix_patch(old, patch)?),
        }
    }
}

/// Compresses `new` with `old` as the zstd prefix, so unchanged runs become back-references into `old`.
fn zstd_prefix_diff(old: &[u8], new: &[u8]) -> std::io::Result<Vec<u8>> {
    if new.len() > MAX_TILE_SIZE {
        return Err(tile_too_large(new.len() as u64));
    }
    let mut compressor = zstd::bulk::Compressor::new(3)?;
    compressor.include_contentsize(true)?;
    let ctx = compressor.context_mut();
    ctx.set_parameter(zstd::zstd_safe::CParameter::EnableLongDistanceMatching(true))
        .map_err(zstd_err)?;
    ctx.set_parameter(zstd::zstd_safe::CParameter::WindowLog(window_log(
        old.len() + new.len(),
    )))
    .map_err(zstd_err)?;
    ctx.ref_prefix(old).map_err(zstd_err)?;
    compressor.compress(new)
}

/// Decompresses a [`zstd_prefix_diff`] patch with the same `old` prefix.
fn zstd_prefix_patch(old: &[u8], patch: &[u8]) -> std::io::Result<Vec<u8>> {
    let size = zstd::zstd_safe::get_frame_content_size(patch)
        .ok()
        .flatten()
        .ok_or_else(|| std::io::Error::other("zstd patch has no content size"))?;
    let size = usize::try_from(size)
        .ok()
        .filter(|&len| len <= MAX_TILE_SIZE)
        .ok_or_else(|| tile_too_large(size))?;
    let mut new = Vec::new();
    new.try_reserve_exact(size).map_err(std::io::Error::other)?;
    let mut ctx = zstd::zstd_safe::DCtx::create();
    ctx.set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(MAX_WINDOW_LOG))
        .map_err(zstd_err)?;
    ctx.ref_prefix(old).map_err(zstd_err)?;
    ctx.decompress(&mut new, patch).map_err(zstd_err)?;
    Ok(new)
}

/// Largest window the patcher accepts, 128 MiB, far above any tile.
const MAX_WINDOW_LOG: u32 = 27;

/// Largest tile the zstd patch types diff or rebuild, the same 128 MiB as the window.
const MAX_TILE_SIZE: usize = 1 << MAX_WINDOW_LOG;

/// Error for a tile above [`MAX_TILE_SIZE`], so a malformed patch cannot force a huge allocation.
fn tile_too_large(size: u64) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("zstd patch tile of {size} bytes is above the {MAX_TILE_SIZE} byte limit"),
    )
}

/// Smallest window covering both tiles, so every byte of the prefix stays reachable.
fn window_log(len: usize) -> u32 {
    len.max(1 << 10).bit_width().min(MAX_WINDOW_LOG)
}

/// Converts a zstd error code into an I/O error.
fn zstd_err(code: usize) -> std::io::Error {
    std::io::Error::other(zstd::zstd_safe::get_error_name(code))
}

impl From<PatchTypeCli> for Option<PatchType> {
    fn from(cli: PatchTypeCli) -> Self {
        match cli {
            PatchTypeCli::Whole => None,
            PatchTypeCli::BinDiffGz => Some(PatchType::BinDiffGz),
            PatchTypeCli::BinDiffRaw => Some(PatchType::BinDiffRaw),
            PatchTypeCli::ZstdGz => Some(PatchType::ZstdGz),
            PatchTypeCli::ZstdRaw => Some(PatchType::ZstdRaw),
        }
    }
}

pub trait BinDiffer<S: Send + 'static, T: Send + 'static>: Sized + Send + Sync + 'static {
    fn query(&self, sql_where: String, tx_wrk: Sender<S>) -> impl Future<Output = MbtResult<()>> + Send;

    fn process(&self, value: S) -> MbtResult<T>;

    fn before_insert(&self, conn: &mut SqliteConnection) -> impl Future<Output = MbtResult<()>> + Send;

    fn insert(&self, value: T, conn: &mut SqliteConnection) -> impl Future<Output = MbtResult<()>> + Send;

    async fn run(self, conn: &mut SqliteConnection, sql_where: String) -> MbtResult<()> {
        let patcher = Arc::new(self);
        let has_errors = Arc::new(AtomicBool::new(false));
        let (tx_wrk, rx_wrk) = bounded(num_cpus::get() * 3);
        let (tx_ins, rx_ins) = bounded::<T>(num_cpus::get() * 3);

        {
            let has_errors = Arc::clone(&has_errors);
            let patcher = Arc::clone(&patcher);
            tokio::spawn(async move {
                if let Err(e) = patcher.query(sql_where, tx_wrk).await {
                    error!(error = %e, "Failed to query bindiff data");
                    has_errors.store(true, Relaxed);
                }
            });
        }

        start_processor_threads(Arc::clone(&patcher), rx_wrk, tx_ins, Arc::clone(&has_errors));
        recv_and_insert(patcher, conn, rx_ins).await?;

        if has_errors.load(Relaxed) {
            Err(MbtError::BindiffError)
        } else {
            Ok(())
        }
    }
}

async fn recv_and_insert<S: Send + 'static, T: Send + 'static, P: BinDiffer<S, T>>(
    patcher: Arc<P>,
    conn: &mut SqliteConnection,
    rx_ins: Receiver<T>,
) -> MbtResult<()> {
    patcher.before_insert(conn).await?;
    conn.execute("BEGIN").await?;
    let mut inserted = 0;
    let mut last_report_ts = Instant::now();
    while let Ok(res) = rx_ins.recv_async().await {
        patcher.insert(res, conn).await?;
        inserted += 1;
        if inserted % 100 == 0 {
            conn.execute("COMMIT").await?;
            if last_report_ts.elapsed().as_secs() >= 10 {
                info!(bindiff.inserted = inserted, "Processed bindiff tiles");
                last_report_ts = Instant::now();
            }
            conn.execute("BEGIN").await?;
        }
    }
    conn.execute("COMMIT").await?;
    info!(bindiff.inserted = inserted, "Finished processing bindiff tiles");

    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Both tx and rcv must be consumed, or it will run forever"
)]
fn start_processor_threads<S: Send + 'static, T: Send + 'static, P: BinDiffer<S, T>>(
    patcher: Arc<P>,
    rx_wrk: Receiver<S>,
    tx_ins: Sender<T>,
    has_errors: Arc<AtomicBool>,
) {
    let cpus = num_cpus::get();
    info!(bindiff.cpus = cpus, "Processing bindiff patches");
    (0..cpus).for_each(|_| {
        let rx_wrk = rx_wrk.clone();
        let tx_ins = tx_ins.clone();
        let has_errors = Arc::clone(&has_errors);
        let patcher = Arc::clone(&patcher);
        tokio::spawn(async move {
            while let Ok(wrk) = rx_wrk.recv_async().await {
                if match patcher.process(wrk) {
                    Ok(res) => tx_ins.send_async(res).await.is_err(),
                    Err(e) => {
                        error!(error = %e, "Failed to process bindiff data");
                        true
                    }
                } {
                    has_errors.store(true, Relaxed);
                }
                // also stop processing if another processor stopped
                if has_errors.load(Relaxed) {
                    break;
                }
            }
        });
    });
}

pub struct DifferBefore {
    coord: TileCoord,
    old_tile_data: Vec<u8>,
    new_tile_data: Vec<u8>,
}

pub struct DifferAfter {
    coord: TileCoord,
    data: Vec<u8>,
    new_tile_hash: u64,
}

pub struct BinDiffDiffer {
    src_mbt: Mbtiles,
    dif_mbt: Mbtiles,
    dif_type: MbtType,
    patch_type: PatchType,
    strict: bool,
    insert_sql: String,
}

impl BinDiffDiffer {
    pub fn new(src_mbt: Mbtiles, dif_mbt: Mbtiles, dif_type: MbtType, patch_type: PatchType, strict: bool) -> Self {
        let insert_sql = format!(
            "INSERT INTO {}(zoom_level, tile_column, tile_row, patch_data, tile_xxh3_64_hash) VALUES (?, ?, ?, ?, ?)",
            get_bsdiff_tbl_name(patch_type)
        );
        Self {
            src_mbt,
            dif_mbt,
            dif_type,
            patch_type,
            strict,
            insert_sql,
        }
    }
}

impl BinDiffer<DifferBefore, DifferAfter> for BinDiffDiffer {
    async fn query(&self, sql_where: String, tx_wrk: Sender<DifferBefore>) -> MbtResult<()> {
        let diff_tiles: String = match self.dif_type {
            // A Cache diff file is read via its `tiles` view, like Flat
            Flat | Cache => "diffDb.tiles".to_owned(),
            FlatWithHash | Normalized { hash_view: true, .. } => "diffDb.tiles_with_hash".to_owned(),
            Normalized {
                schema,
                hash_view: false,
            } => format!("({})", schema.select_tiles_sql("diffDb", "tile_hash", "JOIN")),
        };

        let sql = format!(
            "
        SELECT srcTiles.zoom_level
             , srcTiles.tile_column
             , srcTiles.tile_row
             , srcTiles.tile_data old_tile_data
             , difTiles.tile_data new_tile_data
        FROM tiles AS srcTiles JOIN {diff_tiles} AS difTiles
             ON srcTiles.zoom_level = difTiles.zoom_level
               AND srcTiles.tile_column = difTiles.tile_column
               AND srcTiles.tile_row = difTiles.tile_row
        WHERE srcTiles.tile_data != difTiles.tile_data {sql_where}"
        );

        let mut conn = self.src_mbt.open_readonly().await?;
        self.dif_mbt.attach_to(&mut conn, "diffDb").await?;
        debug!(sql = %sql, "Querying source data");
        let mut rows = query(AssertSqlSafe(sql)).fetch(&mut conn);

        while let Some(row) = rows.try_next().await? {
            let work = DifferBefore {
                coord: TileCoord::new_unchecked(row.get(0), row.get(1), row.get(2)),
                old_tile_data: row.get(3),
                new_tile_data: row.get(4),
            };
            if tx_wrk.send_async(work).await.is_err() {
                break; // the receiver has been dropped
            }
        }

        Ok(())
    }

    fn process(&self, value: DifferBefore) -> MbtResult<DifferAfter> {
        let mut old_tile = value.old_tile_data;
        let mut new_tile = value.new_tile_data;
        if self.patch_type.is_gz() {
            old_tile = decode_gzip(&old_tile).inspect_err(|e| {
                error!(tile.coord = ?value.coord, error = %e, "Unable to gzip-decode source tile");
            })?;
            new_tile = decode_gzip(&new_tile).inspect_err(|e| {
                error!(tile.coord = ?value.coord, error = %e, "Unable to gzip-decode diff tile");
            })?;
        }
        let new_tile_hash = xxh3_64(&new_tile);
        let data = self.patch_type.diff(&old_tile, &new_tile)?;

        Ok(DifferAfter {
            coord: value.coord,
            data,
            new_tile_hash,
        })
    }

    async fn before_insert(&self, conn: &mut SqliteConnection) -> MbtResult<()> {
        create_bsdiffraw_tables(conn, self.patch_type, self.strict).await
    }

    async fn insert(&self, value: DifferAfter, conn: &mut SqliteConnection) -> MbtResult<()> {
        #[expect(
            clippy::cast_possible_wrap,
            reason = "the hash wrapping does not change the invariants and sqlite does not support u64"
        )]
        query(AssertSqlSafe(self.insert_sql.clone()))
            .bind(value.coord.z())
            .bind(value.coord.x())
            .bind(value.coord.y())
            .bind(value.data)
            .bind(value.new_tile_hash as i64)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}

pub struct ApplierBefore {
    coord: TileCoord,
    old_tile: Vec<u8>,
    patch_data: Vec<u8>,
    uncompressed_tile_hash: u64,
}

pub struct ApplierAfter {
    coord: TileCoord,
    new_tile: Vec<u8>,
    new_tile_hash: String,
}

pub struct BinDiffPatcher {
    src_mbt: Mbtiles,
    dif_mbt: Mbtiles,
    dst_type: MbtType,
    patch_type: PatchType,
    algorithm: HashAlgorithm,
}

impl BinDiffPatcher {
    pub const fn new(
        src_mbt: Mbtiles,
        dif_mbt: Mbtiles,
        dst_type: MbtType,
        patch_type: PatchType,
        algorithm: HashAlgorithm,
    ) -> Self {
        Self {
            src_mbt,
            dif_mbt,
            dst_type,
            patch_type,
            algorithm,
        }
    }
}

impl BinDiffer<ApplierBefore, ApplierAfter> for BinDiffPatcher {
    async fn query(&self, sql_where: String, tx_wrk: Sender<ApplierBefore>) -> MbtResult<()> {
        let tbl = get_bsdiff_tbl_name(self.patch_type);
        let sql = format!(
            "
        SELECT srcTiles.zoom_level
             , srcTiles.tile_column
             , srcTiles.tile_row
             , srcTiles.tile_data
             , patch_data
             , tile_xxh3_64_hash
        FROM tiles AS srcTiles JOIN diffDb.{tbl} AS difTiles
             ON srcTiles.zoom_level = difTiles.zoom_level
               AND srcTiles.tile_column = difTiles.tile_column
               AND srcTiles.tile_row = difTiles.tile_row
        WHERE TRUE {sql_where}"
        );

        let mut conn = self.src_mbt.open_readonly().await?;
        self.dif_mbt.attach_to(&mut conn, "diffDb").await?;
        debug!(sqlite.table = %tbl, sql = %sql, "Querying bindiff table");
        let mut rows = query(AssertSqlSafe(sql)).fetch(&mut conn);

        while let Some(row) = rows.try_next().await? {
            let work = ApplierBefore {
                coord: TileCoord::new_unchecked(row.get(0), row.get(1), row.get(2)),
                old_tile: row.get(3),
                patch_data: row.get(4),
                #[expect(clippy::cast_sign_loss, reason = "SQLite stores the u64 hash as an i64")]
                uncompressed_tile_hash: row.get::<i64, _>(5) as u64,
            };
            if tx_wrk.send_async(work).await.is_err() {
                break; // the receiver has been dropped
            }
        }

        Ok(())
    }

    fn process(&self, value: ApplierBefore) -> MbtResult<ApplierAfter> {
        let old_tile = if self.patch_type.is_gz() {
            decode_gzip(&value.old_tile).inspect_err(|e| {
                error!(tile.coord = ?value.coord, error = %e, "Unable to gzip-decode source tile");
            })?
        } else {
            value.old_tile
        };

        let mut new_tile = self
            .patch_type
            .patch(&old_tile, &value.patch_data)
            .inspect_err(|e| error!(tile.coord = ?value.coord, error = %e, "Unable to patch tile"))?;

        // Verify the hash of the patched tile is what we expect
        let new_tile_hash = xxh3_64(&new_tile);
        if new_tile_hash != value.uncompressed_tile_hash {
            return Err(MbtError::BinDiffIncorrectTileHash {
                tile: value.coord.to_string(),
                expected: value.uncompressed_tile_hash.to_string(),
                computed: new_tile_hash.to_string(),
            });
        }

        if self.patch_type.is_gz() {
            new_tile = encode_gzip(&new_tile)?;
        }

        Ok(ApplierAfter {
            coord: value.coord,
            new_tile_hash: if self.dst_type == FlatWithHash {
                self.algorithm.hash(&new_tile)
            } else {
                String::default() // This is a fast noop, no memory alloc is performed
            },
            new_tile,
        })
    }

    fn before_insert(&self, _conn: &mut SqliteConnection) -> impl Future<Output = MbtResult<()>> + Send {
        std::future::ready(Ok(()))
    }

    async fn insert(&self, value: ApplierAfter, conn: &mut SqliteConnection) -> MbtResult<()> {
        let mut q = query(
            match self.dst_type {
                Flat =>"INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?, ?, ?, ?)",
                FlatWithHash => "INSERT INTO tiles_with_hash (zoom_level, tile_column, tile_row, tile_data, tile_hash) VALUES (?, ?, ?, ?, ?)",
                v @ (Normalized { .. } | Cache) => return Err(MbtError::BinDiffRequiresFlatWithHash(v)),
            })
        .bind(value.coord.z())
        .bind(value.coord.x())
        .bind(value.coord.y())
        .bind(value.new_tile);

        if self.dst_type == FlatWithHash {
            q = q.bind(value.new_tile_hash);
        }

        q.execute(&mut *conn).await?;
        Ok(())
    }
}

#[must_use]
pub const fn get_bsdiff_tbl_name(patch_type: PatchType) -> &'static str {
    match patch_type {
        PatchType::BinDiffRaw => "bsdiffraw",
        PatchType::BinDiffGz => "bsdiffrawgz",
        PatchType::ZstdRaw => "zstdpatchraw",
        PatchType::ZstdGz => "zstdpatchgz",
    }
}

pub async fn create_bsdiffraw_tables<T>(conn: &mut T, patch_type: PatchType, strict: bool) -> MbtResult<()>
where
    for<'e> &'e mut T: SqliteExecutor<'e>,
{
    let tbl = get_bsdiff_tbl_name(patch_type);
    debug!(sqlite.table = %tbl, "Creating bin-diff table if needed");
    let s = if strict { " STRICT" } else { "" };
    let sql = format!(
        "CREATE TABLE IF NOT EXISTS {tbl} (
             zoom_level integer NOT NULL,
             tile_column integer NOT NULL,
             tile_row integer NOT NULL,
             patch_data blob NOT NULL,
             tile_xxh3_64_hash integer NOT NULL,
             PRIMARY KEY(zoom_level, tile_column, tile_row)){s};"
    );

    conn.execute(AssertSqlSafe(sql)).await?;
    Ok(())
}

/// Check if `MBTiles` has a table or a view named `bsdiffraw` or `bsdiffrawgz` with needed fields,
/// and return the corresponding patch type. If missing, return `PatchType::Whole`
pub async fn get_patch_type<T>(conn: &mut T) -> MbtResult<Option<PatchType>>
where
    for<'e> &'e mut T: SqliteExecutor<'e>,
{
    for (tbl, pt) in [
        ("bsdiffraw", PatchType::BinDiffRaw),
        ("bsdiffrawgz", PatchType::BinDiffGz),
        ("zstdpatchraw", PatchType::ZstdRaw),
        ("zstdpatchgz", PatchType::ZstdGz),
    ] {
        //  'bsdiffraw' or 'bsdiffrawgz' table or view columns and their types are as expected:
        //  5 columns (zoom_level, tile_column, tile_row, patch_data, tile_xxh3_64_hash).
        //  The order is not important
        let sql = format!(
            "SELECT (
           SELECT COUNT(*) = 5
           FROM pragma_table_info('{tbl}')
           WHERE ((name = 'zoom_level' AND type LIKE '%INT%')
               OR (name = 'tile_column' AND type LIKE '%INT%')
               OR (name = 'tile_row' AND type LIKE '%INT%')
               OR (name = 'patch_data' AND type = 'BLOB')
               OR (name = 'tile_xxh3_64_hash' AND type LIKE '%INT%'))
           --
       ) as is_valid;"
        );

        if query(AssertSqlSafe(sql))
            .fetch_one(&mut *conn)
            .await?
            .get::<Option<i32>, _>(0)
            .unwrap_or_default()
            == 1
        {
            return Ok(Some(pt));
        }
    }

    Ok(None)
}
