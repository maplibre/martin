// utoipa's `#[utoipa::path(...)]` macro generates a sibling `__path_<fn>`
// struct that `#[derive(OpenApi)]` resolves at the same import path as the
// handler. To keep the route modules themselves private (so clippy::pedantic
// doesn't see helpers like `DebouncedWarning::new`), we re-export each
// annotated handler and its `__path_*` sibling under the
// `unstable-schemas` feature gate, and `martin::schemas` addresses them via
// `crate::srv::*`.

#[cfg(feature = "resources")]
mod fonts;
#[cfg(all(feature = "resources", feature = "unstable-schemas"))]
pub use fonts::{__path_get_font, __path_get_fontstacks, get_font, get_fontstacks};

mod server;
#[cfg(feature = "unstable-schemas")]
pub use server::{__path_get_health, get_health};
mod error;
pub use crate::srv::error::ServerStartError;
#[cfg(feature = "_tiles")]
pub use crate::srv::error::TileError;
pub use crate::srv::server::{RESERVED_KEYWORDS, new_server, router};

mod admin;
pub use crate::srv::admin::Catalog;

#[cfg(feature = "_tiles")]
mod cache;
#[cfg(feature = "unstable-schemas")]
pub use admin::{__path_get_catalog, get_catalog};
#[cfg(all(feature = "_tiles", feature = "unstable-schemas"))]
pub use cache::{__path_purge_source, purge_source};

#[cfg(feature = "_tiles")]
pub(crate) mod tiles;
#[cfg(all(feature = "_tiles", feature = "unstable-schemas"))]
pub use tiles::content::{__path_get_tile, get_tile};
#[cfg(all(feature = "_tiles", feature = "unstable-schemas"))]
pub use tiles::metadata::{__path_get_source_info, get_source_info};

#[cfg(feature = "_tiles")]
pub use crate::srv::tiles::content::{AcceptedFormats, DynTileSource, TileRequestHeaders};
#[cfg(feature = "_tiles")]
pub use crate::srv::tiles::metadata::merge_tilejson;

#[cfg(feature = "metrics")]
mod metrics;

#[cfg(feature = "ogcapi")]
pub(crate) mod ogcapi;

#[cfg(feature = "resources")]
mod sprites;
#[cfg(all(feature = "resources", feature = "unstable-schemas"))]
pub use sprites::{
    __path_get_sprite_json, __path_get_sprite_png, __path_get_sprite_sdf_json, __path_get_sprite_sdf_png,
    get_sprite_json, get_sprite_png, get_sprite_sdf_json, get_sprite_sdf_png,
};

#[cfg(feature = "resources")]
mod styles;
#[cfg(all(feature = "resources", feature = "unstable-schemas"))]
pub use styles::{__path_get_style_json, get_style_json};

#[cfg(feature = "rendering")]
mod render_style;
#[cfg(feature = "rendering")]
mod styles_rendering;
#[cfg(feature = "rendering")]
pub use styles_rendering::redirect_tile_jpeg;
#[cfg(all(feature = "rendering", feature = "unstable-schemas"))]
pub use styles_rendering::{__path_get_rendered_tile_style, get_rendered_tile_style};

#[cfg(feature = "overlay")]
mod overlay_body;
#[cfg(feature = "rendering")]
mod styles_static;
#[cfg(feature = "rendering")]
pub use styles_static::redirect_static_jpeg;
#[cfg(all(feature = "rendering", feature = "unstable-schemas"))]
pub use styles_static::{
    __path_get_rendered_static_style, __path_post_rendered_static_style, get_rendered_static_style,
    post_rendered_static_style,
};
