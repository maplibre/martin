//! Bulk copying of tiles from any configured source into an `MBTiles` file: `martin cp`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fmt::{Debug, Formatter};
use std::future::Future;
use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use actix_http::error::ParseError;
use actix_http::test::TestRequest;
use actix_web::http::header::{ACCEPT_ENCODING, AcceptEncoding, Header as _};
use futures::TryStreamExt as _;
use futures::future::{Either, select as select_future};
use futures::stream::{self, StreamExt as _};
use hotpath::wrap::tokio::sync::mpsc::{Receiver, Sender};
#[cfg(feature = "postgres")]
use martin_core::tiles::MartinCoreError;
use martin_core::tiles::mbtiles::MbtilesError;
#[cfg(feature = "postgres")]
use martin_core::tiles::postgres::ActiveQueryRegistry;
#[cfg(feature = "postgres")]
use martin_core::tiles::postgres::PostgresError::{BadTileGeometry, UnsupportedPropertyType};
use martin_tile_utils::{Format, TileCoord, TileData, TileGrid, TileInfo, TileRect, append_rect, bbox_to_xyz};
use mbtiles::UpdateZoomType::GrowOnly;
use mbtiles::sqlx::SqliteConnection;
use mbtiles::{
    AGG_TILES_HASH, CopyDuplicateMode, MbtError, MbtType, MbtTypeCli, Mbtiles, MbtilesBulkWriter, TileDedup,
    check_metadata_edit, init_mbtiles_schema, is_empty_database, parse_key_value,
};
use tilejson::Bounds;
use tokio::runtime::Handle;
use tokio::sync::mpsc::channel;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::StartupError;
#[cfg(feature = "postgres")]
use crate::config::args::PostgresArgs;
use crate::config::args::{Args, ArgsError, ExtraArgs, MetaArgs, SrvArgs};
use crate::config::file::reload::TileReloaders;
use crate::config::file::{Config, ServerState, read_config};
use crate::config::primitives::IdResolver;
use crate::config::primitives::env::OsEnv;
use crate::logging::LogFormat;
use crate::logging::progress::TileCopyProgress;
use crate::source::SourceEntry;
use crate::srv::{AcceptedFormats, DynTileSource, RESERVED_KEYWORDS, TileError, TileRequestHeaders, merge_tilejson};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SAVE_EVERY: Duration = Duration::from_mins(1);
const PROGRESS_REPORT_AFTER: u64 = 100;
const PROGRESS_REPORT_EVERY: Duration = Duration::from_secs(2);
#[derive(clap::Args, Debug, PartialEq)]
#[command(
    about = "Bulk copy tiles from any Martin-supported sources into an mbtiles file",
    after_help = "Use RUST_LOG environment variable to control logging level, e.g. RUST_LOG=debug or RUST_LOG=martin=debug.\nUse RUST_LOG_FORMAT environment variable to control output format: json, full, compact (default), bare or pretty. With RUST_LOG_FORMAT=json, configuration error diagnostics are also emitted as structured JSON for editor tooling and log aggregation.\nSee https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html for more information."
)]
pub struct CopierArgs {
    #[command(flatten)]
    pub copy: CopyArgs,
    #[command(flatten)]
    pub meta: MetaArgs,
    #[cfg(feature = "postgres")]
    #[command(flatten)]
    pub pg: Option<PostgresArgs>,
}

#[serde_with::serde_as]
#[derive(clap::Args, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct CopyArgs {
    /// How to produce the tiles. `auto` picks one, and for now always picks `tile`.
    #[arg(long, value_enum, default_value_t = CopyMode::Auto)]
    pub mode: CopyMode,
    /// Name of the source to copy from. Not required if there is only one source.
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(
        feature = "postgres",
        doc = "In bulk mode, a comma-separated list of table sources, all of them by default."
    )]
    #[arg(short, long)]
    pub source: Option<String>,
    /// Path to the mbtiles file to copy to.
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(
        feature = "postgres",
        doc = "In bulk mode, an `.mbtiles` file that is new or empty, or a new `.pmtiles` archive."
    )]
    #[arg(short, long)]
    pub output_file: PathBuf,
    /// Output format of the new destination file. Ignored if the file exists. [DEFAULT: normalized]
    #[arg(long = "mbtiles-type", alias = "dst-type", value_name = "SCHEMA", value_enum)]
    pub mbt_type: Option<MbtTypeCli>,
    /// Optional query parameter (in URL query format) for the sources that support it (e.g. Postgres functions).
    #[arg(long)]
    pub url_query: Option<String>,
    /// Optional accepted encoding parameter as if the browser sent it in the HTTP request.
    ///
    /// If set to multiple values like `gzip,br`, the first encoding is used,
    /// or re-encode if the tile is already encoded and that encoding is not listed.
    /// Use `identity` to disable compression. Ignored for non-encodable tiles like PNG and JPEG. [DEFAULT: gzip]
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(
        feature = "postgres",
        doc = "In bulk mode, one compression: `gzip`, `zlib` or `none` for `MBTiles`; `gzip`, `br`, `zstd` or `none` for MVT in `PMTiles`; only `none` for MLT in `PMTiles`. Defaults to `none` for MLT in `PMTiles`, otherwise `gzip`."
    )]
    #[arg(long, alias = "encodings")]
    pub encoding: Option<String>,
    /// Tile format to request from the source.
    ///
    /// A vector source converts between MVT and MLT unless `convert_to_{mlt,mvt}` turns
    /// that off, and a source that can neither produce nor convert to this format fails the copy.
    /// Defaults to what the source produces.
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(feature = "postgres", doc = "In bulk mode, `mvt` or `mlt`, and `mlt` by default.")]
    #[arg(long, value_name = "FORMAT", value_enum)]
    pub format: Option<CopyFormat>,
    /// Allow copying to existing files, and indicate what to do if a tile with the same Z/X/Y already exists.
    #[arg(long, value_enum)]
    pub on_duplicate: Option<CopyDuplicateMode>,
    /// Number of concurrent connections to use. [DEFAULT: 1]
    #[arg(long)]
    pub concurrency: Option<NonZeroUsize>,
    /// Bounds to copy, in the format `min_lon,min_lat,max_lon,max_lat`. Can be specified multiple times with overlapping bounds being handled correctly. Maximum bounds follows mbtiles specification for xyz-compliant tile bounds.
    ///
    /// If omitted, will first default to configured source bounds if present. Otherwise, will default to global xyz-compliant tile bounds.
    ///
    /// For a source on a tile grid other than Web Mercator the bounds are `min_x,min_y,max_x,max_y` in the grid's CRS units, and the whole grid is copied if omitted.
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(
        feature = "postgres",
        doc = "In bulk mode, at most one box. Each tile it touches holds every feature the tile covers, so at zoom 0 the whole world is read. The whole world if omitted."
    )]
    #[arg(long)]
    pub bbox: Vec<Bounds>,
    /// Minimum zoom level to copy. [DEFAULT: 0]
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(feature = "postgres", doc = "In bulk mode, a source's own `minzoom` raises it.")]
    #[arg(long, alias = "minzoom", conflicts_with("zoom_levels"))]
    pub min_zoom: Option<u8>,
    /// Maximum zoom level to copy. Required unless `--zoom-levels` is given.
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(
        feature = "postgres",
        doc = "In bulk mode, a source's own `maxzoom` lowers it, and it defaults to 14."
    )]
    #[arg(long, alias = "maxzoom", conflicts_with("zoom_levels"))]
    pub max_zoom: Option<u8>,
    /// List of zoom levels to copy
    #[cfg_attr(feature = "postgres", doc = "")]
    #[cfg_attr(feature = "postgres", doc = "In bulk mode, the levels must not skip a zoom.")]
    #[arg(short, long, alias = "zooms", value_delimiter = ',')]
    pub zoom_levels: Vec<u8>,
    /// Skip generating a global hash for mbtiles validation. By default, the `agg_tiles_hash` metadata value is computed and updated.
    #[arg(long)]
    pub skip_agg_tiles_hash: bool,
    /// Set additional metadata values. Must be set as `"key=value"` pairs. Can be specified multiple times.
    #[arg(long, value_name="KEY=VALUE", value_parser = parse_key_value)]
    pub set_meta: Vec<(String, String)>,
    /// Delete metadata values after the copy, including computed ones. Can be specified multiple times.
    #[arg(long, value_name = "KEY")]
    pub delete_meta: Vec<String>,
    /// Bulk mode: memory for sorting, e.g. `512MB` or `2GiB`, split over the threads. A bare number is in MB. [DEFAULT: 2GiB]
    #[cfg(feature = "postgres")]
    #[arg(long, value_parser = crate::config::args::parse_byte_size)]
    pub memory: Option<u64>,
    /// Bulk mode: directories for temporary sorted runs, used round-robin. Defaults to the system temp directory.
    #[cfg(feature = "postgres")]
    #[arg(long)]
    pub temp_dir: Vec<PathBuf>,
    /// Bulk mode: worker threads. Defaults to the number of CPUs.
    #[cfg(feature = "postgres")]
    #[arg(long)]
    pub threads: Option<NonZeroUsize>,
    /// Bulk mode, MVT only: a way to encode MVT tiles other than the default. Can be specified multiple times.
    #[cfg(feature = "postgres")]
    #[arg(long = "mvt-quirk", value_name = "QUIRK")]
    pub mvt_quirks: Vec<MvtQuirk>,
}

/// How `martin cp` produces the tiles it writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CopyMode {
    /// Request every tile from the source, as the tile server does.
    Tile,
    /// Pick a mode for the run; for now always `tile`.
    #[default]
    Auto,
    /// Read each table once and render every zoom from it. `PostgreSQL` table sources only.
    #[cfg(feature = "postgres")]
    Bulk,
}

/// Vector tile format `martin cp` requests from the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
pub enum CopyFormat {
    /// Mapbox Vector Tile.
    #[value(alias = "pbf")]
    #[serde(rename = "mvt")]
    Mvt,
    /// `MapLibre` Tile, v1 wire format.
    #[value(name = "mlt1", aliases = ["mlt", "mltv1"])]
    #[serde(rename = "mlt1")]
    MltV1,
    /// `MapLibre` Tile, v2 wire format.
    #[cfg(feature = "unstable-mlt-v2")]
    #[value(name = "mlt2", alias = "mltv2")]
    #[serde(rename = "mlt2")]
    MltV2,
}

impl CopyFormat {
    /// Requests exactly this format, so a source that cannot produce it fails the copy.
    fn accepted(self) -> AcceptedFormats {
        AcceptedFormats {
            preferred: smallvec::smallvec![match self {
                Self::Mvt => Format::Mvt,
                #[cfg(feature = "unstable-mlt-v2")]
                Self::MltV1 | Self::MltV2 => Format::Mlt,
                #[cfg(not(feature = "unstable-mlt-v2"))]
                Self::MltV1 => Format::Mlt,
            }],
            allow_any: false,
        }
    }
}

/// A way bulk mode can encode MVT tiles other than its default.
#[cfg(feature = "postgres")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MvtQuirk {
    /// Each layer lists every key the config gives it, used or not, in config order, as `ST_AsMVT` does,
    /// then other keys, such as those of a JSON column, in the order features first use them.
    KeepUnusedKeys,
    /// Polygon rings keep their source start, rather than starting where `ST_AsMVTGeom`'s wagyu starts them.
    PreserveRingStart,
}

impl Default for CopyArgs {
    fn default() -> Self {
        Self {
            mode: CopyMode::Auto,
            bbox: Vec::new(),
            source: None,
            output_file: PathBuf::new(),
            mbt_type: None,
            url_query: None,
            encoding: None,
            format: None,
            on_duplicate: None,
            concurrency: None,
            min_zoom: None,
            max_zoom: None,
            zoom_levels: Vec::new(),
            skip_agg_tiles_hash: true,
            set_meta: Vec::new(),
            delete_meta: Vec::new(),
            #[cfg(feature = "postgres")]
            memory: None,
            #[cfg(feature = "postgres")]
            temp_dir: Vec::new(),
            #[cfg(feature = "postgres")]
            threads: None,
            #[cfg(feature = "postgres")]
            mvt_quirks: Vec::new(),
        }
    }
}

/// Runs the copy in the requested mode.
pub async fn start(copy_args: CopierArgs) -> MartinCpResult<()> {
    match copy_args.copy.mode {
        CopyMode::Tile | CopyMode::Auto => Box::pin(copy_tiles(copy_args)).await,
        #[cfg(feature = "postgres")]
        CopyMode::Bulk => Ok(Box::pin(crate::generate::start(copy_args)).await.map_err(Box::new)?),
    }
}

/// Resolves the configured sources and copies the requested tiles into the output file.
async fn copy_tiles(copy_args: CopierArgs) -> MartinCpResult<()> {
    check_tile_mode_args(&copy_args.copy)?;
    info!(martin.version = %VERSION, "Starting Martin tile copier");

    let env = OsEnv;
    let save_config = copy_args.meta.save_config.clone();
    let mut config = if let Some(ref cfg_filename) = copy_args.meta.config {
        info!(config.path = %cfg_filename.display(), "Using config file");
        read_config(cfg_filename, &env).map_err(StartupError::from)?
    } else {
        info!("Config file is not specified, auto-detecting sources");
        Config::default()
    };

    let args = Args {
        command: None,
        meta: copy_args.meta,
        extras: ExtraArgs::default(),
        srv: SrvArgs::default(),
        #[cfg(feature = "postgres")]
        pg: copy_args.pg,
    };

    args.merge_into_config(&mut config)?;
    config.finalize().await?;
    config.warn_unrecognized_keys();

    let resolver = IdResolver::new(RESERVED_KEYWORDS);
    let sources = config.resolve(&resolver).await?;

    // The reload loops are never started: a copy only needs the initial publication.
    drop(TileReloaders::init(&config, &sources.tile_manager, &resolver).await?);

    if let Some(file_name) = save_config {
        config
            .save_to_file(file_name.as_path(), &sources.tile_manager)
            .map_err(StartupError::from)?;
    } else {
        info!("Use --save-config to save or print configuration.");
    }

    run_tile_copy(copy_args.copy, sources).await
}

/// Refuses the options that only bulk mode reads, a copy without zooms, and a key both set and deleted.
fn check_tile_mode_args(args: &CopyArgs) -> MartinCpResult<()> {
    #[cfg(feature = "postgres")]
    {
        let bulk_only: Vec<&str> = [
            ("--memory", args.memory.is_some()),
            ("--temp-dir", !args.temp_dir.is_empty()),
            ("--threads", args.threads.is_some()),
            ("--mvt-quirk", !args.mvt_quirks.is_empty()),
        ]
        .into_iter()
        .filter_map(|(option, used)| used.then_some(option))
        .collect();
        if !bulk_only.is_empty() {
            return Err(MartinCpError::BulkOnlyOptions(bulk_only.join("`, `")));
        }
    }
    if args.max_zoom.is_none() && args.zoom_levels.is_empty() {
        return Err(MartinCpError::NoZooms);
    }
    check_metadata_edit(&args.set_meta, &args.delete_meta)?;
    Ok(())
}

/// On Web Mercator a bbox is longitude and latitude and must stay on the tiled world.
/// On any other grid it is in the grid's CRS units, and the grid itself clamps it.
pub(crate) fn check_bboxes(grid: &TileGrid, boxes: Vec<Bounds>) -> MartinCpResult<Vec<Bounds>> {
    if let Some(bb) = boxes.iter().find(|bb| bb.left > bb.right || bb.bottom > bb.top) {
        return Err(MartinCpError::InvertedBoundingBox(*bb));
    }
    if !grid.is_web_mercator() {
        return Ok(boxes);
    }
    for bb in &boxes {
        let allowed_lon = Bounds::MAX_TILED.left..=Bounds::MAX_TILED.right;
        if !allowed_lon.contains(&bb.left) || !allowed_lon.contains(&bb.right) {
            return Err(MartinCpError::InvalidBoundingBox("longitude", *bb, allowed_lon));
        }
        let allowed_lat = Bounds::MAX_TILED.bottom..=Bounds::MAX_TILED.top;
        if !allowed_lat.contains(&bb.bottom) || !allowed_lat.contains(&bb.top) {
            return Err(MartinCpError::InvalidBoundingBox("latitude", *bb, allowed_lat));
        }
    }
    Ok(boxes)
}

fn compute_tile_ranges(grid: &TileGrid, boxes: &[Bounds], zooms: &[u8]) -> Vec<TileRect> {
    let mut ranges = Vec::new();
    for zoom in zooms {
        for bbox in boxes {
            let rect = if grid.is_web_mercator() {
                let (min_x, min_y, max_x, max_y) = bbox_to_xyz(bbox.left, bbox.bottom, bbox.right, bbox.top, *zoom);
                TileRect::new(*zoom, min_x, min_y, max_x, max_y)
            } else {
                grid.tile_range([bbox.left, bbox.bottom, bbox.right, bbox.top], *zoom)
            };
            append_rect(&mut ranges, rect);
        }
    }
    ranges
}

fn get_zooms(args: &CopyArgs) -> Cow<'_, [u8]> {
    if let Some(max_zoom) = args.max_zoom {
        let mut zooms_vec = Vec::new();
        let min_zoom = args.min_zoom.unwrap_or(0);
        zooms_vec.extend(min_zoom..=max_zoom);
        Cow::Owned(zooms_vec)
    } else {
        Cow::Borrowed(&args.zoom_levels)
    }
}

struct TileXyz {
    xyz: TileCoord,
    data: TileData,
}

impl Debug for TileXyz {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} - {} bytes", self.xyz, self.data.len())
    }
}

pub type MartinCpResult<T> = Result<T, MartinCpError>;

#[derive(thiserror::Error, Debug)]
pub enum MartinCpError {
    #[error(transparent)]
    Martin(#[from] StartupError),
    #[error(transparent)]
    Args(#[from] ArgsError),
    #[error("Unable to parse encodings argument: {0}")]
    EncodingParse(#[from] ParseError),
    #[error(transparent)]
    Tile(#[from] TileError),
    #[error(transparent)]
    Mbt(#[from] MbtError),
    #[error(transparent)]
    Mbtiles(#[from] MbtilesError),
    #[error("No sources found")]
    NoSources,
    #[error("The tile writer stopped before all tiles were copied")]
    WriterStopped,
    #[error("More than one source found, please specify source using --source.\nAvailable sources: {0}")]
    MultipleSources(String),
    #[error(
        "{0} of bounding box '{1}' must fit into {2:?}. Please check that your bounding box is in the `min_lon,min_lat,max_lon,max_lat` format."
    )]
    InvalidBoundingBox(&'static str, Bounds, RangeInclusive<f64>),
    #[error("Set the zooms to copy with `--max-zoom` or `--zoom-levels`")]
    NoZooms,
    #[error("Only `--mode bulk` reads `{0}`")]
    BulkOnlyOptions(String),
    #[cfg(feature = "postgres")]
    #[error(transparent)]
    Generate(#[from] Box<crate::generate::GenerateError>),
    #[error(
        "bounding box '{0}' has a minimum greater than its maximum. Please check that your bounding box is in the `min_x,min_y,max_x,max_y` format, and on Web Mercator split a box that crosses the antimeridian into two `--bbox` values."
    )]
    InvertedBoundingBox(Bounds),
}

/// The tile bytes to copy, taken from the cheapest path the source offers.
async fn fetch_tile(src: &DynTileSource<'_>, xyz: TileCoord) -> MartinCpResult<TileData> {
    #[cfg(feature = "postgres")]
    if let Some(data) = copy_as_mlt_directly(src, xyz).await? {
        return Ok(data);
    }
    Ok(src.get_tile_content(xyz).await?.data)
}

/// Latches the once-per-run warning that a source fell back off the row-per-feature path.
#[cfg(feature = "postgres")]
static UNENCODABLE_FEATURE_WARNED: std::sync::Once = std::sync::Once::new();

/// Encodes the source's own features as MLT, instead of taking an MVT tile apart to do it.
///
/// `None` when this copy is not eligible, leaving the caller on the ordinary path.
#[cfg(feature = "postgres")]
async fn copy_as_mlt_directly(src: &DynTileSource<'_>, xyz: TileCoord) -> MartinCpResult<Option<TileData>> {
    use martin_core::tiles::postgres::{encode_features_as_mlt, keeps_measures};

    use crate::config::file::MltConversion;

    if src.accepted_format != Some(Format::Mlt) {
        return Ok(None);
    }
    let [SourceEntry { source, process, .. }] = src.sources.as_slice() else {
        return Ok(None);
    };
    let MltConversion::Encode(cfg) = process.mlt else {
        return Ok(None);
    };
    let url_query = src.source_query().map(|q| &q.1);
    let features = match source.get_tile_features(xyz, url_query, keeps_measures(cfg)).await {
        Ok(Some(features)) => features,
        Ok(None) => return Ok(None),
        Err(MartinCoreError::PostgresError(reason @ (UnsupportedPropertyType { .. } | BadTileGeometry(_)))) => {
            UNENCODABLE_FEATURE_WARNED.call_once(|| {
                warn!(
                    source.id = %source.get_id(),
                    reason = %reason,
                    "Copying through MVT instead of encoding MLT from its rows"
                );
            });
            return Ok(None);
        }
        Err(e) => return Err(TileError::from(e).into()),
    };
    Ok(Some(
        encode_features_as_mlt(features, cfg)
            .map_err(|e| TileError::from(MartinCoreError::from(e)))?
            .data,
    ))
}

/// Given a list of tile ranges, iterate over all tiles in the ranges
fn iterate_tiles(tiles: Vec<TileRect>) -> impl Iterator<Item = TileCoord> {
    tiles.into_iter().flat_map(|t| {
        let z = t.zoom;
        (t.min_x..=t.max_x).flat_map(move |x| (t.min_y..=t.max_y).map(move |y| TileCoord::new_unchecked(z, x, y)))
    })
}

fn check_sources(args: &CopyArgs, state: &ServerState) -> Result<String, MartinCpError> {
    if let Some(source_id) = &args.source {
        Ok(source_id.clone())
    } else {
        let source_ids = state.tile_manager.tile_sources().source_names();
        if let Some(source_id) = source_ids.first() {
            if source_ids.len() > 1 {
                return Err(MartinCpError::MultipleSources(source_ids.join(", ")));
            }
            Ok(source_id.clone())
        } else {
            Err(MartinCpError::NoSources)
        }
    }
}

fn default_bounds(src: &DynTileSource) -> Vec<Bounds> {
    if let Some(SourceEntry { source, .. }) = src
        .sources
        .iter()
        .find(|SourceEntry { source, .. }| !source.tile_grid().is_web_mercator())
    {
        // TileJSON bounds are WGS84, which says nothing about where tiles sit on another grid
        let grid = source.tile_grid();
        let [min_x, min_y, max_x, max_y] = grid.bounds();
        let bounds = Bounds::new(min_x, min_y, max_x, max_y);
        info!(
            tile_grid.id = %grid.id(),
            bounds = %bounds,
            "No bbox specified, copying the whole grid"
        );
        return vec![bounds];
    }
    if src.sources.is_empty() {
        vec![Bounds::MAX_TILED]
    } else {
        let mut source_bounds = src
            .sources
            .iter()
            .map(|SourceEntry { source, .. }| {
                let world = Bounds::MAX_TILED;
                source
                    .get_tilejson()
                    .bounds
                    .filter(|bounds| bounds.left <= bounds.right && bounds.bottom <= bounds.top)
                    .map_or(world, |bounds| {
                        Bounds::new(
                            bounds.left.clamp(world.left, world.right),
                            bounds.bottom.clamp(world.bottom, world.top),
                            bounds.right.clamp(world.left, world.right),
                            bounds.top.clamp(world.bottom, world.top),
                        )
                    })
            })
            .collect::<Vec<Bounds>>();

        source_bounds.dedup_by_key(|bounds| bounds.to_string());

        if source_bounds.is_empty() {
            info!(
                bounds = %Bounds::MAX_TILED,
                "No configured bounds for source, using the whole world"
            );
            vec![Bounds::MAX_TILED]
        } else {
            info!(
                bounds = %source_bounds
                    .iter()
                    .map(|s| format!("[{s}]"))
                    .collect::<Vec<String>>()
                    .join(", "),
                "No bbox specified, using source bounds"
            );
            source_bounds
        }
    }
}

/// Consumer: writes the tiles from the channel to `MBTiles` until it closes, with the synchronous bulk
/// writer on a blocking thread, which is several times faster than batches of `insert_tiles`.
///
/// `conn` for sqlite is moved in and returned so the caller can update metadata afterward.
fn write_tiles_to_mbtiles(
    rx: Receiver<TileXyz>,
    mbt: Mbtiles,
    mut conn: SqliteConnection,
    mbt_type: MbtType,
    on_duplicate: CopyDuplicateMode,
    progress: Arc<TileCopyProgress>,
) -> JoinHandle<Result<SqliteConnection, MbtilesError>> {
    tokio::task::spawn_blocking(move || {
        let write = mbt.bulk_write(&mut conn, mbt_type, on_duplicate, |writer| {
            write_tiles(rx, writer, &progress)
        });
        Handle::current().block_on(write)?;
        Ok(conn)
    })
}

fn write_tiles(
    mut rx: Receiver<TileXyz>,
    writer: &mut MbtilesBulkWriter<'_>,
    progress: &TileCopyProgress,
) -> Result<(), MbtilesError> {
    let mut last_saved = Instant::now();
    let mut last_reported = Instant::now();
    // This runs inside the runtime's `block_on`, where tokio's own blocking receive would panic. The
    // whole write is one poll of that future, so tokio's cooperative budget never resets: once spent,
    // a constrained receive would stay pending forever.
    while let Some(tile) = futures::executor::block_on(tokio::task::unconstrained(rx.recv())) {
        debug!(tile = ?tile, "Generated tile");
        if tile.data.is_empty() {
            // Empty tiles are counted but never written to disk.
            progress.increment_empty();
        } else {
            // `martin cp` cannot tell which tiles repeat, so deduplicating schemas compare hashes.
            writer.write(tile.xyz, &tile.data, TileDedup::Unknown)?;
            progress.increment_non_empty();
        }
        // Keeps what an interrupted copy loses to a minute of work, also when tiles come slowly.
        if last_saved.elapsed() > SAVE_EVERY {
            writer.checkpoint()?;
            last_saved = Instant::now();
        }
        // Throttle on-screen progress updates.
        let done = progress.position();
        if done % PROGRESS_REPORT_AFTER == (PROGRESS_REPORT_AFTER - 1)
            && last_reported.elapsed() > PROGRESS_REPORT_EVERY
        {
            progress.update_message();
            last_reported = Instant::now();
        }
    }
    Ok(())
}

/// Fetches tiles concurrently and sends them to the consumer via `tx`.
async fn produce_tiles(
    src: &DynTileSource<'_>,
    tiles: Vec<TileRect>,
    concurrency: usize,
    tx: Sender<TileXyz>,
    prune_empty_subtrees: bool,
) -> MartinCpResult<()> {
    let mut by_zoom: BTreeMap<u8, Vec<TileRect>> = BTreeMap::new();
    for rect in tiles {
        by_zoom.entry(rect.zoom).or_default().push(rect);
    }

    let mut empty_parents: Option<(u8, HashSet<TileCoord>)> = None;
    let skipped = AtomicU64::new(0);
    for (zoom, rects) in by_zoom {
        let empty_here = Mutex::new(HashSet::new());
        let pruned_by = empty_parents
            .take()
            .filter(|(parent_zoom, _)| prune_empty_subtrees && *parent_zoom + 1 == zoom)
            .map_or_default(|(_, set)| set);

        stream::iter(iterate_tiles(rects))
            .map(MartinCpResult::Ok)
            .try_for_each_concurrent(concurrency, |xyz| {
                let tx = tx.clone();
                let pruned_by = &pruned_by;
                let empty_here = &empty_here;
                let skipped = &skipped;
                async move {
                    let parent = TileCoord::new_unchecked(zoom.saturating_sub(1), xyz.x() / 2, xyz.y() / 2);
                    let data = if pruned_by.contains(&parent) {
                        skipped.fetch_add(1, Ordering::Relaxed);
                        TileData::default()
                    } else {
                        fetch_tile(src, xyz).await?
                    };
                    if prune_empty_subtrees && data.is_empty() {
                        empty_here
                            .lock()
                            .expect("the empty tile set is only locked here")
                            .insert(xyz);
                    }
                    // The writer only stops early on an error, which joining it reports.
                    tx.send(TileXyz { xyz, data })
                        .await
                        .map_err(|_closed| MartinCpError::WriterStopped)
                }
            })
            .await?;

        empty_parents = Some((
            zoom,
            empty_here.into_inner().expect("the empty tile set is only locked here"),
        ));
    }
    let skipped = skipped.into_inner();
    if skipped > 0 {
        info!(tiles.skipped = skipped, "Skipped tiles below empty tiles");
    }
    Ok(())
}

/// Waits for the consumer to write every queued tile and give back the `SQLite` connection.
///
/// It runs on a blocking thread, which cannot be aborted, so this always waits for it. After Ctrl+C
/// that is still prompt: the producer is dropped, so only the tiles already queued are left.
async fn join_consumer(
    consumer_task: JoinHandle<Result<SqliteConnection, MbtilesError>>,
) -> MartinCpResult<SqliteConnection> {
    let conn = consumer_task
        .await
        .map_err(|e| StartupError::from(std::io::Error::other(format!("consumer task panicked: {e}"))))??;
    Ok(conn)
}

async fn run_tile_copy(args: CopyArgs, state: ServerState) -> MartinCpResult<()> {
    run_tile_copy_with_interrupt(args, state, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

#[expect(clippy::too_many_lines, reason = "the copy steps share local state")]
async fn run_tile_copy_with_interrupt<F>(args: CopyArgs, state: ServerState, interrupt: F) -> MartinCpResult<()>
where
    F: Future<Output = ()>,
{
    // 1. Validate and resolve the tile source
    let output_file = &args.output_file;
    let concurrency = args.concurrency.map_or(1, NonZeroUsize::get);
    // we only warn that the concurrency might be too low if:
    // - a user has concurrency at the default
    // - there is at least one pg or remote pmtiles source
    if concurrency == 1 && state.tile_manager.tile_sources().benefits_from_concurrent_scraping() {
        warn!(
            "Using `--concurrency 1`. Increasing it may improve performance for your tile sources. See https://docs.martin.rs/cli/usage.html#concurrency for further details."
        );
    }
    let source_id = check_sources(&args, &state)?;
    #[cfg_attr(
        not(feature = "unstable-mlt-v2"),
        expect(unused_mut, reason = "only the wire-version override needs it mutable")
    )]
    let mut src = DynTileSource::new(
        &state.tile_manager,
        &source_id,
        None,
        args.url_query.as_deref().unwrap_or_default(),
        TileRequestHeaders {
            accept_enc: Some(parse_encoding(args.encoding.as_deref().unwrap_or("gzip"))?),
            accepted_formats: args.format.map_or_default(CopyFormat::accepted),
            ..Default::default()
        },
    )?;
    #[cfg(feature = "unstable-mlt-v2")]
    if let Some(format) = args.format {
        pin_mlt_wire_version(&mut src, format);
    }

    // Track in-flight postgres queries so ctrl+c can abort them.
    #[cfg(feature = "postgres")]
    let registries: Vec<ActiveQueryRegistry> = src
        .sources
        .iter()
        .filter_map(|SourceEntry { source: s, .. }| s.cancel_registry())
        .collect();

    // 2. Compute tile ranges on the grid the sources are served in
    let grid = src
        .sources
        .first()
        .map_or(
            &martin_tile_utils::WEB_MERCATOR_QUAD,
            |SourceEntry { source, .. }| source.tile_grid(),
        )
        .clone();
    let inferred_bboxes = if args.bbox.is_empty() {
        default_bounds(&src)
    } else {
        args.bbox.clone()
    };
    let bboxes = check_bboxes(&grid, inferred_bboxes)?;
    let tiles = compute_tile_ranges(&grid, &bboxes, &get_zooms(&args));

    // 3. Open or initialise the output MBTiles file
    let mbt = Mbtiles::new(output_file)?;
    let mut conn = mbt.open_or_new().await?;
    let on_duplicate = if let Some(mode) = args.on_duplicate {
        mode
    } else if !is_empty_database(&mut conn).await? {
        return Err(MbtError::DestinationFileExists(output_file.clone()).into());
    } else {
        CopyDuplicateMode::Override
    };

    // parallel async below uses move, so we must only use copyable types
    let src = &src;
    let info = TileInfo::new(src.accepted_format.unwrap_or(src.info.format), src.info.encoding);
    let mbt_type = init_schema(&mbt, &mut conn, &src.sources, info.format, &args).await?;
    let total_size = tiles.iter().map(TileRect::size).sum();
    // Shared with the spawned consumer (updates) and this task (finish / stats).
    let progress = Arc::new(TileCopyProgress::new(total_size));
    info!(
        tiles.total = total_size,
        tile.info = %info,
        source.id = %source_id,
        mbtiles.file = %args.output_file.display(),
        "Copying tiles from the source"
    );

    // 4. Spawn the consumer: read tiles from the channel and write them to MBTiles.
    // Runs in the background so this task can do other work (step 5: fetch tiles and ctrl+c).
    let (tx, rx) = hotpath::channel!(channel::<TileXyz>(500), label = { "tile_copy" });
    let consumer_task = write_tiles_to_mbtiles(rx, mbt.clone(), conn, mbt_type, on_duplicate, Arc::clone(&progress));

    // 5. Producer: concurrently fetch all tiles or stop early on interrupt.
    let prune_empty_subtrees = src
        .sources
        .iter()
        .all(|SourceEntry { source: s, .. }| s.empty_tile_implies_empty_children());
    // Boxed, not pinned on the stack, so that an interrupt can drop it below: its unfinished fetches
    // hold senders, which would keep the channel open, and the drain waiting, until this returns.
    let produce = Box::pin(produce_tiles(src, tiles, concurrency, tx.clone(), prune_empty_subtrees));
    tokio::pin!(interrupt);
    let produced = match select_future(produce, interrupt).await {
        Either::Left((res, _)) => res.map(|()| false),
        Either::Right(((), produce)) => {
            warn!("Received Ctrl+C, cancelling active PostgreSQL queries...");
            #[cfg(feature = "postgres")]
            for registry in &registries {
                registry.cancel_all().await;
            }
            // Only after cancelling, so the queries are still registered for it.
            drop(produce);
            info!("Queries cancelled. Draining remaining queued tiles...");
            Ok(true)
        }
    };
    // Dropping every sender closes the channel, which causes the consumer's
    // `rx.recv()` to return `None` and ends the loop
    drop(tx);

    // 6. Wait for the consumer to write the queued tiles, also after a producer error, so that the
    // writer never outlives the copy. Its own error comes first: it is why a producer stopped sending.
    conn = join_consumer(consumer_task).await?;
    let interrupted = produced?;
    progress.finish();
    if interrupted {
        info!("Interrupted, skipping metadata updates");
        return Ok(());
    }

    // 7. Finalise the output file
    mbt.update_metadata(&mut conn, GrowOnly).await?;
    // Before the hash, so it uses an edited `hash_algorithm`.
    mbt.edit_metadata(&mut conn, &args.set_meta, &args.delete_meta).await?;
    let hash_edited = args.delete_meta.iter().any(|key| key == AGG_TILES_HASH)
        || args.set_meta.iter().any(|(key, _)| key == AGG_TILES_HASH);
    if !args.skip_agg_tiles_hash && !hash_edited {
        if progress.did_copy_tiles() {
            info!("Computing agg_tiles_hash value...");
            mbt.update_agg_tiles_hash(&mut conn).await?;
        } else {
            info!("No tiles were copied, skipping agg_tiles_hash computation");
        }
    }
    Ok(())
}

fn parse_encoding(encoding: &str) -> MartinCpResult<AcceptEncoding> {
    let req = TestRequest::default()
        .insert_header((ACCEPT_ENCODING, encoding))
        .finish();
    Ok(AcceptEncoding::parse(&req)?)
}

/// Pins the MLT wire version every source encodes to, so `--format mltv2` is not silently v1.
#[cfg(feature = "unstable-mlt-v2")]
fn pin_mlt_wire_version(src: &mut DynTileSource<'_>, format: CopyFormat) {
    use mlt_core::encoder::WireVersion;

    use crate::config::file::MltConversion;

    let wire = match format {
        CopyFormat::Mvt => return,
        CopyFormat::MltV1 => WireVersion::V01,
        CopyFormat::MltV2 => WireVersion::V02,
    };
    for SourceEntry { process, .. } in &mut src.sources {
        if let MltConversion::Encode(cfg) = &mut Arc::make_mut(process).mlt {
            *cfg = cfg.with_wire_version(wire);
        }
    }
}

async fn init_schema(
    mbt: &Mbtiles,
    conn: &mut SqliteConnection,
    sources: &[SourceEntry],
    format: Format,
    args: &CopyArgs,
) -> MartinCpResult<MbtType> {
    Ok(if is_empty_database(&mut *conn).await? {
        let mbt_type = MbtType::from(args.mbt_type.unwrap_or(MbtTypeCli::Normalized));
        init_mbtiles_schema(&mut *conn, mbt_type, false).await?;
        let mut tj = merge_tilejson(sources, String::new());
        tj.other.insert(
            "format".to_owned(),
            serde_json::Value::String(format.metadata_format_value().to_owned()),
        );
        tj.other.insert(
            "generator".to_owned(),
            serde_json::Value::String(format!("martin cp v{VERSION}")),
        );
        // the merged TileJSON keeps only the spec's fields, so the grid is written on its own
        if let Some(SourceEntry { source, .. }) = sources.first()
            && !source.tile_grid().is_web_mercator()
        {
            tj.other.insert(
                "tileGrid".to_owned(),
                serde_json::to_value(source.tile_grid())
                    .expect("a validated tile grid holds only finite numbers and strings"),
            );
        }
        let zooms = get_zooms(args);
        if let Some(min_zoom) = zooms.iter().min() {
            tj.minzoom = Some(*min_zoom);
        }
        if let Some(max_zoom) = zooms.iter().max() {
            tj.maxzoom = Some(*max_zoom);
        }
        mbt.insert_metadata(&mut *conn, &tj).await?;
        mbt_type
    } else {
        // tiles are written with conflict handling, which needs the unique tile index
        mbt.detect_writable_type(&mut *conn).await?
    })
}

impl MartinCpError {
    /// Renders the error for the terminal, with config errors as diagnostics matching `log_format`.
    #[must_use]
    pub fn render_diagnostic_with(self, log_format: LogFormat) -> String {
        match self {
            Self::Martin(martin_err) => martin_err.render_diagnostic_with(log_format),
            #[cfg(feature = "postgres")]
            Self::Generate(err) => err.render_diagnostic_with(log_format),
            other @ (Self::EncodingParse(_)
            | Self::Tile(_)
            | Self::Mbt(_)
            | Self::NoSources
            | Self::WriterStopped
            | Self::MultipleSources(_)
            | Self::InvalidBoundingBox(..)
            | Self::InvertedBoundingBox(_)
            | Self::NoZooms
            | Self::BulkOnlyOptions(_)
            | Self::Args(_)
            | Self::Mbtiles(_)) => format!("{other}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::path::Path;
    use std::str::FromStr as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use insta::assert_yaml_snapshot;
    use martin_core::tiles::BoxedSource;
    use martin_core::tiles::testing::{Behaviour, TestSource};
    use martin_tile_utils::{WEB_MERCATOR_QUAD, WORLD_CRS84_QUAD};
    use mbtiles::Mbtiles;
    use rstest::{fixture, rstest};
    use tilejson::tilejson;

    use super::*;
    use crate::TileSourceManager;
    use crate::config::file::{OnInvalid, ResolvedProcess, ServerState};

    fn test_manager(sources: Vec<Vec<BoxedSource>>) -> TileSourceManager {
        let sources = sources
            .into_iter()
            .map(|s| s.into_iter().map(|s| (s, ResolvedProcess::default())).collect())
            .collect();
        TileSourceManager::from_sources(None, OnInvalid::Abort, sources)
    }

    fn test_state(sources: Vec<Vec<BoxedSource>>) -> ServerState {
        ServerState {
            tile_manager: test_manager(sources),
            #[cfg(feature = "resources")]
            sprites: martin_core::sprites::SpriteSources::default(),
            #[cfg(feature = "resources")]
            sprite_cache: None,
            #[cfg(feature = "resources")]
            fonts: martin_core::fonts::FontSources::default(),
            #[cfg(feature = "resources")]
            font_cache: None,
            #[cfg(feature = "resources")]
            styles: martin_core::styles::StyleSources::default(),
        }
    }

    #[fixture]
    fn many_sources() -> TileSourceManager {
        test_manager(vec![vec![
            TestSource::empty("test_source")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("-120.0,20.0,-110.0,80.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
            TestSource::empty("test_source2")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("-170.0,10.0,-130.0,40.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
            TestSource::empty("unrequested_source")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("-150.0,40.0,-120.0,10.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
            TestSource::empty("unbounded_source").with_empty_children().boxed(),
            TestSource::empty("antimeridian_source")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("170.0,-50.0,-170.0,-30.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
            TestSource::empty("inverted_source")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("-120.0,40.0,-110.0,30.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
        ]])
    }

    #[fixture]
    fn one_source() -> TileSourceManager {
        test_manager(vec![vec![
            TestSource::empty("test_source")
                .with_tilejson(
                    tilejson! { tiles: vec![], bounds: Bounds::from_str("-120.0,30.0,-110.0,40.0").unwrap() },
                )
                .with_empty_children()
                .boxed(),
        ]])
    }

    #[fixture]
    fn source_wo_bounds() -> TileSourceManager {
        test_manager(vec![vec![TestSource::empty("test_source").boxed()]])
    }

    #[rstest]
    #[case::one_source(one_source(), "test_source", vec![Bounds::from_str("-120.0,30.0,-110.0,40.0").unwrap()])]
    #[case::many_sources(many_sources(), "test_source,test_source2", vec![Bounds::from_str("-120.0,20.0,-110.0,80.0").unwrap(), Bounds::from_str("-170.0,10.0,-130.0,40.0").unwrap()])]
    #[case::many_sources_rev(many_sources(), "test_source2,test_source", vec![Bounds::from_str("-170.0,10.0,-130.0,40.0").unwrap(), Bounds::from_str("-120.0,20.0,-110.0,80.0").unwrap()])]
    #[case::many_sources_only_unbounded(many_sources(), "unbounded_source", vec![Bounds::MAX_TILED])]
    #[case::many_sources_bounded_and_unbounded(many_sources(), "test_source,unbounded_source", vec![Bounds::from_str("-120.0,20.0,-110.0,80.0").unwrap(), Bounds::MAX_TILED])]
    #[case::many_sources_bounded_and_unbounded_rev(many_sources(), "unbounded_source,test_source", vec![Bounds::MAX_TILED, Bounds::from_str("-120.0,20.0,-110.0,80.0").unwrap()])]
    #[case::many_sources_antimeridian(many_sources(), "antimeridian_source", vec![Bounds::MAX_TILED])]
    #[case::many_sources_inverted(many_sources(), "inverted_source", vec![Bounds::MAX_TILED])]
    #[case::source_wo_bounds(source_wo_bounds(), "test_source", vec![Bounds::MAX_TILED])]
    fn test_default_bounds(#[case] src: TileSourceManager, #[case] ids: &str, #[case] expected: Vec<Bounds>) {
        let dts = DynTileSource::new(&src, ids, None, "", TileRequestHeaders::default()).unwrap();

        assert_eq!(default_bounds(&dts), expected);
    }

    #[test]
    fn computes_tile_ranges() {
        let world = Bounds::MAX_TILED;
        let bbox_ca = Bounds::from_str("-124.482,32.5288,-114.1307,42.0095").unwrap();
        let bbox_ca_south = Bounds::from_str("-118.6681,32.5288,-114.1307,34.8233").unwrap();
        let bbox_mi = Bounds::from_str("-86.6271,41.6811,-82.3095,45.8058").unwrap();
        let bbox_usa = Bounds::from_str("-124.8489,24.3963,-66.8854,49.3843").unwrap();

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[world], &[0]), @r#"- "0: (0,0) - (0,0)""#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[world], &[3,7]), @r#"
        - "3: (0,0) - (7,7)"
        - "7: (0,0) - (127,127)"
        "#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[world], &[2, 3, 4]), @r#"
        - "2: (0,0) - (3,3)"
        - "3: (0,0) - (7,7)"
        - "4: (0,0) - (15,15)"
        "#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[world], &[14]), @r#"- "14: (0,0) - (16383,16383)""#);

        // another grid takes the bbox in its own units and covers its own matrix
        let crs84_world = Bounds::new(-180.0, -90.0, 180.0, 90.0);
        assert_yaml_snapshot!(compute_tile_ranges(&WORLD_CRS84_QUAD, &[crs84_world], &[0, 1]), @r#"
        - "0: (0,0) - (1,0)"
        - "1: (0,0) - (3,1)"
        "#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[bbox_usa], &[14]), @r#"- "14: (2509,5599) - (5147,7046)""#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[bbox_usa, bbox_mi, bbox_ca], &[14]), @r#"- "14: (2509,5599) - (5147,7046)""#);

        assert_yaml_snapshot!(compute_tile_ranges(&WEB_MERCATOR_QUAD, &[bbox_ca_south, bbox_mi, bbox_ca], &[14]), @r#"
        - "14: (2791,6499) - (2997,6624)"
        - "14: (4249,5841) - (4446,6101)"
        - "14: (2526,6081) - (2790,6624)"
        - "14: (2791,6081) - (2997,6498)"
        "#);
    }

    #[rstest]
    #[case("-180.0,-85.05112877980659,180.0,85.0511287798066", Ok(Bounds::MAX_TILED.to_string()))]
    #[case("-120.0,30.0,-110.0,40.0", Ok("-120.0,30.0,-110.0,40.0".to_owned()))]
    #[case("-190.0,30.0,-110.0,40.0", Err("longitude".to_owned()))]
    #[case("-120.0,30.0,190.0,40.0", Err("longitude".to_owned()))]
    #[case("-120.0,-90.0,-110.0,40.0", Err("latitude".to_owned()))]
    #[case("-120.0,30.0,-110.0,90.0", Err("latitude".to_owned()))]
    fn test_check_bboxes(#[case] bbox_str: &str, #[case] expected: Result<String, String>) {
        use std::str::FromStr as _;

        let bbox_vec = if bbox_str.is_empty() {
            vec![]
        } else {
            vec![Bounds::from_str(bbox_str).unwrap()]
        };

        let result = check_bboxes(&WEB_MERCATOR_QUAD, bbox_vec);

        match expected {
            Ok(expected_str) => {
                let expected_bound = Bounds::from_str(&expected_str).unwrap();
                assert_eq!(result.unwrap(), vec![expected_bound]);
            }
            Err(expected_coord) => {
                assert_matches!(
                    result,
                    Err(MartinCpError::InvalidBoundingBox(coord, _, _)) if coord == expected_coord
                );
            }
        }
    }

    #[rstest]
    #[case(None, None, vec![], vec![])] // !min && !max => levels
    #[case(None, None, vec![1, 3], vec![1, 3])] // !min && !max => levels
    #[case(None, Some(5), vec![], vec![])] // !min => levels
    #[case(None, Some(5), vec![3], vec![3])] // !min => levels
    #[case(Some(2), None, vec![], vec![0, 1, 2])] // max && !min => 0..=max
    #[case(Some(5), Some(2), vec![], vec![2, 3, 4, 5])] // min > max
    #[case(Some(2), Some(5), vec![], vec![])] // min < max
    #[case(Some(4), Some(4), vec![], vec![4])] // min = max
    fn test_get_zooms(
        #[case] max_zoom: Option<u8>,
        #[case] min_zoom: Option<u8>,
        #[case] zoom_levels: Vec<u8>,
        #[case] expected: Vec<u8>,
    ) {
        let args = CopyArgs {
            min_zoom,
            max_zoom,
            zoom_levels,
            ..Default::default()
        };

        assert_eq!(get_zooms(&args).as_ref(), expected.as_slice());
    }

    async fn read_metadata(output_file: &Path, key: &str) -> MartinCpResult<Option<String>> {
        let mbt = Mbtiles::new(output_file)?;
        let mut conn = mbt.open().await?;
        Ok(mbt.get_metadata_value(&mut conn, key).await?)
    }

    #[tokio::test]
    async fn run_tile_copy_without_interrupt_writes_metadata() {
        let state = test_state(vec![vec![TestSource::empty("test_source").boxed()]]);
        let output_dir = tempfile::tempdir().unwrap();
        let output_file = output_dir.path().join("completed.mbtiles");
        let status = "status";
        let expected_status = "completed";
        let args = CopyArgs {
            source: Some("test_source".to_owned()),
            output_file: output_file.clone(),
            max_zoom: Some(0),
            min_zoom: Some(0),
            set_meta: vec![(status.into(), expected_status.into())],
            ..Default::default()
        };

        run_tile_copy_with_interrupt(args, state, std::future::pending::<()>())
            .await
            .unwrap();
        assert_eq!(
            read_metadata(&output_file, status).await.unwrap().as_deref(),
            Some(expected_status),
        );
    }

    /// Archives written by martin 2.0 carry `tiles` and `tilejson` in their metadata; a copy must not pass them on.
    #[tokio::test]
    async fn copying_an_archive_does_not_write_served_tilejson_keys() {
        let mut tilejson = tilejson! { tiles: vec![] };
        tilejson.other.insert("tilejson".to_owned(), "3.0.0".into());
        tilejson.other.insert("tiles".to_owned(), "[]".into());
        tilejson.other.insert("custom".to_owned(), "kept".into());
        let source = TestSource::empty("test_source").with_tilejson(tilejson).boxed();
        let output_dir = tempfile::tempdir().unwrap();
        let output_file = output_dir.path().join("copy.mbtiles");
        let args = CopyArgs {
            source: Some("test_source".to_owned()),
            output_file: output_file.clone(),
            max_zoom: Some(0),
            min_zoom: Some(0),
            ..Default::default()
        };

        run_tile_copy_with_interrupt(args, test_state(vec![vec![source]]), std::future::pending::<()>())
            .await
            .unwrap();
        assert_eq!(read_metadata(&output_file, "tilejson").await.unwrap(), None);
        assert_eq!(read_metadata(&output_file, "tiles").await.unwrap(), None);
        assert_eq!(
            read_metadata(&output_file, "custom").await.unwrap().as_deref(),
            Some("kept")
        );
    }

    /// More tiles than tokio's cooperative budget (128) once made the blocking consumer spin forever.
    #[test]
    fn the_consumer_writes_more_tiles_than_a_coop_budget() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let copy = async {
            let output_dir = tempfile::tempdir().unwrap();
            let mbt = Mbtiles::new(output_dir.path().join("many.mbtiles")).unwrap();
            let mut conn = mbt.open_or_new().await.unwrap();
            init_mbtiles_schema(&mut conn, MbtType::Flat, false).await.unwrap();
            let (tx, rx) = hotpath::channel!(channel::<TileXyz>(16), label = { "test" });
            let progress = Arc::new(TileCopyProgress::new(1000));
            let mode = CopyDuplicateMode::Abort;
            let consumer = write_tiles_to_mbtiles(rx, mbt.clone(), conn, MbtType::Flat, mode, progress);
            for x in 0..1000 {
                let xyz = TileCoord::new_unchecked(10, x, 0);
                let data = TileData::from_static(b"tile");
                tx.send(TileXyz { xyz, data }).await.unwrap();
            }
            drop(tx);
            let mut conn = consumer.await.unwrap().unwrap();
            mbt.summary(&mut conn).await.unwrap().tile_count
        };
        let copied = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), copy).await });
        // A stuck consumer thread must not keep the runtime, and so the test, from ending.
        rt.shutdown_timeout(Duration::from_secs(1));
        assert_eq!(copied.ok(), Some(1000), "the consumer hangs");
    }

    #[tokio::test]
    async fn never_fetches_below_an_empty_tile() {
        // Copies z0..=2 of a source whose left half is empty above z0.
        // z0: 1 tile, filled. z1: 4 tiles, the two at x == 0 are empty.
        // z2: 16 tiles, the 8 below the empty z1 tiles are never fetched, 8 filled.
        let fetches = Arc::new(AtomicU64::new(0));
        let state = test_state(vec![vec![
            TestSource::new("test_source", TileData::from_static(&[1]))
                .counting(Arc::clone(&fetches))
                .empty_if(|xyz| xyz.z() > 0 && xyz.x() < (1u32 << xyz.z()) / 2)
                .with_empty_children()
                .boxed(),
        ]]);
        let output_dir = tempfile::tempdir().unwrap();
        let output_file = output_dir.path().join("sparse.mbtiles");
        let args = CopyArgs {
            source: Some("test_source".to_owned()),
            output_file: output_file.clone(),
            min_zoom: Some(0),
            max_zoom: Some(2),
            ..Default::default()
        };
        run_tile_copy_with_interrupt(args, state, std::future::pending::<()>())
            .await
            .unwrap();

        let mbt = Mbtiles::new(&output_file).unwrap();
        let mut conn = mbt.open().await.unwrap();
        let mut written = 0;
        for z in 0..=2u8 {
            for x in 0..(1u32 << z) {
                for y in 0..(1u32 << z) {
                    if mbt.get_tile(&mut conn, z, x, y).await.unwrap().is_some() {
                        written += 1;
                    }
                }
            }
        }
        assert_eq!((fetches.load(Ordering::Relaxed), written), (13, 11));
    }

    #[tokio::test]
    async fn run_tile_copy_interrupt_skips_metadata_finalization() {
        let fetch_started = Arc::new(AtomicBool::new(false));
        // nonstop fetching for testing interruption
        let state = test_state(vec![vec![
            TestSource::empty("test_source")
                .with_empty_children()
                .blocking(Arc::clone(&fetch_started))
                .boxed(),
        ]]);
        let output_dir = tempfile::tempdir().unwrap();
        let output_file = output_dir.path().join("interrupted.mbtiles");
        let status = "status";
        let expected_status = "interruption";
        let args = CopyArgs {
            source: Some("test_source".to_owned()),
            output_file: output_file.clone(),
            max_zoom: Some(0),
            min_zoom: Some(0),
            set_meta: vec![(status.into(), expected_status.into())],
            ..Default::default()
        };

        let copy = run_tile_copy_with_interrupt(args, state, async {
            // wait for starting get_tile
            while !fetch_started.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        });
        // The fetch still in flight is dropped, closing the channel, so draining does not wait for
        // it, which would be forever.
        tokio::time::timeout(Duration::from_secs(5), copy)
            .await
            .expect("the drain waits for the blocked fetch")
            .unwrap();
        // metadata should be none due to interruption
        assert!(read_metadata(&output_file, status).await.unwrap().is_none());
    }

    /// A failed copy still waits for the writer, and reports the writer's own error rather than that
    /// of the producer it stopped.
    #[tokio::test]
    async fn reports_why_a_copy_failed() {
        let output_dir = tempfile::tempdir().unwrap();
        let copy = |file, source: TestSource, on_duplicate| {
            let args = CopyArgs {
                source: Some("test_source".to_owned()),
                output_file: output_dir.path().join(file),
                min_zoom: Some(0),
                max_zoom: Some(1),
                on_duplicate,
                ..Default::default()
            };
            let state = test_state(vec![vec![source.boxed()]]);
            run_tile_copy_with_interrupt(args, state, std::future::pending::<()>())
        };
        let tile = |byte| TestSource::new("test_source", TileData::from(vec![byte]));

        let failing = tile(1).with_behaviour(Behaviour::Fail);
        let result = copy("failed.mbtiles", failing, None).await;
        assert!(matches!(result, Err(MartinCpError::Tile(_))), "{result:?}");

        copy("dup.mbtiles", tile(1), None).await.unwrap();
        let result = copy("dup.mbtiles", tile(2), Some(CopyDuplicateMode::Abort)).await;
        assert!(matches!(result, Err(MartinCpError::Mbtiles(_))), "{result:?}");
    }
}
