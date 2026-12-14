#![cfg(feature = "stac")]
#![expect(clippy::unwrap_used, reason = "tests fail by panicking")]

mod common;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cog_tiles::{
    AsyncIndexedMosaic, CogError, DEFAULT_MAX_CACHED_SEARCHES, DEFAULT_MAX_ITEMS_PER_SEARCH, DEFAULT_SEARCH_EXPIRY,
    HrefResolver, IndexedMosaicOptions, MosaicIndex as _, StacBand, StacIndex, StacOrder, StacSearchOptions, TileCoord,
};
use common::decode_png;
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt as _, PutPayload};
use rstest::rstest;
use serde_json::{Map, Value, json};

const UTM_BOUNDS: [f64; 4] = [-122.454_75, 37.790_5, -122.437_3, 37.802_2];

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: String,
}

struct MockResponse {
    status: u16,
    body: String,
}

impl MockResponse {
    fn json(value: &Value) -> Self {
        Self {
            status: 200,
            body: value.to_string(),
        }
    }

    fn status(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }
}

struct MockServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn spawn(handler: impl Fn(&RecordedRequest) -> MockResponse + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_bg = Arc::clone(&requests);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handler = Arc::new(handler);

        let handle = thread::spawn(move || {
            for stream in listener.incoming() {
                if shutdown_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    continue;
                };
                let response = handler(&req);
                requests_bg.lock().unwrap().push(req);
                let reason = match response.status {
                    200 => "OK",
                    404 => "Not Found",
                    500 => "Internal Server Error",
                    _ => "Status",
                };
                let mut raw = String::new();
                let _ = write!(
                    raw,
                    "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.status,
                    response.body.len(),
                    response.body,
                );
                let _ = stream.write_all(raw.as_bytes());
                let _ = stream.flush();
            }
        });

        Self {
            addr,
            requests,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();

    let mut headers = HashMap::new();
    let mut content_length: usize = 0;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let val = value.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    let body_start = header_end + 4;
    let mut body_bytes = buf[body_start..].to_vec();
    while body_bytes.len() < content_length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    body_bytes.truncate(content_length);

    Some(RecordedRequest {
        method,
        target,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    })
}

fn base_options(url: String) -> StacSearchOptions {
    StacSearchOptions {
        url,
        user_agent: "cog-tiles-test/1.0".to_owned(),
        collection: "imagery".to_owned(),
        asset: "image".to_owned(),
        datetime: None,
        query: None,
        order: StacOrder::Newest,
        search_zoom: 12,
        max_items_per_search: DEFAULT_MAX_ITEMS_PER_SEARCH,
        search_expiry: DEFAULT_SEARCH_EXPIRY,
        max_cached_searches: DEFAULT_MAX_CACHED_SEARCHES,
    }
}

fn memory_resolver() -> HrefResolver {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    Arc::new(move |href: &str| Ok((Arc::clone(&store), Path::from(href))))
}

fn stac_item(id: &str, href: &str, bbox: Value, eo_bands: Option<Value>) -> Value {
    let mut asset = Map::new();
    asset.insert("href".to_owned(), Value::String(href.to_owned()));
    if let Some(bands) = eo_bands {
        asset.insert("eo:bands".to_owned(), bands);
    }
    let mut assets = Map::new();
    assets.insert("image".to_owned(), Value::Object(asset));
    let mut item = Map::new();
    item.insert("id".to_owned(), Value::String(id.to_owned()));
    item.insert("bbox".to_owned(), bbox);
    item.insert("assets".to_owned(), Value::Object(assets));
    Value::Object(item)
}

#[tokio::test]
async fn band_selection_uses_eo_bands_numbers_and_fallback_defaults() {
    let bgr_nir = json!([
        {"name": "B02", "common_name": "blue"},
        {"name": "B03", "common_name": "green"},
        {"name": "B04", "common_name": "red"},
        {"name": "B08", "common_name": "nir"},
    ]);

    // Collection-level `item_assets` defines `eo:bands`.
    let collection_with_bands = json!({
        "extent": { "spatial": { "bbox": [[-123.0, 37.0, -122.0, 38.0]] } },
        "item_assets": { "image": { "eo:bands": bgr_nir } }
    });
    let first_page = json!({
        "features": [stac_item("i1", "https://example.com/1.tif", json!(UTM_BOUNDS), None)]
    });
    let server = MockServer::spawn(move |req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&collection_with_bands),
        "/search" => MockResponse::json(&first_page),
        _ => MockResponse::status(404, "not found"),
    });

    let default_rgb = StacIndex::open(base_options(server.url()), None, memory_resolver())
        .await
        .unwrap();
    assert_eq!(default_rgb.bands(), &[2, 1, 0]);
    assert_eq!(default_rgb.bounds(), Some([-123.0, 37.0, -122.0, 38.0]));

    let explicit = StacIndex::open(
        base_options(server.url()),
        Some(&[
            StacBand::Name("NIR".to_owned()),
            StacBand::Name("b04".to_owned()),
            StacBand::Number(1),
        ]),
        memory_resolver(),
    )
    .await
    .unwrap();
    assert_eq!(explicit.bands(), &[3, 2, 0]);

    // Without any `eo:bands` on collection or item, default falls back to `[0, 1, 2]`.
    let bare_collection = json!({ "extent": { "spatial": { "bbox": [[-10.0, -10.0, 10.0, 10.0]] } } });
    let bare_page = json!({
        "features": [stac_item("i1", "https://example.com/1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
    });
    let bare_server = MockServer::spawn(move |req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&bare_collection),
        "/search" => MockResponse::json(&bare_page),
        _ => MockResponse::status(404, "not found"),
    });

    let fallback = StacIndex::open(base_options(bare_server.url()), None, memory_resolver())
        .await
        .unwrap();
    assert_eq!(fallback.bands(), &[0, 1, 2]);
}

#[rstest]
#[case::zero_band(vec![StacBand::Number(0)], true, "bands are counted from 1")]
#[case::unknown_band_with_names(vec![StacBand::Name("swir".to_owned())], true, "it has red, green")]
#[case::named_band_without_metadata(
    vec![StacBand::Name("red".to_owned())],
    false,
    "the asset does not name its bands, select them by number"
)]
#[tokio::test]
async fn invalid_band_selections_report_stac_band_error(
    #[case] bands: Vec<StacBand>,
    #[case] has_eo_bands: bool,
    #[case] expected_available: &str,
) {
    let eo = has_eo_bands.then(|| {
        json!([
            {"common_name": "red"},
            {"name": "green"},
        ])
    });
    let server = MockServer::spawn(move |req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({
            "features": [stac_item("i1", "https://example.com/1.tif", json!([-1.0, -1.0, 1.0, 1.0]), eo.clone())]
        })),
        _ => MockResponse::status(404, "not found"),
    });

    let err = StacIndex::open(base_options(server.url()), Some(&bands), memory_resolver())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::StacBand { ref available, .. } if available == expected_available),
        "{err:?}"
    );
}

#[tokio::test]
async fn invalid_user_agent_is_rejected() {
    let mut bad_ua = base_options("http://127.0.0.1:1".to_owned());
    bad_ua.user_agent = "bad\r\nagent".to_owned();
    let err = StacIndex::open(bad_ua, None, memory_resolver()).await.unwrap_err();
    assert!(matches!(err, CogError::StacUserAgent { .. }), "{err:?}");
}

#[tokio::test]
async fn http_error_status_is_reported() {
    let status_server = MockServer::spawn(|_| MockResponse::status(500, "boom"));
    let err = StacIndex::open(base_options(status_server.url()), None, memory_resolver())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::StacStatus { status: 500, ref body, .. } if body == "boom"),
        "{err:?}"
    );
}

#[tokio::test]
async fn malformed_json_response_is_reported() {
    let json_server = MockServer::spawn(|_| MockResponse::status(200, "not-json"));
    let err = StacIndex::open(base_options(json_server.url()), None, memory_resolver())
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::StacResponse { .. }), "{err:?}");
}

#[tokio::test]
async fn empty_initial_search_is_rejected() {
    let empty_server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({"features": []})),
        _ => MockResponse::status(404, "not found"),
    });
    let err = StacIndex::open(base_options(empty_server.url()), None, memory_resolver())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::StacEmpty { ref collection, .. } if collection == "imagery"),
        "{err:?}"
    );
}

#[tokio::test]
async fn unusable_probe_item_is_rejected() {
    let unusable_server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({
            "features": [{"id": "no-bbox", "assets": {"image": {"href": "https://example.com/a.tif"}}}]
        })),
        _ => MockResponse::status(404, "not found"),
    });
    let err = StacIndex::open(base_options(unusable_server.url()), None, memory_resolver())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CogError::StacUnusableItem { ref item, ref asset } if item == "no-bbox" && asset == "image"),
        "{err:?}"
    );
}

#[tokio::test]
async fn search_sends_user_agent_filters_and_sort_order() {
    let server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({
            "features": [stac_item("i1", "https://example.com/1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
        })),
        _ => MockResponse::status(404, "not found"),
    });

    let mut query = Map::new();
    query.insert("eo:cloud_cover".to_owned(), json!({"lt": 10}));

    let mut options = base_options(server.url());
    options.datetime = Some("2025-01-01T00:00:00Z/..".to_owned());
    options.query = Some(query.clone());
    options.order = StacOrder::Oldest;

    let _index = StacIndex::open(options, None, memory_resolver()).await.unwrap();
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].headers.get("user-agent").map(String::as_str),
        Some("cog-tiles-test/1.0")
    );

    let body: Value = serde_json::from_str(&reqs[1].body).unwrap();
    assert_eq!(body["collections"], json!(["imagery"]));
    assert_eq!(body["datetime"], json!("2025-01-01T00:00:00Z/.."));
    assert_eq!(body["query"], Value::Object(query));
    assert_eq!(body["limit"], json!(1));
    assert_eq!(
        body["sortby"],
        json!([
            {"field": "properties.datetime", "direction": "asc"},
            {"field": "id", "direction": "asc"},
        ])
    );
}

#[tokio::test]
async fn pagination_follows_post_merge_and_relative_get_and_stops_at_number_matched() {
    let server = MockServer::spawn(|req| {
        if req.target == "/collections/imagery" {
            return MockResponse::json(&json!({}));
        }
        if req.method == "POST" && req.target == "/search" {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            if body.get("limit") == Some(&json!(1)) {
                return MockResponse::json(&json!({
                    "features": [stac_item("probe", "https://example.com/probe.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
                }));
            }
            if body.get("next").is_none() {
                return MockResponse::json(&json!({
                    "numberMatched": 3,
                    "features": [stac_item("p1", "https://example.com/p1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)],
                    "links": [{
                        "rel": "next",
                        "href": "/search",
                        "method": "POST",
                        "merge": true,
                        "body": {"next": "tok2"}
                    }]
                }));
            }
            assert_eq!(body["next"], json!("tok2"));
            assert_eq!(body["collections"], json!(["imagery"]));
            assert!(body.get("bbox").is_some(), "merge: true must retain bbox");
            return MockResponse::json(&json!({
                "numberMatched": 3,
                "features": [stac_item("p2", "https://example.com/p2.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)],
                "links": [{
                    "rel": "next",
                    "href": "search?page=3"
                }]
            }));
        }
        if req.method == "GET" && req.target == "/search?page=3" {
            // Includes a redundant `next` link that must not be fetched once `numberMatched` is satisfied.
            return MockResponse::json(&json!({
                "numberMatched": 3,
                "features": [stac_item("p3", "https://example.com/p3.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)],
                "links": [{
                    "rel": "next",
                    "href": "/search?page=4"
                }]
            }));
        }
        MockResponse::status(500, format!("unexpected request: {} {}", req.method, req.target))
    });

    let index = StacIndex::open(base_options(server.url()), None, memory_resolver())
        .await
        .unwrap();
    let files = index.files_for(TileCoord::new(12, 2048, 2048).unwrap()).await.unwrap();
    let locations: Vec<&str> = files.iter().map(|f| f.location.as_ref()).collect();
    assert_eq!(
        locations,
        [
            "https://example.com/p1.tif",
            "https://example.com/p2.tif",
            "https://example.com/p3.tif",
        ]
    );
    // 2 requests for open + 3 pages for search (page 4 never fetched).
    assert_eq!(server.requests().len(), 5);
}

#[tokio::test]
async fn max_items_per_search_stops_paging_early() {
    let server = MockServer::spawn(|req| {
        if req.target == "/collections/imagery" {
            return MockResponse::json(&json!({}));
        }
        if req.target == "/search" {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            if body.get("limit") == Some(&json!(1)) {
                return MockResponse::json(&json!({
                    "features": [stac_item("probe", "https://example.com/probe.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
                }));
            }
            return MockResponse::json(&json!({
                "features": [
                    stac_item("p1", "https://example.com/p1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
                    stac_item("p2", "https://example.com/p2.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
                ],
                "links": [{"rel": "next", "href": "/search?page=2"}]
            }));
        }
        MockResponse::status(500, "second page must not be fetched")
    });

    let mut options = base_options(server.url());
    options.max_items_per_search = NonZeroUsize::new(2).unwrap();
    let index = StacIndex::open(options, None, memory_resolver()).await.unwrap();
    let files = index.files_for(TileCoord::new(12, 2048, 2048).unwrap()).await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn max_items_per_search_trims_oversized_single_page() {
    let server = MockServer::spawn(|req| {
        if req.target == "/collections/imagery" {
            return MockResponse::json(&json!({}));
        }
        if req.target == "/search" {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            if body.get("limit") == Some(&json!(1)) {
                return MockResponse::json(&json!({
                    "features": [stac_item("probe", "https://example.com/probe.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
                }));
            }
            return MockResponse::json(&json!({
                "features": [
                    stac_item("p1", "https://example.com/p1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
                    stac_item("p2", "https://example.com/p2.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
                    stac_item("p3", "https://example.com/p3.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
                ],
                "links": [{"rel": "next", "href": "/search?page=2"}]
            }));
        }
        MockResponse::status(500, "second page must not be fetched")
    });

    let mut options = base_options(server.url());
    options.max_items_per_search = NonZeroUsize::new(2).unwrap();
    let index = StacIndex::open(options, None, memory_resolver()).await.unwrap();
    let files = index.files_for(TileCoord::new(12, 2048, 2048).unwrap()).await.unwrap();
    let locations: Vec<&str> = files.iter().map(|f| f.location.as_ref()).collect();
    assert_eq!(locations, ["https://example.com/p1.tif", "https://example.com/p2.tif"]);
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn foreign_origin_next_link_is_rejected() {
    let server = MockServer::spawn(|req| {
        if req.target == "/collections/imagery" {
            return MockResponse::json(&json!({}));
        }
        let body: Value = serde_json::from_str(&req.body).unwrap();
        if body.get("limit") == Some(&json!(1)) {
            return MockResponse::json(&json!({
                "features": [stac_item("probe", "https://example.com/probe.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
            }));
        }
        MockResponse::json(&json!({
            "features": [stac_item("p1", "https://example.com/p1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)],
            "links": [{"rel": "next", "href": "http://foreign.example/search?page=2"}]
        }))
    });

    let index = StacIndex::open(base_options(server.url()), None, memory_resolver())
        .await
        .unwrap();
    let err = index
        .files_for(TileCoord::new(12, 2048, 2048).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, CogError::MosaicIndex { .. }), "{err:?}");
    assert!(err.to_string().contains("outside its origin"), "{err}");
}

#[tokio::test]
async fn bad_items_are_skipped_while_3d_antimeridian_and_url_redaction_work() {
    let rgb = json!([
        {"common_name": "red"},
        {"common_name": "green"},
        {"common_name": "blue"},
    ]);
    let bgr = json!([
        {"common_name": "blue"},
        {"common_name": "green"},
        {"common_name": "red"},
    ]);

    let server = MockServer::spawn(move |req| {
        if req.target == "/collections/imagery" {
            return MockResponse::json(&json!({
                "extent": { "spatial": { "bbox": [[170.0, -10.0, 0.0, -170.0, 10.0, 100.0]] } }
            }));
        }
        let body: Value = serde_json::from_str(&req.body).unwrap();
        if body.get("limit") == Some(&json!(1)) {
            return MockResponse::json(&json!({
                "features": [stac_item("probe", "https://example.com/ok.tif", json!([-1.0, -1.0, 1.0, 1.0]), Some(rgb.clone()))]
            }));
        }
        MockResponse::json(&json!({
            "features": [
                // 3D bbox + query/fragment stripping.
                stac_item(
                    "good-3d",
                    "https://example.com/a.tif?token=secret#frag",
                    json!([-10.0, -5.0, 0.0, 10.0, 5.0, 100.0]),
                    Some(rgb.clone()),
                ),
                // Antimeridian crossing bbox.
                stac_item(
                    "good-dateline",
                    "https://example.com/b.tif",
                    json!([175.0, -20.0, -175.0, 20.0]),
                    None,
                ),
                // Missing bbox -> skipped.
                {"id": "missing-bbox", "assets": {"image": {"href": "https://example.com/c.tif"}}},
                // Missing requested asset -> skipped.
                {"id": "missing-asset", "bbox": [-1.0, -1.0, 1.0, 1.0], "assets": {}},
                // Reordered `eo:bands` -> skipped.
                stac_item("wrong-bands", "https://example.com/d.tif", json!([-1.0, -1.0, 1.0, 1.0]), Some(bgr.clone())),
                // Unresolvable href -> skipped.
                stac_item("bad-href", "unsupported://example.com/e.tif", json!([-1.0, -1.0, 1.0, 1.0]), None),
            ]
        }))
    });

    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let resolve: HrefResolver = Arc::new(move |href: &str| {
        if href.starts_with("unsupported://") {
            return Err("unsupported scheme".into());
        }
        Ok((Arc::clone(&store), Path::from(href)))
    });

    let index = StacIndex::open(base_options(server.url()), None, resolve)
        .await
        .unwrap();
    assert_eq!(index.bounds(), Some([-180.0, -10.0, 180.0, 10.0]));

    let files = index.files_for(TileCoord::new(12, 2048, 2048).unwrap()).await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].cache_key.as_ref(), "https://example.com/a.tif?token=secret");
    assert_eq!(files[0].location.as_ref(), "https://example.com/a.tif");
    assert_eq!(files[0].bounds, [-10.0, -5.0, 10.0, 5.0]);
    assert_eq!(files[1].location.as_ref(), "https://example.com/b.tif");
    assert_eq!(files[1].bounds, [-180.0, -20.0, 180.0, 20.0]);
}

#[tokio::test]
async fn tiles_below_search_zoom_are_empty_and_sibling_tiles_share_cached_search() {
    let server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({
            "features": [stac_item("i1", "https://example.com/1.tif", json!([-1.0, -1.0, 1.0, 1.0]), None)]
        })),
        _ => MockResponse::status(404, "not found"),
    });

    let index = StacIndex::open(base_options(server.url()), None, memory_resolver())
        .await
        .unwrap();
    let after_open = server.requests().len();

    // Below `search_zoom` (12): empty result, no HTTP request.
    assert!(
        index
            .files_for(TileCoord::new(11, 1024, 1024).unwrap())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(server.requests().len(), after_open);

    // Two z13 children of the same z12 cell trigger only one search request.
    let c1 = index.files_for(TileCoord::new(13, 4096, 4096).unwrap()).await.unwrap();
    let c2 = index.files_for(TileCoord::new(13, 4097, 4097).unwrap()).await.unwrap();
    assert_eq!(c1.len(), 1);
    assert_eq!(c2.len(), 1);
    assert_eq!(server.requests().len(), after_open + 1);
}

#[tokio::test]
async fn open_stac_rejects_min_zoom_below_search_zoom() {
    let server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({})),
        "/search" => MockResponse::json(&json!({
            "features": [stac_item("i1", "https://example.com/utm.tif", json!(UTM_BOUNDS), None)]
        })),
        _ => MockResponse::status(404, "not found"),
    });

    let index = StacIndex::open(base_options(server.url()), None, memory_resolver())
        .await
        .unwrap();
    let err = AsyncIndexedMosaic::open_stac(index, IndexedMosaicOptions::new(11, vec![0, 1, 2]))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CogError::StacMinZoom {
                min_zoom: 11,
                search_zoom: 12
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn open_stac_serves_tiles_from_resolved_utm_cog() {
    let server = MockServer::spawn(|req| match req.target.as_str() {
        "/collections/imagery" => MockResponse::json(&json!({
            "extent": { "spatial": { "bbox": [UTM_BOUNDS] } }
        })),
        "/search" => MockResponse::json(&json!({
            "features": [stac_item("utm-1", "https://example.com/utm.tif", json!(UTM_BOUNDS), None)]
        })),
        _ => MockResponse::status(404, "not found"),
    });

    let utm_bytes =
        fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cog/warped/utm.tif")).unwrap();
    let store = Arc::new(InMemory::new());
    store
        .put(&Path::from("utm.tif"), PutPayload::from(utm_bytes))
        .await
        .unwrap();
    let store_dyn: Arc<dyn ObjectStore> = store;
    let resolve: HrefResolver = Arc::new(move |_href| Ok((Arc::clone(&store_dyn), Path::from("utm.tif"))));

    let mut options = base_options(server.url());
    options.search_zoom = 13;
    let index = StacIndex::open(options, None, resolve).await.unwrap();
    let bands = index.bands().to_vec();
    let mosaic = AsyncIndexedMosaic::open_stac(index, IndexedMosaicOptions::new(13, bands).with_max_zoom(Some(17)))
        .await
        .unwrap();

    let tile = mosaic
        .get_tile(TileCoord::new(16, 10_477, 25_326).unwrap())
        .await
        .unwrap()
        .unwrap();
    let (width, height, channels, _) = decode_png(&tile);
    assert_eq!((width, height, channels), (256, 256, 4));
}
