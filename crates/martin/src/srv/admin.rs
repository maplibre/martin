#[cfg(feature = "_tiles")]
use std::collections::BTreeMap;

use actix_middleware_etag::Etag;
use actix_web::web::Data;
use actix_web::{HttpResponse, Responder, middleware, route};
#[cfg(feature = "_tiles")]
use martin_core::tiles::catalog::TileCatalog;
use serde::{Deserialize, Serialize};

#[cfg(feature = "resources")]
use crate::config::file::ServerState;
use crate::config::file::srv::SrvConfig;
use crate::srv::ServerStartError;
#[cfg(feature = "rendering")]
use crate::srv::styles_static::{MAX_HEIGHT, MAX_WIDTH};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema, utoipa::ToSchema))]
pub struct Catalog {
    // utoipa <=5.4 names every `BTreeMap<K, V>` as `BTreeMap`, so the four
    // catalog fields would collide on a single `$ref` if we let them factor
    // out - `#[schema(inline)]` keeps the schema for each field inline and
    // distinct.
    #[cfg(feature = "_tiles")]
    #[cfg_attr(feature = "unstable-schemas", schema(inline))]
    pub tiles: TileCatalog,
    #[cfg(feature = "resources")]
    #[cfg_attr(feature = "unstable-schemas", schema(inline))]
    pub sprites: martin_core::sprites::SpriteCatalog,
    #[cfg(feature = "resources")]
    #[cfg_attr(feature = "unstable-schemas", schema(inline))]
    pub fonts: martin_core::fonts::FontCatalog,
    #[cfg(feature = "resources")]
    #[cfg_attr(feature = "unstable-schemas", schema(inline))]
    pub styles: martin_core::styles::StyleCatalog,
    #[cfg_attr(feature = "unstable-schemas", schema(inline))]
    pub settings: CatalogSettings,
}

/// Optional server features, so a client offers only what this server serves.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema, utoipa::ToSchema))]
pub struct CatalogSettings {
    /// Limits of the rendered tile and static image endpoints, or `null` when this server does not render.
    #[cfg_attr(feature = "unstable-schemas", schema(required = true))]
    pub rendering: Option<RenderingSettings>,
    /// Whether `DELETE /cache/{source_id}` drops a source's cached tiles.
    pub purge_cache: bool,
    /// Whether the OGC API is served under `/ogc`.
    pub ogc_api: bool,
    /// Whether Prometheus metrics are served at `/_/metrics`.
    pub metrics: bool,
}

/// Limits of the rendered tile and static image endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema, utoipa::ToSchema))]
pub struct RenderingSettings {
    /// Width and height of a rendered XYZ tile in pixels, before the pixel ratio.
    pub tile_size: u32,
    /// The `@{n}x` pixel ratios rendered tiles and static images are served at.
    pub pixel_ratios: Vec<u8>,
    /// Largest width of a static image in pixels, before the pixel ratio.
    pub max_static_width: u32,
    /// Largest height of a static image in pixels, before the pixel ratio.
    pub max_static_height: u32,
}

impl Catalog {
    pub fn new(
        #[cfg(feature = "resources")] state: &ServerState,
        #[cfg_attr(
            not(feature = "_tiles"),
            expect(unused_variables, reason = "only tile builds serve cache purging")
        )]
        config: &SrvConfig,
    ) -> Result<Self, ServerStartError> {
        Ok(Self {
            #[cfg(feature = "_tiles")]
            tiles: BTreeMap::default(),
            #[cfg(feature = "resources")]
            sprites: state.sprites.get_catalog()?,
            #[cfg(feature = "resources")]
            fonts: state.fonts.get_catalog(),
            #[cfg(feature = "resources")]
            styles: state.styles.get_catalog(),
            settings: CatalogSettings {
                #[cfg(feature = "rendering")]
                rendering: state.styles.tile_size().map(|tile_size| RenderingSettings {
                    tile_size: tile_size.into(),
                    pixel_ratios: state.styles.pixel_ratios().into(),
                    max_static_width: MAX_WIDTH,
                    max_static_height: MAX_HEIGHT,
                }),
                #[cfg(not(feature = "rendering"))]
                rendering: None,
                #[cfg(feature = "_tiles")]
                purge_cache: config.serves_purge_cache(),
                #[cfg(not(feature = "_tiles"))]
                purge_cache: false,
                ogc_api: cfg!(feature = "ogcapi"),
                metrics: cfg!(feature = "metrics"),
            },
        })
    }
}

#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        get,
        path = "/catalog",
        responses((status = 200, description = "Catalog of all configured sources", body = Catalog)),
    )
)]
#[route(
    "/catalog",
    method = "GET",
    method = "HEAD",
    wrap = "Etag::default()",
    wrap = "middleware::Compress::default()"
)]
#[hotpath::measure]
pub async fn get_catalog(
    catalog: Data<Catalog>,
    #[cfg(feature = "_tiles")] tile_manager: Data<crate::tile_source_manager::TileSourceManager>,
) -> impl Responder {
    #[cfg(feature = "_tiles")]
    let catalog = {
        tile_manager.wait_until_loaded().await;
        let mut catalog = catalog.as_ref().clone();
        catalog.tiles = tile_manager.tile_sources().get_catalog();
        catalog
    };
    #[cfg(not(feature = "_tiles"))]
    let catalog = catalog.as_ref();

    HttpResponse::Ok().json(catalog)
}

/// Root path in case web front is disabled.
#[cfg(not(feature = "webui"))]
#[route("/", method = "GET", method = "HEAD")]
async fn get_index_no_ui() -> &'static str {
    "Martin server is running. The WebUI feature was disabled at the compile time.\n\n\
    A list of all available sources is available at http://<host>/catalog\n\n\
    See documentation https://github.com/maplibre/martin"
}

/// Root path in case web front is disabled and the `webui` feature is enabled.
#[cfg(feature = "webui")]
#[route("/", method = "GET", method = "HEAD")]
async fn get_index_ui_disabled() -> &'static str {
    "Martin server is running.\n\n\
    The WebUI is served to localhost connections by default (--webui enable). \
    Use --webui enable-for-all in CLI or in the config file to serve it to all connections.\n\n\
    A list of all available sources is available at http://<host>/catalog\n\n\
    See documentation https://github.com/maplibre/martin"
}
