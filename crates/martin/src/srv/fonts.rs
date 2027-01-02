use actix_middleware_etag::Etag;
use actix_web::error::ErrorInternalServerError;
use actix_web::http::header::{
    AcceptEncoding, CONTENT_ENCODING, ContentEncoding, Encoding as HeaderEnc, LOCATION, VARY,
};
use actix_web::web::{Bytes, Data, Path};
use actix_web::{HttpMessage as _, HttpRequest, HttpResponse, Result as ActixResult, middleware, route, routes};
use martin_core::cache::CacheKey as _;
use martin_core::fonts::{FontError, FontSources, OptFontCache};
use martin_tile_utils::{Encoding, encode_brotli_q6, encode_gzip, encode_zlib, encode_zstd};
use serde::Deserialize;
use tracing::{instrument, warn};

use crate::srv::server::{DebouncedWarning, map_error, path_segment};

#[derive(Deserialize, Debug)]
#[cfg_attr(feature = "unstable-schemas", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "unstable-schemas", into_params(parameter_in = Path))]
struct FontRequest {
    fontstack: String,
    start: u32,
    end: u32,
}

#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        get,
        path = "/font/{fontstack}/{start}-{end}",
        params(FontRequest),
        responses(
            (status = 200, description = "Glyph PBF range", content_type = "application/x-protobuf"),
            (status = 400, description = "Invalid glyph range"),
            (status = 404, description = "No matching font"),
        ),
    )
)]
#[route(
    "/font/{fontstack}/{start}-{end}",
    method = "GET",
    method = "HEAD",
    wrap = "Etag::default()"
)]
#[hotpath::measure]
#[instrument(
    level = "debug",
    skip_all,
    fields(
        font.fontstack = %path.fontstack,
        font.range.start = path.start,
        font.range.end = path.end,
    ),
    err(Debug),
)]
pub async fn get_font(
    req: HttpRequest,
    path: Path<FontRequest>,
    fonts: Data<FontSources>,
    cache: Data<OptFontCache>,
) -> ActixResult<HttpResponse> {
    let Some(encoding) = negotiate_encoding(req.get_header::<AcceptEncoding>()) else {
        return Ok(HttpResponse::NotAcceptable()
            .insert_header((VARY, "accept-encoding"))
            .body("br, gzip, deflate, zstd"));
    };
    let data = if let Some(cache) = cache.as_ref() {
        let key = fonts
            .cache_key(&path.fontstack, path.start, path.end)
            .map_err(|e| map_font_error(&e))?;
        let served = (encoding != Encoding::Uncompressed).then(|| key.clone().with_encoding(encoding));
        if let Some(served) = &served
            && let Some(data) = cache.get(served).await
        {
            served.record_outcome(true);
            data
        } else {
            let glyphs = cache
                .get_or_insert(key, async || {
                    fonts
                        .get_font_range(&path.fontstack, path.start, path.end)
                        .map(Bytes::from)
                })
                .await
                .map_err(|e| map_font_error(e.as_ref()))?;
            let data = compress(glyphs, encoding).await?;
            if let Some(served) = served {
                cache.insert(served, data.clone()).await;
            }
            data
        }
    } else {
        let glyphs = fonts
            .get_font_range(&path.fontstack, path.start, path.end)
            .map_err(|e| map_font_error(&e))?;
        compress(glyphs.into(), encoding).await?
    };
    let mut response = HttpResponse::Ok();
    response
        .content_type("application/x-protobuf")
        .insert_header((VARY, "accept-encoding"));
    if let Some(coding) = encoding.compression() {
        response.insert_header((CONTENT_ENCODING, coding));
    }
    Ok(response.body(data))
}

/// Lists the available fontstacks as a JSON array of names.
///
/// Editors such as Maputnik derive this URL from the glyphs template
/// (`/font/{fontstack}/{range}` becomes `/font.json`) to offer a font choice;
/// the same names are published in detail by the `/catalog` endpoint.
#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        get,
        path = "/font.json",
        responses((status = 200, description = "List of available fontstacks", body = [String])),
    )
)]
#[route(
    "/font.json",
    method = "GET",
    method = "HEAD",
    wrap = "Etag::default()",
    wrap = "middleware::Compress::default()"
)]
#[hotpath::measure]
pub async fn get_fontstacks(fonts: Data<FontSources>) -> HttpResponse {
    HttpResponse::Ok().json(fonts.get_fontstacks())
}

/// The content codings a glyph range can be served in.
const SUPPORTED_ENCODINGS: &[HeaderEnc] = &[
    HeaderEnc::identity(),
    HeaderEnc::brotli(),
    HeaderEnc::gzip(),
    HeaderEnc::deflate(),
    HeaderEnc::zstd(),
];

/// The encoding a glyph range is served in, `None` when the client accepts none of them.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "actix's ContentEncoding is #[non_exhaustive]; identity and unknown codings are served as-is"
)]
fn negotiate_encoding(accept: Option<AcceptEncoding>) -> Option<Encoding> {
    let Some(accept) = accept else {
        return Some(Encoding::Uncompressed);
    };
    Some(match accept.negotiate(SUPPORTED_ENCODINGS.iter())? {
        HeaderEnc::Known(ContentEncoding::Brotli) => Encoding::Brotli,
        HeaderEnc::Known(ContentEncoding::Gzip) => Encoding::Gzip,
        HeaderEnc::Known(ContentEncoding::Deflate) => Encoding::Zlib,
        HeaderEnc::Known(ContentEncoding::Zstd) => Encoding::Zstd,
        _ => Encoding::Uncompressed,
    })
}

/// Compresses a glyph range into `encoding` on the blocking thread pool.
async fn compress(glyphs: Bytes, encoding: Encoding) -> ActixResult<Bytes> {
    let encode: fn(&[u8]) -> std::io::Result<Vec<u8>> = match encoding {
        Encoding::Gzip => encode_gzip,
        Encoding::Zlib => encode_zlib,
        Encoding::Brotli => encode_brotli_q6,
        Encoding::Zstd => encode_zstd,
        Encoding::Uncompressed | Encoding::Internal => return Ok(glyphs),
    };
    tokio::task::spawn_blocking(move || encode(&glyphs))
        .await
        .map_err(ErrorInternalServerError)?
        .map(Bytes::from)
        .map_err(ErrorInternalServerError)
}

/// Redirect `/fonts/{fontstack}/{start}-{end}` to `/font/{fontstack}/{start}-{end}` (HTTP 301)
#[route("/fonts/{fontstack}/{start}-{end}", method = "GET", method = "HEAD")]
pub async fn redirect_fonts(path: Path<FontRequest>) -> HttpResponse {
    static WARNING: DebouncedWarning = DebouncedWarning::new();

    WARNING
        .once_per_hour(|| {
            warn!(
                font.fontstack = %path.fontstack,
                font.start = path.start,
                font.end = path.end,
                "Request to /fonts caused unnecessary redirect. Use /font to avoid extra round-trip latency."
            );
        })
        .await;

    HttpResponse::MovedPermanently()
        .insert_header((
            LOCATION,
            format!("/font/{}/{}-{}", path_segment(&path.fontstack), path.start, path.end),
        ))
        .finish()
}

#[derive(Deserialize, Debug)]
struct FontExtRequest {
    fontstack: String,
    start: u32,
    end: u32,
    ext: String,
}

/// Redirect `/font/{fontstack}/{start}-{end}.{extension}` to `/font/{fontstack}/{start}-{end}` (HTTP 301)
#[routes]
#[get("/font/{fontstack}/{start}-{end}.{ext}")]
#[head("/font/{fontstack}/{start}-{end}.{ext}")]
#[get("/fonts/{fontstack}/{start}-{end}.{ext}")]
#[head("/fonts/{fontstack}/{start}-{end}.{ext}")]
pub async fn redirect_font_ext(path: Path<FontExtRequest>) -> HttpResponse {
    static WARNING: DebouncedWarning = DebouncedWarning::new();
    let FontExtRequest {
        fontstack,
        start,
        end,
        ext,
    } = path.as_ref();

    WARNING
        .once_per_hour(|| {
            warn!(
                font.fontstack = %fontstack,
                font.start = start,
                font.end = end,
                font.extension = %ext,
                "Request to a font with a file extension caused unnecessary redirect. Omit the extension to avoid extra round-trip latency."
            );
        })
        .await;

    HttpResponse::MovedPermanently()
        .insert_header((LOCATION, format!("/font/{}/{start}-{end}", path_segment(fontstack))))
        .finish()
}

pub fn map_font_error(e: &FontError) -> actix_web::Error {
    map_error(e)
}
