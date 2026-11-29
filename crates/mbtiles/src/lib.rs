#![doc = include_str!("../README.md")]

// Re-export sqlx
pub use sqlx;

pub use crate::bindiff::{PatchType, PatchTypeCli};

#[forbid(unsafe_code)]
mod agg_hash;
pub use crate::agg_hash::AggTilesHasher;

#[forbid(unsafe_code)]
mod bulk;
pub use crate::bulk::{MbtilesBulkWriter, TileDedup};

#[forbid(unsafe_code)]
mod cache;
pub use crate::cache::{CacheEntryMeta, CachedTile, UnixSeconds};

#[forbid(unsafe_code)]
mod cache_pool;
pub use crate::cache_pool::MbtilesCache;

#[forbid(unsafe_code)]
mod copier;
pub use crate::copier::{CopyDuplicateMode, MbtilesCopier};

#[forbid(unsafe_code)]
mod errors;
pub use crate::errors::{MbtError, MbtResult, MbtWarning};

#[forbid(unsafe_code)]
mod mbtiles;
pub use crate::mbtiles::{CopyType, MbtTypeCli, Mbtiles};

#[forbid(unsafe_code)]
mod metadata;
pub use crate::metadata::{Metadata, anonymous_mbtiles, check_metadata_edit, parse_key_value, temp_named_mbtiles};

#[forbid(unsafe_code)]
mod pack;
pub use crate::pack::{PackCompression, TileScheme, pack, unpack};

#[forbid(unsafe_code)]
mod patcher;
pub use crate::patcher::apply_patch;

#[forbid(unsafe_code)]
mod pool;
pub use crate::pool::MbtilesPool;

mod queries;
pub use queries::*;

#[forbid(unsafe_code)]
mod schemas;
pub use schemas::*;

#[forbid(unsafe_code)]
mod summary;

#[forbid(unsafe_code)]
mod update;
pub use crate::update::UpdateZoomType;

#[forbid(unsafe_code)]
mod bindiff;
pub use crate::bindiff::get_patch_type;

#[cfg(feature = "transcode")]
#[forbid(unsafe_code)]
mod transcoder;
#[cfg(feature = "transcode")]
pub use transcoder::{MbtilesTranscoder, TranscodeStats};

#[forbid(unsafe_code)]
mod validation;

pub use martin_tile_utils::{Tile, TileCoord};

pub use crate::validation::{
    AGG_TILES_HASH, AGG_TILES_HASH_AFTER_APPLY, AGG_TILES_HASH_BEFORE_APPLY, AggHashType, HASH_ALGORITHM,
    HashAlgorithm, IntegrityCheckType, MbtType, NormalizedSchema, calc_agg_tiles_hash,
};

/// `MBTiles` uses a TMS (Tile Map Service) scheme for its tile coordinates (inverted along the Y axis).
/// This function converts Y value between TMS tile coordinate to an XYZ tile coordinate.
/// ```
/// use mbtiles::invert_y_value;
/// assert_eq!(invert_y_value(0, 0), 0);
/// assert_eq!(invert_y_value(1, 0), 1);
/// assert_eq!(invert_y_value(1, 1), 0);
/// assert_eq!(invert_y_value(2, 0), 3);
/// assert_eq!(invert_y_value(2, 1), 2);
/// ```
#[inline]
#[must_use]
pub const fn invert_y_value(zoom: u8, y: u32) -> u32 {
    (1u32 << zoom) - 1 - y
}
