use std::future::Future;
use std::num::NonZeroU8;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;

use actix_web::dev::Payload;
use actix_web::error::ErrorBadRequest;
use actix_web::http::header::{ContentType, LOCATION};
use actix_web::web::{Bytes, Data, Path};
use actix_web::{FromRequest, HttpRequest, HttpResponse, route};
use martin_core::overlay::OverlaySpec;
use martin_core::styles::{PixelRatios, RenderParams, RenderStyle, StyleSources};
use martin_tile_utils::{EARTH_CIRCUMFERENCE, wgs84_to_webmercator};
use serde::Deserialize;
use tracing::{debug, error, warn};

use crate::config::file::srv::SrvConfig;
#[cfg(feature = "unstable-schemas")]
use crate::srv::overlay_body::StaticStyleOverlay;
use crate::srv::overlay_body::parse_overlay;
use crate::srv::render_style::render_style;
use crate::srv::server::{DebouncedWarning, path_segment};
use crate::srv::styles_rendering::{ImageFormatRequest, encode_image_response};

#[derive(Deserialize, Debug)]
#[cfg_attr(feature = "unstable-schemas", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "unstable-schemas", into_params(parameter_in = Path))]
struct StaticImagePath {
    style_id: String,
    /// `lon,lat,zoom[@bearing[,pitch]]` or `minLon,minLat,maxLon,maxLat`.
    #[cfg_attr(feature = "unstable-schemas", param(value_type = String))]
    camera: CameraRequest,
    /// `WIDTHxHEIGHT[@SCALEx]` - e.g. `800x600` or `400x300@2x`.
    #[cfg_attr(feature = "unstable-schemas", param(value_type = String))]
    size: SizeRequest,
    /// Output encoding. `png`, `jpg`, or `webp` (canonical names only;
    /// `.jpeg` is redirected to `.jpg` via [`redirect_static_jpeg`]).
    #[cfg_attr(feature = "unstable-schemas", param(inline))]
    format: ImageFormatRequest,
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "unstable-schemas", derive(utoipa::ToSchema))]
enum CameraRequest {
    Center {
        lon: f64,
        lat: f64,
        zoom: f64,
        bearing: f64,
        pitch: f64,
    },
    BoundingBox {
        min_lon: f64,
        min_lat: f64,
        max_lon: f64,
        max_lat: f64,
    },
}

impl FromStr for CameraRequest {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // Split on `@` first: bearing/pitch use commas like lon,lat,zoom does, so
        // splitting on `,` would confuse the two groups.
        if let Some((before_at, after_at)) = s.split_once('@') {
            let mut parts = before_at.splitn(3, ',');
            let lon: f64 = parts.next().ok_or("missing lon")?.parse().map_err(|_err| "lon")?;
            let lat: f64 = parts.next().ok_or("missing lat")?.parse().map_err(|_err| "lat")?;
            let zoom: f64 = parts.next().ok_or("missing zoom")?.parse().map_err(|_err| "zoom")?;
            let (bearing, pitch) = if let Some((b, p)) = after_at.split_once(',') {
                (
                    b.parse::<f64>().map_err(|_err| "bearing")?,
                    p.parse::<f64>().map_err(|_err| "pitch")?,
                )
            } else {
                (after_at.parse::<f64>().map_err(|_err| "bearing")?, 0.0)
            };
            return Ok(Self::Center {
                lon,
                lat,
                zoom,
                bearing,
                pitch,
            });
        }
        let parts: Vec<&str> = s.split(',').collect();
        match parts.as_slice() {
            [lon, lat, zoom] => Ok(Self::Center {
                lon: lon.parse().map_err(|_err| "lon")?,
                lat: lat.parse().map_err(|_err| "lat")?,
                zoom: zoom.parse().map_err(|_err| "zoom")?,
                bearing: 0.0,
                pitch: 0.0,
            }),
            [min_lon, min_lat, max_lon, max_lat] => Ok(Self::BoundingBox {
                min_lon: min_lon.parse().map_err(|_err| "min_lon")?,
                min_lat: min_lat.parse().map_err(|_err| "min_lat")?,
                max_lon: max_lon.parse().map_err(|_err| "max_lon")?,
                max_lat: max_lat.parse().map_err(|_err| "max_lat")?,
            }),
            _ => Err("expected lon,lat,zoom[@bearing[,pitch]] or minLon,minLat,maxLon,maxLat"),
        }
    }
}

impl<'de> Deserialize<'de> for CameraRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = <String as Deserialize>::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl CameraRequest {
    fn validate(self) -> Result<Self, Box<HttpResponse>> {
        if let Self::BoundingBox {
            min_lon,
            min_lat,
            max_lon,
            max_lat,
        } = self
            && (max_lon < min_lon || max_lat < min_lat)
        {
            return Err(Box::new(
                HttpResponse::BadRequest()
                    .content_type(ContentType::plaintext())
                    .body("Bounding box is inverted: max must be greater than or equal to min"),
            ));
        }
        Ok(self)
    }
}

/// Parsed `{size}` path segment: `WIDTHxHEIGHT[@SCALEx]`. Bounds are
/// checked in [`Self::validate`] after deserialization so the response
/// can name which bound was hit.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "unstable-schemas", derive(utoipa::ToSchema))]
struct SizeRequest {
    width: u32,
    height: u32,
    #[cfg_attr(feature = "unstable-schemas", schema(value_type = u8))]
    scale: NonZeroU8,
}

/// Largest width of a static image in pixels, before the pixel ratio.
pub(crate) const MAX_WIDTH: u32 = 2048;
/// Largest height of a static image in pixels, before the pixel ratio.
pub(crate) const MAX_HEIGHT: u32 = 2048;

impl SizeRequest {
    fn validate(self, pixel_ratios: PixelRatios) -> Result<Self, Box<HttpResponse>> {
        if self.width == 0 || self.height == 0 {
            return Err(Box::new(
                HttpResponse::BadRequest()
                    .content_type(ContentType::plaintext())
                    .body("Image dimensions must be greater than zero"),
            ));
        }
        if self.width > MAX_WIDTH || self.height > MAX_HEIGHT {
            return Err(Box::new(
                HttpResponse::BadRequest()
                    .content_type(ContentType::plaintext())
                    .body(format!(
                        "Image dimensions exceed maximum allowed ({MAX_WIDTH}x{MAX_HEIGHT})"
                    )),
            ));
        }
        if let Err(err) = pixel_ratios.check(self.scale) {
            return Err(Box::new(
                HttpResponse::BadRequest()
                    .content_type(ContentType::plaintext())
                    .body(err.to_string()),
            ));
        }
        Ok(self)
    }
}

impl FromStr for SizeRequest {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (dims, scale) = if let Some((dims, scale_str)) = s.split_once('@') {
            let scale_str = scale_str.strip_suffix('x').unwrap_or(scale_str);
            let scale = scale_str.parse().map_err(|_err| "scale")?;
            (dims, scale)
        } else {
            (s, NonZeroU8::MIN)
        };
        let (w_str, h_str) = dims.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
        let width: u32 = w_str.parse().map_err(|_err| "width")?;
        let height: u32 = h_str.parse().map_err(|_err| "height")?;
        Ok(Self { width, height, scale })
    }
}

impl<'de> Deserialize<'de> for SizeRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = <String as Deserialize>::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Render a static map image at an arbitrary camera into `{size}.{format}`.
#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        get,
        path = "/style/{style_id}/static/{camera}/{size}.{format}",
        params(StaticImagePath),
        responses(
            (status = 200, description = "Rendered static map image", content(
                ("image/png"),
                ("image/jpeg"),
                ("image/webp"),
            )),
            (status = 400, description = "Invalid params or size, or a pixel ratio not listed in `pixel_ratios`"),
            (status = 403, description = "Rendering is disabled"),
            (status = 404, description = "No matching style"),
            (status = 500, description = "Renderer or encoder failure"),
        ),
    )
)]
#[route("/style/{style_id}/static/{camera}/{size}.{format}", method = "GET")]
#[hotpath::measure]
pub async fn get_rendered_static_style(
    req: HttpRequest,
    path: Path<StaticImagePath>,
    styles: Data<StyleSources>,
    srv_config: Data<SrvConfig>,
    #[cfg(feature = "_tiles")] tiles: Data<crate::tile_source_manager::TileSourceManager>,
) -> HttpResponse {
    let own = OwnServer {
        req: &req,
        srv_config: &srv_config,
        #[cfg(feature = "_tiles")]
        tiles: &tiles,
    };
    handle_static_request(&path, &styles, own, empty_overlay()).await
}

#[derive(Deserialize, Debug)]
struct StaticJpgRedirectPath {
    style_id: String,
    camera: String,
    size: String,
}

/// `.jpeg` to `.jpg` 301 redirect (canonical name is `.jpg`).
#[route(
    "/style/{style_id}/static/{camera}/{size}.jpeg",
    method = "GET",
    method = "POST",
    method = "HEAD"
)]
pub async fn redirect_static_jpeg(path: Path<StaticJpgRedirectPath>) -> HttpResponse {
    static WARNING: DebouncedWarning = DebouncedWarning::new();
    let StaticJpgRedirectPath { style_id, camera, size } = path.as_ref();
    WARNING
        .once_per_hour(|| {
            warn!(
                style.id = %style_id,
                style.camera = %camera,
                style.size = %size,
                "Request to a .jpeg static image caused unnecessary redirect. Use .jpg to avoid extra round-trip latency."
            );
        })
        .await;
    let (style_id, camera, size) = (path_segment(style_id), path_segment(camera), path_segment(size));
    HttpResponse::MovedPermanently()
        .insert_header((LOCATION, format!("/style/{style_id}/static/{camera}/{size}.jpg")))
        .finish()
}

/// Render a static map image with optional vector overlays.
/// See [our documentation](https://maplibre.org/martin/sources-styles/) for
/// the supported overlay body -- a `GeoJSON` `FeatureCollection` with style
/// properties on each feature.
///
/// An empty or missing body renders the base map alone.
#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        post,
        path = "/style/{style_id}/static/{camera}/{size}.{format}",
        params(StaticImagePath),
        request_body(
            content = StaticStyleOverlay,
            content_type = "application/json",
            description = "GeoJSON FeatureCollection. Each feature's `properties` carries MapLibre canonical paint/layout property names (`circle-color`, `line-width`, `fill-color`, …). Unknown property keys are ignored.",
        ),
        responses(
            (status = 200, description = "Rendered static map image", content(
                ("image/png"),
                ("image/jpeg"),
                ("image/webp"),
            )),
            (status = 400, description = "Invalid params, size, or overlay body"),
            (status = 403, description = "Rendering is disabled"),
            (status = 404, description = "No matching style"),
            (status = 500, description = "Renderer or encoder failure"),
        ),
    )
)]
#[route("/style/{style_id}/static/{camera}/{size}.{format}", method = "POST")]
#[hotpath::measure]
pub async fn post_rendered_static_style(
    path: Path<StaticImagePath>,
    OverlayBody(overlays): OverlayBody,
    req: HttpRequest,
    styles: Data<StyleSources>,
    srv_config: Data<SrvConfig>,
    #[cfg(feature = "_tiles")] tiles: Data<crate::tile_source_manager::TileSourceManager>,
) -> HttpResponse {
    let own = OwnServer {
        req: &req,
        srv_config: &srv_config,
        #[cfg(feature = "_tiles")]
        tiles: &tiles,
    };
    handle_static_request(&path, &styles, own, overlays).await
}

/// The canonical "no overlay" spec: zero features, so `render_one`'s `is_empty`
/// short-circuit renders the untouched base map. Used for the GET path and for
/// an empty POST body.
fn empty_overlay() -> Arc<OverlaySpec> {
    Arc::new(OverlaySpec::default())
}

/// Actix extractor: empty body -> no overlays; otherwise parses the body as
/// a `GeoJSON` `FeatureCollection` (deserialized into [`OverlaySpec`]).
/// Malformed JSON or invalid styling values short-circuit the handler with a
/// 400 response.
struct OverlayBody(Arc<OverlaySpec>);

impl FromRequest for OverlayBody {
    type Error = actix_web::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        let fut = Bytes::from_request(req, payload);
        Box::pin(async move {
            let bytes = fut.await?;
            if bytes.is_empty() {
                return Ok(Self(empty_overlay()));
            }
            let spec = parse_overlay(&bytes).map_err(ErrorBadRequest)?;
            Ok(Self(Arc::new(spec)))
        })
    }
}

/// Camera resolved from a [`CameraRequest`]. WGS84 degrees.
struct Camera {
    center_lon: f64,
    center_lat: f64,
    zoom: f64,
    bearing: f64,
    pitch: f64,
}

/// What a static image needs to reach this Martin's own tiles, see [`render_style`].
struct OwnServer<'a> {
    req: &'a HttpRequest,
    srv_config: &'a SrvConfig,
    #[cfg(feature = "_tiles")]
    tiles: &'a crate::tile_source_manager::TileSourceManager,
}

/// Shared static-image pipeline; `overlays` is the empty spec for GET.
async fn handle_static_request(
    path: &StaticImagePath,
    styles: &StyleSources,
    own: OwnServer<'_>,
    overlays: Arc<OverlaySpec>,
) -> HttpResponse {
    let style_id = &path.style_id;
    let Some(style_path) = styles.style_json_path(style_id) else {
        return HttpResponse::NotFound()
            .content_type(ContentType::plaintext())
            .body("No such style exists");
    };

    let size = match path.size.validate(styles.pixel_ratios()) {
        Ok(size) => size,
        Err(resp) => return *resp,
    };

    let camera_req = match path.camera.validate() {
        Ok(c) => c,
        Err(resp) => return *resp,
    };

    let camera = resolve_camera(camera_req, size);

    debug!(
        lon = %camera.center_lon,
        lat = %camera.center_lat,
        zoom = %camera.zoom,
        w = %size.width,
        h = %size.height,
        scale = %size.scale,
        "Rendering static image"
    );

    let style = render_style(
        style_path,
        own.req,
        own.srv_config,
        #[cfg(feature = "_tiles")]
        own.tiles,
    )
    .await;
    match render_with_overlays(styles, style, &camera, size, overlays).await {
        Ok(image) => encode_image_response(image, path.format, styles.png_max_colors(), styles.image_quality()).await,
        Err(resp) => *resp,
    }
}

fn rendering_disabled() -> HttpResponse {
    warn!("Failed to render static image because rendering is disabled");
    HttpResponse::Forbidden()
        .content_type(ContentType::plaintext())
        .body("Rendering is disabled")
}

fn resolve_camera(camera: CameraRequest, size: SizeRequest) -> Camera {
    match camera {
        CameraRequest::Center {
            lon,
            lat,
            zoom,
            bearing,
            pitch,
        } => Camera {
            center_lon: lon,
            center_lat: lat,
            zoom,
            bearing,
            pitch,
        },
        CameraRequest::BoundingBox {
            min_lon,
            min_lat,
            max_lon,
            max_lat,
        } => {
            let (clon, clat, z) = bbox_to_center_zoom(min_lon, min_lat, max_lon, max_lat, size.width, size.height);
            Camera {
                center_lon: clon,
                center_lat: clat,
                zoom: z,
                bearing: 0.0,
                pitch: 0.0,
            }
        }
    }
}

/// Center + zoom that frames a bbox within `width × height` pixels.
fn bbox_to_center_zoom(
    min_lon: f64,
    min_lat: f64,
    max_lon: f64,
    max_lat: f64,
    width: u32,
    height: u32,
) -> (f64, f64, f64) {
    let center_lon = f64::midpoint(min_lon, max_lon);
    let center_lat = f64::midpoint(min_lat, max_lat);

    let (west, south) = wgs84_to_webmercator(min_lon, min_lat);
    let (east, north) = wgs84_to_webmercator(max_lon, max_lat);

    let mercator_width = east - west;
    let mercator_height = north - south;

    if mercator_width.abs() < 1e-10 && mercator_height.abs() < 1e-10 {
        return (center_lon, center_lat, 14.0);
    }

    let zoom_for = |range: f64, px: u32| {
        if range.abs() < 1e-10 {
            20.0
        } else {
            (EARTH_CIRCUMFERENCE * f64::from(px) / (256.0 * range)).log2()
        }
    };

    let zoom = zoom_for(mercator_width, width)
        .min(zoom_for(mercator_height, height))
        .max(0.0);

    (center_lon, center_lat, zoom)
}

async fn render_with_overlays(
    styles: &StyleSources,
    style: RenderStyle,
    camera: &Camera,
    size: SizeRequest,
    overlays: Arc<OverlaySpec>,
) -> Result<martin_core::styles::StaticImage, Box<HttpResponse>> {
    use martin_core::styles::StyleError;

    // The renderer multiplies (width, height) by pixel_ratio internally, so
    // pass the *logical* size - not size × scale - to avoid double-scaling.
    let params = RenderParams::new(style, camera.center_lat, camera.center_lon, camera.zoom)
        .with_size(size.width, size.height, size.scale)
        .with_orientation(camera.bearing, camera.pitch)
        .with_overlays(overlays);
    styles.render_static(params).await.map_err(|e| {
        Box::new(match e {
            StyleError::RenderingIsDisabled => rendering_disabled(),
            StyleError::OverlayApply(err) => {
                warn!(error = %err, "Overlay application failed");
                HttpResponse::BadRequest()
                    .content_type(ContentType::plaintext())
                    .body(format!("Overlay application failed: {err}"))
            }
            other @ (StyleError::IoError(_)
            | StyleError::StyleLoadError { .. }
            | StyleError::RenderingError(_)
            | StyleError::Timeout { .. }
            | StyleError::GraphicsUnavailable { .. }
            | StyleError::FailedToSendRequest
            | StyleError::FailedToReceiveResponse
            | StyleError::RenderingPanicked) => {
                error!(error = %other, "Failed to render static image");
                HttpResponse::InternalServerError()
                    .content_type(ContentType::plaintext())
                    .body("Failed to render static image")
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use actix_web::body::to_bytes;
    use actix_web::dev::ServiceResponse;
    use actix_web::http::StatusCode;
    use actix_web::test::{TestRequest, call_service, init_service};
    use actix_web::{App, web};
    use martin_core::styles::{PixelRatios, StyleSources};
    use rstest::rstest;

    use super::*;

    fn one_style() -> (StyleSources, tempfile::NamedTempFile) {
        let file = tempfile::Builder::new().suffix(".json").tempfile().expect("tempfile");
        std::fs::write(file.path(), b"{}").expect("write style");
        let styles = StyleSources::default();
        styles.add_style("s".to_owned(), file.path().to_path_buf());
        (styles, file)
    }

    macro_rules! call {
        ($req:expr, $styles:expr) => {{
            let app = App::new()
                .app_data(web::Data::new($styles))
                .app_data(web::Data::new(SrvConfig::default()));
            #[cfg(feature = "_tiles")]
            let app = app.app_data(web::Data::new(crate::tile_source_manager::TileSourceManager::new(
                None,
                crate::config::file::OnInvalid::Abort,
            )));
            let app = init_service(
                app.service(get_rendered_static_style)
                    .service(post_rendered_static_style),
            )
            .await;
            call_service(&app, $req.to_request()).await
        }};
    }

    async fn body_text(resp: ServiceResponse) -> String {
        let bytes = to_bytes(resp.into_body()).await.expect("body");
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    fn get(uri: &str) -> TestRequest {
        TestRequest::get().uri(uri)
    }

    fn post(uri: &str) -> TestRequest {
        TestRequest::post().uri(uri)
    }

    #[actix_rt::test]
    async fn unknown_style_returns_404() {
        let resp = call!(get("/style/missing/static/0,0,1/100x100.png"), StyleSources::default());
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_text(resp).await, "No such style exists");
    }

    #[rstest]
    #[case::center("0,0,1")]
    #[case::center_with_bearing("0,0,1@45")]
    #[case::center_with_pitch("0,0,1@45,60")]
    #[case::center_negative("-122.4,37.8,12")]
    #[case::center_fractional_zoom("10.5,20.3,5.5")]
    #[case::bbox_world("-180,-90,180,90")]
    #[case::bbox_simple("-123,37,-122,38")]
    #[actix_rt::test]
    async fn valid_camera_reach_renderer(#[case] params: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/{params}/100x100.png")), styles);
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "params={params:?}");
    }

    #[rstest]
    #[case::garbage("invalid")]
    #[case::two_parts("1,2")]
    #[case::five_parts("1,2,3,4,5")]
    #[case::non_numeric_zoom("-122.4,37.8,abc")]
    #[case::non_numeric_lat("-122.4,abc,5")]
    #[case::non_numeric_bbox("a,b,c,d")]
    #[case::non_numeric_bearing("-122.4,37.8,12@abc")]
    #[case::non_numeric_pitch("-122.4,37.8,12@45,abc")]
    #[case::trailing_at("-122.4,37.8,12@")]
    #[actix_rt::test]
    async fn invalid_camera_returns_404(#[case] params: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/{params}/100x100.png")), styles);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "params={params:?}");
    }

    #[rstest]
    #[case::png("800x600.png")]
    #[case::jpeg_2x("800x600@2x.jpeg")]
    #[case::jpg("256x256.jpg")]
    #[case::webp("400x300.webp")]
    #[case::scale_no_x_suffix("512x512@2.png")]
    #[case::one_x("100x100@1x.png")]
    #[actix_rt::test]
    async fn valid_size_fmt_reaches_renderer(#[case] size: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/0,0,1/{size}")), styles);
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "size={size:?}");
    }

    #[rstest]
    #[case::unsupported_format("100x100.bmp")]
    #[case::no_x_separator("800.png")]
    #[case::non_numeric_dim("axb.png")]
    #[case::empty_scale("800x600@.png")]
    #[case::non_numeric_scale("800x600@xyz.png")]
    #[case::fractional_scale("100x100@1.5x.png")]
    #[case::zero_scale("100x100@0x.png")]
    #[case::negative_scale("100x100@-2x.png")]
    #[case::nan_scale("100x100@nanx.png")]
    #[case::inf_scale("100x100@infx.png")]
    #[case::scale_past_u8("100x100@256x.png")]
    #[actix_rt::test]
    async fn invalid_size_fmt_returns_404(#[case] size: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/0,0,1/{size}")), styles);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "size={size:?}");
    }

    #[rstest]
    #[case::zero_width("0x100.png", "Image dimensions must be greater than zero")]
    #[case::zero_height("100x0.png", "Image dimensions must be greater than zero")]
    #[case::oversize_width("9999x100.png", "Image dimensions exceed maximum")]
    #[case::oversize_height("100x9999.png", "Image dimensions exceed maximum")]
    #[case::unserved_scale("100x100@3x.png", "Pixel ratio @3x is not served, only @1x, @2x")]
    #[case::oversize_scale("100x100@9x.png", "Pixel ratio @9x is not served, only @1x, @2x")]
    #[actix_rt::test]
    async fn dimension_violations_return_400_with_specific_message(#[case] size: &str, #[case] expected_prefix: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/0,0,1/{size}")), styles);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "size={size:?}");
        let body = body_text(resp).await;
        assert!(
            body.starts_with(expected_prefix),
            "size={size:?}: expected body to start with {expected_prefix:?}, got {body:?}"
        );
    }

    #[rstest]
    #[case::get_served(get("/style/s/static/0,0,1/100x100@3x.png"), StatusCode::FORBIDDEN)]
    #[case::get_unserved(get("/style/s/static/0,0,1/100x100@2x.png"), StatusCode::BAD_REQUEST)]
    #[case::get_unsuffixed_unserved(get("/style/s/static/0,0,1/100x100.png"), StatusCode::BAD_REQUEST)]
    #[case::post_unserved(post("/style/s/static/0,0,1/100x100@2x.png"), StatusCode::BAD_REQUEST)]
    #[actix_rt::test]
    async fn only_configured_pixel_ratios_reach_renderer(#[case] req: TestRequest, #[case] status: StatusCode) {
        let (mut styles, _f) = one_style();
        styles.set_pixel_ratios(PixelRatios::try_from(vec![3]).expect("valid"));
        let resp = call!(req, styles);
        assert_eq!(resp.status(), status);
    }

    #[rstest]
    #[case::inverted_lon("10,0,-10,5")]
    #[case::inverted_lat("0,5,1,-5")]
    #[actix_rt::test]
    async fn inverted_bbox_returns_400(#[case] params: &str) {
        let (styles, _f) = one_style();
        let resp = call!(get(&format!("/style/s/static/{params}/200x200.png")), styles);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "params={params:?}");
        let body = body_text(resp).await;
        assert!(
            body.starts_with("Bounding box"),
            "params={params:?}: expected body to start with \"Bounding box\", got {body:?}"
        );
    }

    #[actix_rt::test]
    async fn post_unknown_style_returns_404() {
        let resp = call!(post("/style/missing/static/0,0,1/100x100.png"), StyleSources::default());
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_text(resp).await, "No such style exists");
    }

    #[actix_rt::test]
    async fn post_empty_body_reaches_renderer() {
        let (styles, _f) = one_style();
        let resp = call!(post("/style/s/static/0,0,1/100x100.png"), styles);
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[actix_rt::test]
    async fn post_inverted_bbox_returns_400() {
        let (styles, _f) = one_style();
        let resp = call!(post("/style/s/static/10,0,-10,5/200x200.png"), styles);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_text(resp).await;
        assert!(
            body.starts_with("Bounding box"),
            "expected body to start with \"Bounding box\", got {body:?}"
        );
    }

    #[actix_rt::test]
    async fn post_malformed_body_returns_400() {
        let (styles, _f) = one_style();
        let resp = call!(
            post("/style/s/static/0,0,1/100x100.png")
                .insert_header(("content-type", "application/json"))
                .set_payload("{not json"),
            styles
        );
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(resp).await.starts_with("Invalid JSON overlay body"));
    }
}
