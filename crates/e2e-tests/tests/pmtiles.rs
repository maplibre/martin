//! `PMTiles` sources: configured up front, discovered in a watched directory, or read from a
//! remote store over HTTP or S3.

use std::fs;

use indoc::{formatdoc, indoc};
use martin_e2e_tests::{
    LEAFY_ZOOM, Martin, StartError, StaticFiles, WatchedDir, fixture, leafy_pmtiles, leafy_tile, mbtiles_fixture,
    vector_pmtiles,
};

/// Every start on that directory warns about the `+` in `stamen_toner__raster_CC-BY+ODbL_z3.pmtiles`,
/// which martin replaces with a `-` to keep the source id url-safe.
fn assert_the_file_name_was_sanitized_into_the_source_id(martin: &mut Martin) {
    martin.assert_log_contains(
        "Source was renamed: ID may only contain alpha-numeric characters or `._-` source.id.old=stamen_toner__raster_CC-BY+ODbL_z3 source.id.new=stamen_toner__raster_CC-BY-ODbL_z3",
    );
}

#[tokio::test]
async fn auto_configured_minimal() {
    let tmp = tempfile::tempdir().expect("failed to create a temp dir");
    let save_config = tmp.path().join("save_config.yaml");
    let mut martin = Martin::builder()
        .arg("--save-config")
        .arg(&save_config)
        .arg("tests/fixtures/pmtiles2")
        .start()
        .await
        .expect("failed to start martin");

    let catalog = martin.get("/catalog").await;
    assert_eq!(catalog.status(), 200);
    insta::assert_snapshot!(catalog.headers_snapshot_masking_etag(), @"
    content-encoding: br
    content-type: application/json
    etag: [ETAG]
    transfer-encoding: chunked
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    ");

    let mut catalog_json = catalog.json();
    let settings = catalog_json
        .as_object_mut()
        .expect("catalog is a json object")
        .remove("settings")
        .expect("catalog has a settings key");
    // `ogc_api` and `metrics` follow the features of the binary, which the debian package
    // and the other packaged builds each decide for themselves.
    assert_eq!(settings["rendering"], serde_json::Value::Null);
    assert_eq!(settings["purge_cache"], false);

    insta::with_settings!({sort_maps => true}, {
        insta::assert_json_snapshot!(catalog_json, @r#"
        {
          "fonts": {},
          "sprites": {},
          "styles": {},
          "tiles": {
            "webp2": {
              "content_type": "image/webp",
              "name": "ne2sr"
            }
          }
        }
        "#);
    });

    let tile = martin.get("/webp2/0/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-length: 11586
    content-type: image/webp
    etag: "wutUPc_mx5TO8aNmMnsK8A"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    assert_eq!(tile.image_size(), (512, 512));

    let saved = fs::read_to_string(&save_config).expect("martin did not write --save-config");
    let saved = saved.replace(std::path::MAIN_SEPARATOR, "/");
    insta::assert_snapshot!(saved, @"
    listen_addresses: 127.0.0.1:0
    pmtiles:
      paths:
      - tests/fixtures/pmtiles2
      sources:
        webp2: tests/fixtures/pmtiles2/webp2.pmtiles
    mbtiles:
      paths:
      - tests/fixtures/pmtiles2
    cog:
      paths:
      - tests/fixtures/pmtiles2
    geojson:
      paths:
      - tests/fixtures/pmtiles2
    ");

    martin.stop().await;
}

#[tokio::test]
async fn a_directory_publishes_a_source_per_file_under_a_url_safe_id() {
    let mut martin = Martin::builder()
        .arg("tests/fixtures/pmtiles")
        .start()
        .await
        .expect("failed to start martin");

    let catalog = martin.get("/catalog").await;
    insta::with_settings!({sort_maps => true}, {
        insta::assert_json_snapshot!(catalog.json()["tiles"], @r#"
        {
          "png": {
            "content_type": "image/png",
            "name": "ne2sr"
          },
          "stamen_toner__raster_CC-BY-ODbL_z3": {
            "content_type": "image/png"
          }
        }
        "#);
    });

    martin.stop().await;
    assert_the_file_name_was_sanitized_into_the_source_id(&mut martin);
}

#[tokio::test]
async fn a_raster_source_serves_its_tilejson() {
    let mut martin = Martin::builder()
        .arg("tests/fixtures/pmtiles")
        .start()
        .await
        .expect("failed to start martin");

    let response = martin.get("/stamen_toner__raster_CC-BY-ODbL_z3").await;
    assert_eq!(response.status(), 200);
    insta::with_settings!({filters => vec![("(?m)^etag: .*$", "etag: [ETAG]")]}, {
        insta::assert_snapshot!(response.headers_snapshot(), @"
        content-encoding: br
        content-type: application/json
        etag: [ETAG]
        transfer-encoding: chunked
        vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
        ");
    });
    let tilejson = martin.redacted_json(&response);
    insta::assert_json_snapshot!(tilejson, @r#"
    {
      "bounds": [
        -180.0,
        -85.0,
        180.0,
        85.0
      ],
      "center": [
        0.0,
        0.0,
        0
      ],
      "maxzoom": 3,
      "minzoom": 0,
      "tilejson": "3.0.0",
      "tiles": [
        "http://[ADDR]/stamen_toner__raster_CC-BY-ODbL_z3/{z}/{x}/{y}"
      ]
    }
    "#);

    martin.stop().await;
    assert_the_file_name_was_sanitized_into_the_source_id(&mut martin);
}

#[tokio::test]
async fn a_raster_source_serves_png_tiles() {
    let mut martin = Martin::builder()
        .arg("tests/fixtures/pmtiles")
        .start()
        .await
        .expect("failed to start martin");

    let tile = martin.get("/stamen_toner__raster_CC-BY-ODbL_z3/3/4/2").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-length: 24475
    content-type: image/png
    etag: "I1fhCKy04n2xAQpEk2ESig"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    assert_eq!(tile.image_size(), (256, 256));

    martin.stop().await;
    assert_the_file_name_was_sanitized_into_the_source_id(&mut martin);
}

#[tokio::test]
async fn a_configured_source_serves_tiles_under_the_id_it_was_given() {
    let mut martin = Martin::builder()
        .config(indoc! {"
            pmtiles:
              sources:
                pmt:
                  path: tests/fixtures/pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles
                  cache:
                    minzoom: 0
                    maxzoom: 3
        "})
        .start()
        .await
        .expect("failed to start martin");

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "pmt": {
        "content_type": "image/png"
      }
    }
    "#);

    let tile = martin.get("/pmt/0/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-length: 18404
    content-type: image/png
    etag: "aKKkpu0hTRlf8joPaDt3Ug"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    assert_eq!(tile.image_size(), (256, 256));

    martin.stop().await;
}

#[tokio::test]
async fn a_plain_http_source_url_is_refused_unless_allow_http_is_set() {
    let statics = StaticFiles::serving(&[("webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles"))]).await;
    let error = Martin::builder()
        .arg(statics.url("webp2.pmtiles"))
        .start()
        .await
        .expect_err("martin must refuse a plain http source without allow_http");
    let StartError::EarlyExit { log, .. } = error else {
        panic!("expected an early exit, got: {error}");
    };
    insta::with_settings!({filters => vec![
        (r"http://127\.0\.0\.1:\d+", "http://[STATICS]"),
        (r"martin.version=\S+", "martin.version=[VERSION]"),
    ]}, {
        insta::assert_snapshot!(log, @"
         INFO Starting Martin martin.version=[VERSION]
         INFO Config file is not specified, auto-detecting sources
         INFO resolve: Initializing PMTiles directory cache cache.size_mb=128
        ERROR resolve:handle_tile_warnings: Tile source resolution warning warning=Path http://[STATICS]/webp2.pmtiles: Failed to parse object store URL of webp2: Generic HttpStore error: plain http is refused unless `allow_http` is set to `true` warnings.count=1
        ERROR resolve:handle_tile_warnings: error=TileResolutionWarningsIssued warnings.count=1
        ERROR resolve: error=Config(TileResolutionWarningsIssued)
        ERROR warnings issued during tile source resolution
        ");
    });
    insta::assert_snapshot!(statics.request_log().await, @"");
}

#[tokio::test]
async fn a_configured_source_url_is_read_over_http() {
    let statics = StaticFiles::serving(&[("webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles"))]).await;
    let url = statics.url("webp2.pmtiles");
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              allow_http: true
              sources:
                pmt2: {url}
        "})
        .start()
        .await
        .expect("failed to start martin");

    let tile = martin.get("/pmt2/0/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-length: 11586
    content-type: image/webp
    etag: "wutUPc_mx5TO8aNmMnsK8A"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    assert_eq!(tile.image_size(), (512, 512));

    martin.stop().await;
    insta::assert_snapshot!(statics.request_log().await, @"
    GET /webp2.pmtiles bytes=0-16383
    GET /webp2.pmtiles bytes=171-314
    GET /webp2.pmtiles bytes=315-11900
    ");
}

#[tokio::test]
async fn headers_are_sent_with_every_request_of_their_source_only() {
    let file = fixture("pmtiles2/webp2.pmtiles");
    let private = StaticFiles::serving(&[("webp2.pmtiles", file.clone())]).await;
    let public = StaticFiles::serving(&[("webp2.pmtiles", file)]).await;
    let mut martin = Martin::builder()
        .env("API_TOKEN", "secret")
        .config(&formatdoc! {"
            pmtiles:
              allow_http: true
              sources:
                private:
                  path: {private}
                  headers:
                    Authorization: Bearer ${{API_TOKEN}}
                public: {public}
        ", private = private.url("webp2.pmtiles"), public = public.url("webp2.pmtiles")})
        .start()
        .await
        .expect("failed to start martin");

    for source in ["private", "public"] {
        assert_eq!(martin.get(&format!("/{source}/0/0/0")).await.status(), 200);
    }
    martin.stop().await;

    let sent = private.header_values("authorization").await;
    assert_eq!(sent, vec![Some("Bearer secret".to_owned()); 3]);
    assert_eq!(public.header_values("authorization").await, vec![None; 3]);
}

/// The `AWS_REGION` [`Martin::builder`] sets, which a configured `pmtiles.aws_region` overrides.
fn assert_the_aws_environment_was_overridden(martin: &mut Martin) {
    martin.assert_log_contains(
        "Value is ignored in favor of the explicit configuration value ignored.kind=Environment variable ignored.key=AWS_REGION config.key=pmtiles.aws_region",
    );
}

#[tokio::test]
async fn a_configured_source_is_read_from_an_s3_bucket() {
    let statics = StaticFiles::serving(&[("pmtilestest/webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles"))]).await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              sources:
                s3: s3://pmtilestest/webp2.pmtiles
        "})
        .start()
        .await
        .expect("failed to start martin");

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "s3": {
        "content_type": "image/webp",
        "name": "ne2sr"
      }
    }
    "#);

    let tile = martin.get("/s3/1/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-length: 10658
    content-type: image/webp
    etag: "YQCG8_HEN_sExq050B7MCQ"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    assert_eq!(tile.image_size(), (512, 512));

    martin.stop().await;
    insta::assert_snapshot!(statics.request_log().await, @"
    GET /pmtilestest/webp2.pmtiles bytes=0-16383
    GET /pmtilestest/webp2.pmtiles bytes=171-314
    GET /pmtilestest/webp2.pmtiles bytes=11901-22558
    ");
    assert_the_aws_environment_was_overridden(&mut martin);
}

#[tokio::test]
async fn saved_s3_config_reconnects_to_the_configured_endpoint() {
    let tmp = tempfile::tempdir().expect("failed to create a temp dir");
    let save_config = tmp.path().join("save_config.yaml");
    let statics = StaticFiles::serving(&[("pmtilestest/webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles"))]).await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .arg("--save-config")
        .arg(&save_config)
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              sources:
                s3: s3://pmtilestest/webp2.pmtiles
        "})
        .start()
        .await
        .expect("failed to start martin");

    assert_eq!(martin.get("/s3/1/0/0").await.status(), 200);
    martin.stop().await;
    assert_the_aws_environment_was_overridden(&mut martin);

    let saved = fs::read_to_string(&save_config).expect("martin did not write --save-config");
    let mut parsed = serde_saphyr::from_str::<serde_json::Value>(&saved).expect("--save-config output is valid YAML");
    let endpoint = statics.base_url();
    assert_eq!(parsed["pmtiles"]["aws_endpoint"].as_str(), Some(endpoint.as_str()));
    parsed["pmtiles"]["aws_endpoint"] = "[ENDPOINT]".into();
    insta::with_settings!({sort_maps => true}, {
        insta::assert_json_snapshot!(parsed["pmtiles"], @r#"
        {
          "allow_http": true,
          "aws_endpoint": "[ENDPOINT]",
          "aws_region": "eu-central-1",
          "skip_signature": true,
          "sources": {
            "s3": "s3://pmtilestest/webp2.pmtiles"
          },
          "virtual_hosted_style_request": false
        }
        "#);
    });

    let mut restarted = Martin::builder()
        .config(&saved)
        .start()
        .await
        .expect("failed to restart martin from --save-config output");
    assert_eq!(restarted.get("/s3/1/0/0").await.status(), 200);
    restarted.stop().await;
    assert_the_aws_environment_was_overridden(&mut restarted);
}

/// The remote-store tests above read a raster archive, whose tiles travel uncompressed. A vector
/// archive stores its tiles gzipped, and martin hands those to the client still gzipped rather
/// than recompressing them.
#[tokio::test]
async fn a_vector_source_is_served_gzipped_from_a_remote_store() {
    let tmp = tempfile::tempdir().expect("failed to create a temp dir");
    let archive = vector_pmtiles(
        mbtiles_fixture(tmp.path(), "world_cities").await,
        tmp.path().join("world_cities.pmtiles"),
    )
    .await;
    let statics = StaticFiles::serving(&[("pmtilestest/world_cities.pmtiles", archive)]).await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              sources:
                cities: s3://pmtilestest/world_cities.pmtiles
        "})
        .start()
        .await
        .expect("failed to start martin");

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "cities": {
        "content_encoding": "gzip",
        "content_type": "application/x-protobuf",
        "description": "Major cities from Natural Earth data",
        "name": "Major cities from Natural Earth data"
      }
    }
    "#);

    let tile = martin.get("/cities/2/3/2").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-encoding: gzip
    content-length: 151
    content-type: application/x-protobuf
    etag: "6ytE8xWaxj7fMiMIkSSO6Q"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    insta::assert_snapshot!(tile.mvt_dump(), @r#"
    layer: 0
      name: cities
      version: 2
      extent: 4096
      feature: 0
        id: (none)
        geometry: POINT(630,-59)
        properties:
          name = "Singapore"
      feature: 1
        id: (none)
        geometry: POINT(765,281)
        properties:
          name = "Jakarta"
      feature: 2
        id: (none)
        geometry: POINT(2501,1861)
        properties:
          name = "Melbourne"
      feature: 3
        id: (none)
        geometry: POINT(2784,1642)
        properties:
          name = "Sydney"
      feature: 4
        id: (none)
        geometry: POINT(3857,1806)
        properties:
          name = "Auckland"
    "#);

    martin.stop().await;
    insta::assert_snapshot!(statics.request_log().await, @"
    GET /pmtilestest/world_cities.pmtiles bytes=0-16383
    GET /pmtilestest/world_cities.pmtiles bytes=16384-17167
    GET /pmtilestest/world_cities.pmtiles bytes=18295-18445
    ");
    assert_the_aws_environment_was_overridden(&mut martin);
}

/// <https://github.com/maplibre/martin/issues/3452>
#[tokio::test]
async fn a_configured_source_inside_a_polled_prefix_keeps_its_own_settings() {
    let statics = StaticFiles::serving(&[
        ("pmtilestest/webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles")),
        ("pmtilestest/sibling.pmtiles", fixture("pmtiles2/webp2.pmtiles")),
    ])
    .await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              paths:
                - s3://pmtilestest/
              sources:
                webp2:
                  path: s3://pmtilestest/webp2.pmtiles
                  cache_control: max-age=1234
        "})
        .start()
        .await
        .expect("failed to start martin");
    // Only the poller finds `sibling`, so once it is up the first poll is done.
    martin.wait_for_source("sibling").await;

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "sibling": {
        "content_type": "image/webp",
        "name": "ne2sr"
      },
      "webp2": {
        "content_type": "image/webp",
        "name": "ne2sr"
      }
    }
    "#);

    let tile = martin.get("/webp2/1/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=1234
    content-length: 10658
    content-type: image/webp
    etag: "YQCG8_HEN_sExq050B7MCQ"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);

    martin.stop().await;
    assert_the_aws_environment_was_overridden(&mut martin);
}

#[tokio::test]
async fn a_configured_source_inside_a_polled_prefix_is_not_served_twice() {
    let statics = StaticFiles::serving(&[
        ("pmtilestest/webp2.pmtiles", fixture("pmtiles2/webp2.pmtiles")),
        ("pmtilestest/sibling.pmtiles", fixture("pmtiles2/webp2.pmtiles")),
    ])
    .await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              paths:
                - s3://pmtilestest/
              sources:
                satellite:
                  path: s3://pmtilestest/webp2.pmtiles
                  cache_control: max-age=1234
        "})
        .start()
        .await
        .expect("failed to start martin");
    // Only the poller finds `sibling`, so once it is up the first poll is done.
    martin.wait_for_source("sibling").await;

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "satellite": {
        "content_type": "image/webp",
        "name": "ne2sr"
      },
      "sibling": {
        "content_type": "image/webp",
        "name": "ne2sr"
      }
    }
    "#);

    martin.stop().await;
    assert_the_aws_environment_was_overridden(&mut martin);
}

#[tokio::test]
async fn a_replaced_remote_source_with_leaf_directories_is_reloaded() {
    let tmp = tempfile::tempdir().expect("failed to create a temp dir");
    let key = "pmtilestest/leafy.pmtiles";
    let statics = StaticFiles::serving(&[(key, leafy_pmtiles(1, tmp.path().join("v1.pmtiles")))]).await;
    let base_url = statics.base_url();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              aws_endpoint: {base_url}
              aws_region: eu-central-1
              skip_signature: true
              allow_http: true
              virtual_hosted_style_request: false
              sources:
                leafy: s3://pmtilestest/leafy.pmtiles
        "})
        .start()
        .await
        .expect("failed to start martin");

    let last = (1 << LEAFY_ZOOM) - 1;
    let tile = martin.get(&format!("/leafy/{LEAFY_ZOOM}/0/0")).await;
    assert_eq!(tile.status(), 200);
    assert!(tile.text().starts_with(&leafy_tile(1, 0, 0)));

    statics.replace(key, &leafy_pmtiles(2, tmp.path().join("v2.pmtiles")));

    let tile = martin.get(&format!("/leafy/{LEAFY_ZOOM}/{last}/{last}")).await;
    assert_eq!(tile.status(), 200, "{}", tile.text());
    assert!(tile.text().starts_with(&leafy_tile(2, last, last)));
    let tile = martin.get(&format!("/leafy/{LEAFY_ZOOM}/0/0")).await;
    assert_eq!(tile.status(), 200, "{}", tile.text());
    assert!(tile.text().starts_with(&leafy_tile(2, 0, 0)));

    martin.stop().await;
    martin.assert_log_contains("Source modified; reloading");
    assert_the_aws_environment_was_overridden(&mut martin);
}

#[tokio::test]
async fn a_source_is_read_from_a_bucket_on_the_real_aws() {
    let tmp = tempfile::tempdir().expect("failed to create a temp dir");
    let save_config = tmp.path().join("save_config.yaml");
    let mut martin = Martin::builder()
        .arg("--save-config")
        .arg(&save_config)
        .config(indoc! {"
            pmtiles:
              skip_signature: true
              sources:
                cb_2018_us_zcta510_500k: s3://pmtilestest/cb_2018_us_zcta510_500k.pmtiles
        "})
        .start()
        .await
        .expect("failed to start martin");

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "cb_2018_us_zcta510_500k": {
        "content_encoding": "gzip",
        "content_type": "application/x-protobuf",
        "description": "cb_2018_us_zcta510_500k.mbtiles",
        "name": "cb_2018_us_zcta510_500k.mbtiles"
      }
    }
    "#);

    let tile = martin.get("/cb_2018_us_zcta510_500k/1/0/0").await;
    assert_eq!(tile.status(), 200);
    insta::assert_snapshot!(tile.headers_snapshot(), @r#"
    cache-control: max-age=0, stale-while-revalidate=86400
    content-encoding: gzip
    content-length: 215320
    content-type: application/x-protobuf
    etag: "5_Cffo9I87z38gagDXRhRA"
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    "#);
    let layers = tile.mvt().layers;
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].name, "zcta");
    assert_eq!(layers[0].features.len(), 6523);

    let saved = fs::read_to_string(&save_config).expect("martin did not write --save-config");
    insta::assert_snapshot!(saved, @"
    listen_addresses: 127.0.0.1:0
    pmtiles:
      sources:
        cb_2018_us_zcta510_500k: s3://pmtilestest/cb_2018_us_zcta510_500k.pmtiles
      skip_signature: true
    ");

    martin.stop().await;
}

#[tokio::test]
async fn route_prefix_keeps_root_health() {
    let mut martin = Martin::builder()
        .arg("--route-prefix")
        .arg("/foo")
        .arg("tests/fixtures/pmtiles2")
        .start()
        .await
        .expect("failed to start martin");

    let root = martin.get("/health").await;
    assert_eq!(root.status(), 200);
    assert_eq!(root.text(), "OK");

    let prefixed = martin.get("/foo/health").await;
    assert_eq!(prefixed.status(), 200);
    assert_eq!(prefixed.text(), "OK");

    martin.stop().await;
}

#[tokio::test]
async fn recursive_paths_publish_nested_files_under_dotted_ids() {
    let watched = WatchedDir::new();
    fs::create_dir_all(watched.dir().join("2024")).expect("failed to create 2024");
    watched.seed(fixture("pmtiles2/webp2.pmtiles"), "webp2.pmtiles");
    watched.seed(fixture("pmtiles/png.pmtiles"), "2024/roads.pmtiles");
    let dir = watched.dir();
    let dir = dir.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              paths: {dir}
              recursive: true
        "})
        .start()
        .await
        .expect("failed to start martin");

    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "2024.roads": {
        "content_type": "image/png",
        "name": "ne2sr"
      },
      "webp2": {
        "content_type": "image/webp",
        "name": "ne2sr"
      }
    }
    "#);
    assert_eq!(martin.get("/2024.roads/0/0/0").await.status(), 200);

    fs::create_dir_all(watched.dir().join("2025")).expect("failed to create 2025");
    fs::create_dir_all(watched.outside("2025")).expect("failed to create the staging dir");
    watched.install(fixture("pmtiles/png.pmtiles"), "2025/rivers.pmtiles");
    martin.wait_for_source("2025.rivers").await;
    assert_eq!(martin.get("/2025.rivers/0/0/0").await.status(), 200);

    watched.remove("2025/rivers.pmtiles");
    martin.wait_for_source_removed("2025.rivers").await;

    martin.stop().await;
    martin.assert_log_contains("Added source source.id=2025.rivers");
    martin.assert_log_contains("Removed source source.id=2025.rivers");
}

#[tokio::test]
async fn reload_adds_updates_and_removes_a_source() {
    let watched = WatchedDir::new();
    let mut martin = Martin::builder()
        .arg(watched.dir())
        .start()
        .await
        .expect("failed to start martin");

    let catalog = martin.get("/catalog").await;
    assert_eq!(catalog.json()["tiles"], serde_json::json!({}));
    insta::assert_snapshot!(catalog.headers_snapshot_masking_etag(), @"
    content-encoding: br
    content-type: application/json
    etag: [ETAG]
    transfer-encoding: chunked
    vary: accept-encoding, Origin, Access-Control-Request-Method, Access-Control-Request-Headers
    ");
    assert_eq!(martin.get("/png/0/0/0").await.status(), 404);

    watched.install(fixture("pmtiles/png.pmtiles"), "png.pmtiles");
    martin.wait_for_source("png").await;
    insta::assert_json_snapshot!(martin.get("/catalog").await.json()["tiles"], @r#"
    {
      "png": {
        "content_type": "image/png",
        "name": "ne2sr"
      }
    }
    "#);

    let tile = martin.get("/png/0/0/0").await;
    assert_eq!(tile.status(), 200);
    assert_eq!(tile.image_size(), (512, 512));

    watched.touch("png.pmtiles");
    martin.wait_for_log("Updated source source.id=png").await;

    watched.remove("png.pmtiles");
    martin.wait_for_source_removed("png").await;
    assert_eq!(martin.get("/png/0/0/0").await.status(), 404);

    martin.stop().await;
    martin.assert_log_contains("Added source source.id=png");
    martin.assert_log_contains("Updated source source.id=png");
    martin.assert_log_contains("Removed source source.id=png");
    martin.assert_log_contains(r#"ERROR error="Source png does not exist""#);
}

#[tokio::test]
async fn reload_removes_a_source_present_at_startup() {
    let watched = WatchedDir::new();
    watched.seed(fixture("pmtiles/png.pmtiles"), "png.pmtiles");

    let mut martin = Martin::builder()
        .arg(watched.dir())
        .start()
        .await
        .expect("failed to start martin");

    martin.wait_for_source("png").await;
    assert_eq!(martin.get("/png/0/0/0").await.status(), 200);

    watched.remove("png.pmtiles");
    martin.wait_for_source_removed("png").await;

    martin.stop().await;
    martin.assert_log_contains("Removed source source.id=png");
}

#[cfg(not(windows))]
#[tokio::test]
async fn an_archive_emptied_while_served_fails_its_uncached_tiles_without_crashing() {
    let tmp = martin_e2e_tests::temp_dir();
    let path = tmp.path().join("served.pmtiles");
    fs::copy(fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles"), &path).expect("failed to copy the fixture");
    let mut martin = Martin::builder()
        .arg(&path)
        .start()
        .await
        .expect("failed to start martin");
    let cached = martin.get("/served/3/4/2").await;
    assert_eq!(cached.status(), 200);

    fs::write(&path, b"").expect("failed to empty the served archive");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    assert_eq!(martin.get("/served/3/4/2").await.body(), cached.body());
    assert_eq!(martin.get("/served/3/4/3").await.status(), 500);
    assert_eq!(martin.get("/health").await.status(), 200);

    martin.stop().await;
    martin.assert_log_contains("Invalid header");
}

#[tokio::test]
async fn a_kind_level_cache_bound_covers_a_configured_file() {
    fn tile_cache_lines(scrape: &str) -> String {
        scrape
            .lines()
            .filter(|line| line.starts_with("martin_tile_cache_requests_total"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    let mut martin = Martin::builder()
        .config(indoc! {"
            pmtiles:
              paths: tests/fixtures/pmtiles/png.pmtiles
              cache:
                minzoom: 1
        "})
        .start()
        .await
        .expect("failed to start martin");
    for _ in 0..2 {
        assert_eq!(martin.get("/png/0/0/0").await.status(), 200);
    }
    let scrape = martin.get("/_/metrics").await.text();
    insta::assert_snapshot!(tile_cache_lines(&scrape), @"");
    martin.stop().await;
}
