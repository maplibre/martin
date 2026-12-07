#![doc = include_str!("../README.md")]

#[forbid(unsafe_code)]
mod block;
#[forbid(unsafe_code)]
mod error;
#[forbid(unsafe_code)]
mod expr;
#[forbid(unsafe_code)]
mod generate;
#[cfg(feature = "unstable-mlt-v2")]
#[forbid(unsafe_code)]
pub mod nested;
#[cfg(feature = "osm")]
#[forbid(unsafe_code)]
pub mod osm;
#[forbid(unsafe_code)]
mod phase1;
#[forbid(unsafe_code)]
mod phase2;
#[forbid(unsafe_code)]
mod pipeline;
#[forbid(unsafe_code)]
pub mod plan;
#[forbid(unsafe_code)]
mod progress;
#[forbid(unsafe_code)]
pub mod props;
#[cfg(feature = "shapefile")]
#[forbid(unsafe_code)]
pub mod shapefile;
#[forbid(unsafe_code)]
mod sink;
mod sort;
#[forbid(unsafe_code)]
pub mod source;
#[forbid(unsafe_code)]
mod tile;

pub use map_tile_toolkit::ClipMode;

pub use crate::block::render_block;
pub use crate::error::{TileGenError, TileGenResult};
pub use crate::generate::{GenerateConfig, LayerSliceErrors, MixedKinds, OpSummary, RoundedValues, Summary, generate};
pub use crate::phase1::{Feature, FeatureGeom, GeometryError, PixelThreshold, RenderLayer, RenderLayerError, project};
pub use crate::phase2::{OpCounts, OpKind, TileFormat};
pub use crate::plan::{ExprErrors, LayerGrid};
pub use crate::progress::{Activity, Progress, Role, Stage, ThreadTime};
pub use crate::sink::{EncodedTile, TileSink};
#[cfg(feature = "mbtiles")]
pub use crate::sink::{MbtilesOptions, MbtilesSink};
#[cfg(feature = "pmtiles")]
pub use crate::sink::{MetadataEditError, PmtilesMetadataEdits, PmtilesOptions, PmtilesSink};
pub use crate::sort::SortConfig;
pub use crate::tile::{MAX_ZOOM, TileId, TileOrder};

/// The stages a render runs through, for this crate's benches and stage-level tests only.
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod internals {
    pub use crate::phase1::internals::*;
    pub use crate::phase2::internals::*;
    pub use crate::sort::{
        LayerId, LayerRecordRef, Merger, Seq, SortBuffer, SortKey, Sorter, TileGrouper, TileRecords,
    };

    /// The encoded form of a rendered piece, as it is sorted and grouped.
    pub mod record {
        pub use crate::sort::record::*;
    }
}
