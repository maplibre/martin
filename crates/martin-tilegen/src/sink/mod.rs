//! Tile archive writers, fed by the [pipeline](crate::pipeline) on its writer thread.

#[cfg(feature = "mbtiles")]
mod mbtiles;
#[cfg(feature = "pmtiles")]
mod pmtiles;

use martin_tile_utils::TileCoord;
use tilejson::TileJSON;

#[cfg(feature = "mbtiles")]
pub use crate::sink::mbtiles::{MbtilesOptions, MbtilesSink};
#[cfg(feature = "pmtiles")]
pub use crate::sink::pmtiles::{MetadataEditError, PmtilesMetadataEdits, PmtilesOptions, PmtilesSink};
use crate::{TileGenResult, TileOrder};

/// One finished tile: encoded, compressed, and tagged for deduplication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedTile {
    pub coord: TileCoord,
    pub data: Vec<u8>,
    /// Tiles with the same key have identical bytes (the engine verified it), so a sink may store them once.
    /// `None` marks tiles the engine expects to be unique.
    pub dedup_key: Option<u64>,
}

pub trait TileSink: Send {
    /// The order the sink wants tiles in; the engine sorts by it.
    fn tile_order(&self) -> TileOrder;

    /// Writes batches of tiles in [`tile_order`](Self::tile_order). An `Err` batch means the generation
    /// failed upstream: the sink must stop and discard what it has not committed.
    fn write_all(&mut self, batches: &mut dyn Iterator<Item = TileGenResult<Vec<EncodedTile>>>) -> TileGenResult<()>;

    /// Stores the metadata, which is complete only after the last tile.
    fn finish(self, metadata: &TileJSON) -> TileGenResult<()>;
}
