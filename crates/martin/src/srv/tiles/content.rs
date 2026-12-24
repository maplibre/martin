use std::cmp::Reverse;
use std::num::NonZero;
use std::sync::{Arc, LazyLock};

use actix_http::ContentEncoding;
use actix_http::header::Quality;
use actix_web::error::ErrorNotAcceptable;
use actix_web::http::header::{
    Accept, AcceptEncoding, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, Encoding as HeaderEnc, EntityTag,
    HeaderValue, IfNoneMatch, LOCATION, Preference, VARY,
};
use actix_web::web::{Data, Path, Query};
use actix_web::{HttpMessage as _, HttpRequest, HttpResponse, Result as ActixResult, route};
use compact_str::CompactString;
use futures::stream::{self, StreamExt as _, TryStreamExt as _};
use martin_core::SourceId;
use martin_core::cache::CacheKey as _;
use martin_core::tiles::{BoxedSource, MartinCoreError, Tile, TileCache, TileCacheKey, UrlQuery};
use martin_tile_utils::{
    Encoding, Format, TileCoord, TileInfo, decode_brotli, decode_gzip, decode_zlib, decode_zstd, encode_brotli_q6,
    encode_gzip, encode_zlib, encode_zstd,
};
use serde::Deserialize;
use smallvec::SmallVec;
use tokio::sync::Semaphore;
use tracing::{instrument, warn};

use crate::config::args::PreferredEncoding;
#[cfg(feature = "processing")]
use crate::config::file::ResolvedContour;
#[cfg(feature = "processing")]
use crate::config::file::ResolvedHillshade;
use crate::config::file::driver::Sink as _;
use crate::config::file::srv::SrvConfig;
use crate::config::file::{MltConversion, MvtConversion, ResolvedProcess};
use crate::reload::{NewSource, ReloadAdvisory};
use crate::source::{SourceEntry, SourceList};
use crate::srv::TileError;
use crate::srv::server::{DebouncedWarning, path_segment};
#[cfg(feature = "processing")]
use crate::srv::tiles::process::terrain::{ContourTraceError, HillshadeBakeError, bake_hillshade, trace_contour};
use crate::srv::tiles::process::transcode::{TranscodeError, apply_pre_cache_processors, transcodes};
use crate::tile_source_manager::TileSourceManager;

/// Maximum number of source tiles fetched concurrently for one composite response.
const MAX_CONCURRENT_TILE_FETCHES: usize = 32;

const SUPPORTED_ENC: &[HeaderEnc] = &[
    HeaderEnc::gzip(),
    HeaderEnc::brotli(),
    HeaderEnc::zstd(),
    // Deflate omitted since most clients don't support it.
    HeaderEnc::identity(),
];

#[derive(Deserialize, Clone)]
#[cfg_attr(feature = "unstable-schemas", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "unstable-schemas", into_params(parameter_in = Path))]
pub struct TileRequest {
    source_ids: String,
    z: u8,
    x: u32,
    y: u32,
}

#[cfg_attr(
    feature = "unstable-schemas",
    utoipa::path(
        get,
        path = "/{source_ids}/{z}/{x}/{y}",
        params(TileRequest),
        responses(
            (status = 200, description = "Encoded vector or raster tile"),
            (status = 204, description = "Source(s) returned an empty tile"),
            (status = 304, description = "ETag matched If-None-Match"),
            (status = 404, description = "No matching source"),
            (status = 406, description = "No supported tile format in Accept header"),
        ),
    )
)]
#[route("/{source_ids}/{z}/{x}/{y}", method = "GET", method = "HEAD")]
#[hotpath::measure]
#[instrument(
    level = "debug",
    skip_all,
    fields(
        source.ids = %path.source_ids,
        tile.z = path.z,
        tile.x = path.x,
        tile.y = path.y,
    ),
    err(Debug),
)]
pub async fn get_tile(
    req: HttpRequest,
    srv_config: Data<SrvConfig>,
    path: Path<TileRequest>,
    manager: Data<TileSourceManager>,
) -> ActixResult<HttpResponse> {
    let xyz = TileCoord::new_unchecked(path.z, path.x, path.y);
    serve_tile(&req, &srv_config, &manager, &path.source_ids, xyz).await
}

/// The response to a request for tile `xyz` of `source_ids`, as every tile route answers it.
pub async fn serve_tile(
    req: &HttpRequest,
    srv_config: &SrvConfig,
    manager: &TileSourceManager,
    source_ids: &str,
    xyz: TileCoord,
) -> ActixResult<HttpResponse> {
    let headers = TileRequestHeaders {
        accepted_formats: parse_accept(req.get_header::<Accept>())?,
        accept_enc: req.get_header::<AcceptEncoding>(),
        if_none_match: req.get_header::<IfNoneMatch>(),
        preferred_enc: srv_config.preferred_encoding,
    };
    manager.wait_for_sources(source_ids).await;
    let src = DynTileSource::new(manager, source_ids, Some(xyz.z()), req.query_string(), headers)?;

    src.get_http_response(xyz).await
}

/// `"{tag}"` as a header value, built with a single allocation.
fn quoted_header_value(tag: &str) -> ActixResult<HeaderValue> {
    let mut buf = Vec::with_capacity(tag.len() + 2);
    buf.push(b'"');
    buf.extend_from_slice(tag.as_bytes());
    buf.push(b'"');
    HeaderValue::from_maybe_shared(buf).map_err(actix_web::error::ErrorInternalServerError)
}

/// Parsed request headers for tile serving.
#[derive(Debug, Default, Clone)]
pub struct TileRequestHeaders {
    /// Formats the client will accept, parsed from the `Accept` header.
    pub accepted_formats: AcceptedFormats,
    pub accept_enc: Option<AcceptEncoding>,
    pub if_none_match: Option<IfNoneMatch>,
    pub preferred_enc: Option<PreferredEncoding>,
}

/// The formats a client will accept, parsed from the `Accept` header.
///
/// A `*/*` wildcard is a fallback rather than a short-circuit: an explicitly named
/// type is more specific than the wildcard and wins over it regardless of quality,
/// so [`allow_any`](Self::allow_any) only decides what happens when none of the
/// [`preferred`](Self::preferred) formats can be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedFormats {
    /// The explicitly named formats, most preferred first.
    /// `image/*` is expanded into all image formats.
    pub preferred: SmallVec<[Format; 4]>,
    /// Whether a format outside `preferred` may be served, i.e. the header carried a `*/*`.
    pub allow_any: bool,
}

impl AcceptedFormats {
    /// Any format is acceptable: no `Accept` header, an empty one, or a bare `*/*`.
    pub const ANY: Self = Self {
        preferred: SmallVec::new_const(),
        allow_any: true,
    };
}

impl Default for AcceptedFormats {
    fn default() -> Self {
        Self::ANY
    }
}

/// Parse the `Accept` header into the formats the client will accept.
///
/// Items with `q=0` are dropped, the remaining explicit types are ordered by
/// descending quality (ties keep the header's order), and `image/*` is expanded
/// into all image formats. A `*/*` sets [`AcceptedFormats::allow_any`].
///
/// Returns [`AcceptedFormats::ANY`] when the header is absent or empty.
///
/// Returns `Err(406)` if
/// - the header is present but names neither a recognized tile format nor a wildcard.
fn parse_accept(accept: Option<Accept>) -> ActixResult<AcceptedFormats> {
    let Some(accept) = accept else {
        return Ok(AcceptedFormats::ANY);
    };
    if accept.0.is_empty() {
        return Ok(AcceptedFormats::ANY);
    }
    let mut allow_any = false;
    let mut weighted: SmallVec<[(Quality, Format); 4]> = SmallVec::new();
    for qi in &accept.0 {
        if qi.quality == Quality::ZERO {
            continue;
        }
        let mt = &qi.item;
        let (supertype, subtype) = (mt.type_().as_str(), mt.subtype().as_str());
        match (supertype, subtype) {
            ("*", "*") => allow_any = true,
            ("image", "*") => {
                weighted.extend(Format::IMAGE_FORMATS.iter().map(|f| (qi.quality, *f)));
            }
            _ => {
                if let Some(fmt) = Format::from_content_type(supertype, subtype) {
                    weighted.push((qi.quality, fmt));
                }
            }
        }
    }
    if weighted.is_empty() && !allow_any {
        return Err(ErrorNotAcceptable(
            "Accept header does not contain any supported tile format",
        ));
    }
    weighted.sort_by_key(|(quality, _)| Reverse(*quality));
    Ok(AcceptedFormats {
        preferred: weighted.into_iter().map(|(_, format)| format).collect(),
        allow_any,
    })
}

#[derive(Deserialize, Clone)]
pub struct RedirectTileRequest {
    ids: String,
    z: u8,
    x: u32,
    y: u32,
    ext: String,
}

/// Redirect `/{source_ids}/{z}/{x}/{y}.{extension}` to `/{source_ids}/{z}/{x}/{y}` (HTTP 301)
/// Registered before main tile route to match more specific pattern first
#[route("/{ids}/{z}/{x}/{y}.{ext}", method = "GET", method = "HEAD")]
pub async fn redirect_tile_ext(
    req: HttpRequest,
    path: Path<RedirectTileRequest>,
    srv_config: Data<SrvConfig>,
) -> HttpResponse {
    static WARNING: DebouncedWarning = DebouncedWarning::new();
    let RedirectTileRequest { ids, z, x, y, ext } = path.as_ref();

    WARNING
        .once_per_hour(|| {
            warn!(
                source.ids = %ids,
                tile.coord = %format!("{z}/{x}/{y}"),
                tile.extension = %ext,
                "Request to a tile with a file extension caused unnecessary redirect. Omit the extension to avoid extra round-trip latency."
            );
        })
        .await;

    redirect_tile_with_query(ids, *z, *x, *y, req.query_string(), srv_config.route_prefix.as_deref())
}

/// Redirect `/tiles/{source_ids}/{z}/{x}/{y}` to `/{source_ids}/{z}/{x}/{y}` (HTTP 301)
#[route("/tiles/{source_ids}/{z}/{x}/{y}", method = "GET", method = "HEAD")]
pub async fn redirect_tiles(req: HttpRequest, path: Path<TileRequest>, srv_config: Data<SrvConfig>) -> HttpResponse {
    static WARNING: DebouncedWarning = DebouncedWarning::new();
    let TileRequest { source_ids, z, x, y } = path.as_ref();

    WARNING
        .once_per_hour(|| {
            warn!(
                source.ids = %source_ids,
                tile.coord = %format!("{z}/{x}/{y}"),
                "Request to /tiles caused unnecessary redirect. Omit the /tiles prefix to avoid extra round-trip latency."
            );
        })
        .await;

    redirect_tile_with_query(
        source_ids,
        *z,
        *x,
        *y,
        req.query_string(),
        srv_config.route_prefix.as_deref(),
    )
}

/// Helper function to create a 301 redirect for tiles with query string preservation
fn redirect_tile_with_query(
    source_ids: &str,
    z: u8,
    x: u32,
    y: u32,
    query_string: &str,
    route_prefix: Option<&str>,
) -> HttpResponse {
    let source_ids = path_segment(source_ids);
    let location = if let Some(prefix) = route_prefix {
        format!("{prefix}/{source_ids}/{z}/{x}/{y}")
    } else {
        format!("/{source_ids}/{z}/{x}/{y}")
    };
    let location = if query_string.is_empty() {
        location
    } else {
        format!("{location}?{query_string}")
    };
    HttpResponse::MovedPermanently()
        .insert_header((LOCATION, location))
        .finish()
}

/// Which vector transcodes every source of one request will actually perform.
///
/// A source opts out with `convert_to_mlt: disabled` / `convert_to_mvt: disabled`,
/// and a composite is merged into a single format, so a target is only negotiable
/// when all of the request's sources encode it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TranscodeTargets {
    to_mlt: bool,
    to_mvt: bool,
}

impl TranscodeTargets {
    fn of(sources: &[SourceEntry]) -> Self {
        Self {
            to_mlt: sources
                .iter()
                .all(|SourceEntry { process: pc, .. }| matches!(pc.mlt, MltConversion::Encode(_))),
            to_mvt: sources
                .iter()
                .all(|SourceEntry { process: pc, .. }| pc.mvt == MvtConversion::Encode),
        }
    }
}

pub struct DynTileSource<'a> {
    pub sources: SourceList,
    pub info: TileInfo,
    /// The request's query string and its parsed form, when the request carried one.
    pub query: Option<(&'a str, UrlQuery)>,
    /// Whether the resolved sources take their parameters from that query.
    use_url_query: bool,
    /// The format requested via the `Accept` header.
    /// `None` means no `Accept` header was present (or it was a wildcard).
    pub accepted_format: Option<Format>,
    pub headers: TileRequestHeaders,
    pub cache: Option<&'a TileCache>,
    pub manager: &'a TileSourceManager,
}

impl<'a> DynTileSource<'a> {
    #[hotpath::measure]
    pub fn new(
        manager: &'a TileSourceManager,
        source_ids: &str,
        zoom: Option<u8>,
        query: &'a str,
        headers: TileRequestHeaders,
    ) -> Result<Self, TileError> {
        let tile_sources = manager.tile_sources();
        let resolved = tile_sources.get_sources(source_ids, zoom)?;
        let cache = manager.tile_cache().as_ref();

        if resolved.sources.is_empty() {
            let z = zoom.expect("sources are only filtered out when a zoom is requested");
            let supported = tile_sources
                .expand_ids(source_ids)
                .iter()
                .filter_map(|id| {
                    let SourceEntry { source: src, .. } = tile_sources.get_source(id).ok()?;
                    let tj = src.get_tilejson();
                    Some(match (tj.minzoom, tj.maxzoom) {
                        (Some(lo), Some(hi)) => format!("{id} supports zoom {lo}-{hi}"),
                        (Some(lo), None) => format!("{id} supports zoom {lo} and above"),
                        (None, Some(hi)) => format!("{id} supports zoom up to {hi}"),
                        (None, None) => id.to_owned(),
                    })
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Err(TileError::ZoomOutOfRange { zoom: z, supported });
        }

        let accepted_format = Self::resolve_accepted_format(
            &headers.accepted_formats,
            resolved.info.format,
            TranscodeTargets::of(&resolved.sources),
        )?;

        let query = if query.is_empty() {
            None
        } else {
            Some((query, Query::<UrlQuery>::from_query(query)?.into_inner()))
        };

        Ok(Self {
            sources: resolved.sources,
            info: resolved.info,
            query,
            use_url_query: resolved.use_url_query,
            accepted_format,
            headers,
            cache,
            manager,
        })
    }

    /// Checks the pre-parsed accepted formats against the source format.
    ///
    /// Serving the source format verbatim beats transcoding, so it is tried first
    /// even when a convertible format was requested with a higher quality.
    /// The pre-cache pipeline can transcode between MVT and MLT, so a request
    /// accepting the opposite vector format resolves to that target - but only
    /// when every source of the request is configured to perform that transcode,
    /// since a target nobody encodes would otherwise be answered with the source
    /// format's bytes under the requested format's content type.
    /// A `*/*` wildcard is the last resort: it serves the source format as-is,
    /// which is also what a request without an `Accept` header gets. A client that
    /// named nothing but formats this request cannot produce gets a 406.
    fn resolve_accepted_format(
        accepted: &AcceptedFormats,
        source_format: Format,
        transcodes: TranscodeTargets,
    ) -> Result<Option<Format>, TileError> {
        let formats = &accepted.preferred;
        if formats.contains(&source_format) {
            return Ok(Some(source_format));
        }
        if source_format == Format::Mvt && formats.contains(&Format::Mlt) && transcodes.to_mlt {
            return Ok(Some(Format::Mlt));
        }
        if source_format == Format::Mlt && formats.contains(&Format::Mvt) && transcodes.to_mvt {
            return Ok(Some(Format::Mvt));
        }
        if accepted.allow_any {
            return Ok(None);
        }
        Err(TileError::UnacceptableFormat(source_format))
    }

    #[hotpath::measure]
    #[instrument(
        level = "debug",
        skip_all,
        fields(tile.z = xyz.z(), tile.x = xyz.x(), tile.y = xyz.y()),
        err(Debug),
    )]
    pub async fn get_http_response(&self, xyz: TileCoord) -> ActixResult<HttpResponse> {
        if let Some(SourceEntry { source, .. }) = self
            .sources
            .iter()
            .find(|SourceEntry { source, .. }| !source.tile_grid().is_valid(xyz.z(), xyz.x(), xyz.y()))
        {
            return Err(TileError::OutsideGrid {
                xyz,
                grid: source.tile_grid().id().to_owned(),
                source_id: source.get_id().to_owned(),
            }
            .into());
        }
        let tile = self.get_tile_content(xyz).await?;
        if tile.data.is_empty() {
            return Ok(HttpResponse::NoContent().finish());
        }
        // An empty etag means the tile couldn't be identified from its inputs;
        // omit the header rather than send `ETag: ""`, which would let clients
        // treat unrelated tiles as identical.
        let etag = (!tile.etag.is_empty()).then_some(tile.etag.as_str());

        if let (Some(if_none_match), Some(etag)) = (&self.headers.if_none_match, etag) {
            let dominated_by = match if_none_match {
                IfNoneMatch::Any => true,
                IfNoneMatch::Items(items) => {
                    let etag = EntityTag::new_strong(etag.to_owned());
                    items.iter().any(|e| e.weak_eq(&etag))
                }
            };
            if dominated_by {
                return Ok(HttpResponse::NotModified()
                    .insert_header((VARY, HeaderValue::from_static("accept-encoding")))
                    .finish());
            }
        }

        let mut response = HttpResponse::Ok();
        response.insert_header((CONTENT_TYPE, HeaderValue::from_static(tile.info.format.content_type())));
        if let Some(etag) = etag {
            response.insert_header((ETAG, quoted_header_value(etag)?));
        }
        if let Some(val) = tile.info.encoding.compression() {
            response.insert_header((CONTENT_ENCODING, HeaderValue::from_static(val)));
        }
        response.insert_header((VARY, HeaderValue::from_static("accept-encoding")));
        if let Some(cache_control) = self.cache_control_header() {
            response.insert_header((CACHE_CONTROL, cache_control));
        }
        Ok(response.body(tile.data))
    }

    /// The per-source `Cache-Control` value, when every source of this request agrees on one.
    fn cache_control_header(&self) -> Option<HeaderValue> {
        let mut configured = self
            .sources
            .iter()
            .map(|SourceEntry { process: pc, .. }| &pc.cache_control);
        let first = configured.next()?.as_ref()?;
        configured
            .all(|c| c.as_ref() == Some(first))
            .then(|| first.header_value())
    }

    #[hotpath::measure]
    #[instrument(
        level = "debug",
        skip_all,
        fields(
            tile.z = xyz.z(),
            tile.x = xyz.x(),
            tile.y = xyz.y(),
            sources.count = self.sources.len(),
        ),
        err(Display),
    )]
    pub async fn get_tile_content(&self, xyz: TileCoord) -> Result<Tile, TileError> {
        let served = self.served_key(xyz);
        if let Some((cache, key)) = &served
            && let Some(tile) = cache.get(key).await
        {
            key.record_outcome(true);
            return Ok(tile);
        }

        // One source is the overwhelmingly common case, and driving it through
        // `buffered()` costs a `FuturesOrdered` task node per request for no
        // concurrency. Await it directly instead; with a single tile `merge_tiles`
        // has nothing to join, so only its empty-tile and `recompress` steps apply.
        let (produced, tile) = if let [
            SourceEntry {
                id,
                source: s,
                process: pc,
            },
        ] = self.sources.as_slice()
        {
            let tile = self.get_tile_content_from_one_source(*id, s, pc, xyz).await?;
            let produced = Some(tile.info.encoding);
            let tile = if tile.is_empty() {
                Tile::new_hash_etag(Vec::new(), self.info)
            } else {
                self.recompress(tile).await?
            };
            (produced, tile)
        } else {
            let tiles: Vec<Tile> = stream::iter(&self.sources)
                .map(
                    |SourceEntry {
                         id,
                         source: s,
                         process: pc,
                     }| self.get_tile_content_from_one_source(*id, s, pc, xyz),
                )
                .buffered(MAX_CONCURRENT_TILE_FETCHES)
                .try_collect()
                .await?;

            (None, self.merge_tiles(tiles).await?)
        };
        // A response in the negotiated encoding earns an entry of its own, unless the produced one already is that response.
        if let Some((cache, key)) = served
            && produced != Some(tile.info.encoding)
            && self.negotiated_encoding() == Some(tile.info.encoding)
        {
            cache.insert(key, tile.clone()).await;
        }
        Ok(tile)
    }

    /// The key of this request's response in the encoding the client receives.
    /// `None` when the response is stitched after the cache, or not cached at all.
    fn served_key(&self, xyz: TileCoord) -> Option<(&'a TileCache, TileCacheKey)> {
        if self
            .sources
            .iter()
            .any(|SourceEntry { process: pc, .. }| pc.is_post_processed())
        {
            return None;
        }
        let cache = self.cache.filter(|_| {
            self.sources
                .iter()
                .all(|SourceEntry { source: s, .. }| s.cache_zoom().contains(xyz.z()))
        })?;
        let ids: SmallVec<[SourceId; 4]> = self.sources.iter().map(|entry| entry.id).collect();
        let key = TileCacheKey::new_request_dynamic(
            &ids,
            xyz,
            self.source_query().map(|q| q.0.into()),
            self.accepted_format,
            Some(self.negotiated_encoding()?),
        );
        Some((cache, key))
    }

    /// The encoding a tile is re-encoded into for this request.
    /// `None` when the `Accept-Encoding` header cannot be negotiated.
    fn negotiated_encoding(&self) -> Option<Encoding> {
        let Some(accept_enc) = &self.headers.accept_enc else {
            return Some(Encoding::Uncompressed);
        };
        let negotiated = self.decide_encoding(accept_enc).ok()?;
        Some(negotiated.and_then(to_encoding).unwrap_or(Encoding::Uncompressed))
    }

    async fn get_tile_content_from_one_source(
        &self,
        id: SourceId,
        s: &BoxedSource,
        pc: &ResolvedProcess,
        xyz: TileCoord,
    ) -> Result<Tile, TileError> {
        #[cfg(feature = "processing")]
        if let Some(settings) = self.resolve_hillshade(pc)? {
            return match bake_hillshade(s, id, settings, xyz, self.cache).await {
                Err(HillshadeBakeError::SourceNeedsReload) => {
                    let fresh_src = self.reload_source(s, pc).await?;
                    Ok(bake_hillshade(&fresh_src, id, settings, xyz, self.cache).await?)
                }
                result => Ok(result?),
            };
        }

        #[cfg(feature = "processing")]
        if let Some(settings) = self.resolve_contour(pc)? {
            let traced = match trace_contour(s, id, settings.clone(), xyz, self.cache).await {
                Err(ContourTraceError::SourceNeedsReload) => {
                    let fresh_src = self.reload_source(s, pc).await?;
                    trace_contour(&fresh_src, id, settings, xyz, self.cache).await?
                }
                result => result?,
            };
            return Ok(self.transcode(traced, pc).await?);
        }

        match self.fetch_tile_content_with_cache(id, s, pc, xyz).await {
            Err(ref e) if matches!(e.as_ref(), MartinCoreError::SourceNeedsReload) => {
                self.reload_source_and_retry_get_tile(id, s, pc, xyz).await
            }
            result => result.map_err(TileError::from),
        }
    }

    /// Reloads `s`, publishes the fresh instance, and hands it back.
    ///
    /// Publishing also invalidates the source's cached tiles, so a retry reads fresh data.
    async fn reload_source(&self, s: &BoxedSource, pc: &ResolvedProcess) -> Result<BoxedSource, TileError> {
        let fresh_src = s.try_reload().await?;
        warn!(source.id = s.get_id(), "Source modified; reloading");
        let advisory = ReloadAdvisory {
            updates: vec![NewSource {
                id: s.get_id().to_owned(),
                source: Ok(Arc::clone(&fresh_src)),
                process: pc.clone(),
                provenance: None,
            }],
            ..Default::default()
        };
        if let Err(e) = self.manager.apply_changes(advisory).await {
            warn!(source.id = s.get_id(), error = %e, "Failed to apply source update after reload");
        }
        Ok(fresh_src)
    }

    async fn reload_source_and_retry_get_tile(
        &self,
        id: SourceId,
        s: &BoxedSource,
        pc: &ResolvedProcess,
        xyz: TileCoord,
    ) -> Result<Tile, TileError> {
        let fresh_src = self.reload_source(s, pc).await?;
        self.fetch_tile_content_with_cache(id, &fresh_src, pc, xyz)
            .await
            .map_err(TileError::from)
    }

    async fn fetch_tile_content_with_cache(
        &self,
        id: SourceId,
        s: &BoxedSource,
        pc: &ResolvedProcess,
        xyz: TileCoord,
    ) -> Result<Tile, Arc<MartinCoreError>> {
        let cache_zoom = s.cache_zoom().contains(xyz.z());
        let src = Arc::clone(s);
        let key = |xyz| {
            TileCacheKey::new_request_dynamic(
                std::slice::from_ref(&id),
                xyz,
                self.source_query().map(|q| q.0.into()),
                self.accepted_format,
                None,
            )
        };
        let compute = || async move {
            #[cfg(feature = "postgres")]
            if let (Some(cache), true) = (self.cache, cache_zoom)
                && let Some(block) = src.get_tile_block(xyz).await?
            {
                return self.cache_neighbours(cache, xyz, block, key, pc).await;
            }
            let t = src.get_tile_with_etag(xyz, self.source_query().map(|q| &q.1)).await?;
            self.transcode(t, pc)
                .await
                .map_err(|e| MartinCoreError::OtherError(Box::new(e)))
        };
        if let (Some(cache), true) = (self.cache, cache_zoom) {
            cache.get_or_insert(key(xyz), compute).await
        } else {
            compute().await.map_err(Arc::new)
        }
    }

    /// Converts `tile` between MVT and MLT when the client accepts only the other format.
    async fn transcode(&self, tile: Tile, pc: &ResolvedProcess) -> Result<Tile, TranscodeError> {
        if !transcodes(tile.info.format, pc, self.accepted_format) {
            return Ok(tile);
        }
        let (pc, accepted) = (pc.clone(), self.accepted_format);
        run_cpu_bound(tile.data.len(), move || apply_pre_cache_processors(tile, &pc, accepted)).await
    }

    /// Caches every tile of a prefetched `block` but `xyz`, and returns that one.
    #[cfg(feature = "postgres")]
    async fn cache_neighbours(
        &self,
        cache: &TileCache,
        xyz: TileCoord,
        block: Vec<(TileCoord, Tile)>,
        key: impl Fn(TileCoord) -> TileCacheKey,
        pc: &ResolvedProcess,
    ) -> Result<Tile, MartinCoreError> {
        let mut requested = None;
        for (coord, tile) in block {
            let tile = self
                .transcode(tile, pc)
                .await
                .map_err(|e| MartinCoreError::OtherError(Box::new(e)))?;
            if coord == xyz {
                requested = Some(tile);
            } else {
                cache.insert(key(coord), tile).await;
            }
        }
        Ok(requested.expect("a prefetched block holds the tile it was rendered for"))
    }

    /// The query the sources read their own parameters from, `None` when they ignore it.
    pub(crate) fn source_query(&self) -> Option<&(&'a str, UrlQuery)> {
        self.query.as_ref().filter(|_| self.use_url_query)
    }

    /// Resolves this source's contour settings for the current request.
    /// Returns `None` when the source is not contoured.
    #[cfg(feature = "processing")]
    fn resolve_contour(&self, pc: &ResolvedProcess) -> Result<Option<ResolvedContour>, TileError> {
        let Some(settings) = pc.contour.clone() else {
            return Ok(None);
        };

        let Some((_, overrides)) = self.query.as_ref().filter(|_| settings.allow_request_overrides) else {
            return Ok(Some(settings));
        };
        let settings = settings
            .with_query_overrides(overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(ContourTraceError::from)?;
        Ok(Some(settings))
    }

    /// Resolves this source's hillshade settings for the current request.
    /// Returns `None` when the source is not hillshaded.
    #[cfg(feature = "processing")]
    fn resolve_hillshade(&self, pc: &ResolvedProcess) -> Result<Option<ResolvedHillshade>, TileError> {
        let Some(settings) = pc.hillshade else {
            return Ok(None);
        };

        let Some((_, overrides)) = self.query.as_ref().filter(|_| settings.allow_request_overrides) else {
            return Ok(Some(settings));
        };
        let settings = settings
            .with_query_overrides(overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(HillshadeBakeError::from)?;
        Ok(Some(settings))
    }

    async fn merge_tiles(&self, mut tiles: Vec<Tile>) -> Result<Tile, TileError> {
        let mut layer_count = 0;
        let mut last_non_empty_layer = 0;
        for (idx, tile) in tiles.iter().enumerate() {
            if !tile.is_empty() {
                layer_count += 1;
                last_non_empty_layer = idx;
            }
        }

        let tile = match layer_count {
            0 => return Ok(Tile::new_hash_etag(Vec::new(), self.info)),
            1 => tiles.swap_remove(last_non_empty_layer),
            _ => {
                // Pre-cache processors may have flipped a tile's format (e.g.
                // MVT->MLT), so resolve the merge target from the actual tiles
                // rather than the source's native `self.info`.
                let merged_info = tiles[last_non_empty_layer].info;
                // MVT and MLT layers are independent binary blobs that can be
                // concatenated to form a valid composite tile.
                let can_join = (merged_info.format == Format::Mvt || merged_info.format == Format::Mlt)
                    && tiles.iter().all(|t| t.info == merged_info);
                if !can_join {
                    return Err(TileError::UnmergeableTiles {
                        format: merged_info.format,
                        encoding: merged_info.encoding,
                    });
                }

                // Build combined etag before consuming tiles
                let total_etag_len: usize = tiles.iter().map(|t| t.etag.len()).sum();
                let mut combined_etag = String::with_capacity(total_etag_len);
                for tile in &tiles {
                    combined_etag.push_str(&tile.etag);
                }
                let combined_etag = CompactString::from(combined_etag);

                if matches!(merged_info.encoding, Encoding::Uncompressed | Encoding::Zstd) {
                    // Zstd decoders consume every frame, so frames concatenate as they are.
                    let data = tiles.into_iter().map(|t| t.data).collect::<Vec<_>>().concat();
                    Tile::new_with_etag(data, merged_info, combined_etag)
                } else {
                    // Brotli and zlib have no stream concatenation and browsers stop after the
                    // first gzip member, so decode, concat raw, and leave uncompressed for later recompression.
                    let mut combined = Vec::new();
                    for tile in tiles {
                        let decoded = decode(tile)?;
                        combined.extend_from_slice(&decoded.data);
                    }
                    Tile::new_with_etag(
                        combined,
                        TileInfo::new(merged_info.format, Encoding::Uncompressed),
                        combined_etag,
                    )
                }
            }
        };

        self.recompress(tile).await
    }

    /// Decide which encoding to use for the uncompressed tile data, based on the client's Accept-Encoding header
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "actix's ContentEncoding is #[non_exhaustive]; only the three encodings we can produce are tracked"
    )]
    fn decide_encoding(&self, accept_enc: &AcceptEncoding) -> Result<Option<ContentEncoding>, TileError> {
        let mut q_gzip = None;
        let mut q_brotli = None;
        let mut q_zstd = None;
        for enc in accept_enc.iter() {
            if let Preference::Specific(HeaderEnc::Known(e)) = enc.item {
                match e {
                    ContentEncoding::Gzip => q_gzip = Some(enc.quality),
                    ContentEncoding::Brotli => q_brotli = Some(enc.quality),
                    ContentEncoding::Zstd => q_zstd = Some(enc.quality),
                    _ => {}
                }
            } else if enc.item == Preference::Any {
                q_gzip.get_or_insert(enc.quality);
                q_brotli.get_or_insert(enc.quality);
                q_zstd.get_or_insert(enc.quality);
            }
        }
        if let (Some(qg), Some(qb)) = (q_gzip, q_brotli) {
            let qz = q_zstd.unwrap_or(Quality::ZERO);
            let max_q = if qg >= qb && qg >= qz {
                qg
            } else if qb >= qz {
                qb
            } else {
                qz
            };
            if max_q == Quality::ZERO {
                return Ok(None);
            }
            let at_max = u8::from(qg == max_q) + u8::from(qb == max_q) + u8::from(qz == max_q);
            return Ok(Some(if at_max > 1 {
                self.get_preferred_enc()
            } else if qb == max_q {
                ContentEncoding::Brotli
            } else if qz == max_q {
                ContentEncoding::Zstd
            } else {
                ContentEncoding::Gzip
            }));
        }
        if let Some(HeaderEnc::Known(enc)) = accept_enc.negotiate(SUPPORTED_ENC.iter()) {
            Ok(Some(enc))
        } else {
            Err(TileError::NoAcceptableEncoding)
        }
    }

    const fn get_preferred_enc(&self) -> ContentEncoding {
        match self.headers.preferred_enc {
            None | Some(PreferredEncoding::Gzip) => ContentEncoding::Gzip,
            Some(PreferredEncoding::Brotli) => ContentEncoding::Brotli,
        }
    }

    /// Converts `tile` into the encoding the client accepts.
    #[hotpath::measure]
    async fn recompress(&self, tile: Tile) -> Result<Tile, TileError> {
        let (decode_first, encode_to) = self.recompress_steps(&tile)?;
        if !decode_first && encode_to.is_none() {
            return Ok(tile);
        }
        run_cpu_bound(tile.data.len(), move || {
            let tile = if decode_first { decode(tile)? } else { tile };
            match encode_to {
                Some(enc) => encode(tile, enc),
                None => Ok(tile),
            }
        })
        .await
    }

    /// Whether `tile` has to be decoded for this request, and what to encode it into after.
    fn recompress_steps(&self, tile: &Tile) -> Result<(bool, Option<ContentEncoding>), TileError> {
        let encoding = tile.info.encoding;
        let Some(accept_enc) = &self.headers.accept_enc else {
            // no Accept-Encoding header: serve the tile uncompressed
            return Ok((encoding.is_encoded(), None));
        };
        let accepted = accept_enc.iter().any(
            |e| matches!(e.item, Preference::Specific(HeaderEnc::Known(enc)) if to_encoding(enc) == Some(encoding)),
        );
        let decode_first = encoding.is_encoded() && !accepted;
        let encode_to = if decode_first || encoding == Encoding::Uncompressed {
            self.decide_encoding(accept_enc)?
        } else {
            None
        };
        Ok((decode_first, encode_to))
    }
}

/// Tiles from this size on are compressed and transcoded on tokio's blocking pool.
/// Smaller ones take less time to handle inline than to hand to another thread.
const CPU_BOUND_MIN_BYTES: usize = 16 * 1024;

/// How many tiles may be compressed or transcoded on the blocking pool at once.
/// Without a limit a burst of large tiles would start a thread for each.
static CPU_BOUND_PERMITS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    Arc::new(Semaphore::new(
        std::thread::available_parallelism().map_or(4, NonZero::get),
    ))
});

/// Runs `f` for a tile of `len` bytes, on tokio's blocking pool when the tile is large.
///
/// Each actix worker runs on one thread, so a tile compressed inline holds up every other
/// request on that worker until it is done.
async fn run_cpu_bound<T: Send + 'static>(len: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    if len < CPU_BOUND_MIN_BYTES {
        return f();
    }
    let permit = Arc::clone(&CPU_BOUND_PERMITS)
        .acquire_owned()
        .await
        .expect("the semaphore is never closed");
    // The permit moves into the task, so it is held until the work is done, even if this
    // future is dropped first.
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "actix's ContentEncoding is #[non_exhaustive]; anything we cannot encode is served as-is"
)]
#[hotpath::measure]
fn encode(tile: Tile, enc: ContentEncoding) -> Result<Tile, TileError> {
    hotpath::dbg!("encode", enc);
    let etag = tile.etag;
    Ok(match enc {
        ContentEncoding::Brotli => Tile::new_with_etag(
            encode_brotli_q6(&tile.data)?,
            tile.info.encoding(Encoding::Brotli),
            etag,
        ),
        ContentEncoding::Gzip => {
            Tile::new_with_etag(encode_gzip(&tile.data)?, tile.info.encoding(Encoding::Gzip), etag)
        }
        ContentEncoding::Deflate => {
            Tile::new_with_etag(encode_zlib(&tile.data)?, tile.info.encoding(Encoding::Zlib), etag)
        }
        ContentEncoding::Zstd => {
            Tile::new_with_etag(encode_zstd(&tile.data)?, tile.info.encoding(Encoding::Zstd), etag)
        }
        _ => Tile::new_with_etag(tile.data, tile.info, etag),
    })
}

#[hotpath::measure]
pub fn decode(tile: Tile) -> Result<Tile, TileError> {
    let info = tile.info;
    Ok(if info.encoding.is_encoded() {
        let etag = tile.etag;
        match info.encoding {
            Encoding::Gzip => {
                Tile::new_with_etag(decode_gzip(&tile.data)?, info.encoding(Encoding::Uncompressed), etag)
            }
            Encoding::Brotli => {
                Tile::new_with_etag(decode_brotli(&tile.data)?, info.encoding(Encoding::Uncompressed), etag)
            }
            Encoding::Zlib => {
                Tile::new_with_etag(decode_zlib(&tile.data)?, info.encoding(Encoding::Uncompressed), etag)
            }
            Encoding::Zstd => {
                Tile::new_with_etag(decode_zstd(&tile.data)?, info.encoding(Encoding::Uncompressed), etag)
            }
            Encoding::Uncompressed | Encoding::Internal => {
                return Err(TileError::UndecodableEncoding(info));
            }
        }
    } else {
        tile
    })
}

pub fn to_encoding(val: ContentEncoding) -> Option<Encoding> {
    Some(match val {
        ContentEncoding::Identity => Encoding::Uncompressed,
        ContentEncoding::Gzip => Encoding::Gzip,
        ContentEncoding::Brotli => Encoding::Brotli,
        ContentEncoding::Deflate => Encoding::Zlib,
        ContentEncoding::Zstd => Encoding::Zstd,
        _ => None?,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use actix_http::header::TryIntoHeaderValue as _;
    use actix_web::http::header::QualityItem;
    use martin_core::tiles::testing::{Behaviour, TestSource};
    use martin_tile_utils::TileData;
    use rstest::rstest;

    use super::*;
    use crate::config::file::OnInvalid;

    fn test_manager(sources: Vec<Vec<BoxedSource>>) -> TileSourceManager {
        let sources = sources
            .into_iter()
            .map(|s| s.into_iter().map(|s| (s, ResolvedProcess::default())).collect())
            .collect();
        TileSourceManager::from_sources(None, OnInvalid::Abort, sources)
    }

    #[rstest]
    #[trace]
    #[case(&["gzip", "deflate", "br", "zstd"], None, Encoding::Gzip)]
    #[case(&["gzip", "deflate", "br", "zstd"], Some(PreferredEncoding::Brotli), Encoding::Brotli)]
    #[case(&["gzip", "deflate", "br", "zstd"], Some(PreferredEncoding::Gzip), Encoding::Gzip)]
    #[case(&["br;q=1", "gzip;q=1"], Some(PreferredEncoding::Gzip), Encoding::Gzip)]
    #[case(&["gzip;q=1", "br;q=1"], Some(PreferredEncoding::Brotli), Encoding::Brotli)]
    #[case(&["gzip;q=1", "br;q=0.5"], Some(PreferredEncoding::Brotli), Encoding::Gzip)]
    #[case(&["gzip;q=0.5", "br;q=0.5", "zstd;q=1.0"], None, Encoding::Zstd)]
    #[case(&["gzip;q=0.5", "br;q=0.5", "zstd;q=1.0"], Some(PreferredEncoding::Brotli), Encoding::Zstd)]
    #[actix_rt::test]
    async fn test_enc_preference(
        #[case] accept_enc: &[&'static str],
        #[case] preferred_enc: Option<PreferredEncoding>,
        #[case] expected_enc: Encoding,
    ) {
        let mgr = test_manager(vec![vec![
            TestSource::new("test_source", TileData::from_static(&[1, 2, 3]))
                .with_format(Format::Mvt)
                .boxed(),
        ]]);

        let headers = TileRequestHeaders {
            accept_enc: Some(AcceptEncoding(accept_enc.iter().map(|s| s.parse().unwrap()).collect())),
            preferred_enc,
            ..Default::default()
        };

        let src = DynTileSource::new(&mgr, "test_source", None, "", headers).unwrap();

        let xyz = TileCoord::new_unchecked(0, 0, 0);
        let tile = src.get_tile_content(xyz).await.unwrap();
        assert_eq!(tile.info.encoding, expected_enc);
    }

    #[rstest]
    #[case(200, None, Some(EntityTag::new_strong("O3OuMnabzuvUuMTLiOt3rA".to_owned())))]
    #[case(304, Some(IfNoneMatch::Items(vec![EntityTag::new_strong("O3OuMnabzuvUuMTLiOt3rA".to_owned())])), None)]
    #[case(304, Some(IfNoneMatch::Items(vec![EntityTag::new_weak("O3OuMnabzuvUuMTLiOt3rA".to_owned())])), None)]
    #[case(200, Some(IfNoneMatch::Items(vec![EntityTag::new_strong("incorrect_etag".to_owned())])), Some(EntityTag::new_strong("O3OuMnabzuvUuMTLiOt3rA".to_owned())))]
    #[actix_rt::test]
    async fn test_etag(
        #[case] expected_status: u16,
        #[case] if_none_match: Option<IfNoneMatch>,
        #[case] expected_etag: Option<EntityTag>,
    ) {
        let source_id = "source1";
        let source1 = TestSource::new(source_id, TileData::from_static(&[1, 2, 3]));
        let mgr = test_manager(vec![vec![source1.boxed()]]);

        let headers = TileRequestHeaders {
            if_none_match,
            ..Default::default()
        };
        let src = DynTileSource::new(&mgr, source_id, None, "", headers).unwrap();
        let resp = &src.get_http_response(TileCoord::new_unchecked(0, 0, 0)).await.unwrap();
        assert_eq!(resp.status().as_u16(), expected_status);
        let etag = resp.headers().get(ETAG);
        assert_eq!(etag, expected_etag.map(|e| e.try_into_value().unwrap()).as_ref());
        assert_eq!(
            resp.headers().get(VARY),
            Some(&HeaderValue::from_static("accept-encoding"))
        );
    }

    #[actix_rt::test]
    async fn tile_content() {
        let non_empty_source = TestSource::new("non-empty", TileData::from_static(&[1, 2, 3]));
        let other_source = TestSource::new("other", TileData::from_static(&[4, 5]));
        let empty_source = TestSource::empty("empty");
        let mgr = test_manager(vec![vec![
            non_empty_source.boxed(),
            other_source.boxed(),
            empty_source.boxed(),
        ]]);

        for (source_id, expected) in &[
            ("non-empty", vec![1_u8, 2, 3]),
            ("empty", Vec::<u8>::new()),
            ("empty,empty", Vec::<u8>::new()),
            ("non-empty,non-empty", vec![1_u8, 2, 3]),
            ("non-empty,other", vec![1_u8, 2, 3, 4, 5]),
            ("other,non-empty", vec![4_u8, 5, 1, 2, 3]),
            ("non-empty,empty", vec![1_u8, 2, 3]),
            ("non-empty,empty,other", vec![1_u8, 2, 3, 4, 5]),
            ("non-empty,empty,non-empty", vec![1_u8, 2, 3]),
            ("empty,non-empty", vec![1_u8, 2, 3]),
            ("empty,non-empty,empty", vec![1_u8, 2, 3]),
        ] {
            let src = DynTileSource::new(&mgr, source_id, None, "", TileRequestHeaders::default()).unwrap();
            let xyz = TileCoord::new_unchecked(0, 0, 0);
            assert_eq!(expected, &src.get_tile_content(xyz).await.unwrap().data);
        }
    }

    #[actix_rt::test]
    async fn source_needs_reload_is_retried() {
        let source =
            TestSource::new("stale_source", TileData::from_static(&[1, 2, 3])).with_behaviour(Behaviour::NeedsReload);
        let mgr = test_manager(vec![vec![source.boxed()]]);
        let src = DynTileSource::new(&mgr, "stale_source", None, "", TileRequestHeaders::default()).unwrap();

        let tile = src.get_tile_content(TileCoord::new_unchecked(0, 0, 0)).await.unwrap();
        assert_eq!(tile.data, vec![1, 2, 3]);
    }

    fn compress_with(data: &[u8], encoding: Encoding) -> Vec<u8> {
        match encoding {
            Encoding::Gzip => encode_gzip(data).unwrap(),
            Encoding::Brotli => encode_brotli_q6(data).unwrap(),
            Encoding::Zlib => encode_zlib(data).unwrap(),
            Encoding::Zstd => encode_zstd(data).unwrap(),
            Encoding::Uncompressed | Encoding::Internal => {
                panic!("compress_with: unsupported encoding {encoding:?}")
            }
        }
    }

    fn decompress_tile(data: &[u8], encoding: Encoding) -> Vec<u8> {
        match encoding {
            Encoding::Uncompressed => data.to_vec(),
            Encoding::Gzip => decode_gzip(data).unwrap(),
            Encoding::Brotli => decode_brotli(data).unwrap(),
            Encoding::Zlib => decode_zlib(data).unwrap(),
            Encoding::Zstd => decode_zstd(data).unwrap(),
            Encoding::Internal => {
                panic!("decompress_tile: cannot decompress tile with internal encoding")
            }
        }
    }

    #[rstest]
    #[case(Encoding::Brotli, None, Encoding::Uncompressed)]
    #[case(Encoding::Gzip, None, Encoding::Uncompressed)]
    #[case(Encoding::Zlib, None, Encoding::Uncompressed)]
    #[case(Encoding::Zstd, None, Encoding::Uncompressed)]
    #[case(Encoding::Brotli, Some("zstd"), Encoding::Zstd)]
    #[case(Encoding::Gzip, Some("br"), Encoding::Brotli)]
    #[case(Encoding::Gzip, Some("gzip"), Encoding::Gzip)]
    #[case(Encoding::Zlib, Some("br"), Encoding::Brotli)]
    #[case(Encoding::Zstd, Some("gzip"), Encoding::Gzip)]
    #[actix_rt::test]
    async fn test_compressed_mvt_merge(
        #[case] src_enc: Encoding,
        #[case] accept: Option<&str>,
        #[case] expected_enc: Encoding,
    ) {
        let raw1: Vec<u8> = vec![1, 2, 3];
        let raw2: Vec<u8> = vec![4, 5, 6];

        let src1 =
            TestSource::new("src1", compress_with(&raw1, src_enc)).with_info(TileInfo::new(Format::Mvt, src_enc));
        let src2 =
            TestSource::new("src2", compress_with(&raw2, src_enc)).with_info(TileInfo::new(Format::Mvt, src_enc));

        let mgr = test_manager(vec![vec![src1.boxed(), src2.boxed()]]);

        let headers = TileRequestHeaders {
            accept_enc: accept.map(|s| AcceptEncoding(vec![s.parse().unwrap()])),
            ..Default::default()
        };
        let src = DynTileSource::new(&mgr, "src1,src2", None, "", headers).unwrap();

        let tile = src.get_tile_content(TileCoord::new_unchecked(0, 0, 0)).await.unwrap();

        assert_eq!(
            tile.info.encoding, expected_enc,
            "wrong output encoding for src={src_enc:?}, accept={accept:?}"
        );

        let decoded = decompress_tile(&tile.data, tile.info.encoding);
        let expected_raw: Vec<u8> = raw1.iter().chain(raw2.iter()).copied().collect();
        assert_eq!(
            decoded, expected_raw,
            "decoded content mismatch for src={src_enc:?}, accept={accept:?}"
        );
        if tile.info.encoding == Encoding::Gzip {
            let mut first_member = Vec::new();
            flate2::read::GzDecoder::new(&tile.data[..])
                .read_to_end(&mut first_member)
                .unwrap();
            assert_eq!(
                first_member, expected_raw,
                "a browser decodes only the first gzip member"
            );
        }
    }

    const ORIGIN: TileCoord = TileCoord::new_unchecked(0, 0, 0);

    fn cached_test_manager(sources: Vec<BoxedSource>) -> TileSourceManager {
        let sources = sources.into_iter().map(|s| (s, ResolvedProcess::default())).collect();
        TileSourceManager::from_sources(
            Some(TileCache::new(1_000_000, None, None)),
            OnInvalid::Abort,
            vec![sources],
        )
    }

    fn mvt_source(id: &'static str, raw: &[u8], encoding: Encoding) -> BoxedSource {
        let data = if encoding == Encoding::Uncompressed {
            raw.to_vec()
        } else {
            compress_with(raw, encoding)
        };
        TestSource::new(id, TileData::from(data))
            .with_info(TileInfo::new(Format::Mvt, encoding))
            .boxed()
    }

    fn accept(accept_enc: Option<&str>) -> TileRequestHeaders {
        TileRequestHeaders {
            accept_enc: accept_enc.map(|s| AcceptEncoding(vec![s.parse().unwrap()])),
            ..Default::default()
        }
    }

    #[rstest]
    #[case::uncompressed_to_gzip(Encoding::Uncompressed, Some("gzip"), Encoding::Gzip, 2)]
    #[case::uncompressed_to_brotli(Encoding::Uncompressed, Some("br"), Encoding::Brotli, 2)]
    #[case::gzip_served_as_produced(Encoding::Gzip, Some("gzip"), Encoding::Gzip, 1)]
    #[case::gzip_decoded_without_header(Encoding::Gzip, None, Encoding::Uncompressed, 2)]
    #[case::uncompressed_without_header(Encoding::Uncompressed, None, Encoding::Uncompressed, 1)]
    #[actix_rt::test]
    async fn a_re_encoded_tile_is_cached_in_the_encoding_it_is_served_in(
        #[case] produced: Encoding,
        #[case] accept_enc: Option<&str>,
        #[case] served: Encoding,
        #[case] entries: u64,
    ) {
        let raw = b"raw mvt bytes";
        let mgr = cached_test_manager(vec![mvt_source("src", raw, produced)]);
        let src = DynTileSource::new(&mgr, "src", None, "", accept(accept_enc)).unwrap();

        let tile = src.get_tile_content(ORIGIN).await.unwrap();
        assert_eq!(tile.info.encoding, served);
        assert_eq!(decompress_tile(&tile.data, served), raw);

        let cache = mgr.tile_cache().as_ref().unwrap();
        cache.run_pending_tasks().await;
        assert_eq!(cache.entry_count(), entries);
        let served_key =
            TileCacheKey::new_request_dynamic(&[SourceId::intern("src")], ORIGIN, None, None, Some(served));
        assert_eq!(
            cache.contains_key(&served_key),
            entries == 2,
            "a served entry exists iff the tile was re-encoded"
        );
    }

    #[rstest]
    #[case::uncompressed_merged_to_gzip(Encoding::Uncompressed, Encoding::Gzip, 3)]
    #[case::gzip_merged_to_gzip(Encoding::Gzip, Encoding::Gzip, 3)]
    #[case::zstd_frames_served_as_they_are(Encoding::Zstd, Encoding::Zstd, 2)]
    #[actix_rt::test]
    async fn a_composite_is_cached_in_the_encoding_it_is_served_in(
        #[case] produced: Encoding,
        #[case] served: Encoding,
        #[case] entries: u64,
    ) {
        let mgr = cached_test_manager(vec![
            mvt_source("a", b"aaa", produced),
            mvt_source("b", b"bbb", produced),
        ]);
        let headers = TileRequestHeaders {
            accept_enc: Some(AcceptEncoding(
                ["gzip", "deflate", "br", "zstd"]
                    .iter()
                    .map(|s| s.parse().unwrap())
                    .collect(),
            )),
            ..Default::default()
        };
        let src = DynTileSource::new(&mgr, "a,b", None, "", headers).unwrap();

        let tile = src.get_tile_content(ORIGIN).await.unwrap();
        assert_eq!(tile.info.encoding, served);
        assert_eq!(decompress_tile(&tile.data, served), b"aaabbb");

        let cache = mgr.tile_cache().as_ref().unwrap();
        cache.run_pending_tasks().await;
        assert_eq!(cache.entry_count(), entries);
        let composite_key = TileCacheKey::new_request_dynamic(
            &[SourceId::intern("a"), SourceId::intern("b")],
            ORIGIN,
            None,
            None,
            Some(Encoding::Gzip),
        );
        assert_eq!(
            cache.contains_key(&composite_key),
            entries == 3,
            "a merge is cached iff it is served in the negotiated encoding"
        );
    }

    #[actix_rt::test]
    async fn an_alias_and_the_same_list_spelled_out_share_one_cached_tile() {
        let mgr = cached_test_manager(vec![
            mvt_source("shared_a", b"aaa", Encoding::Uncompressed),
            mvt_source("shared_b", b"bbb", Encoding::Uncompressed),
        ]);
        mgr.tile_sources()
            .add_alias("shared".to_owned(), vec!["shared_a".to_owned(), "shared_b".to_owned()])
            .unwrap();
        let cache = mgr.tile_cache().as_ref().unwrap();

        DynTileSource::new(&mgr, "shared", None, "", accept(Some("gzip")))
            .unwrap()
            .get_tile_content(ORIGIN)
            .await
            .unwrap();
        cache.run_pending_tasks().await;
        let after_alias = cache.entry_count();
        DynTileSource::new(&mgr, "shared_a,shared_b", None, "", accept(Some("gzip")))
            .unwrap()
            .get_tile_content(ORIGIN)
            .await
            .unwrap();
        cache.run_pending_tasks().await;

        assert_eq!(cache.entry_count(), after_alias);
    }

    #[actix_rt::test]
    async fn a_repeated_source_shares_the_single_source_cache_entry() {
        let mgr = cached_test_manager(vec![mvt_source("repeated", b"aaa", Encoding::Uncompressed)]);
        let cache = mgr.tile_cache().as_ref().unwrap();

        DynTileSource::new(&mgr, "repeated", None, "", accept(Some("gzip")))
            .unwrap()
            .get_tile_content(ORIGIN)
            .await
            .unwrap();
        cache.run_pending_tasks().await;
        let after_single = cache.entry_count();
        let src = DynTileSource::new(&mgr, "repeated,repeated", None, "", accept(Some("gzip"))).unwrap();
        assert_eq!(src.sources.len(), 1);
        let tile = src.get_tile_content(ORIGIN).await.unwrap();
        cache.run_pending_tasks().await;

        assert_eq!(decompress_tile(&tile.data, tile.info.encoding), b"aaa");
        assert_eq!(cache.entry_count(), after_single);
    }

    #[actix_rt::test]
    async fn purging_a_member_drops_the_cached_composite() {
        let mgr = cached_test_manager(vec![
            mvt_source("a", b"aaa", Encoding::Uncompressed),
            mvt_source("b", b"bbb", Encoding::Uncompressed),
        ]);
        let src = DynTileSource::new(&mgr, "a,b", None, "", accept(Some("gzip"))).unwrap();
        src.get_tile_content(ORIGIN).await.unwrap();

        let cache = mgr.tile_cache().as_ref().unwrap();
        let composite_key = TileCacheKey::new_request_dynamic(
            &[SourceId::intern("a"), SourceId::intern("b")],
            ORIGIN,
            None,
            None,
            Some(Encoding::Gzip),
        );
        assert!(cache.contains_key(&composite_key));

        cache.invalidate_source(SourceId::intern("b"));
        cache.run_pending_tasks().await;
        assert!(!cache.contains_key(&composite_key));
        assert_eq!(cache.entry_count(), 1, "the produced entry of a stays");
    }

    #[actix_rt::test]
    async fn an_empty_tile_earns_no_served_entry() {
        let mgr = cached_test_manager(vec![mvt_source("src", b"", Encoding::Uncompressed)]);
        let src = DynTileSource::new(&mgr, "src", None, "", accept(Some("gzip"))).unwrap();
        let tile = src.get_tile_content(ORIGIN).await.unwrap();
        assert!(
            tile.data.is_empty(),
            "an empty tile is never encoded, so it stays a 204"
        );

        let cache = mgr.tile_cache().as_ref().unwrap();
        cache.run_pending_tasks().await;
        assert_eq!(cache.entry_count(), 1);
    }

    #[rstest]
    #[case::no_header(None)]
    #[case::empty(Some(Accept(vec![])))]
    #[case::wildcard(Some(Accept(vec![QualityItem::max("*/*".parse().unwrap())])))]
    fn test_parse_accept_any(#[case] accept: Option<Accept>) {
        assert_eq!(parse_accept(accept).unwrap(), AcceptedFormats::ANY);
    }

    #[test]
    fn parse_accept_unknown_type() {
        let accept = Some(Accept(vec![QualityItem::max("text/html".parse().unwrap())]));
        parse_accept(accept).unwrap_err();
    }

    #[test]
    fn parse_accept_q_zero_rejected() {
        let accept = Some(Accept(vec![QualityItem::new(
            "application/x-protobuf".parse().unwrap(),
            Quality::ZERO,
        )]));
        parse_accept(accept).unwrap_err();
    }

    fn parse_accept_header(values: &[&str]) -> AcceptedFormats {
        parse_accept(Some(Accept(
            values.iter().map(|s| QualityItem::max(s.parse().unwrap())).collect(),
        )))
        .unwrap()
    }

    fn parse_weighted_accept_header(values: &[(&str, f32)]) -> AcceptedFormats {
        parse_accept(Some(Accept(
            values
                .iter()
                .map(|(value, quality)| QualityItem::new(value.parse().unwrap(), Quality::try_from(*quality).unwrap()))
                .collect(),
        )))
        .unwrap()
    }

    fn resolve(accepted: &AcceptedFormats, source_format: Format) -> Result<Option<Format>, TileError> {
        DynTileSource::resolve_accepted_format(
            accepted,
            source_format,
            TranscodeTargets {
                to_mlt: true,
                to_mvt: true,
            },
        )
    }

    #[rstest]
    #[case::descending(&[("image/png", 1.0), ("application/x-protobuf", 0.5)], &[Format::Png, Format::Mvt])]
    #[case::ascending(&[("image/png", 0.5), ("application/x-protobuf", 1.0)], &[Format::Mvt, Format::Png])]
    #[case::ties_keep_the_header_order(&[("image/png", 1.0), ("application/x-protobuf", 1.0)], &[Format::Png, Format::Mvt])]
    #[case::a_q_zero_type_is_dropped(&[("image/png", 0.0), ("application/x-protobuf", 0.5)], &[Format::Mvt])]
    fn parse_accept_orders_explicit_types_by_quality(
        #[case] accept_values: &[(&str, f32)],
        #[case] expected: &[Format],
    ) {
        let parsed = parse_weighted_accept_header(accept_values);
        assert_eq!(parsed.preferred.as_slice(), expected);
        assert!(!parsed.allow_any);
    }

    #[rstest]
    #[case::alone(&[("*/*", 0.0)])]
    #[case::with_an_unknown_type(&[("text/html", 1.0), ("*/*", 0.0)])]
    fn parse_accept_q_zero_wildcard_does_not_allow_any(#[case] accept_values: &[(&str, f32)]) {
        parse_accept(Some(Accept(
            accept_values
                .iter()
                .map(|(value, quality)| QualityItem::new(value.parse().unwrap(), Quality::try_from(*quality).unwrap()))
                .collect(),
        )))
        .unwrap_err();
    }

    #[test]
    fn parse_accept_keeps_explicit_types_alongside_a_wildcard() {
        let parsed = parse_weighted_accept_header(&[("application/vnd.maplibre-tile", 1.0), ("*/*", 0.1)]);
        assert_eq!(parsed.preferred.as_slice(), [Format::Mlt]);
        assert!(parsed.allow_any);
    }

    #[rstest]
    #[case::mvt_exact(&["application/x-protobuf"], Format::Mvt)]
    #[case::mlt_exact(&["application/vnd.maplibre-vector-tile"], Format::Mlt)]
    #[case::mlt_short(&["application/vnd.maplibre-tile"], Format::Mlt)]
    #[case::png_exact(&["image/png"], Format::Png)]
    #[case::image_wildcard_png(&["image/*"], Format::Png)]
    #[case::image_wildcard_jpeg(&["image/*"], Format::Jpeg)]
    #[case::image_multi_wildcard_jpeg(&["image/png", "image/*"], Format::Jpeg)]
    #[case::image_multi_wildcard_jpeg(&["image/*", "image/png"], Format::Jpeg)]
    #[case::multi_with_match(&["image/png", "application/x-protobuf"], Format::Mvt)]
    #[case::multi_with_match(&["application/x-protobuf", "image/png"], Format::Mvt)]
    #[case::source_format_with_wildcard_fallback(&["application/x-protobuf", "*/*"], Format::Mvt)]
    fn test_accept_ok(#[case] accept_values: &[&str], #[case] source_format: Format) {
        let parsed = parse_accept_header(accept_values);
        let result = resolve(&parsed, source_format);
        assert_eq!(result.unwrap(), Some(source_format));
    }

    #[rstest]
    #[case::unservable_type_then_wildcard(&["image/png", "*/*"], Format::Mvt)]
    #[case::wildcard_then_unservable_type(&["*/*", "image/png"], Format::Mvt)]
    #[case::image_wildcard_then_wildcard(&["image/*", "*/*"], Format::Mvt)]
    #[case::unknown_type_then_wildcard(&["text/html", "*/*"], Format::Mvt)]
    #[case::unknown_type_then_wildcard_raster(&["text/html", "*/*"], Format::Png)]
    #[case::vector_type_then_wildcard_raster(&["application/x-protobuf", "*/*"], Format::Png)]
    fn test_accept_wildcard_falls_back_to_the_source_format(
        #[case] accept_values: &[&str],
        #[case] source_format: Format,
    ) {
        let parsed = parse_accept_header(accept_values);
        assert!(parsed.allow_any);
        let result = resolve(&parsed, source_format);
        assert_eq!(result.unwrap(), None);
    }

    #[rstest]
    #[case::image_wildcard_vs_mvt(&["image/*"], Format::Mvt)]
    #[case::png_vs_mvt(&["image/png"], Format::Mvt)]
    #[case::mvt_vs_png(&["application/x-protobuf"], Format::Png)]
    fn test_accept_406(#[case] accept_values: &[&str], #[case] source_format: Format) {
        let parsed = parse_accept_header(accept_values);
        let result = resolve(&parsed, source_format);
        result.unwrap_err();
    }

    #[rstest]
    #[case::mlt_long(&["application/vnd.maplibre-vector-tile"])]
    #[case::mlt_short(&["application/vnd.maplibre-tile"])]
    #[case::mlt_with_other(&["image/png", "application/vnd.maplibre-tile"])]
    fn test_accept_mlt_on_mvt_source_converts(#[case] accept_values: &[&str]) {
        let parsed = parse_accept_header(accept_values);
        let result = resolve(&parsed, Format::Mvt);
        assert_eq!(result.unwrap(), Some(Format::Mlt));
    }

    #[rstest]
    #[case::a_lower_ranked_wildcard(&[("application/vnd.maplibre-tile", 1.0), ("*/*", 0.1)])]
    #[case::an_equally_ranked_wildcard(&[("application/vnd.maplibre-tile", 1.0), ("*/*", 1.0)])]
    #[case::a_leading_wildcard(&[("*/*", 1.0), ("application/vnd.maplibre-tile", 1.0)])]
    #[case::a_higher_ranked_wildcard(&[("*/*", 1.0), ("application/vnd.maplibre-tile", 0.1)])]
    fn test_accept_mlt_wins_over_the_wildcard_fallback(#[case] accept_values: &[(&str, f32)]) {
        let parsed = parse_weighted_accept_header(accept_values);
        let result = resolve(&parsed, Format::Mvt);
        assert_eq!(result.unwrap(), Some(Format::Mlt));
    }

    #[test]
    fn accept_prefers_the_source_format_over_a_higher_ranked_transcode() {
        let parsed =
            parse_weighted_accept_header(&[("application/vnd.maplibre-tile", 1.0), ("application/x-protobuf", 0.1)]);
        let result = resolve(&parsed, Format::Mvt);
        assert_eq!(result.unwrap(), Some(Format::Mvt));
    }

    #[rstest]
    #[case::mvt_only(&["application/x-protobuf"])]
    #[case::mvt_with_other(&["image/png", "application/x-protobuf"])]
    #[case::mvt_with_wildcard_fallback(&["application/x-protobuf", "*/*"])]
    fn test_accept_mvt_on_mlt_source_converts(#[case] accept_values: &[&str]) {
        let parsed = parse_accept_header(accept_values);
        let result = resolve(&parsed, Format::Mlt);
        assert_eq!(result.unwrap(), Some(Format::Mvt));
    }

    const NO_MLT: TranscodeTargets = TranscodeTargets {
        to_mlt: false,
        to_mvt: true,
    };

    const NO_MVT: TranscodeTargets = TranscodeTargets {
        to_mlt: true,
        to_mvt: false,
    };

    #[rstest]
    #[case::mlt_disabled(&["application/vnd.maplibre-tile"], Format::Mvt, NO_MLT)]
    #[case::mlt_disabled_beside_an_unservable_type(&["image/png", "application/vnd.maplibre-tile"], Format::Mvt, NO_MLT)]
    #[case::mvt_disabled(&["application/x-protobuf"], Format::Mlt, NO_MVT)]
    #[case::mvt_disabled_beside_an_unservable_type(&["image/png", "application/x-protobuf"], Format::Mlt, NO_MVT)]
    fn test_accept_406_when_the_transcode_is_disabled(
        #[case] accept_values: &[&str],
        #[case] source_format: Format,
        #[case] transcodes: TranscodeTargets,
    ) {
        let parsed = parse_accept_header(accept_values);
        let result = DynTileSource::resolve_accepted_format(&parsed, source_format, transcodes);
        assert!(matches!(result, Err(TileError::UnacceptableFormat(f)) if f == source_format));
    }

    #[rstest]
    #[case::mlt_disabled(&[("application/vnd.maplibre-tile", 1.0), ("*/*", 0.1)], Format::Mvt, NO_MLT)]
    #[case::mlt_disabled_with_a_leading_wildcard(&[("*/*", 0.1), ("application/vnd.maplibre-tile", 1.0)], Format::Mvt, NO_MLT)]
    #[case::mvt_disabled(&[("application/x-protobuf", 1.0), ("*/*", 0.1)], Format::Mlt, NO_MVT)]
    fn test_accept_disabled_transcode_falls_back_to_the_source_format(
        #[case] accept_values: &[(&str, f32)],
        #[case] source_format: Format,
        #[case] transcodes: TranscodeTargets,
    ) {
        let parsed = parse_weighted_accept_header(accept_values);
        let result = DynTileSource::resolve_accepted_format(&parsed, source_format, transcodes);
        assert_eq!(result.unwrap(), None);
    }

    #[rstest]
    #[case::to_mlt(&["application/vnd.maplibre-tile"], Format::Mvt, NO_MVT, Format::Mlt)]
    #[case::to_mvt(&["application/x-protobuf"], Format::Mlt, NO_MLT, Format::Mvt)]
    fn test_accept_an_enabled_transcode_still_converts(
        #[case] accept_values: &[&str],
        #[case] source_format: Format,
        #[case] transcodes: TranscodeTargets,
        #[case] expected: Format,
    ) {
        let parsed = parse_accept_header(accept_values);
        let result = DynTileSource::resolve_accepted_format(&parsed, source_format, transcodes);
        assert_eq!(result.unwrap(), Some(expected));
    }

    #[rstest]
    #[case::all_enabled(&[true, true], true)]
    #[case::one_disabled(&[true, false], false)]
    #[case::all_disabled(&[false, false], false)]
    fn a_composite_only_transcodes_when_every_source_does(#[case] enabled: &[bool], #[case] expected: bool) {
        let sources: Vec<SourceEntry> = enabled
            .iter()
            .enumerate()
            .map(|(i, on)| {
                let id = if i == 0 { "a" } else { "b" };
                let src = TestSource::new(id, TileData::from_static(&[1, 2, 3]));
                let pc = if *on {
                    ResolvedProcess::default()
                } else {
                    ResolvedProcess {
                        mlt: MltConversion::Disabled,
                        ..Default::default()
                    }
                };
                SourceEntry::new(id, src.boxed(), pc)
            })
            .collect();
        assert_eq!(TranscodeTargets::of(&sources).to_mlt, expected);
    }

    fn mlt_disabled_manager() -> TileSourceManager {
        let src = TestSource::new("mvt", TileData::from_static(&[1, 2, 3]));
        let pc = ResolvedProcess {
            mlt: MltConversion::Disabled,
            ..Default::default()
        };
        TileSourceManager::from_sources(None, OnInvalid::Abort, vec![vec![(src.boxed(), pc)]])
    }

    #[test]
    fn a_disabled_mlt_source_rejects_a_bare_mlt_accept() {
        let mgr = mlt_disabled_manager();
        let headers = TileRequestHeaders {
            accepted_formats: parse_accept_header(&["application/vnd.maplibre-tile"]),
            ..Default::default()
        };
        let Err(err) = DynTileSource::new(&mgr, "mvt", None, "", headers) else {
            panic!("a bare MLT accept must not resolve against a source that will not encode it");
        };
        assert!(matches!(err, TileError::UnacceptableFormat(Format::Mvt)));
    }

    #[actix_rt::test]
    async fn a_disabled_mlt_source_serves_mvt_to_a_wildcard_fallback() {
        let mgr = mlt_disabled_manager();
        let headers = TileRequestHeaders {
            accepted_formats: parse_weighted_accept_header(&[("application/vnd.maplibre-tile", 1.0), ("*/*", 0.1)]),
            ..Default::default()
        };
        let src = DynTileSource::new(&mgr, "mvt", None, "", headers).unwrap();
        assert_eq!(src.accepted_format, None);
        let tile = src.get_tile_content(ORIGIN).await.unwrap();
        assert_eq!(tile.info.format, Format::Mvt);
        assert_eq!(tile.data, vec![1_u8, 2, 3]);
    }

    #[actix_rt::test]
    async fn mixed_mvt_mlt_merge_fails() {
        let mvt_source = TestSource::new("mvt", TileData::from_static(&[1, 2, 3])).with_format(Format::Mvt);
        let mlt_source = TestSource::new("mlt", TileData::from_static(&[4, 5, 6])).with_format(Format::Mlt);
        let mgr = test_manager(vec![vec![mvt_source.boxed(), mlt_source.boxed()]]);

        let result = DynTileSource::new(&mgr, "mvt,mlt", None, "", TileRequestHeaders::default());
        assert!(
            result.is_err(),
            "Compositing MVT and MLT sources should return an error"
        );
    }

    #[cfg(feature = "processing")]
    #[actix_rt::test]
    async fn a_hillshaded_source_needing_reload_is_reloaded_and_the_bake_retried() {
        let normal_tile = TileData::from_static(include_bytes!(
            "../../../../../tests/fixtures/terrain/normal/10_163_396.png"
        ));
        let pc = ResolvedProcess {
            hillshade: Some(ResolvedHillshade::default()),
            ..Default::default()
        };
        let src = TestSource::new("terrain", normal_tile)
            .with_format(Format::Png)
            .with_behaviour(Behaviour::NeedsReload);
        let mgr = TileSourceManager::from_sources(None, OnInvalid::Abort, vec![vec![(src.boxed(), pc)]]);
        let dyn_src = DynTileSource::new(&mgr, "terrain", None, "", TileRequestHeaders::default()).unwrap();

        let tile = dyn_src
            .get_tile_content(TileCoord::new_unchecked(10, 163, 396))
            .await
            .expect("the bake must be retried after the reload, not fail");
        assert_eq!(tile.info.format, Format::Png);
        assert!(!tile.data.is_empty());
    }

    #[actix_rt::test]
    async fn only_large_tiles_leave_the_worker_thread() {
        let worker = std::thread::current().id();
        let small = run_cpu_bound(CPU_BOUND_MIN_BYTES - 1, || std::thread::current().id()).await;
        let large = run_cpu_bound(CPU_BOUND_MIN_BYTES, || std::thread::current().id()).await;
        assert_eq!(small, worker);
        assert_ne!(large, worker);
    }
}
