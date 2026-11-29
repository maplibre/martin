#![forbid(unsafe_code)]
#![expect(clippy::print_stdout, reason = "binary entrypoint writes results to stdout")]

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use clap::builder::Styles;
use clap::builder::styling::AnsiColor;
use clap::{Parser, Subcommand, ValueEnum};
use indicatif::{ProgressState, ProgressStyle};
use mbtiles::{
    AggHashType, CopyDuplicateMode, CopyType, HashAlgorithm, IntegrityCheckType, MbtError, MbtResult, MbtTypeCli,
    Mbtiles, MbtilesCopier, PackCompression, PatchTypeCli, TileScheme, UnixSeconds, UpdateZoomType, apply_patch, pack,
    parse_key_value, unpack,
};
use serde::{Deserialize, Serialize};
use sqlx::Connection as _;
use tilejson::Bounds;
use tracing::{Instrument as _, error, info_span};
use tracing_indicatif::IndicatifLayer;
use tracing_indicatif::span_ext::IndicatifSpanExt as _;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Layer as _};

/// Defines the styles used for the CLI help output.
const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Blue.on_default().bold())
    .usage(AnsiColor::Blue.on_default().bold())
    .literal(AnsiColor::White.on_default())
    .placeholder(AnsiColor::Green.on_default());

#[derive(Parser, PartialEq, Debug)]
#[command(
    version,
    name = "mbtiles",
    about = "A utility to work with .mbtiles file content",
    after_help = "Use RUST_LOG environment variable to control logging level, e.g. RUST_LOG=debug or RUST_LOG=mbtiles=debug. See https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html for more information.",
    styles = HELP_STYLES
)]
pub struct Args {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display, ValueEnum)]
#[strum(serialize_all = "kebab-case")]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
    #[value(alias("pretty-json"))]
    JsonPretty,
}

#[derive(Subcommand, PartialEq, Debug)]
enum Commands {
    /// Show `MBTiles` file summary statistics
    #[command(name = "summary", alias = "info")]
    Summary {
        file: PathBuf,
        #[arg(short, long, value_enum, default_value_t=OutputFormat::default())]
        format: OutputFormat,
    },
    /// Prints all values in the metadata table in a free-style, unstable YAML format
    #[command(name = "meta-all")]
    MetaAll {
        /// `MBTiles` file to read from
        file: PathBuf,
    },
    /// Gets a single value from the `MBTiles` metadata table.
    #[command(name = "meta-get", alias = "get-meta")]
    MetaGetValue {
        /// `MBTiles` file to read a value from
        file: PathBuf,
        /// Value to read
        key: String,
    },
    /// Sets a single value in the `MBTiles` metadata table or deletes it if no value.
    #[command(name = "meta-set", alias = "set-meta")]
    MetaSetValue {
        /// `MBTiles` file to modify
        file: PathBuf,
        /// Key to set
        key: String,
        /// Value to set, or nothing if the key should be deleted.
        value: Option<String>,
    },
    /// Compare two files A and B, and generate a new diff file. If the diff file is applied to A, it will produce B.
    #[command(name = "diff")]
    Diff(DiffArgs),
    /// Copy tiles from one mbtiles file to another.
    #[command(name = "copy", alias = "cp")]
    Copy(CopyArgs),
    /// Apply diff file generated from 'copy' command
    #[command(name = "apply-patch", alias = "apply-diff")]
    ApplyPatch {
        /// `MBTiles` file to apply diff to
        base_file: PathBuf,
        /// Diff file
        patch_file: PathBuf,
        /// Force patching operation, ignoring some warnings that otherwise would prevent the operation. Use with caution.
        #[arg(short, long)]
        force: bool,
        /// Recompute the base file's `agg_tiles_hash` instead of trusting the stored value.
        #[arg(long)]
        validate: bool,
    },
    /// Update metadata to match the content of the file
    #[command(name = "meta-update", alias = "update-meta")]
    UpdateMetadata {
        /// `MBTiles` file to validate
        file: PathBuf,
        /// Update the min and max zoom levels in the metadata table to match the tiles table.
        #[arg(long, value_enum, default_value_t=UpdateZoomType::default())]
        update_zoom: UpdateZoomType,
        /// Set metadata values after the update, overriding computed ones. Must be set as `"key=value"` pairs. Can be specified multiple times.
        #[arg(long, value_name = "KEY=VALUE", value_parser = parse_key_value)]
        set_meta: Vec<(String, String)>,
        /// Delete metadata values after the update, including computed ones. Can be specified multiple times.
        #[arg(long, value_name = "KEY")]
        delete_meta: Vec<String>,
    },
    /// Validate tile data if hash of tile data exists in file
    #[command(name = "validate", alias = "check", alias = "verify")]
    Validate {
        /// `MBTiles` file to validate
        file: PathBuf,
        /// Value to specify the extent of the `SQLite` integrity check performed
        #[arg(long, value_enum, default_value_t=IntegrityCheckType::default())]
        integrity_check: IntegrityCheckType,
        /// Update `agg_tiles_hash` metadata value instead of using it to validate if the entire tile store is valid.
        #[arg(long, hide = true)]
        update_agg_tiles_hash: bool,
        /// How should the aggregate tiles hash be checked or updated.
        #[arg(long, value_enum)]
        agg_hash: Option<AggHashType>,
    },
    /// Pack a directory tree of tiles into an `MBTiles` file
    #[command(name = "pack")]
    Pack {
        /// directory to read
        input_directory: PathBuf,
        /// `MBTiles` file to write
        output_file: PathBuf,
        /// Tile ID scheme for input directory
        #[arg(long, value_enum, default_value_t)]
        scheme: TileScheme,
        /// Compression to store tiles with
        #[arg(long, value_enum, default_value_t)]
        compress: PackCompression,
    },
    /// Remove expired entries from a tile-cache `MBTiles` file (see the `cache` schema),
    /// and optionally evict entries to bound the file size
    #[command(name = "cache-purge")]
    CachePurge {
        /// Tile-cache `MBTiles` file to purge
        file: PathBuf,
        /// Also evict entries (soonest-expiring first) until the file's live size
        /// is at most this, e.g. `512MB` or `1GiB`. A bare number is in MB
        #[arg(long, value_parser = parse_byte_size)]
        max_size: Option<u64>,
    },
    /// Unpack an `MBTiles` file into a directory tree of tiles
    #[command(name = "unpack")]
    Unpack {
        /// `MBTiles` file to read
        input_file: PathBuf,
        /// directory to write
        output_directory: PathBuf,
        /// Tile ID scheme for output directory
        #[arg(long, value_enum, default_value_t)]
        scheme: TileScheme,
    },
}

#[derive(Clone, Default, PartialEq, Debug, clap::Args)]
pub struct CopyArgs {
    /// `MBTiles` files to read from
    #[arg(required = true, num_args = 1..)]
    src_files: Vec<PathBuf>,
    /// `MBTiles` file to write to
    #[arg(required = true)]
    dst_file: PathBuf,
    #[command(flatten)]
    pub options: SharedCopyOpts,
    /// Compare source file with this file, and only copy non-identical tiles to destination.
    /// Use `mbtiles diff` as a more convenient way to generate this file.
    /// Use `mbtiles apply-patch` or `mbtiles copy --apply-patch` to apply the diff file.
    #[arg(long, conflicts_with("apply_patch"))]
    diff_with_file: Option<PathBuf>,
    /// Apply a patch file while copying src to dst.
    /// Use `mbtiles diff` or `mbtiles copy --diff-with-file` to generate the patch file.
    /// Use `mbtiles apply-patch` to apply the patch file in-place, without making a copy of the original.
    #[arg(long, conflicts_with("diff_with_file"))]
    apply_patch: Option<PathBuf>,
    /// Specify the type of patch file to generate.
    #[arg(long, requires("diff_with_file"), default_value_t=PatchTypeCli::default())]
    patch_type: PatchTypeCli,
}

#[derive(Clone, Default, PartialEq, Debug, clap::Args)]
pub struct DiffArgs {
    /// First `MBTiles` file to compare
    file1: PathBuf,
    /// Second `MBTiles` file to compare
    file2: PathBuf,
    /// Output file to write the resulting difference to
    diff: PathBuf,
    /// Specify the type of patch file to generate.
    #[arg(long, default_value_t=PatchTypeCli::default())]
    patch_type: PatchTypeCli,

    #[command(flatten)]
    pub options: SharedCopyOpts,
}

#[expect(
    clippy::doc_markdown,
    reason = "for command line arguments, formatting `TileJSON` is awkward"
)]
#[derive(Clone, Default, PartialEq, Debug, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "CLI interface")]
pub struct SharedCopyOpts {
    /// Limit what gets copied.
    /// When copying tiles only, the agg_tiles_hash will still be updated unless --skip-agg-tiles-hash is set.
    #[arg(long, value_name = "TYPE", default_value_t=CopyType::default())]
    copy: CopyType,
    /// Use `SQLite` `STRICT` tables when creating a new destination file.
    #[arg(long)]
    strict: bool,
    /// Output format of the destination file, ignored if the file exists. If not specified, defaults to the type of source
    #[arg(long, alias = "dst-type", alias = "dst_type", value_name = "SCHEMA")]
    mbtiles_type: Option<MbtTypeCli>,
    /// Algorithm the destination hashes its tiles with. If not specified, defaults to the source file's, and to md5 when the source records none
    #[arg(long, value_enum, value_name = "ALGORITHM")]
    hash_algorithm: Option<HashAlgorithm>,
    /// Allow copying to existing files, and indicate what to do if a tile with the same Z/X/Y already exists
    #[arg(long, value_enum)]
    on_duplicate: Option<CopyDuplicateMode>,
    /// Minimum zoom level to copy
    #[arg(long, conflicts_with("zoom_levels"))]
    min_zoom: Option<u8>,
    /// Maximum zoom level to copy
    #[arg(long, conflicts_with("zoom_levels"))]
    max_zoom: Option<u8>,
    /// List of zoom levels to copy
    #[arg(long, value_delimiter = ',')]
    zoom_levels: Vec<u8>,
    /// Bounding box to copy, in the format `min_lon,min_lat,max_lon,max_lat`. Can be used multiple times.
    #[arg(long)]
    bbox: Vec<Bounds>,
    /// Skip generating a global hash for mbtiles validation. By default, `mbtiles` will compute `agg_tiles_hash` metadata value.
    #[arg(long)]
    skip_agg_tiles_hash: bool,
    /// Force copy operation, ignoring some warnings that otherwise would prevent the operation. Use with caution.
    #[arg(short, long)]
    force: bool,
    /// Perform agg_hash validation on the original and destination files.
    #[arg(long)]
    validate: bool,
}

impl SharedCopyOpts {
    #[must_use]
    pub fn into_copier(
        self,
        src_file: PathBuf,
        dst_file: PathBuf,
        diff_with_file: Option<PathBuf>,
        apply_patch: Option<PathBuf>,
        patch_type: PatchTypeCli,
    ) -> MbtilesCopier {
        MbtilesCopier {
            src_file,
            dst_file,
            diff_with_file: diff_with_file.map(|p| (p, patch_type.into())),
            apply_patch,
            // Shared
            copy: self.copy,
            dst_type_cli: self.mbtiles_type,
            on_duplicate: self.on_duplicate,
            min_zoom: self.min_zoom,
            max_zoom: self.max_zoom,
            zoom_levels: self.zoom_levels,
            bbox: self.bbox,
            skip_agg_tiles_hash: self.skip_agg_tiles_hash,
            hash_algorithm: self.hash_algorithm,
            force: self.force,
            validate: self.validate,
            strict: self.strict,
            // Constants
            dst_type: None, // Taken from dst_type_cli
        }
    }
}

#[tokio::main]
async fn main() {
    let env_filter = EnvFilter::builder()
        .with_default_directive("mbtiles=info".parse().expect("valid default directive"))
        .from_env_lossy();
    let indicatif_layer = IndicatifLayer::new().with_progress_style(spinner_style());
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .compact()
                .without_time()
                .with_target(false)
                .with_ansi(std::io::stderr().is_terminal())
                .with_writer(indicatif_layer.get_stderr_writer())
                .with_filter(env_filter),
        )
        .with(indicatif_layer)
        .init();

    if let Err(err) = main_int().await {
        error!("{err}");
        std::process::exit(1);
    }
}

async fn main_int() -> anyhow::Result<()> {
    let args = Args::parse();
    match args.command {
        Commands::MetaAll { file } => {
            meta_print_all(file.as_path()).await?;
        }
        Commands::MetaGetValue { file, key } => {
            meta_get_value(file.as_path(), &key).await?;
        }
        Commands::MetaSetValue { file, key, value } => {
            meta_set_value(file.as_path(), &key, value.as_deref()).await?;
        }
        Commands::Copy(args) => copy(args).await?,
        Commands::Diff(args) => {
            let copier = args
                .options
                .into_copier(args.file1, args.diff, Some(args.file2), None, args.patch_type);
            copier.run().instrument(info_span!("diff")).await?;
        }
        Commands::ApplyPatch {
            base_file,
            patch_file,
            force,
            validate,
        } => {
            apply_patch(base_file, patch_file, force, validate)
                .instrument(info_span!("apply-patch"))
                .await?;
        }
        Commands::UpdateMetadata {
            file,
            update_zoom,
            set_meta,
            delete_meta,
        } => {
            let mbt = Mbtiles::new(file.as_path())?;
            let mut conn = mbt.open().await?;
            // one transaction, so a rejected edit leaves the file untouched
            let mut tx = conn.begin().await?;
            mbt.update_metadata(&mut *tx, update_zoom).await?;
            mbt.edit_metadata(&mut *tx, &set_meta, &delete_meta).await?;
            tx.commit().await?;
        }
        Commands::Validate {
            file,
            integrity_check,
            update_agg_tiles_hash,
            agg_hash,
        } => {
            if update_agg_tiles_hash && agg_hash.is_some() {
                anyhow::bail!("Cannot use both --agg-hash and --update-agg-tiles-hash");
            }
            let agg_hash = agg_hash.unwrap_or_else(|| {
                if update_agg_tiles_hash {
                    AggHashType::Update
                } else {
                    AggHashType::default()
                }
            });
            let mbt = Mbtiles::new(file.as_path())?;
            mbt.open_and_validate(integrity_check, agg_hash)
                .instrument(info_span!("validate"))
                .await?;
        }
        Commands::Summary { file, format } => {
            let mbt = Mbtiles::new(file.as_path())?;
            let mut conn = mbt.open_readonly().await?;
            let summary = mbt.summary(&mut conn).await?;
            match format {
                OutputFormat::Text => println!("{summary}"),
                OutputFormat::Json => println!("{}", serde_json::to_string(&summary)?),
                OutputFormat::JsonPretty => println!("{}", serde_json::to_string_pretty(&summary)?),
            }
        }
        Commands::Pack {
            input_directory,
            output_file,
            scheme,
            compress,
        } => {
            let span = info_span!("pack");
            span.pb_set_style(&counting_style());
            pack(&input_directory, &output_file, scheme, compress)
                .instrument(span)
                .await?;
        }
        Commands::Unpack {
            input_file,
            output_directory,
            scheme,
        } => {
            let span = info_span!("unpack");
            span.pb_set_style(&bar_style());
            unpack(&input_file, &output_directory, scheme).instrument(span).await?;
        }
        Commands::CachePurge { file, max_size } => {
            cache_purge(file.as_path(), max_size).await?;
        }
    }

    Ok(())
}

fn parse_byte_size(s: &str) -> Result<u64, String> {
    if let Ok(mb) = s.parse::<u64>() {
        return Ok(mb.saturating_mul(bytesize::MB));
    }
    s.parse::<bytesize::ByteSize>().map(|size| size.as_u64())
}

async fn cache_purge(file: &Path, max_size: Option<u64>) -> anyhow::Result<()> {
    let mbt = Mbtiles::new(file)?;
    let mut conn = mbt.open().await?;
    if !mbt.is_cache(&mut conn).await? {
        return Err(MbtError::NotACacheFile(mbt.filepath().to_owned()).into());
    }
    let removed = mbt.purge_expired(&mut conn, UnixSeconds::now()).await?;
    println!("Removed {removed} expired tile entries");
    if let Some(max_size) = max_size {
        let evicted = mbt.purge_cache_to_size(&mut conn, max_size).await?;
        println!(
            "Evicted {evicted} tile entries to fit under {}",
            bytesize::ByteSize(max_size).display().si()
        );
    }
    Ok(())
}

async fn meta_print_all(file: &Path) -> anyhow::Result<()> {
    let mbt = Mbtiles::new(file)?;
    let mut conn = mbt.open_readonly().await?;
    let metadata = mbt.get_metadata(&mut conn).await?;
    print!("{}", serde_saphyr::to_string(&metadata)?);
    let tile_info = mbt.detect_format(&metadata.tilejson, &mut conn).await?;
    // For compatibility, pretend tile_info is part of metadata YAML output
    if let Some(tile_info) = tile_info {
        let encoding = tile_info.encoding.compression().unwrap_or("''");
        println!("tile_info:");
        println!("  format: {}", tile_info.format);
        println!("  encoding: {encoding}");
    } else {
        println!("tile_info: null");
    }
    Ok(())
}

/// Copies every source file in `args` into the last one, in order.
async fn copy(args: CopyArgs) -> anyhow::Result<()> {
    let src_files = &args.src_files;
    let dst_file = &args.dst_file;
    if src_files.len() > 1 {
        if args.diff_with_file.is_some() || args.apply_patch.is_some() {
            anyhow::bail!(
                "--diff-with-file and --apply-patch take exactly one source file, got {}",
                src_files.len()
            );
        }
        if args.options.on_duplicate.is_none() {
            anyhow::bail!(
                "copying {} sources into one file needs --on-duplicate to say what happens when two of them hold the same tile",
                src_files.len()
            );
        }
    }
    for src_file in src_files {
        let copier = args.options.clone().into_copier(
            src_file.clone(),
            dst_file.clone(),
            args.diff_with_file.clone(),
            args.apply_patch.clone(),
            args.patch_type,
        );
        copier.run().instrument(info_span!("copy")).await?;
    }
    Ok(())
}

async fn meta_get_value(file: &Path, key: &str) -> MbtResult<()> {
    let mbt = Mbtiles::new(file)?;
    let mut conn = mbt.open_readonly().await?;
    if let Some(s) = mbt.get_metadata_value(&mut conn, key).await? {
        println!("{s}");
    }
    Ok(())
}

async fn meta_set_value(file: &Path, key: &str, value: Option<&str>) -> MbtResult<()> {
    let mbt = Mbtiles::new(file)?;
    let mut conn = mbt.open().await?;
    if let Some(value) = value {
        mbt.set_metadata_value(&mut conn, key, value).await
    } else {
        mbt.delete_metadata_value(&mut conn, key).await
    }
}

/// Spinner with the command name and elapsed time.
fn spinner_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner} {span_name} {elapsed}").expect("valid progress template")
}

/// Progress bar for a command that knows how many tiles it will handle.
fn bar_style() -> ProgressStyle {
    ProgressStyle::with_template(
        "{span_name} {elapsed_precise} [{bar:40.cyan/blue} {percent}%] {human_pos}/{human_len} ({rate}/s)",
    )
    .expect("valid progress template")
    .with_key("rate", rate)
    .progress_chars("█▓▒░ ")
}

/// Progress line for a command that counts tiles as it goes.
fn counting_style() -> ProgressStyle {
    ProgressStyle::with_template("{span_name} {elapsed_precise} {spinner} {human_pos} tiles ({rate}/s)")
        .expect("valid progress template")
        .with_key("rate", rate)
}

/// Tiles per second, rounded to a whole number.
fn rate(state: &ProgressState, w: &mut dyn std::fmt::Write) {
    let _ = write!(w, "{:.0}", state.per_sec());
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::error::ErrorKind;
    use mbtiles::CopyDuplicateMode;

    use super::*;
    use crate::Commands::{ApplyPatch, Copy, Diff, MetaGetValue, MetaSetValue, Pack, Unpack, UpdateMetadata, Validate};
    use crate::{Args, IntegrityCheckType};

    #[test]
    fn copy_no_arguments() {
        assert_eq!(
            Args::try_parse_from(["mbtiles", "copy"]).unwrap_err().kind(),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn copy_minimal_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_several_sources() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "a", "b", "c", "dst_file"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c")],
                    dst_file: PathBuf::from("dst_file"),
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_min_max_zoom_arguments() {
        let args = Args::parse_from([
            "mbtiles",
            "copy",
            "src_file",
            "dst_file",
            "--max-zoom",
            "100",
            "--min-zoom",
            "1",
        ]);
        assert_eq!(
            args,
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    options: SharedCopyOpts {
                        min_zoom: Some(1),
                        max_zoom: Some(100),
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_strict_argument() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file", "--strict"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    options: SharedCopyOpts {
                        strict: true,
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_min_max_zoom_no_arguments() {
        assert_eq!(
            Args::try_parse_from(["mbtiles", "copy", "src_file", "dst_file", "--max-zoom", "--min-zoom",])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidValue
        );
    }

    #[test]
    fn copy_min_max_zoom_with_zoom_levels_arguments() {
        assert_eq!(
            Args::try_parse_from([
                "mbtiles",
                "copy",
                "src_file",
                "dst_file",
                "--max-zoom",
                "100",
                "--min-zoom",
                "1",
                "--zoom-levels",
                "3,7,1"
            ])
            .unwrap_err()
            .kind(),
            ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn copy_zoom_levels_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file", "--zoom-levels", "3,7,1"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    options: SharedCopyOpts {
                        zoom_levels: vec![3, 7, 1],
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_diff_with_file_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file", "--diff-with-file", "no_file",]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    diff_with_file: Some(PathBuf::from("no_file")),
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_diff_with_override_copy_duplicate_mode() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file", "--on-duplicate", "override"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    options: SharedCopyOpts {
                        on_duplicate: Some(CopyDuplicateMode::Override),
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn copy_limit() {
        assert_eq!(
            Args::parse_from(["mbtiles", "copy", "src_file", "dst_file", "--copy", "metadata"]),
            Args {
                command: Copy(CopyArgs {
                    src_files: vec![PathBuf::from("src_file")],
                    dst_file: PathBuf::from("dst_file"),
                    options: SharedCopyOpts {
                        copy: CopyType::Metadata,
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        );
    }

    #[test]
    fn diff() {
        assert_eq!(
            Args::parse_from([
                "mbtiles",
                "diff",
                "file1.mbtiles",
                "file2.mbtiles",
                "../delta.mbtiles",
                "--on-duplicate",
                "override"
            ]),
            Args {
                command: Diff(DiffArgs {
                    file1: PathBuf::from("file1.mbtiles"),
                    file2: PathBuf::from("file2.mbtiles"),
                    diff: PathBuf::from("../delta.mbtiles"),
                    patch_type: PatchTypeCli::Whole,
                    options: SharedCopyOpts {
                        on_duplicate: Some(CopyDuplicateMode::Override),
                        ..Default::default()
                    },
                })
            }
        );
    }

    #[test]
    fn meta_get_no_arguments() {
        assert_eq!(
            Args::try_parse_from(["mbtiles", "meta-get"]).unwrap_err().kind(),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn meta_get_with_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "meta-get", "src_file", "key"]),
            Args {
                command: MetaGetValue {
                    file: PathBuf::from("src_file"),
                    key: "key".to_owned(),
                }
            }
        );
    }

    #[test]
    fn meta_set_no_arguments() {
        assert_eq!(
            Args::try_parse_from(["mbtiles", "meta-get"]).unwrap_err().kind(),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn meta_set_no_value_argument() {
        assert_eq!(
            Args::parse_from(["mbtiles", "meta-set", "src_file", "key"]),
            Args {
                command: MetaSetValue {
                    file: PathBuf::from("src_file"),
                    key: "key".to_owned(),
                    value: None
                }
            }
        );
    }

    #[test]
    fn meta_update_with_set_and_delete_arguments() {
        assert_eq!(
            Args::parse_from([
                "mbtiles",
                "meta-update",
                "src_file",
                "--set-meta",
                "name=renamed",
                "--set-meta",
                "minzoom=3",
                "--delete-meta",
                "bounds",
            ]),
            Args {
                command: UpdateMetadata {
                    file: PathBuf::from("src_file"),
                    update_zoom: UpdateZoomType::default(),
                    set_meta: vec![
                        ("name".to_owned(), "renamed".to_owned()),
                        ("minzoom".to_owned(), "3".to_owned()),
                    ],
                    delete_meta: vec!["bounds".to_owned()],
                }
            }
        );
    }

    #[test]
    fn meta_update_rejects_a_set_meta_without_value() {
        assert_eq!(
            Args::try_parse_from(["mbtiles", "meta-update", "src_file", "--set-meta", "name"])
                .unwrap_err()
                .kind(),
            ErrorKind::ValueValidation
        );
    }

    #[test]
    fn meta_get_with_all_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "meta-set", "src_file", "key", "value"]),
            Args {
                command: MetaSetValue {
                    file: PathBuf::from("src_file"),
                    key: "key".to_owned(),
                    value: Some("value".to_owned())
                }
            }
        );
    }

    #[test]
    fn apply_diff_with_arguments() {
        assert_eq!(
            Args::parse_from(["mbtiles", "apply-diff", "src_file", "diff_file"]),
            Args {
                command: ApplyPatch {
                    base_file: PathBuf::from("src_file"),
                    patch_file: PathBuf::from("diff_file"),
                    force: false,
                    validate: false,
                }
            }
        );
    }

    #[test]
    fn validate() {
        assert_eq!(
            Args::parse_from(["mbtiles", "validate", "src_file", "--agg-hash", "off"]),
            Args {
                command: Validate {
                    file: PathBuf::from("src_file"),
                    integrity_check: IntegrityCheckType::Quick,
                    update_agg_tiles_hash: false,
                    agg_hash: Some(AggHashType::Off),
                }
            }
        );
    }

    // Behavioural pack/unpack coverage (round-trips, scheme flips, compression, metadata,
    // and CLI error paths) lives in `e2e-tests/tests/mbtiles_cli.rs`, which drives the
    // real binary against fixture MBTiles. The unit tests below only cover argument parsing;
    // the `pack`/`unpack` logic and its `tile_coords` parser are tested in the `mbtiles::pack`
    // module.

    #[test]
    fn pack_defaults() {
        assert_eq!(
            Args::parse_from(["mbtiles", "pack", "src_dir", "out.mbtiles"]),
            Args {
                command: Pack {
                    input_directory: PathBuf::from("src_dir"),
                    output_file: PathBuf::from("out.mbtiles"),
                    scheme: TileScheme::Xyz,
                    compress: PackCompression::Auto,
                }
            }
        );
    }

    #[test]
    fn pack_tms_uncompressed() {
        assert_eq!(
            Args::parse_from([
                "mbtiles",
                "pack",
                "src_dir",
                "out.mbtiles",
                "--scheme",
                "tms",
                "--compress",
                "none",
            ]),
            Args {
                command: Pack {
                    input_directory: PathBuf::from("src_dir"),
                    output_file: PathBuf::from("out.mbtiles"),
                    scheme: TileScheme::Tms,
                    compress: PackCompression::None,
                }
            }
        );
    }

    #[test]
    fn pack_compress_gzip_alias() {
        let Pack { compress, .. } =
            Args::parse_from(["mbtiles", "pack", "src", "out.mbtiles", "--compress", "gz"]).command
        else {
            panic!("expected a pack command");
        };
        assert_eq!(compress, PackCompression::Gzip);
    }

    #[test]
    fn unpack_scheme() {
        assert_eq!(
            Args::parse_from(["mbtiles", "unpack", "in.mbtiles", "out_dir", "--scheme", "tms"]),
            Args {
                command: Unpack {
                    input_file: PathBuf::from("in.mbtiles"),
                    output_directory: PathBuf::from("out_dir"),
                    scheme: TileScheme::Tms,
                }
            }
        );
    }
}
