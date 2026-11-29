use std::path::PathBuf;

use itertools::Itertools as _;
use martin_tile_utils::{MAX_ZOOM, bbox_to_xyz};
use serde::{Deserialize, Serialize};
use sqlite_hashes::rusqlite::Connection;
use sqlx::{AssertSqlSafe, Connection as _, Executor as _, Row as _, SqliteConnection, query};
use tilejson::Bounds;
use tracing::{debug, info, trace, warn};

use crate::AggHashType::Verify;
use crate::IntegrityCheckType::Quick;
use crate::MbtType::{Cache, Flat, FlatWithHash, Normalized};
use crate::bindiff::{BinDiffDiffer, BinDiffPatcher, BinDiffer as _, PatchType, get_bsdiff_tbl_name};
use crate::errors::MbtResult;
use crate::mbtiles::PatchFileInfo;
use crate::patcher::check_base_hash;
use crate::queries::{detach_db, init_mbtiles_schema, is_empty_database};
use crate::{
    AGG_TILES_HASH, AGG_TILES_HASH_AFTER_APPLY, AGG_TILES_HASH_BEFORE_APPLY, AggHashType, CopyType, HASH_ALGORITHM,
    HashAlgorithm, MbtError, MbtType, MbtTypeCli, Mbtiles, NormalizedSchema, action_with_rusqlite, calc_agg_tiles_hash,
    create_tiles_with_hash_view, invert_y_value, reset_db_settings,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[strum(serialize_all = "kebab-case")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum CopyDuplicateMode {
    Override,
    Ignore,
    Abort,
}

impl CopyDuplicateMode {
    #[must_use]
    pub const fn to_sql(self) -> &'static str {
        match self {
            Self::Override => "OR REPLACE",
            Self::Ignore => "OR IGNORE",
            Self::Abort => "OR ABORT",
        }
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each bool is an independent CLI flag")]
pub struct MbtilesCopier {
    /// `MBTiles` file to read from
    pub src_file: PathBuf,
    /// `MBTiles` file to write to
    pub dst_file: PathBuf,
    /// Limit what gets copied
    pub copy: CopyType,
    /// Output format of the destination file, ignored if the file exists. If not specified, defaults to the type of source
    pub dst_type_cli: Option<MbtTypeCli>,
    /// Destination type with options
    pub dst_type: Option<MbtType>,
    /// Allow copying to existing files, and indicate what to do if a tile with the same Z/X/Y already exists
    pub on_duplicate: Option<CopyDuplicateMode>,
    /// Minimum zoom level to copy
    pub min_zoom: Option<u8>,
    /// Maximum zoom level to copy
    pub max_zoom: Option<u8>,
    /// List of zoom levels to copy
    pub zoom_levels: Vec<u8>,
    /// Bounding box to copy, in the format `min_lon,min_lat,max_lon,max_lat`. Can be used multiple times.
    pub bbox: Vec<Bounds>,
    /// Compare source file with this file, and only copy non-identical tiles to destination. Also specifies the type of patch to generate.
    pub diff_with_file: Option<(PathBuf, Option<PatchType>)>,
    /// Apply a patch file while copying src to dst.
    pub apply_patch: Option<PathBuf>,
    /// Skip generating a global hash for mbtiles validation. By default, `mbtiles` will compute `agg_tiles_hash` metadata value.
    pub skip_agg_tiles_hash: bool,
    /// Algorithm the destination hashes its tiles with. Defaults to the source file's, and to `md5` when the source records none.
    pub hash_algorithm: Option<HashAlgorithm>,
    /// Ignore some warnings and continue with the copying operation
    pub force: bool,
    /// Perform `agg_hash` validation on the original and destination files.
    pub validate: bool,
    /// Use `SQLite` `STRICT` tables when creating a new destination schema.
    pub strict: bool,
}

#[derive(Clone, Debug)]
struct MbtileCopierInt {
    src_mbt: Mbtiles,
    dst_mbt: Mbtiles,
    options: MbtilesCopier,
}

impl MbtilesCopier {
    #[hotpath::measure]
    pub async fn run(self) -> MbtResult<SqliteConnection> {
        Box::pin(MbtileCopierInt::new(self)?.run()).await
    }

    pub(crate) fn dst_type(&self) -> Option<MbtType> {
        self.dst_type.or_else(|| self.dst_type_cli.map(MbtType::from))
    }
}

impl MbtileCopierInt {
    pub fn new(options: MbtilesCopier) -> MbtResult<Self> {
        if options.apply_patch.is_some() && options.diff_with_file.is_some() {
            return Err(MbtError::CannotApplyPatchAndDiff);
        }
        // We may want to resolve the files to absolute paths here, but will need to avoid various non-file cases
        if options.src_file == options.dst_file {
            return Err(MbtError::SameSourceAndDestination(options.src_file));
        }
        if let Some((diff_file, _)) = &options.diff_with_file
            && options.src_file == *diff_file
        {
            return Err(MbtError::SameDiffAndSource(options.src_file));
        }
        if let Some((diff_file, _)) = &options.diff_with_file
            && options.dst_file == *diff_file
        {
            return Err(MbtError::SameDiffAndDestination(options.src_file));
        }
        if let Some(patch_file) = &options.apply_patch
            && options.src_file == *patch_file
        {
            return Err(MbtError::SamePatchAndSource(options.src_file));
        }
        if let Some(patch_file) = &options.apply_patch
            && options.dst_file == *patch_file
        {
            return Err(MbtError::SamePatchAndDestination(options.src_file));
        }

        Ok(Self {
            src_mbt: Mbtiles::new(&options.src_file)?,
            dst_mbt: Mbtiles::new(&options.dst_file)?,
            options,
        })
    }

    #[hotpath::measure]
    pub async fn run(self) -> MbtResult<SqliteConnection> {
        if let Some((diff_file, patch_type)) = &self.options.diff_with_file {
            let mbt = Mbtiles::new(diff_file)?;
            let patch_type = *patch_type;
            self.run_with_diff(mbt, patch_type).await
        } else if let Some(patch_file) = &self.options.apply_patch {
            let mbt = Mbtiles::new(patch_file)?;
            self.run_with_patch(mbt).await
        } else {
            self.run_simple().await
        }
    }

    #[hotpath::measure]
    async fn run_simple(self) -> MbtResult<SqliteConnection> {
        let mut conn = self.src_mbt.open_readonly().await?;
        let (src_type, _) = self.src_mbt.detect_type(&mut conn).await?;
        let src_algorithm = self.src_mbt.get_hash_algorithm(&mut conn).await?;
        conn.close().await?;

        conn = self.dst_mbt.open_or_new().await?;
        let is_empty_db = is_empty_database(&mut conn).await?;

        let on_duplicate = if let Some(on_duplicate) = self.options.on_duplicate {
            on_duplicate
        } else if is_empty_db {
            CopyDuplicateMode::Override
        } else {
            return Err(MbtError::DestinationFileExists(self.options.dst_file));
        };

        // A new file takes the requested algorithm or the source's, an existing file keeps its own
        let algorithm = if is_empty_db {
            self.options.hash_algorithm.unwrap_or(src_algorithm)
        } else {
            let destination = self.dst_mbt.get_hash_algorithm(&mut conn).await?;
            if let Some(requested) = self.options.hash_algorithm
                && requested != destination
            {
                return Err(MbtError::HashAlgorithmMismatch {
                    requested,
                    destination,
                    filepath: self.options.dst_file,
                });
            }
            destination
        };
        // Stored hashes are only forwarded when the destination keeps their algorithm
        let rehash = algorithm != src_algorithm;
        let hash_src_type = if rehash { Flat } else { src_type };

        self.src_mbt.attach_to(&mut conn, "sourceDb").await?;

        let dst_type = if is_empty_db {
            self.options.dst_type().unwrap_or(src_type)
        } else {
            self.validate_dst_type(self.dst_mbt.detect_writable_type(&mut conn).await?)?
        };

        info!(
            src.path = %self.src_mbt,
            src.type = %src_type,
            dst.path = %self.dst_mbt,
            dst.type = %dst_type,
            dst.new = is_empty_db,
            copy.type = %self.options.copy,
            "Copying mbtiles file"
        );

        if is_empty_db {
            self.init_schema(&mut conn, src_type, dst_type, algorithm).await?;
        }

        let map_algorithm = self.map_algorithm(hash_src_type, algorithm).await?;
        self.copy_with_rusqlite(
            &mut conn,
            on_duplicate,
            src_type,
            dst_type,
            map_algorithm,
            &get_select_from(hash_src_type, dst_type, algorithm),
            rehash,
        )
        .await?;

        if self.options.copy.copy_tiles() && !self.options.skip_agg_tiles_hash {
            self.dst_mbt.update_agg_tiles_hash(&mut conn).await?;
        }

        detach_db(&mut conn, "sourceDb").await?;

        Ok(conn)
    }

    /// Compare two files, and write their difference to the diff file
    #[hotpath::measure]
    async fn run_with_diff(self, dif_mbt: Mbtiles, patch_type: Option<PatchType>) -> MbtResult<SqliteConnection> {
        let mut dif_conn = dif_mbt.open_readonly().await?;
        let dif_info = dif_mbt.examine_diff(&mut dif_conn).await?;
        dif_mbt.assert_hashes(&dif_info, self.options.force)?;
        // after_apply must use the source's algorithm, since that's what the patched file keeps
        let mut src_conn = self.src_mbt.open_readonly().await?;
        let src_hash_algorithm = self.src_mbt.get_hash_algorithm(&mut src_conn).await?;
        src_conn.close().await?;
        let dif_hash_algorithm = dif_mbt.get_hash_algorithm(&mut dif_conn).await?;
        let dif_hash = if dif_hash_algorithm == src_hash_algorithm {
            dif_mbt
                .resolve_agg_tiles_hash(&mut dif_conn, self.options.validate)
                .await?
        } else {
            calc_agg_tiles_hash(&mut dif_conn, src_hash_algorithm).await?
        };
        dif_conn.close().await?;

        let src_info = self.validate_src_file().await?;
        let algorithm = self.src_algorithm().await?;

        let mut conn = self.dst_mbt.open_or_new().await?;
        if !is_empty_database(&mut conn).await? {
            return Err(MbtError::NonEmptyTargetFile(self.options.dst_file));
        }

        self.src_mbt.attach_to(&mut conn, "sourceDb").await?;
        dif_mbt.attach_to(&mut conn, "diffDb").await?;

        let dst_type = self.options.dst_type().unwrap_or(src_info.mbt_type);
        if dst_type == Cache {
            // The inner-join `tiles` view over NOT-NULL blobs cannot represent the
            // NULL "deleted tile" markers a diff file needs.
            return Err(MbtError::UnsupportedCopyOperation {
                reason: "a cache file cannot store a tile diff because tile deletion markers cannot be represented; use --dst-type flat, flat-with-hash, or normalized".to_owned(),
            });
        }
        if patch_type.is_some() && matches!(dst_type, Normalized { .. }) {
            return Err(MbtError::BinDiffRequiresFlatWithHash(dst_type));
        }

        info!(
            src.path = %self.src_mbt,
            src.type = %src_info.mbt_type,
            diff.path = %dif_mbt.filepath(),
            diff.type = %dif_info.mbt_type,
            dst.path = %self.dst_mbt.filepath(),
            dst.type = %dst_type,
            copy.type = %self.options.copy,
            patch.type = patch_type.map(tracing::field::display),
            "Comparing mbtiles files into a new diff file"
        );

        self.init_schema(&mut conn, src_info.mbt_type, dst_type, algorithm)
            .await?;
        self.copy_with_rusqlite(
            &mut conn,
            CopyDuplicateMode::Override,
            src_info.mbt_type,
            dst_type,
            self.map_algorithm(src_info.mbt_type, algorithm).await?,
            &get_select_from_with_diff(dif_info.mbt_type, dif_hash_algorithm, dst_type, patch_type, algorithm),
            false,
        )
        .await?;

        // Bindiff copying uses separate threads to read and write data, so we need
        // to open a separate connection to source+diff files to avoid locking issues
        detach_db(&mut conn, "diffDb").await?;
        detach_db(&mut conn, "sourceDb").await?;

        if let Some(patch_type) = patch_type {
            BinDiffDiffer::new(
                self.src_mbt.clone(),
                dif_mbt,
                dif_info.mbt_type,
                patch_type,
                self.options.strict,
            )
            .run(&mut conn, self.get_where_clause("srcTiles."))
            .await?;
        }

        if let Some(hash) = src_info.agg_tiles_hash {
            self.dst_mbt
                .set_metadata_value(&mut conn, AGG_TILES_HASH_BEFORE_APPLY, &hash)
                .await?;
        }
        self.dst_mbt
            .set_metadata_value(&mut conn, AGG_TILES_HASH_AFTER_APPLY, &dif_hash)
            .await?;

        // TODO: perhaps disable all except --copy all when using with diffs, or else is not making much sense
        if self.options.copy.copy_tiles() && !self.options.skip_agg_tiles_hash {
            self.dst_mbt.update_agg_tiles_hash(&mut conn).await?;
        }

        self.validate(&self.dst_mbt, &mut conn).await?;

        Ok(conn)
    }

    /// Apply a patch file to the source file and write the result to the destination file
    #[hotpath::measure]
    async fn run_with_patch(self, dif_mbt: Mbtiles) -> MbtResult<SqliteConnection> {
        let mut dif_conn = dif_mbt.open_readonly().await?;
        let dif_info = dif_mbt.examine_diff(&mut dif_conn).await?;
        self.validate(&dif_mbt, &mut dif_conn).await?;
        dif_mbt.validate_diff_info(&dif_info, self.options.force)?;
        dif_conn.close().await?;

        let src_info = self.validate_src_file().await?;
        let src_type = src_info.mbt_type;
        check_base_hash(
            &self.src_mbt,
            &dif_mbt,
            src_info.agg_tiles_hash,
            dif_info.agg_tiles_hash_before_apply.clone(),
            self.options.force,
        )?;
        let algorithm = self.src_algorithm().await?;
        let dst_type = self.options.dst_type().unwrap_or(src_type);
        if dst_type == Cache {
            // Patched results would silently drop the source's expires/etag metadata,
            // and the patch pipeline relies on hash columns the cache schema lacks.
            return Err(MbtError::UnsupportedCopyOperation {
                reason: "applying a patch into a cache file is not supported; use --dst-type flat, flat-with-hash, or normalized".to_owned(),
            });
        }
        if dif_info.patch_type.is_some() && matches!(dst_type, Normalized { .. }) {
            return Err(MbtError::BinDiffRequiresFlatWithHash(dst_type));
        }

        let mut conn = self.dst_mbt.open_or_new().await?;
        if !is_empty_database(&mut conn).await? {
            return Err(MbtError::NonEmptyTargetFile(self.options.dst_file));
        }

        self.src_mbt.attach_to(&mut conn, "sourceDb").await?;
        dif_mbt.attach_to(&mut conn, "diffDb").await?;

        info!(
            diff.path = %dif_mbt.filepath(),
            diff.type = %dif_info.mbt_type,
            src.path = %self.src_mbt,
            src.type = %src_type,
            dst.path = %self.dst_mbt.filepath(),
            dst.type = %dst_type,
            copy.type = %self.options.copy,
            patch.type = dif_info.patch_type.map(tracing::field::display),
            "Applying patch into a new file"
        );

        self.init_schema(&mut conn, src_type, dst_type, algorithm).await?;
        self.copy_with_rusqlite(
            &mut conn,
            CopyDuplicateMode::Override,
            src_type,
            dst_type,
            self.map_algorithm(src_type, algorithm).await?,
            &get_select_from_apply_patch(src_type, &dif_info, dst_type, algorithm),
            false,
        )
        .await?;

        detach_db(&mut conn, "diffDb").await?;
        detach_db(&mut conn, "sourceDb").await?;

        if let Some(patch_type) = dif_info.patch_type {
            BinDiffPatcher::new(self.src_mbt.clone(), dif_mbt.clone(), dst_type, patch_type, algorithm)
                .run(&mut conn, self.get_where_clause("srcTiles."))
                .await?;
        }

        // TODO: perhaps disable all except --copy all when using with diffs, or else is not making much sense
        if self.options.copy.copy_tiles() && !self.options.skip_agg_tiles_hash {
            self.dst_mbt.update_agg_tiles_hash(&mut conn).await?;
            if dif_info.patch_type.is_some_and(PatchType::is_gz) {
                info!(
                    "Skipping agg_tiles_hash_after_apply validation because re-gzip-ing could produce different tile data. Each bindiff-ed tile was still verified with a hash value"
                );
            } else {
                let new_hash = self.dst_mbt.get_agg_tiles_hash(&mut conn).await?;
                match (dif_info.agg_tiles_hash_after_apply, new_hash) {
                    (Some(expected), Some(actual)) if expected != actual => {
                        let err = MbtError::AggHashMismatchAfterApply {
                            patch_file: dif_mbt.filepath().to_owned(),
                            after_apply_hash: expected,
                            file: self.dst_mbt.filepath().to_owned(),
                            agg_hash: actual,
                        };
                        if !self.options.force {
                            return Err(err);
                        }
                        warn!("{err}");
                    }
                    _ => {}
                }
            }
        }

        let hash_type = if dif_info.patch_type.is_some_and(PatchType::is_gz) || self.options.skip_agg_tiles_hash {
            AggHashType::Off
        } else {
            Verify
        };

        if self.options.validate {
            self.dst_mbt.validate(&mut conn, Quick, hash_type).await?;
        }

        Ok(conn)
    }

    /// Validate the integrity of the mbtiles file if requested
    ///
    /// See [`Mbtiles::validate`] for the validations performed.
    async fn validate(&self, mbt: &Mbtiles, conn: &mut SqliteConnection) -> MbtResult<()> {
        if self.options.validate {
            mbt.validate(conn, Quick, Verify).await?;
        }
        Ok(())
    }

    async fn validate_src_file(&self) -> MbtResult<PatchFileInfo> {
        let mut src_conn = self.src_mbt.open_readonly().await?;
        let mut src_info = self.src_mbt.examine_diff(&mut src_conn).await?;
        if self.options.validate {
            // the agg hash is recomputed below, so a missing stored value is fine
            self.src_mbt.validate(&mut src_conn, Quick, AggHashType::Off).await?;
        }
        self.src_mbt.assert_hashes(&src_info, self.options.force)?;
        src_info.agg_tiles_hash = Some(
            self.src_mbt
                .resolve_agg_tiles_hash(&mut src_conn, self.options.validate)
                .await?,
        );
        src_conn.close().await?;

        Ok(src_info)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one call per copy path, a parameter struct would be built once each"
    )]
    async fn copy_with_rusqlite(
        &self,
        conn: &mut SqliteConnection,
        on_duplicate: CopyDuplicateMode,
        src_type: MbtType,
        dst_type: MbtType,
        map_algorithm: HashAlgorithm,
        select_from: &str,
        rehash: bool,
    ) -> Result<(), MbtError> {
        if self.options.copy.copy_tiles() {
            action_with_rusqlite(conn, |c| {
                self.copy_tiles(c, src_type, dst_type, on_duplicate, map_algorithm, select_from)
            })
            .await?;
        } else {
            debug!("Skipping copying tiles");
        }

        if self.options.copy.copy_metadata() {
            action_with_rusqlite(conn, |c| self.copy_metadata(c, on_duplicate, rehash)).await
        } else {
            debug!("Skipping copying metadata");
            Ok(())
        }
    }

    fn copy_metadata(
        &self,
        rusqlite_conn: &Connection,
        on_duplicate: CopyDuplicateMode,
        rehash: bool,
    ) -> Result<(), MbtError> {
        let on_dupl = on_duplicate.to_sql();
        let sql;

        // Insert all rows from diffDb.metadata if they do not exist or are different in sourceDb.metadata.
        // Also insert all names from sourceDb.metadata that do not exist in diffDb.metadata, with their value set to NULL.
        // Skip agg_tiles_hash because that requires special handling
        if self.options.diff_with_file.is_some() {
            // Include agg_tiles_hash value even if it is the same because we will still need it when applying the diff
            sql = format!(
                "
    INSERT {on_dupl} INTO metadata (name, value)
        SELECT name, value
        FROM (
            SELECT COALESCE(difMD.name, srcMD.name) as name
                 , difMD.value as value
            FROM sourceDb.metadata AS srcMD FULL JOIN diffDb.metadata AS difMD
                 ON srcMD.name = difMD.name
            WHERE srcMD.value != difMD.value OR srcMD.value ISNULL OR difMD.value ISNULL
        ) joinedMD
        WHERE name NOT IN ('{AGG_TILES_HASH}', '{AGG_TILES_HASH_BEFORE_APPLY}', '{AGG_TILES_HASH_AFTER_APPLY}', '{HASH_ALGORITHM}')"
            );
            debug!(sql = %sql, "Copying metadata, taking into account diff file");
        } else if self.options.apply_patch.is_some() {
            sql = format!(
                "
    INSERT {on_dupl} INTO metadata (name, value)
        SELECT name, value
        FROM (
            SELECT COALESCE(srcMD.name, difMD.name) as name
                 , COALESCE(difMD.value, srcMD.value) as value
            FROM sourceDb.metadata AS srcMD FULL JOIN diffDb.metadata AS difMD
                 ON srcMD.name = difMD.name
            WHERE difMD.name ISNULL OR difMD.value NOTNULL
        ) joinedMD
        WHERE name NOT IN ('{AGG_TILES_HASH}', '{AGG_TILES_HASH_BEFORE_APPLY}', '{AGG_TILES_HASH_AFTER_APPLY}')"
            );
            debug!(sql = %sql, "Copying metadata, and applying the diff file");
        } else {
            // The source's aggregate hash is meaningless under another algorithm
            let skipped = if rehash {
                format!("'{HASH_ALGORITHM}', '{AGG_TILES_HASH}'")
            } else {
                format!("'{HASH_ALGORITHM}'")
            };
            sql = format!(
                "
    INSERT {on_dupl} INTO metadata
        SELECT name, value FROM sourceDb.metadata
        WHERE name NOT IN ({skipped})"
            );
            debug!(sql = %sql, "Copying metadata");
        }
        rusqlite_conn.execute(&sql, [])?;
        Ok(())
    }

    fn copy_tiles(
        &self,
        rusqlite_conn: &Connection,
        src_type: MbtType,
        dst_type: MbtType,
        on_duplicate: CopyDuplicateMode,
        map_algorithm: HashAlgorithm,
        select_from: &str,
    ) -> Result<(), MbtError> {
        let on_dupl = on_duplicate.to_sql();
        let where_clause = self.get_where_clause("");
        let sql_cond = Self::get_on_duplicate_sql_cond(on_duplicate, dst_type);

        let sql = match dst_type {
            Flat => {
                format!(
                    "
    INSERT {on_dupl} INTO tiles
           (zoom_level, tile_column, tile_row, tile_data)
    {select_from} {where_clause} {sql_cond}"
                )
            }
            FlatWithHash => {
                format!(
                    "
    INSERT {on_dupl} INTO tiles_with_hash
           (zoom_level, tile_column, tile_row, tile_data, tile_hash)
    {select_from} {where_clause} {sql_cond}"
                )
            }
            Normalized {
                schema: NormalizedSchema::DedupId,
                ..
            } => {
                let create_tile_ids = NormalizedSchema::create_tile_ids_sql(map_algorithm);
                format!(
                    "
    {create_tile_ids}

    INSERT OR IGNORE INTO tile_ids
           (tile_hash)
    SELECT tile_hash
    FROM ({select_from} {where_clause});

    INSERT OR IGNORE INTO tiles_data
           (tile_data_id, tile_data)
    SELECT tile_data_id, tile_data
    FROM ({select_from} {where_clause}) JOIN tile_ids USING (tile_hash);

    INSERT {on_dupl} INTO tiles_shallow
           (zoom_level, tile_column, tile_row, tile_data_id)
    SELECT zoom_level, tile_column, tile_row, tile_data_id
    FROM ({select_from} {where_clause} {sql_cond}) JOIN tile_ids USING (tile_hash);"
                )
            }
            Normalized {
                schema: NormalizedSchema::Hash,
                ..
            } => {
                let sql = format!(
                    "
    INSERT OR IGNORE INTO images
           (tile_id, tile_data)
    SELECT tile_hash as tile_id, tile_data
    FROM ({select_from} {where_clause})"
                );
                debug!(dst.type = %dst_type, sql = %sql, "Copying tiles");
                rusqlite_conn.execute(&sql, [])?;

                format!(
                    "
    INSERT {on_dupl} INTO map
           (zoom_level, tile_column, tile_row, tile_id)
    SELECT zoom_level, tile_column, tile_row, tile_hash as tile_id
    FROM ({select_from} {where_clause} {sql_cond})"
                )
            }
            // A cache source keeps its per-tile fetched/expires/etag metadata; any other
            // source gets NULLs (unknown fetch time, never expires) so identical copy
            // runs stay byte-identical.
            Cache => {
                let src_select = if src_type == Cache {
                    format!(
                        "SELECT zoom_level, tile_column, tile_row, fetched, expires, etag, tile_data
                         FROM sourceDb.tile_cache WHERE TRUE {where_clause} {sql_cond}"
                    )
                } else {
                    format!(
                        "SELECT zoom_level, tile_column, tile_row, NULL AS fetched, NULL AS expires, NULL AS etag, tile_data
                         FROM ({select_from} {where_clause} {sql_cond})"
                    )
                };
                format!(
                    "
    INSERT {on_dupl} INTO tile_cache
           (zoom_level, tile_column, tile_row, fetched, expires, etag, tile_data)
    SELECT zoom_level, tile_column, tile_row, fetched, expires, etag, tile_data
    FROM ({src_select})"
                )
            }
        };

        debug!(dst.type = %dst_type, sql = %sql, "Copying tiles");
        rusqlite_conn.execute_batch(&sql)?;

        Ok(())
    }

    /// Check if the detected destination file type matches the one given by the options
    fn validate_dst_type(&self, dst_type: MbtType) -> MbtResult<MbtType> {
        if let Some(cli) = self.options.dst_type() {
            match (cli, dst_type) {
                (Flat, Flat)
                | (FlatWithHash, FlatWithHash)
                | (Normalized { .. }, Normalized { .. })
                | (Cache, Cache) => {}
                (cli, dst) => {
                    return Err(MbtError::MismatchedTargetType {
                        filepath: self.options.dst_file.clone(),
                        actual: dst,
                        desired: cli,
                    });
                }
            }
        }
        Ok(dst_type)
    }

    async fn init_schema(
        &self,
        conn: &mut SqliteConnection,
        src: MbtType,
        dst: MbtType,
        algorithm: HashAlgorithm,
    ) -> MbtResult<()> {
        if src == dst {
            reset_db_settings(conn).await?;
            debug!("Copying DB schema verbatim");
            // DB objects must be created in a specific order: tables, views, triggers, indexes.
            let sql_objects = conn
                .fetch_all(
                    "SELECT sql, tbl_name, type
                     FROM sourceDb.sqlite_schema
                     WHERE tbl_name IN ('metadata', 'tiles', 'map', 'images', 'tiles_with_hash', 'tiles_shallow', 'tiles_data', 'tile_cache')
                       AND type     IN ('table', 'view', 'trigger', 'index')
                     ORDER BY CASE
                         WHEN type = 'table' THEN 1
                         WHEN type = 'view' THEN 2
                         WHEN type = 'trigger' THEN 3
                         WHEN type = 'index' THEN 4
                         ELSE 5 END;",
                )
                .await?;

            for row in sql_objects {
                let obj_type = row.get::<&str, _>(2);
                let tbl_name = row.get::<&str, _>(1);
                debug!(sqlite.object.type = %obj_type, sqlite.object.name = %tbl_name, "Creating schema object");
                let Some(sql) = row.get::<Option<String>, _>(0) else {
                    continue;
                };
                let sql = if obj_type == "table" && self.options.strict && !sql.contains(" STRICT") {
                    let trimmed = sql.trim_end();
                    if let Some(stripped) = trimmed.strip_suffix(';') {
                        format!("{stripped} STRICT;")
                    } else {
                        format!("{trimmed} STRICT")
                    }
                } else {
                    sql
                };
                query(AssertSqlSafe(sql)).execute(&mut *conn).await?;
            }
            // a source without the unique tile index must not pass that on to the copy
            if self
                .dst_mbt
                .check_for_uniqueness_constraint(&mut *conn, dst)
                .await?
                .is_some()
            {
                let table = Mbtiles::tile_table(dst);
                // the copied schema may already use this name for a non-unique index
                let mut name = format!("{table}_unique_tile");
                while query("SELECT 1 FROM main.sqlite_schema WHERE name = ?")
                    .bind(&name)
                    .fetch_optional(&mut *conn)
                    .await?
                    .is_some()
                {
                    name.push('_');
                }
                let sql = format!("CREATE UNIQUE INDEX {name} ON {table} (zoom_level, tile_column, tile_row)");
                query(AssertSqlSafe(sql)).execute(&mut *conn).await?;
            }
            if dst.normalized_schema() == Some(NormalizedSchema::Hash) {
                // Some normalized mbtiles files might not have this view, so even if src == dst, it might not exist
                create_tiles_with_hash_view(&mut *conn).await?;
            }
        } else {
            init_mbtiles_schema(&mut *conn, dst, self.options.strict).await?;
        }
        self.dst_mbt
            .set_metadata_value(&mut *conn, HASH_ALGORITHM, algorithm.as_str())
            .await?;

        Ok(())
    }

    /// The algorithm a diff or patch is hashed with, from the option or else the source file.
    async fn src_algorithm(&self) -> MbtResult<HashAlgorithm> {
        let mut conn = self.src_mbt.open_readonly().await?;
        let algorithm = match self.options.hash_algorithm {
            Some(algorithm) => algorithm,
            None => self.src_mbt.get_hash_algorithm(&mut conn).await?,
        };
        conn.close().await?;
        Ok(algorithm)
    }

    /// The algorithm the `tile_hash` column read from the source is in, the source's own when it stores hashes, else the `algorithm` they are computed with.
    async fn map_algorithm(&self, src_type: MbtType, algorithm: HashAlgorithm) -> MbtResult<HashAlgorithm> {
        match src_type {
            FlatWithHash
            | Normalized {
                schema: NormalizedSchema::Hash,
                ..
            } => {
                let mut conn = self.src_mbt.open_readonly().await?;
                let stored = self.src_mbt.get_hash_algorithm(&mut conn).await?;
                conn.close().await?;
                Ok(stored)
            }
            Flat
            | Cache
            | Normalized {
                schema: NormalizedSchema::DedupId,
                ..
            } => Ok(algorithm),
        }
    }

    /// Returns WHERE condition SQL depending on the override and destination type
    fn get_on_duplicate_sql_cond(on_duplicate: CopyDuplicateMode, dst_type: MbtType) -> String {
        match on_duplicate {
            CopyDuplicateMode::Ignore | CopyDuplicateMode::Override => String::new(),
            CopyDuplicateMode::Abort => {
                let (main_table, tile_identifier) = match dst_type {
                    Flat
                    | Normalized {
                        schema: NormalizedSchema::DedupId,
                        ..
                    } => ("tiles", "tile_data"),
                    FlatWithHash => ("tiles_with_hash", "tile_data"),
                    Normalized { schema, .. } => (schema.map_table(), schema.tile_id_column()),
                    Cache => ("tile_cache", "tile_data"),
                };

                format!(
                    "AND NOT EXISTS (
                             SELECT 1
                             FROM {main_table}
                             WHERE
                                 {main_table}.zoom_level = sourceDb.{main_table}.zoom_level
                                 AND {main_table}.tile_column = sourceDb.{main_table}.tile_column
                                 AND {main_table}.tile_row = sourceDb.{main_table}.tile_row
                                 AND {main_table}.{tile_identifier} != sourceDb.{main_table}.{tile_identifier}
                         )"
                )
            }
        }
    }

    /// Format SQL WHERE clause and return it along with the query arguments.
    /// Note that there is no risk of SQL injection here, as the arguments are integers.
    fn get_where_clause(&self, prefix: &str) -> String {
        let mut sql = if !&self.options.zoom_levels.is_empty() {
            let zooms = self.options.zoom_levels.iter().join(",");
            format!(" AND {prefix}zoom_level IN ({zooms})")
        } else if let Some(min_zoom) = self.options.min_zoom {
            if let Some(max_zoom) = self.options.max_zoom {
                format!(" AND {prefix}zoom_level BETWEEN {min_zoom} AND {max_zoom}")
            } else {
                format!(" AND {prefix}zoom_level >= {min_zoom}")
            }
        } else if let Some(max_zoom) = self.options.max_zoom {
            format!(" AND {prefix}zoom_level <= {max_zoom}")
        } else {
            String::new()
        };

        if !self.options.bbox.is_empty() {
            sql.push_str(" AND (\n");
            for (idx, bbox) in self.options.bbox.iter().enumerate() {
                // Use maximum zoom value for easy filtering,
                // converting it on the fly to the actual zoom level
                let (min_x, min_y, max_x, max_y) = bbox_to_xyz(bbox.left, bbox.bottom, bbox.right, bbox.top, MAX_ZOOM);
                trace!(
                    bbox = %bbox,
                    tile.min_x = min_x,
                    tile.min_y = min_y,
                    tile.max_x = max_x,
                    tile.max_y = max_y,
                    tile.zoom = MAX_ZOOM,
                    "Converted bounding box to tile range"
                );
                let (min_y, max_y) = (invert_y_value(MAX_ZOOM, max_y), invert_y_value(MAX_ZOOM, min_y));

                if idx > 0 {
                    sql.push_str(" OR\n");
                }
                let filter = format!(
                    "(({prefix}tile_column * (1 << ({MAX_ZOOM} - {prefix}zoom_level))) BETWEEN {min_x} AND {max_x} \
                 AND ({prefix}tile_row * (1 << ({MAX_ZOOM} - {prefix}zoom_level))) BETWEEN {min_y} AND {max_y})\n"
                );
                sql.push_str(&filter);
            }
            sql.push(')');
        }

        sql
    }
}

fn get_select_from_apply_patch(
    src_type: MbtType,
    dif_info: &PatchFileInfo,
    dst_type: MbtType,
    algorithm: HashAlgorithm,
) -> String {
    fn query_for_dst(frm_db: &'static str, frm_type: MbtType, to_type: MbtType, algorithm: HashAlgorithm) -> String {
        match to_type {
            Flat => format!("{frm_db}.tiles"),
            FlatWithHash | Normalized { .. } => match frm_type {
                // A Cache or dedup-id source/patch file is read via its `tiles` view, like Flat
                Flat
                | Cache
                | Normalized {
                    schema: NormalizedSchema::DedupId,
                    ..
                } => {
                    let hash = algorithm.sql_hash("tile_data");
                    format!(
                        "
        (SELECT zoom_level, tile_column, tile_row, tile_data, {hash} AS tile_hash
         FROM {frm_db}.tiles)"
                    )
                }
                Normalized { hash_view: true, .. } | FlatWithHash => format!("{frm_db}.tiles_with_hash"),
                Normalized {
                    hash_view: false,
                    schema,
                } => format!("({})", schema.select_tiles_sql(frm_db, "tile_hash", "JOIN")),
            },
            // Rejected in run_with_patch/run_with_diff before any SQL is built
            Cache => unreachable!("a cache file cannot be a patch destination"),
        }
    }

    let tile_hash_expr = if dst_type == Flat {
        String::new()
    } else {
        fn get_tile_hash_expr(tbl: &str, typ: MbtType, algorithm: HashAlgorithm) -> String {
            match typ {
                Flat
                | Cache
                | Normalized {
                    schema: NormalizedSchema::DedupId,
                    ..
                } => {
                    let hash = algorithm.sql_hash(&format!("{tbl}.tile_data"));
                    format!("IIF({tbl}.tile_data ISNULL, NULL, {hash})")
                }
                FlatWithHash | Normalized { .. } => format!("upper({tbl}.tile_hash)"),
            }
        }

        format!(
            ", COALESCE({}, {}) as tile_hash",
            get_tile_hash_expr("difTiles", dif_info.mbt_type, algorithm),
            get_tile_hash_expr("srcTiles", src_type, algorithm)
        )
    };

    let src_tiles = query_for_dst("sourceDb", src_type, dst_type, algorithm);
    let diff_tiles = query_for_dst("diffDb", dif_info.mbt_type, dst_type, algorithm);

    let (bindiff_from, bindiff_cond) = if let Some(patch_type) = dif_info.patch_type {
        // do not copy any tiles that are in the patch table
        let tbl = get_bsdiff_tbl_name(patch_type);
        (
            format!(
                "
             LEFT JOIN diffDb.{tbl} AS bdTbl
               ON bdTbl.zoom_level = srcTiles.zoom_level
                 AND bdTbl.tile_column = srcTiles.tile_column
                 AND bdTbl.tile_row = srcTiles.tile_row"
            ),
            "AND bdTbl.patch_data ISNULL",
        )
    } else {
        (String::new(), "")
    };

    // Take dif tile_data if it is set, otherwise take the one from src
    // Skip tiles if src and dif both have a matching index, but the dif tile_data is NULL
    full_join_tiles(
        &format!(
            "COALESCE(srcTiles.zoom_level, difTiles.zoom_level) as zoom_level
             , COALESCE(srcTiles.tile_column, difTiles.tile_column) as tile_column
             , COALESCE(srcTiles.tile_row, difTiles.tile_row) as tile_row
             , COALESCE(difTiles.tile_data, srcTiles.tile_data) as tile_data
             {tile_hash_expr}"
        ),
        &src_tiles,
        &diff_tiles,
        &bindiff_from,
        &format!("(difTiles.zoom_level ISNULL OR difTiles.tile_data NOTNULL) {bindiff_cond}"),
    )
}

/// A row of NULLs for the side of [`full_join_tiles`] that has no tile at a coordinate.
const NULL_TILE_ROW: &str =
    "(SELECT NULL AS zoom_level, NULL AS tile_column, NULL AS tile_row, NULL AS tile_data, NULL AS tile_hash)";

/// Returns a `FULL JOIN` of `src` and `dif` on the tile coordinate, written as an inner join plus two anti-joins.
fn full_join_tiles(columns: &str, src: &str, dif: &str, extra_from: &str, cond: &str) -> String {
    let on = "srcTiles.zoom_level = difTiles.zoom_level
              AND srcTiles.tile_column = difTiles.tile_column
              AND srcTiles.tile_row = difTiles.tile_row";
    format!(
        "
        SELECT * FROM (
            SELECT {columns}
            FROM {src} AS srcTiles JOIN {dif} AS difTiles ON {on}
                 {extra_from}
            WHERE {cond}
            UNION ALL
            SELECT {columns}
            FROM {src} AS srcTiles LEFT JOIN {NULL_TILE_ROW} AS difTiles ON FALSE
                 {extra_from}
            WHERE NOT EXISTS (SELECT 1 FROM {dif} AS difTiles WHERE {on}) AND {cond}
            UNION ALL
            SELECT {columns}
            FROM {dif} AS difTiles LEFT JOIN {NULL_TILE_ROW} AS srcTiles ON FALSE
                 {extra_from}
            WHERE NOT EXISTS (SELECT 1 FROM {src} AS srcTiles WHERE {on}) AND {cond}
        )
        WHERE TRUE"
    )
}

fn get_select_from_with_diff(
    dif_type: MbtType,
    dif_algorithm: HashAlgorithm,
    dst_type: MbtType,
    patch_type: Option<PatchType>,
    algorithm: HashAlgorithm,
) -> String {
    let tile_hash_expr: String = match (dst_type, dif_type) {
        (Flat, _) => String::new(),
        // stored hashes are only reusable when they're in the diff's algorithm
        (
            _,
            FlatWithHash
            | Normalized {
                schema: NormalizedSchema::Hash,
                ..
            },
        ) if dif_algorithm == algorithm => ", COALESCE(upper(difTiles.tile_hash), '') as tile_hash".to_owned(),
        _ => {
            let hash = algorithm.sql_hash("difTiles.tile_data");
            format!(", COALESCE({hash}, '') as tile_hash")
        }
    };

    let diff_tiles: String = match (dst_type, dif_type) {
        (
            _,
            Flat
            | Cache
            | Normalized {
                schema: NormalizedSchema::DedupId,
                ..
            },
        ) => "diffDb.tiles".to_owned(),
        (_, Normalized { hash_view: true, .. } | FlatWithHash) => "diffDb.tiles_with_hash".to_owned(),
        (
            _,
            Normalized {
                hash_view: false,
                schema,
            },
        ) => format!("({})", schema.select_tiles_sql("diffDb", "tile_hash", "JOIN")),
    };

    let sql_cond = if patch_type.is_some() {
        ""
    } else {
        "OR srcTiles.tile_data != difTiles.tile_data"
    };
    full_join_tiles(
        &format!(
            "COALESCE(srcTiles.zoom_level, difTiles.zoom_level) as zoom_level
             , COALESCE(srcTiles.tile_column, difTiles.tile_column) as tile_column
             , COALESCE(srcTiles.tile_row, difTiles.tile_row) as tile_row
             , difTiles.tile_data as tile_data
             {tile_hash_expr}"
        ),
        "sourceDb.tiles",
        &diff_tiles,
        "",
        &format!("(srcTiles.tile_data ISNULL OR difTiles.tile_data ISNULL {sql_cond})"),
    )
}

fn get_select_from(src_type: MbtType, dst_type: MbtType, algorithm: HashAlgorithm) -> String {
    // Flat and Cache destinations need no hash column because they both sore directly
    if dst_type == Flat || dst_type == Cache {
        "SELECT zoom_level, tile_column, tile_row, tile_data FROM sourceDb.tiles WHERE TRUE".to_owned()
    } else {
        match src_type {
            // Cache and dedup-id sources store no hashes, so like Flat they are read via the
            // `tiles` view with hashes computed on the fly
            Flat
            | Cache
            | Normalized {
                schema: NormalizedSchema::DedupId,
                ..
            } => {
                let hash = algorithm.sql_hash("tile_data");
                format!(
                    "
        SELECT zoom_level, tile_column, tile_row, tile_data, {hash} as tile_hash
        FROM sourceDb.tiles
        WHERE TRUE"
                )
            }
            FlatWithHash => "
        SELECT zoom_level, tile_column, tile_row, tile_data, upper(tile_hash) AS tile_hash
        FROM sourceDb.tiles_with_hash
        WHERE TRUE"
                .to_owned(),
            Normalized { schema, .. } => {
                let (map, img, id) = (schema.map_table(), schema.content_table(), schema.tile_id_column());
                format!(
                    "
        SELECT zoom_level, tile_column, tile_row, tile_data, upper({map}.{id}) AS tile_hash
        FROM sourceDb.{map} JOIN sourceDb.{img}
          ON sourceDb.{map}.{id} = sourceDb.{img}.{id}
        WHERE TRUE"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use insta::assert_snapshot;
    use rstest::rstest;
    use sqlx::{Decode, Sqlite, SqliteConnection, Type};

    use super::*;
    use crate::PatchType::BinDiffRaw;
    use crate::metadata::temp_named_mbtiles;

    const FLAT: Option<MbtTypeCli> = Some(MbtTypeCli::Flat);
    const FLAT_WITH_HASH: Option<MbtTypeCli> = Some(MbtTypeCli::FlatWithHash);
    const NORM_CLI: Option<MbtTypeCli> = Some(MbtTypeCli::Normalized);
    const NORM_WITH_VIEW: MbtType = Normalized {
        hash_view: true,
        schema: NormalizedSchema::Hash,
    };
    const NORM_WITHOUT_VIEW: MbtType = Normalized {
        hash_view: false,
        schema: NormalizedSchema::Hash,
    };
    const DEDUP_ID: MbtType = Normalized {
        hash_view: false,
        schema: NormalizedSchema::DedupId,
    };

    async fn get_one<T>(conn: &mut SqliteConnection, sql: &str) -> T
    where
        for<'r> T: Decode<'r, Sqlite> + Type<Sqlite>,
    {
        query(AssertSqlSafe(sql)).fetch_one(conn).await.unwrap().get::<T, _>(0)
    }

    async fn verify_copy_all(
        src_filepath: PathBuf,
        script: &str,
        dst_filepath: PathBuf,
        dst_type_cli: Option<MbtTypeCli>,
        expected_dst_type: MbtType,
    ) {
        let mbt = Mbtiles::new(&src_filepath).unwrap();
        let mut conn = mbt.open().await.unwrap();
        sqlx::raw_sql(AssertSqlSafe(script)).execute(&mut conn).await.unwrap();

        let opt = MbtilesCopier {
            src_file: src_filepath.clone(),
            dst_file: dst_filepath.clone(),
            dst_type_cli,
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        Mbtiles::new(src_filepath)
            .unwrap()
            .attach_to(&mut dst_conn, "testSrcDb")
            .await
            .unwrap();

        assert_eq!(
            Mbtiles::new(dst_filepath)
                .unwrap()
                .detect_type(&mut dst_conn)
                .await
                .unwrap()
                .0,
            expected_dst_type
        );

        assert!(
            dst_conn
                .fetch_optional("SELECT * FROM testSrcDb.tiles EXCEPT SELECT * FROM tiles")
                .await
                .unwrap()
                .is_none()
        );
    }

    async fn verify_copy_with_zoom_filter(opt: MbtilesCopier, expected_zoom_levels: u8) {
        let mut dst_conn = opt.run().await.unwrap();

        assert_eq!(
            get_one::<u8>(&mut dst_conn, "SELECT COUNT(DISTINCT zoom_level) FROM tiles;").await,
            expected_zoom_levels
        );
    }

    async fn get_table_sql(conn: &mut SqliteConnection, table: &str) -> String {
        query!("SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?", table)
            .fetch_one(conn)
            .await
            .unwrap()
            .sql
            .unwrap()
    }

    #[actix_rt::test]
    async fn copy_flat_tables() {
        let src = PathBuf::from("file:src_copy_flat_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let dst = PathBuf::from("file:copy_flat_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, None, Flat).await;
    }

    #[actix_rt::test]
    async fn copy_flat_from_flat_with_hash_tables() {
        let src = PathBuf::from("file:src_copy_flat_from_flat_with_hash_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/zoomed_world_cities.sql");
        let dst = PathBuf::from("file:copy_flat_from_flat_with_hash_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, FLAT, Flat).await;
    }

    #[actix_rt::test]
    async fn copy_flat_from_normalized_tables() {
        let src = PathBuf::from("file:src_copy_flat_from_norm_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/geography-class-png.sql");
        let dst = PathBuf::from("file:copy_flat_from_normalized_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, FLAT, Flat).await;
    }

    #[actix_rt::test]
    async fn copy_flat_with_hash_tables() {
        let src = PathBuf::from("file:src_copy_flat_with_hash_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/zoomed_world_cities.sql");
        let dst = PathBuf::from("file:copy_flat_with_hash_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, None, FlatWithHash).await;
    }

    #[actix_rt::test]
    async fn copy_flat_with_hash_from_flat_tables() {
        let src = PathBuf::from("file:src_copy_flat_with_hash_from_flat_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let dst = PathBuf::from("file:copy_flat_with_hash_from_flat_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, FLAT_WITH_HASH, FlatWithHash).await;
    }

    #[actix_rt::test]
    async fn copy_flat_with_hash_from_normalized_tables() {
        let src = PathBuf::from("file:src_copy_flat_with_hash_from_norm_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/geography-class-png.sql");
        let dst = PathBuf::from("file:copy_flat_with_hash_from_normalized_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, FLAT_WITH_HASH, FlatWithHash).await;
    }

    #[actix_rt::test]
    async fn copy_normalized_tables() {
        let src = PathBuf::from("file:src_norm_tables_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/geography-class-png.sql");
        let dst = PathBuf::from("file:copy_normalized_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, None, NORM_WITH_VIEW).await;
    }

    #[actix_rt::test]
    async fn copy_dedup_id_tables() {
        let src = PathBuf::from("file:src_dedup_id_tables_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/normalized-dedup-id.sql");
        let dst = PathBuf::from("file:copy_dedup_id_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, None, DEDUP_ID).await;
    }

    #[actix_rt::test]
    async fn copy_normalized_from_flat_tables() {
        let src = PathBuf::from("file:src_norm_from_flat_tables_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let dst = PathBuf::from("file:copy_normalized_from_flat_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, NORM_CLI, DEDUP_ID).await;
    }

    #[actix_rt::test]
    async fn copy_normalized_from_flat_with_hash_tables() {
        let src = PathBuf::from("file:src_norm_from_flat_with_hash_mem_db?mode=memory&cache=shared");
        let script = include_str!("../../../tests/fixtures/mbtiles/zoomed_world_cities.sql");
        let dst = PathBuf::from("file:copy_normalized_from_flat_with_hash_tables_mem_db?mode=memory&cache=shared");
        verify_copy_all(src, script, dst, NORM_CLI, DEDUP_ID).await;
    }

    #[rstest]
    #[case::flat_with_hash("flat_with_hash", FlatWithHash)]
    #[case::normalized("normalized", NORM_WITH_VIEW)]
    #[actix_rt::test]
    async fn copy_from_dedup_id_stores_valid_tile_hashes(#[case] name: &str, #[case] dst_type: MbtType) {
        let script = include_str!("../../../tests/fixtures/mbtiles/normalized-dedup-id.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles(&format!("src_copy_from_dedup_id_{name}_mem"), script).await;
        let dst_file = PathBuf::from(format!(
            "file:copy_from_dedup_id_{name}_mem_db?mode=memory&cache=shared"
        ));

        let opt = MbtilesCopier {
            src_file,
            dst_file: dst_file.clone(),
            dst_type: Some(dst_type),
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        Mbtiles::new(dst_file)
            .unwrap()
            .check_each_tile_hash(&mut dst_conn)
            .await
            .unwrap();
    }

    #[rstest]
    #[case::from_flat(
        "flat",
        include_str!("../../../tests/fixtures/mbtiles/world_cities.sql"),
        8,
        4
    )]
    #[case::from_dedup_id(
        "dedup_id",
        include_str!("../../../tests/fixtures/mbtiles/normalized-dedup-id.sql"),
        5,
        5
    )]
    #[actix_rt::test]
    async fn copy_to_dedup_id_stores_each_distinct_tile_once(
        #[case] name: &str,
        #[case] script: &str,
        #[case] tiles: i32,
        #[case] distinct_tiles: i32,
    ) {
        let (src_mbt, _conn, src_file) = temp_named_mbtiles(&format!("src_copy_to_dedup_id_{name}_mem"), script).await;
        let dst_file = PathBuf::from(format!("file:copy_to_dedup_id_{name}_mem_db?mode=memory&cache=shared"));

        let opt = MbtilesCopier {
            src_file,
            dst_file: dst_file.clone(),
            dst_type: Some(DEDUP_ID),
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        assert_eq!(
            Mbtiles::new(dst_file)
                .unwrap()
                .detect_type(&mut dst_conn)
                .await
                .unwrap()
                .0,
            DEDUP_ID
        );
        src_mbt.attach_to(&mut dst_conn, "testSrcDb").await.unwrap();
        assert!(
            dst_conn
                .fetch_optional("SELECT * FROM testSrcDb.tiles EXCEPT SELECT * FROM tiles")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            get_one::<i32>(&mut dst_conn, "SELECT COUNT(*) FROM tiles_shallow;").await,
            tiles
        );
        assert_eq!(
            get_one::<i32>(&mut dst_conn, "SELECT COUNT(*) FROM tiles_data;").await,
            distinct_tiles
        );
    }

    #[actix_rt::test]
    async fn copy_to_dedup_id_numbers_new_tiles_after_a_repeated_blob() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (src_mbt, _conn, src_file) = temp_named_mbtiles("src_copy_after_a_repeated_blob_mem", script).await;

        let script = format!(
            "{}
             INSERT INTO tiles_data VALUES(6,X'ffd8ffffFFD9');
             INSERT INTO tiles_shallow VALUES(2,0,0,6);",
            include_str!("../../../tests/fixtures/mbtiles/normalized-dedup-id.sql")
        );
        let (_mbt, _conn, dst_file) = temp_named_mbtiles("dst_copy_after_a_repeated_blob_mem", &script).await;

        let opt = MbtilesCopier {
            src_file,
            dst_file,
            on_duplicate: Some(CopyDuplicateMode::Override),
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        src_mbt.attach_to(&mut dst_conn, "testSrcDb").await.unwrap();
        assert!(
            dst_conn
                .fetch_optional("SELECT * FROM testSrcDb.tiles EXCEPT SELECT * FROM tiles")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_rt::test]
    async fn copy_with_hash_into_existing_dedup_id_stores_each_blob_once() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, flat_file) =
            temp_named_mbtiles("flat_copy_with_hash_into_existing_dedup_id_mem_db", script).await;
        let with_hash_file =
            PathBuf::from("file:with_hash_copy_with_hash_into_existing_dedup_id_mem_db?mode=memory&cache=shared");
        let _with_hash_conn = MbtilesCopier {
            src_file: flat_file.clone(),
            dst_file: with_hash_file.clone(),
            dst_type: Some(FlatWithHash),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();
        let dst_file = PathBuf::from("file:copy_with_hash_into_existing_dedup_id_mem_db?mode=memory&cache=shared");
        let _dst_conn = MbtilesCopier {
            src_file: flat_file,
            dst_file: dst_file.clone(),
            dst_type: Some(DEDUP_ID),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        let mut dst_conn = MbtilesCopier {
            src_file: with_hash_file,
            dst_file,
            on_duplicate: Some(CopyDuplicateMode::Override),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        assert_eq!(
            get_one::<i32>(&mut dst_conn, "SELECT COUNT(*) FROM tiles_data;").await,
            4
        );
    }

    #[actix_rt::test]
    async fn diff_and_patch_from_dedup_id_store_valid_tile_hashes() {
        let script = include_str!("../../../tests/fixtures/mbtiles/normalized-dedup-id.sql");
        let (_mbt, _conn, v1_file) = temp_named_mbtiles("v1_diff_and_patch_from_dedup_id_mem", script).await;
        let script = format!("{script}\nUPDATE tiles_data SET tile_data = X'0102' WHERE tile_data_id = 1;");
        let (_mbt, _conn, v2_file) = temp_named_mbtiles("v2_diff_and_patch_from_dedup_id_mem", &script).await;

        let diff_file = PathBuf::from("file:diff_diff_and_patch_from_dedup_id_mem_db?mode=memory&cache=shared");
        let mut diff_conn = MbtilesCopier {
            src_file: v1_file.clone(),
            dst_file: diff_file.clone(),
            dst_type: Some(NORM_WITHOUT_VIEW),
            diff_with_file: Some((v2_file, None)),
            force: true,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();
        let diff_mbt = Mbtiles::new(&diff_file).unwrap();
        assert_eq!(
            diff_mbt.detect_type(&mut diff_conn).await.unwrap(),
            (NORM_WITHOUT_VIEW, vec![])
        );
        diff_mbt.check_each_tile_hash(&mut diff_conn).await.unwrap();

        let patched_file = PathBuf::from("file:patched_diff_and_patch_from_dedup_id_mem_db?mode=memory&cache=shared");
        let mut patched_conn = MbtilesCopier {
            src_file: v1_file,
            dst_file: patched_file.clone(),
            dst_type: Some(NORM_WITHOUT_VIEW),
            apply_patch: Some(diff_file),
            force: true,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();
        let patched_mbt = Mbtiles::new(patched_file).unwrap();
        assert_eq!(
            patched_mbt.detect_type(&mut patched_conn).await.unwrap(),
            (NORM_WITHOUT_VIEW, vec![])
        );
        patched_mbt.check_each_tile_hash(&mut patched_conn).await.unwrap();
    }

    #[actix_rt::test]
    async fn copy_with_min_max_zoom() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_copy_with_min_max_zoom_mem", script).await;

        let opt = MbtilesCopier {
            src_file,
            dst_file: PathBuf::from("file:copy_with_min_max_zoom_mem_db?mode=memory&cache=shared"),
            min_zoom: Some(2),
            max_zoom: Some(4),
            ..Default::default()
        };
        verify_copy_with_zoom_filter(opt, 3).await;
    }

    #[actix_rt::test]
    async fn copy_with_zoom_levels() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_ccopy_with_zoom_levels_mem", script).await;

        let opt = MbtilesCopier {
            src_file,
            dst_file: PathBuf::from("file:copy_with_zoom_levels_mem_db?mode=memory&cache=shared"),
            min_zoom: Some(2),
            max_zoom: Some(4),
            zoom_levels: vec![1, 6],
            ..Default::default()
        };
        verify_copy_with_zoom_filter(opt, 2).await;
    }

    #[actix_rt::test]
    async fn copy_same_type_uses_strict_tables_when_requested() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_copy_strict_same_type_mem_db", script).await;
        let dst_file = PathBuf::from("file:copy_strict_same_type_mem_db?mode=memory&cache=shared");

        let mut dst_conn = MbtilesCopier {
            src_file,
            dst_file,
            strict: true,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        assert_snapshot!(
            get_table_sql(&mut dst_conn, "metadata").await,
            @"CREATE TABLE metadata (name text, value text) STRICT"
        );
        assert_snapshot!(
            get_table_sql(&mut dst_conn, "tiles").await,
            @"CREATE TABLE tiles (zoom_level integer, tile_column integer, tile_row integer, tile_data blob) STRICT"
        );
    }

    #[actix_rt::test]
    async fn copy_same_type_keeps_non_strict_tables_by_default() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_copy_default_non_strict_mem_db", script).await;
        let dst_file = PathBuf::from("file:copy_default_non_strict_mem_db?mode=memory&cache=shared");

        let mut dst_conn = MbtilesCopier {
            src_file,
            dst_file,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        assert_snapshot!(
            get_table_sql(&mut dst_conn, "metadata").await,
            @"CREATE TABLE metadata (name text, value text)"
        );
        assert_snapshot!(
            get_table_sql(&mut dst_conn, "tiles").await,
            @"CREATE TABLE tiles (zoom_level integer, tile_column integer, tile_row integer, tile_data blob)"
        );
    }

    #[actix_rt::test]
    async fn diff_with_bindiff_uses_strict_patch_tables_when_requested() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_diff_strict_bindiff_mem_db", script).await;

        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities_modified.sql");
        let (_mbt, _conn, diff_file) = temp_named_mbtiles("diff_strict_bindiff_mem_db", script).await;

        let dst_file = PathBuf::from("file:strict_bindiff_patch_mem_db?mode=memory&cache=shared");

        let mut dst_conn = MbtilesCopier {
            src_file,
            dst_file,
            diff_with_file: Some((diff_file, Some(BinDiffRaw))),
            force: true,
            strict: true,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        assert_snapshot!(
            get_table_sql(&mut dst_conn, "metadata").await,
            @"CREATE TABLE metadata (name text, value text) STRICT"
        );
        assert_snapshot!(
            get_table_sql(&mut dst_conn, "tiles").await,
            @"CREATE TABLE tiles (zoom_level integer, tile_column integer, tile_row integer, tile_data blob) STRICT"
        );
        assert_snapshot!(
            get_table_sql(&mut dst_conn, "bsdiffraw").await,
            @"
        CREATE TABLE bsdiffraw (
                     zoom_level integer NOT NULL,
                     tile_column integer NOT NULL,
                     tile_row integer NOT NULL,
                     patch_data blob NOT NULL,
                     tile_xxh3_64_hash integer NOT NULL,
                     PRIMARY KEY(zoom_level, tile_column, tile_row)) STRICT
        "
        );
    }

    #[actix_rt::test]
    async fn copy_with_diff_with_file() {
        let script = include_str!("../../../tests/fixtures/mbtiles/geography-class-jpg.sql");
        let (_mbt, _conn, src) = temp_named_mbtiles("src_copy_with_diff_with_file_mem_db", script).await;
        let dst = PathBuf::from("file:copy_with_diff_with_file_mem_db?mode=memory&cache=shared");

        let script = include_str!("../../../tests/fixtures/mbtiles/geography-class-jpg-modified.sql");
        let (_mbt, _conn, diff_file) = temp_named_mbtiles("diff_copy_with_diff_with_file_mem_db", script).await;

        let opt = MbtilesCopier {
            src_file: src.clone(),
            dst_file: dst.clone(),
            diff_with_file: Some((diff_file.clone(), None)),
            force: true,
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        assert!(
            dst_conn
                .fetch_optional("SELECT 1 FROM sqlite_schema WHERE name = 'tiles';")
                .await
                .unwrap()
                .is_some()
        );

        assert_eq!(get_one::<i32>(&mut dst_conn, "SELECT COUNT(*) FROM map;").await, 3);

        assert!(
            get_one::<Option<i32>>(
                &mut dst_conn,
                "SELECT * FROM tiles WHERE zoom_level = 2 AND tile_row = 2 AND tile_column = 2;"
            )
            .await
            .is_some()
        );

        assert!(
            get_one::<Option<i32>>(
                &mut dst_conn,
                "SELECT * FROM tiles WHERE zoom_level = 1 AND tile_row = 1 AND tile_column = 1;"
            )
            .await
            .is_some()
        );

        assert!(
            get_one::<Option<i32>>(
                &mut dst_conn,
                "SELECT * FROM map WHERE zoom_level = 0 AND tile_row = 0 AND tile_column = 0;",
            )
            .await
            .is_some()
        );
    }

    #[actix_rt::test]
    async fn copy_to_existing_abort_mode() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities_modified.sql");
        let (_mbt, _conn, src) = temp_named_mbtiles("src_copy_to_existing_abort_mode_mem_db", script).await;

        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, dst) = temp_named_mbtiles("dst_copy_to_existing_abort_mode_mem_db", script).await;

        let opt = MbtilesCopier {
            src_file: src.clone(),
            dst_file: dst.clone(),
            on_duplicate: Some(CopyDuplicateMode::Abort),
            ..Default::default()
        };

        assert_matches!(opt.run().await.unwrap_err(), MbtError::RusqliteError(..));
    }

    #[actix_rt::test]
    async fn copy_from_source_without_unique_index() {
        let script = include_str!("../../../tests/fixtures/mbtiles/webp-no-primary.sql");
        let (_mbt, _conn, src) = temp_named_mbtiles("src_copy_without_unique_index_mem_db", script).await;

        let mut dst_conn = MbtilesCopier {
            src_file: src,
            dst_file: PathBuf::from("file:dst_copy_without_unique_index_mem_db?mode=memory&cache=shared"),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        assert_eq!(get_one::<i64>(&mut dst_conn, "SELECT COUNT(*) FROM tiles").await, 1);
        let dst = Mbtiles::new("file:dst_copy_without_unique_index_mem_db?mode=memory&cache=shared").unwrap();
        assert_eq!(dst.detect_type(&mut dst_conn).await.unwrap(), (Flat, vec![]));
    }

    #[actix_rt::test]
    async fn copy_from_source_with_a_non_unique_index_named_like_ours() {
        let script = format!(
            "{}\nCREATE INDEX tiles_unique_tile ON tiles (zoom_level, tile_column, tile_row);",
            include_str!("../../../tests/fixtures/mbtiles/webp-no-primary.sql")
        );
        let (_mbt, _conn, src) = temp_named_mbtiles("src_copy_index_name_taken_mem_db", &script).await;

        let mut dst_conn = MbtilesCopier {
            src_file: src,
            dst_file: PathBuf::from("file:dst_copy_index_name_taken_mem_db?mode=memory&cache=shared"),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        let dst = Mbtiles::new("file:dst_copy_index_name_taken_mem_db?mode=memory&cache=shared").unwrap();
        assert_eq!(dst.detect_type(&mut dst_conn).await.unwrap(), (Flat, vec![]));
    }

    #[actix_rt::test]
    async fn copy_into_destination_without_unique_index_fails() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, src) = temp_named_mbtiles("src_copy_into_no_unique_index_mem_db", script).await;

        let script = include_str!("../../../tests/fixtures/mbtiles/webp-no-primary.sql");
        let (_mbt, _conn, dst) = temp_named_mbtiles("dst_copy_into_no_unique_index_mem_db", script).await;

        let opt = MbtilesCopier {
            src_file: src,
            dst_file: dst,
            on_duplicate: Some(CopyDuplicateMode::Override),
            ..Default::default()
        };

        assert_matches!(opt.run().await.unwrap_err(), MbtError::NoUniquenessConstraint(_));
    }

    #[rstest]
    #[case::same_type_as_the_source("flat", None)]
    #[case::dedup_id("dedup_id", Some(DEDUP_ID))]
    #[actix_rt::test]
    async fn copy_to_existing_override_mode(#[case] name: &str, #[case] dst_type: Option<MbtType>) {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities_modified.sql");
        let (_mbt, _conn, src_file) =
            temp_named_mbtiles(&format!("src_copy_to_existing_override_mode_{name}_mem_db"), script).await;

        // Copy the dst file to an in-memory DB
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, dst_file) =
            temp_named_mbtiles(&format!("dst_copy_to_existing_override_mode_{name}_mem_db"), script).await;

        let dst = PathBuf::from(format!(
            "file:copy_to_existing_override_mode_{name}_mem_db?mode=memory&cache=shared"
        ));

        let _dst_conn = MbtilesCopier {
            src_file: dst_file.clone(),
            dst_file: dst.clone(),
            dst_type,
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        let opt = MbtilesCopier {
            src_file: src_file.clone(),
            dst_file: dst.clone(),
            on_duplicate: Some(CopyDuplicateMode::Override),
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        // Verify the tiles in the destination file is a superset of the tiles in the source file
        Mbtiles::new(src_file)
            .unwrap()
            .attach_to(&mut dst_conn, "testOtherDb")
            .await
            .unwrap();
        assert!(
            dst_conn
                .fetch_optional("SELECT * FROM testOtherDb.tiles EXCEPT SELECT * FROM tiles;")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_rt::test]
    async fn copy_to_existing_ignore_mode() {
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities_modified.sql");
        let (_mbt, _conn, src_file) = temp_named_mbtiles("src_copy_to_existing_ignore_mode_mem", script).await;

        // Copy the dst file to an in-memory DB
        let script = include_str!("../../../tests/fixtures/mbtiles/world_cities.sql");
        let (_mbt, _conn, dst_file) = temp_named_mbtiles("dst_copy_to_existing_ignore_mode_mem_db", script).await;

        let dst = PathBuf::from("file:copy_to_existing_ignore_mode_mem_db?mode=memory&cache=shared");

        let _dst_conn = MbtilesCopier {
            src_file: dst_file.clone(),
            dst_file: dst.clone(),
            ..Default::default()
        }
        .run()
        .await
        .unwrap();

        let opt = MbtilesCopier {
            src_file: src_file.clone(),
            dst_file: dst.clone(),
            on_duplicate: Some(CopyDuplicateMode::Ignore),
            ..Default::default()
        };
        let mut dst_conn = opt.run().await.unwrap();

        // Verify the tiles in the destination file are the same as those in the source file except for those with duplicate (zoom_level, tile_column, tile_row)
        Mbtiles::new(src_file)
            .unwrap()
            .attach_to(&mut dst_conn, "testSrcDb")
            .await
            .unwrap();
        Mbtiles::new(dst_file)
            .unwrap()
            .attach_to(&mut dst_conn, "testOriginalDb")
            .await
            .unwrap();

        // Create a temporary table with all the tiles in the original database and
        // all the tiles in the source database except for those that conflict with tiles in the original database
        dst_conn.execute(
            "CREATE TEMP TABLE expected_tiles AS
                   SELECT COALESCE(t1.zoom_level, t2.zoom_level) as zoom_level,
                          COALESCE(t1.tile_column, t2.zoom_level) as tile_column,
                          COALESCE(t1.tile_row, t2.tile_row) as tile_row,
                          COALESCE(t1.tile_data, t2.tile_data) as tile_data
                   FROM testOriginalDb.tiles as t1
                   FULL OUTER JOIN testSrcDb.tiles as t2
                       ON t1.zoom_level = t2.zoom_level AND t1.tile_column = t2.tile_column AND t1.tile_row = t2.tile_row")
            .await.unwrap();

        let missing_tiles = query(
            "
            SELECT *
            FROM expected_tiles
            EXCEPT
            SELECT *
            FROM tiles
            ",
        )
        .fetch_optional(&mut dst_conn)
        .await
        .unwrap();
        assert!(missing_tiles.is_none(), "entries in expected_tiles are in tiles");

        let extra_tiles = query(
            "
                    SELECT *
                    FROM tiles
                    EXCEPT
                    SELECT *
                    FROM expected_tiles
                    ",
        )
        .fetch_optional(&mut dst_conn)
        .await
        .unwrap();
        assert!(extra_tiles.is_none(), "entries in tiles are in expected_tiles");
    }
}
