//! Traces contour lines from Mapzen *Terrarium* elevation tiles into an MVT tile.
//!
//! The pipeline is: decode a 3x3 elevation neighbourhood into a height grid,
//! trace isolines through it with marching squares, transform the traced lines
//! from image space into MVT tile space, and encode them into one layer.
//!
//! The neighbourhood is traced with a fetch apron so a contour crossing a tile
//! edge meets its continuation in the adjacent tile rather than stopping short.

mod elevation;
mod error;
mod features;
mod isolines;
mod mvt;

use martin_tile_utils::TileData;

pub use crate::tiles::contour::elevation::HeightGrid;
pub use crate::tiles::contour::error::ContourError;
pub use crate::tiles::contour::features::{ContourFeature, GeometryFeatures, GeometryTransform};
pub use crate::tiles::contour::isolines::{
    ContourOptions, ElevationUnits, IsolineOptions, ZoomIntervalMap, generate_contours,
};
pub use crate::tiles::contour::mvt::{MvtEncodingOptions, encode_contours};
use crate::tiles::neighbourhood::{AncestorWindow, Neighbourhood};

/// Builds the contour tile for `zoom` from the `window` of a neighbourhood of Terrarium tiles.
///
/// The neighbourhood is centred on the requested tile itself, or on its nearest ancestor when the source does not hold the tile at `zoom`.
/// Either way the contour interval is the one configured for `zoom`.
///
/// # Errors
///
/// Returns [`ContourError::CorruptCentreTile`] when the centre tile arrived but
/// could not be decoded, [`ContourError::Isolines`] when marching squares
/// rejects the grid, and [`ContourError::Encoding`] when the MVT encoder does.
pub fn trace_contours(
    tiles: &Neighbourhood,
    zoom: u8,
    window: AncestorWindow,
    opts: &ContourOptions,
) -> Result<TileData, ContourError> {
    let field = tiles.assemble()?;
    let tile_size = field.tile_size();
    let grid = HeightGrid::from_field(&field, opts.fetch_margin, window);
    let traced = generate_contours(&grid, zoom, &opts.isoline_for(window, tile_size))?;
    let tile_space = opts.geometry_transform(tile_size).apply(traced);
    encode_contours(&tile_space, &opts.mvt_encoding())
}

#[cfg(test)]
mod tests {
    use mlt_core::fast_mvt::{MvtLayerRef, MvtReaderRef};

    use super::*;
    use crate::tiles::neighbourhood::{DEFAULT_TILE_SIZE, RgbaField};

    /// Terrarium encoding of `meters`, as an RGBA texel.
    fn terrarium(meters: f32) -> [u8; 4] {
        let raw = meters + 32768.0;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "test elevations encode into the 0..=255 byte range"
        )]
        let r = (raw / 256.0).floor() as u8;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "test elevations encode into the 0..=255 byte range"
        )]
        let g = (raw - f32::from(r) * 256.0).floor() as u8;
        [r, g, 0, 255]
    }

    #[test]
    fn flat_terrain_traces_nothing() {
        for meters in [1000.0, 0.0, -500.0] {
            let field = RgbaField::uniform(terrarium(meters), DEFAULT_TILE_SIZE);
            let grid = HeightGrid::from_field(&field, 32, AncestorWindow::NATIVE);
            let traced =
                generate_contours(&grid, 12, &ContourOptions::default().isoline()).expect("flat terrain traces");
            assert!(traced.is_empty(), "{meters} m");
        }
    }

    #[test]
    fn sea_level_is_filtered_away_where_terrain_crosses_it() {
        let side = 16;
        let values: Vec<f32> = (0..side * side)
            .map(|i| {
                #[expect(clippy::cast_precision_loss, reason = "a small test index")]
                let row = (i / side) as f32;
                row * 40.0 - 300.0
            })
            .collect();
        let grid = HeightGrid::from_values(values, side, side);
        let opts = ContourOptions::default().isoline();

        let unfiltered = generate_contours(
            &grid,
            12,
            &IsolineOptions {
                filtered_threshold: None,
                ..opts.clone()
            },
        )
        .expect("a ramp traces");
        assert!(unfiltered.iter().any(|f| f.elevation == 0));

        let filtered = generate_contours(&grid, 12, &opts).expect("a ramp traces");
        assert!(!filtered.iter().any(|f| f.elevation == 0));
    }

    #[test]
    fn a_corrupt_centre_is_an_error() {
        let tiles = Neighbourhood::centre_only(TileData::from_static(b"this is not an image"));
        assert!(matches!(
            trace_contours(&tiles, 12, AncestorWindow::NATIVE, &ContourOptions::default()),
            Err(ContourError::CorruptCentreTile)
        ));
    }

    #[test]
    fn an_absent_neighbourhood_encodes_an_empty_layer() {
        let bytes = trace_contours(
            &Neighbourhood::default(),
            12,
            AncestorWindow::NATIVE,
            &ContourOptions::default(),
        )
        .expect("an absent neighbourhood is not corrupt");
        let reader = MvtReaderRef::new(&bytes).expect("tile should parse");
        let features: usize = reader.layers().map(MvtLayerRef::feature_count).sum();
        assert_eq!(features, 0);
    }
}
